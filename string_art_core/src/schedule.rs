//! Which layer is drawn next.

use crate::geometry::Rect;
use crate::plane::Plane;

/// The layer a [`Schedule`] hands to the computation for one step.
pub struct ActiveLayer<'a, P> {
    pub index: usize,
    pub width: f32,
    pub plane: &'a mut P,
}

/// Owns the energy planes of a computation and decides which layer is drawn
/// next.
///
/// It knows nothing of boards, walkers or criteria: it only exposes the grid
/// rectangle, its layers for initialization/decay updates, and the active layer
/// for each step. If it changes what a layer's [`Plane::get`] yields outside
/// of drawing, it calls the `refresh` callback with that layer's index and
/// updated plane so the computation can rebuild its criterion state.
pub trait Schedule {
    /// Plane type stored by the schedule.
    type Plane: Plane;

    /// The pixel rectangle the planes cover.
    fn rect(&self) -> Rect<usize>;

    /// Read-only view of every layer's plane and thread width, in index order.
    fn layers(&self) -> impl ExactSizeIterator<Item = (&Self::Plane, f32)>;

    /// What scales the decay of `layer`, read once, at the start: how much of
    /// what lies below it its thread hides, in `(0, 1]`, times how many pixels
    /// wide it is if the raster does not account for that.
    #[inline]
    fn opacity(&self, _layer: usize) -> f32 {
        1.
    }

    /// The next layer to draw, or `None` once it is over.
    ///
    /// Call `refresh(layer, plane)` for any layer whose visible values changed
    /// outside of drawing.
    fn next(
        &mut self,
        refresh: impl FnMut(usize, &Self::Plane),
    ) -> Option<ActiveLayer<'_, Self::Plane>>;

    /// Number of steps left, if known.
    #[inline]
    fn remaining(&self) -> Option<usize> {
        None
    }
}
