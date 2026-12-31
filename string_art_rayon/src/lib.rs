use std::sync::Arc;

use rayon::iter::{IntoParallelIterator as _, ParallelIterator as _};
use string_art_core::executor::{Executor, Work, block};

/// Its own rayon pool, with a fixed number of threads.
#[derive(Clone)]
pub struct RayonExec {
    pool: Arc<rayon::ThreadPool>,
    threads: usize,
}

impl RayonExec {
    /// Pool with `threads` threads. `0` is treated as `1`.
    pub fn new(threads: usize) -> Self {
        let threads = threads.max(1);
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .expect("could not create the rayon pool");
        Self {
            pool: Arc::new(pool),
            threads,
        }
    }

    /// One thread per available CPU.
    pub fn auto() -> Self {
        let threads = std::thread::available_parallelism()
            .map(|threads| threads.get())
            .unwrap_or(1);
        Self::new(threads)
    }
}

impl Default for RayonExec {
    fn default() -> Self {
        Self::auto()
    }
}

impl<W> Executor<W> for RayonExec
where
    W: Work + Sync,
    W::Output: Send,
{
    fn execute(&self, len: usize, work: W) -> W::Output {
        let blocks = self.threads.min(len);
        self.pool.install(|| {
            (0..blocks)
                .into_par_iter()
                .map(|index| work.run(block(len, blocks, index)))
                .reduce(W::Output::default, |left, right| work.merge(left, right))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use string_art_core::executor::assert_contract;

    #[test]
    fn keeps_the_contract() {
        for threads in [1, 3, 8] {
            assert_contract(&RayonExec::new(threads));
        }
    }
}
