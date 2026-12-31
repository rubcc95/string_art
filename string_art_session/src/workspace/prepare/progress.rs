//! How far a job is, for whoever waits for it.

use std::sync::atomic::{AtomicU8, Ordering};

use rust_i18n::t;

/// What a job is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    /// Not started.
    #[default]
    Waiting,
    /// Cropping and rescaling the image.
    Image,
    /// Building the lines between the nails.
    Board,
    /// Sharing the image out among the threads, and the board in rings.
    Colors,
    /// Finding the pixels of every line.
    Cache,
}

impl Stage {
    const ALL: [Self; 5] = [
        Self::Waiting,
        Self::Image,
        Self::Board,
        Self::Colors,
        Self::Cache,
    ];

    pub fn label(self) -> String {
        match self {
            Self::Waiting => t!("workspace.preparing_board"),
            Self::Image => t!("workspace.preparing.image"),
            Self::Board => t!("workspace.preparing.board"),
            Self::Colors => t!("workspace.preparing.colors"),
            Self::Cache => t!("workspace.preparing.cache"),
        }
        .to_string()
    }
}

/// The stage of a job, written by its thread and read by the interface.
#[derive(Debug, Default)]
pub struct Progress(AtomicU8);

impl Progress {
    pub fn enter(&self, stage: Stage) {
        self.0.store(stage as u8, Ordering::Relaxed);
    }

    pub fn stage(&self) -> Stage {
        let stage = Stage::ALL.get(usize::from(self.0.load(Ordering::Relaxed)));
        stage.copied().unwrap_or_default()
    }
}
