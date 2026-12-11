use string_art_core::geometry::{Rect, Segment};
use string_art_core::{Coverage, SegmentId, Walk};
use string_art_raster::{Line, Raster};
use thiserror::Error;

/// Precomputes the pixels of every segment of a board.
///
/// It is built from the segments in id order (`Board::segments`), and reads
/// back the pixels of a segment by its id.
///
/// What it stores of each pixel is decided by its [`Raster`]. The default,
/// [`Line`], keeps the flat index (four bytes). An anti-aliasing raster such
/// as `Strip` keeps the index and the distance to the axis of the thread, and
/// the coverage is computed from it with the width the computation asks for,
/// so the width may change without rebuilding the cache.
#[derive(Clone, Debug)]
pub struct Cached<R: Raster = Line> {
    rect: Rect<usize>,
    raster: R,
    offsets: Vec<u32>,
    lengths: Vec<u32>,
    hits: Vec<R::Hit>,
}

/// The cache does not fit in the caller's memory budget.
#[derive(Debug, Error)]
#[error("the line cache needs {needed} bytes but the budget is {limit}")]
pub struct CacheTooLarge {
    pub needed: usize,
    pub limit: usize,
}

impl Cached {
    /// Builds the cache of `segments` with the Bresenham line. See
    /// [`Cached::from_segments_with`].
    pub fn from_segments<'a, S>(
        segments: S,
        rect: Rect<usize>,
        max_bytes: usize,
    ) -> Result<Self, CacheTooLarge>
    where
        S: IntoIterator<Item = &'a Segment<f32>, IntoIter: Clone>,
    {
        Self::from_segments_with(Line, segments, rect, max_bytes)
    }

    /// Estimated size of the cache of `segments`, without building it.
    pub fn estimate<'a>(segments: impl IntoIterator<Item = &'a Segment<f32>>) -> usize {
        Self::estimate_with(&Line, segments)
    }
}

impl<R: Raster> Cached<R> {
    /// Builds the cache of `segments`, in id order: the `n`-th one is the one
    /// [`Walk::for_each`] reads back for id `n`.
    ///
    /// `max_bytes` is a hard budget checked before allocating anything. The
    /// array of hits is reserved at once (its size is the sum of the segment
    /// bounds), so it never grows by doubling. That keeps it under the 2 GiB
    /// per-allocation limit of wasm32.
    pub fn from_segments_with<'a, S>(
        raster: R,
        segments: S,
        rect: Rect<usize>,
        max_bytes: usize,
    ) -> Result<Self, CacheTooLarge>
    where
        S: IntoIterator<Item = &'a Segment<f32>, IntoIter: Clone>,
    {
        let segments = segments.into_iter();
        let count = segments.clone().count();

        // Every reservation is fallible: on wasm a failed allocation aborts
        // the thread, so an allocator refusal is reported as `CacheTooLarge`.
        let too_large = |needed| CacheTooLarge {
            needed,
            limit: max_bytes,
        };
        let table_bytes = count.saturating_mul(2 * size_of::<u32>());
        let mut offsets = Vec::new();
        let mut lengths = Vec::new();
        offsets
            .try_reserve_exact(count)
            .and_then(|()| lengths.try_reserve_exact(count))
            .map_err(|_| too_large(table_bytes))?;

        let mut total = 0usize;
        for segment in segments.clone() {
            let length = raster.max_hits(segment);
            offsets.push(u32::try_from(total).unwrap_or(u32::MAX));
            lengths.push(length);
            total = total.saturating_add(length as usize);
        }

        let needed = total
            .saturating_mul(size_of::<R::Hit>())
            .saturating_add(table_bytes);

        let fits = total <= u32::MAX as usize
            && total <= isize::MAX as usize / size_of::<R::Hit>().max(1)
            && needed <= max_bytes;

        if !fits {
            return Err(too_large(needed));
        }

        let mut hits = Vec::new();
        hits.try_reserve_exact(total)
            .map_err(|_| too_large(needed))?;
        for (id, segment) in segments.enumerate() {
            let start = hits.len();
            raster.hits(&rect, segment, |hit| hits.push(hit));
            offsets[id] = start as u32;
            lengths[id] = (hits.len() - start) as u32;
        }

        Ok(Self {
            rect,
            raster,
            offsets,
            lengths,
            hits,
        })
    }

    /// Estimated size of the cache of `segments`, without building it.
    pub fn estimate_with<'a>(
        raster: &R,
        segments: impl IntoIterator<Item = &'a Segment<f32>>,
    ) -> usize {
        let mut total = 0usize;
        let mut count = 0usize;
        for segment in segments {
            total = total.saturating_add(raster.max_hits(segment) as usize);
            count += 1;
        }

        total
            .saturating_mul(size_of::<R::Hit>())
            .saturating_add(count.saturating_mul(2 * size_of::<u32>()))
    }

    /// Bytes actually allocated.
    pub fn bytes(&self) -> usize {
        self.hits.len() * size_of::<R::Hit>()
            + (self.offsets.len() + self.lengths.len()) * size_of::<u32>()
    }

    pub fn rect(&self) -> Rect<usize> {
        self.rect
    }

    pub fn raster(&self) -> &R {
        &self.raster
    }

    /// The stored pixels of segment `key`.
    #[inline(always)]
    fn hits_of(&self, id: SegmentId) -> &[R::Hit] {
        let start = self.offsets[id] as usize;
        let len = self.lengths[id] as usize;
        &self.hits[start..start + len]
    }
}

impl<R: Raster> Walk for Cached<R> {
    #[inline(always)]
    fn for_each(
        &self,
        id: SegmentId,
        segment: &Segment<f32>,
        width: f32,
        visit: impl FnMut(usize, Coverage),
    ) {
        self.raster
            .for_each_hit(segment, width, self.hits_of(id), visit);
    }
}
