//! Choosing which colors of a collection to use for an image.
//!
//! The user owns many threads; painting with all of them is rarely a good idea
//! (no magenta in a tiger over black when orange, red, white and black are in
//! the box). The choice is made by simulation: a subset of the collection is
//! scored by dithering the image over it (the same dithering the pipeline
//! runs) and comparing the result with the image,
//!
//! ```text
//! E(S) = ‖ blur(D) − blur(I) ‖²  +  noise · ‖ D − I ‖²
//! ```
//!
//! * The blurred term is the fidelity seen from a distance, where threads mix
//!   optically. Alone, it would accept any mix (red and cyan for a gray).
//! * The plain term penalizes those mixes: pixels must be close to a color
//!   that is really in the subset.
//!
//! Both are measured in the [`Selection`] space, the blur in linear light.
//!
//! The search is greedy (add the color that lowers `E` the most, stop when the
//! gain is below [`SelectOptions::min_gain`]) followed by one-for-one swaps,
//! and finally a pruning of the colors that end up with too few pixels.

use string_art_color::{Color, Image};
use string_art_core::geometry::Rect;
use string_art_grid::Grid;

use crate::dither::{self, dither};
use crate::space::{
    Channel, Coords, Diffusion, Selection, linear_to_srgb, srgb_of, srgb_to_linear,
};

/// Tuning of [`select_palette`].
#[derive(Clone, Debug)]
pub struct SelectOptions {
    /// Most colors to pick, not counting the background.
    pub max_colors: usize,
    /// A color is only added when it lowers the error by at least this
    /// fraction of the initial error (`0.02` is 2 %). This is what decides how
    /// many colors an image needs.
    pub min_gain: f64,
    /// Weight of the per-pixel error against the blurred one. `0` accepts any
    /// mix that looks right from afar (orange as red plus white); large values
    /// behave as nearest color. Around `3` a mix is only accepted when no
    /// color of the collection is close.
    pub noise: f64,
    /// Standard deviation of the blur, in pixels of the working image
    /// (`max_side` on its longest side). `0` disables the blur.
    pub blur: f32,
    /// The image is reduced to at most this many pixels on its longest side
    /// before searching.
    pub max_side: usize,
    /// Colors that get a smaller share of the pixels than this are dropped.
    pub min_share: f64,
    /// Indices of candidates that must be in the result.
    pub required: Vec<usize>,
}

impl Default for SelectOptions {
    fn default() -> Self {
        Self {
            max_colors: 6,
            min_gain: 0.02,
            noise: 3.,
            blur: 1.5,
            max_side: 96,
            min_share: 0.02,
            required: Vec::new(),
        }
    }
}

/// The color a translucent thread shows over the board: `alpha · thread +
/// (1 − alpha) · background`, mixed in linear light. All in sRGB `[0, 1]`.
///
/// Meant to turn the collection into the opaque candidates of
/// [`select_palette`].
pub fn effective_color<C, B>(thread: &C, alpha: f32, background: &B) -> [f32; 3]
where
    C: Color<Unit: Channel>,
    B: Color<Unit: Channel>,
{
    let alpha = alpha.clamp(0., 1.);
    let (t, b) = (srgb_of(thread), srgb_of(background));
    let mix = |t: f32, b: f32| {
        linear_to_srgb(alpha * srgb_to_linear(t) + (1. - alpha) * srgb_to_linear(b))
    };
    [
        mix(t.0[0], b.0[0]),
        mix(t.0[1], b.0[1]),
        mix(t.0[2], b.0[2]),
    ]
}

/// Picks, among `candidates` (sRGB, `[0, 1]`), the colors to paint `image`
/// with, and returns their indices, in the order they were chosen (the first
/// ones are the most important).
///
/// `background` is the color of the board: it is always available, costs no
/// threads, and is not part of the result. Without it, at least one color is
/// always picked.
///
/// `select` and `diffuse` are the spaces of the dithering that will paint the
/// image, so the simulation agrees with the pipeline.
///
/// # Panics
/// If an index of `options.required` is not a candidate.
pub fn select_palette<I, C, S, D>(
    image: &Image<I>,
    candidates: &[C],
    background: Option<&C>,
    select: &S,
    diffuse: &D,
    options: &SelectOptions,
) -> Result<Vec<usize>, dither::Error>
where
    I: Color<Unit: Channel>,
    C: Color<Unit: Channel>,
    S: Selection,
    D: Diffusion,
{
    for &index in &options.required {
        assert!(
            index < candidates.len(),
            "required color {index} does not exist"
        );
    }
    if candidates.len() + usize::from(background.is_some()) > 256 {
        return Err(dither::Error::PaletteTooLarge);
    }
    if candidates.is_empty() {
        return Ok(Vec::new());
    }

    let search = Search::new(image, candidates, background, select, diffuse, options);

    let mut chosen: Vec<usize> = Vec::new();
    for &index in &options.required {
        if !chosen.contains(&index) {
            chosen.push(index);
        }
    }

    // Greedy growth.
    let mut error = if search.background || !chosen.is_empty() {
        search.eval(&chosen)?.error
    } else {
        f64::INFINITY
    };
    let mut reference = error;
    while chosen.len() < options.max_colors.max(options.required.len())
        && chosen.len() < candidates.len()
        && !(error <= 0.)
    {
        let Some((index, best)) = search.best_addition(&chosen)? else {
            break;
        };
        if error.is_finite() {
            if (error - best) / reference < options.min_gain {
                break;
            }
        } else {
            reference = best;
        }
        chosen.push(index);
        error = best;
    }

    // One-for-one swaps.
    for _ in 0..10 {
        let mut improved = false;
        for position in 0..chosen.len() {
            if options.required.contains(&chosen[position]) {
                continue;
            }
            let kept = chosen.remove(position);
            let mut best = (kept, error);
            let others: Vec<usize> = (0..candidates.len())
                .filter(|c| !chosen.contains(c))
                .collect();
            for candidate in others {
                chosen.insert(position, candidate);
                let e = search.eval(&chosen)?.error;
                chosen.remove(position);
                if e < best.1 * (1. - 1e-9) {
                    best = (candidate, e);
                }
            }
            chosen.insert(position, best.0);
            if best.0 != kept {
                error = best.1;
                improved = true;
            }
        }
        if !improved {
            break;
        }
    }

    // Colors that hardly show up are not worth a spool.
    while !chosen.is_empty() {
        let eval = search.eval(&chosen)?;
        let total: u64 = eval.counts.iter().sum();
        let offset = usize::from(search.background);
        let smallest = chosen
            .iter()
            .enumerate()
            .filter(|(_, c)| !options.required.contains(c))
            .map(|(position, _)| (position, eval.counts[offset + position]))
            .min_by_key(|&(_, count)| count);
        match smallest {
            Some((position, count)) if (count as f64) < options.min_share * total as f64 => {
                chosen.remove(position);
            }
            _ => break,
        }
    }
    Ok(chosen)
}

/// What one simulation tells.
struct Eval {
    error: f64,
    /// Pixels per palette color: the background first, if there is one.
    counts: Vec<u64>,
}

/// The reduced image and everything about it that does not depend on the subset.
struct Search<'a, S, D> {
    image: Image<(f32, f32, f32)>,
    width: usize,
    height: usize,
    /// sRGB of the candidates.
    candidates: Vec<[f32; 3]>,
    /// sRGB of the background, if any (always first in the palette).
    background_color: Option<[f32; 3]>,
    background: bool,
    /// Image in the selection space, and its blurred version.
    target: Vec<Coords>,
    target_blur: Vec<Coords>,
    kernel: Vec<f32>,
    noise: f64,
    select: &'a S,
    diffuse: &'a D,
}

impl<'a, S: Selection, D: Diffusion> Search<'a, S, D> {
    fn new<I, C>(
        image: &Image<I>,
        candidates: &[C],
        background: Option<&C>,
        select: &'a S,
        diffuse: &'a D,
        options: &SelectOptions,
    ) -> Self
    where
        I: Color<Unit: Channel>,
        C: Color<Unit: Channel>,
    {
        let (width, height, linear) = reduce(image, options.max_side.max(1));
        let kernel = gaussian(options.blur);
        let blurred = blur(&linear, width, height, &kernel);
        let to_select =
            |v: &[Coords]| -> Vec<Coords> { v.iter().map(|&c| select.from_linear(c)).collect() };
        let pixels = linear
            .iter()
            .map(|c| {
                let [r, g, b] = c.0.map(linear_to_srgb);
                (r, g, b)
            })
            .collect();
        // SAFETY: `pixels` has exactly `width · height` elements, row-major.
        let image = Image(unsafe { Grid::from_raw(pixels, Rect::new(height, width)) });
        let srgb = |c: &C| srgb_of(c).0;
        Self {
            image,
            width,
            height,
            candidates: candidates.iter().map(srgb).collect(),
            background_color: background.map(srgb),
            background: background.is_some(),
            target: to_select(&linear),
            target_blur: to_select(&blurred),
            kernel,
            noise: options.noise,
            select,
            diffuse,
        }
    }

    /// Dithers the image over `[background] + subset` and scores the result.
    fn eval(&self, subset: &[usize]) -> Result<Eval, dither::Error> {
        let palette: Vec<[f32; 3]> = self
            .background_color
            .into_iter()
            .chain(subset.iter().map(|&i| self.candidates[i]))
            .collect();
        let out = dither(&self.image, &palette, self.select, self.diffuse)?;
        let linear: Vec<Coords> = palette
            .iter()
            .map(|c| Coords(*c).map(srgb_to_linear))
            .collect();
        let dithered: Vec<Coords> = out
            .ditherer
            .indices()
            .iter()
            .map(|&i| linear[usize::from(i)])
            .collect();
        let blurred = blur(&dithered, self.width, self.height, &self.kernel);

        let distance = |a: Coords, b: Coords| f64::from(self.select.distance_squared(a, b));
        let mut error = 0.;
        for i in 0..dithered.len() {
            let pixel = self.select.from_linear(dithered[i]);
            let soft = self.select.from_linear(blurred[i]);
            error +=
                distance(soft, self.target_blur[i]) + self.noise * distance(pixel, self.target[i]);
        }
        Ok(Eval {
            error: error / dithered.len() as f64,
            counts: out.counts,
        })
    }

    /// The candidate outside `chosen` that gives the lowest error when added.
    fn best_addition(&self, chosen: &[usize]) -> Result<Option<(usize, f64)>, dither::Error> {
        let mut trial = chosen.to_vec();
        let mut best: Option<(usize, f64)> = None;
        for candidate in (0..self.candidates.len()).filter(|c| !chosen.contains(c)) {
            trial.push(candidate);
            let error = self.eval(&trial)?.error;
            trial.pop();
            if best.is_none_or(|(_, e)| error < e) {
                best = Some((candidate, error));
            }
        }
        Ok(best)
    }
}

/// Averages blocks of pixels, in linear light, until the longest side is at
/// most `max_side`. Returns the new size and the pixels, row-major.
fn reduce<I: Color<Unit: Channel>>(
    image: &Image<I>,
    max_side: usize,
) -> (usize, usize, Vec<Coords>) {
    let (width, height) = (image.width, image.height);
    let factor = width.max(height).div_ceil(max_side).max(1);
    let (w, h) = (width.div_ceil(factor), height.div_ceil(factor));
    let mut out = Vec::with_capacity(w * h);
    for by in 0..h {
        for bx in 0..w {
            let mut sum = Coords::default();
            let mut count = 0.;
            for y in by * factor..((by + 1) * factor).min(height) {
                for x in bx * factor..((bx + 1) * factor).min(width) {
                    sum = sum + srgb_of(&image.buffer()[y * width + x]).map(srgb_to_linear);
                    count += 1.;
                }
            }
            out.push(sum * (1. / count));
        }
    }
    (w, h, out)
}

/// Normalized gaussian kernel of radius `⌈2σ⌉`; `[1]` when `sigma <= 0`.
fn gaussian(sigma: f32) -> Vec<f32> {
    if sigma <= 0. {
        return vec![1.];
    }
    let radius = (2. * sigma).ceil() as i32;
    let weights: Vec<f32> = (-radius..=radius)
        .map(|i| (-((i * i) as f32) / (2. * sigma * sigma)).exp())
        .collect();
    let sum: f32 = weights.iter().sum();
    weights.into_iter().map(|w| w / sum).collect()
}

/// Separable convolution with edge clamping.
fn blur(data: &[Coords], width: usize, height: usize, kernel: &[f32]) -> Vec<Coords> {
    if kernel.len() == 1 {
        return data.to_vec();
    }
    let radius = (kernel.len() / 2) as isize;
    let mut horizontal = vec![Coords::default(); data.len()];
    for y in 0..height {
        for x in 0..width {
            let mut acc = Coords::default();
            for (k, &w) in kernel.iter().enumerate() {
                let sx = (x as isize + k as isize - radius).clamp(0, width as isize - 1) as usize;
                acc = acc + data[y * width + sx] * w;
            }
            horizontal[y * width + x] = acc;
        }
    }
    let mut out = vec![Coords::default(); data.len()];
    for y in 0..height {
        for x in 0..width {
            let mut acc = Coords::default();
            for (k, &w) in kernel.iter().enumerate() {
                let sy = (y as isize + k as isize - radius).clamp(0, height as isize - 1) as usize;
                acc = acc + horizontal[sy * width + x] * w;
            }
            out[y * width + x] = acc;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::space::{LinearRgb, OkLab};

    type Rgb = [f32; 3];

    const BLACK: Rgb = [0.; 3];
    const WHITE: Rgb = [1.; 3];
    const RED: Rgb = [0.9, 0.05, 0.05];
    const ORANGE: Rgb = [1., 0.45, 0.];
    const GREEN: Rgb = [0., 0.7, 0.1];
    const BLUE: Rgb = [0.05, 0.1, 0.9];
    const MAGENTA: Rgb = [0.9, 0., 0.7];

    fn picture(side: usize, pixel: impl Fn(usize, usize) -> Rgb) -> Image {
        let mut pixels = Vec::with_capacity(side * side);
        for y in 0..side {
            for x in 0..side {
                let [r, g, b] = pixel(x, y);
                pixels.push((r, g, b));
            }
        }
        Image(unsafe { Grid::from_raw(pixels.into_boxed_slice(), Rect::new(side, side)) })
    }

    fn run(
        image: &Image,
        candidates: &[Rgb],
        background: Option<&Rgb>,
        options: &SelectOptions,
    ) -> Vec<usize> {
        select_palette(image, candidates, background, &OkLab, &LinearRgb, options).unwrap()
    }

    #[test]
    fn leaves_out_colors_the_image_does_not_need() {
        // Orange stripes over black: the box also has green, blue, magenta.
        let image = picture(64, |x, _| if (x / 8) % 2 == 0 { ORANGE } else { BLACK });
        let candidates = [GREEN, BLUE, ORANGE, MAGENTA, WHITE];
        let chosen = run(&image, &candidates, Some(&BLACK), &SelectOptions::default());
        assert_eq!(chosen, [2]);
    }

    #[test]
    fn adds_colors_that_pay_off_and_respects_the_limit() {
        // Three flat bands: orange, white and red over black.
        let image = picture(60, |_, y| match y / 15 {
            0 => ORANGE,
            1 => WHITE,
            2 => RED,
            _ => BLACK,
        });
        let candidates = [GREEN, RED, BLUE, WHITE, ORANGE, MAGENTA];
        let mut chosen = run(&image, &candidates, Some(&BLACK), &SelectOptions::default());
        chosen.sort_unstable();
        assert_eq!(chosen, [1, 3, 4]);

        let limited = SelectOptions {
            max_colors: 2,
            ..SelectOptions::default()
        };
        assert_eq!(run(&image, &candidates, Some(&BLACK), &limited).len(), 2);
    }

    #[test]
    fn without_a_background_something_is_picked() {
        let image = picture(32, |_, _| ORANGE);
        let candidates = [GREEN, ORANGE, BLUE];
        let chosen = run(&image, &candidates, None, &SelectOptions::default());
        assert_eq!(chosen, [1]);
    }

    #[test]
    fn required_colors_stay() {
        let image = picture(32, |_, _| ORANGE);
        let candidates = [GREEN, ORANGE, BLUE];
        let options = SelectOptions {
            required: vec![2],
            ..SelectOptions::default()
        };
        let chosen = run(&image, &candidates, Some(&BLACK), &options);
        assert!(chosen.contains(&2));
    }

    #[test]
    fn no_candidates_no_colors() {
        let image = picture(8, |_, _| WHITE);
        let none: [Rgb; 0] = [];
        assert!(run(&image, &none, Some(&BLACK), &SelectOptions::default()).is_empty());
    }

    #[test]
    fn effective_color_mixes_in_linear_light() {
        let close = |a: Rgb, b: Rgb| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5);
        assert!(close(effective_color(&WHITE, 1., &BLACK), WHITE));
        assert!(close(effective_color(&WHITE, 0., &BLACK), BLACK));
        let half = effective_color(&WHITE, 0.5, &BLACK)[0];
        // Half of the light is brighter than half of the sRGB value.
        assert!((half - linear_to_srgb(0.5)).abs() < 1e-5);
    }

    #[test]
    fn reduction_keeps_the_proportions() {
        let image = picture(200, |x, _| if x < 100 { WHITE } else { BLACK });
        let (w, h, pixels) = reduce(&image, 50);
        assert_eq!((w, h), (50, 50));
        assert!((pixels[0].0[0] - 1.).abs() < 1e-5);
        assert!(pixels[w - 1].0[0].abs() < 1e-5);
    }
}
