//! Multicolor schedule for string_art.

pub mod dither;
pub mod interleave;
mod multicolor;
pub mod quota;
pub mod ring_chords;
pub mod rings;
pub mod select;
pub mod space;
mod thread;
pub mod weighting;

pub use multicolor::{Multicolor, MulticolorSchedule, RectMismatch};
pub use rings::RingOptions;
pub use thread::Thread;
