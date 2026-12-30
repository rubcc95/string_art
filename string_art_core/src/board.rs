//! The candidate segments and how they chain.

use std::ops::Range;

use crate::geometry::{Point, Segment};

/// Identity of a segment of a [`Board`]: its position in `0..board.len()`.
pub type SegmentId = usize;

/// A segment that can be drawn from an anchor.
#[derive(Clone, Copy, Debug)]
pub struct Candidate<'a, A> {
    pub id: SegmentId,
    pub segment: &'a Segment<f32>,
    /// Where the needle is once the segment is drawn.
    pub anchor: A,
}

/// The segments a thread can follow and the anchors that chain them.
///
/// A board is immutable: which segments are already drawn is the
/// computation's business, not the board's.
pub trait Board {
    /// Where the needle is between two segments.
    type Anchor: Clone;

    /// Number of segments. Their ids are `0..len()`.
    fn len(&self) -> usize;

    /// Whether the board has no segments.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The segment `id`.
    ///
    /// # Panics
    /// If `id >= len()`.
    fn segment(&self, id: SegmentId) -> &Segment<f32>;

    /// Where the needle starts.
    fn start(&self) -> Self::Anchor;

    /// Number of candidates that leave `from`.
    fn degree(&self, from: &Self::Anchor) -> usize;

    /// The candidates `range` (a subrange of `0..degree(from)`) that leave
    /// `from`. Every candidate is yielded by exactly one position.
    fn neighbors<'a>(
        &'a self,
        from: &'a Self::Anchor,
        range: Range<usize>,
    ) -> impl Iterator<Item = Candidate<'a, Self::Anchor>> + 'a;

    /// Every segment, in id order.
    fn segments(&self) -> impl ExactSizeIterator<Item = &Segment<f32>> + Clone {
        (0..self.len()).map(move |id| self.segment(id))
    }

    /// Whether `point` lies on the board.
    #[inline]
    fn contains(&self, _point: Point<f32>) -> bool {
        true
    }
}

impl<B: Board + ?Sized> Board for &B {
    type Anchor = B::Anchor;

    #[inline]
    fn len(&self) -> usize {
        (**self).len()
    }

    #[inline]
    fn segment(&self, id: SegmentId) -> &Segment<f32> {
        (**self).segment(id)
    }

    #[inline]
    fn start(&self) -> Self::Anchor {
        (**self).start()
    }

    #[inline]
    fn degree(&self, from: &Self::Anchor) -> usize {
        (**self).degree(from)
    }

    #[inline]
    fn neighbors<'a>(
        &'a self,
        from: &'a Self::Anchor,
        range: Range<usize>,
    ) -> impl Iterator<Item = Candidate<'a, Self::Anchor>> + 'a {
        (**self).neighbors(from, range)
    }

    #[inline]
    fn contains(&self, point: Point<f32>) -> bool {
        (**self).contains(point)
    }
}
