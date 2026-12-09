use std::iter::FusedIterator;

use string_art_color::Color;
use string_art_core::computation::{ColorMap, Pipeline};
use string_art_core::{Frac, frac_from_u8};

pub struct Monochrome<A> {
    map: ColorMap<A, Black>,
    threads: u32,
}

impl<A> Monochrome<A> {
    pub fn weights(&self) -> &[Frac] {
        &self.map.weights
    }

    /// Number of threads the pipeline yields.
    pub fn set_threads(&mut self, threads: u32) {
        self.threads = threads;
    }

    pub fn threads(&self) -> u32 {
        self.threads
    }

    /// Inverted luma of every pixel, in row-major order.
    ///
    /// Kept separate from [`Self::from_image`] so the same conversion can be
    /// reused when the pixel buffer is prepared in the background.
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
}

/// Inverted luma of one pixel: dark pixels carry the most energy.
#[cfg(feature = "image")]
#[inline]
fn weight_of<P: image::Pixel<Subpixel = u8>>(mut pixel: P) -> Frac {
    pixel.invert();
    let [luma] = pixel.to_luma().0;
    frac_from_u8(luma)
}

impl<A: Default> Monochrome<A> {
    #[inline]
    pub fn new(anchor: A, weights: Vec<Frac>, threads: u32) -> Self {
        Self {
            map: ColorMap {
                anchor,
                weights,
                color: Black,
            },
            threads,
        }
    }

    #[cfg(feature = "image")]
    pub fn from_image(
        image: &impl image::GenericImageView<Pixel: image::Pixel<Subpixel = u8>>,
        threads: u32,
    ) -> Self {
        Self {
            map: ColorMap {
                anchor: A::default(),
                color: Black,
                weights: Self::weights_from_image(image),
            },
            threads,
        }
    }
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

#[derive(Clone, Copy)]
pub struct MonochromeIndex;

impl Into<usize> for MonochromeIndex {
    fn into(self) -> usize {
        0
    }
}

impl std::fmt::Display for MonochromeIndex {
    fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        Ok(())
    }
}

impl<A> Iterator for Monochrome<A> {
    type Item = MonochromeIndex;
    fn next(&mut self) -> Option<Self::Item> {
        self.threads.checked_sub(1).map(|val| {
            self.threads = val;
            MonochromeIndex
        })
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        let s = self.threads as usize;
        (s, Some(s))
    }
}

impl<A> FusedIterator for Monochrome<A> {}
impl<A> ExactSizeIterator for Monochrome<A> {
    fn len(&self) -> usize {
        self.threads as usize
    }
}

impl<A: Clone> Pipeline for Monochrome<A> {
    type Anchor = A;
    type Color = Black;
    type Index = MonochromeIndex;

    fn color_map(&self, _: &Self::Index) -> &ColorMap<A, Black> {
        &self.map
    }
    fn color_map_mut(&mut self, _: &Self::Index) -> &mut ColorMap<A, Black> {
        &mut self.map
    }
    fn color_maps(&self) -> &[ColorMap<A, Black>] {
        core::slice::from_ref(&self.map)
    }
    fn color_maps_mut(&mut self) -> &mut [ColorMap<A, Black>] {
        core::slice::from_mut(&mut self.map)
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
        let weights = Monochrome::<()>::weights_from_image(&image);
        let try_weights = Monochrome::<()>::try_weights_from_image(&image).unwrap();
        assert_eq!(weights, try_weights);
        assert_eq!(try_weights.capacity(), 7 * 5);
    }
}
