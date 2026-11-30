//! How the computation scores each candidate line.
//!
//! The criterion is a type parameter of [`Computation`](crate::Computation),
//! monomorphized like the walker, so choosing one costs nothing at run time.
//! Three ship with the crate:
//!
//! * [`Mean`] — mean remaining energy of the line. The original criterion and
//!   the default. It keeps no state and its search loop is the walker's
//!   [`accumulate`](PixelWalk::accumulate), unchanged.
//! * [`SquaredError`] — the greedy step that most reduces the squared error.
//! * [`SquaredErrorAlpha`] — the same, divided by `L^α` (`L` = pixels of the
//!   line), to trade coverage for local detail.
//!
//! # Squared error without per-pixel arithmetic in the search
//!
//! If a thread crosses a pixel with remaining energy `r`, the squared residual
//! drops by `Δ = r² − f(r)²`, where `f` is the [`Decay`]. `Δ` depends only on
//! `r` and the decay, so the squared-error criteria keep one `Δ` per pixel
//! (their [`Criterion::Scores`]). It is updated only for the pixels of the
//! chosen line, and the search just sums it with [`PixelWalk::sum`]: the same
//! loop as the mean, over a buffer of the same size.
//!
//! `Δ` lives in `[0, 1)`, so the squares are done in [`Frac`] (32×32→64 bits)
//! and only the sum is a [`Scalar`].
//!
//! # Contract
//!
//! The scores are built from the weights and the decay, and kept in sync by
//! [`Criterion::apply`]. Changing the weights of a color map from outside the
//! computation leaves them stale.

use crate::decay::Decay;
use crate::geometry::{Rect, Segment};
use crate::num::{Frac, Scalar};
use crate::walk::PixelWalk;

/// Scores candidate lines and applies the chosen one.
pub trait Criterion {
    /// State kept per color map.
    type Scores;

    /// Score of a candidate. The highest wins; ties go to the highest segment
    /// index.
    type Score: Copy + Ord + Default;

    /// Builds the state of a color map. Called at construction and whenever
    /// the decay changes.
    fn init(&self, rect: Rect<usize>, weights: &[Frac], decay: Decay) -> Self::Scores;

    /// Scores one candidate. This is the search loop.
    fn score<W: PixelWalk>(
        &self,
        walk: &W,
        key: usize,
        segment: &Segment<f32>,
        weights: &[Frac],
        scores: &Self::Scores,
    ) -> Self::Score;

    /// Applies `decay` to the chosen line and updates the state.
    fn apply<W: PixelWalk>(
        &self,
        walk: &W,
        key: usize,
        segment: &Segment<f32>,
        weights: &mut [Frac],
        scores: &mut Self::Scores,
        decay: Decay,
    );
}

/// Mean remaining energy of the line.
///
/// Indifferent to the line's length, so it tends to pick short lines through
/// dark areas.
#[derive(Clone, Copy, Debug, Default)]
pub struct Mean;

impl Criterion for Mean {
    type Scores = ();
    type Score = Scalar;

    #[inline]
    fn init(&self, _rect: Rect<usize>, _weights: &[Frac], _decay: Decay) {}

    #[inline]
    fn score<W: PixelWalk>(
        &self,
        walk: &W,
        key: usize,
        segment: &Segment<f32>,
        weights: &[Frac],
        _scores: &(),
    ) -> Scalar {
        walk.accumulate(key, segment, weights)
    }

    #[inline]
    fn apply<W: PixelWalk>(
        &self,
        walk: &W,
        key: usize,
        segment: &Segment<f32>,
        weights: &mut [Frac],
        _scores: &mut (),
        decay: Decay,
    ) {
        walk.apply_decay(key, segment, weights, decay);
    }
}

/// Reduction of the squared error: `Σ r² − f(r)²` along the line.
///
/// Favors long lines: it rewards area times deficit.
#[derive(Clone, Copy, Debug, Default)]
pub struct SquaredError;

impl Criterion for SquaredError {
    type Scores = Vec<Frac>;
    type Score = Scalar;

    fn init(&self, _rect: Rect<usize>, weights: &[Frac], decay: Decay) -> Vec<Frac> {
        reductions(weights, decay)
    }

    #[inline]
    fn score<W: PixelWalk>(
        &self,
        walk: &W,
        key: usize,
        segment: &Segment<f32>,
        _weights: &[Frac],
        scores: &Vec<Frac>,
    ) -> Scalar {
        walk.sum(key, segment, scores).0
    }

    #[inline]
    fn apply<W: PixelWalk>(
        &self,
        walk: &W,
        key: usize,
        segment: &Segment<f32>,
        weights: &mut [Frac],
        scores: &mut Vec<Frac>,
        decay: Decay,
    ) {
        apply_tracked(walk, key, segment, weights, scores, decay);
    }
}

/// Reduction of the squared error divided by `L^α`, where `L` is the number of
/// pixels of the line.
///
/// * `α = 0`: same choices as [`SquaredError`] (coverage).
/// * `α = 1`: mean reduction per pixel, close to [`Mean`] (local detail).
///
/// It costs one table lookup and one multiplication per candidate, not per
/// pixel. For `α = 0` use [`SquaredError`], which skips them.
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
            factors: (0..=max_len).map(|len| self.factor(len)).collect(),
        }
    }

    #[inline]
    fn score<W: PixelWalk>(
        &self,
        walk: &W,
        key: usize,
        segment: &Segment<f32>,
        _weights: &[Frac],
        scores: &AlphaScores,
    ) -> u64 {
        let (total, len) = walk.sum(key, segment, &scores.reductions);
        let factor = match scores.factors.get(len as usize) {
            Some(&factor) => factor,
            None => self.factor(len as usize),
        };
        // `total < L · 2^32`, so the conversion is exact while the longest
        // line has fewer than 2^21 pixels.
        (total.to_bits() as f64 * factor).to_bits()
    }

    #[inline]
    fn apply<W: PixelWalk>(
        &self,
        walk: &W,
        key: usize,
        segment: &Segment<f32>,
        weights: &mut [Frac],
        scores: &mut AlphaScores,
        decay: Decay,
    ) {
        apply_tracked(walk, key, segment, weights, &mut scores.reductions, decay);
    }
}

/// `r² − f(r)²`, the drop of the squared residual when a thread crosses a pixel
/// with remaining energy `r`.
#[inline]
pub fn reduction(decay: Decay, weight: Frac) -> Frac {
    let after = decay.compute(weight);
    (weight * weight).saturating_sub(after * after)
}

fn reductions(weights: &[Frac], decay: Decay) -> Vec<Frac> {
    weights
        .iter()
        .map(|&weight| reduction(decay, weight))
        .collect()
}

#[inline]
fn apply_tracked<W: PixelWalk>(
    walk: &W,
    key: usize,
    segment: &Segment<f32>,
    weights: &mut [Frac],
    reductions: &mut [Frac],
    decay: Decay,
) {
    walk.for_each_pixel(key, segment, |index| {
        let weight = decay.compute(weights[index]);
        weights[index] = weight;
        reductions[index] = reduction(decay, weight);
    });
}
