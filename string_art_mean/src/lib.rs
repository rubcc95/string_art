use string_art_core::geometry::Rect;
use string_art_core::{Coverage, Criterion, Decay, Plane, Scalar, scalar_from_frac};

/// Mean remaining energy of the line, weighed by coverage.
///
/// Indifferent to the line's length, so it tends to pick short lines through
/// dark areas.
#[derive(Clone, Copy, Debug, Default)]
pub struct Mean;

/// The sums [`Mean`] averages: the weighed energy and the coverage.
///
/// The coverage is kept as the pixel count minus the uncovered parts, not as
/// a sum of masses: without anti-aliasing the uncovered parts are a constant
/// zero and fold away, and the count comes from the length of the walk. A
/// sum of masses would add one per pixel in the hottest loop.
#[derive(Clone, Copy, Debug, Default)]
pub struct MeanAcc {
    total: Scalar,
    len: u32,
    uncovered: Scalar,
}

impl Criterion for Mean {
    type State = ();
    type Acc = MeanAcc;
    type Score = Scalar;

    #[inline]
    fn init<P: Plane>(&self, _rect: Rect<usize>, _plane: &P, _decay: Decay) {}

    #[inline(always)]
    fn add<P: Plane>(
        &self,
        _: &(),
        acc: &mut MeanAcc,
        plane: &P,
        pixel: usize,
        coverage: Coverage,
    ) {
        acc.total += scalar_from_frac(coverage.weigh(plane.get(pixel)));
        acc.len += 1;
        acc.uncovered += scalar_from_frac(coverage.uncovered());
    }

    #[inline(always)]
    fn finish(&self, _: &(), acc: MeanAcc) -> Scalar {
        // Exactly the sum of the masses: `Σ (1 − u) = L − Σ u`.
        let covered = Scalar::from_num(acc.len) - acc.uncovered;
        if covered > Scalar::ZERO {
            acc.total / covered
        } else {
            Scalar::ZERO
        }
    }
}
