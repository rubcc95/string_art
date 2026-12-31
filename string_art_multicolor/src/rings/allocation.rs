//! Threads of every color in every phase, knowing that the threads of the
//! outer phases, laid first, hide the ones that pass below them.
//!
//! In ring `j` the layers are, from the top: the threads of phase `j`, then
//! those of phase `j + 1`, and so on to the center. A layer whose threads
//! absorb `D = Σ density · opacity` (density: thread surface over the surface
//! of the ring) lets through `e^(−D)` of what lies below and shows
//! `1 − e^(−D)` of the room left, shared among its colors in proportion to
//! what each one absorbs.
//!
//! In every ring the threads cover the same fraction `α` of the pixels that ask
//! for them (all of it, unless the board keeps some), and what shows of every
//! color follows the dithering. Solved from the center outwards in
//! closed form for a given `α`; `α` is then searched so that the threads add
//! up to the total. How many threads each color gets comes out of the model.

use crate::quota::quotas;

/// Input per color for [`allocate`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct ColorInput<'a> {
    /// Pixels of this color in each ring (from the dithering).
    pub ring_counts: &'a [u64],
    /// Width of the thread, in pixels. Positive.
    pub width: f32,
    /// Opacity of the thread, in `(0, 1]`.
    pub opacity: f32,
}

impl ColorInput<'_> {
    /// Pixels a thread of this color hides per pixel of length.
    fn strength(&self) -> f64 {
        f64::from(self.width) * f64::from(self.opacity)
    }
}

/// Threads per color when all of them are drawn at once: each one needs its
/// pixels divided by what one of its threads hides.
pub(crate) fn split(colors: &[ColorInput<'_>], threads: u32) -> Vec<u32> {
    // Relative to the first one: equal threads follow the pixels exactly.
    let reference = colors.first().map_or(1., ColorInput::strength);
    let shares: Vec<f64> = colors
        .iter()
        .map(|c| c.ring_counts.iter().sum::<u64>() as f64 * (reference / c.strength()))
        .collect();
    quotas(&shares, threads)
}

/// What [`allocate`] decides.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Allocation {
    /// Threads of every color in every phase, as `[color][phase]`. They add up
    /// to all the threads.
    pub quotas: Vec<Vec<u32>>,
    /// Fraction the threads cover of the pixels that ask for them, `α`.
    pub coverage: f64,
}

/// Splits `total` threads among the colors and the phases.
///
/// * `colors`: per-color counts, widths and opacities.
/// * `ring_pixels`: pixels of each ring.
/// * `lengths`: flat `n * n` matrix indexed as `lengths[phase * n + ring]`,
///   mean length in pixels of a segment of each phase in each ring (see
///   [`super::chord_lengths`]).
/// * `total`: threads of all the colors.
///
/// # Panics
/// If the lengths of the arguments do not agree.
pub(crate) fn allocate(
    colors: &[ColorInput<'_>],
    ring_pixels: &[u64],
    lengths: &[f64],
    total: u32,
) -> Allocation {
    let n = ring_pixels.len();
    assert_eq!(lengths.len(), n * n, "n * n matrix of lengths");
    assert!(
        colors.iter().all(|c| c.ring_counts.len() == n),
        "one count per ring"
    );

    let model = Model {
        colors,
        ring_pixels,
        lengths,
    };

    let target = f64::from(total);
    let mut coverage = 0.;
    let mut threads = vec![vec![0.; n]; colors.len()];
    if target > 0. {
        // The threads grow with the coverage: bisection.
        let (mut lo, mut hi) = (0f64, 1f64);
        for _ in 0..100 {
            let mid = 0.5 * (lo + hi);
            if model.total(&model.threads(mid)) < target {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        coverage = hi.min(1. - 1e-12);
        threads = model.threads(coverage);
    }

    let mut shares: Vec<f64> = threads.into_iter().flatten().collect();
    if shares.iter().sum::<f64>() <= 0. {
        // No segment reaches the pixels of any color: spread the threads over
        // the phases that have segments.
        shares = split(colors, total)
            .into_iter()
            .flat_map(|t| {
                (0..n).map(move |k| f64::from(t) * f64::from(u8::from(lengths[k * n + k] > 0.)))
            })
            .collect();
    }
    let quotas = quotas(&shares, total)
        .chunks(n)
        .map(<[u32]>::to_vec)
        .collect();
    Allocation { quotas, coverage }
}

struct Model<'a> {
    colors: &'a [ColorInput<'a>],
    ring_pixels: &'a [u64],
    lengths: &'a [f64],
}

impl Model<'_> {
    fn total(&self, threads: &[Vec<f64>]) -> f64 {
        threads.iter().flatten().sum()
    }

    // Several arrays are indexed by color and by phase at once.
    #[allow(clippy::needless_range_loop)]
    /// Threads of every color in every phase, `[color][phase]`, so that in
    /// every ring they cover `coverage` of the pixels that ask for them, with
    /// the colors of the dithering.
    fn threads(&self, coverage: f64) -> Vec<Vec<f64>> {
        let num_colors = self.colors.len();
        let n = self.ring_pixels.len();
        let mut threads = vec![vec![0f64; n]; num_colors];
        let mut below = vec![0f64; num_colors];
        let mut absorb = vec![0f64; num_colors];
        let mut missing = vec![0f64; num_colors];

        for j in (0..n).rev() {
            let area = self.ring_pixels[j] as f64;
            let counted: u64 = self.colors.iter().map(|c| c.ring_counts[j]).sum();
            if area <= 0. || counted == 0 {
                continue;
            }
            // The board keeps the rest of the ring.
            let coverage = coverage * (counted as f64 / area);

            // What shows of every color from the inner layers alone, as a
            // fraction of the ring, from the top layer down.
            below.fill(0.);
            let mut room = 1.;
            for k in j + 1..n {
                let length = self.lengths[k * n + j];
                if length <= 0. {
                    continue;
                }
                let mut layer = 0.;
                for c in 0..num_colors {
                    absorb[c] = threads[c][k] * length * self.colors[c].strength() / area;
                    layer += absorb[c];
                }
                if layer <= 0. {
                    continue;
                }
                let shown = room * (1. - (-layer).exp());
                for c in 0..num_colors {
                    below[c] += shown * absorb[c] / layer;
                }
                room *= (-layer).exp();
            }
            let covered = 1. - room;

            // The own layer: what it lets through, `e^(-D)`, from the
            // coverage it must reach together with the inner layers.
            let own_length = self.lengths[j * n + j];
            if own_length <= 0. || covered >= coverage {
                continue;
            }
            let through = (1. - coverage) / room;
            let own = -through.ln();

            // Every color shows what the dithering asks minus what already
            // shows from below (seen through the own layer).
            let mut sum = 0.;
            for c in 0..num_colors {
                let wanted = coverage * self.colors[c].ring_counts[j] as f64 / counted as f64;
                missing[c] = (wanted - through * below[c]).max(0.);
                sum += missing[c];
            }
            if sum <= 0. {
                continue;
            }
            for c in 0..num_colors {
                let per_thread = own_length * self.colors[c].strength() / area;
                threads[c][j] = own * missing[c] / sum / per_thread;
            }
        }
        threads
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Flat `n * n` lengths of a toy board: a segment of phase `k` runs 40
    /// pixels in its own ring and 20 in every outer one.
    fn lengths(n: usize) -> Vec<f64> {
        let mut out = vec![0f64; n * n];
        for k in 0..n {
            for j in 0..n {
                out[k * n + j] = match j.cmp(&k) {
                    std::cmp::Ordering::Less => 20.,
                    std::cmp::Ordering::Equal => 40.,
                    std::cmp::Ordering::Greater => 0.,
                };
            }
        }
        out
    }

    fn inputs(pixels: &[Vec<u64>], width: f32, opacity: f32) -> Vec<ColorInput<'_>> {
        pixels
            .iter()
            .map(|ring_counts| ColorInput {
                ring_counts,
                width,
                opacity,
            })
            .collect()
    }

    fn run_on(
        pixels: &[Vec<u64>],
        total: u32,
        ring_pixels: u64,
        width: f32,
        opacity: f32,
    ) -> Allocation {
        let n = pixels[0].len();
        allocate(
            &inputs(pixels, width, opacity),
            &vec![ring_pixels; n],
            &lengths(n),
            total,
        )
    }

    fn of_color(allocation: &Allocation, color: usize) -> u32 {
        allocation.quotas[color].iter().sum()
    }

    #[test]
    fn everything_sums_to_the_total() {
        let pixels = vec![vec![600, 300, 500, 100], vec![400, 700, 500, 900]];
        let out = run_on(&pixels, 2000, 1000, 1., 1.);
        assert_eq!(of_color(&out, 0) + of_color(&out, 1), 2000);
        assert!(out.coverage > 0. && out.coverage < 1.);
    }

    #[test]
    fn a_center_color_only_draws_in_the_center() {
        let pixels = vec![vec![0, 0, 0, 1000], vec![1000, 1000, 1000, 0]];
        let out = run_on(&pixels, 400, 1000, 1., 1.);
        assert_eq!(out.quotas[0][..3], [0, 0, 0]);
        assert!(out.quotas[0][3] > 0);
        assert_eq!(out.quotas[1][3], 0);
    }

    /// With a single color the layers do not matter: what shows of a ring is
    /// `1 − e^(−absorption)` whatever the order, so the split does not depend
    /// on how much the threads hide.
    #[test]
    fn one_color_does_not_depend_on_hiding() {
        let pixels = vec![vec![20_000; 4]];
        let split = |width: f32| run_on(&pixels, 2000, 20_000, width, 1.).quotas;
        assert_eq!(split(0.1), split(1.));
    }

    /// The outer ring is half A, half B; the inner one all A. The A threads
    /// of the inner phase also show in the outer ring, so it needs less A of
    /// its own, unless the outer layer hides them: the more it hides, the more
    /// A goes to the outer phase.
    #[test]
    fn hiding_moves_threads_outwards() {
        let pixels = vec![vec![10_000, 20_000], vec![10_000, 0]];
        let outer_share = |width: f32, opacity: f32| {
            let out = run_on(&pixels, 2000, 20_000, width, opacity);
            assert!(out.coverage < 0.99, "{}", out.coverage);
            f64::from(out.quotas[0][0]) / f64::from(of_color(&out, 0))
        };
        let thin = outer_share(0.1, 1.);
        let thick = outer_share(1., 1.);
        let translucent = outer_share(1., 0.2);
        assert!(thick > thin, "{thin} {thick}");
        assert!(thick > translucent, "{translucent} {thick}");
    }

    #[test]
    fn weak_threads_get_more_of_the_total() {
        let pixels = [vec![500, 500], vec![500, 500]];
        for (width, opacity) in [(1., 0.5), (0.5, 1.)] {
            let mut colors = inputs(&pixels, 1., 1.);
            colors[1].width = width;
            colors[1].opacity = opacity;
            let out = allocate(&colors, &[1000, 1000], &lengths(2), 60);
            assert_eq!([of_color(&out, 0), of_color(&out, 1)], [20, 40]);
        }
    }

    /// With one ring the model and the plain split are the same thing.
    #[test]
    fn one_ring_agrees_with_the_split() {
        let pixels = [vec![700], vec![200], vec![100]];
        let mut colors = inputs(&pixels, 1., 1.);
        colors[1].opacity = 0.3;
        colors[2].width = 2.5;
        let out = allocate(&colors, &[1000], &lengths(1), 500);
        assert_eq!(out.quotas.concat(), split(&colors, 500));
    }

    /// Threads that only have to cover a part of a ring saturate it sooner, so
    /// they are fewer there.
    #[test]
    fn a_ring_left_to_the_board_gets_fewer_threads() {
        let whole = run_on(&[vec![20_000, 20_000]], 2000, 20_000, 1., 1.);
        let partial = run_on(&[vec![5_000, 20_000]], 2000, 20_000, 1., 1.);
        assert!(partial.quotas[0][0] < whole.quotas[0][0]);
        assert_eq!(of_color(&partial, 0), 2000);
    }

    #[test]
    fn pixels_out_of_reach_still_use_the_threads() {
        // All the pixels in ring 1, but only phase 0 has segments.
        let pixels = [vec![0, 1000]];
        let colors = inputs(&pixels, 1., 1.);
        let out = allocate(&colors, &[1000, 1000], &[20., 0., 0., 0.], 50);
        assert_eq!(out.quotas, [vec![50, 0]]);
    }

    #[test]
    fn no_threads_no_coverage() {
        let out = run_on(&[vec![10, 10]], 0, 1000, 1., 1.);
        assert_eq!(out.quotas, [vec![0, 0]]);
        assert_eq!(out.coverage, 0.);
    }
}
