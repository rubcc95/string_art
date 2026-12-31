//! Where the search of a computation runs.
//!
//! A [`Work`] knows how to evaluate a range of positions and how to combine two
//! results; an [`Executor`] decides how to split the positions, where to run
//! every block and where to keep the partial results.

use std::ops::Range;
use std::sync::{Mutex, PoisonError};

/// Work that can be split over the positions `0..len`.
pub trait Work {
    /// The result of a range. `Default` is the result of evaluating nothing.
    type Output: Default;

    /// Evaluates the positions of `range`.
    fn run(&self, range: Range<usize>) -> Self::Output;

    /// Combines the results of two contiguous ranges, `left` before `right`.
    ///
    /// It must be associative, with `Default` as its neutral element: how the
    /// positions are split must not change the result.
    fn merge(&self, left: Self::Output, right: Self::Output) -> Self::Output;
}

/// Runs a [`Work`].
///
/// The bounds required to cross threads belong to each backend implementation,
/// not to the core or to this trait.
pub trait Executor<W: Work> {
    /// Evaluates every position of `0..len` exactly once and merges the partial
    /// results in order.
    ///
    /// A backend that stops working after a panic may return `Default` without
    /// evaluating anything; it must offer a way to find out.
    fn execute(&self, len: usize, work: W) -> W::Output;
}

/// The range of block `index` when `0..len` is split into `blocks` contiguous
/// blocks. Their sizes differ in one position at most; with more blocks than
/// positions, the last ones are empty.
#[inline]
pub fn block(len: usize, blocks: usize, index: usize) -> Range<usize> {
    debug_assert!(index < blocks);
    let (size, extra) = (len / blocks, len % blocks);
    let start = index * size + index.min(extra);
    start..start + size + usize::from(index < extra)
}

/// A [`Work`] made of two closures. See [`work_fn`].
#[derive(Clone, Copy, Debug)]
pub struct WorkFn<R, M> {
    run: R,
    merge: M,
}

/// Builds a [`Work`] from the closures of [`Work::run`] and [`Work::merge`].
pub fn work_fn<O, R, M>(run: R, merge: M) -> WorkFn<R, M>
where
    O: Default,
    R: Fn(Range<usize>) -> O,
    M: Fn(O, O) -> O,
{
    WorkFn { run, merge }
}

impl<O, R, M> Work for WorkFn<R, M>
where
    O: Default,
    R: Fn(Range<usize>) -> O,
    M: Fn(O, O) -> O,
{
    type Output = O;

    #[inline]
    fn run(&self, range: Range<usize>) -> O {
        (self.run)(range)
    }

    #[inline]
    fn merge(&self, left: O, right: O) -> O {
        (self.merge)(left, right)
    }
}

/// Independent tasks, one per position, that leave their results themselves.
///
/// The type does not depend on what the tasks do, so a function can ask for an
/// executor of them ([`TaskExecutor`]) without naming its closures. The price
/// is a virtual call per task: they should be worth it.
#[derive(Clone, Copy)]
pub struct Tasks<'a>(&'a (dyn Fn(usize) + Sync));

impl Work for Tasks<'_> {
    type Output = ();

    fn run(&self, range: Range<usize>) {
        range.for_each(self.0);
    }

    fn merge(&self, (): (), (): ()) {}
}

/// An executor of [`Tasks`].
pub trait TaskExecutor: for<'a> Executor<Tasks<'a>> {}

impl<X: for<'a> Executor<Tasks<'a>>> TaskExecutor for X {}

/// Runs `task` on every one of `parts` on `exec`, in any order. The parts are
/// usually pieces of a buffer to fill, so nothing has to be merged afterwards.
///
/// If `exec` stops working after a panic, some parts may be left untouched.
pub fn for_each_part<T: Send>(
    exec: &impl TaskExecutor,
    parts: impl IntoIterator<Item = T>,
    task: impl Fn(T) + Sync,
) {
    // Each one is taken once: the locks are never contended.
    let parts: Vec<_> = parts.into_iter().map(|p| Mutex::new(Some(p))).collect();
    let run = |index: usize| {
        let part = parts[index]
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(part) = part {
            task(part);
        }
    };
    exec.execute(parts.len(), Tasks(&run));
}

/// The work [`assert_contract`] runs: lists the positions it evaluates.
#[derive(Clone, Copy, Debug)]
pub struct Positions;

impl Work for Positions {
    type Output = Vec<usize>;

    fn run(&self, range: Range<usize>) -> Vec<usize> {
        range.collect()
    }

    fn merge(&self, mut left: Vec<usize>, right: Vec<usize>) -> Vec<usize> {
        left.extend(right);
        left
    }
}

/// Checks the contract of [`Executor::execute`], for the tests of the backends:
/// every position is evaluated once and merged in order, also with fewer
/// positions than threads and with none.
///
/// # Panics
///
/// If `exec` breaks the contract.
pub fn assert_contract(exec: &impl Executor<Positions>) {
    for len in (0..70).chain([127, 128, 1000]) {
        let positions = exec.execute(len, Positions);
        assert!(
            positions.iter().copied().eq(0..len),
            "0..{len} was evaluated as {positions:?}"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_cover_every_position_in_order_and_are_balanced() {
        for blocks in 1..20 {
            for len in 0..100 {
                let ranges: Vec<_> = (0..blocks).map(|i| block(len, blocks, i)).collect();
                assert!(ranges.iter().cloned().flatten().eq(0..len));
                let sizes = ranges.iter().map(ExactSizeIterator::len);
                let (min, max) = (sizes.clone().min(), sizes.max());
                assert!(max.unwrap() - min.unwrap() <= 1, "{ranges:?}");
            }
        }
    }

    /// Runs the blocks one after the other, from the last one.
    struct Backwards;

    impl<W: Work> Executor<W> for Backwards {
        fn execute(&self, len: usize, work: W) -> W::Output {
            (0..3).rev().fold(W::Output::default(), |right, index| {
                work.merge(work.run(block(len, 3, index)), right)
            })
        }
    }

    #[test]
    fn every_part_is_visited_once() {
        let mut buffer = [0; 100];
        let parts = buffer.chunks_mut(7).enumerate();
        for_each_part(&Backwards, parts, |(index, part)| {
            part.iter_mut().for_each(|slot| *slot += index + 1);
        });
        assert!(buffer.iter().enumerate().all(|(i, &v)| v == i / 7 + 1));
    }
}
