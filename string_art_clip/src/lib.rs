use string_art_core::geometry::{Rect, Segment};
use string_art_core::{Decay, Frac, Walk, Scalar, scalar_from_frac};

/// Walks segments on demand with the integer Bresenham line.
///
/// The bounding box of each segment is tested once; fully-inside segments skip
/// the per-pixel bounds test.
#[derive(Clone, Copy, Debug)]
pub struct Clip {
    rect: Rect<usize>,
}

impl Clip {
    pub fn new(rect: Rect<usize>) -> Self {
        Self { rect }
    }

    pub fn rect(&self) -> Rect<usize> {
        self.rect
    }
}

impl Walk for Clip {
    #[inline]
    fn accumulate(&self, _key: usize, segment: &Segment<f32>, weights: &[Frac]) -> Scalar {
        let mut total = Scalar::ZERO;
        let mut count = 0u32;
        self.rect.for_each_pixel_index_in_segment(segment, |index| {
            total += scalar_from_frac(weights[index]);
            count += 1;
        });

        if count > 0 {
            total / Scalar::from_num(count)
        } else {
            Scalar::ZERO
        }
    }

    #[inline]
    fn sum(&self, _key: usize, segment: &Segment<f32>, values: &[Frac]) -> (Scalar, u32) {
        let mut total = Scalar::ZERO;
        let mut count = 0u32;
        self.rect.for_each_pixel_index_in_segment(segment, |index| {
            total += scalar_from_frac(values[index]);
            count += 1;
        });
        (total, count)
    }

    #[inline]
    fn apply_decay(&self, _key: usize, segment: &Segment<f32>, weights: &mut [Frac], decay: Decay) {
        self.rect.for_each_pixel_index_in_segment(segment, |index| {
            let weight = &mut weights[index];
            *weight = decay.compute(*weight);
        });
    }

    #[inline]
    fn for_each_pixel(&self, _key: usize, segment: &Segment<f32>, visit: impl FnMut(usize)) {
        self.rect.for_each_pixel_index_in_segment(segment, visit);
    }
}
