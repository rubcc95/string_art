//! Dispatch overhead of [`ThreadsExec`].
//!
//! It measures the cost of an `execute` with no work and with a small fixed
//! amount of work per batch. The first case shows the round trip of the pool
//! (publish, wake-up, completion); the second one shows how much of a real step
//! the dispatch represents.
//!
//! ```sh
//! cargo bench -p string_art_threads --bench dispatch
//! ```
//!
//! Environment:
//!
//! * `DISPATCH_WORKERS` — comma-separated worker counts (default: `2,4,8`).
//! * `DISPATCH_ITERS` — arithmetic iterations per batch (default: `500`).
//! * `DISPATCH_REPS` — calls per measurement (default: `5000`).

use std::ops::Range;
use std::time::Instant;

use string_art_executor::{Executor, Work};
use string_art_threads::ThreadsExec;

#[derive(Clone, Copy)]
struct Noop;

impl Work for Noop {
    type Output = usize;

    fn run(&self, _: Range<usize>) -> usize {
        0
    }

    fn merge(&self, left: usize, right: usize) -> usize {
        left ^ right
    }
}

#[derive(Clone, Copy)]
struct Busy(usize);

impl Work for Busy {
    type Output = usize;

    fn run(&self, range: Range<usize>) -> usize {
        let mut value = std::hint::black_box(range.start);
        for _ in 0..self.0 {
            value = value
                .wrapping_mul(6364136223846793005u64 as usize)
                .wrapping_add(1);
        }
        value
    }

    fn merge(&self, left: usize, right: usize) -> usize {
        left ^ right
    }
}

fn env_list(name: &str, default: &str) -> Vec<usize> {
    std::env::var(name)
        .unwrap_or_else(|_| default.to_string())
        .split(',')
        .filter_map(|item| item.trim().parse().ok())
        .collect()
}

fn env_usize(name: &str, default: usize) -> usize {
    std::env::var(name)
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .unwrap_or(default)
}

/// Runs `reps` calls and returns microseconds per call.
fn measure<W: Work<Output = usize> + Copy + Sync>(exec: &ThreadsExec, work: W, reps: usize) -> f64 {
    // Warm-up, so the pool is awake for the first batch.
    for _ in 0..100 {
        std::hint::black_box(exec.execute(exec.threads(), work));
    }

    let start = Instant::now();
    for _ in 0..reps {
        std::hint::black_box(exec.execute(exec.threads(), work));
    }
    let elapsed = start.elapsed().as_secs_f64();

    elapsed * 1e6 / reps as f64
}

fn main() {
    let workers = env_list("DISPATCH_WORKERS", "2,4,8");
    let iters = env_usize("DISPATCH_ITERS", 500);
    let reps = env_usize("DISPATCH_REPS", 5000).max(1);

    println!(
        "threads dispatch | {iters} arithmetic iterations per batch, {reps} calls\n\
         {:>8} {:>16} {:>16}",
        "workers", "no-op (us/call)", "busy (us/call)"
    );

    for count in workers {
        let exec = ThreadsExec::new(count);
        let noop = measure(&exec, Noop, reps);
        let busy = measure(&exec, Busy(iters), reps);
        println!("{:>8} {noop:>16.2} {busy:>16.2}", exec.threads());
    }
}
