//! Core numeric types.
//!
//! There is no configuration: all energy computation uses 64-bit fixed point.

use fixed::types::{U0F32, U32F32};

/// Remaining energy of a pixel. Range `[0, 1)`.
pub type Frac = U0F32;

/// Energy accumulator: 32 integer bits and 32 fractional bits.
///
/// Allows adding many `Frac` values without overflowing before dividing by the
/// number of pixels.
pub type Scalar = U32F32;

/// 8-bit subpixel to `Frac`, replicating the byte across all fractional
/// bits (0 to 0, 128 to ~0.502, 255 to ~1.0).
#[inline]
pub fn frac_from_u8(value: u8) -> Frac {
    Frac::from_bits(u32::from(value) * 0x0101_0101)
}

/// A coverage in `[0, 1]` as a `Frac`. One becomes the largest `Frac`; NaN
/// becomes zero.
#[inline]
pub fn frac_from_f32(value: f32) -> Frac {
    // Float to int casts saturate, and 2^32 - 256 is the largest `f32` below
    // 2^32.
    Frac::from_bits((value.clamp(0.0, 1.0) * 4_294_967_040.0) as u32)
}

/// `Frac` to `Scalar`, so it can accumulate without leaving the range.
#[inline]
pub fn scalar_from_frac(frac: Frac) -> Scalar {
    Scalar::from_bits(u64::from(frac.to_bits()))
}
