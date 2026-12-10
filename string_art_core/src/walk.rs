//! Where the pixels of a segment come from.
//!
//! The walk is the hottest loop in the program, so the choice is a type
//! parameter: `W: Walk` is monomorphized and never dispatched dynamically.
//! This crate only defines the trait; implementations live in their own crates.
//!
//! A walker only hands out pixels: the index and the [`Coverage`] of each, for
//! a thread `width` pixels wide. What is done with them (averaging, decaying,
//! scoring) belongs to the [`Criterion`](crate::Criterion), which folds over
//! [`Walk::for_each`].
//!
//! A walker without anti-aliasing yields [`Coverage::FULL`] for every pixel
//! and ignores the width; once inlined, whatever the criterion does for a
//! partial coverage folds away.
//!
//! The pixels are walked in the same order whatever the width, so two walkers
//! that agree on the pixels agree on every result.

use crate::coverage::Coverage;
use crate::geometry::Segment;

/// Hands out the pixels of a segment.
pub trait Walk {
    /// Visits the flat index and the coverage of every pixel of `segment`
    /// covered by a thread `width` pixels wide.
    ///
    /// `key` is the board's segment index (`SegmentRef::index`). Walkers that
    /// do not cache may ignore it.
    fn for_each(
        &self,
        key: usize,
        segment: &Segment<f32>,
        width: f32,
        visit: impl FnMut(usize, Coverage),
    );
}
