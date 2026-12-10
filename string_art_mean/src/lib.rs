use string_art_core::geometry::{Rect, Segment};
use string_art_core::{Criterion, Decay, Frac, Scalar, Walk};

/// Mean remaining energy of the line.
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
        walk.accumulate(key, segment, width, weights)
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
        walk.apply_decay(key, segment, width, weights, decay);
    }
}
