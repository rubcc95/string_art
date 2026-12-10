use string_art_core::geometry::{Rect, Segment};
use string_art_core::{Criterion, Decay, Frac, Scalar, Walk, scalar_from_frac};

/// Mean remaining energy of the line, weighed by coverage.
///
/// Indifferent to the line's length, so it tends to pick short lines through
/// dark areas.
#[derive(Clone, Copy, Debug, Default)]
pub struct Mean;

impl Criterion for Mean {
    type Scores = ();
    type Score = Scalar;

    #[inline]
    fn init(&self, _rect: Rect<usize>, _weights: &[Frac], _decay: Decay) {}

    #[inline]
    fn score<W: Walk>(
        &self,
        walk: &W,
        key: usize,
        segment: &Segment<f32>,
        width: f32,
        weights: &[Frac],
        _scores: &(),
    ) -> Scalar {
        let mut total = Scalar::ZERO;
        let mut covered = Scalar::ZERO;
        walk.for_each(key, segment, width, |index, coverage| {
            total += scalar_from_frac(coverage.weigh(weights[index]));
            covered += coverage.mass();
        });
        if covered > Scalar::ZERO {
            total / covered
        } else {
            Scalar::ZERO
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline]
    fn apply<W: Walk>(
        &self,
        walk: &W,
        key: usize,
        segment: &Segment<f32>,
        width: f32,
        weights: &mut [Frac],
        _scores: &mut (),
        decay: Decay,
    ) {
        walk.for_each(key, segment, width, |index, coverage| {
            weights[index] = decay.apply(weights[index], coverage);
        });
    }
}
