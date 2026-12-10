/// A thread of the palette: its color and how it lies on the board.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Thread<C> {
    pub color: C,
    /// How much of what lies below the thread it hides, in `(0, 1]`: 1 is
    /// opaque.
    pub opacity: f32,
    /// Width of the thread, in pixels of the image. Positive.
    pub thickness: f32,
}

impl<C> Thread<C> {
    #[inline]
    pub fn new(color: C, opacity: f32, thickness: f32) -> Self {
        Self {
            color,
            opacity,
            thickness,
        }
    }

    /// An opaque thread one pixel wide.
    #[inline]
    pub fn opaque(color: C) -> Self {
        Self::new(color, 1., 1.)
    }
}
