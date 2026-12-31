//! How the lengths of the form are edited.

use uom::si::f32::Length;

use crate::units::{LengthUnit, UnitSystem};

/// How a length is edited in one unit system: every number is in `unit`.
#[derive(Clone, Copy, Debug)]
pub(super) struct LengthSpec {
    pub(super) unit: LengthUnit,
    pub(super) min: f64,
    pub(super) max: f64,
    pub(super) default: f64,
    pub(super) decimals: u8,
}

impl LengthSpec {
    /// Physical width and height of the work.
    pub(super) fn size(units: UnitSystem) -> Self {
        let (min, max, default) = match units {
            UnitSystem::Metric => (10., 1000., 30.),
            UnitSystem::Imperial => (4., 400., 12.),
        };
        Self {
            unit: units.size_unit(),
            min,
            max,
            default,
            decimals: 1,
        }
    }

    /// Radius of the nails; zero builds point nails.
    pub(super) fn radius(units: UnitSystem) -> Self {
        let (max, default, decimals) = match units {
            UnitSystem::Metric => (5., 0.6, 1),
            UnitSystem::Imperial => (0.2, 0.025, 3),
        };
        Self {
            unit: units.detail_unit(),
            min: 0.,
            max,
            default,
            decimals,
        }
    }

    pub(super) fn thread(units: UnitSystem) -> Self {
        let (min, max, default, decimals) = match units {
            UnitSystem::Metric => (0.05, 3., 0.3, 2),
            UnitSystem::Imperial => (0.002, 0.12, 0.012, 3),
        };
        Self {
            unit: units.detail_unit(),
            min,
            max,
            default,
            decimals,
        }
    }

    pub(super) fn length(self, value: f64) -> Length {
        self.unit.length(round(value, self.decimals))
    }

    /// `length` as shown to the user.
    pub(super) fn value(self, length: Length) -> f64 {
        round(self.unit.value(length), self.decimals)
    }

    pub(super) fn range(self) -> (f64, f64) {
        (self.min, self.max)
    }

    pub(super) fn default_length(self) -> Length {
        self.length(self.default)
    }
}

pub(super) fn round(value: f64, decimals: u8) -> f64 {
    let factor = 10f64.powi(i32::from(decimals));
    (value * factor).round() / factor
}
