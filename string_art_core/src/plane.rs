//! The pixel energies of one layer.
//!
//! A [`Plane`] separates what candidates are scored against ([`Plane::get`])
//! from the stored energy worn out by drawn lines ([`Plane::get_mut`]). Plain
//! layers use `Vec<Frac>` directly; a schedule that hides pixels from scoring
//! can wrap its weights in a custom [`Plane`] without keeping a second copy of
//! the energies.

use crate::num::Frac;

/// The pixel energies of one layer.
///
/// [`Plane::get`] yields the value candidates are scored against, while
/// [`Plane::get_mut`] exposes the stored value that drawn lines wear out.
pub trait Plane {
    /// Number of pixels in the plane.
    fn len(&self) -> usize;

    /// Whether the plane has no pixels.
    #[inline]
    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The value of `pixel` that candidates are scored against.
    fn get(&self, pixel: usize) -> Frac;

    /// Mutable access to the stored energy of `pixel`.
    fn get_mut(&mut self, pixel: usize) -> &mut Frac;
}

impl Plane for Vec<Frac> {
    #[inline(always)]
    fn len(&self) -> usize {
        self.len()
    }

    #[inline(always)]
    fn is_empty(&self) -> bool {
        self.is_empty()
    }

    #[inline(always)]
    fn get(&self, pixel: usize) -> Frac {
        self[pixel]
    }

    #[inline(always)]
    fn get_mut(&mut self, pixel: usize) -> &mut Frac {
        &mut self[pixel]
    }
}
