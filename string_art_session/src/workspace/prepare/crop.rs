//! The part of the source image the computation works on.

use image::{GenericImageView, Luma, Pixel as _, Rgb, Rgba, RgbaImage, imageops};
use string_art::color::Image;
use string_art::{Frac, Marks, Monochrome};

use crate::memory::{self, Lease};
use crate::settings::{Mode, Settings};

use super::super::ellipse::EllipseFrame;
use super::job::{PrepareError, out_of_memory};

/// The cropped and rescaled image, reduced to what the computation needs.
pub struct PreparedImage {
    pub width: usize,
    pub height: usize,
    pub pixels: Pixels,
    /// Budget share of `pixels`.
    pub(super) _lease: Lease<'static>,
}

/// The pixels a [`Content`] asks for.
pub enum Pixels {
    Weights(Vec<Frac>),
    Colors(Image<[u8; 3]>),
}

/// What the computation reads of the image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Content {
    /// How much of the only thread each pixel asks for.
    Weights(Marks),
    /// The colors, over a board of this one where the image is transparent.
    Colors { board: [u8; 3] },
}

impl Content {
    pub fn of(settings: &Settings) -> Self {
        match settings.mode {
            Mode::Mono => Self::Weights(settings.mono.colors.marks()),
            Mode::Multi => Self::Colors {
                board: settings.multi.board,
            },
        }
    }
}

/// What a prepared image depends on: the crop, the resolution and what is read
/// of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageKey {
    pub frame: EllipseFrame,
    /// Pixels of the prepared image, up to rounding.
    pub pixels: usize,
    pub content: Content,
}

/// Crops `key.frame` out of the source image and rescales it to about
/// `key.pixels` pixels, keeping the aspect of the crop. It may enlarge it.
///
/// The only buffers it allocates are the rescaled image (grey if only its
/// weights are asked for), released before returning, and the pixels it
/// returns. The crop is a view and the rescale reads it pixel by pixel, so
/// nothing proportional to the source size is allocated.
pub fn prepare_image(rgba: &RgbaImage, key: ImageKey) -> Result<PreparedImage, PrepareError> {
    let (x, y, width, height) = crop_rect(key.frame, rgba.width(), rgba.height());
    let (out_width, out_height) = target_size(width, height, key.pixels);
    let count = out_width as usize * out_height as usize;

    let (rescaled, kept) = match key.content {
        Content::Weights(_) => (1, size_of::<Frac>()),
        Content::Colors { .. } => (3, 3),
    };
    let peak = count.saturating_mul(rescaled + kept);
    let mut lease = memory::try_lease(peak).ok_or_else(|| out_of_memory(peak))?;

    // Area average (`thumbnail`) instead of `resize`: it writes straight into
    // the output, without the f32 RGBA intermediate `resize` allocates (up to
    // ~64 MB for a 4096 px crop). It also enlarges, close to a triangle
    // filter (see the tests).
    let cropped = imageops::crop_imm(rgba, x, y, width, height);
    let pixels = match key.content {
        Content::Weights(marks) => {
            let view = LumaView {
                image: &*cropped,
                board: match marks {
                    Marks::Dark => u8::MAX,
                    Marks::Light => 0,
                },
            };
            let luma = imageops::thumbnail(&view, out_width, out_height);
            let weights = Monochrome::try_weights_from_image(&luma, marks);
            Pixels::Weights(weights.map_err(|_| out_of_memory(peak))?)
        }
        Content::Colors { board } => {
            let view = ColorView {
                image: &*cropped,
                board,
            };
            Pixels::Colors(imageops::thumbnail(&view, out_width, out_height).into())
        }
    };
    lease.shrink_to(count * kept);

    Ok(PreparedImage {
        width: out_width as usize,
        height: out_height as usize,
        pixels,
        _lease: lease,
    })
}

/// Luma of an RGBA view laid over the board, computed on every read so the
/// rescale can work on the crop without converting it first.
struct LumaView<'a, I> {
    image: &'a I,
    /// Luma of the board, which shows where the image is transparent: the one
    /// that asks for no thread.
    board: u8,
}

impl<I: GenericImageView<Pixel = Rgba<u8>>> GenericImageView for LumaView<'_, I> {
    type Pixel = Luma<u8>;

    fn dimensions(&self) -> (u32, u32) {
        self.image.dimensions()
    }

    fn get_pixel(&self, x: u32, y: u32) -> Luma<u8> {
        let pixel = self.image.get_pixel(x, y);
        Luma([over(pixel.to_luma()[0], pixel[3], self.board)])
    }
}

/// The colors of an RGBA view laid over the board. See [`LumaView`].
struct ColorView<'a, I> {
    image: &'a I,
    board: [u8; 3],
}

impl<I: GenericImageView<Pixel = Rgba<u8>>> GenericImageView for ColorView<'_, I> {
    type Pixel = Rgb<u8>;

    fn dimensions(&self) -> (u32, u32) {
        self.image.dimensions()
    }

    fn get_pixel(&self, x: u32, y: u32) -> Rgb<u8> {
        let Rgba([r, g, b, alpha]) = self.image.get_pixel(x, y);
        let [br, bg, bb] = self.board;
        Rgb([over(r, alpha, br), over(g, alpha, bg), over(b, alpha, bb)])
    }
}

/// A channel with `alpha` over the one of the board.
fn over(value: u8, alpha: u8, board: u8) -> u8 {
    let alpha = u32::from(alpha);
    ((u32::from(value) * alpha + u32::from(board) * (255 - alpha) + 127) / 255) as u8
}

fn crop_rect(frame: EllipseFrame, width: u32, height: u32) -> (u32, u32, u32, u32) {
    let width = width.max(1);
    let height = height.max(1);

    let left = (f64::from(frame.x) * f64::from(width))
        .round()
        .clamp(0., f64::from(width - 1)) as u32;
    let top = (f64::from(frame.y) * f64::from(height))
        .round()
        .clamp(0., f64::from(height - 1)) as u32;
    let right = ((f64::from(frame.x) + f64::from(frame.width)) * f64::from(width))
        .round()
        .clamp(1., f64::from(width)) as u32;
    let bottom = ((f64::from(frame.y) + f64::from(frame.height)) * f64::from(height))
        .round()
        .clamp(1., f64::from(height)) as u32;

    let right = right.max(left + 1).min(width);
    let bottom = bottom.max(top + 1).min(height);
    let left = left.min(right - 1);
    let top = top.min(bottom - 1);

    (left, top, right - left, bottom - top)
}

/// Size of about `pixels` pixels with the aspect of `width × height`.
fn target_size(width: u32, height: u32, pixels: usize) -> (u32, u32) {
    if width == 0 || height == 0 {
        return (1, 1);
    }
    let area = f64::from(width) * f64::from(height);
    let scale = (pixels as f64 / area).sqrt();
    (
        (f64::from(width) * scale).round().max(1.) as u32,
        (f64::from(height) * scale).round().max(1.) as u32,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(frame: EllipseFrame) -> ImageKey {
        ImageKey {
            frame,
            pixels: 1 << 20,
            content: Content::Weights(Marks::Dark),
        }
    }

    fn weights(image: &PreparedImage) -> &[Frac] {
        match &image.pixels {
            Pixels::Weights(weights) => weights,
            Pixels::Colors(_) => panic!("colors instead of weights"),
        }
    }

    #[test]
    fn crop_of_the_full_frame_is_the_whole_image() {
        assert_eq!(crop_rect(EllipseFrame::FULL, 100, 50), (0, 0, 100, 50));
    }

    #[test]
    fn crop_uses_the_ellipse_frame() {
        let frame = EllipseFrame {
            x: 0.25,
            y: 0.5,
            width: 0.5,
            height: 0.25,
        };
        assert_eq!(crop_rect(frame, 100, 80), (25, 40, 50, 20));
    }

    #[test]
    fn target_size_keeps_the_pixels_and_the_aspect() {
        assert_eq!(target_size(2048, 2048, 1 << 20), (1024, 1024));
        assert_eq!(target_size(4096, 1024, 1 << 20), (2048, 512));
        let (width, height) = target_size(3000, 777, 1 << 20);
        assert!((width * height).abs_diff(1_048_576) < 2_048);
        // Enlarging.
        assert_eq!(target_size(100, 50, 2_000_000), (2000, 1000));
        assert_eq!(target_size(64, 256, 4096 * 4096), (2048, 8192));
    }

    #[test]
    fn prepared_image_has_one_weight_per_pixel() {
        let image = RgbaImage::from_pixel(64, 32, image::Rgba([255, 0, 0, 255]));
        let prepared = prepare_image(&image, key(EllipseFrame::FULL)).unwrap();
        assert_eq!(prepared.width * prepared.height, weights(&prepared).len());
        assert!((prepared.width * prepared.height).abs_diff(1_048_576) < 2_048);
    }

    /// A PNG with the background cut out keeps any color under it.
    #[test]
    fn transparent_parts_ask_for_no_thread() {
        let image = RgbaImage::from_fn(64, 64, |x, _| {
            let hidden = if x % 2 == 0 { 0 } else { 255 };
            image::Rgba([hidden, hidden, hidden, 0])
        });
        for marks in [Marks::Dark, Marks::Light] {
            let key = ImageKey {
                content: Content::Weights(marks),
                ..key(EllipseFrame::FULL)
            };
            let prepared = prepare_image(&image, key).unwrap();
            assert!(weights(&prepared).iter().all(|&w| w == Frac::ZERO));
        }
    }

    #[test]
    fn transparent_parts_take_the_color_of_the_board() {
        let image = RgbaImage::from_fn(64, 64, |x, _| {
            image::Rgba([200, 100, 0, if x < 32 { 0 } else { 255 }])
        });
        let key = ImageKey {
            content: Content::Colors { board: [1, 2, 3] },
            pixels: 64 * 64,
            ..key(EllipseFrame::FULL)
        };
        let Pixels::Colors(colors) = prepare_image(&image, key).unwrap().pixels else {
            panic!("weights instead of colors");
        };
        assert_eq!(colors.buffer().len(), 64 * 64);
        assert_eq!(colors.buffer()[0], [1, 2, 3]);
        assert_eq!(colors.buffer()[63], [200, 100, 0]);
    }

    #[test]
    fn the_prepared_image_follows_the_resolution() {
        let image = RgbaImage::from_pixel(64, 32, image::Rgba([255, 0, 0, 255]));
        for pixels in [2048, 3_000_000] {
            let key = ImageKey {
                frame: EllipseFrame::FULL,
                pixels,
                content: Content::Weights(Marks::Dark),
            };
            let prepared = prepare_image(&image, key).unwrap();
            // The aspect of the crop, up to the rounding of each side.
            assert!(prepared.width.abs_diff(2 * prepared.height) <= 1);
            assert!((prepared.width * prepared.height).abs_diff(pixels) < pixels / 100 + 4);
        }
    }

    /// Reference: the previous pipeline (`resize` with a triangle filter,
    /// then the inverted luma of every pixel).
    fn triangle_weights(rgba: &RgbaImage, width: u32, height: u32) -> Vec<Frac> {
        let resized = imageops::resize(rgba, width, height, imageops::FilterType::Triangle);
        Monochrome::weights_from_image(&resized, Marks::Dark)
    }

    fn mean_abs_diff(a: &[Frac], b: &[Frac]) -> f64 {
        assert_eq!(a.len(), b.len());
        let total: f64 = a
            .iter()
            .zip(b)
            .map(|(a, b)| (a.to_num::<f64>() - b.to_num::<f64>()).abs())
            .sum();
        total / a.len() as f64
    }

    #[test]
    fn a_flat_image_gives_flat_weights() {
        let image = RgbaImage::from_pixel(3000, 1700, image::Rgba([40, 90, 200, 255]));
        let prepared = prepare_image(&image, key(EllipseFrame::FULL)).unwrap();
        let first = weights(&prepared)[0];
        assert!(weights(&prepared).iter().all(|&weight| weight == first));
    }

    #[test]
    fn the_area_average_stays_close_to_the_triangle_filter() {
        // A smooth gradient plus a sharp diagonal edge, downscaled (2048 to
        // 1024) and upscaled (300 to 1024).
        for size in [2048, 300] {
            let image = RgbaImage::from_fn(size, size, |x, y| {
                let ramp = (x * 255 / size) as u8;
                let edge = if x > y { 255 } else { 0 };
                image::Rgba([ramp, edge, ramp / 2 + edge / 2, 255])
            });
            let prepared = prepare_image(&image, key(EllipseFrame::FULL)).unwrap();
            let reference = triangle_weights(&image, prepared.width as u32, prepared.height as u32);
            let diff = mean_abs_diff(weights(&prepared), &reference);
            assert!(diff < 0.01, "size {size}: mean difference {diff}");
        }
    }
}
