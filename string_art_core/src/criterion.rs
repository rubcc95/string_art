//! How the computation scores each candidate line.
//!
//! The criterion is a type parameter of [`Computation`](crate::Computation),
//! monomorphized like the walker, so choosing one costs nothing at run time.
//! This crate only defines the trait; implementations live in their own crates.
//!
//! A criterion does not walk anything: it folds pixels. For every candidate
//! the computation starts an [`Criterion::Acc`], hands it every pixel the
//! thread covers ([`Criterion::add`]) and turns it into a score
//! ([`Criterion::finish`]). When a line is drawn the computation applies the
//! decay to the weights and tells the criterion the new weight of every pixel
//! ([`Criterion::update`]), so it can keep its state in sync.
//!
//! What it does for a pixel the thread does not cover whole is best written as
//! a correction through [`Coverage::left_out`](crate::Coverage::left_out):
//! without anti-aliasing the coverage is always
//! [`Coverage::FULL`](crate::Coverage::FULL) and the correction folds away.

use crate::coverage::Coverage;
use crate::decay::Decay;
use crate::geometry::Rect;
use crate::num::Frac;
use crate::plane::Plane;

/// Scores candidate lines from their pixels.
pub trait Criterion {
    /// State kept per layer, built from its plane.
    type State;

    /// What is accumulated over the pixels of one candidate.
    type Acc: Default;

    /// Score of a candidate. The highest wins; ties go to the highest segment
    /// id.
    type Score: Copy + Ord + Default;

    /// Builds the state of a layer whose plane covers `rect`. Called at the
    /// start, whenever the decay changes and whenever the schedule refreshes
    /// the layer.
    fn init<P: Plane>(&self, rect: Rect<usize>, plane: &P, decay: Decay) -> Self::State;

    /// Adds a pixel of the candidate: its index and how much of it the thread
    /// covers. Its energy is `plane.get(pixel)`.
    ///
    /// The energy is read here, not by the caller, so a criterion that does
    /// not need it reads nothing: for a pixel covered whole
    /// ([`Coverage::is_full`]) the squared error only reads its own table. An
    /// unused read still costs its bounds check, and in wasm that one extra
    /// live value in the hottest loop is enough to make Cranelift spill.
    fn add<P: Plane>(
        &self,
        state: &Self::State,
        acc: &mut Self::Acc,
        plane: &P,
        pixel: usize,
        coverage: Coverage,
    );

    /// The score of the candidate whose pixels were added to `acc`.
    fn finish(&self, state: &Self::State, acc: Self::Acc) -> Self::Score;

    /// The visible energy of `pixel` is now `weight` (after the decay of a
    /// drawn line). Nothing to do by default.
    #[inline(always)]
    fn update(&self, _state: &mut Self::State, _pixel: usize, _weight: Frac) {}
}
