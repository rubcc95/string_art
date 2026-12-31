//! Multicolor schedule for string_art.

mod background;
pub mod dither;
pub mod interleave;
mod multicolor;
pub mod quota;
pub mod ring_chords;
mod rings;
pub mod select;
pub mod space;
mod thread;
pub mod weighting;

pub use multicolor::{Multicolor, MulticolorSchedule, Plan, RingPlane, WeightExecutor};
pub use thread::Thread;
