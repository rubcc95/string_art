//! Order in which the colors are emitted, given a quota for each.

#[derive(Clone, Copy, Debug)]
struct Slot {
    quota: u32,
    emitted: u32,
}

/// Yields color positions, each one as many times as its quota, interleaved in
/// proportion to those quotas.
#[derive(Clone, Debug, Default)]
pub struct Interleave {
    slots: Vec<Slot>,
    total: u32,
    step: u32,
}

impl Interleave {
    pub fn new(quotas: impl IntoIterator<Item = u32>) -> Self {
        let mut this = Self::default();
        this.reset(quotas);
        this
    }

    /// Reuses the internal buffer for a new sequence of `quotas`.
    pub fn reset(&mut self, quotas: impl IntoIterator<Item = u32>) {
        self.slots.clear();
        self.total = 0;
        self.step = 0;
        for quota in quotas {
            self.slots.push(Slot { quota, emitted: 0 });
            self.total += quota;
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
        let behind = |s: &Slot| {
            i128::from(s.quota) * i128::from(self.step) - i128::from(s.emitted) * i128::from(total)
        };
        let best = self
            .slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.emitted < s.quota)
            .reduce(|best, item| {
                if behind(item.1) > behind(best.1) {
                    item
                } else {
                    best
                }
            })?
            .0;
        self.slots[best].emitted += 1;
        Some(best)
    }
}
