use string_art_color::{Channel, Color};

/// A thread of the palette: its color and how it lies on the board.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Thread<C> {
    /// Its alpha is how much of what lies below the thread it hides. A color
    /// without alpha is an opaque thread.
    pub color: C,
    /// Width of the thread, in pixels of the image. Positive.
    ///
    /// The threads of a color are always counted by their width, but the
    /// default raster, `Line`, wears the pixels out as if every thread were
    /// one pixel wide. A palette that mixes widths needs `Strip`.
    pub thickness: f32,
}

impl<C> Thread<C> {
    #[inline]
    pub fn new(color: C, thickness: f32) -> Self {
        Self { color, thickness }
    }
}

impl<C: Color> Thread<C> {
    /// The alpha of the color, in `[0, 1]`: 1 is opaque.
    #[inline]
    pub fn opacity(&self) -> f32 {
        self.color.a().to_unit()
    }
}
