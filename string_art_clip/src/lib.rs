use string_art_core::geometry::{Rect, Segment};
use string_art_core::{Coverage, SegmentId, Walk};
use string_art_raster::{Line, Raster};

/// Walks segments on demand.
///
/// The pixels come from its [`Raster`]. The default, [`Line`], is the integer
/// Bresenham line: the bounding box of each segment is tested once, and
/// fully-inside segments skip the per-pixel bounds test. With an anti-aliasing
/// raster such as `Strip` every pixel comes with the coverage of a thread of
/// the width the computation asks for.
#[derive(Clone, Copy, Debug, Default)]
pub struct Clip<R = Line> {
    raster: R,
}

impl Clip {
    pub fn new() -> Self {
        Self { raster: Line }
    }
}

impl<R: Raster> Clip<R> {
    pub fn with_raster(raster: R) -> Self {
        Self { raster }
    }

    pub fn raster(&self) -> &R {
        &self.raster
    }
}

impl<R: Raster> Walk for Clip<R> {
    #[inline(always)]
    fn for_each(
        &self,
        rect: &Rect<usize>,
        _id: SegmentId,
        segment: &Segment<f32>,
        width: f32,
        visit: impl FnMut(usize, Coverage),
    ) {
        self.raster.for_each(rect, segment, width, visit);
    }
}
