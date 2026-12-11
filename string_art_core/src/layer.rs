//! The layers of a computation: one per thread color, with the weights the
//! threads of that color wear out.
//!
//! The layers are data: a [`Layer`] is a color, the width of its thread and
//! its weights. Once the computation owns them ([`Layers`]) the only way to
//! change the weights from outside is a [`Canvas`], which a
//! [`Schedule`](crate::Schedule) receives. The canvas records every change,
//! so the computation always knows which layers need their criterion state
//! rebuilt: there is no flag to forget.
//!
//! # Hidden pixels
//!
//! A canvas can [`hide`](Canvas::hide) pixels of a layer: their weight drops
//! to zero, so no candidate scores them, but their energy is kept apart and
//! keeps wearing out with every line of that layer that crosses them.
//! [`reveal`](Canvas::reveal) brings it back. [`release`](Canvas::release)
//! drops what is kept apart once nothing is hidden any more, so the lines stop
//! paying for it.

use crate::geometry::Rect;
use crate::num::Frac;

/// A thread color and the weights it is drawn against.
#[derive(Clone, Debug)]
pub struct Layer<C> {
    pub color: C,
    /// Width of the thread, in pixels. It reaches the walker, which ignores it
    /// unless it anti-aliases.
    pub width: f32,
    /// Remaining energy of every pixel, row-major.
    pub weights: Vec<Frac>,
}

impl<C> Layer<C> {
    /// A layer drawn with a thread one pixel wide.
    #[inline]
    pub fn new(color: C, weights: Vec<Frac>) -> Self {
        Self {
            color,
            width: 1.0,
            weights,
        }
    }

    /// The same layer, drawn with a thread `width` pixels wide.
    #[inline]
    pub fn with_width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }
}

/// The weights of a layer do not cover its rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("The length of the weights does not match the area of the rectangle.")]
pub struct RectAreaError;

/// The weights of one layer and what the canvas keeps of them.
#[derive(Clone, Debug)]
struct Plane {
    weights: Vec<Frac>,
    /// Energy of every pixel while some of them are hidden.
    reserve: Option<Vec<Frac>>,
    /// Whether the weights changed through a canvas since the last check.
    dirty: bool,
}

/// The layers a computation draws, all of them covering the same rectangle.
#[derive(Clone, Debug)]
pub struct Layers<C> {
    rect: Rect<usize>,
    colors: Vec<C>,
    widths: Vec<f32>,
    planes: Vec<Plane>,
}

impl<C> Layers<C> {
    /// The layers, whose weights must cover `rect` row-major.
    pub fn new(
        rect: Rect<usize>,
        layers: impl IntoIterator<Item = Layer<C>>,
    ) -> Result<Self, RectAreaError> {
        let mut this = Self {
            rect,
            colors: Vec::new(),
            widths: Vec::new(),
            planes: Vec::new(),
        };
        for layer in layers {
            if layer.weights.len() != rect.area() {
                return Err(RectAreaError);
            }
            this.colors.push(layer.color);
            this.widths.push(layer.width);
            this.planes.push(Plane {
                weights: layer.weights,
                reserve: None,
                dirty: false,
            });
        }
        Ok(this)
    }

    /// The rectangle every layer covers.
    #[inline]
    pub fn rect(&self) -> Rect<usize> {
        self.rect
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.planes.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.planes.is_empty()
    }

    #[inline]
    pub fn color(&self, layer: usize) -> &C {
        &self.colors[layer]
    }

    #[inline]
    pub fn colors(&self) -> &[C] {
        &self.colors
    }

    #[inline]
    pub fn width(&self, layer: usize) -> f32 {
        self.widths[layer]
    }

    /// The weights candidates are scored against (zero where hidden).
    #[inline]
    pub fn weights(&self, layer: usize) -> &[Frac] {
        &self.planes[layer].weights
    }

    /// The energy of every pixel, hidden or not, while something is hidden.
    #[inline]
    pub fn reserve(&self, layer: usize) -> Option<&[Frac]> {
        self.planes[layer].reserve.as_deref()
    }

    /// A canvas over the layers.
    #[inline]
    pub fn canvas(&mut self) -> Canvas<'_> {
        Canvas {
            planes: &mut self.planes,
        }
    }

    /// Whether `layer` changed through a canvas since the last call, clearing
    /// the mark.
    #[inline]
    pub(crate) fn take_dirty(&mut self, layer: usize) -> bool {
        core::mem::take(&mut self.planes[layer].dirty)
    }

    /// The weights of `layer` and its reserve, to decay them.
    #[inline]
    pub(crate) fn planes_mut(&mut self, layer: usize) -> (&mut [Frac], Option<&mut [Frac]>) {
        let plane = &mut self.planes[layer];
        (&mut plane.weights, plane.reserve.as_deref_mut())
    }
}

/// Changes the weights of the layers, recording which ones changed.
pub struct Canvas<'a> {
    planes: &'a mut [Plane],
}

impl Canvas<'_> {
    /// Number of layers.
    #[inline]
    pub fn len(&self) -> usize {
        self.planes.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.planes.is_empty()
    }

    /// The weights of `layer` (zero where hidden).
    #[inline]
    pub fn weights(&self, layer: usize) -> &[Frac] {
        &self.planes[layer].weights
    }

    /// The weights of `layer`, to change them.
    ///
    /// Writing a hidden pixel does not touch the energy kept apart for it.
    #[inline]
    pub fn weights_mut(&mut self, layer: usize) -> &mut [Frac] {
        let plane = &mut self.planes[layer];
        plane.dirty = true;
        &mut plane.weights
    }

    /// Whether `layer` keeps hidden energy apart.
    #[inline]
    pub fn is_hiding(&self, layer: usize) -> bool {
        self.planes[layer].reserve.is_some()
    }

    /// Hides the pixels of `layer` for which `hide` holds: their weight drops
    /// to zero and their energy is kept apart, wearing out with every line of
    /// the layer.
    pub fn hide(&mut self, layer: usize, mut hide: impl FnMut(usize) -> bool) {
        let plane = &mut self.planes[layer];
        plane.dirty = true;
        let reserve = plane
            .reserve
            .get_or_insert_with(|| plane.weights.clone());
        // The reserve always holds the energy of every pixel: the shown ones
        // wear out in both buffers alike.
        debug_assert_eq!(reserve.len(), plane.weights.len());
        for (pixel, weight) in plane.weights.iter_mut().enumerate() {
            if hide(pixel) {
                *weight = Frac::ZERO;
            }
        }
    }

    /// Shows again the pixels of `layer` for which `reveal` holds, with the
    /// energy kept for them. Does nothing if nothing is hidden.
    pub fn reveal(&mut self, layer: usize, mut reveal: impl FnMut(usize) -> bool) {
        let plane = &mut self.planes[layer];
        let Some(reserve) = &plane.reserve else {
            return;
        };
        plane.dirty = true;
        for (pixel, (weight, &kept)) in plane.weights.iter_mut().zip(reserve).enumerate() {
            if reveal(pixel) {
                *weight = kept;
            }
        }
    }

    /// Stops keeping hidden energy for `layer`: the pixels still hidden stay
    /// at zero for good.
    #[inline]
    pub fn release(&mut self, layer: usize) {
        self.planes[layer].reserve = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layers() -> Layers<()> {
        let weights = (0..4).map(|i| Frac::from_bits(i * 1000 + 1)).collect();
        Layers::new(Rect::new(2usize, 2usize), [Layer::new((), weights)]).unwrap()
    }

    #[test]
    fn the_weights_must_cover_the_rect() {
        let layer = Layer::new((), vec![Frac::ZERO; 3]);
        assert_eq!(
            Layers::new(Rect::new(2usize, 2usize), [layer]).err(),
            Some(RectAreaError)
        );
    }

    #[test]
    fn hide_and_reveal_keep_the_energy_and_mark_the_layer() {
        let mut layers = layers();
        let before = layers.weights(0).to_vec();
        assert!(!layers.take_dirty(0));

        layers.canvas().hide(0, |p| p % 2 == 1);
        assert!(layers.take_dirty(0));
        assert_eq!(layers.weights(0)[1], Frac::ZERO);
        assert_eq!(layers.weights(0)[0], before[0]);
        assert_eq!(layers.reserve(0), Some(&before[..]));

        layers.canvas().reveal(0, |p| p == 1);
        assert!(layers.take_dirty(0));
        assert_eq!(layers.weights(0)[1], before[1]);
        assert_eq!(layers.weights(0)[3], Frac::ZERO);

        layers.canvas().release(0);
        assert_eq!(layers.reserve(0), None);
        layers.canvas().reveal(0, |_| true);
        assert!(!layers.take_dirty(0), "nothing is hidden any more");
        assert_eq!(layers.weights(0)[3], Frac::ZERO);
    }
}
