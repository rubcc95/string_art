//! Squared-error criteria for string_art: [`SquaredError`] and its length-weighted
//! variant [`SquaredErrorAlpha`].
//!
//! If a thread crosses a pixel with remaining energy `r`, the squared residual
//! drops by `Δ = r² − f(r)²`. `Δ` depends only on `r` and the decay, so the
//! criterion keeps one `Δ` per pixel and the search just sums it.
//!
//! With an anti-aliasing walker (`Walk::ANTIALIASED`) `Δ` also depends on the
//! coverage of the pixel, so there is no table to sum: the search computes it
//! from the remaining energy and the coverage of every pixel. The walkers that
//! do not anti-alias never take that path, and keep the table.

use string_art_core::geometry::{Rect, Segment};
use string_art_core::{Criterion, Decay, Frac, Scalar, Walk};

/// Reduction of the squared error: `Σ r² − f(r)²` along the line.
///
/// Favors long lines: it rewards area times deficit.
#[derive(Clone, Copy, Debug, Default)]
pub struct SquaredError;

/// State of [`SquaredError`] for one color map.
#[derive(Clone, Debug)]
pub struct ReductionScores {
    /// `r² − f(r)²` of every pixel, kept up to date for the walkers that do not
    /// anti-alias.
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
        if W::ANTIALIASED {
            let decay = scores.decay;
            walk.sum_by(key, segment, width, weights, |weight, coverage| {
                reduction_covered(decay, weight, coverage)
            })
            .0
        } else {
            walk.sum(key, segment, width, &scores.reductions).0
        }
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
        let (total, len) = if W::ANTIALIASED {
            let decay = scores.decay;
            walk.sum_by(key, segment, width, weights, |weight, coverage| {
                reduction_covered(decay, weight, coverage)
            })
        } else {
            walk.sum(key, segment, width, &scores.reductions)
        };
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
pub fn reduction_covered(decay: Decay, weight: Frac, coverage: Frac) -> Frac {
    let after = decay.compute_covered(weight, coverage);
    (weight * weight).saturating_sub(after * after)
}

fn reductions(weights: &[Frac], decay: Decay) -> Vec<Frac> {
    weights
        .iter()
        .map(|&weight| reduction(decay, weight))
        .collect()
}

/// Applies the chosen line. Without anti-aliasing it also keeps the table of
/// reductions in sync; with it the table is not used, so it is left alone.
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
    if W::ANTIALIASED {
        walk.apply_decay(key, segment, width, weights, decay);
    } else {
        walk.for_each_pixel(key, segment, width, |index, _| {
            let weight = decay.compute(weights[index]);
            weights[index] = weight;
            reductions[index] = reduction(decay, weight);
        });
    }
}
