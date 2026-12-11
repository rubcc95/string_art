//! Which layer is drawn next.

use crate::layer::Canvas;

/// Decides which layer the computation draws next.
///
/// It knows nothing of boards, walkers or criteria: it only picks layers by
/// their position in the [`Layers`](crate::Layers) and, if it needs to, changes
/// their weights through the [`Canvas`] it receives.
///
/// [`Sequence`] turns any iterator of positions into a schedule.
pub trait Schedule {
    /// Called once, before the computation looks at the weights for the first
    /// time. Nothing by default.
    #[inline]
    fn prepare(&mut self, _canvas: &mut Canvas<'_>) {}

    /// The position of the next layer to draw, or `None` once it is over.
    fn next(&mut self, canvas: &mut Canvas<'_>) -> Option<usize>;

    /// Number of layers left, if known.
    #[inline]
    fn remaining(&self) -> Option<usize> {
        None
    }
}

/// A fixed sequence of layer positions.
#[derive(Clone, Debug)]
pub struct Sequence<I>(pub I);

impl<I: Iterator<Item = usize>> Schedule for Sequence<I> {
    #[inline]
    fn next(&mut self, _: &mut Canvas<'_>) -> Option<usize> {
        self.0.next()
    }

    #[inline]
    fn remaining(&self) -> Option<usize> {
        match self.0.size_hint() {
            (lower, Some(upper)) if lower == upper => Some(lower),
            _ => None,
        }
    }
}
