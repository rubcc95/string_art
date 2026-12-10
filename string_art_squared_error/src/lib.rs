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

use string_art_core::geometry::{Rect, Segment};
use string_art_core::{Coverage, Criterion, Decay, Frac, Scalar, Walk, scalar_from_frac};

/// Reduction of the squared error: `Σ r² − f(r)²` along the line.
///
/// Favors long lines: it rewards area times deficit.
#[derive(Clone, Copy, Debug, Default)]
pub struct SquaredError;

/// State of [`SquaredError`] for one color map.
#[derive(Clone, Debug)]
pub struct ReductionScores {
    /// `r² − f(r)²` of every pixel, kept up to date.
    reductions: Vec<Frac>,
    decay: Decay,
}

impl Criterion for SquaredError {
    type Scores = ReductionScores;
    type Score = Scalar;

    fn init(&self, _rect: Rect<usize>, weights: &[Frac], decay: Decay) -> ReductionScores {
        ReductionScores {
            reductions: reductions(weights, decay),
            decay,
        }
    }

    #[inline]
    fn score<W: Walk>(
        &self,
        walk: &W,
        key: usize,
        segment: &Segment<f32>,
        width: f32,
        weights: &[Frac],
        scores: &ReductionScores,
    ) -> Scalar {
        sum_reductions(
            walk,
            key,
            segment,
            width,
            weights,
            &scores.reductions,
            scores.decay,
        )
        .0
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn apply<W: Walk>(
        &self,
        walk: &W,
        key: usize,
        segment: &Segment<f32>,
        width: f32,
        weights: &mut [Frac],
        scores: &mut ReductionScores,
        decay: Decay,
    ) {
        apply_scores::<W>(
            walk,
            key,
            segment,
            width,
            weights,
            &mut scores.reductions,
            decay,
        );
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

/// State of [`SquaredErrorAlpha`] for one color map.
#[derive(Clone, Debug)]
pub struct AlphaScores {
    reductions: Vec<Frac>,
    decay: Decay,
    /// `L^-α` for every length a line inside the rectangle can have.
    factors: Vec<f64>,
}

impl Criterion for SquaredErrorAlpha {
    type Scores = AlphaScores;
    /// Bits of a non-negative, finite `f64`, which sort like the value.
    type Score = u64;

    fn init(&self, rect: Rect<usize>, weights: &[Frac], decay: Decay) -> AlphaScores {
        // A line visits at most one pixel per step along its major axis.
        let max_len = rect.width.max(rect.height);
        AlphaScores {
            reductions: reductions(weights, decay),
            decay,
            factors: (0..=max_len).map(|len| self.factor(len)).collect(),
        }
    }

    #[inline]
    fn score<W: Walk>(
        &self,
        walk: &W,
        key: usize,
        segment: &Segment<f32>,
        width: f32,
        weights: &[Frac],
        scores: &AlphaScores,
    ) -> u64 {
        let (total, len) = sum_reductions(
            walk,
            key,
            segment,
            width,
            weights,
            &scores.reductions,
            scores.decay,
        );
        let factor = match scores.factors.get(len as usize) {
            Some(&factor) => factor,
            None => self.factor(len as usize),
        };
        // `total < L · 2^32`, so the conversion is exact while the longest
        // line has fewer than 2^21 pixels.
        (total.to_bits() as f64 * factor).to_bits()
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn apply<W: Walk>(
        &self,
        walk: &W,
        key: usize,
        segment: &Segment<f32>,
        width: f32,
        weights: &mut [Frac],
        scores: &mut AlphaScores,
        decay: Decay,
    ) {
        apply_scores::<W>(
            walk,
            key,
            segment,
            width,
            weights,
            &mut scores.reductions,
            decay,
        );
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

fn reductions(weights: &[Frac], decay: Decay) -> Vec<Frac> {
    weights
        .iter()
        .map(|&weight| reduction(decay, weight))
        .collect()
}

/// `Σ Δ` along `segment` and the number of pixels visited. A pixel covered
/// whole reads its `Δ` from the table; one covered in part corrects it.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn sum_reductions<W: Walk>(
    walk: &W,
    key: usize,
    segment: &Segment<f32>,
    width: f32,
    weights: &[Frac],
    reductions: &[Frac],
    decay: Decay,
) -> (Scalar, u32) {
    let mut total = Scalar::ZERO;
    let mut len = 0u32;
    walk.for_each(key, segment, width, |index, coverage| {
        let delta = correct(reductions[index], decay, weights[index], coverage);
        total += scalar_from_frac(delta);
        len += 1;
    });
    (total, len)
}

/// Applies the chosen line and keeps the table of reductions in sync.
#[inline]
#[allow(clippy::too_many_arguments)]
fn apply_scores<W: Walk>(
    walk: &W,
    key: usize,
    segment: &Segment<f32>,
    width: f32,
    weights: &mut [Frac],
    reductions: &mut [Frac],
    decay: Decay,
) {
    walk.for_each(key, segment, width, |index, coverage| {
        let weight = decay.apply(weights[index], coverage);
        weights[index] = weight;
        reductions[index] = reduction(decay, weight);
    });
}
