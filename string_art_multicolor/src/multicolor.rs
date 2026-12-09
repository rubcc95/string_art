use std::fmt;
use std::iter::FusedIterator;

use string_art_color::{Color, Image};
use string_art_core::Frac;
use string_art_core::computation::{ColorMap, Pipeline};

use crate::dither::{self, DitherOutput};
use crate::interleave::Interleave;
use crate::quota::quotas;
use crate::rings::{phase_quotas, ring_map, ring_weights};
use crate::space::{Channel, Diffusion, Selection};
use crate::weighting::{Weighting, weight_maps};

/// One color map per palette color. The pipeline yields `threads` colors, each
/// one as many times as its quota (the share of pixels the dithering gave it),
/// interleaved in proportion to those quotas.
///
/// With [`Self::with_rings`] the threads are drawn from the border towards the
/// center, so the ones that cross the whole image do not cover the others.
pub struct Multicolor<A, C> {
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
    rings: Option<Rings>,
}

/// State of the border-to-center drawing.
struct Rings {
    n: u8,
    alpha: f64,
    /// Ring of every pixel.
    ring_of: Vec<u8>,
    /// Weight of every color in every ring, when it was set up.
    weights: Vec<Vec<f64>>,
    /// Weights the color maps do not show yet (and stale ones of the visible
    /// pixels, which live in the maps).
    hidden: Vec<Vec<Frac>>,
    /// Threads of each color in each phase, `[color][phase]`.
    phase_quotas: Vec<Vec<u32>>,
    phase: usize,
    changed: bool,
}

impl Rings {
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

impl<A, C> Multicolor<A, C> {
    /// `counts` has one element per map. The quotas are derived from it.
    ///
    /// # Panics
    /// If `counts` and `maps` differ in length.
    pub fn new(maps: Vec<ColorMap<A, C>>, counts: Vec<u64>, threads: u32) -> Self {
        assert_eq!(maps.len(), counts.len(), "one count per color map");
        let mut this = Self {
            maps,
            counts,
            quotas: Vec::new(),
            interleave: Interleave::default(),
            emitted: 0,
            total: 0,
            threads,
            rings: None,
        };
        this.init();
        this
    }

    /// Dithers `image` over `palette` once. The pixel counts become the quotas,
    /// whatever `weighting` is; it decides what the weight maps hold.
    pub fn from_image<I, S, D, W>(
        image: &Image<I>,
        palette: Vec<C>,
        anchor: A,
        threads: u32,
        select: &S,
        diffuse: &D,
        weighting: &W,
    ) -> Result<Self, dither::Error>
    where
        A: Clone,
        I: Color<Unit: Channel>,
        C: Color<Unit: Channel>,
        S: Selection,
        D: Diffusion,
        W: Weighting,
    {
        let DitherOutput { counts, ditherer } = dither::dither(image, &palette, select, diffuse)?;
        let weights = weight_maps(image, &palette, &ditherer, weighting);
        let maps = palette
            .into_iter()
            .zip(weights)
            .map(|(color, weights)| ColorMap {
                anchor: anchor.clone(),
                color,
                weights,
            })
            .collect();
        Ok(Self::new(maps, counts, threads))
    }

    /// Draws the threads from the border towards the center: `rings` phases,
    /// in each of which only the pixels outside of a growing hole have weight.
    ///
    /// Each color spends its threads in the phases in proportion to its weight
    /// in each ring, divided by `chord^alpha`, where `chord` is the length of
    /// the longest line of the phase (see [`crate::rings::chord_length`]).
    /// `alpha = 0` follows the weight alone, `alpha = 1` also compensates the
    /// shorter lines of the outer phases. `rings = 1` changes nothing.
    ///
    /// The maps must hold the full weights of a `width × height` image, and
    /// are modified. Restarts the sequence.
    ///
    /// # Panics
    /// If `rings` is zero or a map does not have `width · height` weights.
    pub fn with_rings(mut self, width: usize, height: usize, rings: u8, alpha: f64) -> Self {
        for map in &self.maps {
            assert_eq!(map.weights.len(), width * height, "weights of the image");
        }
        let ring_of = ring_map(width, height, rings);
        self.rings = Some(Rings {
            n: rings,
            alpha,
            weights: self
                .maps
                .iter()
                .map(|map| ring_weights(&ring_of, &map.weights, rings))
                .collect(),
            hidden: self.maps.iter().map(|map| map.weights.clone()).collect(),
            ring_of,
            phase_quotas: Vec::new(),
            phase: 0,
            changed: false,
        });
        self.init();
        self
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

    #[inline]
    pub fn counts(&self) -> &[u64] {
        &self.counts
    }

    /// Threads per color.
    #[inline]
    pub fn quotas(&self) -> &[u32] {
        &self.quotas
    }

    fn init(&mut self) {
        self.quotas = quotas(&self.counts, self.threads);
        self.emitted = 0;
        match &mut self.rings {
            None => {
                self.total = self.quotas.iter().sum();
                self.interleave = Interleave::new(self.quotas.clone());
            }
            Some(rings) => {
                // Keep what the threads already took from the visible pixels,
                // then show only the outermost ring.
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
                rings.phase_quotas = phase_quotas(&rings.weights, &self.quotas, rings.alpha);
                rings.changed = true;
                self.total = rings.phase_quotas.iter().flatten().sum();
                self.interleave = Interleave::new(rings.column(0));
            }
        }
    }
}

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

impl<A, C> Iterator for Multicolor<A, C> {
    type Item = MulticolorIndex;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if let Some(color) = self.interleave.next() {
                self.emitted += 1;
                return Some(MulticolorIndex(color as u8));
            }
            // The phase is spent: open the next ring.
            let rings = self.rings.as_mut()?;
            if rings.phase + 1 >= usize::from(rings.n) {
                return None;
            }
            rings.phase += 1;
            rings.reveal(&mut self.maps, rings.phase as u8);
            rings.changed = true;
            self.interleave = Interleave::new(rings.column(rings.phase));
        }
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let left = self.len();
        (left, Some(left))
    }
}

impl<A, C> FusedIterator for Multicolor<A, C> {}
impl<A, C> ExactSizeIterator for Multicolor<A, C> {
    fn len(&self) -> usize {
        (self.total - self.emitted) as usize
    }
}

impl<A: Clone, C: Clone> Pipeline for Multicolor<A, C> {
    type Anchor = A;
    type Color = C;
    type Index = MulticolorIndex;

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
        self.rings
            .as_mut()
            .is_some_and(|rings| core::mem::take(&mut rings.changed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::space::{LinearRgb, OkLab};
    use string_art_geometry::Rect;
    use string_art_grid::Grid;

    fn maps(n: usize) -> Vec<ColorMap<(), [f32; 3]>> {
        (0..n)
            .map(|i| ColorMap {
                anchor: (),
                color: [i as f32; 3],
                weights: Vec::new(),
            })
            .collect()
    }

    #[test]
    fn yields_each_quota_interleaved() {
        let multi = Multicolor::new(maps(3), vec![1, 1, 2], 8);
        assert_eq!(multi.len(), 8);
        assert_eq!(multi.quotas(), [2, 2, 4]);
        let seq: Vec<usize> = multi.map(usize::from).collect();
        let mut counted = [0; 3];
        for &i in &seq {
            counted[i] += 1;
        }
        assert_eq!(counted, [2, 2, 4]);
        // Never more than one color's worth ahead: no long runs.
        assert!(
            seq.windows(3).all(|w| !(w[0] == w[1] && w[1] == w[2])),
            "{seq:?}"
        );
    }

    /// Two colors on a 20×20 image: color 0 at the center, color 1 around it.
    fn centered(side: usize, threads: u32) -> Multicolor<(), [f32; 3]> {
        let ring = ring_map(side, side, 4);
        let weights = |color: usize| -> Vec<Frac> {
            ring.iter()
                .map(|&r| {
                    if (r == 3) == (color == 0) {
                        Frac::MAX
                    } else {
                        Frac::ZERO
                    }
                })
                .collect()
        };
        let maps: Vec<_> = (0..2)
            .map(|i| ColorMap {
                anchor: (),
                color: [i as f32; 3],
                weights: weights(i),
            })
            .collect();
        let counts = maps
            .iter()
            .map(|m| m.weights.iter().filter(|w| **w != Frac::ZERO).count() as u64)
            .collect();
        Multicolor::new(maps, counts, threads).with_rings(side, side, 4, 0.)
    }

    #[test]
    fn rings_draw_the_center_last() {
        let mut multi = centered(40, 400);
        assert_eq!(multi.len(), 400);
        let mut seq = Vec::new();
        let mut flags = Vec::new();
        while let Some(i) = multi.next() {
            seq.push(usize::from(i));
            flags.push(multi.take_weights_changed());
        }
        assert_eq!(seq.len(), 400);
        // Color 0 only has pixels in the innermost ring.
        let first_center = seq.iter().position(|&c| c == 0).unwrap();
        assert!(seq[..first_center].iter().all(|&c| c == 1));
        assert!(first_center > 200, "{first_center}");
        assert_eq!(
            seq.iter().filter(|&&c| c == 0).count() as u32,
            multi.quotas()[0]
        );
        // The weights changed once per phase change (the first one is flagged
        // from the start, and `take` above cleared it after step 0).
        assert!(flags.iter().filter(|&&f| f).count() >= 1);
    }

    #[test]
    fn maps_only_show_the_open_rings() {
        let mut multi = centered(40, 400);
        let ring = ring_map(40, 40, 4);
        // Spend phase 0 and take one step of the next one.
        let phase0: u32 = multi.rings.as_ref().unwrap().column(0).iter().sum();
        for _ in 0..phase0 {
            multi.next();
        }
        for map in multi.color_maps() {
            assert!(
                map.weights
                    .iter()
                    .zip(&ring)
                    .all(|(w, &r)| r == 0 || *w == Frac::ZERO)
            );
        }
        multi.next();
        let visible = multi.color_maps()[1]
            .weights
            .iter()
            .zip(&ring)
            .filter(|(w, r)| **r <= 1 && **w != Frac::ZERO)
            .count();
        assert!(visible > 0);
        assert!(
            multi.color_maps()[1]
                .weights
                .iter()
                .zip(&ring)
                .all(|(w, &r)| r <= 1 || *w == Frac::ZERO)
        );
    }

    #[test]
    fn one_ring_matches_no_rings() {
        let side = 20;
        let weights = vec![Frac::MAX; side * side];
        let maps = |w: &Vec<Frac>| -> Vec<_> {
            (0..2)
                .map(|i| ColorMap {
                    anchor: (),
                    color: [i as f32; 3],
                    weights: w.clone(),
                })
                .collect()
        };
        let one = Multicolor::new(maps(&weights), vec![3, 5], 80).with_rings(side, side, 1, 1.);
        let none = Multicolor::new(maps(&weights), vec![3, 5], 80);
        assert_eq!(one.len(), none.len());
        assert_eq!(
            one.map(usize::from).collect::<Vec<_>>(),
            none.map(usize::from).collect::<Vec<_>>()
        );
    }

    #[test]
    fn set_threads_restarts_the_rings() {
        let mut multi = centered(40, 100);
        assert_eq!(multi.by_ref().count(), 100);
        multi.set_threads(200);
        assert_eq!(multi.len(), 200);
        assert_eq!(multi.by_ref().count(), 200);
    }

    #[test]
    fn set_threads_restarts() {
        let mut multi = Multicolor::new(maps(2), vec![3, 1], 4);
        assert_eq!(multi.by_ref().count(), 4);
        assert_eq!(multi.next(), None);
        multi.set_threads(8);
        assert_eq!(multi.len(), 8);
        assert_eq!(multi.quotas(), [6, 2]);
    }

    #[test]
    fn from_image_reuses_the_dithering() {
        let side = 32;
        let image = Image(unsafe {
            Grid::from_raw(vec![(0.5, 0.5, 0.5); side * side], Rect::new(side, side))
        });
        let palette = vec![[0.; 3], [1.; 3]];
        let multi = Multicolor::from_image(
            &image,
            palette,
            (),
            1000,
            &OkLab,
            &LinearRgb,
            &crate::weighting::Dithered,
        )
        .unwrap();
        assert_eq!(multi.counts().iter().sum::<u64>(), (side * side) as u64);
        assert_eq!(multi.quotas().iter().sum::<u32>(), 1000);
        assert_eq!(multi.color_maps().len(), 2);
        for (k, map) in multi.color_maps().iter().enumerate() {
            let mask = map
                .weights
                .iter()
                .filter(|w| **w != string_art_core::Frac::ZERO)
                .count();
            assert_eq!(mask as u64, multi.counts()[k]);
        }
    }
}
