//! How much of a pixel the thread covers.

use crate::num::{Frac, Scalar, scalar_from_frac};

/// The fraction of a pixel a thread covers, in `(0, 1]`.
///
/// It keeps the part left uncovered, a `Frac` in `[0, 1)`: one, the coverage
/// of a pixel the thread covers whole, is exactly zero. A pixel with no
/// coverage is never visited, so it needs no value.
///
/// Everything that depends on the coverage is written as what a whole
/// coverage gives, corrected by a term proportional to the uncovered part. A
/// raster that does not anti-alias yields [`Coverage::FULL`]: every correction
/// multiplies by a constant zero and folds away once inlined.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Coverage {
    uncovered: Frac,
}

impl Coverage {
    /// The pixel is covered whole.
    pub const FULL: Self = Self {
        uncovered: Frac::ZERO,
    };

    /// The coverage that leaves `uncovered` of the pixel out.
    #[inline(always)]
    pub const fn from_uncovered(uncovered: Frac) -> Self {
        Self { uncovered }
    }

    /// Whether the pixel is covered whole. A constant `true` for a raster
    /// that does not anti-alias, so a branch on it folds away.
    #[inline(always)]
    pub fn is_full(self) -> bool {
        self.uncovered == Frac::ZERO
    }

    /// The part of the pixel left out.
    #[inline(always)]
    pub const fn uncovered(self) -> Frac {
        self.uncovered
    }

    /// The share of `value` that falls on the uncovered part: zero for
    /// [`Coverage::FULL`].
    #[inline(always)]
    pub fn left_out(self, value: Frac) -> Frac {
        self.uncovered * value
    }

    /// `value` weighed by the coverage.
    #[inline(always)]
    pub fn weigh(self, value: Frac) -> Frac {
        value - self.left_out(value)
    }

    /// The coverage itself, to average by: one for [`Coverage::FULL`].
    #[inline(always)]
    pub fn mass(self) -> Scalar {
        Scalar::ONE - scalar_from_frac(self.uncovered)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_coverage_changes_nothing() {
        for bits in [0, 1, 0x8000_0000, u32::MAX] {
            let value = Frac::from_bits(bits);
            assert_eq!(Coverage::FULL.weigh(value), value);
            assert_eq!(Coverage::FULL.left_out(value), Frac::ZERO);
        }
        assert_eq!(Coverage::FULL.mass(), Scalar::ONE);
    }

    #[test]
    fn half_coverage_weighs_half() {
        let half = Coverage::from_uncovered(Frac::from_bits(0x8000_0000));
        assert_eq!(half.mass(), Scalar::from_num(0.5));
        assert_eq!(
            half.weigh(Frac::from_bits(0x8000_0000)),
            Frac::from_bits(0x4000_0000)
        );
    }
}
