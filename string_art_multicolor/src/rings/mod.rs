//! Concentric rings, to draw the threads from the border towards the center.
//!
//! 1. [`Layout`]: the board is split in rings of equal area, following its own
//!    shape: the depth of a pixel is the height of a membrane fixed to the
//!    border of the board and inflated with uniform pressure.
//! 2. [`ChordStats`]: every segment of the board belongs to the phase of the
//!    deepest ring it touches, and the mean length a segment of each phase
//!    runs in each ring is measured.
//! 3. [`allocate`]: the threads of every color are split among the phases so
//!    that what shows in each ring follows the dithering, knowing that the
//!    threads of the outer phases, laid first, hide the ones that pass below.
//!
//! Ring 0 is the outermost one and ring `n - 1` the center. Phase `k` draws
//! the segments of phase `k` with the rings `0..=k` visible.

mod allocation;
mod chords;
mod layout;

pub use allocation::{Allocation, allocate};
pub use chords::ChordStats;
pub use layout::{Layout, OUTSIDE};

/// How the rings are formed and filled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RingOptions {
    /// Number of rings, in `1..=254`. One ring only restricts the threads to
    /// the board.
    pub count: u8,
}

impl Default for RingOptions {
    fn default() -> Self {
        Self { count: 1 }
    }
}
