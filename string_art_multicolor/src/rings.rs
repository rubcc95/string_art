//! Concentric rings, to draw the threads from the border towards the center.
//!
//! The image is split in `n` rings of equal area (an ellipse inscribed in the
//! rect, the corners belonging to the outermost one). Ring 0 is the outermost
//! and ring `n - 1` the center. The threads are drawn in `n` phases: in phase
//! `k` only the pixels of the rings `0..=k` have weight, so the lines that go
//! through the center, which would cover everything else, come last.

use string_art_core::Frac;

use crate::quota::quotas;

/// Ring of every pixel, row-major, in `0..n`.
///
/// # Panics
/// If `n` is zero.
pub fn ring_map(width: usize, height: usize, n: u8) -> Vec<u8> {
    assert!(n > 0, "at least one ring");
    let (hw, hh) = (width as f32 / 2., height as f32 / 2.);
    let mut rings = Vec::with_capacity(width * height);
    for y in 0..height {
        let dy = (y as f32 + 0.5 - hh) / hh;
        for x in 0..width {
            let dx = (x as f32 + 0.5 - hw) / hw;
            // Normalized squared distance: 0 at the center, 1 on the ellipse.
            let d = dx * dx + dy * dy;
            let ring = ((1. - d).max(0.) * f32::from(n)) as usize;
            // 0 at the border, growing towards the center.
            rings.push(ring.min(usize::from(n) - 1) as u8);
        }
    }
    rings
}

/// Weight of `weights` inside each ring.
pub fn ring_weights(rings: &[u8], weights: &[Frac], n: u8) -> Vec<f64> {
    let mut sums = vec![0.; usize::from(n)];
    for (&ring, &weight) in rings.iter().zip(weights) {
        sums[usize::from(ring)] += weight.to_num::<f64>();
    }
    sums
}

/// Length of the longest line that stays out of the hole of phase `phase`
/// (the tangent to the inner border of the rings it sees), in a circle of
/// radius 1: `2/√n` for the first phase up to 2 for the last.
pub fn chord_length(phase: usize, n: u8) -> f64 {
    2. * ((phase + 1) as f64 / f64::from(n)).sqrt()
}

/// Threads of each color in each phase, as `[color][phase]`.
///
/// `ring_weights[color]` is the weight of the color in each ring and
/// `totals[color]` its threads in total. A color spends its threads in the
/// phases in proportion to its weight there, divided by `chord_length^alpha`:
/// with `alpha = 0` it is purely the weight, with `alpha = 1` it compensates
/// the shorter lines that fit in the outer phases. Every row sums to its total.
pub fn phase_quotas(ring_weights: &[Vec<f64>], totals: &[u32], alpha: f64) -> Vec<Vec<u32>> {
    const SCALE: f64 = 1e9;
    ring_weights
        .iter()
        .zip(totals)
        .map(|(weights, &total)| {
            let n = weights.len() as u8;
            let scaled: Vec<u64> = weights
                .iter()
                .enumerate()
                .map(|(k, &w)| (w / chord_length(k, n).powf(alpha) * SCALE) as u64)
                .collect();
            quotas(&scaled, total)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rings_have_similar_area_and_order() {
        let n = 4;
        let rings = ring_map(200, 200, n);
        assert_eq!(rings[0], 0, "corner is outermost");
        assert_eq!(rings[100 * 200 + 100], n - 1, "center is innermost");
        let mut counts = [0usize; 4];
        for &r in &rings {
            counts[usize::from(r)] += 1;
        }
        // The three inner ones have equal area; the first also has the corners.
        let inner = counts[1];
        for &c in &counts[1..] {
            assert!(
                (c as f64 - inner as f64).abs() / (inner as f64) < 0.03,
                "{counts:?}"
            );
        }
        assert!(counts[0] > inner);
    }

    #[test]
    fn one_ring_is_everything() {
        assert!(ring_map(17, 9, 1).iter().all(|&r| r == 0));
    }

    #[test]
    fn rows_sum_to_the_totals() {
        let weights = vec![
            vec![5., 0., 3., 9.],
            vec![0., 0., 0., 4.],
            vec![1., 1., 1., 1.],
        ];
        for alpha in [0., 0.5, 1.] {
            let q = phase_quotas(&weights, &[100, 7, 31], alpha);
            for (row, total) in q.iter().zip([100, 7, 31]) {
                assert_eq!(row.iter().sum::<u32>(), total);
            }
            // Only center pixels: nothing before the last phase.
            assert_eq!(q[1], [0, 0, 0, 7]);
        }
    }

    #[test]
    fn alpha_moves_threads_to_the_outer_phases() {
        let weights = vec![vec![1.; 4]];
        let flat = phase_quotas(&weights, &[1000], 0.);
        let compensated = phase_quotas(&weights, &[1000], 1.);
        assert_eq!(flat[0], [250; 4]);
        assert!(compensated[0][0] > flat[0][0]);
        assert!(compensated[0][3] < flat[0][3]);
    }
}
