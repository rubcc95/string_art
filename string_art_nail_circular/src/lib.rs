use derive_more::*;
use string_art_geometry::*;
use string_art_nails::{Link, NailShape};

#[derive(Clone, Copy, Debug, Deref, DerefMut, From)]
pub struct Circular(pub f32);

impl NailShape for Circular {
    type Nail = Point<f32>;
    type Error = Error;

    const LINKS: u8 = 2;

    #[inline]
    fn nail(&self, center: Point<f32>, _: f32) -> Self::Nail {
        center
    }

    fn segment(
        &self,
        from: (&Self::Nail, Link),
        to: (&Self::Nail, Link),
    ) -> Result<Segment<f32>, Self::Error> {
        Circle {
            center: *from.0,
            radius: self.0,
        }
        .tangent(
            Direction::from(from.1).0,
            Circle {
                center: *to.0,
                radius: self.0,
            },
            Direction::from(to.1).0,
        )
        .ok_or(Error)
    }

    #[inline]
    fn reversed(&self, link: Link) -> Link {
        Direction::from(link).reversed().into()
    }

    fn link_name(link: Link) -> &'static str {
        // Since instructions are reversed to the build process, the names are
        // swapped.
        match Direction::from(link).0 {
            circle::Direction::ClockWise => "CounterClockWise",
            circle::Direction::CounterClockWise => "ClockWise",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Deref, DerefMut, From, Debug)]
pub struct Direction(circle::Direction);

impl Direction {
    pub const CLOCK_WISE: Self = Direction(circle::Direction::ClockWise);

    pub const COUNTER_CLOCK_WISE: Self = Direction(circle::Direction::CounterClockWise);
}

impl core::fmt::Display for Direction {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self.0 {
            // Since instructions are reversed to the build process, we swap values
            circle::Direction::ClockWise => write!(f, "CounterClockWise"),
            circle::Direction::CounterClockWise => write!(f, "ClockWise"),
        }
    }
}

impl Default for Direction {
    fn default() -> Self {
        Self(circle::Direction::ClockWise)
    }
}

impl Direction {
    #[inline]
    pub fn reversed(self) -> Self {
        match self.0 {
            circle::Direction::ClockWise => Self::COUNTER_CLOCK_WISE,
            circle::Direction::CounterClockWise => Self::CLOCK_WISE,
        }
    }
}

impl From<Direction> for usize {
    fn from(direction: Direction) -> Self {
        direction.0 as usize
    }
}

/// Link `0` is clockwise and link `1` counterclockwise.
impl From<Link> for Direction {
    #[inline]
    fn from(link: Link) -> Self {
        match link.0 {
            0 => Self::CLOCK_WISE,
            _ => Self::COUNTER_CLOCK_WISE,
        }
    }
}

impl From<Direction> for Link {
    #[inline]
    fn from(direction: Direction) -> Self {
        match direction.0 {
            circle::Direction::ClockWise => Link(0),
            circle::Direction::CounterClockWise => Link(1),
        }
    }
}

mod error {
    #[derive(Debug, thiserror::Error)]
    #[error("The nails are overlapping")]
    pub struct Error;
}

use error::Error;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_circular_tangents_are_correct() {
        let radius = 1.0;
        let circular = Circular(radius);

        let p1 = Point::new(0.0, 0.0);
        let p2 = Point::new(4.0, 0.0);

        let clock_to_clock = circular
            .segment(
                (&p1, Direction::CLOCK_WISE.into()),
                (&p2, Direction::CLOCK_WISE.into()),
            )
            .expect("Should create CW tangent");

        assert!(clock_to_clock.start.y > 0.0);
        assert!(clock_to_clock.end.y > 0.0);

        let counter_to_counter = circular
            .segment(
                (&p1, Direction::COUNTER_CLOCK_WISE.into()),
                (&p2, Direction::COUNTER_CLOCK_WISE.into()),
            )
            .expect("Should create CCW tangent");

        assert!(counter_to_counter.start.y < 0.0);
        assert!(counter_to_counter.end.y < 0.0);

        let clock_to_counter = circular
            .segment(
                (&p1, Direction::CLOCK_WISE.into()),
                (&p2, Direction::COUNTER_CLOCK_WISE.into()),
            )
            .expect("Should create CW tangent");

        assert!(clock_to_counter.start.y > 0.0);
        assert!(clock_to_counter.end.y < 0.0);

        let counter_to_clock = circular
            .segment(
                (&p1, Direction::COUNTER_CLOCK_WISE.into()),
                (&p2, Direction::CLOCK_WISE.into()),
            )
            .expect("Should create CCW tangent");

        assert!(counter_to_clock.start.y < 0.0);
        assert!(counter_to_clock.end.y > 0.0);

        let clock_to_clock = circular
            .segment(
                (&p2, Direction::CLOCK_WISE.into()),
                (&p1, Direction::CLOCK_WISE.into()),
            )
            .expect("Should create CW tangent");

        assert!(clock_to_clock.start.y < 0.0);
        assert!(clock_to_clock.end.y < 0.0);

        let counter_to_counter = circular
            .segment(
                (&p2, Direction::COUNTER_CLOCK_WISE.into()),
                (&p1, Direction::COUNTER_CLOCK_WISE.into()),
            )
            .expect("Should create CCW tangent");

        assert!(counter_to_counter.start.y > 0.0);
        assert!(counter_to_counter.end.y > 0.0);

        let clock_to_counter = circular
            .segment(
                (&p2, Direction::COUNTER_CLOCK_WISE.into()),
                (&p1, Direction::CLOCK_WISE.into()),
            )
            .expect("Should create CW tangent");

        assert!(clock_to_counter.start.y > 0.0);
        assert!(clock_to_counter.end.y < 0.0);

        let counter_to_clock = circular
            .segment(
                (&p2, Direction::CLOCK_WISE.into()),
                (&p1, Direction::COUNTER_CLOCK_WISE.into()),
            )
            .expect("Should create CCW tangent");

        assert!(counter_to_clock.start.y < 0.0);
        assert!(counter_to_clock.end.y > 0.0);
    }
}
