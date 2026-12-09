//! How the computation visits the pixels of a segment.
//!
//! The walk is the hottest loop in the program, so the choice is a type
//! parameter: `W: PixelWalk` is monomorphized and never dispatched dynamically.
//! This crate only defines the trait; implementations live in their own crates.
//!
//! The search loop only calls concrete methods (`accumulate` and `sum`), never
//! a generic `for_each(.., visit: FnMut)`. In wasm a generic `for_each` in the
//! trait costs ~20%: the closure is not inlined through the extra layer. With
//! concrete methods the walker is within ~2% of a free function.
//!
//! [`PixelWalk::for_each_pixel`] does take a closure, but it is only meant for
//! the chosen line, once per step, where that cost does not show.
//!
//! The trait does not require `Send` or `Sync`: the parallel executors that
//! need them ask for them on the work they receive.

use crate::decay::Decay;
use crate::geometry::Segment;
use crate::num::{Frac, Scalar};

/// Walks the pixels of a segment for the computation.
pub trait Walk {
    /// Mean remaining energy along `segment`, or zero when it crosses no pixel.
    ///
    /// `key` is the board's segment index (`SegmentRef::index`). Walkers that do
    /// not cache may ignore it.
    fn accumulate(&self, key: usize, segment: &Segment<f32>, weights: &[Frac]) -> Scalar;

    /// Sum of `values` along `segment`, and the number of pixels visited.
    ///
    /// Part of the search loop, like [`Self::accumulate`]. Callers that ignore
    /// the count do not pay for it once inlined.
    fn sum(&self, key: usize, segment: &Segment<f32>, values: &[Frac]) -> (Scalar, u32);

    /// Applies `decay` to every pixel of `segment`.
    fn apply_decay(&self, key: usize, segment: &Segment<f32>, weights: &mut [Frac], decay: Decay);

    /// Visits the index of every pixel of `segment`.
    ///
    /// Not for the search loop (see the module docs): it is meant for updating
    /// the chosen line, once per step.
    fn for_each_pixel(&self, key: usize, segment: &Segment<f32>, visit: impl FnMut(usize));
}
