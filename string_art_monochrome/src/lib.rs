//! The single-color schedule: one black layer drawn a fixed number of times.

use string_art_core::geometry::Rect;
use string_art_core::{ActiveLayer, Frac, Schedule, frac_from_u8};

/// Draws a single layer of pixel energies `threads` times.
#[derive(Clone, Debug)]
pub struct Monochrome {
    rect: Rect<usize>,
    weights: Vec<Frac>,
    width: f32,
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
            threads,
        }
    }

    /// The same schedule, drawn with a thread `width` pixels wide.
    #[inline]
    pub fn with_width(mut self, width: f32) -> Self {
        self.width = width;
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

    /// Inverted luma of every pixel, in row-major order.
    #[cfg(feature = "image")]
    pub fn weights_from_image(
        image: &impl image::GenericImageView<Pixel: image::Pixel<Subpixel = u8>>,
    ) -> Vec<Frac> {
        image
            .pixels()
            .map(|(_, _, pixel)| weight_of(pixel))
            .collect()
    }

    /// Same as [`Self::weights_from_image`], but the buffer is reserved with
    /// `try_reserve_exact`: if the allocator refuses, it returns the error
    /// instead of aborting (which on wasm kills the thread).
    #[cfg(feature = "image")]
    pub fn try_weights_from_image(
        image: &impl image::GenericImageView<Pixel: image::Pixel<Subpixel = u8>>,
    ) -> Result<Vec<Frac>, std::collections::TryReserveError> {
        let (width, height) = image.dimensions();
        let len = (width as usize).saturating_mul(height as usize);
        let mut weights = Vec::new();
        weights.try_reserve_exact(len)?;
        weights.extend(image.pixels().map(|(_, _, pixel)| weight_of(pixel)));
        Ok(weights)
    }

    /// Builds a monochrome schedule from `image`, inverted luma, row-major.
    #[cfg(feature = "image")]
    pub fn from_image(
        image: &impl image::GenericImageView<Pixel: image::Pixel<Subpixel = u8>>,
        threads: u32,
    ) -> Self {
        let (width, height) = image.dimensions();
        Self::new(
            Rect::new(height as usize, width as usize),
            Self::weights_from_image(image),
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

/// Inverted luma of one pixel: dark pixels carry the most energy.
#[cfg(feature = "image")]
#[inline]
fn weight_of<P: image::Pixel<Subpixel = u8>>(mut pixel: P) -> Frac {
    pixel.invert();
    let [luma] = pixel.to_luma().0;
    frac_from_u8(luma)
}

#[cfg(all(test, feature = "image"))]
mod tests {
    use super::*;

    #[test]
    fn try_weights_match_weights() {
        let image = image::RgbaImage::from_fn(7, 5, |x, y| {
            image::Rgba([(x * 37) as u8, (y * 51) as u8, (x * y * 13) as u8, 200])
        });
        let weights = Monochrome::weights_from_image(&image);
        let try_weights = Monochrome::try_weights_from_image(&image).unwrap();
        assert_eq!(weights, try_weights);
        assert_eq!(try_weights.capacity(), 7 * 5);
    }
}
