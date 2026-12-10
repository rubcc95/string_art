use derive_more::Deref;

type Seg = crate::geometry::Segment<f32>;

pub trait IntoBoard {
    type Board: Board;

    fn into_board(self, cpus: usize) -> Self::Board;
}

pub trait Board {
    type Anchor: Clone + Default;

    fn batch<'a>(
        &'a self,
        anchor: &'a Self::Anchor,
        index: usize,
    ) -> impl Iterator<Item: SegmentRef<Anchor = Self::Anchor>> + 'a;

    fn get_segment(&self, idx: usize) -> Option<&Segment>;

    fn get_segment_mut(&mut self, idx: usize) -> Option<&mut Segment>;

    /// Every segment of the board, in index order: the `n`-th one is the one
    /// [`Self::get_segment`] returns for `n`.
    fn all_segments(&self) -> impl Iterator<Item = &Segment>;

    /// Whether `point`, in the coordinates of the segments, is on the board.
    fn is_inside(&self, point: crate::geometry::Point<f32>) -> bool;
}

impl<B> IntoBoard for B
where
    B: Board,
{
    type Board = Self;

    #[inline]
    fn into_board(self, _: usize) -> Self::Board {
        self
    }
}

pub trait SegmentRef {
    type Anchor;

    fn segment(&self) -> &Segment;
    fn index(&self) -> usize;
    fn anchor(&self) -> Self::Anchor;
}

#[derive(Clone, Debug, Deref)]
pub struct Segment {
    #[deref]
    segment: Seg,
    is_used: bool,
}

impl From<Seg> for Segment {
    #[inline]
    fn from(segment: Seg) -> Self {
        Self::new(segment)
    }
}

impl Segment {
    #[inline]
    pub fn new(segment: Seg) -> Self {
        Self {
            segment,
            is_used: false,
        }
    }

    #[inline]
    pub fn get_segment(&self) -> &Seg {
        &self.segment
    }
    #[inline]
    pub fn is_used(&self) -> bool {
        self.is_used
    }

    #[inline]
    pub fn set_used(&mut self) {
        debug_assert!(!self.is_used);
        self.is_used = true;
    }
}
