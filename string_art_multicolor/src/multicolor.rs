use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use string_art_color::{Color, Image};
use string_art_core::geometry::Rect;
use string_art_core::{ActiveLayer, Board, Executor, Frac, Plane, Scalar, Schedule};
use string_art_serial::SerialExec;

use crate::background::lay_over;
use crate::dither::{self, Rings as DitherRings};
use crate::interleave::Interleave;
use crate::rings::{self, ColorInput, OUTSIDE};
use crate::space::Selection;
use crate::thread::Thread;
use crate::weighting::{WeightWork, Weighting, weight_maps_with_exec};

/// The energy plane of one color layer: a single buffer of real energies, and
/// how much of them shows in each ring.
///
/// A ring that is open shows its energies whole, and one that is not, the
/// factor of the layer for it (see [`Multicolor::set_ring_factors`]). Once
/// they all show whole, `ring_of` is dropped (`None`) to free the mask memory
/// and skip the lookup during scoring.
#[derive(Clone, Debug)]
pub struct RingPlane {
    weights: Vec<Frac>,
    /// Shared across all color layers of a computation ([`OUTSIDE`] off the
    /// board), or `None` once every board pixel shows whole.
    ring_of: Option<Arc<[u8]>>,
    /// One per ring, in `[0, 1]`. `Scalar`, because `Frac` cannot represent 1.
    factors: Vec<Scalar>,
}

impl RingPlane {
    /// The plane with only ring 0 open.
    fn new(weights: Vec<Frac>, ring_of: Option<Arc<[u8]>>, factors: Vec<Scalar>) -> Self {
        let mut plane = Self {
            weights,
            ring_of,
            factors,
        };
        plane.open(0);
        plane
    }

    /// Shows `ring` whole. Returns whether that changes what the plane shows.
    fn open(&mut self, ring: usize) -> bool {
        let before = std::mem::replace(&mut self.factors[ring], Scalar::ONE);
        if self.factors.iter().all(|&factor| factor == Scalar::ONE) {
            self.ring_of = None;
        }
        before != Scalar::ONE
    }
}

/// `weight · factor`, with `factor` in `[0, 1]`. Exact for 0 and 1.
#[inline(always)]
fn scale(weight: Frac, factor: Scalar) -> Frac {
    // At most (2^32 - 1) · 2^32, which fits.
    Frac::from_bits(((u64::from(weight.to_bits()) * factor.to_bits()) >> 32) as u32)
}

impl Plane for RingPlane {
    #[inline(always)]
    fn len(&self) -> usize {
        self.weights.len()
    }

    #[inline(always)]
    fn get(&self, pixel: usize) -> Frac {
        let Some(ring_of) = &self.ring_of else {
            return self.weights[pixel];
        };
        match self.factors.get(usize::from(ring_of[pixel])) {
            Some(&factor) => scale(self.weights[pixel], factor),
            // Off the board.
            None => Frac::ZERO,
        }
    }

    #[inline(always)]
    fn get_mut(&mut self, pixel: usize) -> &mut Frac {
        &mut self.weights[pixel]
    }
}

/// An executor that can form the weights of an image of `I` with `W`: as it is
/// or, if it has transparent parts, laid over the board.
pub trait WeightExecutor<I: Color, W: Weighting>:
    for<'a> Executor<WeightWork<'a, I, W>> + for<'a> Executor<WeightWork<'a, [f32; 3], W>>
{
}

impl<X, I: Color, W: Weighting> WeightExecutor<I, W> for X where
    X: for<'a> Executor<WeightWork<'a, I, W>> + for<'a> Executor<WeightWork<'a, [f32; 3], W>>
{
}

struct PreparedLayer<C> {
    thread: Thread<C>,
    /// [`Thread::opacity`], in `(0, 1]`.
    opacity: f32,
    weights: Vec<Frac>,
    ring_counts: Vec<u64>,
    total_pixels: u64,
    /// How much each ring shows until it opens.
    ring_factors: Vec<Scalar>,
}

/// Summary of how [`Multicolor::start`] allocates `threads` across colors and
/// phases.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub quotas: Vec<u32>,
    pub phase_quotas: Vec<Vec<u32>>,
}

/// Prepared multicolor pipeline waiting for `threads` to start running.
///
/// Holds the expensive precomputed state (dithered weight maps, ring layout and
/// chord lengths) so [`Self::plan`] and [`Self::start`] can allocate any number
/// of threads cheaply. Calling [`Self::start`] consumes `self` and drops all
/// preparation-only data, leaving a minimal [`MulticolorSchedule`].
pub struct Multicolor<C> {
    rect: Rect<usize>,
    /// `None` when `rings == 1` (off-board pixels already have zero weight).
    ring_of: Option<Arc<[u8]>>,
    ring_pixels: Vec<u64>,
    /// Flat `rings * rings` matrix (`phase * rings + ring`).
    lengths: Vec<f64>,
    layers: Vec<PreparedLayer<C>>,
    /// Pixels that ask for a thread and pixels on the board of every patch of
    /// the image, for [`Self::threads_for`].
    patches: Vec<[u32; 2]>,
}

/// Patches along the longest side of the image.
const PATCHES: usize = 64;
/// Shortest side of a patch: below it the dots of the dithering are noise.
const MIN_PATCH: usize = 8;

impl<C> Multicolor<C> {
    /// Builds the prepared multicolor state from `image` and `board`.
    ///
    /// Dithers `image` over `palette` on the board only, splits it into `rings`
    /// concentric equal-area rings (skipping the membrane solver when
    /// `rings == 1`), and builds the energy planes.
    ///
    /// Neither the dithering nor the weights look at the opacity or the
    /// thickness of the threads: they decide how much of every color must
    /// show, and [`Self::plan`] how many threads that takes.
    ///
    /// `background` is the color of the board. The parts of the image that look
    /// like it, and those where the image is transparent, are left to the board
    /// and ask for no threads. Its alpha is ignored. Without it the board is
    /// covered whole, and the alpha of the image is ignored too.
    ///
    /// # Panics
    /// If `rings` is not in `1..=254`.
    pub fn new<I, B, S, W>(
        image: &Image<I>,
        board: &B,
        palette: Vec<Thread<C>>,
        background: Option<C>,
        select: S,
        weighting: W,
        rings: u8,
    ) -> Result<Self, dither::Error>
    where
        I: Color,
        C: Color,
        B: Board,
        S: Selection,
        W: Weighting,
    {
        static NEVER_CANCEL: AtomicBool = AtomicBool::new(false);
        Self::new_with_exec(
            &SerialExec,
            image,
            board,
            palette,
            background,
            select,
            weighting,
            rings,
            &NEVER_CANCEL,
        )
    }

    /// Same as [`Self::new`], forming the weights on `exec` and checking
    /// `cancel` now and then: once it is raised, it ends with
    /// [`dither::Error::Cancelled`]. The result is the same.
    ///
    /// If `exec` stops working after a panic, the result is incomplete and must
    /// be discarded.
    ///
    /// # Panics
    /// If `rings` is not in `1..=254`.
    #[allow(clippy::too_many_arguments)]
    pub fn new_with_exec<I, B, S, W>(
        exec: &impl WeightExecutor<I, W>,
        image: &Image<I>,
        board: &B,
        palette: Vec<Thread<C>>,
        background: Option<C>,
        select: S,
        weighting: W,
        rings: u8,
        cancel: &AtomicBool,
    ) -> Result<Self, dither::Error>
    where
        I: Color,
        C: Color,
        B: Board,
        S: Selection,
        W: Weighting,
    {
        assert!((1..OUTSIDE).contains(&rings), "rings in 1..=254");
        if palette.is_empty() {
            return Err(dither::Error::EmptyPalette);
        }
        if palette.len() + usize::from(background.is_some()) > 256 {
            return Err(dither::Error::PaletteTooLarge);
        }
        for (color, thread) in palette.iter().enumerate() {
            let (opacity, thickness) = (thread.opacity(), thread.thickness);
            // Written so that NaN fails too.
            if !(opacity > 0. && opacity <= 1.) {
                return Err(dither::Error::InvalidOpacity { color });
            }
            if !(thickness > 0. && thickness.is_finite()) {
                return Err(dither::Error::InvalidThickness { color });
            }
        }

        match background.as_ref().and_then(|b| lay_over(image, b)) {
            Some(image) => Self::build(
                exec, &image, board, palette, background, select, weighting, rings, cancel,
            ),
            None => Self::build(
                exec, image, board, palette, background, select, weighting, rings, cancel,
            ),
        }
    }

    /// [`Self::new`] once the arguments are checked and `image` is opaque.
    #[allow(clippy::too_many_arguments)]
    fn build<I, B, S, W>(
        exec: &impl for<'a> Executor<WeightWork<'a, I, W>>,
        image: &Image<I>,
        board: &B,
        palette: Vec<Thread<C>>,
        background: Option<C>,
        select: S,
        weighting: W,
        rings: u8,
        cancel: &AtomicBool,
    ) -> Result<Self, dither::Error>
    where
        I: Color,
        C: Color,
        B: Board,
        S: Selection,
        W: Weighting,
    {
        let check = || match cancel.load(Ordering::Relaxed) {
            true => Err(dither::Error::Cancelled),
            false => Ok(()),
        };
        let rect = *image.rect();
        check()?;
        let (ring_of, ring_pixels) = rings::layout(rect, rings, |p| board.contains(p));
        check()?;
        let lengths = rings::chord_lengths(
            rect,
            &ring_of,
            rings,
            rings::sample(board.len()).map(|id| board.segment(id)),
        );

        // The board competes for the pixels as one more color. It goes first,
        // so it wins the ties: a thread of its color would be wasted.
        let colors: Vec<&C> = background
            .iter()
            .chain(palette.iter().map(|t| &t.color))
            .collect();
        let mut out = dither::dither_while(
            image,
            &colors,
            &select,
            Some(DitherRings {
                ring_of: &ring_of,
                count: rings,
            }),
            |_, _| check().is_ok(),
        )?;

        let patches = patches(rect, &ring_of, out.ditherer.indices(), background.is_some());
        let mut weights =
            weight_maps_with_exec(exec, cancel, image, &colors, &out.ditherer, &weighting)
                .ok_or(dither::Error::Cancelled)?;
        if background.is_some() {
            weights.remove(0);
            out.ring_counts.remove(0);
        }
        for map in &mut weights {
            for (weight, &ring) in map.iter_mut().zip(ring_of.iter()) {
                if ring == OUTSIDE {
                    *weight = Frac::ZERO;
                }
            }
        }

        let layers = palette
            .into_iter()
            .zip(weights)
            .zip(out.ring_counts)
            .map(|((thread, weights), ring_counts)| {
                let total_pixels = ring_counts.iter().sum();
                PreparedLayer {
                    opacity: thread.opacity(),
                    thread,
                    weights,
                    ring_counts,
                    total_pixels,
                    ring_factors: vec![Scalar::ZERO; usize::from(rings)],
                }
            })
            .collect();

        Ok(Self {
            rect,
            ring_of: (rings > 1).then_some(ring_of),
            ring_pixels,
            lengths,
            layers,
            patches,
        })
    }

    /// Sets how much of its energy a ring shows to a color before it opens, as
    /// `factor(color, ring)` in `[0, 1]` (clamped; NaN is 0).
    ///
    /// With 0, the default, the lines of a phase only look at the open rings.
    /// With 1 they look at the whole board, and the rings only decide the order
    /// of the colors. Ring 0 is open from the start, so its factor does nothing.
    ///
    /// The threads of every color and phase do not depend on it: [`Self::plan`]
    /// always takes the lines of a phase as if they stayed in the open rings.
    pub fn set_ring_factors(&mut self, factor: impl Fn(usize, usize) -> f32) {
        for (color, layer) in self.layers.iter_mut().enumerate() {
            for (ring, slot) in layer.ring_factors.iter_mut().enumerate() {
                let factor = factor(color, ring);
                let factor = if factor.is_nan() { 0. } else { factor };
                *slot = Scalar::from_num(factor.clamp(0., 1.));
            }
        }
    }

    /// [`Self::set_ring_factors`], by value.
    pub fn with_ring_factors(mut self, factor: impl Fn(usize, usize) -> f32) -> Self {
        self.set_ring_factors(factor);
        self
    }

    #[inline]
    pub fn rect(&self) -> Rect<usize> {
        self.rect
    }

    #[inline]
    pub fn rings(&self) -> u8 {
        self.ring_pixels.len() as u8
    }

    #[inline]
    pub fn num_colors(&self) -> usize {
        self.layers.len()
    }

    #[inline]
    pub fn thread(&self, color: usize) -> &Thread<C> {
        &self.layers[color].thread
    }

    #[inline]
    pub fn color(&self, color: usize) -> &C {
        &self.layers[color].thread.color
    }

    #[inline]
    pub fn pixel_count(&self, color: usize) -> u64 {
        self.layers[color].total_pixels
    }

    #[inline]
    pub fn ring_counts(&self, color: usize) -> &[u64] {
        &self.layers[color].ring_counts
    }

    /// Computes how `threads` would be allocated across colors and phases
    /// without consuming `self`.
    ///
    /// A color needs its pixels divided by the opacity and the thickness of its
    /// thread. With several rings, also what the threads of the outer ones hide
    /// counts.
    pub fn plan(&self, threads: u32) -> Plan {
        let inputs = self.inputs();
        let phase_quotas = rings::allocate(&inputs, &self.ring_pixels, &self.lengths, threads);
        Plan {
            quotas: phase_quotas.iter().map(|q| q.iter().sum()).collect(),
            phase_quotas,
        }
    }

    /// Threads that cover `coverage`, in `[0, 1)`, of what asks for them, given
    /// their thickness and opacity: a good number to start from.
    ///
    /// They fall on top of each other, so every thread covers less than the one
    /// before and no number covers it all. What the board already shows asks
    /// for none.
    ///
    /// The threads are taken as if they fell at random where they are needed.
    /// They are not that precise: they also cross the parts that need none.
    ///
    /// # Panics
    /// If `coverage` is not in `[0, 1)`.
    pub fn threads_for(&self, coverage: f64) -> u32 {
        assert!((0. ..1.).contains(&coverage), "coverage in [0, 1)");
        // Surface of the threads over a surface, covered as asked.
        let surface = |asked: f64, area: f64| -(1. - coverage * asked / area).ln() * area;
        // The rings know the fraction of their pixels that ask for threads, not
        // if they are together or scattered. Together they need more.
        let patches: f64 = self
            .patches
            .iter()
            .map(|&[asked, area]| surface(f64::from(asked), f64::from(area)))
            .sum();
        let rings: f64 = (self.ring_pixels.iter().enumerate())
            .filter(|&(_, &area)| area > 0)
            .map(|(ring, &area)| {
                let asked: u64 = self.layers.iter().map(|l| l.ring_counts[ring]).sum();
                surface(asked as f64, area as f64)
            })
            .sum();
        if rings <= 0. {
            return 0;
        }
        let threads =
            rings::threads_for(&self.inputs(), &self.ring_pixels, &self.lengths, coverage);
        (threads * patches / rings).round() as u32
    }

    fn inputs(&self) -> Vec<ColorInput<'_>> {
        self.layers
            .iter()
            .map(|l| ColorInput {
                ring_counts: &l.ring_counts,
                width: l.thread.thickness,
                opacity: l.opacity,
            })
            .collect()
    }

    /// Consumes `self`, drops all preparation-only state (and `ring_of` when
    /// `rings == 1`), and returns the minimal executable [`MulticolorSchedule`]
    /// for `threads`.
    pub fn start(self, threads: u32) -> MulticolorSchedule {
        let plan = self.plan(threads);
        let rings = self.ring_pixels.len() as u8;
        let ring_of = self.ring_of;

        let layers: Vec<Layer> = self
            .layers
            .into_iter()
            .zip(plan.phase_quotas)
            .map(|(l, phase_quotas)| Layer {
                width: l.thread.thickness,
                opacity: l.opacity,
                plane: RingPlane::new(l.weights, ring_of.clone(), l.ring_factors),
                phase_quotas,
            })
            .collect();

        let remaining: u32 = layers.iter().flat_map(|l| &l.phase_quotas).sum();
        let interleave = Interleave::new(layers.iter().map(|l| l.phase_quotas[0]));

        MulticolorSchedule {
            rect: self.rect,
            layers,
            interleave,
            rings,
            phase: 0,
            remaining,
        }
    }
}

/// The patches of [`Multicolor::threads_for`]. With a `background`, the pixels
/// of `indices` at zero are the ones the board keeps.
fn patches(rect: Rect<usize>, ring_of: &[u8], indices: &[u8], background: bool) -> Vec<[u32; 2]> {
    let side = rect.width.max(rect.height).div_ceil(PATCHES).max(MIN_PATCH);
    let columns = rect.width.div_ceil(side);
    let mut patches = vec![[0; 2]; columns * rect.height.div_ceil(side)];
    for (pixel, (&ring, &index)) in ring_of.iter().zip(indices).enumerate() {
        if ring == OUTSIDE {
            continue;
        }
        let (x, y) = (pixel % rect.width, pixel / rect.width);
        let [asked, area] = &mut patches[y / side * columns + x / side];
        *asked += u32::from(!background || index != 0);
        *area += 1;
    }
    patches.retain(|&[_, area]| area > 0);
    patches
}

struct Layer {
    width: f32,
    opacity: f32,
    plane: RingPlane,
    phase_quotas: Vec<u32>,
}

/// Minimal runtime schedule produced by [`Multicolor::start`].
///
/// Holds only what stepping needs. When `rings > 1`, the shared `ring_of` mask
/// is dropped as soon as every ring shows whole, at the latest in the last phase.
pub struct MulticolorSchedule {
    rect: Rect<usize>,
    layers: Vec<Layer>,
    interleave: Interleave,
    rings: u8,
    phase: u8,
    remaining: u32,
}

impl MulticolorSchedule {
    #[inline]
    pub fn len(&self) -> usize {
        self.remaining as usize
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.remaining == 0
    }

    #[inline]
    pub fn num_colors(&self) -> usize {
        self.layers.len()
    }

    #[inline]
    pub fn phase_quotas(&self, color: usize) -> &[u32] {
        &self.layers[color].phase_quotas
    }
}

impl Schedule for MulticolorSchedule {
    type Plane = RingPlane;

    #[inline]
    fn rect(&self) -> Rect<usize> {
        self.rect
    }

    #[inline]
    fn layers(&self) -> impl ExactSizeIterator<Item = (&RingPlane, f32)> {
        self.layers.iter().map(|l| (&l.plane, l.width))
    }

    #[inline]
    fn opacity(&self, layer: usize) -> f32 {
        self.layers[layer].opacity
    }

    fn next(
        &mut self,
        mut refresh: impl FnMut(usize, &RingPlane),
    ) -> Option<ActiveLayer<'_, RingPlane>> {
        loop {
            if let Some(color) = self.interleave.next() {
                self.remaining -= 1;
                let layer = &mut self.layers[color];
                return Some(ActiveLayer {
                    index: color,
                    width: layer.width,
                    plane: &mut layer.plane,
                });
            }
            if self.phase + 1 >= self.rings {
                return None;
            }
            self.phase += 1;
            let phase = usize::from(self.phase);
            for (i, layer) in self.layers.iter_mut().enumerate() {
                if layer.plane.open(phase) {
                    refresh(i, &layer.plane);
                }
            }
            self.interleave
                .reset(self.layers.iter().map(|l| l.phase_quotas[phase]));
        }
    }

    #[inline]
    fn remaining(&self) -> Option<usize> {
        Some(self.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::space::OkLab;
    use crate::weighting::Dithered;
    use string_art_core::Candidate;
    use string_art_core::geometry::{Point, Segment};
    use string_art_grid::Grid;

    const SIDE: usize = 48;

    struct TestBoard {
        segments: Vec<Segment<f32>>,
    }

    impl TestBoard {
        fn circle() -> Self {
            let (r, c, nails) = (SIDE as f32 / 2. - 0.01, SIDE as f32 / 2., 48);
            let point = |i: usize| {
                let a = std::f32::consts::TAU * i as f32 / nails as f32;
                Point::new(c + r * a.cos(), c + r * a.sin())
            };
            let segments = (0..nails)
                .flat_map(|i| (i + 1..nails).map(move |j| (i, j)))
                .map(|(i, j)| Segment {
                    start: point(i),
                    end: point(j),
                })
                .collect();
            Self { segments }
        }
    }

    impl Board for TestBoard {
        type Anchor = usize;

        fn len(&self) -> usize {
            self.segments.len()
        }

        fn segment(&self, id: usize) -> &Segment<f32> {
            &self.segments[id]
        }

        fn start(&self) -> usize {
            0
        }

        fn degree(&self, _: &usize) -> usize {
            0
        }

        fn neighbors<'a>(
            &'a self,
            _: &'a usize,
            _: std::ops::Range<usize>,
        ) -> impl Iterator<Item = Candidate<'a, usize>> + 'a {
            std::iter::empty()
        }

        fn contains(&self, p: Point<f32>) -> bool {
            let r = SIDE as f32 / 2.;
            let (dx, dy) = (p.x - r, p.y - r);
            dx * dx + dy * dy <= r * r
        }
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
        vec![Thread::new([0.; 3], 1.), Thread::new([1.; 3], 1.)]
    }

    fn prepare<C: Color>(palette: Vec<Thread<C>>, rings: u8) -> Multicolor<C> {
        prepare_over(&image(), palette, None, rings)
    }

    fn prepare_over<I: Color, C: Color>(
        image: &Image<I>,
        palette: Vec<Thread<C>>,
        background: Option<C>,
        rings: u8,
    ) -> Multicolor<C> {
        let board = TestBoard::circle();
        Multicolor::new(image, &board, palette, background, OkLab, Dithered, rings).unwrap()
    }

    fn drain(schedule: &mut MulticolorSchedule) -> Vec<usize> {
        std::iter::from_fn(|| schedule.next(|_, _| {}).map(|a| a.index)).collect()
    }

    #[test]
    fn counts_the_board_only() {
        let multi = prepare(black_white(), 4);
        let board_area: u64 = multi.ring_pixels.iter().sum();
        let pixel_sum: u64 = (0..multi.num_colors()).map(|c| multi.pixel_count(c)).sum();
        let plan = multi.plan(1000);
        let quota_sum: u32 = plan.quotas.iter().sum();
        assert_eq!(pixel_sum, board_area);
        assert_eq!(quota_sum, 1000);
        for c in 0..multi.num_colors() {
            assert_eq!(plan.phase_quotas[c].iter().sum::<u32>(), plan.quotas[c]);
        }

        let schedule = multi.start(1000);
        assert_eq!(schedule.len(), 1000);
        for (plane, _) in schedule.layers() {
            assert_eq!(plane.len(), SIDE * SIDE);
            let ring_of = plane.ring_of.as_ref().unwrap();
            for (pixel, &r) in ring_of.iter().enumerate() {
                assert!(r != OUTSIDE || plane.get(pixel) == Frac::ZERO);
            }
        }
    }

    #[test]
    fn rings_draw_the_center_last() {
        let mut schedule = prepare(black_white(), 4).start(400);
        let black = schedule.phase_quotas(0).to_vec();
        assert_eq!(&black[..2], [0, 0], "{black:?}");
        let seq = drain(&mut schedule);
        assert_eq!(seq.len(), 400);
        let first_black = seq.iter().position(|&c| c == 0).unwrap();
        assert!(seq[..first_black].iter().all(|&c| c == 1));
        assert!(first_black > 100, "{first_black}");
    }

    #[test]
    fn maps_only_show_the_open_rings_and_drop_mask_on_last_phase() {
        let mut schedule = prepare(black_white(), 4).start(400);
        let shown = |schedule: &MulticolorSchedule, max: u8| {
            schedule.layers().all(|(plane, _)| {
                let ring_of = plane.ring_of.as_ref().unwrap();
                ring_of
                    .iter()
                    .enumerate()
                    .all(|(pixel, &r)| r == OUTSIDE || r <= max || plane.get(pixel) == Frac::ZERO)
            })
        };
        assert!(shown(&schedule, 0));
        let phase0: u32 = (0..schedule.num_colors())
            .map(|c| schedule.phase_quotas(c)[0])
            .sum();
        for _ in 0..phase0 {
            schedule.next(|_, _| {});
        }
        assert!(shown(&schedule, 0));
        schedule.next(|_, _| {});
        assert!(shown(&schedule, 1));
        assert!(!shown(&schedule, 0), "ring 1 is open");

        // Drain the rest and verify the shared mask was dropped on the last phase.
        drain(&mut schedule);
        assert!(schedule.layers().all(|(plane, _)| plane.ring_of.is_none()));
    }

    /// Every ring that is not open shows its energies times the factor of its
    /// color, and the open ones show them whole.
    #[test]
    fn closed_rings_show_the_factor_of_their_color() {
        let factor =
            |color: usize, ring: usize| [[0.9, 0.5, 0., 1.], [0., 1., 0.25, 0.5]][color][ring];
        let multi = prepare(black_white(), 4).with_ring_factors(factor);
        let plan = multi.plan(400);
        let whole: Vec<Vec<Frac>> = multi.layers.iter().map(|l| l.weights.clone()).collect();
        let ring_of = multi.ring_of.clone().unwrap();
        let mut schedule = multi.start(400);
        for phase in 0..4 {
            for (color, (plane, _)) in schedule.layers().enumerate() {
                for (pixel, &ring) in ring_of.iter().enumerate() {
                    let weight = whole[color][pixel];
                    let ring = usize::from(ring);
                    if ring <= phase || ring == usize::from(OUTSIDE) {
                        assert_eq!(plane.get(pixel), weight, "{phase} {color} {ring}");
                        continue;
                    }
                    let expected = weight.to_num::<f64>() * f64::from(factor(color, ring));
                    let shown = plane.get(pixel).to_num::<f64>();
                    assert!((shown - expected).abs() < 1e-9, "{phase} {color} {ring}");
                }
            }
            // The rest of the phase and the first one of the next.
            let used: u32 = (0..=phase)
                .map(|p| plan.phase_quotas.iter().map(|q| q[p]).sum::<u32>())
                .sum();
            while phase < 3 && schedule.len() as u32 + used >= 400 {
                schedule.next(|_, _| {});
            }
        }
    }

    /// With everything visible the mask is not needed, nothing has to be
    /// refreshed, and the colors still come out in the order of the rings.
    #[test]
    fn a_factor_of_one_only_keeps_the_order() {
        let order = drain(&mut prepare(black_white(), 4).start(400));
        let mut schedule = prepare(black_white(), 4)
            .with_ring_factors(|_, _| 1.)
            .start(400);
        assert!(schedule.layers().all(|(plane, _)| plane.ring_of.is_none()));
        let mut refreshed = 0;
        let colors: Vec<usize> =
            std::iter::from_fn(|| schedule.next(|_, _| refreshed += 1).map(|a| a.index)).collect();
        assert_eq!((colors, refreshed), (order, 0));
    }

    #[test]
    fn invalid_ring_factors_are_brought_into_range() {
        let multi =
            prepare(black_white(), 4).with_ring_factors(|_, ring| [0., f32::NAN, -1., 7.][ring]);
        assert_eq!(
            multi.layers[0].ring_factors,
            [Scalar::ZERO, Scalar::ZERO, Scalar::ZERO, Scalar::ONE]
        );
    }

    #[test]
    fn one_ring_draws_everything_at_once_without_mask() {
        let multi = prepare(black_white(), 1);
        assert!(multi.ring_of.is_none());
        let plan = multi.plan(300);
        assert_eq!(plan.phase_quotas[0], [plan.quotas[0]]);
        assert_eq!(plan.phase_quotas[1], [plan.quotas[1]]);
        let schedule = multi.start(300);
        assert!(schedule.layers().all(|(plane, _)| plane.ring_of.is_none()));
    }

    #[test]
    fn opacity_and_thickness_reach_the_schedule() {
        let palette = vec![
            Thread::new([0., 0., 0., 0.3], 2.5),
            Thread::new([1., 1., 1., 1.], 0.5),
        ];
        let multi = prepare(palette, 3);
        let plan = multi.plan(500);
        assert_eq!(plan.quotas.iter().sum::<u32>(), 500);
        let schedule = multi.start(500);
        let widths: Vec<f32> = schedule.layers().map(|(_, w)| w).collect();
        assert_eq!(widths, [2.5, 0.5]);
        assert_eq!([schedule.opacity(0), schedule.opacity(1)], [0.3, 1.]);
    }

    /// Threads of black and white over an image that is half and half.
    fn split_half<C: Color>(black: Thread<C>, white: Thread<C>) -> Vec<u32> {
        let side = SIDE;
        let pixels = (0..side * side)
            .map(|i| {
                if i % side < side / 2 {
                    [0u8; 3]
                } else {
                    [255; 3]
                }
            })
            .collect();
        let image = Image(unsafe { Grid::from_raw(pixels, Rect::new(side, side)) });
        let board = TestBoard::circle();
        let palette = vec![black, white];
        let multi = Multicolor::new(&image, &board, palette, None, OkLab, Dithered, 1).unwrap();
        assert_eq!(multi.pixel_count(0), multi.pixel_count(1));
        multi.plan(1000).quotas
    }

    #[test]
    fn weaker_threads_get_a_larger_quota() {
        let black = Thread::new([0., 0., 0., 1.], 1.);
        let white = |a: f32, thickness| Thread::new([1., 1., 1., a], thickness);
        assert_eq!(split_half(black, white(1., 1.)), [500, 500]);
        assert_eq!(split_half(black, white(0.5, 1.)), [333, 667]);
        assert_eq!(split_half(black, white(1., 2.)), [667, 333]);
        assert_eq!(split_half(black, white(0.5, 2.)), [500, 500]);
    }

    #[test]
    fn bytes_and_floats_plan_the_same() {
        let bytes = split_half(
            Thread::new([0u8, 0, 0, 255], 1.),
            Thread::new([255, 255, 255, 51], 1.),
        );
        let floats = split_half(
            Thread::new([0f32, 0., 0., 1.], 1.),
            Thread::new([1., 1., 1., 0.2], 1.),
        );
        assert_eq!(bytes, floats);
    }

    /// The board takes the pixels of its color, even from a thread of the same
    /// one, and the threads go where they are needed.
    #[test]
    fn the_board_leaves_its_pixels_without_threads() {
        for rings in [1, 4] {
            let covered = prepare(black_white(), rings);
            let multi = prepare_over(&image(), black_white(), Some([1.; 3]), rings);
            assert_eq!(multi.num_colors(), 2);
            assert_eq!(multi.pixel_count(0), covered.pixel_count(0));
            assert_eq!(multi.pixel_count(1), 0);
            assert_eq!(multi.plan(300).quotas, [300, 0]);

            let (black, white) = (&multi.layers[0].weights, &multi.layers[1].weights);
            assert_eq!(black, &covered.layers[0].weights);
            assert!(white.iter().all(|&w| w == Frac::ZERO));
        }
    }

    /// Mean length of the segments of [`TestBoard::circle`].
    fn mean_length() -> f64 {
        let segments = TestBoard::circle().segments;
        let sum: f64 = segments
            .iter()
            .map(|s| f64::from((s.end.x - s.start.x).hypot(s.end.y - s.start.y)))
            .sum();
        sum / segments.len() as f64
    }

    /// `length · thickness · opacity · threads` is `-ln(1 - coverage)` times the
    /// board, and what each color gets depends on its own thread.
    #[test]
    fn suggested_threads_follow_the_thickness_and_the_opacity() {
        let suggest = |opacity: f32, thickness: f32, coverage: f64| {
            let thread = |v: f32| Thread::new([v, v, v, opacity], thickness);
            let multi = prepare(vec![thread(0.), thread(1.)], 1);
            f64::from(multi.threads_for(coverage))
        };
        let area = f64::from(SIDE as u32).powi(2) * std::f64::consts::FRAC_PI_4;
        let expected = 0.1f64.ln().abs() * area / (mean_length() * 0.1);
        let near = |a: f64, b: f64| assert!((a / b - 1.).abs() < 0.03, "{a} {b}");
        near(suggest(1., 0.1, 0.9), expected);
        near(suggest(0.5, 0.1, 0.9), 2. * expected);
        near(suggest(1., 0.05, 0.9), 2. * expected);
        near(suggest(1., 0.1, 0.99), 2. * expected);
        assert_eq!(suggest(1., 0.1, 0.), 0.);
    }

    /// The disc takes 1/9 of the board. With rings a few more: the threads that
    /// reach the center spend a part of their length on the outer ones.
    #[test]
    fn the_board_lowers_the_suggested_threads() {
        for rings in [1, 4] {
            let thin = || vec![Thread::new([0.; 3], 0.1)];
            let all = prepare(thin(), rings).threads_for(0.9);
            let disc = prepare_over(&image(), thin(), Some([1.; 3]), rings).threads_for(0.9);
            let share = f64::from(disc) / f64::from(all);
            assert!((0.06..0.2).contains(&share), "{rings}: {disc} / {all}");
        }
    }

    #[test]
    fn an_image_like_the_board_needs_no_threads() {
        for rings in [1, 4] {
            let blank = Image(unsafe {
                Grid::from_raw(vec![[1f32; 3]; SIDE * SIDE].into(), Rect::new(SIDE, SIDE))
            });
            let multi = prepare_over(&blank, black_white(), Some([1.; 3]), rings);
            assert_eq!(multi.plan(300).quotas, [0, 0]);
            assert_eq!(multi.threads_for(0.9), 0);
            assert!(drain(&mut multi.start(300)).is_empty());
        }
    }

    /// The disc of [`image`] cut out, with black under what is transparent.
    #[test]
    fn transparent_pixels_are_left_to_the_board() {
        let opaque = image();
        let pixels = opaque.buffer().iter();
        let cut = Image(unsafe {
            Grid::from_raw(
                pixels.map(|p| [0., 0., 0., 1. - p.0]).collect(),
                *opaque.rect(),
            )
        });
        for rings in [1, 4] {
            let expected = prepare_over(&opaque, black_white(), Some([1.; 3]), rings);
            let multi = prepare_over(&cut, black_white(), Some([1.; 3]), rings);
            assert_eq!(multi.plan(300), expected.plan(300));
            assert_eq!(multi.layers[0].weights, expected.layers[0].weights);
        }
    }

    #[test]
    fn invalid_threads_are_rejected() {
        fn error<C: Color + Copy>(good: C, color: C, thickness: f32) -> Option<dither::Error> {
            let palette = vec![Thread::new(good, 1.), Thread::new(color, thickness)];
            let board = TestBoard::circle();
            Multicolor::new(&image(), &board, palette, None, OkLab, Dithered, 1).err()
        }
        let opacity = Some(dither::Error::InvalidOpacity { color: 1 });
        let thickness = Some(dither::Error::InvalidThickness { color: 1 });
        let white = [1f32; 4];
        for a in [0., -0.5, 1.5, f32::NAN] {
            assert_eq!(error(white, [1., 1., 1., a], 1.), opacity, "{a}");
        }
        for t in [0., -1., f32::INFINITY, f32::NAN] {
            assert_eq!(error(white, white, t), thickness, "{t}");
        }
        // The faintest thread a byte can hold is still a thread.
        assert_eq!(error([255u8; 4], [255, 255, 255, 0], 1.), opacity);
        assert_eq!(error([255u8; 4], [255, 255, 255, 1], 1.), None);
    }

    #[test]
    fn a_cancelled_preparation_says_so() {
        let cancel = AtomicBool::new(true);
        let result = Multicolor::new_with_exec(
            &SerialExec,
            &image(),
            &TestBoard::circle(),
            black_white(),
            None,
            OkLab,
            Dithered,
            4,
            &cancel,
        );
        assert_eq!(result.err(), Some(dither::Error::Cancelled));
    }
}
