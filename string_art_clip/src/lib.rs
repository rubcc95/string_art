use string_art_core::geometry::{Line, Raster, Rect, Segment};
use string_art_core::{Decay, Frac, Scalar, Walk, scalar_from_frac};

/// Walks segments on demand.
///
/// The pixels come from its [`Raster`]. The default, [`Line`], is the integer
/// Bresenham line: the bounding box of each segment is tested once, and
/// fully-inside segments skip the per-pixel bounds test. With an anti-aliasing
/// raster such as `Strip` every pixel is weighed by the coverage of a thread of
/// the width the computation asks for.
#[derive(Clone, Copy, Debug)]
pub struct Clip<R = Line> {
    rect: Rect<usize>,
    raster: R,
}

impl Clip {
    pub fn new(rect: Rect<usize>) -> Self {
        Self { rect, raster: Line }
    }
}

impl<R: Raster> Clip<R> {
    pub fn with_raster(rect: Rect<usize>, raster: R) -> Self {
        Self { rect, raster }
    }

    pub fn rect(&self) -> Rect<usize> {
        self.rect
    }

    pub fn raster(&self) -> &R {
        &self.raster
    }
}

impl<R: Raster> Walk for Clip<R> {
    const ANTIALIASED: bool = R::ANTIALIASED;

    #[inline]
    fn accumulate(
        &self,
        _key: usize,
        segment: &Segment<f32>,
        width: f32,
        weights: &[Frac],
    ) -> Scalar {
        let shape = self.raster.shape(segment, width);
        let mut total = Scalar::ZERO;
        if R::ANTIALIASED {
            let mut mass = Scalar::ZERO;
            self.raster
                .for_each(&self.rect, segment, &shape, |index, coverage| {
                    let coverage = Frac::from_bits(coverage);
                    total += scalar_from_frac(weights[index] * coverage);
                    mass += scalar_from_frac(coverage);
                });
            if mass > Scalar::ZERO {
                total / mass
            } else {
                Scalar::ZERO
            }
        } else {
            let mut count = 0u32;
            self.raster
                .for_each(&self.rect, segment, &shape, |index, _| {
                    total += scalar_from_frac(weights[index]);
                    count += 1;
                });

            if count > 0 {
                total / Scalar::from_num(count)
            } else {
                Scalar::ZERO
            }
        }
    }

    #[inline]
    fn sum(
        &self,
        _key: usize,
        segment: &Segment<f32>,
        width: f32,
        values: &[Frac],
    ) -> (Scalar, u32) {
        let shape = self.raster.shape(segment, width);
        let mut total = Scalar::ZERO;
        let mut count = 0u32;
        if R::ANTIALIASED {
            self.raster
                .for_each(&self.rect, segment, &shape, |index, coverage| {
                    let coverage = Frac::from_bits(coverage);
                    if coverage > Frac::ZERO {
                        total += scalar_from_frac(values[index] * coverage);
                        count += 1;
                    }
                });
        } else {
            self.raster
                .for_each(&self.rect, segment, &shape, |index, _| {
                    total += scalar_from_frac(values[index]);
                    count += 1;
                });
        }
        (total, count)
    }

    #[inline]
    fn sum_by(
        &self,
        _key: usize,
        segment: &Segment<f32>,
        width: f32,
        values: &[Frac],
        map: impl Fn(Frac, Frac) -> Frac,
    ) -> (Scalar, u32) {
        let shape = self.raster.shape(segment, width);
        let mut total = Scalar::ZERO;
        let mut count = 0u32;
        self.raster
            .for_each(&self.rect, segment, &shape, |index, coverage| {
                let coverage = if R::ANTIALIASED {
                    Frac::from_bits(coverage)
                } else {
                    Frac::MAX
                };
                if !R::ANTIALIASED || coverage > Frac::ZERO {
                    total += scalar_from_frac(map(values[index], coverage));
                    count += 1;
                }
            });
        (total, count)
    }

    #[inline]
    fn apply_decay(
        &self,
        _key: usize,
        segment: &Segment<f32>,
        width: f32,
        weights: &mut [Frac],
        decay: Decay,
    ) {
        let shape = self.raster.shape(segment, width);
        if R::ANTIALIASED {
            self.raster
                .for_each(&self.rect, segment, &shape, |index, coverage| {
                    let weight = &mut weights[index];
                    *weight = decay.compute_covered(*weight, Frac::from_bits(coverage));
                });
        } else {
            self.raster
                .for_each(&self.rect, segment, &shape, |index, _| {
                    let weight = &mut weights[index];
                    *weight = decay.compute(*weight);
                });
        }
    }

    #[inline]
    fn for_each_pixel(
        &self,
        _key: usize,
        segment: &Segment<f32>,
        width: f32,
        mut visit: impl FnMut(usize, Frac),
    ) {
        let shape = self.raster.shape(segment, width);
        self.raster
            .for_each(&self.rect, segment, &shape, |index, coverage| {
                if R::ANTIALIASED {
                    let coverage = Frac::from_bits(coverage);
                    if coverage > Frac::ZERO {
                        visit(index, coverage);
                    }
                } else {
                    visit(index, Frac::MAX);
                }
            });
    }
}
