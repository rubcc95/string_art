//! Core of string_art: the computation and the traits it is generic over.
//!
//! Implementations live in their own crates:
//!
//! * [`nails::Builder`] / [`nails::Handle`]: nail shapes.
//! * [`board::Board`]: the set of candidate segments.
//! * [`criterion::Criterion`]: how candidate lines are scored.
//! * [`walk::Walk`]: where the pixels of a segment come from.
//! * [`raster::Raster`]: how a segment becomes pixels, with or without
//!   anti-aliasing.
//! * [`computation::Pipeline`]: the sequence of colors to draw.
//! * [`Executor`]: where the search runs (from `string_art_executor`).
#![forbid(unsafe_code)]

pub mod board;
pub mod computation;
pub mod coverage;
pub mod criterion;
pub mod nails;
pub mod raster;
pub mod walk;

mod decay;
mod num;

pub use string_art_geometry as geometry;

pub use board::Board;
pub use computation::Computation;
pub use coverage::Coverage;
pub use criterion::Criterion;
pub use decay::Decay;
pub use num::{Frac, Scalar, frac_from_f32, frac_from_u8, scalar_from_frac};
pub use raster::Raster;
pub use string_art_executor::{Executor, Work};
pub use walk::Walk;
