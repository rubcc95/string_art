use std::iter::FusedIterator;

use string_art_color::{Color, Image};
use string_art_core::Frac;
use string_art_core::board::Board;
use string_art_core::computation::{ColorMap, IntoPipeline, Pipeline};
use string_art_core::geometry::Rect;
use string_art_grid::Grid;

use crate::dither::{self, Rings as DitherRings};
use crate::interleave::Interleave;
use crate::quota::quotas;
use crate::rings::{ChordStats, Layout, OUTSIDE, RingOptions, allocate};
use crate::space::{Channel, Diffusion, Selection, srgb_of};
use crate::thread::Thread;
use crate::weighting::{Weighting, weight_maps};

/// One color map per palette color. The pipeline yields `threads` colors, each
/// one as many times as its quota (the share of pixels the dithering gave it),
/// interleaved in proportion to those quotas.
///
/// From [`Self::from_image`] (a [`MulticolorSpec`], which the computation turns
/// into a pipeline once it knows the board) the threads are drawn from the
/// border towards the center, in rings (see [`crate::rings`]).
pub struct MulticolorPipeline<A, C> {
    maps: Vec<ColorMap<A, C>>,
    /// Pixels per color, from the dithering.
    counts: Vec<u64>,
    quotas: Vec<u32>,
    interleave: Interleave,
    /// Threads yielded since the last restart.
    emitted: u32,
    /// Threads the pipeline yields since the last restart.
    total: u32,
    threads: u32,
    rings: Rings,
}

/// The layout of the board is not the size of the image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the board is not the size of the image")]
pub struct RectMismatch;

/// A [`Multicolor`] that waits for the board: the image, the palette and the
/// criteria of [`Multicolor::from_image`]. The rings depend on the shape of the
/// board, so the dithering is done by [`IntoPipeline::into_pipeline`] (which
/// the computation calls) or by [`Self::build`].
pub struct Multicolor<A, C, S, D, W> {
    rect: Rect<usize>,
    /// sRGB pixels of the image, row-major.
    pixels: Vec<(f32, f32, f32)>,
    palette: Vec<C>,
    /// sRGB of every color of the palette.
    colors: Vec<[f32; 3]>,
    opacities: Vec<f32>,
    widths: Vec<f32>,
    anchor: A,
    threads: u32,
    select: S,
    diffuse: D,
    weighting: W,
    options: RingOptions,
}

/// State of the border-to-center drawing.
struct Rings {
    /// Ring of every pixel ([`OUTSIDE`] off the board).
    ring_of: Vec<u8>,
    /// Pixels of every ring.
    ring_pixels: Vec<u64>,
    /// Pixels of every color in every ring, `[color][ring]`.
    ring_counts: Vec<Vec<u64>>,
    /// Mean length of a segment of each phase in each ring, `[phase][ring]`.
    lengths: Vec<Vec<f64>>,
    widths: Vec<f32>,
    opacities: Vec<f32>,
    /// Fraction of every ring the threads cover, from the last allocation.
    coverage: f64,
    /// Weights the color maps do not show yet, worn by the threads that
    /// crossed them (the computation decays them, see
    /// [`Pipeline::hidden_weights_mut`]). The ones of the visible pixels are
    /// stale: those live in the maps.
    hidden: Vec<Vec<Frac>>,
    /// Threads of each color in each phase, `[color][phase]`.
    phase_quotas: Vec<Vec<u32>>,
    phase: usize,
    changed: bool,
}

impl Rings {
    fn count(&self) -> usize {
        self.ring_pixels.len()
    }

    /// Threads of every color in `phase`.
    fn column(&self, phase: usize) -> Vec<u32> {
        self.phase_quotas.iter().map(|row| row[phase]).collect()
    }

    /// Brings to the maps the weights of the pixels of ring `ring`.
    fn reveal<A, C>(&self, maps: &mut [ColorMap<A, C>], ring: u8) {
        for (map, hidden) in maps.iter_mut().zip(&self.hidden) {
            for ((weight, &full), &r) in map.weights.iter_mut().zip(hidden).zip(&self.ring_of) {
                if r == ring {
                    *weight = full;
                }
            }
        }
    }
}

impl<A, C> MulticolorPipeline<A, C> {
    /// Describes the dithering of `image` over `palette`, to be done once, on
    /// the board only and counting by ring. The pixel counts become the
    /// quotas, whatever `weighting` is; it decides what the weight maps hold.
    /// The opacity and thickness of every thread decide how much the threads
    /// of the outer rings hide the inner ones (see [`crate::rings`]).
    ///
    /// The dithering waits for the board: pass the result to the computation
    /// (it implements [`IntoPipeline`]) or call [`MulticolorSpec::build`].
    ///
    /// # Panics
    /// If `rings.count` is not in `1..=254`.
    #[allow(clippy::too_many_arguments)]
    pub fn from_image<I, S, D, W>(
        image: &Image<I>,
        palette: Vec<Thread<C>>,
        anchor: A,
        threads: u32,
        select: S,
        diffuse: D,
        weighting: W,
        rings: RingOptions,
    ) -> Result<Multicolor<A, C, S, D, W>, dither::Error>
    where
        I: Color<Unit: Channel>,
        C: Color<Unit: Channel>,
        S: Selection,
        D: Diffusion,
        W: Weighting,
    {
        assert!((1..OUTSIDE).contains(&rings.count), "rings in 1..=254");
        if palette.is_empty() {
            return Err(dither::Error::EmptyPalette);
        }
        if palette.len() > 256 {
            return Err(dither::Error::PaletteTooLarge);
        }
        let pixels = image
            .buffer()
            .iter()
            .map(|c| {
                let [r, g, b] = srgb_of(c).0;
                (r, g, b)
            })
            .collect();
        Ok(Multicolor {
            rect: Rect::new(image.height, image.width),
            pixels,
            colors: palette.iter().map(|t| srgb_of(&t.color).0).collect(),
            opacities: palette.iter().map(|t| t.opacity).collect(),
            widths: palette.iter().map(|t| t.thickness).collect(),
            palette: palette.into_iter().map(|t| t.color).collect(),
            anchor,
            threads,
            select,
            diffuse,
            weighting,
            options: rings,
        })
    }

    /// Number of threads the pipeline yields in total. Restarts the sequence.
    pub fn set_threads(&mut self, threads: u32) {
        self.threads = threads;
        self.init();
    }

    #[inline]
    pub fn threads(&self) -> u32 {
        self.threads
    }

    /// Pixels per color.
    #[inline]
    pub fn counts(&self) -> &[u64] {
        &self.counts
    }

    /// Threads per color.
    #[inline]
    pub fn quotas(&self) -> &[u32] {
        &self.quotas
    }

    /// Pixels of every color in every ring, `[color][ring]`.
    pub fn ring_counts(&self) -> &[Vec<u64>] {
        &self.rings.ring_counts
    }

    /// Threads of every color in every phase, `[color][phase]`.
    pub fn phase_quotas(&self) -> &[Vec<u32>] {
        &self.rings.phase_quotas
    }

    /// Fraction of every ring the threads cover.
    pub fn coverage(&self) -> f64 {
        self.rings.coverage
    }

    fn init(&mut self) {
        self.quotas = quotas(&self.counts, self.threads);
        self.emitted = 0;
        let rings = &mut self.rings;
        // Keep what the threads already took from the visible pixels, then
        // show only the outermost ring.
        for (map, hidden) in self.maps.iter_mut().zip(&mut rings.hidden) {
            for ((weight, full), &r) in map
                .weights
                .iter_mut()
                .zip(hidden.iter_mut())
                .zip(&rings.ring_of)
            {
                if usize::from(r) <= rings.phase {
                    *full = *weight;
                }
                *weight = if r == 0 { *full } else { Frac::ZERO };
            }
        }
        rings.phase = 0;
        let allocation = allocate(
            &rings.ring_counts,
            &self.quotas,
            &rings.ring_pixels,
            &rings.lengths,
            &rings.widths,
            &rings.opacities,
        );
        rings.phase_quotas = allocation.quotas;
        rings.coverage = allocation.coverage;
        rings.changed = true;
        self.total = rings.phase_quotas.iter().flatten().sum();
        self.interleave = Interleave::new(rings.column(0));
    }
}

impl<A, C, S, D, W> Multicolor<A, C, S, D, W>
where
    A: Clone,
    S: Selection,
    D: Diffusion,
    W: Weighting,
{
    /// Dithers the image on the board `layout` describes, with the segments
    /// measured in `stats`. [`IntoPipeline::into_pipeline`] does it with the
    /// board of the computation; this is for using the pipeline without one.
    ///
    /// # Errors
    /// If `layout` is not the size of the image.
    pub fn build(
        self,
        layout: &Layout,
        stats: &ChordStats,
    ) -> Result<MulticolorPipeline<A, C>, RectMismatch> {
        if layout.rect() != self.rect {
            return Err(RectMismatch);
        }
        let Self {
            rect,
            pixels,
            palette,
            colors,
            opacities,
            widths,
            anchor,
            threads,
            select,
            diffuse,
            weighting,
            options: _,
        } = self;

        // SAFETY: `pixels` has `rect.area()` elements, row-major.
        let image = Image(unsafe { Grid::from_raw(pixels, rect) });
        let out = dither::dither_in(
            &image,
            &colors,
            &select,
            &diffuse,
            Some(DitherRings {
                ring_of: layout.ring_of(),
                count: layout.count(),
            }),
            |_, _| {},
        )
        .expect("the palette was checked");
        let mut weights = weight_maps(&image, &colors, &out.ditherer, &weighting);
        for map in &mut weights {
            for (weight, &ring) in map.iter_mut().zip(layout.ring_of()) {
                if ring == OUTSIDE {
                    *weight = Frac::ZERO;
                }
            }
        }

        let maps = palette
            .into_iter()
            .zip(&weights)
            .map(|(color, weights)| ColorMap {
                anchor: anchor.clone(),
                color,
                weights: weights.clone(),
            })
            .collect();
        let mut this = MulticolorPipeline {
            maps,
            counts: out.ring_counts.iter().map(|row| row.iter().sum()).collect(),
            quotas: Vec::new(),
            interleave: Interleave::default(),
            emitted: 0,
            total: 0,
            threads,
            rings: Rings {
                ring_of: layout.ring_of().to_vec(),
                ring_pixels: layout.pixels().to_vec(),
                ring_counts: out.ring_counts,
                lengths: stats.lengths().to_vec(),
                widths,
                opacities,
                coverage: 0.,
                hidden: weights,
                phase_quotas: Vec::new(),
                phase: 0,
                changed: false,
            },
        };
        this.init();
        Ok(this)
    }
}

/// Splits the board in rings and measures its segments over them, then
/// dithers the image.
impl<B, C, S, D, W> IntoPipeline<B> for Multicolor<B::Anchor, C, S, D, W>
where
    B: Board,
    C: Clone,
    S: Selection,
    D: Diffusion,
    W: Weighting,
{
    type Pipeline = MulticolorPipeline<B::Anchor, C>;
    type Error = RectMismatch;

    fn into_pipeline(self, board: &B, rect: Rect<usize>) -> Result<Self::Pipeline, RectMismatch> {
        if rect != self.rect {
            return Err(RectMismatch);
        }
        let layout = Layout::new(rect, self.options.count, |p| board.is_inside(p));
        let stats = ChordStats::new(&layout, board.all_segments().map(|s| s.get_segment()));
        self.build(&layout, &stats)
    }
}

mod internal {
    use std::fmt;

    /// Position of a color in the palette.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct MulticolorIndex(pub u8);

    impl From<MulticolorIndex> for usize {
        #[inline]
        fn from(value: MulticolorIndex) -> Self {
            usize::from(value.0)
        }
    }

    impl fmt::Display for MulticolorIndex {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            self.0.fmt(f)
        }
    }

    impl<A, C> Iterator for super::MulticolorPipeline<A, C> {
        type Item = MulticolorIndex;

        fn next(&mut self) -> Option<Self::Item> {
            loop {
                if let Some(color) = self.interleave.next() {
                    self.emitted += 1;
                    return Some(MulticolorIndex(color as u8));
                }
                // The phase is spent: open the next ring.
                let rings = &mut self.rings;
                if rings.phase + 1 >= rings.count() {
                    return None;
                }
                rings.phase += 1;
                rings.reveal(&mut self.maps, rings.phase as u8);
                rings.changed = true;
                self.interleave = super::Interleave::new(rings.column(rings.phase));
            }
        }

        fn size_hint(&self) -> (usize, Option<usize>) {
            let left = self.len();
            (left, Some(left))
        }
    }
}

impl<A, C> FusedIterator for MulticolorPipeline<A, C> {}
impl<A, C> ExactSizeIterator for MulticolorPipeline<A, C> {
    fn len(&self) -> usize {
        (self.total - self.emitted) as usize
    }
}

impl<A: Clone, C: Clone> Pipeline for MulticolorPipeline<A, C> {
    type Anchor = A;
    type Color = C;
    type Index = internal::MulticolorIndex;

    fn color_map(&self, index: &Self::Index) -> &ColorMap<A, C> {
        &self.maps[usize::from(index.0)]
    }
    fn color_map_mut(&mut self, index: &Self::Index) -> &mut ColorMap<A, C> {
        &mut self.maps[usize::from(index.0)]
    }
    fn color_maps(&self) -> &[ColorMap<A, C>] {
        &self.maps
    }
    fn color_maps_mut(&mut self) -> &mut [ColorMap<A, C>] {
        &mut self.maps
    }
    fn take_weights_changed(&mut self) -> bool {
        core::mem::take(&mut self.rings.changed)
    }
    /// The pixels of the closed rings: a thread that crosses them wears them
    /// before they are shown. Once the last ring is open nothing is hidden.
    fn hidden_weights_mut(&mut self, index: &Self::Index) -> Option<&mut [Frac]> {
        let rings = &mut self.rings;
        if rings.phase + 1 >= rings.count() {
            return None;
        }
        rings.hidden.get_mut(usize::from(index.0)).map(Vec::as_mut_slice)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::space::{LinearRgb, OkLab};
    use crate::weighting::Dithered;
    use string_art_core::geometry::{Point, Segment};

    const SIDE: usize = 48;

    fn in_circle(p: Point<f32>) -> bool {
        let r = SIDE as f32 / 2.;
        let (dx, dy) = (p.x - r, p.y - r);
        dx * dx + dy * dy <= r * r
    }

    /// Chords between 48 points on the border of the board.
    fn chords() -> Vec<Segment<f32>> {
        let (r, c, nails) = (SIDE as f32 / 2. - 0.01, SIDE as f32 / 2., 48);
        let point = |i: usize| {
            let a = std::f32::consts::TAU * i as f32 / nails as f32;
            Point::new(c + r * a.cos(), c + r * a.sin())
        };
        (0..nails)
            .flat_map(|i| (i + 1..nails).map(move |j| (i, j)))
            .map(|(i, j)| Segment {
                start: point(i),
                end: point(j),
            })
            .collect()
    }

    /// Black in a disc at the center, white around it.
    fn image() -> Image {
        let r = SIDE as f32 / 2.;
        let pixels = (0..SIDE * SIDE)
            .map(|i| {
                let (x, y) = ((i % SIDE) as f32 + 0.5 - r, (i / SIDE) as f32 + 0.5 - r);
                if x * x + y * y < (r / 3.) * (r / 3.) {
                    (0., 0., 0.)
                } else {
                    (1., 1., 1.)
                }
            })
            .collect();
        Image(unsafe { Grid::from_raw(pixels, Rect::new(SIDE, SIDE)) })
    }

    fn black_white() -> Vec<Thread<[f32; 3]>> {
        vec![Thread::opaque([0.; 3]), Thread::opaque([1.; 3])]
    }

    fn prepared<C>(
        palette: Vec<Thread<C>>,
        threads: u32,
        count: u8,
    ) -> (MulticolorPipeline<(), C>, Layout)
    where
        C: Color<Unit: Channel>,
    {
        let spec = MulticolorPipeline::from_image(
            &image(),
            palette,
            (),
            threads,
            OkLab,
            LinearRgb,
            Dithered,
            RingOptions { count },
        )
        .unwrap();
        let layout = Layout::new(Rect::new(SIDE, SIDE), count, in_circle);
        let stats = ChordStats::new(&layout, &chords());
        (spec.build(&layout, &stats).unwrap(), layout)
    }

    #[test]
    fn from_image_counts_the_board_only() {
        let (multi, layout) = prepared(black_white(), 1000, 4);
        assert_eq!(multi.counts().iter().sum::<u64>(), layout.area());
        assert_eq!(multi.quotas().iter().sum::<u32>(), 1000);
        assert_eq!(multi.len(), 1000);
        for (k, row) in multi.phase_quotas().iter().enumerate() {
            assert_eq!(row.iter().sum::<u32>(), multi.quotas()[k]);
        }
        let coverage = multi.coverage();
        assert!(coverage > 0. && coverage < 1., "{coverage}");
        // The maps hold nothing off the board.
        for map in multi.color_maps() {
            assert_eq!(map.weights.len(), SIDE * SIDE);
            for (w, &r) in map.weights.iter().zip(layout.ring_of()) {
                assert!(r != OUTSIDE || *w == Frac::ZERO);
            }
        }
    }

    #[test]
    fn rings_draw_the_center_last() {
        let (mut multi, _) = prepared(black_white(), 400, 4);
        let black = multi.phase_quotas()[0].clone();
        assert_eq!(&black[..2], [0, 0], "{black:?}");
        let seq: Vec<usize> = multi.by_ref().map(usize::from).collect();
        assert_eq!(seq.len(), 400);
        let first_black = seq.iter().position(|&c| c == 0).unwrap();
        assert!(seq[..first_black].iter().all(|&c| c == 1));
        assert!(first_black > 100, "{first_black}");
    }

    #[test]
    fn maps_only_show_the_open_rings() {
        let (mut multi, layout) = prepared(black_white(), 400, 4);
        let shown = |multi: &MulticolorPipeline<(), [f32; 3]>, max: u8| {
            multi.color_maps().iter().all(|map| {
                map.weights
                    .iter()
                    .zip(layout.ring_of())
                    .all(|(w, &r)| r == OUTSIDE || r <= max || *w == Frac::ZERO)
            })
        };
        assert!(shown(&multi, 0));
        let phase0: u32 = multi.phase_quotas().iter().map(|row| row[0]).sum();
        for _ in 0..phase0 {
            multi.next();
        }
        assert!(shown(&multi, 0));
        multi.next();
        assert!(shown(&multi, 1));
        assert!(!shown(&multi, 0), "ring 1 is open");
    }

    #[test]
    fn set_threads_restarts_the_rings() {
        let (mut multi, _) = prepared(black_white(), 100, 4);
        assert_eq!(multi.by_ref().count(), 100);
        multi.set_threads(200);
        assert_eq!(multi.len(), 200);
        assert_eq!(multi.by_ref().count(), 200);
    }

    #[test]
    fn one_ring_draws_everything_at_once() {
        let (multi, _) = prepared(black_white(), 300, 1);
        let quotas = multi.quotas().to_vec();
        assert_eq!(multi.phase_quotas(), [vec![quotas[0]], vec![quotas[1]]]);
    }

    #[test]
    fn opacity_comes_from_the_colors() {
        let palette = vec![Thread::new([0.; 3], 0.3, 1.), Thread::new([1.; 3], 1., 1.)];
        let (multi, _) = prepared(palette, 500, 3);
        assert_eq!(multi.quotas().iter().sum::<u32>(), 500);
    }

    #[test]
    fn a_layout_of_another_size_is_rejected() {
        let spec = MulticolorPipeline::from_image(
            &image(),
            black_white(),
            (),
            100,
            OkLab,
            LinearRgb,
            Dithered,
            RingOptions::default(),
        )
        .unwrap();
        let layout = Layout::new(Rect::new(10, 10), 1, |_| true);
        let stats = ChordStats::new(&layout, std::iter::empty());
        assert!(matches!(spec.build(&layout, &stats), Err(RectMismatch)));
    }
}
