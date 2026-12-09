//! Order in which the colors are emitted, given a quota for each.

/// Yields color positions, each one as many times as its quota, interleaved in
/// proportion to those quotas.
#[derive(Clone, Debug, Default)]
pub struct Interleave {
    quotas: Vec<u32>,
    emitted: Vec<u32>,
    total: u32,
    step: u32,
}

impl Interleave {
    pub fn new(quotas: Vec<u32>) -> Self {
        Self {
            emitted: vec![0; quotas.len()],
            total: quotas.iter().sum(),
            quotas,
            step: 0,
        }
    }

    /// Threads not yet yielded.
    pub fn remaining(&self) -> u32 {
        self.total - self.step
    }

    pub fn total(&self) -> u32 {
        self.total
    }
}

impl Iterator for Interleave {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        if self.step >= self.total {
            return None;
        }
        self.step += 1;
        let total = self.total;
        // The color furthest behind its ideal share (`quota · step / total`)
        // among those with quota left; ties go to the lower index.
        let behind = |i: usize| {
            i128::from(self.quotas[i]) * i128::from(self.step)
                - i128::from(self.emitted[i]) * i128::from(total)
        };
        let best = (0..self.quotas.len())
            .filter(|&i| self.emitted[i] < self.quotas[i])
            .reduce(|best, i| if behind(i) > behind(best) { i } else { best })?;
        self.emitted[best] += 1;
        Some(best)
    }
}
