//! Where the dithering chooses the colors.

use rust_i18n::t;
use string_art::multicolor::space::{Coords, OkLab, Selection, Srgb};

/// The space where the dithering looks for the nearest thread.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DitherSpace {
    /// Neutral.
    #[default]
    Srgb,
    /// More vivid.
    OkLab,
}

impl DitherSpace {
    pub const ALL: [Self; 2] = [Self::Srgb, Self::OkLab];

    /// The names of the spaces are the same in every language.
    pub fn label(self) -> &'static str {
        match self {
            Self::Srgb => "sRGB",
            Self::OkLab => "OkLab",
        }
    }

    pub fn hint(self) -> String {
        match self {
            Self::Srgb => t!("settings.dither_space.srgb_hint"),
            Self::OkLab => t!("settings.dither_space.oklab_hint"),
        }
        .to_string()
    }
}

impl Selection for DitherSpace {
    #[inline]
    fn from_linear(&self, linear: Coords) -> Coords {
        match self {
            Self::Srgb => Srgb.from_linear(linear),
            Self::OkLab => OkLab.from_linear(linear),
        }
    }
}
