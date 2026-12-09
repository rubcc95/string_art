//! Minimal parallel executor built on `std::thread`.
//!
//! [`ThreadsExec`] keeps a small pool of OS threads alive and hands each
//! `for_each` call one buffer per worker, in the same way as
//! `string_art_rayon`, but without pulling a dependency or a work-stealing
//! scheduler:
//!
//! * The caller thread runs one of the batches while the pool threads run the
//!   rest, so `workers()` threads do all the work (there is no extra waiting
//!   thread).
//! * A call publishes its state (a [`Call`] on the caller's stack) and bumps a
//!   generation counter; the workers run their batch, count their completion
//!   and wake the caller. No locks, no queues, no allocations.
//! * Workers yield briefly waiting for the next call and then park. Yield is
//!   cheaper than a futex wake-up when consecutive steps are close, but unlike
//!   busy-spinning it does not compete with the caller on CPUs with SMT.
//!
//! The intended use is a plain `main` that runs one computation:
//!
//! ```
//! use string_art_executor::Executor;
//! use string_art_threads::ThreadsExec;
//!
//! let exec = ThreadsExec::auto();
//! let mut buffers = vec![0usize; exec.threads()];
//! exec.for_each(&mut buffers, |index, buffer: &mut usize| *buffer = index);
//! assert_eq!(buffers[0], 0);
//! ```
//!
//! # Limitations
//!
//! [`Executor::for_each`] blocks. A single executor does not support reentrant
//! calls (calling `for_each` on the same executor from inside one of its own
//! tasks): they would wait for a pool that is already busy waiting for the
//! caller, so they panic instead of deadlocking. Concurrent calls from
//! different threads are serialized: the second caller yields until the first
//! one finishes.
//!
//! On wasm there is nothing to assume: [`ThreadsExec::auto`] reads
//! `std::thread::available_parallelism` and the pool spawns the threads the
//! platform reports. Targets without thread support (for example
//! `wasm32-unknown-unknown` without WASI threads) report one CPU, so `auto`
//! falls back to a single inline worker; `new` with more threads panics with a
//! clear message. An application with its own wasm thread pool (like gpui)
//! should keep using its own executor.
//!
//! # Safety
//!
//! The pool shares borrowed buffers and work with its threads. All the
//! `unsafe` is confined to this module and rests on a single invariant: **a
//! worker never touches the published [`Call`] after publishing its
//! completion**. The caller writes the call, publishes its pointer and a new
//! generation with `Release`, and does not free the stack `Call` until
//! `done == total` is observed with `Acquire`, so:
//!
//! * A worker that observes the new generation sees the call and the buffers
//!   published for it (release/acquire on the generation).
//! * Seeing `done == total` publishes every worker's buffer writes (the
//!   release sequence of the `done` counter).
//! * [`DoneGuard`] reads `total` and clones `waiter` *before* its `fetch_add`,
//!   and the panic flag is stored before it too. After a worker publishes its
//!   completion it only touches its local clone, so the caller can free the
//!   stack as soon as it observes `done == total`: there is no use-after-free
//!   window.

#![deny(unsafe_op_in_unsafe_fn)]
#![forbid(missing_docs)]

use std::cell::Cell;
use std::hint::spin_loop;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::ptr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering};
use std::thread::{self, JoinHandle, Thread};
use std::time::{Duration, Instant};

use string_art_executor::{Executor, Work};

/// Rounds a worker yields while waiting for the next generation.
///
/// Yielding instead of busy-spinning keeps the pool from competing with the
/// caller for CPU time when there are more workers than physical cores, which
/// is the common case on CPUs with SMT.
const WORKER_YIELD_ROUNDS: usize = 32;

/// How long the caller waits for the workers before parking.
const CALLER_IDLE: Duration = Duration::from_micros(50);

/// Spin iterations between `Instant` reads while waiting.
const SPIN_CHUNK: usize = 64;

/// A cache-line sized wrapper, to keep the hot counters out of each other's
/// line.
#[repr(align(64))]
struct Padded<T>(T);

/// State of one `for_each` call, living on the caller's stack.
///
/// Workers access it through the pointer published in [`Shared`], but only
/// until they publish their completion ([`DoneGuard`]): the last access of
/// each participant is its `fetch_add` on `done`.
struct Call {
    /// Monomorphized trampoline that calls `Work::run` for this `T`/`W`.
    run: unsafe fn(*const (), *mut (), usize),
    /// `*const W`, read-only for every worker.
    work: *const (),
    /// Base of the `&mut [T]`, split by index with `stride`.
    buffers: *mut (),
    /// `size_of::<T>()`.
    stride: usize,
    /// Participants that finished, the caller's batch included.
    done: Padded<AtomicUsize>,
    /// Number of participants: one batch per worker, the caller included.
    total: usize,
    /// Thread that waits: woken by the last participant.
    waiter: Thread,
    /// Set by a worker that panicked; the caller resumes after waiting.
    panicked: AtomicBool,
}

/// State shared with the worker threads.
///
/// `Send + Sync` by construction: atomics and a published raw pointer only,
/// nothing to lock.
struct Shared {
    /// Incremented by the caller once a call is published.
    generation: Padded<AtomicUsize>,
    /// The published call. Null until the first `for_each`.
    call: AtomicPtr<Call>,
    /// Set on drop so the workers leave their loop.
    stop: AtomicBool,
    /// Held by the caller while a call is in flight, so two threads never
    /// publish at the same time. Not an OS lock: contenders yield.
    dispatch: AtomicBool,
}

thread_local! {
    /// Pool whose `for_each` this thread is currently inside. The workers set
    /// it for their whole life; the caller only while dispatching. Entering
    /// the same pool twice from the same thread would wait for a pool that is
    /// already busy waiting for the caller, so it panics instead.
    static INSIDE_POOL: Cell<*const Shared> = const { Cell::new(ptr::null()) };
}

/// Pool and synchronization state.
struct Inner {
    shared: Arc<Shared>,
    workers: usize,
    /// Handle of each worker, for `unpark`.
    threads: Vec<Thread>,
    /// Spawn handles, joined on drop.
    joins: Vec<JoinHandle<()>>,
}

impl Inner {
    fn stop_workers(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        for thread in &self.threads {
            thread.unpark();
        }
        for join in self.joins.drain(..) {
            let _ = join.join();
        }
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.stop_workers();
    }
}

/// Marks the current thread as inside a pool until dropped, and panics if the
/// thread is already inside the same pool.
struct Enter {
    previous: *const Shared,
}

impl Enter {
    fn new(pool: &Shared) -> Self {
        let pool = pool as *const Shared;
        let previous = INSIDE_POOL.with(|inside| {
            assert!(
                inside.get() != pool,
                "for_each on an executor from inside one of its own tasks would \
                 wait for a pool that is already busy waiting for this thread; \
                 use a different executor"
            );
            inside.replace(pool)
        });
        Self { previous }
    }
}

impl Drop for Enter {
    fn drop(&mut self) {
        INSIDE_POOL.with(|inside| inside.set(self.previous));
    }
}

/// Serializes calls: at most one `for_each` may publish a call at a time.
///
/// Not an OS lock: a contender yields until the gate is free.
struct Gate<'a> {
    flag: &'a AtomicBool,
    /// Keeps the thread-local of the pool set until the gate is released.
    _entered: Enter,
}

impl<'a> Gate<'a> {
    fn acquire(shared: &'a Shared) -> Self {
        let enter = Enter::new(shared);
        while shared.dispatch.swap(true, Ordering::Acquire) {
            thread::yield_now();
        }
        Self {
            flag: &shared.dispatch,
            _entered: enter,
        }
    }
}

impl Drop for Gate<'_> {
    fn drop(&mut self) {
        self.flag.store(false, Ordering::Release);
        // `Enter` restores the thread-local when it drops right after.
    }
}

/// Parallel executor backed by a fixed pool of `std::thread` workers.
///
/// Cloning is cheap: all clones share the same pool.
///
/// ```no_run
/// use string_art_threads::ThreadsExec;
///
/// // One worker per available CPU.
/// let exec = ThreadsExec::auto();
/// // Or a fixed number.
/// let exec = ThreadsExec::new(4);
/// ```
pub struct ThreadsExec {
    inner: Arc<Inner>,
}

impl Clone for ThreadsExec {
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl std::fmt::Debug for ThreadsExec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThreadsExec")
            .field("workers", &self.inner.workers)
            .finish()
    }
}

impl ThreadsExec {
    /// Pool with `threads` workers. `0` is treated as `1`.
    ///
    /// # Panics
    ///
    /// Panics if an OS thread cannot be spawned, for example on a platform
    /// without thread support.
    pub fn new(threads: usize) -> Self {
        let workers = threads.max(1);

        let shared = Arc::new(Shared {
            generation: Padded(AtomicUsize::new(0)),
            call: AtomicPtr::new(ptr::null_mut()),
            stop: AtomicBool::new(false),
            dispatch: AtomicBool::new(false),
        });

        let mut inner = Inner {
            shared: Arc::clone(&shared),
            workers,
            threads: Vec::new(),
            joins: Vec::new(),
        };

        // The caller runs one batch, so only `workers - 1` threads are needed.
        for index in 1..workers {
            let worker_shared = Arc::clone(&shared);
            // `std::thread::Builder::spawn` panics inside std on platforms
            // without thread support; catch it and panic with our own message.
            let spawned = catch_unwind(AssertUnwindSafe(|| {
                thread::Builder::new()
                    .name(format!("string-art-{index}"))
                    .spawn(move || worker(worker_shared, index))
            }));

            match spawned {
                Ok(Ok(join)) => {
                    inner.threads.push(join.thread().clone());
                    inner.joins.push(join);
                }
                Ok(Err(error)) => {
                    // Do not leave the threads already started parked forever.
                    inner.stop_workers();
                    panic!("could not create the string_art thread pool: {error}");
                }
                Err(_) => {
                    inner.stop_workers();
                    panic!(
                        "could not create the string_art thread pool: this \
                         platform does not support threads"
                    );
                }
            }
        }

        Self {
            inner: Arc::new(inner),
        }
    }

    /// One worker per available CPU, as reported by
    /// [`std::thread::available_parallelism`].
    ///
    /// On platforms without thread support this may be `1` even if the
    /// hardware has more cores.
    pub fn auto() -> Self {
        let workers = thread::available_parallelism()
            .map(|cpus| cpus.get())
            .unwrap_or(1);
        Self::new(workers)
    }

    /// Number of batches a call must provide.
    pub fn threads(&self) -> usize {
        self.inner.workers
    }
}

impl Default for ThreadsExec {
    fn default() -> Self {
        Self::auto()
    }
}

impl<T, W> Executor<T, W> for ThreadsExec
where
    T: Send,
    W: Work<T> + Send + Sync,
{
    fn workers(&self) -> usize {
        self.inner.workers
    }

    fn for_each(&self, buffers: &mut [T], work: W) {
        let inner = &*self.inner;
        assert_eq!(
            buffers.len(),
            inner.workers,
            "for_each expects one buffer per worker: the index is the board batch",
        );

        // No parallelism possible: inline, without touching the pool.
        if inner.workers == 1 {
            let _entered = Enter::new(&inner.shared);
            work.run(0, &mut buffers[0]);
            return;
        }

        let gate = Gate::acquire(&inner.shared);

        // Per-call state, published to the workers. It lives on this stack and
        // may be freed as soon as every participant signals completion.
        let call = Call {
            run: run_erased::<T, W>,
            work: (&work as *const W).cast(),
            buffers: buffers.as_mut_ptr().cast(),
            stride: std::mem::size_of::<T>(),
            done: Padded(AtomicUsize::new(0)),
            total: inner.workers,
            waiter: thread::current(),
            panicked: AtomicBool::new(false),
        };

        // SAFETY: `call` stays alive until `done == total` below, and every
        // participant reports completion before that (`DoneGuard`, `Barrier`).
        inner
            .shared
            .call
            .store(&call as *const Call as *mut Call, Ordering::Release);
        inner.shared.generation.0.fetch_add(1, Ordering::Release);

        for thread in &inner.threads {
            thread.unpark();
        }

        let barrier = Barrier::new(&call);
        let caller_panic = catch_unwind(AssertUnwindSafe(|| work.run(0, &mut buffers[0])));
        drop(barrier);
        drop(gate);

        if let Err(payload) = caller_panic {
            resume_unwind(payload);
        }

        // The original message already went to the panic hook of the worker;
        // resume a generic one so the computation does not continue with a
        // silent partial result.
        if call.panicked.load(Ordering::Acquire) {
            resume_unwind(Box::new("a worker of the string_art pool panicked"));
        }
    }
}

/// Body of a worker thread.
fn worker(shared: Arc<Shared>, index: usize) {
    // The whole life of this thread runs inside the pool: a task that calls
    // this pool's `for_each` from this thread panics instead of deadlocking.
    INSIDE_POOL.with(|inside| inside.set(Arc::as_ptr(&shared)));

    let mut seen = 0usize;

    loop {
        if shared.stop.load(Ordering::Acquire) {
            return;
        }

        let generation = shared.generation.0.load(Ordering::Acquire);
        if generation == seen {
            // Yield for a while before sleeping: the next step usually arrives
            // within a few microseconds, but sleeping frees the CPU for the
            // caller on machines with more workers than physical cores.
            for _ in 0..WORKER_YIELD_ROUNDS {
                if shared.stop.load(Ordering::Relaxed)
                    || shared.generation.0.load(Ordering::Relaxed) != seen
                {
                    break;
                }
                thread::yield_now();
            }
            if shared.stop.load(Ordering::Acquire) {
                return;
            }
            if shared.generation.0.load(Ordering::Acquire) == seen {
                thread::park();
            }
            continue;
        }

        seen = generation;

        // SAFETY: the caller published this call for this generation and
        // cannot free it until every participant reports completion; the
        // workers never touch the call again after their own `fetch_add`.
        let call = unsafe { &*shared.call.load(Ordering::Acquire) };

        // The guard also reports completion if the work panics.
        let done = DoneGuard { call };
        let result = catch_unwind(AssertUnwindSafe(|| unsafe {
            // SAFETY: the caller published these pointers for this generation,
            // one buffer per worker. `index` is in `1..workers`, so the offset
            // stays inside `buffers`.
            (call.run)(
                call.work,
                call.buffers.cast::<u8>().add(index * call.stride).cast(),
                index,
            );
        }));

        if result.is_err() {
            // Store before publishing completion: the caller reads this flag
            // after observing `done == total`.
            call.panicked.store(true, Ordering::Relaxed);
        }

        drop(done);
    }
}

/// Reports that one participant finished its batch.
struct DoneGuard<'a> {
    call: &'a Call,
}

impl Drop for DoneGuard<'_> {
    fn drop(&mut self) {
        // Read and clone everything this worker needs *before* publishing
        // completion. The caller owns `Call` on its stack and can free it as
        // soon as it observes `done == total`, so the `fetch_add` must be this
        // guard's last access to the call: after it, only the local clone is
        // used.
        let total = self.call.total;
        let waiter = self.call.waiter.clone();
        if self.call.done.0.fetch_add(1, Ordering::AcqRel) + 1 == total {
            waiter.unpark();
        }
    }
}

/// Waits for every participant of one call and reports the caller's own
/// completion.
struct Barrier<'a> {
    call: &'a Call,
}

impl<'a> Barrier<'a> {
    fn new(call: &'a Call) -> Self {
        Self { call }
    }
}

impl Drop for Barrier<'_> {
    fn drop(&mut self) {
        // The caller's batch counts like any other one. Same shape as
        // `DoneGuard`: everything is read before the `fetch_add`.
        let total = self.call.total;
        let last = self.call.done.0.fetch_add(1, Ordering::AcqRel) + 1 == total;
        if last {
            return;
        }

        let deadline = Instant::now() + CALLER_IDLE;
        while self.call.done.0.load(Ordering::Acquire) < total {
            if Instant::now() >= deadline {
                thread::park();
            } else {
                for _ in 0..SPIN_CHUNK {
                    spin_loop();
                }
            }
        }
    }
}

/// Trampoline that restores the types erased in [`Call`].
///
/// # Safety
///
/// `work` must be a live `*const W` and `buffer` a live, exclusively borrowed
/// `*mut T` published by `for_each`, with `index` inside the buffer slice.
unsafe fn run_erased<T, W>(work: *const (), buffer: *mut (), index: usize)
where
    T: Send,
    W: Work<T> + Send + Sync,
{
    // SAFETY: guaranteed by the caller (see the function docs).
    let work = unsafe { &*work.cast::<W>() };
    // SAFETY: guaranteed by the caller (see the function docs).
    let buffer = unsafe { &mut *buffer.cast::<T>() };
    work.run(index, buffer);
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Noop;

    impl Work<usize> for Noop {
        fn run(&self, _: usize, _: &mut usize) {}
    }

    #[test]
    fn workers_is_at_least_one() {
        let exec = ThreadsExec::new(0);
        assert_eq!(exec.threads(), 1);
        assert_eq!(<ThreadsExec as Executor<usize, Noop>>::workers(&exec), 1);
    }

    #[test]
    fn runs_every_buffer() {
        let exec = ThreadsExec::new(4);
        let mut buffers = vec![0usize; exec.threads()];
        exec.for_each(&mut buffers, |index, buffer: &mut usize| {
            *buffer = index * 10
        });
        assert_eq!(buffers, [0, 10, 20, 30]);
    }

    #[test]
    fn reuses_the_pool() {
        let exec = ThreadsExec::new(4);
        let mut buffers = vec![0usize; exec.threads()];

        for _ in 0..1_000 {
            exec.for_each(&mut buffers, |_, buffer: &mut usize| *buffer += 1);
        }

        assert_eq!(buffers, [1_000; 4]);
    }

    #[test]
    fn accepts_borrowed_non_static_work() {
        let factor = 7usize;
        let exec = ThreadsExec::new(3);
        let mut buffers = vec![0usize; exec.threads()];
        exec.for_each(&mut buffers, |index, buffer: &mut usize| {
            *buffer = index * factor
        });
        assert_eq!(buffers, [0, 7, 14]);
    }

    #[test]
    fn caller_panic_propagates_and_pool_survives() {
        let exec = ThreadsExec::new(4);
        let mut buffers = vec![0usize; exec.threads()];

        let result = catch_unwind(AssertUnwindSafe(|| {
            exec.for_each(&mut buffers, |index, _: &mut usize| {
                if index == 0 {
                    panic!("caller boom");
                }
            });
        }));
        assert!(result.is_err());

        exec.for_each(&mut buffers, |index, buffer: &mut usize| *buffer = index);
        assert_eq!(buffers, [0, 1, 2, 3]);
    }

    #[test]
    fn worker_panic_propagates_and_pool_survives() {
        let exec = ThreadsExec::new(4);
        let mut buffers = vec![0usize; exec.threads()];

        let result = catch_unwind(AssertUnwindSafe(|| {
            exec.for_each(&mut buffers, |index, _: &mut usize| {
                if index == 2 {
                    panic!("worker boom");
                }
            });
        }));
        assert!(result.is_err());

        exec.for_each(&mut buffers, |index, buffer: &mut usize| *buffer = index);
        assert_eq!(buffers, [0, 1, 2, 3]);
    }

    #[test]
    fn concurrent_callers_are_serialized() {
        let exec = Arc::new(ThreadsExec::new(4));
        let mut callers = Vec::new();

        for _ in 0..4 {
            let exec = Arc::clone(&exec);
            callers.push(thread::spawn(move || {
                let mut buffers = vec![0usize; exec.threads()];
                for _ in 0..200 {
                    exec.for_each(&mut buffers, |index, buffer: &mut usize| *buffer += index);
                }
                buffers
            }));
        }

        for buffers in callers {
            assert_eq!(buffers.join().expect("caller crashed"), [0, 200, 400, 600]);
        }
    }

    #[test]
    fn panics_do_not_lose_completions() {
        let exec = ThreadsExec::new(8);

        for _ in 0..50 {
            let mut buffers = vec![0usize; exec.threads()];
            let result = catch_unwind(AssertUnwindSafe(|| {
                exec.for_each(&mut buffers, |index, _: &mut usize| {
                    if index % 2 == 0 {
                        panic!("boom");
                    }
                });
            }));
            assert!(result.is_err());
        }

        let mut buffers = vec![0usize; exec.threads()];
        exec.for_each(&mut buffers, |index, buffer: &mut usize| *buffer = index);
        assert_eq!(buffers, (0..8).collect::<Vec<_>>());
    }

    #[test]
    fn caller_reentrancy_panics_instead_of_deadlocking() {
        let exec = ThreadsExec::new(4);
        let mut buffers = vec![0usize; exec.threads()];

        let result = catch_unwind(AssertUnwindSafe(|| {
            exec.for_each(&mut buffers, |_, _: &mut usize| {
                let mut nested = vec![0usize; exec.threads()];
                exec.for_each(&mut nested, |_, _: &mut usize| {});
            });
        }));
        assert!(result.is_err());

        exec.for_each(&mut buffers, |index, buffer: &mut usize| *buffer = index);
        assert_eq!(buffers, [0, 1, 2, 3]);
    }

    #[test]
    fn worker_reentrancy_panics_instead_of_deadlocking() {
        let exec = ThreadsExec::new(4);
        let mut buffers = vec![0usize; exec.threads()];

        let result = catch_unwind(AssertUnwindSafe(|| {
            exec.for_each(&mut buffers, |index, _: &mut usize| {
                if index != 0 {
                    let mut nested = vec![0usize; exec.threads()];
                    exec.for_each(&mut nested, |_, _: &mut usize| {});
                }
            });
        }));
        assert!(result.is_err());

        exec.for_each(&mut buffers, |index, buffer: &mut usize| *buffer = index);
        assert_eq!(buffers, [0, 1, 2, 3]);
    }

    #[test]
    fn nesting_across_executors_is_allowed() {
        let outer = ThreadsExec::new(2);
        let inner = ThreadsExec::new(2);
        let mut outer_bufs = vec![0usize; outer.threads()];
        let inner_runs = Arc::new(AtomicUsize::new(0));

        outer.for_each(&mut outer_bufs, |_, buffer: &mut usize| {
            let mut nested = vec![0usize; inner.threads()];
            let inner_runs = Arc::clone(&inner_runs);
            inner.for_each(&mut nested, move |_, _: &mut usize| {
                inner_runs.fetch_add(1, Ordering::Relaxed);
            });
            *buffer += 1;
        });

        // Two outer participants, two inner participants each.
        assert_eq!(inner_runs.load(Ordering::Relaxed), 4);
        assert_eq!(outer_bufs, [1, 1]);
    }
}
