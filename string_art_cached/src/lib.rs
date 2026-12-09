use string_art_core::board::Board;
use string_art_core::geometry::{Rect, Segment};
use string_art_core::{Decay, Frac, Scalar, Walk, scalar_from_frac};
use thiserror::Error;

/// Precomputes the pixel list of every board segment.
#[derive(Clone, Debug)]
pub struct Cached {
    rect: Rect<usize>,
    offsets: Vec<u32>,
    lengths: Vec<u32>,
    indices: Vec<u32>,
}

/// The cache does not fit in the caller's memory budget.
#[derive(Debug, Error)]
#[error("the line cache needs {needed} bytes but the budget is {limit}")]
pub struct CacheTooLarge {
    pub needed: usize,
    pub limit: usize,
}

impl Cached {
    /// Builds the cache from every segment of `board`.
    ///
    /// `max_bytes` is a hard budget checked before allocating anything. The
    /// index array is reserved at once (its size is the sum of the segment
    /// lengths), so it never grows by doubling. That keeps it under the 2 GiB
    /// per-allocation limit of wasm32.
    pub fn from_board<B: Board>(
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
            let length = line_len(segment.get_segment());
            offsets.push(u32::try_from(total).unwrap_or(u32::MAX));
            lengths.push(length);
            total = total.saturating_add(length as usize);
        }

        let needed = total
            .saturating_mul(size_of::<u32>())
            .saturating_add(table_bytes);

        let fits = total <= u32::MAX as usize
            && total <= isize::MAX as usize / size_of::<u32>()
            && needed <= max_bytes;

        if !fits {
            return Err(too_large(needed));
        }

        let mut indices = Vec::new();
        indices
            .try_reserve_exact(total)
            .map_err(|_| too_large(needed))?;
        for key in 0..offsets.len() {
            let start = indices.len();
            let segment = board
                .get_segment(key)
                .expect("a board's segments are contiguous")
                .get_segment();
            rect.for_each_pixel_index_in_segment(segment, |pixel| {
                indices.push(pixel as u32);
            });
            offsets[key] = start as u32;
            lengths[key] = (indices.len() - start) as u32;
        }

        Ok(Self {
            rect,
            offsets,
            lengths,
            indices,
        })
    }

    /// Estimated size of the cache for `board`, without building it.
    pub fn estimate<B: Board>(board: &B) -> usize {
        let mut total = 0usize;
        let mut segments = 0usize;
        let mut key = 0;
        while let Some(segment) = board.get_segment(key) {
            total = total.saturating_add(line_len(segment.get_segment()) as usize);
            segments += 1;
            key += 1;
        }

        total
            .saturating_mul(size_of::<u32>())
            .saturating_add(segments.saturating_mul(2 * size_of::<u32>()))
    }

    /// Bytes actually allocated.
    pub fn bytes(&self) -> usize {
        self.indices.len() * size_of::<u32>()
            + (self.offsets.len() + self.lengths.len()) * size_of::<u32>()
    }

    pub fn rect(&self) -> Rect<usize> {
        self.rect
    }
}

impl Walk for Cached {
    #[inline]
    fn accumulate(&self, key: usize, _segment: &Segment<f32>, weights: &[Frac]) -> Scalar {
        let start = self.offsets[key] as usize;
        let len = self.lengths[key] as usize;

        let mut total = Scalar::ZERO;
        for &pixel in &self.indices[start..start + len] {
            total += scalar_from_frac(weights[pixel as usize]);
        }

        if len > 0 {
            total / Scalar::from_num(len as u32)
        } else {
            Scalar::ZERO
        }
    }

    #[inline]
    fn sum(&self, key: usize, _segment: &Segment<f32>, values: &[Frac]) -> (Scalar, u32) {
        let start = self.offsets[key] as usize;
        let len = self.lengths[key];

        let mut total = Scalar::ZERO;
        for &pixel in &self.indices[start..start + len as usize] {
            total += scalar_from_frac(values[pixel as usize]);
        }
        (total, len)
    }

    #[inline]
    fn apply_decay(&self, key: usize, _segment: &Segment<f32>, weights: &mut [Frac], decay: Decay) {
        let start = self.offsets[key] as usize;
        let len = self.lengths[key] as usize;

        for &pixel in &self.indices[start..start + len] {
            let weight = &mut weights[pixel as usize];
            *weight = decay.compute(*weight);
        }
    }

    #[inline]
    fn for_each_pixel(&self, key: usize, _segment: &Segment<f32>, mut visit: impl FnMut(usize)) {
        let start = self.offsets[key] as usize;
        let len = self.lengths[key] as usize;

        for &pixel in &self.indices[start..start + len] {
            visit(pixel as usize);
        }
    }
}

/// Number of pixels the Bresenham line would yield, before dropping the ones
/// outside the image. It is an upper bound, used to reserve capacity.
fn line_len(segment: &Segment<f32>) -> u32 {
    let x0 = segment.start.x.floor() as i64;
    let y0 = segment.start.y.floor() as i64;
    let x1 = segment.end.x.floor() as i64;
    let y1 = segment.end.y.floor() as i64;

    (x1 - x0).abs().max((y1 - y0).abs()) as u32
}
