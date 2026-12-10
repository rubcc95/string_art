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

/// What [`allocate`] decides.
#[derive(Clone, Debug, PartialEq)]
pub struct Allocation {
    /// Threads of every color in every phase, as `[color][phase]`. Every row
    /// sums to the total of its color.
    pub quotas: Vec<Vec<u32>>,
    /// Fraction of every ring the threads cover, `α`.
    pub coverage: f64,
}

/// Splits the threads of every color among the phases.
///
/// * `pixels`: `[color][ring]`, pixels of each color in each ring (the
///   dithering).
/// * `totals`: threads of each color.
/// * `ring_pixels`: pixels of each ring.
/// * `lengths`: `[phase][ring]`, mean length in pixels of a segment of each
///   phase in each ring (see [`super::ChordStats`]).
/// * `widths`: width of the thread of each color, in pixels.
/// * `opacities`: opacity of each color.
///
/// # Panics
/// If the lengths of the arguments do not agree.
pub fn allocate(
    pixels: &[Vec<u64>],
    totals: &[u32],
    ring_pixels: &[u64],
    lengths: &[Vec<f64>],
    widths: &[f32],
    opacities: &[f32],
) -> Allocation {
    let colors = pixels.len();
    let n = ring_pixels.len();
    assert_eq!(totals.len(), colors, "one total per color");
    assert_eq!(widths.len(), colors, "one width per color");
    assert_eq!(opacities.len(), colors, "one opacity per color");
    assert_eq!(lengths.len(), n, "one row of lengths per phase");
    assert!(
        pixels.iter().all(|row| row.len() == n),
        "one count per ring"
    );

    let model = Model {
        pixels,
        ring_pixels,
        lengths,
        widths: widths
            .iter()
            .map(|&w| f64::from(w.max(f32::MIN_POSITIVE)))
            .collect(),
        opacities: opacities
            .iter()
            .map(|&o| f64::from(o).clamp(MIN_OPACITY, 1.))
            .collect(),
    };

    let target: f64 = totals.iter().map(|&t| f64::from(t)).sum();
    let mut coverage = 0.;
    let mut threads = vec![vec![0.; n]; colors];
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

    let quotas = (0..colors)
        .map(|c| {
            let row = &threads[c];
            let sum: f64 = row.iter().sum();
            let shares: Vec<u64> = if sum > 0. {
                row.iter().map(|&t| (t / sum * SCALE) as u64).collect()
            } else {
                // The model gives the color nothing (no segments reach its
                // pixels): follow its pixels, or any phase with segments.
                let fallback: Vec<u64> = (0..n)
                    .map(|k| if lengths[k][k] > 0. { pixels[c][k] } else { 0 })
                    .collect();
                if fallback.iter().any(|&v| v > 0) {
                    fallback
                } else {
                    (0..n)
                        .map(|k| u64::from(lengths[k][k] > 0. || k == 0))
                        .collect()
                }
            };
            quotas(&shares, totals[c])
        })
        .collect();
    Allocation { quotas, coverage }
}

struct Model<'a> {
    pixels: &'a [Vec<u64>],
    ring_pixels: &'a [u64],
    lengths: &'a [Vec<f64>],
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
        let colors = self.pixels.len();
        let n = self.ring_pixels.len();
        let mut threads = vec![vec![0f64; n]; colors];
        let mut below = vec![0f64; colors];
        let mut absorb = vec![0f64; colors];
        let mut missing = vec![0f64; colors];

        for j in (0..n).rev() {
            let area = self.ring_pixels[j] as f64;
            let counted: u64 = self.pixels.iter().map(|row| row[j]).sum();
            if area <= 0. || counted == 0 {
                continue;
            }

            // What shows of every color from the inner layers alone, as a
            // fraction of the ring, from the top layer down.
            below.fill(0.);
            let mut room = 1.;
            for k in j + 1..n {
                let length = self.lengths[k][j];
                if length <= 0. {
                    continue;
                }
                let mut layer = 0.;
                for c in 0..colors {
                    let per_thread = length * self.widths[c] / area;
                    absorb[c] = threads[c][k] * per_thread * self.opacities[c];
                    layer += absorb[c];
                }
                if layer <= 0. {
                    continue;
                }
                let shown = room * (1. - (-layer).exp());
                for c in 0..colors {
                    below[c] += shown * absorb[c] / layer;
                }
                room *= (-layer).exp();
            }
            let covered = 1. - room;

            // The own layer: what it lets through, `e^(-D)`, from the
            // coverage it must reach together with the inner layers.
            let own_length = self.lengths[j][j];
            if own_length <= 0. || covered >= coverage {
                continue;
            }
            let through = (1. - coverage) / room;
            let own = -through.ln();

            // Every color shows what the dithering asks minus what already
            // shows from below (seen through the own layer).
            let mut sum = 0.;
            for c in 0..colors {
                let wanted = coverage * self.pixels[c][j] as f64 / counted as f64;
                missing[c] = (wanted - through * below[c]).max(0.);
                sum += missing[c];
            }
            if sum <= 0. {
                continue;
            }
            for c in 0..colors {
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

    /// Lengths of a toy board: a segment of phase `k` runs 40 pixels in its
    /// own ring and 20 in every outer one.
    fn lengths(n: usize) -> Vec<Vec<f64>> {
        (0..n)
            .map(|k| {
                (0..n)
                    .map(|j| match j.cmp(&k) {
                        std::cmp::Ordering::Less => 20.,
                        std::cmp::Ordering::Equal => 40.,
                        std::cmp::Ordering::Greater => 0.,
                    })
                    .collect()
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
            pixels,
            totals,
            &vec![ring_pixels; n],
            &lengths(n),
            &vec![width; pixels.len()],
            &vec![opacity; pixels.len()],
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
        let model = Model {
            pixels: &[vec![500, 500], vec![500, 500]],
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
