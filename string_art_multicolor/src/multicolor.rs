use std::sync::Arc;

use string_art_color::{Color, Image};
use string_art_core::geometry::Rect;
use string_art_core::{ActiveLayer, Board, Frac, Plane, Schedule};

use crate::dither::{self, Rings as DitherRings};
use crate::interleave::Interleave;
use crate::quota::quotas;
use crate::rings::{self, ColorInput, OUTSIDE};
use crate::space::{Channel, Diffusion, Selection, srgb_of};
use crate::thread::Thread;
use crate::weighting::{Weighting, weight_maps};

/// The energy plane of one color layer: a single buffer of real energies that
/// masks pixels belonging to rings that are not open yet.
///
/// Once all rings are open (or when there is only one ring), `ring_of` is
/// dropped (`None`) to free the mask memory and skip the lookup during scoring.
#[derive(Clone, Debug)]
pub struct RingPlane {
    weights: Vec<Frac>,
    /// Shared across all color layers of a computation ([`OUTSIDE`] off the
    /// board), or `None` once every board pixel is visible.
    ring_of: Option<Arc<[u8]>>,
    phase: u8,
}

impl Plane for RingPlane {
    #[inline(always)]
    fn len(&self) -> usize {
        self.weights.len()
    }

    #[inline(always)]
    fn get(&self, pixel: usize) -> Frac {
        if let Some(ring_of) = &self.ring_of
            && ring_of[pixel] > self.phase
        {
            Frac::ZERO
        } else {
            self.weights[pixel]
        }
    }

    #[inline(always)]
    fn get_mut(&mut self, pixel: usize) -> &mut Frac {
        &mut self.weights[pixel]
    }
}

struct PreparedLayer<C> {
    thread: Thread<C>,
    weights: Vec<Frac>,
    ring_counts: Vec<u64>,
    total_pixels: u64,
}

/// Summary of how [`Multicolor::start`] allocates `threads` across colors and
/// phases.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub quotas: Vec<u32>,
    pub phase_quotas: Vec<Vec<u32>>,
    pub coverage: f64,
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
    /// Flat `rings * rings` matrix (`phase * rings + ring`); empty when
    /// `rings == 1`.
    lengths: Vec<f64>,
    layers: Vec<PreparedLayer<C>>,
}

impl<C> Multicolor<C> {
    /// Builds the prepared multicolor state from `image` and `board`.
    ///
    /// Dithers `image` over `palette` on the board only, splits it into `rings`
    /// concentric equal-area rings (skipping the membrane solver and chord
    /// scan when `rings == 1`), and builds the energy planes.
    ///
    /// # Panics
    /// If `rings` is not in `1..=254`.
    #[allow(clippy::too_many_arguments)]
    pub fn new<I, B, S, D, W>(
        image: &Image<I>,
        board: &B,
        palette: Vec<Thread<C>>,
        select: S,
        diffuse: D,
        weighting: W,
        rings: u8,
    ) -> Result<Self, dither::Error>
    where
        I: Color<Unit: Channel>,
        C: Color<Unit: Channel>,
        B: Board,
        S: Selection,
        D: Diffusion,
        W: Weighting,
    {
        assert!((1..OUTSIDE).contains(&rings), "rings in 1..=254");
        if palette.is_empty() {
            return Err(dither::Error::EmptyPalette);
        }
        if palette.len() > 256 {
            return Err(dither::Error::PaletteTooLarge);
        }

        let rect = *image.rect();
        let (ring_of, ring_pixels) = rings::layout(rect, rings, |p| board.contains(p));
        let lengths = if rings > 1 {
            rings::chord_lengths(rect, &ring_of, rings, board.segments())
        } else {
            Vec::new()
        };

        let colors: Vec<[f32; 3]> = palette.iter().map(|t| srgb_of(&t.color).0).collect();
        let out = dither::dither_in(
            image,
            &colors,
            &select,
            &diffuse,
            Some(DitherRings {
                ring_of: &ring_of,
                count: rings,
            }),
            |_, _| {},
        )?;

        let mut weights = weight_maps(image, &colors, &out.ditherer, &weighting);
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
                    thread,
                    weights,
                    ring_counts,
                    total_pixels,
                }
            })
            .collect();

        Ok(Self {
            rect,
            ring_of: (rings > 1).then_some(ring_of),
            ring_pixels,
            lengths,
            layers,
        })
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
    pub fn plan(&self, threads: u32) -> Plan {
        let counts: Vec<u64> = self.layers.iter().map(|l| l.total_pixels).collect();
        let color_quotas = quotas(&counts, threads);

        if self.ring_pixels.len() == 1 {
            let phase_quotas = color_quotas.iter().map(|&q| vec![q]).collect();
            return Plan {
                quotas: color_quotas,
                phase_quotas,
                coverage: 0.,
            };
        }

        let inputs: Vec<ColorInput<'_>> = self
            .layers
            .iter()
            .zip(&color_quotas)
            .map(|(l, &total)| ColorInput {
                ring_counts: &l.ring_counts,
                total,
                width: l.thread.thickness,
                opacity: l.thread.opacity,
            })
            .collect();
        let allocation = rings::allocate(&inputs, &self.ring_pixels, &self.lengths);
        Plan {
            quotas: color_quotas,
            phase_quotas: allocation.quotas,
            coverage: allocation.coverage,
        }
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
                plane: RingPlane {
                    weights: l.weights,
                    ring_of: ring_of.clone(),
                    phase: 0,
                },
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

struct Layer {
    width: f32,
    plane: RingPlane,
    phase_quotas: Vec<u32>,
}

/// Minimal runtime schedule produced by [`Multicolor::start`].
///
/// Holds only what stepping needs. When `rings > 1`, the shared `ring_of` mask
/// is dropped as soon as the last phase opens.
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
            let ring = self.phase;
            let is_last = ring + 1 == self.rings;
            for (i, layer) in self.layers.iter_mut().enumerate() {
                layer.plane.phase = ring;
                if is_last {
                    layer.plane.ring_of = None;
                }
                refresh(i, &layer.plane);
            }
            let phase = usize::from(ring);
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
    use crate::space::{LinearRgb, OkLab};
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
        vec![Thread::opaque([0.; 3]), Thread::opaque([1.; 3])]
    }

    fn prepare<C: Color<Unit: Channel>>(palette: Vec<Thread<C>>, rings: u8) -> Multicolor<C> {
        let board = TestBoard::circle();
        Multicolor::new(&image(), &board, palette, OkLab, LinearRgb, Dithered, rings).unwrap()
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
        assert!(plan.coverage > 0. && plan.coverage < 1., "{}", plan.coverage);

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
    fn opacity_and_thickness_are_preserved() {
        let palette = vec![Thread::new([0.; 3], 0.3, 2.5), Thread::new([1.; 3], 1., 0.5)];
        let multi = prepare(palette, 3);
        let plan = multi.plan(500);
        assert_eq!(plan.quotas.iter().sum::<u32>(), 500);
        let schedule = multi.start(500);
        let widths: Vec<f32> = schedule.layers().map(|(_, w)| w).collect();
        assert_eq!(widths, [2.5, 0.5]);
    }
}
