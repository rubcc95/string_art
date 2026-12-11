use string_art_core::geometry::Rect;
use string_art_core::{Coverage, Criterion, Decay, Frac, Scalar, scalar_from_frac};

/// Mean remaining energy of the line, weighed by coverage.
///
/// Indifferent to the line's length, so it tends to pick short lines through
/// dark areas.
#[derive(Clone, Copy, Debug, Default)]
pub struct Mean;

/// The sums [`Mean`] averages: the weighed energy and the coverage.
#[derive(Clone, Copy, Debug, Default)]
pub struct MeanAcc {
    total: Scalar,
    covered: Scalar,
}

impl Criterion for Mean {
    type State = ();
    type Acc = MeanAcc;
    type Score = Scalar;

    #[inline]
    fn init(&self, _rect: Rect<usize>, _weights: &[Frac], _decay: Decay) {}

    #[inline(always)]
    fn add(&self, _: &(), acc: &mut MeanAcc, _pixel: usize, weight: Frac, coverage: Coverage) {
        acc.total += scalar_from_frac(coverage.weigh(weight));
        acc.covered += coverage.mass();
    }

    #[inline(always)]
    fn finish(&self, _: &(), acc: MeanAcc) -> Scalar {
        if acc.covered > Scalar::ZERO {
            acc.total / acc.covered
        } else {
            Scalar::ZERO
        }
    }
}
