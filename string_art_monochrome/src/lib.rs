//! The single-color schedule: one black layer drawn a fixed number of times.

use string_art_color::Color;
use string_art_core::geometry::Rect;
use string_art_core::{Canvas, Frac, Layer, Layers, RectAreaError, Schedule, frac_from_u8};

/// Draws the only layer `threads` times.
#[derive(Clone, Copy, Debug)]
pub struct Monochrome {
    threads: u32,
}

impl Monochrome {
    #[inline]
    pub fn new(threads: u32) -> Self {
        Self { threads }
    }

    /// Number of threads the schedule yields from now on.
    pub fn set_threads(&mut self, threads: u32) {
        self.threads = threads;
    }

    pub fn threads(&self) -> u32 {
        self.threads
    }

    /// The black layer of `weights`.
    #[inline]
    pub fn layer(weights: Vec<Frac>) -> Layer<Black> {
        Layer::new(Black, weights)
    }

    /// The layers of a monochrome computation: the black layer of `weights`,
    /// which must cover `rect`.
    pub fn layers(rect: Rect<usize>, weights: Vec<Frac>) -> Result<Layers<Black>, RectAreaError> {
        Layers::new(rect, [Self::layer(weights)])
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

    /// The layers of `image`, inverted luma, row-major.
    #[cfg(feature = "image")]
    pub fn layers_from_image(
        image: &impl image::GenericImageView<Pixel: image::Pixel<Subpixel = u8>>,
    ) -> Layers<Black> {
        let (width, height) = image.dimensions();
        Self::layers(
            Rect::new(height as usize, width as usize),
            Self::weights_from_image(image),
        )
        .expect("an image covers its own rectangle")
    }
}

impl Schedule for Monochrome {
    #[inline]
    fn next(&mut self, _: &mut Canvas<'_>) -> Option<usize> {
        self.threads.checked_sub(1).map(|threads| {
            self.threads = threads;
            0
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

#[derive(Debug, Clone, Copy, Default)]
pub struct Black;

impl Color for Black {
    type Unit = u8;
    #[inline]
    fn r(&self) -> u8 {
        0
    }
    #[inline]
    fn g(&self) -> u8 {
        0
    }
    #[inline]
    fn b(&self) -> u8 {
        0
    }
}

impl core::fmt::Display for Black {
    fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        Ok(())
    }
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
