//! Multicolor pipeline for string_art.

pub mod dither;
pub mod interleave;
mod multicolor;
pub mod quota;
pub mod rings;
pub mod space;
pub mod weighting;

pub use multicolor::{Multicolor, MulticolorIndex};
