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
//! Every ring is covered to the same fraction `α`, and in each one what shows
//! of every color follows the dithering. Solved from the center outwards in
//! closed form for a given `α`; `α` is then searched so that the threads add
//! up to the total, and every color is finally scaled back to its own total.

use crate::quota::quotas;

/// Opacities are clamped to this: a fully transparent thread would need
/// infinitely many threads to show.
const MIN_OPACITY: f64 = 0.01;
/// Precision of the shares handed to [`quotas`].
const SCALE: f64 = 1e12;

/// Input per color for [`allocate`].
#[derive(Clone, Copy, Debug)]
pub(crate) struct ColorInput<'a> {
    /// Pixels of this color in each ring (from the dithering).
    pub ring_counts: &'a [u64],
    /// Total threads of this color.
    pub total: u32,
    /// Width of the thread, in pixels.
    pub width: f32,
    /// Opacity of the thread.
    pub opacity: f32,
}

/// What [`allocate`] decides.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Allocation {
    /// Threads of every color in every phase, as `[color][phase]`. Every row
    /// sums to the total of its color.
    pub quotas: Vec<Vec<u32>>,
    /// Fraction of every ring the threads cover, `α`.
    pub coverage: f64,
}

/// Splits the threads of every color among the phases.
///
/// * `colors`: per-color counts, totals, widths and opacities.
/// * `ring_pixels`: pixels of each ring.
/// * `lengths`: flat `n * n` matrix indexed as `lengths[phase * n + ring]`,
///   mean length in pixels of a segment of each phase in each ring (see
///   [`super::chord_lengths`]).
///
/// # Panics
/// If the lengths of the arguments do not agree.
pub(crate) fn allocate(
    colors: &[ColorInput<'_>],
    ring_pixels: &[u64],
    lengths: &[f64],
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
        widths: colors
            .iter()
            .map(|c| f64::from(c.width.max(f32::MIN_POSITIVE)))
            .collect(),
        opacities: colors
            .iter()
            .map(|c| f64::from(c.opacity).clamp(MIN_OPACITY, 1.))
            .collect(),
    };

    let target: f64 = colors.iter().map(|c| f64::from(c.total)).sum();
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

    let quotas = colors
        .iter()
        .enumerate()
        .map(|(c, input)| {
            let row = &threads[c];
            let sum: f64 = row.iter().sum();
            let shares: Vec<u64> = if sum > 0. {
                row.iter().map(|&t| (t / sum * SCALE) as u64).collect()
            } else {
                // The model gives the color nothing (no segments reach its
                // pixels): follow its pixels, or any phase with segments.
                let fallback: Vec<u64> = (0..n)
                    .map(|k| {
                        if lengths[k * n + k] > 0. {
                            input.ring_counts[k]
                        } else {
                            0
                        }
                    })
                    .collect();
                if fallback.iter().any(|&v| v > 0) {
                    fallback
                } else {
                    (0..n)
                        .map(|k| u64::from(lengths[k * n + k] > 0. || k == 0))
                        .collect()
                }
            };
            quotas(&shares, input.total)
        })
        .collect();
    Allocation { quotas, coverage }
}

struct Model<'a> {
    colors: &'a [ColorInput<'a>],
    ring_pixels: &'a [u64],
    lengths: &'a [f64],
    widths: Vec<f64>,
    opacities: Vec<f64>,
}

impl Model<'_> {
    fn total(&self, threads: &[Vec<f64>]) -> f64 {
        threads.iter().flatten().sum()
    }

    // Several arrays are indexed by color and by phase at once.
    #[allow(clippy::needless_range_loop)]
    /// Threads of every color in every phase, `[color][phase]`, so that every
    /// ring is covered to `coverage` with the colors of the dithering.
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
                    let per_thread = length * self.widths[c] / area;
                    absorb[c] = threads[c][k] * per_thread * self.opacities[c];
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
                let per_thread = own_length * self.widths[c] / area;
                let absorbed = own * missing[c] / sum;
                threads[c][j] = absorbed / (per_thread * self.opacities[c]);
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

    fn inputs<'a>(
        pixels: &'a [Vec<u64>],
        totals: &[u32],
        width: f32,
        opacity: f32,
    ) -> Vec<ColorInput<'a>> {
        pixels
            .iter()
            .zip(totals)
            .map(|(ring_counts, &total)| ColorInput {
                ring_counts,
                total,
                width,
                opacity,
            })
            .collect()
    }

    fn run(pixels: &[Vec<u64>], totals: &[u32], width: f32, opacity: f32) -> Allocation {
        run_on(pixels, totals, 1000, width, opacity)
    }

    fn run_on(
        pixels: &[Vec<u64>],
        totals: &[u32],
        ring_pixels: u64,
        width: f32,
        opacity: f32,
    ) -> Allocation {
        let n = pixels[0].len();
        allocate(
            &inputs(pixels, totals, width, opacity),
            &vec![ring_pixels; n],
            &lengths(n),
        )
    }

    #[test]
    fn rows_sum_to_the_totals() {
        let pixels = vec![vec![600, 300, 500, 100], vec![400, 700, 500, 900]];
        let out = run(&pixels, &[700, 1300], 1., 1.);
        assert_eq!(out.quotas[0].iter().sum::<u32>(), 700);
        assert_eq!(out.quotas[1].iter().sum::<u32>(), 1300);
        assert!(out.coverage > 0. && out.coverage < 1.);
    }

    #[test]
    fn a_center_color_only_draws_in_the_center() {
        let pixels = vec![vec![0, 0, 0, 1000], vec![1000, 1000, 1000, 0]];
        let out = run(&pixels, &[100, 300], 1., 1.);
        assert_eq!(out.quotas[0], [0, 0, 0, 100]);
        assert_eq!(out.quotas[1][3], 0);
    }

    /// With a single color the layers do not matter: what shows of a ring is
    /// `1 − e^(−absorption)` whatever the order, so the split does not depend
    /// on how much the threads hide.
    #[test]
    fn one_color_does_not_depend_on_hiding() {
        let pixels = vec![vec![20_000; 4]];
        let split = |width: f32| run_on(&pixels, &[2000], 20_000, width, 1.).quotas;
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
            let out = run_on(&pixels, &[1500, 500], 20_000, width, opacity);
            assert!(out.coverage < 0.99, "{}", out.coverage);
            f64::from(out.quotas[0][0]) / 1500.
        };
        let thin = outer_share(0.1, 1.);
        let thick = outer_share(1., 1.);
        let translucent = outer_share(1., 0.2);
        assert!(thick > thin, "{thin} {thick}");
        assert!(thick > translucent, "{translucent} {thick}");
    }

    #[test]
    fn translucent_colors_need_more_threads_per_ring() {
        // Two colors, same pixels everywhere: the translucent one must show
        // as much, so the model asks it for more threads before rescaling.
        let pixels = vec![vec![500, 500], vec![500, 500]];
        let colors = vec![
            ColorInput {
                ring_counts: &pixels[0],
                total: 0,
                width: 1.,
                opacity: 1.,
            },
            ColorInput {
                ring_counts: &pixels[1],
                total: 0,
                width: 1.,
                opacity: 0.5,
            },
        ];
        let model = Model {
            colors: &colors,
            ring_pixels: &[1000, 1000],
            lengths: &lengths(2),
            widths: vec![1., 1.],
            opacities: vec![1., 0.5],
        };
        let threads = model.threads(0.5);
        assert!(threads[1][1] > 1.9 * threads[0][1], "{threads:?}");
    }

    #[test]
    fn no_threads_no_coverage() {
        let out = run(&[vec![10, 10]], &[0], 1., 1.);
        assert_eq!(out.quotas, [vec![0, 0]]);
        assert_eq!(out.coverage, 0.);
    }
}
