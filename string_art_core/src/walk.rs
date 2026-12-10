//! How the computation visits the pixels of a segment.
//!
//! The walk is the hottest loop in the program, so the choice is a type
//! parameter: `W: Walk` is monomorphized and never dispatched dynamically.
//! This crate only defines the trait; implementations live in their own crates.
//!
//! The search loop only calls concrete methods (`accumulate` and `sum`), never
//! a generic `for_each(.., visit: FnMut)`. In wasm a generic `for_each` in the
//! trait costs ~20%: the closure is not inlined through the extra layer. With
//! concrete methods the walker is within ~2% of a free function.
//!
//! [`Walk::for_each_pixel`] does take a closure, but it is only meant for
//! the chosen line, once per step, where that cost does not show.
//!
//! # Width and anti-aliasing
//!
//! Every method takes the `width` of the thread, in pixels. A walker either
//! ignores it and treats every pixel as fully covered, or weighs each pixel by
//! the coverage of a thread that wide. [`Walk::ANTIALIASED`] says which, as a
//! constant, so a criterion can pick its path at compile time and the walkers
//! that do not anti-alias pay nothing for the parameter.
//!
//! The pixels are walked in the same order whatever the width, so two walkers
//! that agree on the pixels agree on every result.

use crate::decay::Decay;
use crate::geometry::Segment;
use crate::num::{Frac, Scalar};

/// Walks the pixels of a segment for the computation.
pub trait Walk {
    /// Whether the walker weighs the pixels by their coverage. When `false`
    /// the coverage is always one and `width` is ignored.
    const ANTIALIASED: bool = false;

    /// Mean remaining energy along `segment`, weighed by coverage, or zero
    /// when it crosses no pixel.
    ///
    /// `key` is the board's segment index (`SegmentRef::index`). Walkers that do
    /// not cache may ignore it.
    fn accumulate(&self, key: usize, segment: &Segment<f32>, width: f32, weights: &[Frac])
    -> Scalar;

    /// Sum of `values` along `segment`, weighed by coverage, and the number of
    /// pixels visited (those with some coverage).
    ///
    /// Part of the search loop, like [`Self::accumulate`]. Callers that ignore
    /// the count do not pay for it once inlined.
    fn sum(
        &self,
        key: usize,
        segment: &Segment<f32>,
        width: f32,
        values: &[Frac],
    ) -> (Scalar, u32);

    /// Sum of `map(value, coverage)` along `segment`, and the number of pixels
    /// visited. For what depends on the coverage in a way a plain
    /// [`Self::sum`] cannot weigh.
    ///
    /// Without anti-aliasing the coverage is the largest `Frac`.
    fn sum_by(
        &self,
        key: usize,
        segment: &Segment<f32>,
        width: f32,
        values: &[Frac],
        map: impl Fn(Frac, Frac) -> Frac,
    ) -> (Scalar, u32);

    /// Applies `decay` to every pixel of `segment`, scaled by its coverage.
    fn apply_decay(
        &self,
        key: usize,
        segment: &Segment<f32>,
        width: f32,
        weights: &mut [Frac],
        decay: Decay,
    );

    /// Visits the index and the coverage of every pixel of `segment`.
    ///
    /// Not for the search loop (see the module docs): it is meant for updating
    /// the chosen line, once per step.
    fn for_each_pixel(
        &self,
        key: usize,
        segment: &Segment<f32>,
        width: f32,
        visit: impl FnMut(usize, Frac),
    );
}
