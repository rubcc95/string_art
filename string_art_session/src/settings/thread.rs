//! How a thread lies on the board, whatever its color.

use uom::si::f32::Length;

use crate::units::UnitSystem;

use super::length::LengthSpec;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThreadStyle {
    pub width: Length,
    /// How much of what lies below it the thread hides, in `(0, 1]`.
    pub opacity: f32,
}

impl ThreadStyle {
    /// An opaque thread of a round width in `units`.
    pub(super) fn new(units: UnitSystem) -> Self {
        Self {
            width: LengthSpec::thread(units).default_length(),
            opacity: 1.,
        }
    }
}
