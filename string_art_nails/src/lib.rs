//! Nail shapes: what a nail is and how a thread runs between two of them.
//!
//! A thread leaves a nail through one of its [`NailShape::LINKS`] links (a
//! round nail has two: clockwise and counterclockwise; a point has one). A
//! [`Link`] is its position in `0..LINKS`, so the numbering is the type's own
//! and there is no contract to keep.
#![forbid(unsafe_code)]

use string_art_geometry::{Point, Segment};

/// A way a thread leaves a nail: its position in `0..NailShape::LINKS`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Link(pub u8);

impl Link {
    /// Its position, as an index.
    #[inline]
    pub fn index(self) -> usize {
        usize::from(self.0)
    }
}

impl From<Link> for usize {
    #[inline]
    fn from(link: Link) -> Self {
        link.index()
    }
}

/// A nail together with the link the thread leaves it through.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Anchor {
    pub nail: usize,
    pub link: Link,
}

impl std::fmt::Display for Anchor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} {}", self.nail, self.link.0)
    }
}

/// The shape of the nails of a board.
pub trait NailShape {
    /// A nail placed on the board.
    type Nail;

    /// Why a segment between two nails could not be built.
    type Error: std::error::Error;

    /// Number of links a thread can leave a nail by.
    const LINKS: u8;

    /// Every link, in order.
    #[inline]
    fn links() -> impl Iterator<Item = Link> + Clone {
        (0..Self::LINKS).map(Link)
    }

    /// The nail centered on `center`, rotated `angle` radians.
    fn nail(&self, center: Point<f32>, angle: f32) -> Self::Nail;

    /// The thread from nail `from` (left by its link) to nail `to` (reached
    /// through its link).
    fn segment(
        &self,
        from: (&Self::Nail, Link),
        to: (&Self::Nail, Link),
    ) -> Result<Segment<f32>, Self::Error>;

    /// The link of the same thread seen from the other end.
    fn reversed(&self, link: Link) -> Link;

    /// The link a thread that reaches a nail through `link` leaves it by. The
    /// same link by default.
    #[inline]
    fn exit(&self, link: Link) -> Link {
        link
    }

    /// Name of `link`, as an instruction to follow. Empty by default.
    #[inline]
    fn link_name(_link: Link) -> &'static str {
        ""
    }
}
