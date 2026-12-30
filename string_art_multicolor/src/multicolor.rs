use string_art_color::{Color, Image};
use string_art_core::Frac;
use string_art_core::geometry::{Point, Rect, Segment};
use string_art_core::{Canvas, Layer, Layers, Schedule};
use string_art_grid::Grid;

use crate::dither::{self, Rings as DitherRings};
use crate::interleave::Interleave;
use crate::quota::quotas;
use crate::rings::{ChordStats, Layout, OUTSIDE, RingOptions, allocate};
use crate::space::{Channel, Diffusion, Selection, srgb_of};
use crate::thread::Thread;
use crate::weighting::{Weighting, weight_maps};

/// Picks one layer per palette color. It yields `threads` colors, each one as
/// many times as its quota (the share of pixels the dithering gave it),
/// interleaved in proportion to those quotas.
///
/// The threads are drawn from the border towards the center, in rings (see
/// [`crate::rings`]): the pixels of the rings not open yet are hidden on the
/// [`Canvas`], so they wear out under the threads that cross them before they
/// are shown.
pub struct MulticolorSchedule {
    /// Pixels per color, from the dithering.
    counts: Vec<u64>,
    quotas: Vec<u32>,
    interleave: Interleave,
    /// Threads yielded since the last restart.
    emitted: u32,
    /// Threads the schedule yields since the last restart.
    total: u32,
    threads: u32,
    rings: Rings,
}

/// The layout of the board is not the size of the image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the board is not the size of the image")]
pub struct RectMismatch;

/// What a multicolor computation is made of, waiting for the board: the
/// image, the palette and the criteria of [`Multicolor::from_image`]. The
/// rings depend on the shape of the board, so the dithering is done by
/// [`Multicolor::for_board`] or [`Multicolor::build`].
pub struct Multicolor<C, S, D, W> {
    rect: Rect<usize>,
    /// sRGB pixels of the image, row-major.
    pixels: Vec<(f32, f32, f32)>,
    palette: Vec<C>,
    /// sRGB of every color of the palette.
    colors: Vec<[f32; 3]>,
    opacities: Vec<f32>,
    widths: Vec<f32>,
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
    /// Threads of each color in each phase, `[color][phase]`.
    phase_quotas: Vec<Vec<u32>>,
    phase: usize,
    /// Whether the canvas still has to be brought back to the first phase.
    restart: bool,
}

impl Rings {
    fn count(&self) -> usize {
        self.ring_pixels.len()
    }

    /// Threads of every color in `phase`.
    fn column(&self, phase: usize) -> Vec<u32> {
        self.phase_quotas.iter().map(|row| row[phase]).collect()
    }

    /// Whether `phase` is the last one: nothing is hidden any more.
    fn is_last(&self, phase: usize) -> bool {
        phase + 1 >= self.count()
    }

    /// Shows only the outermost ring, keeping what the threads already took.
    fn restart(&mut self, canvas: &mut Canvas<'_>) {
        let ring_of = &self.ring_of;
        for layer in 0..canvas.len() {
            canvas.hide(layer, |pixel| ring_of[pixel] != 0);
            canvas.reveal(layer, |pixel| ring_of[pixel] == 0);
            if self.is_last(0) {
                canvas.release(layer);
            }
        }
        self.restart = false;
    }

    /// Shows the pixels of ring `ring`.
    fn reveal(&self, canvas: &mut Canvas<'_>, ring: u8) {
        let ring_of = &self.ring_of;
        for layer in 0..canvas.len() {
            canvas.reveal(layer, |pixel| ring_of[pixel] == ring);
            if self.is_last(usize::from(ring)) {
                canvas.release(layer);
            }
        }
    }
}

impl MulticolorSchedule {
    /// Number of threads the schedule yields in total. Restarts the sequence:
    /// the canvas goes back to the first ring on the next step.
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

    /// Threads left.
    pub fn len(&self) -> usize {
        (self.total - self.emitted) as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn init(&mut self) {
        self.quotas = quotas(&self.counts, self.threads);
        self.emitted = 0;
        let rings = &mut self.rings;
        rings.phase = 0;
        rings.restart = true;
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
        self.total = rings.phase_quotas.iter().flatten().sum();
        self.interleave = Interleave::new(rings.column(0));
    }
}

impl Schedule for MulticolorSchedule {
    fn prepare(&mut self, canvas: &mut Canvas<'_>) {
        if self.rings.restart {
            self.rings.restart(canvas);
        }
    }

    fn next(&mut self, canvas: &mut Canvas<'_>) -> Option<usize> {
        if self.rings.restart {
            self.rings.restart(canvas);
        }
        loop {
            if let Some(color) = self.interleave.next() {
                self.emitted += 1;
                return Some(color);
            }
            // The phase is spent: open the next ring.
            let rings = &mut self.rings;
            if rings.is_last(rings.phase) {
                return None;
            }
            rings.phase += 1;
            rings.reveal(canvas, rings.phase as u8);
            self.interleave = Interleave::new(rings.column(rings.phase));
        }
    }

    fn remaining(&self) -> Option<usize> {
        Some(self.len())
    }
}

impl<C, S, D, W> Multicolor<C, S, D, W> {
    /// Describes the dithering of `image` over `palette`, to be done once, on
    /// the board only and counting by ring. The pixel counts become the
    /// quotas, whatever `weighting` is; it decides what the weight maps hold.
    /// The opacity and thickness of every thread decide how much the threads
    /// of the outer rings hide the inner ones (see [`crate::rings`]).
    ///
    /// The dithering waits for the board: see [`Multicolor::for_board`].
    ///
    /// # Panics
    /// If `rings.count` is not in `1..=254`.
    #[allow(clippy::too_many_arguments)]
    pub fn from_image<I>(
        image: &Image<I>,
        palette: Vec<Thread<C>>,
        threads: u32,
        select: S,
        diffuse: D,
        weighting: W,
        rings: RingOptions,
    ) -> Result<Self, dither::Error>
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
            threads,
            select,
            diffuse,
            weighting,
            options: rings,
        })
    }

    /// The rectangle of the image.
    pub fn rect(&self) -> Rect<usize> {
        self.rect
    }
}

impl<C, S, D, W> Multicolor<C, S, D, W>
where
    S: Selection,
    D: Diffusion,
    W: Weighting,
{
    /// Splits the board in rings and measures its segments over them, then
    /// dithers the image. `inside` tells the pixels on the board, and
    /// `segments` are the segments of the board.
    pub fn for_board<'a>(
        self,
        inside: impl Fn(Point<f32>) -> bool,
        segments: impl IntoIterator<Item = &'a Segment<f32>>,
    ) -> (Layers<C>, MulticolorSchedule) {
        let layout = Layout::new(self.rect, self.options.count, inside);
        let stats = ChordStats::new(&layout, segments);
        self.build(&layout, &stats)
            .expect("the layout is built on the rectangle of the image")
    }

    /// Dithers the image on the board `layout` describes, with the segments
    /// measured in `stats`.
    ///
    /// # Errors
    /// If `layout` is not the size of the image.
    pub fn build(
        self,
        layout: &Layout,
        stats: &ChordStats,
    ) -> Result<(Layers<C>, MulticolorSchedule), RectMismatch> {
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
            threads,
            select,
            diffuse,
            weighting,
            options: _,
        } = self;

        // SAFETY: `pixels` has `rect.area()` elements, row-major.
        let image = Image(unsafe { Grid::from_raw(pixels.into_boxed_slice(), rect) });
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

        let layers = Layers::new(
            rect,
            palette
                .into_iter()
                .zip(weights)
                .map(|(color, weights)| Layer::new(color, weights)),
        )
        .expect("the weight maps cover the image");
        let mut schedule = MulticolorSchedule {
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
                phase_quotas: Vec::new(),
                phase: 0,
                restart: true,
            },
        };
        schedule.init();
        Ok((layers, schedule))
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

    /// The layers and the schedule, prepared as the computation does.
    struct Run<C> {
        layers: Layers<C>,
        schedule: MulticolorSchedule,
    }

    impl<C> Run<C> {
        fn next(&mut self) -> Option<usize> {
            self.schedule.next(&mut self.layers.canvas())
        }

        fn len(&self) -> usize {
            self.schedule.len()
        }

        fn drain(&mut self) -> Vec<usize> {
            std::iter::from_fn(|| self.next()).collect()
        }
    }

    impl<C> std::ops::Deref for Run<C> {
        type Target = MulticolorSchedule;

        fn deref(&self) -> &MulticolorSchedule {
            &self.schedule
        }
    }

    fn prepared<C>(palette: Vec<Thread<C>>, threads: u32, count: u8) -> (Run<C>, Layout)
    where
        C: Color<Unit: Channel>,
    {
        let spec = Multicolor::from_image(
            &image(),
            palette,
            threads,
            OkLab,
            LinearRgb,
            Dithered,
            RingOptions { count },
        )
        .unwrap();
        let layout = Layout::new(Rect::new(SIDE, SIDE), count, in_circle);
        let stats = ChordStats::new(&layout, &chords());
        let (mut layers, mut schedule) = spec.build(&layout, &stats).unwrap();
        schedule.prepare(&mut layers.canvas());
        (Run { layers, schedule }, layout)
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
        for layer in 0..multi.layers.len() {
            let weights = multi.layers.weights(layer);
            assert_eq!(weights.len(), SIDE * SIDE);
            for (w, &r) in weights.iter().zip(layout.ring_of()) {
                assert!(r != OUTSIDE || *w == Frac::ZERO);
            }
        }
    }

    #[test]
    fn rings_draw_the_center_last() {
        let (mut multi, _) = prepared(black_white(), 400, 4);
        let black = multi.phase_quotas()[0].clone();
        assert_eq!(&black[..2], [0, 0], "{black:?}");
        let seq = multi.drain();
        assert_eq!(seq.len(), 400);
        let first_black = seq.iter().position(|&c| c == 0).unwrap();
        assert!(seq[..first_black].iter().all(|&c| c == 1));
        assert!(first_black > 100, "{first_black}");
    }

    #[test]
    fn maps_only_show_the_open_rings() {
        let (mut multi, layout) = prepared(black_white(), 400, 4);
        let shown = |multi: &Run<[f32; 3]>, max: u8| {
            (0..multi.layers.len()).all(|layer| {
                multi
                    .layers
                    .weights(layer)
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
        assert_eq!(multi.drain().len(), 100);
        multi.schedule.set_threads(200);
        assert_eq!(multi.len(), 200);
        assert_eq!(multi.drain().len(), 200);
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
        let spec = Multicolor::from_image(
            &image(),
            black_white(),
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
