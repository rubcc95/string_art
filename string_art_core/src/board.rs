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
