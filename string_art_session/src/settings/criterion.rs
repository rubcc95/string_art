//! How the lines are chosen.

use rust_i18n::t;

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
