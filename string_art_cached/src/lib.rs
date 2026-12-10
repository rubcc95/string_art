use string_art_core::board::Board;
use string_art_core::geometry::{Rect, Segment};
use string_art_core::raster::{Line, Raster};
use string_art_core::{Coverage, Walk};
use thiserror::Error;

/// Precomputes the pixels of every board segment.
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
    /// Builds the cache from every segment of `board`, with the Bresenham
    /// line. See [`Cached::from_board_with`].
    pub fn from_board<B: Board>(
        board: &B,
        rect: Rect<usize>,
        max_bytes: usize,
    ) -> Result<Self, CacheTooLarge> {
        Self::from_board_with(Line, board, rect, max_bytes)
    }

    /// Estimated size of the cache for `board`, without building it.
    pub fn estimate<B: Board>(board: &B) -> usize {
        Self::estimate_with(&Line, board)
    }
}

impl<R: Raster> Cached<R> {
    /// Builds the cache from every segment of `board`.
    ///
    /// `max_bytes` is a hard budget checked before allocating anything. The
    /// array of hits is reserved at once (its size is the sum of the segment
    /// bounds), so it never grows by doubling. That keeps it under the 2 GiB
    /// per-allocation limit of wasm32.
    pub fn from_board_with<B: Board>(
        raster: R,
        board: &B,
        rect: Rect<usize>,
        max_bytes: usize,
    ) -> Result<Self, CacheTooLarge> {
        let mut segments = 0usize;
        while board.get_segment(segments).is_some() {
            segments += 1;
        }

        // Every reservation is fallible: on wasm a failed allocation aborts
        // the thread, so an allocator refusal is reported as `CacheTooLarge`.
        let too_large = |needed| CacheTooLarge {
            needed,
            limit: max_bytes,
        };
        let table_bytes = segments.saturating_mul(2 * size_of::<u32>());
        let mut offsets = Vec::new();
        let mut lengths = Vec::new();
        offsets
            .try_reserve_exact(segments)
            .and_then(|()| lengths.try_reserve_exact(segments))
            .map_err(|_| too_large(table_bytes))?;

        let mut total = 0usize;
        for key in 0..segments {
            let segment = board
                .get_segment(key)
                .expect("a board's segments are contiguous");
            let length = raster.max_hits(segment.get_segment());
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
        for key in 0..offsets.len() {
            let start = hits.len();
            let segment = board
                .get_segment(key)
                .expect("a board's segments are contiguous")
                .get_segment();
            raster.hits(&rect, segment, |hit| hits.push(hit));
            offsets[key] = start as u32;
            lengths[key] = (hits.len() - start) as u32;
        }

        Ok(Self {
            rect,
            raster,
            offsets,
            lengths,
            hits,
        })
    }

    /// Estimated size of the cache for `board`, without building it.
    pub fn estimate_with<B: Board>(raster: &R, board: &B) -> usize {
        let mut total = 0usize;
        let mut segments = 0usize;
        let mut key = 0;
        while let Some(segment) = board.get_segment(key) {
            total = total.saturating_add(raster.max_hits(segment.get_segment()) as usize);
            segments += 1;
            key += 1;
        }

        total
            .saturating_mul(size_of::<R::Hit>())
            .saturating_add(segments.saturating_mul(2 * size_of::<u32>()))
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
    fn hits_of(&self, key: usize) -> &[R::Hit] {
        let start = self.offsets[key] as usize;
        let len = self.lengths[key] as usize;
        &self.hits[start..start + len]
    }
}

impl<R: Raster> Walk for Cached<R> {
    #[inline(always)]
    fn for_each(
        &self,
        key: usize,
        segment: &Segment<f32>,
        width: f32,
        visit: impl FnMut(usize, Coverage),
    ) {
        self.raster
            .for_each_hit(segment, width, self.hits_of(key), visit);
    }
}
