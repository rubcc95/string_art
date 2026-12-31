//! The single-color schedule: one layer drawn a fixed number of times.

use string_art_core::geometry::Rect;
use string_art_core::{ActiveLayer, Frac, Schedule, frac_from_u8};

/// Which part of an image the thread draws.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Marks {
    /// The dark one: a dark thread on a light board.
    #[default]
    Dark,
    /// The light one: a light thread on a dark board.
    Light,
}

/// Draws a single layer of pixel energies `threads` times.
#[derive(Clone, Debug)]
pub struct Monochrome {
    rect: Rect<usize>,
    weights: Vec<Frac>,
    width: f32,
    opacity: f32,
    threads: u32,
}

impl Monochrome {
    /// Builds a monochrome schedule covering `rect` with `weights`.
    ///
    /// # Panics
    /// If `weights.len() != rect.area()`.
    #[inline]
    pub fn new(rect: Rect<usize>, weights: Vec<Frac>, threads: u32) -> Self {
        assert_eq!(weights.len(), rect.area(), "weights must cover rect");
        Self {
            rect,
            weights,
            width: 1.0,
            opacity: 1.0,
            threads,
        }
    }

    /// The same schedule, drawn with a thread `width` pixels wide.
    #[inline]
    pub fn with_width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// The same schedule, drawn with a thread that hides `opacity`, in
    /// `(0, 1]`, of what lies below it. The default, 1, is an opaque one.
    ///
    /// # Panics
    /// If `opacity` is not in `(0, 1]`.
    #[inline]
    pub fn with_opacity(mut self, opacity: f32) -> Self {
        assert!(opacity > 0. && opacity <= 1., "opacity in (0, 1]");
        self.opacity = opacity;
        self
    }

    /// The same schedule, yielding `threads` steps.
    #[inline]
    pub fn with_threads(mut self, threads: u32) -> Self {
        self.threads = threads;
        self
    }

    /// Number of threads the schedule yields from now on.
    pub fn set_threads(&mut self, threads: u32) {
        self.threads = threads;
    }

    #[inline]
    pub fn threads(&self) -> u32 {
        self.threads
    }

    /// Remaining energy of every pixel, row-major.
    #[inline]
    pub fn weights(&self) -> &[Frac] {
        &self.weights
    }

    /// Width of the thread, in pixels.
    #[inline]
    pub fn width(&self) -> f32 {
        self.width
    }

    /// How much of what lies below it the thread hides, in `(0, 1]`.
    #[inline]
    pub fn opacity(&self) -> f32 {
        self.opacity
    }

    /// Energy of every pixel, row-major: its luma for [`Marks::Light`], the
    /// inverted one for [`Marks::Dark`]. A transparent pixel shows the board, so
    /// it asks for no thread.
    #[cfg(feature = "image")]
    pub fn weights_from_image(
        image: &impl image::GenericImageView<Pixel: image::Pixel<Subpixel = u8>>,
        marks: Marks,
    ) -> Vec<Frac> {
        image
            .pixels()
            .map(|(_, _, pixel)| weight_of(pixel, marks))
            .collect()
    }

    /// Same as [`Self::weights_from_image`], but the buffer is reserved with
    /// `try_reserve_exact`: if the allocator refuses, it returns the error
    /// instead of aborting (which on wasm kills the thread).
    #[cfg(feature = "image")]
    pub fn try_weights_from_image(
        image: &impl image::GenericImageView<Pixel: image::Pixel<Subpixel = u8>>,
        marks: Marks,
    ) -> Result<Vec<Frac>, std::collections::TryReserveError> {
        let (width, height) = image.dimensions();
        let len = (width as usize).saturating_mul(height as usize);
        let mut weights = Vec::new();
        weights.try_reserve_exact(len)?;
        weights.extend(image.pixels().map(|(_, _, pixel)| weight_of(pixel, marks)));
        Ok(weights)
    }

    /// Builds a monochrome schedule whose thread draws the `marks` of `image`
    /// (see [`Self::weights_from_image`]).
    #[cfg(feature = "image")]
    pub fn from_image(
        image: &impl image::GenericImageView<Pixel: image::Pixel<Subpixel = u8>>,
        marks: Marks,
        threads: u32,
    ) -> Self {
        let (width, height) = image.dimensions();
        Self::new(
            Rect::new(height as usize, width as usize),
            Self::weights_from_image(image, marks),
            threads,
        )
    }
}

impl Schedule for Monochrome {
    type Plane = Vec<Frac>;

    #[inline]
    fn rect(&self) -> Rect<usize> {
        self.rect
    }

    #[inline]
    fn layers(&self) -> impl ExactSizeIterator<Item = (&Vec<Frac>, f32)> {
        core::iter::once((&self.weights, self.width))
    }

    #[inline]
    fn opacity(&self, _: usize) -> f32 {
        self.opacity
    }

    #[inline]
    fn next(
        &mut self,
        _: impl FnMut(usize, &Vec<Frac>),
    ) -> Option<ActiveLayer<'_, Vec<Frac>>> {
        let threads = self.threads.checked_sub(1)?;
        self.threads = threads;
        Some(ActiveLayer {
            index: 0,
            width: self.width,
            plane: &mut self.weights,
        })
    }

    #[inline]
    fn remaining(&self) -> Option<usize> {
        Some(self.threads as usize)
    }
}

/// Energy of one pixel: the pixels that `marks` asks for carry the most.
#[cfg(feature = "image")]
#[inline]
fn weight_of<P: image::Pixel<Subpixel = u8>>(mut pixel: P, marks: Marks) -> Frac {
    if marks == Marks::Dark {
        pixel.invert();
    }
    let [luma, alpha] = pixel.to_luma_alpha().0;
    match alpha {
        u8::MAX => frac_from_u8(luma),
        _ => frac_from_u8(luma) * frac_from_u8(alpha),
    }
}

#[cfg(all(test, feature = "image"))]
mod tests {
    use super::*;

    fn sample() -> image::RgbaImage {
        image::RgbaImage::from_fn(7, 5, |x, y| {
            image::Rgba([(x * 37) as u8, (y * 51) as u8, (x * y * 13) as u8, 200])
        })
    }

    #[test]
    fn try_weights_match_weights() {
        let image = sample();
        for marks in [Marks::Dark, Marks::Light] {
            let weights = Monochrome::weights_from_image(&image, marks);
            let try_weights = Monochrome::try_weights_from_image(&image, marks).unwrap();
            assert_eq!(weights, try_weights);
            assert_eq!(try_weights.capacity(), 7 * 5);
        }
    }

    #[test]
    fn dark_is_the_inverted_luma() {
        let image = image::GrayImage::from_raw(3, 1, vec![0, 100, 255]).unwrap();
        assert_eq!(
            Monochrome::weights_from_image(&image, Marks::Dark),
            [255, 155, 0].map(frac_from_u8)
        );
    }

    #[test]
    fn transparent_pixels_ask_for_no_thread() {
        let image = image::RgbaImage::from_fn(3, 1, |x, _| {
            image::Rgba([[0, 0, 0, 0], [255, 255, 255, 0], [0, 0, 0, 128]][x as usize])
        });
        for marks in [Marks::Dark, Marks::Light] {
            let weights = Monochrome::weights_from_image(&image, marks);
            assert_eq!(weights[..2], [Frac::ZERO; 2]);
        }
        let half = Monochrome::weights_from_image(&image, Marks::Dark)[2];
        assert!((half.to_num::<f64>() - 128. / 255.).abs() < 1e-6);
    }

    #[test]
    fn light_is_dark_on_the_negative() {
        let image = sample();
        let mut negative = image.clone();
        image::imageops::invert(&mut negative);
        assert_eq!(
            Monochrome::weights_from_image(&image, Marks::Light),
            Monochrome::weights_from_image(&negative, Marks::Dark)
        );
    }

    #[test]
    fn the_opacity_reaches_the_schedule() {
        let schedule = Monochrome::from_image(&sample(), Marks::Dark, 1);
        assert_eq!(Schedule::opacity(&schedule, 0), 1.);
        let schedule = schedule.with_opacity(0.4);
        assert_eq!(Schedule::opacity(&schedule, 0), 0.4);
    }
}
