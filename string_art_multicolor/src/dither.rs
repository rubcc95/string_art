//! Error-diffusion dithering of an image over a palette, all colors at once.
//!
//! Every pixel is assigned to exactly one palette color. The pixels of each
//! color are counted while the image is being dithered, so there is no second
//! pass to get the totals, and the assignment is kept so the weight maps can be
//! derived from it without dithering again.
//!
//! The nearest color is chosen in a [`Selection`] space and the error is spread
//! in linear light (see [`crate::space`]). Floyd–Steinberg, serpentine.

use string_art_color::{Color, Image};

use crate::space::{Coords, Selection, srgb_of, srgb_to_linear};

pub const OUTSIDE: u8 = crate::rings::OUTSIDE;

/// Neighbours receiving the error, as `(dx, dy, weight)` when travelling to
/// the right. On reversed rows `dx` is mirrored.
const FLOYD_STEINBERG: [(i64, i64, f32); 4] = [
    (1, 0, 7. / 16.),
    (-1, 1, 3. / 16.),
    (0, 1, 5. / 16.),
    (1, 1, 1. / 16.),
];

/// Range of a channel, in linear light, once it receives error: one unit of
/// room on each side of `[0, 1]`.
///
/// The [`Selection`] may pick a color far from the pixel in linear light, and
/// the error has to leave `[0, 1]` to make up for it: cut there, the dithering
/// gets stuck on that color. With no limit at all, the error of the colors the
/// palette cannot reach piles up and spills as blotches elsewhere.
const ERROR_RANGE: ([f32; 3], [f32; 3]) = ([-1.; 3], [2.; 3]);

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("the palette is empty")]
    EmptyPalette,
    #[error("the palette has more than 256 colors")]
    PaletteTooLarge,
    /// Only for the threads of a [`Multicolor`](crate::Multicolor).
    #[error("the opacity of color {color} is not in (0, 1]")]
    InvalidOpacity { color: usize },
    /// Only for the threads of a [`Multicolor`](crate::Multicolor).
    #[error("the thickness of color {color} is not positive")]
    InvalidThickness { color: usize },
    /// Only for [`Multicolor::new_with_exec`](crate::Multicolor::new_with_exec).
    #[error("the preparation was cancelled")]
    Cancelled,
}

/// What a dithering leaves behind.
#[derive(Clone, Debug)]
pub struct DitherOutput {
    /// Pixels per palette color, counted while dithering. Sums to the pixels
    /// on the board (the whole area without rings).
    pub counts: Vec<u64>,
    /// Pixels per palette color in every ring, as `[color][ring]`. A single
    /// ring (equal to `counts`) without rings.
    pub ring_counts: Vec<Vec<u64>>,
    /// The assignment of every pixel, as a source of weight maps.
    pub ditherer: Ditherer,
}

/// The color assigned to every pixel by a dithering. It no longer depends on
/// the space the dithering used.
#[derive(Clone, Debug)]
pub struct Ditherer {
    width: usize,
    height: usize,
    colors: usize,
    indices: Vec<u8>,
}

impl Ditherer {
    pub fn width(&self) -> usize {
        self.width
    }

    pub fn height(&self) -> usize {
        self.height
    }

    /// Number of palette colors.
    pub fn colors(&self) -> usize {
        self.colors
    }

    /// Palette index per pixel, row-major.
    pub fn indices(&self) -> &[u8] {
        &self.indices
    }
}

/// Dithers `image` over `palette`, choosing colors in the `select` space.
pub fn dither<I, C, S>(image: &Image<I>, palette: &[C], select: &S) -> Result<DitherOutput, Error>
where
    I: Color,
    C: Color,
    S: Selection,
{
    dither_with_progress(image, palette, select, |_, _| {})
}

/// Rings for [`dither_in`]: the ring of every pixel, row-major, and how many
/// there are. Pixels in [`OUTSIDE`] are off the board.
#[derive(Clone, Copy, Debug)]
pub struct Rings<'a> {
    pub ring_of: &'a [u8],
    pub count: u8,
}

/// Same as [`dither`], calling `progress(row, rows)` before each row.
pub fn dither_with_progress<I, C, S>(
    image: &Image<I>,
    palette: &[C],
    select: &S,
    progress: impl FnMut(usize, usize),
) -> Result<DitherOutput, Error>
where
    I: Color,
    C: Color,
    S: Selection,
{
    dither_in(image, palette, select, None, progress)
}

/// Same as [`dither_with_progress`], counting by ring. Pixels off the board
/// are neither counted nor dithered (they keep index 0), and the error is not
/// spread into them: the board is all there is.
///
/// # Panics
/// If `rings` does not have one ring per pixel.
pub fn dither_in<I, C, S>(
    image: &Image<I>,
    palette: &[C],
    select: &S,
    rings: Option<Rings<'_>>,
    mut progress: impl FnMut(usize, usize),
) -> Result<DitherOutput, Error>
where
    I: Color,
    C: Color,
    S: Selection,
{
    dither_while(image, palette, select, rings, |row, rows| {
        progress(row, rows);
        true
    })
}

/// [`dither_in`] that ends with [`Error::Cancelled`] as soon as `go_on(row,
/// rows)`, called before each row, says no.
pub(crate) fn dither_while<I, C, S>(
    image: &Image<I>,
    palette: &[C],
    select: &S,
    rings: Option<Rings<'_>>,
    mut go_on: impl FnMut(usize, usize) -> bool,
) -> Result<DitherOutput, Error>
where
    I: Color,
    C: Color,
    S: Selection,
{
    if palette.is_empty() {
        return Err(Error::EmptyPalette);
    }
    if palette.len() > 256 {
        return Err(Error::PaletteTooLarge);
    }
    let (width, height) = (image.width, image.height);
    if let Some(rings) = rings {
        assert_eq!(rings.ring_of.len(), width * height, "one ring per pixel");
    }
    let ring_count = rings.map_or(1, |r| usize::from(r.count));
    let ring_at = |at: usize| rings.map_or(0, |r| r.ring_of[at]);
    let linear: Vec<Coords> = palette
        .iter()
        .map(|c| srgb_of(c).map(srgb_to_linear))
        .collect();
    let selected: Vec<Coords> = linear.iter().map(|&c| select.from_linear(c)).collect();
    let mut work: Vec<Coords> = image
        .buffer()
        .iter()
        .map(|c| srgb_of(c).map(srgb_to_linear))
        .collect();
    let mut indices = vec![0u8; width * height];
    let mut ring_counts = vec![vec![0u64; ring_count]; palette.len()];

    for y in 0..height {
        if !go_on(y, height) {
            return Err(Error::Cancelled);
        }
        let reverse = y % 2 == 1;
        for step in 0..width {
            let x = if reverse { width - 1 - step } else { step };
            let at = y * width + x;
            let ring = ring_at(at);
            if ring == OUTSIDE {
                continue;
            }
            let value = work[at];

            let target = select.from_linear(value);
            let mut best = 0;
            let mut best_distance = f32::INFINITY;
            for (index, color) in selected.iter().enumerate() {
                let distance = select.distance_squared(*color, target);
                if distance < best_distance {
                    best_distance = distance;
                    best = index;
                }
            }
            indices[at] = best as u8;
            ring_counts[best][usize::from(ring)] += 1;

            let error = value - linear[best];
            for (dx, dy, weight) in FLOYD_STEINBERG {
                let dx = if reverse { -dx } else { dx };
                let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                if nx < 0 || ny < 0 || nx >= width as i64 || ny >= height as i64 {
                    continue;
                }
                let next = ny as usize * width + nx as usize;
                if ring_at(next) == OUTSIDE {
                    continue;
                }
                let neighbour = &mut work[next];
                *neighbour = (*neighbour + error * weight).clamp(ERROR_RANGE.0, ERROR_RANGE.1);
            }
        }
    }
    go_on(height, height);
    Ok(DitherOutput {
        counts: ring_counts.iter().map(|row| row.iter().sum()).collect(),
        ring_counts,
        ditherer: Ditherer {
            width,
            height,
            colors: palette.len(),
            indices,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::space::{OkLab, Srgb};
    use string_art_geometry::Rect;
    use string_art_grid::Grid;

    fn flat(value: f32, side: usize) -> Image {
        Image(unsafe {
            Grid::from_raw(
                vec![(value, value, value); side * side].into_boxed_slice(),
                Rect::new(side, side),
            )
        })
    }

    const BW: [[f32; 3]; 2] = [[0.; 3], [1.; 3]];

    fn white_ratio<S: Selection>(select: S, value: f32) -> f64 {
        let out = dither(&flat(value, 128), &BW, &select).unwrap();
        assert_eq!(out.counts.iter().sum::<u64>(), 128 * 128);
        out.counts[1] as f64 / (128. * 128.)
    }

    #[test]
    fn the_light_is_preserved_wherever_the_colors_are_selected() {
        // sRGB 128 is ~21 % of the light of white.
        let value = 128. / 255.;
        for ratio in [white_ratio(Srgb, value), white_ratio(OkLab, value)] {
            assert!((ratio - 0.216).abs() < 0.02, "{ratio}");
        }
    }

    /// In OkLab the nearest color to a mid gray is the orange. The error must
    /// be able to grow until black and white make up for it.
    #[test]
    fn gray_does_not_get_stuck_on_a_vivid_color() {
        let palette = [[1., 0., 0.], [1., 140. / 255., 0.], [1.; 3], [0.; 3]];
        let image = flat(0.5, 128);
        for counts in [
            dither(&image, &palette, &Srgb).unwrap().counts,
            dither(&image, &palette, &OkLab).unwrap().counts,
        ] {
            let vivid = (counts[0] + counts[1]) as f64 / (128. * 128.);
            assert!(vivid < 0.03, "{counts:?}");
        }
    }

    #[test]
    fn indices_match_counts_and_weights() {
        let out = dither(&flat(0.3, 33), &BW, &Srgb).unwrap();
        let mut counted = [0u64; 2];
        for &i in out.ditherer.indices() {
            counted[usize::from(i)] += 1;
        }
        assert_eq!(counted.as_slice(), out.counts.as_slice());
    }

    #[test]
    fn rings_count_only_the_board() {
        let side = 32;
        // Left half off the board; the right half split in two rings.
        let ring_of: Vec<u8> = (0..side * side)
            .map(|i| match i % side {
                x if x < side / 2 => OUTSIDE,
                x if x < 3 * side / 4 => 0,
                _ => 1,
            })
            .collect();
        let rings = Rings {
            ring_of: &ring_of,
            count: 2,
        };
        let out = dither_in(&flat(0.3, side), &BW, &Srgb, Some(rings), |_, _| {}).unwrap();
        let area = (side * side / 2) as u64;
        assert_eq!(out.counts.iter().sum::<u64>(), area);
        for ring in 0..2 {
            let in_ring: u64 = out.ring_counts.iter().map(|row| row[ring]).sum();
            assert_eq!(in_ring, area / 2);
        }
        for (color, row) in out.ring_counts.iter().enumerate() {
            assert_eq!(row.iter().sum::<u64>(), out.counts[color]);
        }
        // The board keeps the mean light.
        let white = out.counts[1] as f64 / area as f64;
        assert!((white - 0.073).abs() < 0.02, "{white}");
    }

    #[test]
    fn palette_errors() {
        let image = flat(0.5, 4);
        let run = |palette: &[[f32; 3]]| dither(&image, palette, &Srgb).unwrap_err();
        assert_eq!(run(&[]), Error::EmptyPalette);
        assert_eq!(run(&[[0.; 3]; 257]), Error::PaletteTooLarge);
    }

    #[test]
    fn uncovered_palette_stays_bounded() {
        // Pure blue against a black/white/red palette: must not blow up.
        let side = 64;
        let image = Image(unsafe {
            Grid::from_raw(
                vec![(0., 0., 1.); side * side].into_boxed_slice(),
                Rect::new(side, side),
            )
        });
        let palette = [[0.; 3], [1.; 3], [1., 0., 0.]];
        let out = dither(&image, &palette, &OkLab).unwrap();
        assert_eq!(out.counts.iter().sum::<u64>(), (side * side) as u64);
    }
}
