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
    /// The decay of a thread that hides only `opacity`, in `(0, 1]`, of what
    /// lies below it: it wears out that part of what this decay does. Over 1,
    /// as for a thread wider than the line drawn for it, it wears out more, up
    /// to the whole energy.
    ///
    /// `f64` holds every `Frac`, so an opaque thread gets this very decay.
    pub fn with_opacity(self, opacity: f32) -> Self {
        let opacity = f64::from(opacity);
        match self {
            Self::Flat(amount) => {
                Self::Flat(Frac::saturating_from_num(amount.to_num::<f64>() * opacity))
            }
            Self::Percentage(ratio) => Self::Percentage(Frac::saturating_from_num(
                1. - opacity * (1. - ratio.to_num::<f64>()),
            )),
        }
    }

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

#[cfg(test)]
mod tests {
    use super::*;

    fn bits(decay: Decay) -> (bool, u32) {
        match decay {
            Decay::Flat(v) => (true, v.to_bits()),
            Decay::Percentage(v) => (false, v.to_bits()),
        }
    }

    #[test]
    fn an_opaque_thread_keeps_the_decay_to_the_bit() {
        for value in [0, 1, 0x1999_999a, 0x8000_0001, u32::MAX - 1, u32::MAX] {
            for decay in [
                Decay::Flat(Frac::from_bits(value)),
                Decay::Percentage(Frac::from_bits(value)),
            ] {
                assert_eq!(bits(decay.with_opacity(1.)), bits(decay));
            }
        }
    }

    #[test]
    fn a_translucent_thread_wears_out_its_share() {
        let half = |decay: Decay| {
            decay
                .with_opacity(0.5)
                .compute(Frac::from_num(0.8))
                .to_num::<f64>()
        };
        // An opaque one would leave 0.6 and 0.08 out of 0.8.
        assert!((half(Decay::Flat(Frac::from_num(0.2))) - 0.7).abs() < 1e-6);
        assert!((half(Decay::Percentage(Frac::from_num(0.1))) - 0.44).abs() < 1e-6);
    }
}
