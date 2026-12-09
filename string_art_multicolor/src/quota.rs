//! Threads per color, from the pixels each one got in the dithering.

/// Splits `threads` among the colors in proportion to `counts`, by largest
/// remainder: the result sums to exactly `threads` (or is all zeros when
/// `counts` sums to zero). Ties go to the lower index.
pub fn quotas(counts: &[u64], threads: u32) -> Vec<u32> {
    let total: u128 = counts.iter().map(|&c| u128::from(c)).sum();
    if total == 0 {
        return vec![0; counts.len()];
    }
    let scaled = |c: u64| u128::from(c) * u128::from(threads);
    let mut quotas: Vec<u32> = counts.iter().map(|&c| (scaled(c) / total) as u32).collect();
    let assigned: u32 = quotas.iter().sum();

    let mut order: Vec<usize> = (0..counts.len()).collect();
    order.sort_by_key(|&i| (core::cmp::Reverse(scaled(counts[i]) % total), i));
    for &i in order.iter().take((threads - assigned) as usize) {
        quotas[i] += 1;
    }
    quotas
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sums_exactly_to_threads() {
        for counts in [vec![1, 1, 1], vec![5, 0, 7, 3], vec![1], vec![u64::MAX, 1]] {
            for threads in [0, 1, 7, 100, 10_000] {
                let q = quotas(&counts, threads);
                assert_eq!(q.iter().sum::<u32>(), threads, "{counts:?} {threads}");
            }
        }
    }

    #[test]
    fn follows_the_proportion() {
        assert_eq!(quotas(&[20, 30, 15, 35], 10_000), [2000, 3000, 1500, 3500]);
        assert_eq!(quotas(&[1, 1, 1], 10), [4, 3, 3]);
    }

    #[test]
    fn empty_counts_give_nothing() {
        assert_eq!(quotas(&[0, 0], 10), [0, 0]);
        assert_eq!(quotas(&[0, 4], 10), [0, 10]);
    }
}
