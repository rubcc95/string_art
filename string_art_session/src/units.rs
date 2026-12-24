//! Units of measurement the user sees, and how they are chosen.
//!
//! Lengths are [`uom`] quantities everywhere; units only matter when a value
//! is shown or typed. The system is picked once at startup, in this order:
//!
//! 1. An explicit `-u-ms-` or `-u-rg-` extension in a language tag
//!    (`STRING_ART_LANG`, the configuration, then the system).
//! 2. The measurement setting of the operating system (native builds).
//! 3. The country: from the time zone on the web, falling back to the region
//!    of the language tags when there is no time zone (and on native builds).
//! 4. Metric.

use std::sync::atomic::{AtomicU8, Ordering};

use icu_locale_core::Locale;
use icu_locale_core::extensions::unicode::key;
use icu_locale_core::preferences::extensions::unicode::keywords::{
    MeasurementSystem, RegionOverride,
};
use rust_i18n::t;
use uom::si::f32::Length;
use uom::si::length::{centimeter, inch, millimeter};

use crate::config::Config;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum UnitSystem {
    #[default]
    Metric,
    Imperial,
}

impl UnitSystem {
    /// Unit of the physical size of the work.
    pub fn size_unit(self) -> LengthUnit {
        match self {
            Self::Metric => LengthUnit::Centimeter,
            Self::Imperial => LengthUnit::Inch,
        }
    }

    /// Unit of the small lengths: nails and thread.
    pub fn detail_unit(self) -> LengthUnit {
        match self {
            Self::Metric => LengthUnit::Millimeter,
            Self::Imperial => LengthUnit::Inch,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LengthUnit {
    Millimeter,
    Centimeter,
    Inch,
}

impl LengthUnit {
    /// The length of `value` units.
    pub fn length(self, value: f64) -> Length {
        let value = value as f32;
        match self {
            Self::Millimeter => Length::new::<millimeter>(value),
            Self::Centimeter => Length::new::<centimeter>(value),
            Self::Inch => Length::new::<inch>(value),
        }
    }

    /// `length` measured in this unit.
    pub fn value(self, length: Length) -> f64 {
        f64::from(match self {
            Self::Millimeter => length.get::<millimeter>(),
            Self::Centimeter => length.get::<centimeter>(),
            Self::Inch => length.get::<inch>(),
        })
    }

    /// The translated symbol, as in CLDR's short unit patterns.
    pub fn symbol(self) -> String {
        match self {
            Self::Millimeter => t!("units.mm"),
            Self::Centimeter => t!("units.cm"),
            Self::Inch => t!("units.in"),
        }
        .to_string()
    }
}

/// Countries that do not use the metric system, after CLDR's
/// `measurementData`. Any country not listed is metric. CLDR also gives the
/// UK system to `GB` and `MM`; they are left metric on purpose, as crafts are
/// measured in centimetres there.
const COUNTRY_SYSTEMS: &[(&str, UnitSystem)] =
    &[("US", UnitSystem::Imperial), ("LR", UnitSystem::Imperial)];

/// Time zones of the countries of [`COUNTRY_SYSTEMS`], from the IANA database
/// (including the old names browsers may still report). A name ending in `/`
/// matches every zone under it.
const TIME_ZONE_COUNTRIES: &[(&str, &str)] = &[
    ("Africa/Monrovia", "LR"),
    ("America/Adak", "US"),
    ("America/Anchorage", "US"),
    ("America/Atka", "US"),
    ("America/Boise", "US"),
    ("America/Chicago", "US"),
    ("America/Denver", "US"),
    ("America/Detroit", "US"),
    ("America/Fort_Wayne", "US"),
    ("America/Indiana/", "US"),
    ("America/Indianapolis", "US"),
    ("America/Juneau", "US"),
    ("America/Kentucky/", "US"),
    ("America/Knox_IN", "US"),
    ("America/Los_Angeles", "US"),
    ("America/Louisville", "US"),
    ("America/Menominee", "US"),
    ("America/Metlakatla", "US"),
    ("America/New_York", "US"),
    ("America/Nome", "US"),
    ("America/North_Dakota/", "US"),
    ("America/Phoenix", "US"),
    ("America/Shiprock", "US"),
    ("America/Sitka", "US"),
    ("America/Yakutat", "US"),
    ("Pacific/Honolulu", "US"),
    ("US/", "US"),
];

fn system_of_country(country: &str) -> UnitSystem {
    COUNTRY_SYSTEMS
        .iter()
        .find_map(|(code, system)| code.eq_ignore_ascii_case(country).then_some(*system))
        .unwrap_or_default()
}

fn system_of_time_zone(zone: &str) -> UnitSystem {
    TIME_ZONE_COUNTRIES
        .iter()
        .find(|(name, _)| {
            if name.ends_with('/') {
                zone.starts_with(name)
            } else {
                zone == *name
            }
        })
        .map_or_else(UnitSystem::default, |(_, country)| {
            system_of_country(country)
        })
}

/// The preference a tag states with `-u-ms-` or, failing that, `-u-rg-`.
fn explicit_system(tag: &Locale) -> Option<UnitSystem> {
    let keywords = &tag.extensions.unicode.keywords;
    let measurement = keywords
        .get(&key!("ms"))
        .and_then(|value| MeasurementSystem::try_from(value).ok());
    if let Some(measurement) = measurement {
        return Some(match measurement {
            MeasurementSystem::Metric => UnitSystem::Metric,
            // Both use inches for small lengths.
            _ => UnitSystem::Imperial,
        });
    }
    keywords
        .get(&key!("rg"))
        .and_then(|value| RegionOverride::try_from(value.clone()).ok())
        .map(|region| system_of_country(region.region.as_str()))
}

/// Applies the order described in the module documentation. `tags` go from the
/// most to the least preferred.
fn resolve(tags: &[&str], os: Option<UnitSystem>, time_zone: Option<&str>) -> UnitSystem {
    let tags: Vec<Locale> = tags.iter().filter_map(|tag| tag.parse().ok()).collect();
    tags.iter()
        .find_map(explicit_system)
        .or(os)
        .or_else(|| time_zone.map(system_of_time_zone))
        .or_else(|| {
            tags.iter()
                .find_map(|tag| tag.id.region)
                .map(|region| system_of_country(region.as_str()))
        })
        .unwrap_or_default()
}

const METRIC_CODE: u8 = 0;
const IMPERIAL_CODE: u8 = 1;

static CURRENT: AtomicU8 = AtomicU8::new(METRIC_CODE);

fn encode(system: UnitSystem) -> u8 {
    match system {
        UnitSystem::Metric => METRIC_CODE,
        UnitSystem::Imperial => IMPERIAL_CODE,
    }
}

fn decode(code: u8) -> UnitSystem {
    match code {
        IMPERIAL_CODE => UnitSystem::Imperial,
        _ => UnitSystem::Metric,
    }
}

/// Detects the unit system from configuration or environment.
pub fn init(config: &Config) {
    let system = config.units.unwrap_or_else(|| {
        #[cfg(not(target_family = "wasm"))]
        let override_tag = std::env::var("STRING_ART_LANG").ok();
        #[cfg(target_family = "wasm")]
        let override_tag: Option<String> = None;
        let system_tag = sys_locale::get_locale();

        let tags: Vec<&str> = [&override_tag, &config.language, &system_tag]
            .into_iter()
            .filter_map(Option::as_deref)
            .collect();
        resolve(
            &tags,
            platform::measurement(),
            platform::time_zone().as_deref(),
        )
    });
    set_current(system);
}

/// Updates the active unit system at runtime.
pub fn set_current(system: UnitSystem) {
    CURRENT.store(encode(system), Ordering::Relaxed);
}

/// The unit system of the UI.
pub fn current() -> UnitSystem {
    decode(CURRENT.load(Ordering::Relaxed))
}

/// Linux and other Unixes: the territory of the `LC_MEASUREMENT` category.
#[cfg(all(unix, not(target_vendor = "apple")))]
mod platform {
    use super::{UnitSystem, system_of_country};

    pub fn measurement() -> Option<UnitSystem> {
        // POSIX precedence; empty variables count as unset.
        let value = ["LC_ALL", "LC_MEASUREMENT", "LANG"]
            .into_iter()
            .filter_map(|name| std::env::var(name).ok())
            .find(|value| !value.is_empty())?;
        from_posix_locale(&value)
    }

    /// `None` for a locale without territory, such as `C`.
    pub fn from_posix_locale(value: &str) -> Option<UnitSystem> {
        let name = value.split(['.', '@']).next()?;
        let (_, territory) = name.split_once('_')?;
        Some(system_of_country(territory))
    }

    pub fn time_zone() -> Option<String> {
        None
    }
}

/// macOS: the measurement system of the current locale, which includes the
/// choice made in the system settings.
#[cfg(target_vendor = "apple")]
mod platform {
    use core_foundation_sys::base::{CFRelease, CFTypeRef};
    use core_foundation_sys::locale::{
        CFLocaleCopyCurrent, CFLocaleGetValue, kCFLocaleMeasurementSystem,
    };
    use core_foundation_sys::string::{CFStringGetCString, CFStringRef, kCFStringEncodingUTF8};

    use super::UnitSystem;

    pub fn measurement() -> Option<UnitSystem> {
        let mut buffer = [0u8; 16];
        // SAFETY: the locale is owned and released here; the value is a
        // CFString borrowed from it and copied into `buffer`, whose length is
        // passed along.
        let copied = unsafe {
            let locale = CFLocaleCopyCurrent();
            if locale.is_null() {
                return None;
            }
            let value: CFTypeRef = CFLocaleGetValue(locale, kCFLocaleMeasurementSystem);
            let copied = !value.is_null()
                && CFStringGetCString(
                    value as CFStringRef,
                    buffer.as_mut_ptr().cast(),
                    buffer.len() as _,
                    kCFStringEncodingUTF8,
                ) != 0;
            CFRelease(locale.cast());
            copied
        };
        if !copied {
            return None;
        }
        // "Metric", "U.S." or "U.K."; the latter is treated as metric, like
        // `GB` in the country table.
        Some(if buffer.starts_with(b"U.S.\0") {
            UnitSystem::Imperial
        } else {
            UnitSystem::Metric
        })
    }

    pub fn time_zone() -> Option<String> {
        None
    }
}

/// Windows: `LOCALE_IMEASURE`, which includes the choice made in the regional
/// settings.
#[cfg(windows)]
mod platform {
    use windows_sys::Win32::Globalization::{
        GetLocaleInfoEx, LOCALE_IMEASURE, LOCALE_RETURN_NUMBER,
    };

    use super::UnitSystem;

    pub fn measurement() -> Option<UnitSystem> {
        let mut value = 0u32;
        // SAFETY: a null name asks for the user's default locale, and with
        // `LOCALE_RETURN_NUMBER` the buffer is a `u32`, two UTF-16 units.
        let written = unsafe {
            GetLocaleInfoEx(
                std::ptr::null(),
                LOCALE_IMEASURE | LOCALE_RETURN_NUMBER,
                (&raw mut value).cast(),
                2,
            )
        };
        match (written, value) {
            (0, _) => None,
            (_, 1) => Some(UnitSystem::Imperial),
            _ => Some(UnitSystem::Metric),
        }
    }

    pub fn time_zone() -> Option<String> {
        None
    }
}

/// Web: browsers expose no measurement setting, only the time zone.
#[cfg(target_family = "wasm")]
mod platform {
    use js_sys::{Array, Intl, Object, Reflect};

    use super::UnitSystem;

    pub fn measurement() -> Option<UnitSystem> {
        None
    }

    pub fn time_zone() -> Option<String> {
        let format = Intl::DateTimeFormat::new(&Array::new(), &Object::new());
        Reflect::get(&format.resolved_options(), &"timeZone".into())
            .ok()?
            .as_string()
            .filter(|zone| !zone.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::UnitSystem::{Imperial, Metric};
    use super::*;

    #[test]
    fn only_listed_countries_are_imperial() {
        for country in ["US", "us", "LR"] {
            assert_eq!(system_of_country(country), Imperial, "{country}");
        }
        for country in ["ES", "GB", "MM", "JP", "ZZ"] {
            assert_eq!(system_of_country(country), Metric, "{country}");
        }
    }

    #[test]
    fn time_zones_map_to_their_country() {
        for zone in [
            "America/New_York",
            "America/Indiana/Knox",
            "US/Pacific",
            "Africa/Monrovia",
        ] {
            assert_eq!(system_of_time_zone(zone), Imperial, "{zone}");
        }
        for zone in [
            "Europe/Madrid",
            "America/Toronto",
            "America/Creston",
            "America/Mexico_City",
            "UTC",
        ] {
            assert_eq!(system_of_time_zone(zone), Metric, "{zone}");
        }
    }

    #[test]
    fn an_explicit_extension_wins() {
        let os = Some(Imperial);
        assert_eq!(resolve(&["en-US-u-ms-metric"], os, None), Metric);
        assert_eq!(
            resolve(&["es-ES-u-ms-ussystem"], Some(Metric), None),
            Imperial
        );
        assert_eq!(resolve(&["es-u-ms-uksystem"], None, None), Imperial);
        assert_eq!(resolve(&["en-US-u-rg-eszzzz"], os, None), Metric);
        // From a less preferred tag too.
        assert_eq!(resolve(&["es", "en-US-u-ms-metric"], os, None), Metric);
    }

    #[test]
    fn the_system_setting_wins_over_the_country() {
        assert_eq!(
            resolve(&["en-US"], Some(Metric), Some("America/Chicago")),
            Metric
        );
    }

    #[test]
    fn the_time_zone_wins_over_the_region_of_the_language() {
        assert_eq!(resolve(&["en-US"], None, Some("Europe/Madrid")), Metric);
        assert_eq!(resolve(&["es"], None, Some("America/Chicago")), Imperial);
    }

    #[test]
    fn without_a_time_zone_the_region_decides() {
        assert_eq!(resolve(&["en-US"], None, None), Imperial);
        assert_eq!(resolve(&["es", "en-US"], None, None), Imperial);
        assert_eq!(resolve(&["es-ES", "en-US"], None, None), Metric);
        assert_eq!(resolve(&["en"], None, None), Metric);
        assert_eq!(resolve(&["not a tag"], None, None), Metric);
        assert_eq!(resolve(&[], None, None), Metric);
    }

    #[cfg(all(unix, not(target_vendor = "apple")))]
    #[test]
    fn posix_locales_give_their_territory() {
        use platform::from_posix_locale;
        assert_eq!(from_posix_locale("en_US.UTF-8"), Some(Imperial));
        assert_eq!(from_posix_locale("es_ES@euro"), Some(Metric));
        assert_eq!(from_posix_locale("C"), None);
        assert_eq!(from_posix_locale("C.UTF-8"), None);
        assert_eq!(from_posix_locale("POSIX"), None);
    }

    #[test]
    fn units_convert_both_ways() {
        let length = LengthUnit::Inch.length(1.);
        assert!((LengthUnit::Millimeter.value(length) - 25.4).abs() < 1e-4);
        assert!((LengthUnit::Centimeter.value(length) - 2.54).abs() < 1e-5);
    }
}
