//! Everything that makes the kit look like String Art.

use rune::{Color, El, TextStyle, text};
use rune_kit::{Kit, PaletteSeed};

pub const TITLE_BAR_HEIGHT: f32 = 44.;
/// Below this width the image sidebar is replaced by the title-bar picker.
pub const MOBILE_MAX_WIDTH: f32 = 720.;
/// Width from which the full image sidebar is shown instead of the rail.
pub const FULL_SIDEBAR_MIN_WIDTH: f32 = 1000.;
pub const SIDEBAR_WIDTH: f32 = 224.;
pub const SIDEBAR_RAIL_WIDTH: f32 = 64.;
/// Minimum content width (after the sidebar) for preview and form to sit side
/// by side.
pub const SETTINGS_SPLIT_MIN_WIDTH: f32 = 820.;

pub fn kit() -> Kit {
    let accent = Color::srgb(0x2563eb);
    let mut kit = Kit::from_palette(PaletteSeed {
        bg: Color::srgb(0x141417),
        fg: Color::srgb(0xe7e7ea),
        accent,
    });
    // The main action of each screen stands out in the accent colour.
    kit.c.bg_icon_button_contrast = accent;
    kit.c.submit_fg = Color::WHITE;
    kit.c.submit_icon = Color::WHITE;
    kit.popover_escape = true;
    kit
}

/// Colours of what is drawn over the image, whatever the palette.
pub struct OverlayColors {
    /// Darkens the part of the image the computation does not draw.
    pub mask: Color,
    pub nail: Color,
    pub arrow: Color,
    pub arrow_halo: Color,
}

pub fn overlay() -> OverlayColors {
    OverlayColors {
        mask: Color::srgba(0x0f0f12cc),
        nail: Color::srgba(0xe7e7eacc),
        arrow: Color::WHITE,
        arrow_halo: Color::srgba(0x0f0f12e6),
    }
}

/// How the window is divided at its current width.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sidebar {
    Hidden,
    Rail,
    Full,
}

impl Sidebar {
    pub fn for_width(width: f32) -> Self {
        if width < MOBILE_MAX_WIDTH {
            Self::Hidden
        } else if width < FULL_SIDEBAR_MIN_WIDTH {
            Self::Rail
        } else {
            Self::Full
        }
    }

    pub fn width(self) -> f32 {
        match self {
            Self::Hidden => 0.,
            Self::Rail => SIDEBAR_RAIL_WIDTH,
            Self::Full => SIDEBAR_WIDTH,
        }
    }
}

/// Whether the settings fit next to the image.
pub fn split_settings(window_width: f32) -> bool {
    let sidebar = Sidebar::for_width(window_width);
    sidebar != Sidebar::Hidden && window_width - sidebar.width() >= SETTINGS_SPLIT_MIN_WIDTH
}

pub fn title(content: impl Into<String>, k: &Kit) -> El {
    styled(content, k.ty.body_medium, k.c.text_base)
}

pub fn body(content: impl Into<String>, k: &Kit) -> El {
    styled(content, k.ty.ui, k.c.text_base)
}

/// Secondary text, which wraps.
pub fn hint(content: impl Into<String>, k: &Kit) -> El {
    styled(content, k.ty.small, k.c.text_muted).wrap()
}

pub fn error(content: impl Into<String>, k: &Kit) -> El {
    styled(content, k.ty.small, k.c.danger.fg).wrap()
}

fn styled(content: impl Into<String>, style: TextStyle, color: Color) -> El {
    text(content.into()).font(style).color(color)
}
