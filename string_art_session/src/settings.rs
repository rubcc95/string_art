//! Computation settings model, independent from the UI.

use rust_i18n::t;
use string_art::Marks;
use uom::si::f32::Length;
use uom::si::length::millimeter;

use crate::units::{LengthUnit, UnitSystem};

/// Default amount of energy removed when a thread passes over a pixel.
const DEFAULT_DECAY: f32 = 0.9;
/// Default number of threads drawn in one work.
const DEFAULT_THREADS: u32 = 3000;

/// Default number of pixels of the image the computation works on: 1024².
pub const DEFAULT_PIXELS: usize = 1 << 20;
/// Largest number of pixels of the computation image: 4096². Either side can
/// be longer as long as the total stays under it.
pub const MAX_PIXELS: usize = 4096 * 4096;
/// Shortest side of the computation image, in pixels.
const MIN_SIDE_PX: f64 = 16.;

/// One of the two physical dimensions of the work.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Axis {
    Horizontal,
    Vertical,
}

/// How the next line is chosen. See [`string_art::criterion`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SelectionCriterion {
    /// Mean remaining energy of the line.
    #[default]
    Mean,
    /// Largest reduction of the squared error, divided by `L^α`.
    SquaredError,
}

impl SelectionCriterion {
    pub const ALL: [Self; 2] = [Self::Mean, Self::SquaredError];

    pub fn label(self) -> String {
        match self {
            Self::Mean => t!("settings.criterion.mean"),
            Self::SquaredError => t!("settings.criterion.squared"),
        }
        .to_string()
    }

    pub fn hint(self) -> String {
        match self {
            Self::Mean => t!("settings.criterion.mean_hint"),
            Self::SquaredError => t!("settings.criterion.squared_hint"),
        }
        .to_string()
    }
}

/// Colors of the thread and of the board.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Colors {
    #[default]
    BlackOnWhite,
    WhiteOnBlack,
}

impl Colors {
    pub const ALL: [Self; 2] = [Self::BlackOnWhite, Self::WhiteOnBlack];

    pub fn thread(self) -> [u8; 3] {
        match self {
            Self::BlackOnWhite => [0; 3],
            Self::WhiteOnBlack => [255; 3],
        }
    }

    pub fn board(self) -> [u8; 3] {
        match self {
            Self::BlackOnWhite => [255; 3],
            Self::WhiteOnBlack => [0; 3],
        }
    }

    /// The part of the image the thread draws.
    pub fn marks(self) -> Marks {
        match self {
            Self::BlackOnWhite => Marks::Dark,
            Self::WhiteOnBlack => Marks::Light,
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::BlackOnWhite => t!("settings.colors.black_on_white"),
            Self::WhiteOnBlack => t!("settings.colors.white_on_black"),
        }
        .to_string()
    }
}

/// How a length is edited in one unit system: every number is in `unit`.
#[derive(Clone, Copy, Debug)]
struct LengthSpec {
    unit: LengthUnit,
    min: f64,
    max: f64,
    default: f64,
    decimals: u8,
}

impl LengthSpec {
    /// Physical width and height of the work.
    fn size(units: UnitSystem) -> Self {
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
    fn radius(units: UnitSystem) -> Self {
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

    fn thread(units: UnitSystem) -> Self {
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

    fn length(self, value: f64) -> Length {
        self.unit.length(round(value, self.decimals))
    }

    /// `length` as shown to the user.
    fn value(self, length: Length) -> f64 {
        round(self.unit.value(length), self.decimals)
    }

    fn range(self) -> (f64, f64) {
        (self.min, self.max)
    }

    fn default_length(self) -> Length {
        self.length(self.default)
    }
}

/// The settings a computation is started with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Settings {
    pub colors: Colors,
    pub nail_count: usize,
    pub min_nail_distance: usize,
    pub nail_radius: Length,
    pub thread_width: Length,
    /// How much of what lies below it the thread hides, in `(0, 1]`.
    pub thread_opacity: f32,
    pub threads: u32,
    pub decay: f32,
    /// Physical size of the work.
    pub width: Length,
    pub height: Length,
    /// The units the lengths are edited and rounded in.
    pub units: UnitSystem,
    /// Editing one physical dimension keeps the proportion of the ellipse.
    /// Unlocked, it changes the proportion and the ellipse follows.
    pub lock_aspect: bool,
    /// Walk the lines through a precomputed pixel cache.
    pub cached: bool,
    pub criterion: SelectionCriterion,
    /// Exponent of the length in [`SelectionCriterion::SquaredError`].
    pub alpha: f32,
    /// Pixels of the image the computation works on. Its width and height
    /// follow the aspect, so changing the aspect keeps the total.
    pixels: usize,
    /// Height divided by width of the ellipse, in image pixels. The physical
    /// size of the work follows it so the drawing is never stretched.
    aspect: f32,
}

impl Default for Settings {
    fn default() -> Self {
        Self::new(UnitSystem::Metric)
    }
}

impl Settings {
    /// The defaults, with round lengths in `units`.
    pub fn new(units: UnitSystem) -> Self {
        let size = LengthSpec::size(units).default_length();
        Self {
            colors: Colors::default(),
            nail_count: 512,
            min_nail_distance: 20,
            nail_radius: LengthSpec::radius(units).default_length(),
            thread_width: LengthSpec::thread(units).default_length(),
            thread_opacity: 1.,
            threads: DEFAULT_THREADS,
            decay: DEFAULT_DECAY,
            width: size,
            height: size,
            units,
            lock_aspect: true,
            cached: false,
            criterion: SelectionCriterion::Mean,
            alpha: 0.,
            pixels: DEFAULT_PIXELS,
            aspect: 1.,
        }
    }
}

/// The settings that change the prebuilt computation. Everything else (decay,
/// threads, thread width and, with point nails, the physical size) is applied
/// when a computation starts.
///
/// The walker and the criterion are part of the computation's type, so
/// changing them rebuilds it too.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct StructuralSettings {
    pub nail_count: usize,
    pub min_nail_distance: usize,
    pub nail_radius: Length,
    /// The size of the work turns the radius into pixels. `None` with point
    /// nails, which have no radius to turn.
    pub size: Option<(Length, Length)>,
    pub cached: bool,
    pub criterion: SelectionCriterion,
    /// Only meaningful for the squared error; zero otherwise, so moving the
    /// slider with the mean selected rebuilds nothing.
    pub alpha: f32,
}

impl Settings {
    pub fn aspect(&self) -> f32 {
        self.aspect
    }

    pub fn structural(&self) -> StructuralSettings {
        StructuralSettings {
            nail_count: self.nail_count,
            min_nail_distance: self.min_nail_distance,
            nail_radius: self.nail_radius,
            size: (!self.point_nails()).then_some((self.width, self.height)),
            cached: self.cached,
            criterion: self.criterion,
            alpha: self.effective_alpha(),
        }
    }

    /// A radius of zero builds point nails: one straight segment per pair of
    /// nails instead of the four tangents of circular ones.
    pub fn point_nails(&self) -> bool {
        self.nail_radius <= Length::default()
    }

    /// Pixels per millimetre of an image of `width` × `height` pixels covering
    /// the work. The image may have rounded differently on each axis, so both
    /// scales are averaged.
    fn pixels_per_mm(&self, width: usize, height: usize) -> f32 {
        (width as f32 / self.width.get::<millimeter>()
            + height as f32 / self.height.get::<millimeter>())
            / 2.
    }

    /// The nail radius in pixels of such an image.
    pub fn nail_radius_px(&self, width: usize, height: usize) -> f32 {
        self.nail_radius.get::<millimeter>() * self.pixels_per_mm(width, height)
    }

    /// The thread width in pixels of such an image.
    pub fn thread_width_px(&self, width: usize, height: usize) -> f32 {
        self.thread_width.get::<millimeter>() * self.pixels_per_mm(width, height)
    }

    /// The α the computation uses: zero unless the squared error is selected.
    pub fn effective_alpha(&self) -> f32 {
        match self.criterion {
            SelectionCriterion::Mean => 0.,
            SelectionCriterion::SquaredError => self.alpha,
        }
    }

    /// Sets the aspect ratio of the ellipse and adapts the height to it,
    /// keeping the width fixed. If the resulting height would fall outside the
    /// accepted range, the width is adjusted instead so the proportion is
    /// preserved.
    pub fn set_ellipse_aspect(&mut self, aspect: f64) {
        if !aspect.is_finite() || aspect <= 0. {
            return;
        }
        let size = LengthSpec::size(self.units);
        let (min, max) = (size.min, size.max);
        // Outside this interval there is no pair of dimensions inside
        // `min..=max` with the requested proportion.
        let aspect = aspect.clamp(min / max, max / min) as f32;
        self.aspect = aspect;

        let aspect = f64::from(aspect);
        let width = size.value(self.width);
        let height = width * aspect;
        if height < min {
            let width = round(min / aspect, size.decimals).clamp(min, max);
            self.width = size.length(width);
            self.height = size.length(width * aspect);
        } else if height > max {
            let width = round(max / aspect, size.decimals).clamp(min, max);
            self.width = size.length(width);
            self.height = size.length(width * aspect);
        } else {
            self.height = size.length(height);
        }
    }

    /// Pixels of the image the computation works on.
    pub fn pixels(&self) -> usize {
        self.pixels
    }

    /// Width and height of the computation image for the current aspect.
    /// The prepared image takes the aspect of the crop instead, so it can
    /// differ by a pixel.
    pub fn resolution(&self) -> (usize, usize) {
        let pixels = self.pixels as f64;
        let aspect = f64::from(self.aspect);
        (
            (pixels / aspect).sqrt().round().max(1.) as usize,
            (pixels * aspect).sqrt().round().max(1.) as usize,
        )
    }

    /// Range of the total pixels for the current aspect: the short side at
    /// least [`MIN_SIDE_PX`] and the total at most [`MAX_PIXELS`].
    fn pixel_range(&self) -> (f64, f64) {
        let aspect = f64::from(self.aspect);
        let min = (MIN_SIDE_PX * MIN_SIDE_PX * aspect.max(1. / aspect)).ceil();
        (min.min(MAX_PIXELS as f64), MAX_PIXELS as f64)
    }

    /// Sets the resolution from one of its sides; the other follows the
    /// aspect.
    fn set_resolution(&mut self, axis: Axis, value: f64) {
        let aspect = f64::from(self.aspect);
        let pixels = match axis {
            Axis::Horizontal => value * value * aspect,
            Axis::Vertical => value * value / aspect,
        };
        let (min, max) = self.pixel_range();
        self.pixels = pixels.round().clamp(min, max) as usize;
    }

    /// Sets the proportion after the ellipse could not take the one the form
    /// asked for. The dimension along `kept` stays; the other one follows.
    pub fn set_aspect_keeping(&mut self, kept: Axis, aspect: f64) {
        match kept {
            Axis::Horizontal => self.set_ellipse_aspect(aspect),
            Axis::Vertical => {
                if !aspect.is_finite() || aspect <= 0. {
                    return;
                }
                let size = LengthSpec::size(self.units);
                let (min, max) = (size.min, size.max);
                let aspect = aspect.clamp(min / max, max / min);
                let width = (size.value(self.height) / aspect).clamp(min, max);
                self.width = size.length(width);
                self.aspect = aspect as f32;
            }
        }
    }

    /// The dimension that differs between `self` and `before`, if one does.
    pub fn edited_axis(&self, before: &Settings) -> Option<Axis> {
        if self.width != before.width {
            Some(Axis::Horizontal)
        } else if self.height != before.height {
            Some(Axis::Vertical)
        } else {
            None
        }
    }

    /// Initialises the proportion from the size of the imported image.
    pub fn set_image_aspect(&mut self, width: u32, height: u32) {
        if width > 0 && height > 0 {
            self.set_ellipse_aspect(f64::from(height) / f64::from(width));
        }
    }

    /// Applies a value to one field, clamped to its valid range. Changing the
    /// nail count also keeps the minimum distance within the bound accepted by
    /// [`string_art::Ellipse`].
    pub fn apply(&mut self, field: SettingField, value: f64) {
        let (min, max) = field.range(self);
        let value = value.clamp(min, max);
        match field {
            SettingField::Nails => {
                self.nail_count = value.round() as usize;
                let max_distance = self.nail_count.saturating_sub(1) / 2;
                self.min_nail_distance = self.min_nail_distance.clamp(1, max_distance.max(1));
            }
            SettingField::MinDistance => {
                self.min_nail_distance = value.round() as usize;
            }
            SettingField::Radius => self.nail_radius = LengthSpec::radius(self.units).length(value),
            SettingField::ThreadWidth => {
                self.thread_width = LengthSpec::thread(self.units).length(value)
            }
            SettingField::ThreadOpacity => self.thread_opacity = round(value, 2) as f32,
            SettingField::Threads => self.threads = value.round() as u32,
            SettingField::Decay => self.decay = round(value, 2) as f32,
            SettingField::Alpha => self.alpha = round(value, 2) as f32,
            SettingField::ResolutionWidth => self.set_resolution(Axis::Horizontal, value.round()),
            SettingField::ResolutionHeight => self.set_resolution(Axis::Vertical, value.round()),
            SettingField::Width => self.set_width(value),
            SettingField::Height => self.set_height(value),
        }
    }

    fn set_width(&mut self, value: f64) {
        let size = LengthSpec::size(self.units);
        if !self.lock_aspect {
            self.width = size.length(value.clamp(size.min, size.max));
            self.aspect = (size.value(self.height) / size.value(self.width)) as f32;
            return;
        }
        let aspect = f64::from(self.aspect);
        // Keep the derived height inside the accepted range too.
        let min = (size.min / aspect).max(size.min);
        let max = (size.max / aspect).min(size.max);
        let width = value.clamp(min, max);
        self.width = size.length(width);
        self.height = size.length(width * aspect);
    }

    fn set_height(&mut self, value: f64) {
        let size = LengthSpec::size(self.units);
        if !self.lock_aspect {
            self.height = size.length(value.clamp(size.min, size.max));
            self.aspect = (size.value(self.height) / size.value(self.width)) as f32;
            return;
        }
        let aspect = f64::from(self.aspect);
        // Keep the derived width inside the accepted range too.
        let min = (size.min * aspect).max(size.min);
        let max = (size.max * aspect).min(size.max);
        let height = value.clamp(min, max);
        self.height = size.length(height);
        self.width = size.length(height / aspect);
    }
}

fn round(value: f64, decimals: u8) -> f64 {
    let factor = 10f64.powi(i32::from(decimals));
    (value * factor).round() / factor
}

/// One of the values edited in the settings view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingField {
    Nails,
    MinDistance,
    Radius,
    ThreadWidth,
    ThreadOpacity,
    Threads,
    Decay,
    Width,
    Height,
    Alpha,
    ResolutionWidth,
    ResolutionHeight,
}

impl SettingField {
    pub const ALL: [Self; 12] = [
        Self::Nails,
        Self::MinDistance,
        Self::Radius,
        Self::ThreadWidth,
        Self::ThreadOpacity,
        Self::Threads,
        Self::Decay,
        Self::Width,
        Self::Height,
        Self::Alpha,
        Self::ResolutionWidth,
        Self::ResolutionHeight,
    ];

    /// Whether the field lives in the advanced section.
    pub fn is_advanced(self) -> bool {
        matches!(
            self,
            Self::Alpha | Self::ResolutionWidth | Self::ResolutionHeight
        )
    }

    pub fn label(self) -> String {
        match self {
            Self::Nails => t!("settings.nails.label"),
            Self::MinDistance => t!("settings.min_distance.label"),
            Self::Radius => t!("settings.radius.label"),
            Self::ThreadWidth => t!("settings.thread_width.label"),
            Self::ThreadOpacity => t!("settings.thread_opacity.label"),
            Self::Threads => t!("settings.threads.label"),
            Self::Decay => t!("settings.decay.label"),
            Self::Width => t!("settings.width.label"),
            Self::Height => t!("settings.height.label"),
            Self::Alpha => t!("settings.alpha.label"),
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
            Self::Threads => t!("settings.threads.hint"),
            Self::Decay => t!("settings.decay.hint"),
            Self::Width => t!("settings.width.hint"),
            Self::Height => t!("settings.height.hint"),
            Self::Alpha => t!("settings.alpha.hint"),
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
            | Self::Threads
            | Self::ResolutionWidth
            | Self::ResolutionHeight => 0,
            Self::ThreadOpacity | Self::Decay | Self::Alpha => 2,
            Self::Radius => LengthSpec::radius(units).decimals,
            Self::ThreadWidth => LengthSpec::thread(units).decimals,
            Self::Width | Self::Height => LengthSpec::size(units).decimals,
        }
    }

    /// One unit of the last decimal shown.
    pub fn step(self, units: UnitSystem) -> f64 {
        10f64.powi(-i32::from(self.decimals(units)))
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
            Self::ThreadWidth => length(settings.thread_width),
            Self::ThreadOpacity => f64::from(settings.thread_opacity),
            Self::Threads => f64::from(settings.threads),
            Self::Decay => f64::from(settings.decay),
            Self::Width => length(settings.width),
            Self::Height => length(settings.height),
            Self::Alpha => f64::from(settings.alpha),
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
            Self::Threads => (1., 100_000.),
            Self::ThreadOpacity => (0.05, 1.),
            Self::Decay | Self::Alpha => (0., 1.),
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

    fn value(settings: &Settings, field: SettingField) -> f64 {
        field.value(settings)
    }

    #[test]
    fn lowering_the_nail_count_keeps_the_minimum_distance_valid() {
        let mut settings = Settings::default();
        settings.apply(SettingField::Nails, 32.);
        assert_eq!(settings.nail_count, 32);
        assert_eq!(settings.min_nail_distance, 15);
    }

    #[test]
    fn values_are_clamped_and_rounded() {
        let mut settings = Settings::default();
        settings.apply(SettingField::Radius, 99.);
        assert_eq!(value(&settings, SettingField::Radius), 5.);
        settings.apply(SettingField::Radius, 0.04);
        assert!(settings.point_nails());
        settings.apply(SettingField::Radius, -1.);
        assert_eq!(value(&settings, SettingField::Radius), 0.);
        settings.apply(SettingField::ThreadWidth, 0.03);
        assert_eq!(value(&settings, SettingField::ThreadWidth), 0.05);
        settings.apply(SettingField::MinDistance, 0.);
        assert_eq!(settings.min_nail_distance, 1);
        settings.apply(SettingField::Decay, 9.);
        assert_eq!(settings.decay, 1.);
        settings.apply(SettingField::Threads, 1234.4);
        assert_eq!(settings.threads, 1234);
    }

    #[test]
    fn only_board_parameters_are_structural() {
        let settings = Settings::default();
        let structural = settings.structural();

        for field in [
            SettingField::Threads,
            SettingField::ThreadWidth,
            SettingField::ThreadOpacity,
            SettingField::Decay,
        ] {
            let mut changed = settings;
            let (min, _) = field.range(&settings);
            changed.apply(field, min);
            assert_ne!(changed, settings);
            assert_eq!(
                changed.structural(),
                structural,
                "{field:?} must not rebuild the computation"
            );
        }

        for field in [
            SettingField::Nails,
            SettingField::MinDistance,
            SettingField::Radius,
            SettingField::Width,
            SettingField::Height,
        ] {
            let mut changed = settings;
            changed.apply(field, field.value(&settings) + 1.);
            assert_ne!(
                changed.structural(),
                structural,
                "{field:?} must rebuild the computation"
            );
        }

        let mut changed = settings;
        changed.cached = !settings.cached;
        assert_ne!(changed.structural(), structural, "the walker must rebuild");

        let mut changed = settings;
        changed.criterion = SelectionCriterion::SquaredError;
        assert_ne!(
            changed.structural(),
            structural,
            "the criterion must rebuild"
        );
    }

    #[test]
    fn the_size_does_not_rebuild_point_nails() {
        let mut settings = Settings::default();
        settings.apply(SettingField::Radius, 0.);
        let structural = settings.structural();
        settings.apply(SettingField::Width, 80.);
        assert_eq!(settings.structural(), structural);
    }

    #[test]
    fn the_default_lengths_are_about_two_and_one_pixels() {
        for units in [UnitSystem::Metric, UnitSystem::Imperial] {
            let settings = Settings::new(units);
            let radius = settings.nail_radius_px(1024, 1024);
            let thread = settings.thread_width_px(1024, 1024);
            assert!((radius - 2.1).abs() < 0.2, "{units:?}: {radius}");
            assert!((thread - 1.).abs() < 0.1, "{units:?}: {thread}");
        }
    }

    #[test]
    fn pixels_follow_the_resolution_and_the_size_of_the_work() {
        let mut settings = Settings::default();
        let radius = settings.nail_radius_px(1024, 1024);
        assert!((settings.nail_radius_px(2048, 2048) - 2. * radius).abs() < 1e-4);
        settings.apply(SettingField::Width, 60.);
        assert!((settings.nail_radius_px(1024, 1024) - radius / 2.).abs() < 1e-4);
        // 0.6 mm on 600 mm drawn with 1024 pixels.
        assert!((settings.nail_radius_px(1024, 1024) - 1.024).abs() < 1e-3);
    }

    #[test]
    fn imperial_lengths_are_edited_in_inches() {
        let units = UnitSystem::Imperial;
        let mut settings = Settings::new(units);
        assert_eq!(value(&settings, SettingField::Width), 12.);
        assert_eq!(value(&settings, SettingField::Radius), 0.025);
        assert_eq!(SettingField::Radius.decimals(units), 3);

        for field in [SettingField::Radius, SettingField::ThreadWidth] {
            settings.apply(field, 0.031);
            assert_eq!(value(&settings, field), 0.031);
        }

        settings.set_ellipse_aspect(0.5);
        settings.apply(SettingField::Width, 25.3);
        assert_eq!(value(&settings, SettingField::Width), 25.3);
        assert_eq!(value(&settings, SettingField::Height), 12.7);
        settings.apply(SettingField::Height, 1000.);
        assert_eq!(value(&settings, SettingField::Height), 200.);
        assert_eq!(value(&settings, SettingField::Width), 400.);
        settings.apply(SettingField::Width, 0.);
        assert_eq!(value(&settings, SettingField::Height), 4.);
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

    #[test]
    fn alpha_only_rebuilds_with_the_squared_error() {
        let mut settings = Settings::default();
        let structural = settings.structural();
        settings.apply(SettingField::Alpha, 0.5);
        assert_eq!(settings.alpha, 0.5);
        assert_eq!(settings.structural(), structural);

        settings.criterion = SelectionCriterion::SquaredError;
        let squared = settings.structural();
        settings.apply(SettingField::Alpha, 0.25);
        assert_ne!(settings.structural(), squared);
    }

    #[test]
    fn default_physical_size_matches_the_image_aspect() {
        let mut settings = Settings::default();
        settings.set_image_aspect(64, 32);
        assert!((value(&settings, SettingField::Width) - 30.).abs() < 1e-4);
        assert!((value(&settings, SettingField::Height) - 15.).abs() < 1e-4);
        assert!((settings.aspect() - 0.5).abs() < 1e-4);
    }

    #[test]
    fn editing_one_dimension_keeps_the_aspect() {
        let mut settings = Settings::default();
        settings.set_ellipse_aspect(0.5);

        settings.apply(SettingField::Width, 60.);
        assert!((value(&settings, SettingField::Width) - 60.).abs() < 1e-4);
        assert!((value(&settings, SettingField::Height) - 30.).abs() < 1e-4);

        settings.apply(SettingField::Height, 20.);
        assert!((value(&settings, SettingField::Width) - 40.).abs() < 1e-4);
        assert!((value(&settings, SettingField::Height) - 20.).abs() < 1e-4);
    }

    #[test]
    fn unlocked_dimensions_change_the_aspect() {
        let mut settings = Settings::default();
        settings.set_ellipse_aspect(0.5);
        settings.lock_aspect = false;

        settings.apply(SettingField::Height, 30.);
        assert!((value(&settings, SettingField::Width) - 30.).abs() < 1e-4);
        assert!((value(&settings, SettingField::Height) - 30.).abs() < 1e-4);
        assert!((settings.aspect() - 1.).abs() < 1e-4);

        settings.apply(SettingField::Width, 60.);
        assert!((value(&settings, SettingField::Height) - 30.).abs() < 1e-4);
        assert!((settings.aspect() - 0.5).abs() < 1e-4);

        // The range does not depend on the aspect any more.
        settings.apply(SettingField::Width, 1000.);
        assert!((value(&settings, SettingField::Width) - 1000.).abs() < 1e-4);
        assert!((value(&settings, SettingField::Height) - 30.).abs() < 1e-4);
    }

    #[test]
    fn the_edited_axis_is_detected() {
        let before = Settings::default();
        let mut after = before;
        after.lock_aspect = false;
        assert_eq!(after.edited_axis(&before), None);
        after.apply(SettingField::Height, 40.);
        assert_eq!(after.edited_axis(&before), Some(Axis::Vertical));
        let mut after = before;
        after.lock_aspect = false;
        after.apply(SettingField::Width, 40.);
        assert_eq!(after.edited_axis(&before), Some(Axis::Horizontal));
    }

    #[test]
    fn a_corrected_aspect_keeps_the_other_dimension() {
        let mut settings = Settings {
            lock_aspect: false,
            ..Settings::default()
        };
        settings.apply(SettingField::Height, 60.);
        // The ellipse could only take 1.5: the width (kept) stays.
        settings.set_aspect_keeping(Axis::Horizontal, 1.5);
        assert!((value(&settings, SettingField::Width) - 30.).abs() < 1e-4);
        assert!((value(&settings, SettingField::Height) - 45.).abs() < 1e-4);

        settings.set_aspect_keeping(Axis::Vertical, 0.5);
        assert!((value(&settings, SettingField::Height) - 45.).abs() < 1e-4);
        assert!((value(&settings, SettingField::Width) - 90.).abs() < 1e-4);
        assert!((settings.aspect() - 0.5).abs() < 1e-4);
    }

    #[test]
    fn the_default_resolution_is_one_megapixel() {
        let mut settings = Settings::default();
        assert_eq!(settings.resolution(), (1024, 1024));
        settings.set_ellipse_aspect(0.5);
        let (width, height) = settings.resolution();
        assert_eq!(settings.pixels(), DEFAULT_PIXELS);
        assert!((width * height).abs_diff(DEFAULT_PIXELS) < 2048);
        assert!((height as f64 / width as f64 - 0.5).abs() < 1e-3);
    }

    #[test]
    fn a_resolution_side_sets_the_other_by_the_aspect() {
        let mut settings = Settings::default();
        settings.set_ellipse_aspect(0.5);
        settings.apply(SettingField::ResolutionWidth, 2000.);
        assert_eq!(settings.resolution(), (2000, 1000));
        assert_eq!(settings.pixels(), 2_000_000);
        settings.apply(SettingField::ResolutionHeight, 300.);
        assert_eq!(settings.resolution(), (600, 300));
    }

    #[test]
    fn changing_the_aspect_keeps_the_total_pixels() {
        let mut settings = Settings::default();
        settings.apply(SettingField::ResolutionWidth, 1500.);
        let pixels = settings.pixels();
        settings.set_ellipse_aspect(2.);
        assert_eq!(settings.pixels(), pixels);
        let (width, height) = settings.resolution();
        assert!((height as f64 / width as f64 - 2.).abs() < 1e-2);
    }

    #[test]
    fn the_resolution_is_bounded_by_its_total_and_its_short_side() {
        let mut settings = Settings::default();
        settings.set_ellipse_aspect(4.);
        // 4096 wide would be 4096 × 16384: over the total.
        settings.apply(SettingField::ResolutionWidth, 4096.);
        assert_eq!(settings.pixels(), MAX_PIXELS);
        let (width, height) = settings.resolution();
        assert_eq!((width, height), (2048, 8192));

        settings.apply(SettingField::ResolutionWidth, 1.);
        let (width, height) = settings.resolution();
        assert_eq!(width, 16);
        assert_eq!(height, 64);

        let (min, max) = SettingField::ResolutionHeight.range(&settings);
        assert_eq!((min, max), (64., 8192.));
    }

    #[test]
    fn resizing_the_ellipse_changes_the_height_not_the_width() {
        let mut settings = Settings::default();
        settings.set_ellipse_aspect(0.5);
        settings.set_ellipse_aspect(0.75);
        assert!((value(&settings, SettingField::Width) - 30.).abs() < 1e-4);
        assert!((value(&settings, SettingField::Height) - 22.5).abs() < 1e-4);
    }

    #[test]
    fn physical_dimensions_stay_inside_their_range_without_losing_the_aspect() {
        let mut settings = Settings::default();
        settings.set_ellipse_aspect(2.);

        settings.apply(SettingField::Width, 1000.);
        assert!((value(&settings, SettingField::Width) - 500.).abs() < 1e-4);
        assert!((value(&settings, SettingField::Height) - 1000.).abs() < 1e-4);

        settings.apply(SettingField::Height, 1000.);
        assert!((value(&settings, SettingField::Width) - 500.).abs() < 1e-4);
        assert!((value(&settings, SettingField::Height) - 1000.).abs() < 1e-4);
    }
}
