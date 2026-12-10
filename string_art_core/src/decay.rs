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
    #[inline]
    pub fn compute(&self, weight: Frac) -> Frac {
        match *self {
            Self::Flat(amount) => {
                if weight > amount {
                    weight - amount
                } else {
                    Frac::ZERO
                }
            }
            Self::Percentage(ratio) => ratio * weight,
        }
    }

    /// Like [`Self::compute`] for a thread that covers only `coverage` of the
    /// pixel: the decay is scaled by it. With full coverage it is the same
    /// rule (up to the last bit of a `Frac`).
    #[inline]
    pub fn compute_covered(&self, weight: Frac, coverage: Frac) -> Frac {
        match *self {
            Self::Flat(amount) => weight.saturating_sub(amount * coverage),
            Self::Percentage(ratio) => {
                // weight * (1 - coverage * (1 - ratio))
                let lost = (Frac::MAX - ratio) * coverage;
                weight.saturating_sub(weight * lost)
            }
        }
    }
}
