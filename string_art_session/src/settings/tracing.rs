//! How the lines become pixels.

use rust_i18n::t;

/// How the computation turns a line into pixels. See [`string_art::walk`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tracing {
    /// One whole pixel wide, whatever the width of the thread.
    #[default]
    Pixel,
    /// As wide as the thread, with the pixels at its edges covered in part.
    Antialiased,
}

impl Tracing {
    pub const ALL: [Self; 2] = [Self::Pixel, Self::Antialiased];

    pub fn label(self) -> String {
        match self {
            Self::Pixel => t!("settings.tracing.pixel"),
            Self::Antialiased => t!("settings.tracing.antialiased"),
        }
        .to_string()
    }

    pub fn hint(self) -> String {
        match self {
            Self::Pixel => t!("settings.tracing.pixel_hint"),
            Self::Antialiased => t!("settings.tracing.antialiased_hint"),
        }
        .to_string()
    }
}
