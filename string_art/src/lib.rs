//! Convert images into thread patterns for creating string art.
//!
//! This crate composes `string_art_core` with its implementations. Each one is
//! behind a feature of the same name, enabled by default:
//!
//! | feature               | provides                                      |
//! |-----------------------|-----------------------------------------------|
//! | `ellipse`             | [`Ellipse`]                                   |
//! | `nail-point`          | [`nails::Point`]                              |
//! | `nail-circular`       | [`nails::Circular`]                           |
//! | `clip`                | [`walk::Clip`]                                |
//! | `cached`              | [`walk::Cached`]                              |
//! | `mean`                | [`criterion::Mean`]                           |
//! | `squared-error`       | [`criterion::SquaredError`], [`criterion::SquaredErrorAlpha`] |
//! | `monochrome`           | [`Monochrome`], [`Marks`]                      |
//! | `multicolor`           | [`Multicolor`]                                 |
//! | `serial`              | [`SerialExec`]                                |
//! | `pool`                | [`Pool`] and its [`PoolExec`]                 |
//!
//! Both walkers take a [`walk::Raster`]: [`walk::Line`] or, to anti-alias a
//! thread of any width, [`walk::Strip`].
//!
//! A computation puts together a [`Board`], a [`Walk`], a [`Criterion`] and the
//! [`Schedule`] that owns the layers and picks them; none of those traits knows
//! about the others.
//!
//! `image` adds the conversions from images, and `serde` the serialization.
#![forbid(unsafe_code)]

pub use string_art_color as color;
pub use string_art_core::{
    ActiveLayer, Candidate, Coverage, Criterion, Decay, Executor, Frac, Plane, Scalar, Schedule,
    SegmentId, Walk, Work, board, computation, coverage, executor, geometry, plane,
    scalar_from_frac, schedule,
};
#[cfg(feature = "ellipse")]
pub use string_art_ellipse as ellipse;

/// How the computation scores each candidate line.
#[cfg(any(feature = "mean", feature = "squared-error"))]
pub mod criterion {
    #[cfg(feature = "mean")]
    pub use string_art_mean::{Mean, MeanAcc};
    #[cfg(feature = "squared-error")]
    pub use string_art_squared_error::{
        AlphaAcc, AlphaScores, ReductionScores, SquaredError, SquaredErrorAlpha, reduction,
        reduction_covered,
    };
}

/// How the computation visits the pixels of a segment.
///
/// Both walkers are generic over a [`Raster`]: [`Line`]
/// (Bresenham, the default) or [`Strip`] (anti-aliased, for threads of any
/// width).
#[cfg(any(feature = "cached", feature = "clip"))]
pub mod walk {
    pub use string_art_raster::{Line, Raster, Strip, StripHit};

    #[cfg(feature = "cached")]
    pub use string_art_cached::{CacheTooLarge, Cached};
    #[cfg(feature = "clip")]
    pub use string_art_clip::Clip;
}

/// Nail shapes.
pub mod nails {
    pub use string_art_nails::{Anchor, Link, NailShape};

    #[cfg(feature = "nail-circular")]
    pub use string_art_nail_circular as circular;
    #[cfg(feature = "nail-circular")]
    pub use string_art_nail_circular::Circular;
    #[cfg(feature = "nail-point")]
    pub use string_art_nail_point::Point;
}

pub use board::Board;
pub use color::Color;
pub use computation::Computation;

#[cfg(feature = "mean")]
pub use criterion::Mean;
#[cfg(feature = "squared-error")]
pub use criterion::{SquaredError, SquaredErrorAlpha};
#[cfg(feature = "ellipse")]
pub use ellipse::Ellipse;
#[cfg(feature = "monochrome")]
pub use string_art_monochrome::{Marks, Monochrome};
#[cfg(feature = "multicolor")]
pub use string_art_multicolor as multicolor;
#[cfg(feature = "multicolor")]
pub use string_art_multicolor::select::{SelectOptions, select_palette};
#[cfg(feature = "multicolor")]
pub use string_art_multicolor::{Multicolor, MulticolorSchedule, Plan, RingPlane, Thread};
#[cfg(feature = "pool")]
pub use string_art_pool::{Pool, PoolExec};
#[cfg(feature = "serial")]
pub use string_art_serial::SerialExec;
#[cfg(feature = "clip")]
pub use walk::Clip;
#[cfg(any(feature = "cached", feature = "clip"))]
pub use walk::Raster;
#[cfg(feature = "cached")]
pub use walk::{CacheTooLarge, Cached};
