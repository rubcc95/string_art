//! How the computation scores each candidate line.
//!
//! The criterion is a type parameter of [`Computation`](crate::Computation),
//! monomorphized like the walker, so choosing one costs nothing at run time.
//! This crate only defines the trait; implementations live in their own crates.
//!
//! # Contract
//!
//! The scores are built from the weights and the decay, and kept in sync by
//! [`Criterion::apply`]. Changing the weights of a color map from outside the
//! computation leaves them stale.

use crate::decay::Decay;
use crate::geometry::{Rect, Segment};
use crate::num::Frac;
use crate::walk::Walk;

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

    /// Scores one candidate drawn with a thread `width` pixels wide. This is the
    /// search loop.
    ///
    /// A criterion folds over [`Walk::for_each`]. What it does for a pixel the
    /// thread does not cover whole is best written as a correction through
    /// [`Coverage::left_out`](crate::Coverage::left_out): without
    /// anti-aliasing the coverage is always [`Coverage::FULL`](crate::Coverage::FULL)
    /// and the correction folds away.
    fn score<W: Walk>(
        &self,
        walk: &W,
        key: usize,
        segment: &Segment<f32>,
        width: f32,
        weights: &[Frac],
        scores: &Self::Scores,
    ) -> Self::Score;

    /// Applies `decay` to the chosen line and updates the state.
    #[allow(clippy::too_many_arguments)]
    fn apply<W: Walk>(
        &self,
        walk: &W,
        key: usize,
        segment: &Segment<f32>,
        width: f32,
        weights: &mut [Frac],
        scores: &mut Self::Scores,
        decay: Decay,
    );
}
