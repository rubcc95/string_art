//! What only a work of one thread has.

use rust_i18n::t;
use string_art::Marks;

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
