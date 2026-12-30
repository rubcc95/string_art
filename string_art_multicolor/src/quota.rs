//! Splitting the threads in proportion to some shares.

/// Splits `threads` in proportion to `shares`, by largest remainder: the result
/// sums to exactly `threads` (or is all zeros when `shares` sums to zero). Ties
/// go to the lower index.
///
/// The shares are finite and not negative; only their proportion matters.
/// Whole numbers are split exactly while `share · threads` fits in 53 bits.
pub fn quotas(shares: &[f64], threads: u32) -> Vec<u32> {
    let total: f64 = shares.iter().sum();
    if total <= 0. {
        return vec![0; shares.len()];
    }
    // The remainder of a float division is exact, so the ties are too.
    let scaled: Vec<f64> = shares.iter().map(|s| s * f64::from(threads)).collect();
    let mut quotas: Vec<u32> = scaled
        .iter()
        .map(|s| ((s - s % total) / total).round() as u32)
        .collect();
    let assigned: u32 = quotas.iter().sum();

    let mut order: Vec<usize> = (0..shares.len()).collect();
    order.sort_by(|&a, &b| {
        (scaled[b] % total)
            .total_cmp(&(scaled[a] % total))
            .then(a.cmp(&b))
    });
    for &i in order.iter().take(threads.saturating_sub(assigned) as usize) {
        quotas[i] += 1;
    }
    quotas
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_exactly_to_threads() {
        for counts in [
            vec![1., 1., 1.],
            vec![5., 0., 7., 3.],
            vec![1.],
            vec![1e18, 1.],
            vec![0.1, 0.7, 1e-9],
        ] {
            for threads in [0, 1, 7, 100, 10_000] {
                let q = quotas(&counts, threads);
                assert_eq!(q.iter().sum::<u32>(), threads, "{counts:?} {threads}");
            }
        }
    }

    #[test]
    fn follows_the_proportion() {
        assert_eq!(
            quotas(&[20., 30., 15., 35.], 10_000),
            [2000, 3000, 1500, 3500]
        );
        assert_eq!(quotas(&[1., 1., 1.], 10), [4, 3, 3]);
    }

    #[test]
    fn empty_counts_give_nothing() {
        assert_eq!(quotas(&[0., 0.], 10), [0, 0]);
        assert_eq!(quotas(&[0., 4.], 10), [0, 10]);
    }
}
