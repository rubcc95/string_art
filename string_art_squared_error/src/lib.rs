//! Squared-error criteria for string_art: [`SquaredError`] and its length-weighted
//! variant [`SquaredErrorAlpha`].
//!
//! If a thread crosses a pixel with remaining energy `r`, the squared residual
//! drops by `Δ = r² − f(r)²`. `Δ` depends only on `r` and the decay, so the
//! criterion keeps one `Δ` per pixel and the search just sums it.
//!
//! A pixel the thread covers only in part (an anti-aliased walker) drops by
//! less. With `q = f(r)` and `d` what the uncovered part keeps of `r − q`, the
//! pixel ends at `q + d` and `Δ = (r² − q²) − d·(2q + d)`: the table, corrected
//! by a term that is zero for a pixel covered whole. Without anti-aliasing the
//! correction folds away and the search only reads the table.

use string_art_core::geometry::Rect;
use string_art_core::{Coverage, Criterion, Decay, Frac, Plane, Scalar, scalar_from_frac};

/// Reduction of the squared error: `Σ r² − f(r)²` along the line.
///
/// Favors long lines: it rewards area times deficit.
#[derive(Clone, Copy, Debug, Default)]
pub struct SquaredError;

/// State of [`SquaredError`] for one layer.
#[derive(Clone, Debug)]
pub struct ReductionScores {
    /// `r² − f(r)²` of every pixel, kept up to date.
    reductions: Vec<Frac>,
    decay: Decay,
}

impl ReductionScores {
    /// `Δ` of `pixel`, corrected for `coverage`. The plane is only read for a
    /// pixel not covered whole: without anti-aliasing the search reads the
    /// table alone, with a single bounds check.
    #[inline(always)]
    fn delta<P: Plane>(&self, plane: &P, pixel: usize, coverage: Coverage) -> Frac {
        let full = self.reductions[pixel];
        if coverage.is_full() {
            full
        } else {
            correct(full, self.decay, plane.get(pixel), coverage)
        }
    }

    #[inline(always)]
    fn update(&mut self, pixel: usize, weight: Frac) {
        self.reductions[pixel] = reduction(self.decay, weight);
    }
}

impl Criterion for SquaredError {
    type State = ReductionScores;
    type Acc = Scalar;
    type Score = Scalar;

    fn init<P: Plane>(&self, _rect: Rect<usize>, plane: &P, decay: Decay) -> ReductionScores {
        ReductionScores {
            reductions: reductions(plane, decay),
            decay,
        }
    }

    #[inline(always)]
    fn add<P: Plane>(
        &self,
        scores: &ReductionScores,
        total: &mut Scalar,
        plane: &P,
        pixel: usize,
        coverage: Coverage,
    ) {
        *total += scalar_from_frac(scores.delta(plane, pixel, coverage));
    }

    #[inline(always)]
    fn finish(&self, _: &ReductionScores, total: Scalar) -> Scalar {
        total
    }

    #[inline(always)]
    fn update(&self, scores: &mut ReductionScores, pixel: usize, weight: Frac) {
        scores.update(pixel, weight);
    }
}

/// Reduction of the squared error divided by `L^α`, where `L` is the number of
/// pixels of the line.
///
/// * `α = 0`: same choices as `SquaredError` (coverage).
/// * `α = 1`: mean reduction per pixel, close to `Mean` (local detail).
///
/// It costs one table lookup and one multiplication per candidate, not per
/// pixel. For `α = 0` use `SquaredError`, which skips them.
#[derive(Clone, Copy, Debug)]
pub struct SquaredErrorAlpha {
    alpha: f64,
}

impl SquaredErrorAlpha {
    /// `alpha` is clamped to `[0, 1]`; NaN becomes 0.
    pub fn new(alpha: f64) -> Self {
        let alpha = if alpha.is_nan() {
            0.
        } else {
            alpha.clamp(0., 1.)
        };
        Self { alpha }
    }

    pub fn alpha(&self) -> f64 {
        self.alpha
    }

    fn factor(&self, len: usize) -> f64 {
        if len == 0 {
            0.
        } else {
            (len as f64).powf(-self.alpha)
        }
    }
}

/// State of [`SquaredErrorAlpha`] for one layer.
#[derive(Clone, Debug)]
pub struct AlphaScores {
    scores: ReductionScores,
    /// `L^-α` for every length a line inside the rectangle can have.
    factors: Vec<f64>,
}

/// `Σ Δ` along a candidate and the number of pixels visited.
#[derive(Clone, Copy, Debug, Default)]
pub struct AlphaAcc {
    total: Scalar,
    len: u32,
}

impl Criterion for SquaredErrorAlpha {
    type State = AlphaScores;
    type Acc = AlphaAcc;
    /// Bits of a non-negative, finite `f64`, which sort like the value.
    type Score = u64;

    fn init<P: Plane>(&self, rect: Rect<usize>, plane: &P, decay: Decay) -> AlphaScores {
        // A line visits at most one pixel per step along its major axis.
        let max_len = rect.width.max(rect.height);
        AlphaScores {
            scores: SquaredError.init(rect, plane, decay),
            factors: (0..=max_len).map(|len| self.factor(len)).collect(),
        }
    }

    #[inline(always)]
    fn add<P: Plane>(
        &self,
        state: &AlphaScores,
        acc: &mut AlphaAcc,
        plane: &P,
        pixel: usize,
        coverage: Coverage,
    ) {
        acc.total += scalar_from_frac(state.scores.delta(plane, pixel, coverage));
        acc.len += 1;
    }

    #[inline(always)]
    fn finish(&self, state: &AlphaScores, acc: AlphaAcc) -> u64 {
        let factor = match state.factors.get(acc.len as usize) {
            Some(&factor) => factor,
            None => self.factor(acc.len as usize),
        };
        // `total < L · 2^32`, so the conversion is exact while the longest
        // line has fewer than 2^21 pixels.
        (acc.total.to_bits() as f64 * factor).to_bits()
    }

    #[inline(always)]
    fn update(&self, state: &mut AlphaScores, pixel: usize, weight: Frac) {
        state.scores.update(pixel, weight);
    }
}

/// `r² − f(r)²`, the drop of the squared residual when a thread crosses a pixel
/// with remaining energy `r`.
#[inline]
pub fn reduction(decay: Decay, weight: Frac) -> Frac {
    let after = decay.compute(weight);
    (weight * weight).saturating_sub(after * after)
}

/// [`reduction`] for a thread that covers only `coverage` of the pixel.
#[inline]
pub fn reduction_covered(decay: Decay, weight: Frac, coverage: Coverage) -> Frac {
    correct(reduction(decay, weight), decay, weight, coverage)
}

/// `full`, the reduction of a pixel covered whole, corrected for `coverage`:
/// `full − d·(2q + d)`, where `q = f(r)` and `d` is what the uncovered part
/// keeps of `r − q`. It is `full` itself for [`Coverage::FULL`].
#[inline(always)]
fn correct(full: Frac, decay: Decay, weight: Frac, coverage: Coverage) -> Frac {
    let after = decay.compute(weight);
    let kept = coverage.left_out(weight - after);
    let lost = scalar_from_frac(kept * after) * 2 + scalar_from_frac(kept * kept);
    Frac::from_bits(scalar_from_frac(full).saturating_sub(lost).to_bits() as u32)
}

fn reductions<P: Plane>(plane: &P, decay: Decay) -> Vec<Frac> {
    (0..plane.len())
        .map(|pixel| reduction(decay, plane.get(pixel)))
        .collect()
}
