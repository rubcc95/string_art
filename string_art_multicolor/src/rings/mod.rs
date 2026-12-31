//! Concentric rings, to draw the threads from the border towards the center.
//!
//! 1. [`layout`]: the board is split in rings of equal area, following its own
//!    shape (skipping the membrane solver when there is only one ring).
//! 2. [`chord_lengths`]: every segment belongs to the phase of the deepest ring
//!    it touches, and the mean length a segment of each phase runs in each ring
//!    is measured.
//! 3. [`allocate`]: the threads of every color are split among the phases so
//!    that what shows in each ring follows the dithering, knowing that the
//!    threads of the outer phases, laid first, hide the ones that pass below.
//!
//! Ring 0 is the outermost one and ring `n - 1` the center. Phase `k` draws
//! the segments of phase `k` with the rings `0..=k` visible.

mod allocation;
mod chords;
mod layout;

pub(crate) use allocation::{ColorInput, allocate, threads_for};
pub(crate) use chords::{chord_lengths, sample};
pub(crate) use layout::{OUTSIDE, layout};
