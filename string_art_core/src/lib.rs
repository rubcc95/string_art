//! Core of string_art: the computation and the traits it is generic over.
//!
//! Every trait only speaks the shared vocabulary of this crate ([`Frac`],
//! [`Coverage`], [`Decay`], [`SegmentId`], the geometry). None of them
//! mentions another: [`Computation`] is the only place that puts them
//! together.
//!
//! * [`Board`]: the candidate segments and how they chain.
//! * [`Walk`]: the pixels of a segment.
//! * [`Criterion`]: how the pixels of a candidate are scored.
//! * [`Schedule`]: owns the [`Plane`] of pixel energies for each layer and
//!   decides which one is drawn next.
//! * [`Executor`]: where the search runs (from `string_art_executor`).
//!
//! Implementations live in their own crates.
#![forbid(unsafe_code)]

pub mod board;
pub mod computation;
pub mod coverage;
pub mod criterion;
pub mod plane;
pub mod schedule;
pub mod walk;

mod decay;
mod num;

pub use string_art_geometry as geometry;

pub use board::{Board, Candidate, SegmentId};
pub use computation::{Computation, ComputationExecutor};
pub use coverage::Coverage;
pub use criterion::Criterion;
pub use decay::Decay;
pub use num::{Frac, Scalar, frac_from_f32, frac_from_u8, scalar_from_frac};
pub use plane::Plane;
pub use schedule::{ActiveLayer, Schedule};
pub use string_art_executor as executor;
pub use string_art_executor::{Executor, Work};
pub use walk::Walk;
