//! The part of the source image the computation works on.

use image::{GenericImageView, Luma, Pixel as _, Rgba, RgbaImage, imageops};
use string_art::{Frac, Marks, Monochrome};

use crate::memory::{self, Lease};

use super::super::ellipse::EllipseFrame;
use super::job::{PrepareError, out_of_memory};

/// The cropped and rescaled image, reduced to the weights the computation needs.
pub struct PreparedImage {
    pub width: usize,
    pub height: usize,
    pub weights: Vec<Frac>,
    /// Budget share of `weights`.
    pub(super) _lease: Lease<'static>,
}

/// What a prepared image depends on: the crop, the resolution and the part of
/// it the thread draws.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ImageKey {
    pub frame: EllipseFrame,
    /// Pixels of the prepared image, up to rounding.
    pub pixels: usize,
    pub marks: Marks,
}

/// Crops `key.frame` out of the source image and rescales it to about
/// `key.pixels` pixels, keeping the aspect of the crop. It may enlarge it.
///
/// The only buffers it allocates are the rescaled grey image (one byte per
/// output pixel, released before returning) and the weights, which are
/// reserved with `try_reserve`. The crop is a view and the rescale reads it
/// pixel by pixel, so nothing proportional to the source size is allocated.
pub fn prepare_image(rgba: &RgbaImage, key: ImageKey) -> Result<PreparedImage, PrepareError> {
    let (x, y, width, height) = crop_rect(key.frame, rgba.width(), rgba.height());
    let (out_width, out_height) = target_size(width, height, key.pixels);
    let pixels = out_width as usize * out_height as usize;

    let peak = pixels.saturating_mul(1 + size_of::<Frac>());
    let mut lease = memory::try_lease(peak).ok_or_else(|| out_of_memory(peak))?;

    // Area average (`thumbnail`) instead of `resize`: it writes straight into
    // the output, without the f32 RGBA intermediate `resize` allocates (up to
    // ~64 MB for a 4096 px crop). It also enlarges, close to a triangle
    // filter (see the tests).
    let cropped = imageops::crop_imm(rgba, x, y, width, height);
    let view = LumaView {
        image: &*cropped,
        board: match key.marks {
            Marks::Dark => u8::MAX,
            Marks::Light => 0,
        },
    };
    let luma = imageops::thumbnail(&view, out_width, out_height);
    let weights =
        Monochrome::try_weights_from_image(&luma, key.marks).map_err(|_| out_of_memory(peak))?;
    drop(luma);
    lease.shrink_to(weights.len() * size_of::<Frac>());

    Ok(PreparedImage {
        width: out_width as usize,
        height: out_height as usize,
        weights,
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
        let (luma, alpha) = (u32::from(pixel.to_luma()[0]), u32::from(pixel[3]));
        let over = luma * alpha + u32::from(self.board) * (255 - alpha);
        Luma([((over + 127) / 255) as u8])
    }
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
            marks: Marks::Dark,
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
        assert_eq!(prepared.width * prepared.height, prepared.weights.len());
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
                marks,
                ..key(EllipseFrame::FULL)
            };
            let prepared = prepare_image(&image, key).unwrap();
            assert!(prepared.weights.iter().all(|&w| w == Frac::ZERO));
        }
    }

    #[test]
    fn the_prepared_image_follows_the_resolution() {
        let image = RgbaImage::from_pixel(64, 32, image::Rgba([255, 0, 0, 255]));
        for pixels in [2048, 3_000_000] {
            let key = ImageKey {
                frame: EllipseFrame::FULL,
                pixels,
                marks: Marks::Dark,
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
        let first = prepared.weights[0];
        assert!(prepared.weights.iter().all(|&weight| weight == first));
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
            let diff = mean_abs_diff(&prepared.weights, &reference);
            assert!(diff < 0.01, "size {size}: mean difference {diff}");
        }
    }
}
