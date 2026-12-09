//! Error-diffusion dithering of an image over a palette, all colors at once.
//!
//! Every pixel is assigned to exactly one palette color. The pixels of each
//! color are counted while the image is being dithered, so there is no second
//! pass to get the totals, and the assignment is kept so the weight maps can be
//! derived from it without dithering again.
//!
//! Selection and diffusion happen in two independent spaces (see
//! [`crate::space`]). Floyd–Steinberg, serpentine.

use string_art_color::{Color, Image};

use crate::space::{Channel, Coords, Diffusion, Selection, srgb_of, srgb_to_linear};

/// Neighbours receiving the error, as `(dx, dy, weight)` when travelling to
/// the right. On reversed rows `dx` is mirrored.
const FLOYD_STEINBERG: [(i64, i64, f32); 4] = [
    (1, 0, 7. / 16.),
    (-1, 1, 3. / 16.),
    (0, 1, 5. / 16.),
    (1, 1, 1. / 16.),
];

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum Error {
    #[error("the palette is empty")]
    EmptyPalette,
    #[error("the palette has more than 256 colors")]
    PaletteTooLarge,
}

/// What a dithering leaves behind.
#[derive(Clone, Debug)]
pub struct DitherOutput {
    /// Pixels per palette color, counted while dithering. Sums to the area.
    pub counts: Vec<u64>,
    /// The assignment of every pixel, as a source of weight maps.
    pub ditherer: Ditherer,
}

/// The color assigned to every pixel by a dithering. It no longer depends on
/// the spaces the dithering used.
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

/// Dithers `image` over `palette` (sRGB, `[0, 1]` per channel), choosing colors
/// in the `select` space and spreading the error in the `diffuse` space.
pub fn dither<I, C, S, D>(
    image: &Image<I>,
    palette: &[C],
    select: &S,
    diffuse: &D,
) -> Result<DitherOutput, Error>
where
    I: Color<Unit: Channel>,
    C: Color<Unit: Channel>,
    S: Selection,
    D: Diffusion,
{
    dither_with_progress(image, palette, select, diffuse, |_, _| {})
}

/// Same as [`dither`], calling `progress(row, rows)` before each row.
pub fn dither_with_progress<I, C, S, D>(
    image: &Image<I>,
    palette: &[C],
    select: &S,
    diffuse: &D,
    mut progress: impl FnMut(usize, usize),
) -> Result<DitherOutput, Error>
where
    I: Color<Unit: Channel>,
    C: Color<Unit: Channel>,
    S: Selection,
    D: Diffusion,
{
    if palette.is_empty() {
        return Err(Error::EmptyPalette);
    }
    if palette.len() > 256 {
        return Err(Error::PaletteTooLarge);
    }
    let (width, height) = (image.width, image.height);
    let diffused: Vec<Coords> = palette
        .iter()
        .map(|c| diffuse.from_srgb(srgb_of(c)))
        .collect();
    let selected: Vec<Coords> = palette
        .iter()
        .map(|c| select.from_linear(srgb_of(c).map(srgb_to_linear)))
        .collect();
    let mut work: Vec<Coords> = image
        .buffer()
        .iter()
        .map(|c| diffuse.from_srgb(srgb_of(c)))
        .collect();
    let mut indices = vec![0u8; width * height];
    let mut counts = vec![0u64; palette.len()];

    for y in 0..height {
        progress(y, height);
        let reverse = y % 2 == 1;
        for step in 0..width {
            let x = if reverse { width - 1 - step } else { step };
            let at = y * width + x;
            let value = work[at];

            let target = select.from_linear(diffuse.to_linear(value));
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
            counts[best] += 1;

            let error = value - diffused[best];
            for (dx, dy, weight) in FLOYD_STEINBERG {
                let dx = if reverse { -dx } else { dx };
                let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                if nx < 0 || ny < 0 || nx >= width as i64 || ny >= height as i64 {
                    continue;
                }
                let neighbour = &mut work[ny as usize * width + nx as usize];
                *neighbour = diffuse.clamp(*neighbour + error * weight);
            }
        }
    }
    progress(height, height);
    Ok(DitherOutput {
        counts,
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
    use crate::space::{LinearRgb, OkLab, Srgb};
    use string_art_geometry::Rect;
    use string_art_grid::Grid;

    fn flat(value: f32, side: usize) -> Image {
        Image(unsafe {
            Grid::from_raw(
                vec![(value, value, value); side * side],
                Rect::new(side, side),
            )
        })
    }

    const BW: [[f32; 3]; 2] = [[0.; 3], [1.; 3]];

    fn white_ratio<S: Selection, D: Diffusion>(select: S, diffuse: D, value: f32) -> f64 {
        let out = dither(&flat(value, 128), &BW, &select, &diffuse).unwrap();
        assert_eq!(out.counts.iter().sum::<u64>(), 128 * 128);
        out.counts[1] as f64 / (128. * 128.)
    }

    #[test]
    fn mid_gray_depends_on_the_diffusion_space() {
        // sRGB 128 is ~21 % of the light of white.
        let value = 128. / 255.;
        assert!((white_ratio(Srgb, Srgb, value) - 0.502).abs() < 0.02);
        assert!((white_ratio(LinearRgb, LinearRgb, value) - 0.216).abs() < 0.02);
        // The diffusion space decides what is preserved: selecting elsewhere
        // only moves it a few points (the decision threshold is not the mean,
        // so the clamp discards some error).
        assert!((white_ratio(OkLab, LinearRgb, value) - 0.216).abs() < 0.05);
        assert!((white_ratio(Srgb, LinearRgb, value) - 0.216).abs() < 0.05);
        // Diffusing in OkLab preserves perceptual lightness instead.
        assert!(white_ratio(LinearRgb, OkLab, value) > 0.45);
    }

    #[test]
    fn indices_match_counts_and_weights() {
        let out = dither(&flat(0.3, 33), &BW, &LinearRgb, &LinearRgb).unwrap();
        let mut counted = [0u64; 2];
        for &i in out.ditherer.indices() {
            counted[usize::from(i)] += 1;
        }
        assert_eq!(counted.as_slice(), out.counts.as_slice());
    }

    #[test]
    fn palette_errors() {
        let image = flat(0.5, 4);
        let run = |palette: &[[f32; 3]]| dither(&image, palette, &Srgb, &Srgb).unwrap_err();
        assert_eq!(run(&[]), Error::EmptyPalette);
        assert_eq!(run(&[[0.; 3]; 257]), Error::PaletteTooLarge);
    }

    #[test]
    fn uncovered_palette_stays_bounded() {
        // Pure blue against a black/white/red palette: must not blow up.
        let side = 64;
        let image = Image(unsafe {
            Grid::from_raw(vec![(0., 0., 1.); side * side], Rect::new(side, side))
        });
        let palette = [[0.; 3], [1.; 3], [1., 0., 0.]];
        let out = dither(&image, &palette, &OkLab, &LinearRgb).unwrap();
        assert_eq!(out.counts.iter().sum::<u64>(), (side * side) as u64);
    }
}
