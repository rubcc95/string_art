use string_art_geometry::{Point as Position, Segment};
use string_art_nails::{Link, NailShape};

/// A nail with no width: the thread runs between the centers and leaves a
/// nail by its only link.
#[derive(Clone, Copy, Debug, Default)]
pub struct Point;

impl NailShape for Point {
    type Nail = Position<f32>;
    type Error = core::convert::Infallible;

    const LINKS: u8 = 1;

    #[inline]
    fn nail(&self, center: Position<f32>, _: f32) -> Self::Nail {
        center
    }

    #[inline]
    fn segment(
        &self,
        from: (&Self::Nail, Link),
        to: (&Self::Nail, Link),
    ) -> Result<Segment<f32>, Self::Error> {
        Ok(Segment::new(*from.0, *to.0))
    }

    #[inline]
    fn reversed(&self, link: Link) -> Link {
        link
    }
}
