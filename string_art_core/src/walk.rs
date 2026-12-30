//! Where the pixels of a segment come from.
//!
//! The walk is the hottest loop in the program, so the choice is a type
//! parameter: `W: Walk` is monomorphized and never dispatched dynamically.
//! This crate only defines the trait; implementations live in their own crates.
//!
//! A walker only hands out pixels: the index and the [`Coverage`] of each, for
//! a thread `width` pixels wide. What is done with them is the business of
//! whoever reads them.
//!
//! A walker without anti-aliasing yields [`Coverage::FULL`] for every pixel
//! and ignores the width; once inlined, whatever the reader does for a partial
//! coverage folds away.
//!
//! The pixels are walked in the same order whatever the width, so two walkers
//! that agree on the pixels agree on every result.

use crate::board::SegmentId;
use crate::coverage::Coverage;
use crate::geometry::{Rect, Segment};

/// Hands out the pixels of a segment.
pub trait Walk {
    /// Visits the flat index and the coverage of every pixel of `segment`
    /// covered by a thread `width` pixels wide inside `rect`.
    ///
    /// `id` identifies the segment on its board, and `segment` is its
    /// geometry: a walker may use either.
    fn for_each(
        &self,
        rect: &Rect<usize>,
        id: SegmentId,
        segment: &Segment<f32>,
        width: f32,
        visit: impl FnMut(usize, Coverage),
    );
}
