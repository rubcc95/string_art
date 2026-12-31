//! How the weight map of every color is formed.
//!
//! The dithering always runs once, since its counts give the threads of each
//! color. A [`Weighting`] decides what the maps hold: the assignment of the
//! dithering ([`Dithered`]), a continuous closeness to every color ([`Soft`]),
//! or a blend of two ([`Mix`]).

use std::ops::Range;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, PoisonError};

use string_art_color::{Color, Image};
use string_art_core::{Executor, Frac, Work};
use string_art_serial::SerialExec;

use crate::dither::Ditherer;
use crate::space::{Coords, Selection, srgb_of, srgb_to_linear};

/// Most colors a palette can hold (the dithering stores indices as `u8`).
const MAX_COLORS: usize = 256;

/// Pixels of each position of a [`WeightWork`].
const PIXELS_PER_PIECE: usize = 1 << 14;

/// What is known about a pixel when the maps are formed. Nothing is read until
/// it is asked for, so a strategy only pays for what it uses.
pub struct Pixel<'a, I> {
    image: &'a Image<I>,
    ditherer: &'a Ditherer,
    index: usize,
}

impl<I> Clone for Pixel<'_, I> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<I> Copy for Pixel<'_, I> {}

impl<I> Pixel<'_, I> {
    /// Row-major index.
    #[inline]
    pub fn index(&self) -> usize {
        self.index
    }

    /// Palette color the dithering gave it.
    #[inline]
    pub fn assigned(&self) -> usize {
        usize::from(self.ditherer.indices()[self.index])
    }

    /// Original color, as sRGB in `[0, 1]`.
    #[inline]
    pub fn srgb(&self) -> Coords
    where
        I: Color,
    {
        srgb_of(&self.image.buffer()[self.index])
    }
}

pub trait Weighting {
    /// Computed once, before visiting the pixels.
    type Prepared;

    /// `palette` is in sRGB, `[0, 1]` per channel.
    fn prepare(&self, palette: &[Coords]) -> Self::Prepared;

    /// Writes every element of `out`, one weight per color. They add up to at
    /// most one.
    fn weights<I: Color>(&self, prepared: &Self::Prepared, pixel: Pixel<'_, I>, out: &mut [Frac]);
}

/// The assignment of the dithering: full weight on the color it chose, zero on
/// the rest.
///
/// `Frac` cannot represent 1, so the chosen color gets `Frac::MAX`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Dithered;

impl Weighting for Dithered {
    type Prepared = ();

    fn prepare(&self, _: &[Coords]) {}

    #[inline]
    fn weights<I: Color>(&self, _: &(), pixel: Pixel<'_, I>, out: &mut [Frac]) {
        out.fill(Frac::ZERO);
        out[pixel.assigned()] = Frac::MAX;
    }
}

/// Continuous closeness to every color, in the space `S`:
/// `w_k ∝ exp(-d_k² / tau²)`, normalized to add up to one.
///
/// `tau` sets the softness: towards zero it becomes the nearest color alone,
/// with no dithering; large, all the colors weigh alike. With [`OkLab`] it is
/// the "Lab" weighting.
///
/// [`OkLab`]: crate::space::OkLab
#[derive(Clone, Copy, Debug)]
pub struct Soft<S> {
    pub space: S,
    pub tau: f32,
}

impl<S> Soft<S> {
    pub fn new(space: S, tau: f32) -> Self {
        Self { space, tau }
    }
}

impl Soft<crate::space::OkLab> {
    pub fn lab(tau: f32) -> Self {
        Self::new(crate::space::OkLab, tau)
    }
}

impl<S: Selection> Weighting for Soft<S> {
    /// The palette in the space `S`.
    type Prepared = Vec<Coords>;

    fn prepare(&self, palette: &[Coords]) -> Vec<Coords> {
        palette
            .iter()
            .map(|&c| self.space.from_linear(c.map(srgb_to_linear)))
            .collect()
    }

    fn weights<I: Color>(&self, palette: &Vec<Coords>, pixel: Pixel<'_, I>, out: &mut [Frac]) {
        let target = self.space.from_linear(pixel.srgb().map(srgb_to_linear));
        let mut distances = [0f32; MAX_COLORS];
        let distances = &mut distances[..palette.len()];
        let mut nearest = 0;
        let mut min = f32::INFINITY;
        for (k, (d, &color)) in distances.iter_mut().zip(palette).enumerate() {
            *d = self.space.distance_squared(color, target);
            if *d < min {
                min = *d;
                nearest = k;
            }
        }
        if self.tau <= 0. {
            out.fill(Frac::ZERO);
            out[nearest] = Frac::MAX;
            return;
        }
        let scale = 1. / (self.tau * self.tau);
        // The nearest color has weight exp(0) = 1, so the sum is at least 1.
        let mut sum = 0.;
        for d in distances.iter_mut() {
            *d = (-(*d - min) * scale).exp();
            sum += *d;
        }
        for (weight, &e) in out.iter_mut().zip(distances.iter()) {
            *weight = Frac::saturating_from_num(e / sum);
        }
    }
}

/// `alpha · a + (1 − alpha) · b`. Both add up to at most one, so the blend does
/// too.
#[derive(Clone, Copy, Debug)]
pub struct Mix<A, B> {
    pub a: A,
    pub b: B,
    pub alpha: Frac,
}

impl<A, B> Mix<A, B> {
    pub fn new(a: A, b: B, alpha: Frac) -> Self {
        Self { a, b, alpha }
    }
}

impl<A: Weighting, B: Weighting> Weighting for Mix<A, B> {
    type Prepared = (A::Prepared, B::Prepared);

    fn prepare(&self, palette: &[Coords]) -> Self::Prepared {
        (self.a.prepare(palette), self.b.prepare(palette))
    }

    fn weights<I: Color>(
        &self,
        (prepared_a, prepared_b): &Self::Prepared,
        pixel: Pixel<'_, I>,
        out: &mut [Frac],
    ) {
        self.a.weights(prepared_a, pixel, out);
        let mut other = [Frac::ZERO; MAX_COLORS];
        let other = &mut other[..out.len()];
        self.b.weights(prepared_b, pixel, other);
        let beta = Frac::MAX - self.alpha;
        for (weight, &b) in out.iter_mut().zip(other.iter()) {
            *weight = (*weight * self.alpha).saturating_add(b * beta);
        }
    }
}

/// The work of [`weight_maps_with_exec`]: writes the weights of the pixels, a
/// piece of every map per position.
pub struct WeightWork<'a, I, W: Weighting> {
    image: &'a Image<I>,
    ditherer: &'a Ditherer,
    weighting: &'a W,
    prepared: &'a W::Prepared,
    cancel: &'a AtomicBool,
    /// The same pixels of every map. Each one is only filled by its position:
    /// the locks are never contended.
    pieces: Vec<Mutex<Vec<&'a mut [Frac]>>>,
}

impl<I: Color, W: Weighting> Work for WeightWork<'_, I, W> {
    type Output = ();

    fn run(&self, range: Range<usize>) {
        for index in range {
            if self.cancel.load(Ordering::Relaxed) {
                return;
            }
            let mut maps = self.pieces[index]
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let len = maps.first().map_or(0, |map| map.len());
            let mut buffer = vec![Frac::ZERO; maps.len()];
            for offset in 0..len {
                let pixel = Pixel {
                    image: self.image,
                    ditherer: self.ditherer,
                    index: index * PIXELS_PER_PIECE + offset,
                };
                self.weighting.weights(self.prepared, pixel, &mut buffer);
                for (map, &weight) in maps.iter_mut().zip(&buffer) {
                    map[offset] = weight;
                }
            }
        }
    }

    fn merge(&self, (): (), (): ()) {}
}

/// One weight map per palette color, row-major, formed in a single pass over
/// the pixels.
pub fn weight_maps<I, C, W>(
    image: &Image<I>,
    palette: &[C],
    ditherer: &Ditherer,
    weighting: &W,
) -> Vec<Vec<Frac>>
where
    I: Color,
    C: Color,
    W: Weighting,
{
    let never = AtomicBool::new(false);
    weight_maps_with_exec(&SerialExec, &never, image, palette, ditherer, weighting)
        .expect("never cancelled")
}

/// Same as [`weight_maps`], on `exec`. `None` if `cancel` was raised. The maps
/// are the same.
///
/// If `exec` stops working after a panic, the maps are incomplete and must be
/// discarded.
pub fn weight_maps_with_exec<I, C, W>(
    exec: &impl for<'a> Executor<WeightWork<'a, I, W>>,
    cancel: &AtomicBool,
    image: &Image<I>,
    palette: &[C],
    ditherer: &Ditherer,
    weighting: &W,
) -> Option<Vec<Vec<Frac>>>
where
    I: Color,
    C: Color,
    W: Weighting,
{
    assert!(palette.len() <= MAX_COLORS, "at most {MAX_COLORS} colors");
    let area = image.buffer().len();
    let colors: Vec<Coords> = palette.iter().map(srgb_of).collect();
    let prepared = weighting.prepare(&colors);
    let mut maps = vec![vec![Frac::ZERO; area]; palette.len()];

    let mut pieces: Vec<Vec<&mut [Frac]>> = (0..area.div_ceil(PIXELS_PER_PIECE))
        .map(|_| Vec::with_capacity(palette.len()))
        .collect();
    for map in &mut maps {
        for (piece, part) in pieces.iter_mut().zip(map.chunks_mut(PIXELS_PER_PIECE)) {
            piece.push(part);
        }
    }
    let work = WeightWork {
        image,
        ditherer,
        weighting,
        prepared: &prepared,
        cancel,
        pieces: pieces.into_iter().map(Mutex::new).collect(),
    };
    exec.execute(work.pieces.len(), work);
    (!cancel.load(Ordering::Relaxed)).then_some(maps)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dither::dither;
    use crate::space::OkLab;
    use string_art_geometry::Rect;
    use string_art_grid::Grid;

    const SIDE: usize = 48;

    /// A gradient with some variation in every channel.
    fn image() -> Image {
        let pixels = (0..SIDE * SIDE)
            .map(|i| {
                let (x, y) = (
                    (i % SIDE) as f32 / SIDE as f32,
                    (i / SIDE) as f32 / SIDE as f32,
                );
                (x, y, (x * y).sqrt())
            })
            .collect();
        Image(unsafe { Grid::from_raw(pixels, Rect::new(SIDE, SIDE)) })
    }

    const PALETTE: [[f32; 3]; 4] = [[0.; 3], [1.; 3], [1., 0., 0.], [1., 1., 0.]];

    fn ditherer(image: &Image) -> Ditherer {
        dither(image, &PALETTE, &OkLab).unwrap().ditherer
    }

    #[test]
    fn dithered_is_the_one_hot_of_the_assignment() {
        let image = image();
        let ditherer = ditherer(&image);
        let maps = weight_maps(&image, &PALETTE, &ditherer, &Dithered);
        assert_eq!(maps.len(), PALETTE.len());
        for (k, map) in maps.iter().enumerate() {
            let reference: Vec<Frac> = ditherer
                .indices()
                .iter()
                .map(|&i| {
                    if usize::from(i) == k {
                        Frac::MAX
                    } else {
                        Frac::ZERO
                    }
                })
                .collect();
            assert_eq!(*map, reference);
        }
    }

    fn sums(maps: &[Vec<Frac>]) -> Vec<f64> {
        (0..maps[0].len())
            .map(|p| maps.iter().map(|m| m[p].to_num::<f64>()).sum())
            .collect()
    }

    #[test]
    fn soft_adds_up_to_one_per_pixel() {
        let image = image();
        let ditherer = ditherer(&image);
        let maps = weight_maps(&image, &PALETTE, &ditherer, &Soft::lab(0.1));
        for sum in sums(&maps) {
            assert!((sum - 1.).abs() < 1e-6, "{sum}");
        }
    }

    #[test]
    fn soft_without_tau_is_the_nearest_color() {
        let image = image();
        let ditherer = ditherer(&image);
        let hard = weight_maps(&image, &PALETTE, &ditherer, &Soft::lab(0.));
        let soft = weight_maps(&image, &PALETTE, &ditherer, &Soft::lab(1e-3));
        for p in 0..hard[0].len() {
            let chosen = (0..PALETTE.len())
                .find(|&k| hard[k][p] == Frac::MAX)
                .unwrap();
            // A near tie may split the soft weight, but never against it.
            assert!(soft.iter().all(|m| m[p] <= soft[chosen][p]));
        }
        for sum in sums(&hard) {
            assert!((sum - 1.).abs() < 1e-6);
        }
    }

    /// Keeping an 8-bit image as it is or scaling it to floats beforehand is
    /// the same.
    #[test]
    fn eight_bit_images_match_their_floats() {
        let source = image::RgbImage::from_fn(SIDE as u32, SIDE as u32, |x, y| {
            image::Rgb([(x * 5) as u8, (y * 5) as u8, (x * y) as u8])
        });
        let floats = source
            .pixels()
            .map(|p| p.0.map(|v| f32::from(v) / 255.))
            .collect();
        let floats = Image(unsafe { Grid::from_raw(floats, Rect::new(SIDE, SIDE)) });
        let bytes = Image::from(source);

        let (a, b) = (
            dither(&bytes, &PALETTE, &OkLab).unwrap(),
            dither(&floats, &PALETTE, &OkLab).unwrap(),
        );
        assert_eq!(a.counts, b.counts);
        assert_eq!(a.ditherer.indices(), b.ditherer.indices());
        assert_eq!(
            weight_maps(&bytes, &PALETTE, &a.ditherer, &Dithered),
            weight_maps(&floats, &PALETTE, &b.ditherer, &Dithered),
        );
        assert_eq!(
            weight_maps(&bytes, &PALETTE, &a.ditherer, &Soft::lab(0.1)),
            weight_maps(&floats, &PALETTE, &b.ditherer, &Soft::lab(0.1)),
        );
    }

    #[test]
    fn mix_reaches_both_ends() {
        let image = image();
        let ditherer = ditherer(&image);
        let a = weight_maps(&image, &PALETTE, &ditherer, &Dithered);
        let b = weight_maps(&image, &PALETTE, &ditherer, &Soft::lab(0.1));
        let near = |x: &[Vec<Frac>], y: &[Vec<Frac>]| {
            x.iter().zip(y).all(|(x, y)| {
                x.iter()
                    .zip(y)
                    .all(|(x, y)| (x.to_num::<f64>() - y.to_num::<f64>()).abs() < 1e-6)
            })
        };
        let only_a = weight_maps(
            &image,
            &PALETTE,
            &ditherer,
            &Mix::new(Dithered, Soft::lab(0.1), Frac::MAX),
        );
        let only_b = weight_maps(
            &image,
            &PALETTE,
            &ditherer,
            &Mix::new(Dithered, Soft::lab(0.1), Frac::ZERO),
        );
        assert!(near(&only_a, &a));
        assert!(near(&only_b, &b));
        let half = weight_maps(
            &image,
            &PALETTE,
            &ditherer,
            &Mix::new(Dithered, Soft::lab(0.1), Frac::from_num(0.5)),
        );
        for sum in sums(&half) {
            assert!((sum - 1.).abs() < 1e-5, "{sum}");
        }
    }

    #[test]
    fn an_executor_forms_the_same_maps() {
        let side = 300;
        let pixels = (0..side * side)
            .map(|i| {
                (
                    (i % 251) as f32 / 250.,
                    (i % 83) as f32 / 82.,
                    (i % 7) as f32 / 6.,
                )
            })
            .collect();
        let image = Image(unsafe { Grid::from_raw(pixels, Rect::new(side, side)) });
        let ditherer = ditherer(&image);
        let blend = Mix::new(Soft::lab(0.1), Dithered, Frac::from_num(0.5));
        let exec = string_art_rayon::RayonExec::new(4);
        let maps = |cancel| {
            let cancel = AtomicBool::new(cancel);
            weight_maps_with_exec(&exec, &cancel, &image, &PALETTE, &ditherer, &blend)
        };
        assert!(maps(false).unwrap() == weight_maps(&image, &PALETTE, &ditherer, &blend));
        assert!(maps(true).is_none());
    }
}
