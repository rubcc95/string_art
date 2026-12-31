//! The fields of the settings form.

use rust_i18n::t;
use uom::si::f32::Length;

use crate::units::UnitSystem;

use super::length::LengthSpec;
use super::{MAX_RINGS, Mode, Settings};

/// One of the values edited in the settings view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingField {
    Nails,
    MinDistance,
    Radius,
    /// Of the thread being edited, with several.
    ThreadWidth,
    /// Of the thread being edited, with several.
    ThreadOpacity,
    /// Only with several threads.
    Rings,
    Threads,
    Decay,
    Width,
    Height,
    Alpha,
    /// Only with several threads.
    Mix,
    /// Only with several threads.
    Softness,
    ResolutionWidth,
    ResolutionHeight,
}

impl SettingField {
    pub const ALL: [Self; 15] = [
        Self::Nails,
        Self::MinDistance,
        Self::Radius,
        Self::ThreadWidth,
        Self::ThreadOpacity,
        Self::Rings,
        Self::Threads,
        Self::Decay,
        Self::Width,
        Self::Height,
        Self::Alpha,
        Self::Mix,
        Self::Softness,
        Self::ResolutionWidth,
        Self::ResolutionHeight,
    ];

    /// Whether the field means anything in `mode`.
    pub fn is_used(self, mode: Mode) -> bool {
        !matches!(self, Self::Rings | Self::Mix | Self::Softness) || mode == Mode::Multi
    }

    /// Whether the field lives in the advanced section.
    pub fn is_advanced(self) -> bool {
        matches!(
            self,
            Self::Rings
                | Self::Alpha
                | Self::Mix
                | Self::Softness
                | Self::ResolutionWidth
                | Self::ResolutionHeight
        )
    }

    pub fn label(self) -> String {
        match self {
            Self::Nails => t!("settings.nails.label"),
            Self::MinDistance => t!("settings.min_distance.label"),
            Self::Radius => t!("settings.radius.label"),
            Self::ThreadWidth => t!("settings.thread_width.label"),
            Self::ThreadOpacity => t!("settings.thread_opacity.label"),
            Self::Rings => t!("settings.rings.label"),
            Self::Threads => t!("settings.threads.label"),
            Self::Decay => t!("settings.decay.label"),
            Self::Width => t!("settings.width.label"),
            Self::Height => t!("settings.height.label"),
            Self::Alpha => t!("settings.alpha.label"),
            Self::Mix => t!("settings.mix.label"),
            Self::Softness => t!("settings.softness.label"),
            Self::ResolutionWidth => t!("settings.resolution_width.label"),
            Self::ResolutionHeight => t!("settings.resolution_height.label"),
        }
        .to_string()
    }

    pub fn hint(self) -> String {
        match self {
            Self::Nails => t!("settings.nails.hint"),
            Self::MinDistance => t!("settings.min_distance.hint"),
            Self::Radius => t!("settings.radius.hint"),
            Self::ThreadWidth => t!("settings.thread_width.hint"),
            Self::ThreadOpacity => t!("settings.thread_opacity.hint"),
            Self::Rings => t!("settings.rings.hint"),
            Self::Threads => t!("settings.threads.hint"),
            Self::Decay => t!("settings.decay.hint"),
            Self::Width => t!("settings.width.hint"),
            Self::Height => t!("settings.height.hint"),
            Self::Alpha => t!("settings.alpha.hint"),
            Self::Mix => t!("settings.mix.hint"),
            Self::Softness => t!("settings.softness.hint"),
            Self::ResolutionWidth => t!("settings.resolution_width.hint"),
            Self::ResolutionHeight => t!("settings.resolution_height.hint"),
        }
        .to_string()
    }

    /// How the field is edited, for the fields that are lengths.
    fn length_spec(self, units: UnitSystem) -> Option<LengthSpec> {
        match self {
            Self::Radius => Some(LengthSpec::radius(units)),
            Self::ThreadWidth => Some(LengthSpec::thread(units)),
            Self::Width | Self::Height => Some(LengthSpec::size(units)),
            _ => None,
        }
    }

    pub fn suffix(self, units: UnitSystem) -> String {
        match self {
            Self::ResolutionWidth | Self::ResolutionHeight => t!("units.px").to_string(),
            _ => self
                .length_spec(units)
                .map_or_else(String::new, |spec| spec.unit.symbol()),
        }
    }

    pub fn decimals(self, units: UnitSystem) -> u8 {
        match self {
            Self::Nails
            | Self::MinDistance
            | Self::Rings
            | Self::Threads
            | Self::ResolutionWidth
            | Self::ResolutionHeight => 0,
            Self::ThreadOpacity | Self::Decay | Self::Alpha | Self::Mix => 2,
            Self::Softness => 3,
            Self::Radius => LengthSpec::radius(units).decimals,
            Self::ThreadWidth => LengthSpec::thread(units).decimals,
            Self::Width | Self::Height => LengthSpec::size(units).decimals,
        }
    }

    /// One unit of the last decimal shown, or five for the softness.
    pub fn step(self, units: UnitSystem) -> f64 {
        match self {
            Self::Softness => 0.005,
            _ => 10f64.powi(-i32::from(self.decimals(units))),
        }
    }

    pub fn value(self, settings: &Settings) -> f64 {
        let length = |length: Length| {
            self.length_spec(settings.units)
                .map_or(0., |spec| spec.value(length))
        };
        match self {
            Self::Nails => settings.nail_count as f64,
            Self::MinDistance => settings.min_nail_distance as f64,
            Self::Radius => length(settings.nail_radius),
            Self::ThreadWidth => length(settings.style().width),
            Self::ThreadOpacity => f64::from(settings.style().opacity),
            Self::Rings => f64::from(settings.multi.rings),
            Self::Threads => f64::from(settings.threads),
            Self::Decay => f64::from(settings.decay),
            Self::Width => length(settings.width),
            Self::Height => length(settings.height),
            Self::Alpha => f64::from(settings.alpha),
            Self::Mix => f64::from(settings.multi.mix),
            Self::Softness => f64::from(settings.multi.softness),
            Self::ResolutionWidth => settings.resolution().0 as f64,
            Self::ResolutionHeight => settings.resolution().1 as f64,
        }
    }

    pub fn range(self, settings: &Settings) -> (f64, f64) {
        match self {
            Self::Nails => (32., 4096.),
            Self::MinDistance => {
                let max = (settings.nail_count.saturating_sub(1) / 2).max(1);
                (1., max as f64)
            }
            Self::Rings => (1., MAX_RINGS as f64),
            Self::Threads => (1., 100_000.),
            Self::ThreadOpacity => (0.05, 1.),
            Self::Decay | Self::Alpha | Self::Mix => (0., 1.),
            Self::Softness => (0., 0.5),
            Self::Radius => LengthSpec::radius(settings.units).range(),
            Self::ThreadWidth => LengthSpec::thread(settings.units).range(),
            Self::Width | Self::Height => LengthSpec::size(settings.units).range(),
            Self::ResolutionWidth | Self::ResolutionHeight => {
                let (min, max) = settings.pixel_range();
                let aspect = f64::from(settings.aspect);
                // Each side from the total: width² · aspect = pixels.
                let side = |pixels: f64| match self {
                    Self::ResolutionWidth => (pixels / aspect).sqrt(),
                    _ => (pixels * aspect).sqrt(),
                };
                (side(min).ceil(), side(max).floor())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::length::round;

    #[test]
    fn imperial_lengths_are_edited_in_inches() {
        let units = UnitSystem::Imperial;
        let mut settings = Settings::new(units);
        assert_eq!(SettingField::Width.value(&settings), 12.);
        assert_eq!(SettingField::Radius.value(&settings), 0.025);
        assert_eq!(SettingField::Radius.decimals(units), 3);

        for field in [SettingField::Radius, SettingField::ThreadWidth] {
            settings.apply(field, 0.031);
            assert_eq!(field.value(&settings), 0.031);
        }

        settings.set_ellipse_aspect(0.5);
        settings.apply(SettingField::Width, 25.3);
        assert_eq!(SettingField::Width.value(&settings), 25.3);
        assert_eq!(SettingField::Height.value(&settings), 12.7);
        settings.apply(SettingField::Height, 1000.);
        assert_eq!(SettingField::Height.value(&settings), 200.);
        assert_eq!(SettingField::Width.value(&settings), 400.);
        settings.apply(SettingField::Width, 0.);
        assert_eq!(SettingField::Height.value(&settings), 4.);
    }

    #[test]
    fn every_typed_value_is_read_back() {
        for units in [UnitSystem::Metric, UnitSystem::Imperial] {
            let mut settings = Settings::new(units);
            settings.lock_aspect = false;
            for field in [
                SettingField::Radius,
                SettingField::ThreadWidth,
                SettingField::Width,
                SettingField::Height,
            ] {
                let (min, max) = field.range(&settings);
                let step = field.step(units);
                let steps = ((max - min) / step).round() as u32;
                for index in 0..=steps.min(2000) {
                    let typed = round(min + f64::from(index) * step, field.decimals(units));
                    settings.apply(field, typed);
                    assert_eq!(field.value(&settings), typed, "{units:?} {field:?}");
                }
            }
        }
    }
}
