use crate::coverage::Coverage;
use crate::num::Frac;

/// How a pixel's energy is reduced when a thread passes over it.
#[derive(Clone, Copy, Debug)]
pub enum Decay {
    /// Subtracts a fixed amount. Saturates at zero.
    Flat(Frac),
    /// Keeps a percentage of the energy (between 0 and 1).
    Percentage(Frac),
}

impl Decay {
    /// The decay of a thread that covers the pixel whole.
    #[inline(always)]
    pub fn compute(&self, weight: Frac) -> Frac {
        match *self {
            Self::Flat(amount) => weight.saturating_sub(amount),
            Self::Percentage(ratio) => ratio * weight,
        }
    }

    /// The decay of a thread that covers `coverage` of the pixel: the covered
    /// part takes the whole decay and the rest keeps its energy, so the pixel
    /// ends at `c·compute(w) + (1 − c)·w`. Written as the whole decay plus
    /// what the uncovered part keeps, it is exactly [`Self::compute`] for
    /// [`Coverage::FULL`].
    #[inline(always)]
    pub fn apply(&self, weight: Frac, coverage: Coverage) -> Frac {
        let after = self.compute(weight);
        after + coverage.left_out(weight - after)
    }
}
