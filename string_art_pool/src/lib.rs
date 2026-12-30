//! Lock-free batch thread pool for `string_art`.
//!
//! Combines the low-latency dispatch of `string_art_threads` with an extensible
//! [`IdleWork`] hook (used by `string_art_pool_tasks` to layer general
//! background tasks by composition) and `wasm_thread` support (including
//! `panic = "abort"`):
//!
//! * **Batches (`PoolExec::for_each`)**: a single persistent [`BatchSlot`]
//!   with cache-padded atomics (`crossbeam_utils::CachePadded`). No locks, no
//!   queue pushes, no heap allocations per call. The caller runs batch `0`
//!   directly and dynamically steals any remaining batches if helpers are busy
//!   or lost to a panic on wasm.
//! * **Idle hook ([`IdleWork`])**: monomorphized into `worker_loop` via
//!   [`Pool::with_idle`]. With `()` (the default), it compiles away completely.
//! * **Waking**: a `SeqCst` sleeping bitmask (`sleeping`) paired with
//!   per-worker `OnceLock<Thread>` handles (works on `wasm_thread`, where
//!   `JoinHandle::thread()` is unimplemented). When workers are already awake
//!   during a burst of steps, `for_each` performs zero `unpark()` calls.
//! * **Completion**: pool-thread callers store their `worker_id` instead of
//!   cloning `std::thread::Thread`, so helpers never touch the `Thread`
//!   refcount on the hot path.
//!
//! Zero `Mutex`, zero `Condvar`.

#![deny(unsafe_op_in_unsafe_fn)]

pub mod guard;

use std::cell::{Cell, UnsafeCell};
use std::hint::spin_loop;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::Thread;

use crossbeam_utils::CachePadded;
use string_art_executor::{Executor, Work};

#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
use std::thread;
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
use wasm_thread as thread;

/// Yield rounds a worker performs before going to sleep.
#[cfg(not(target_family = "wasm"))]
const WORKER_YIELD_ROUNDS: usize = 32;
/// Spin iterations a worker performs on wasm (`yield_now` is a no-op there).
#[cfg(target_family = "wasm")]
const WORKER_SPIN_ROUNDS: usize = 256;

/// How long the caller spins waiting for helpers before parking (native).
#[cfg(not(target_family = "wasm"))]
const CALLER_IDLE: std::time::Duration = std::time::Duration::from_micros(50);
/// Fixed spin iterations between checks (native: between `Instant` reads;
/// wasm: total spin before parking, avoiding JS calls to `performance.now()`).
const SPIN_CHUNK: usize = 64;
#[cfg(target_family = "wasm")]
const WASM_CALLER_SPIN_ROUNDS: usize = 32;

/// Sentinel `waiter_id` indicating the caller is an external thread (not a
/// worker owned by this pool).
const EXTERNAL_WAITER: usize = usize::MAX;

/// Bit inside [`BatchSlot::done`] set when the caller itself panicked/aborted
/// under `panic = "abort"`, telling the last surviving helper to release the
/// [`BatchSlot::gate`].
const ABORT_BIT: usize = 1 << (usize::BITS - 1);
const COUNT_MASK: usize = ABORT_BIT - 1;

/// Extra work that pool workers may run whenever no batch is active.
///
/// Injected into `worker_loop` via [`Pool::with_idle`] and monomorphized:
/// `()` compiles away completely.
pub trait IdleWork: Send + Sync + 'static {
    /// Returns whether idle work is currently pending, read with `order`.
    fn has_work(&self, order: Ordering) -> bool;

    /// Attempts to run one unit of idle work. Returns `true` if work was run.
    fn try_run(&self) -> bool;
}

impl IdleWork for () {
    #[inline(always)]
    fn has_work(&self, _: Ordering) -> bool {
        false
    }

    #[inline(always)]
    fn try_run(&self) -> bool {
        false
    }
}

type BatchFn = unsafe fn(*const (), *mut (), usize);

thread_local! {
    /// Owning pool pointer and worker index, set once when a worker starts.
    static WORKER_CTX: Cell<Option<(*const Shared, usize)>> = const { Cell::new(None) };

    /// Pool whose `for_each` batch this thread is currently executing.
    /// Reentering `for_each` on the same pool from inside one of its own
    /// batches would deadlock on `gate`, so we panic instead.
    static INSIDE_BATCH: Cell<*const Shared> = const { Cell::new(std::ptr::null()) };
}

/// Marks the current thread as executing a batch of `pool` until dropped.
struct BatchEnter {
    prev: *const Shared,
}

impl BatchEnter {
    #[inline]
    fn new(pool: *const Shared) -> Self {
        let prev = INSIDE_BATCH.with(|inside| inside.replace(pool));
        Self { prev }
    }
}

impl Drop for BatchEnter {
    #[inline]
    fn drop(&mut self) {
        INSIDE_BATCH.with(|inside| inside.set(self.prev));
    }
}

/// Persistent single-slot state for the active `for_each` call.
///
/// The holder of [`BatchSlot::gate`] has exclusive write access to the
/// non-atomic fields until it publishes `next.store(1, SeqCst)`. Participants
/// only read those fields after claiming an index `index < total` from `next`,
/// and never touch any field of `BatchSlot` after their own `fetch_add` on
/// `done`.
struct BatchSlot {
    /// Next batch index to claim. Idle when `>= total`.
    /// Published as `1` because the caller executes batch `0` directly.
    next: CachePadded<AtomicUsize>,
    /// Number of finished (or abandoned) batches, with [`ABORT_BIT`] in the MSB
    /// if the caller aborted mid-call.
    done: CachePadded<AtomicUsize>,
    /// Raised if any participant panicked during the current call.
    panicked: AtomicBool,
    /// Held while a `for_each` call owns this slot.
    gate: AtomicBool,
    /// Total number of batches in a call (`== workers`).
    total: usize,
    /// Monomorphized trampoline restoring `T` and `W`.
    run: UnsafeCell<Option<BatchFn>>,
    /// `*const W` on the caller's stack.
    work: UnsafeCell<*const ()>,
    /// `*mut T` base of the slice on the caller's stack.
    bufs: UnsafeCell<*mut ()>,
    /// `size_of::<T>()`.
    stride: UnsafeCell<usize>,
    /// Pool worker index of the caller, or [`EXTERNAL_WAITER`].
    waiter_id: UnsafeCell<usize>,
    /// Cloned handle when the caller is not a worker of this pool.
    external_waiter: UnsafeCell<Option<Thread>>,
}

// SAFETY: Access to the `UnsafeCell` fields is synchronized by `gate` and the
// release/acquire handshake on `next` and `done`.
unsafe impl Send for BatchSlot {}
unsafe impl Sync for BatchSlot {}

impl BatchSlot {
    fn new(total: usize) -> Self {
        Self {
            next: CachePadded::new(AtomicUsize::new(total)),
            done: CachePadded::new(AtomicUsize::new(0)),
            panicked: AtomicBool::new(false),
            gate: AtomicBool::new(false),
            total,
            run: UnsafeCell::new(None),
            work: UnsafeCell::new(std::ptr::null()),
            bufs: UnsafeCell::new(std::ptr::null_mut()),
            stride: UnsafeCell::new(0),
            waiter_id: UnsafeCell::new(EXTERNAL_WAITER),
            external_waiter: UnsafeCell::new(None),
        }
    }
}

/// Shared state owned by [`Pool`], every [`PoolExec`], and every worker.
struct Shared {
    batch: BatchSlot,
    /// Bitset of workers preparing to park or currently parked (1 bit/worker).
    sleeping: Box<[CachePadded<AtomicU64>]>,
    /// Registered `std::thread::Thread` handle of each worker, populated once
    /// when the worker starts (avoids `wasm_thread::JoinHandle::thread()`).
    threads: Box<[OnceLock<Thread>]>,
}

impl Shared {
    fn new(workers: usize) -> Self {
        let words = workers.div_ceil(64).max(1);
        let sleeping = (0..words)
            .map(|_| CachePadded::new(AtomicU64::new(0)))
            .collect();
        let threads = (0..workers).map(|_| OnceLock::new()).collect();
        Self {
            batch: BatchSlot::new(workers),
            sleeping,
            threads,
        }
    }

    #[inline]
    fn has_work<W: IdleWork>(&self, idle: &W, order: Ordering) -> bool {
        self.batch.next.load(order) < self.batch.total || idle.has_work(order)
    }

    #[inline]
    fn set_sleeping(&self, id: usize) {
        let word = id / 64;
        let bit = 1u64 << (id % 64);
        self.sleeping[word].fetch_or(bit, Ordering::SeqCst);
    }

    #[inline]
    fn clear_sleeping(&self, id: usize) {
        let word = id / 64;
        let bit = 1u64 << (id % 64);
        self.sleeping[word].fetch_and(!bit, Ordering::Relaxed);
    }

    /// Wakes every worker whose sleeping bit is currently set.
    ///
    /// Performs zero `swap`/`unpark` calls when all workers are already awake.
    #[inline]
    fn wake_all_sleeping(&self) {
        for (word_idx, word) in self.sleeping.iter().enumerate() {
            if word.load(Ordering::SeqCst) == 0 {
                continue;
            }
            let mut mask = word.swap(0, Ordering::AcqRel);
            while mask != 0 {
                let tz = mask.trailing_zeros() as usize;
                mask &= mask - 1;
                let id = word_idx * 64 + tz;
                if let Some(t) = self.threads.get(id).and_then(OnceLock::get) {
                    t.unpark();
                }
            }
        }
    }

    /// Wakes at most one sleeping worker.
    #[inline]
    fn wake_one_sleeping(&self) {
        for (word_idx, word) in self.sleeping.iter().enumerate() {
            loop {
                let mask = word.load(Ordering::SeqCst);
                if mask == 0 {
                    break;
                }
                let bit = mask & mask.wrapping_neg();
                if word.fetch_and(!bit, Ordering::AcqRel) & bit != 0 {
                    let id = word_idx * 64 + bit.trailing_zeros() as usize;
                    if let Some(t) = self.threads.get(id).and_then(OnceLock::get) {
                        t.unpark();
                        return;
                    }
                }
            }
        }
    }
}

/// Handle to the worker threads of the pool.
///
/// Cloning is cheap: every clone shares the same underlying workers.
/// Threads live for the lifetime of the process (matching the web worker
/// lifecycle on wasm).
#[derive(Clone)]
pub struct Pool {
    shared: Arc<Shared>,
    workers: usize,
}

impl Default for Pool {
    fn default() -> Self {
        Self::new()
    }
}

impl Pool {
    /// Starts one worker thread per available CPU.
    ///
    /// On wasm, one CPU is left free for the thread serving the page.
    pub fn new() -> Self {
        let cpus = thread::available_parallelism().map_or(1, |n| n.get());
        let workers = if cfg!(target_family = "wasm") {
            cpus.saturating_sub(1).max(1)
        } else {
            cpus
        };
        Self::with_workers(workers)
    }

    /// Starts a pool with `workers` threads (minimum `1`).
    pub fn with_workers(workers: usize) -> Self {
        Self::with_idle(workers, Arc::new(()))
    }

    /// Starts a pool with `workers` threads (minimum `1`) that run `idle`
    /// whenever no batch is active.
    pub fn with_idle<W: IdleWork>(workers: usize, idle: Arc<W>) -> Self {
        let workers = workers.max(1);
        let shared = Arc::new(Shared::new(workers));
        for id in 0..workers {
            let shared = Arc::clone(&shared);
            let idle = Arc::clone(&idle);
            let _ = thread::Builder::new()
                .name(format!("string-art-{id}"))
                .spawn(move || worker_loop(shared, idle, id));
        }
        Self { shared, workers }
    }

    /// Number of worker threads in this pool.
    #[inline]
    pub fn workers(&self) -> usize {
        self.workers
    }

    /// Wakes at most one sleeping worker. Intended for [`IdleWork`] wrappers
    /// after publishing new idle work (preceded by a `SeqCst` fence).
    #[inline]
    pub fn wake_one_sleeping(&self) {
        self.shared.wake_one_sleeping();
    }

    /// Creates a [`PoolExec`] sharing these workers, with its own isolated
    /// [`PoolExec::is_poisoned`] flag.
    pub fn executor(&self) -> PoolExec {
        PoolExec {
            shared: Arc::clone(&self.shared),
            poisoned: Arc::new(AtomicBool::new(false)),
        }
    }
}

/// [`Executor`] backed by a [`Pool`].
///
/// Each computation gets its own `PoolExec` so a panicking batch only poisons
/// that computation while the pool continues serving every other task.
#[derive(Clone)]
pub struct PoolExec {
    shared: Arc<Shared>,
    poisoned: Arc<AtomicBool>,
}

impl PoolExec {
    /// Whether a batch panicked on this executor. Once raised, subsequent
    /// `for_each` calls return immediately.
    #[inline]
    pub fn is_poisoned(&self) -> bool {
        self.poisoned.load(Ordering::Acquire)
    }
}

/// Worker main loop: prioritizes batches over idle work, spins/yields briefly
/// before parking, and uses the `SeqCst` sleeping bitmask to avoid lost
/// wakeups.
fn worker_loop<W: IdleWork>(shared: Arc<Shared>, idle: Arc<W>, id: usize) {
    let _ = shared.threads[id].set(std::thread::current());
    WORKER_CTX.with(|ctx| ctx.set(Some((Arc::as_ptr(&shared), id))));

    loop {
        if run_batches::<false>(&shared) {
            continue;
        }
        if idle.try_run() {
            continue;
        }

        // Brief wait before parking so consecutive `for_each` steps avoid
        // futex/unpark overhead.
        if wait_briefly(&shared, &*idle) {
            continue;
        }

        shared.set_sleeping(id);
        if shared.has_work(&*idle, Ordering::SeqCst) {
            shared.clear_sleeping(id);
            continue;
        }
        std::thread::park();
        shared.clear_sleeping(id);
    }
}

#[inline]
fn wait_briefly<W: IdleWork>(shared: &Shared, idle: &W) -> bool {
    #[cfg(not(target_family = "wasm"))]
    {
        for _ in 0..WORKER_YIELD_ROUNDS {
            if shared.has_work(idle, Ordering::Relaxed) {
                return true;
            }
            std::thread::yield_now();
        }
        false
    }
    #[cfg(target_family = "wasm")]
    {
        for _ in 0..WORKER_SPIN_ROUNDS {
            if shared.has_work(idle, Ordering::Relaxed) {
                return true;
            }
            spin_loop();
        }
        false
    }
}

/// Claims and runs batches from the active [`BatchSlot`] until none remain.
/// Returns `true` if at least one batch was claimed.
///
/// When `AS_CALLER` is `true`, the current thread owns `gate` and is stealing
/// remaining batches of its own `for_each` call: on `panic = "abort"` it runs
/// [`caller_abort_cleanup`] so `gate` is released, and it never unparks
/// itself.
#[inline]
fn run_batches<const AS_CALLER: bool>(shared: &Shared) -> bool {
    let total = shared.batch.total;
    let pool_ptr: *const Shared = shared;
    let mut ran = false;

    loop {
        if shared.batch.next.load(Ordering::Relaxed) >= total {
            return ran;
        }
        let index = shared.batch.next.fetch_add(1, Ordering::Acquire);
        if index >= total {
            return ran;
        }
        ran = true;

        // Helpers read waiter info BEFORE completing the batch so they never
        // touch `BatchSlot` after `done.fetch_add`.
        let waiter = if AS_CALLER {
            Waiter::None
        } else {
            read_waiter(shared)
        };

        if shared.batch.panicked.load(Ordering::Relaxed) {
            if AS_CALLER {
                shared.batch.done.fetch_add(1, Ordering::AcqRel);
            } else {
                complete_batch(shared, total, &waiter);
            }
            continue;
        }

        // SAFETY: we exclusively claimed `index < total`. The caller keeps
        // `work` and `bufs` alive until `done == total` (or until abort).
        let (run, work, buf) = unsafe {
            let run = (*shared.batch.run.get()).unwrap_unchecked();
            let work = *shared.batch.work.get();
            let stride = *shared.batch.stride.get();
            let buf = (*shared.batch.bufs.get()).cast::<u8>().add(index * stride);
            (run, work, buf.cast())
        };

        let on_panic = || {
            shared.batch.panicked.store(true, Ordering::Relaxed);
            if AS_CALLER {
                #[cfg(panic = "abort")]
                caller_abort_cleanup(shared);
                #[cfg(panic = "unwind")]
                shared.batch.done.fetch_add(1, Ordering::AcqRel);
            } else {
                complete_batch(shared, total, &waiter);
            }
        };
        let res = {
            let _enter = BatchEnter::new(pool_ptr);
            guard::guarded(on_panic, || unsafe { run(work, buf, index) })
        };
        if res.is_ok() {
            if AS_CALLER {
                shared.batch.done.fetch_add(1, Ordering::AcqRel);
            } else {
                complete_batch(shared, total, &waiter);
            }
        }
    }
}

enum Waiter {
    None,
    Pool(usize),
    External(Option<Thread>),
}

#[inline]
fn read_waiter(shared: &Shared) -> Waiter {
    // SAFETY: read only while we hold a claimed batch (`index < total`).
    let waiter_id = unsafe { *shared.batch.waiter_id.get() };
    if waiter_id == EXTERNAL_WAITER {
        Waiter::External(unsafe { (*shared.batch.external_waiter.get()).clone() })
    } else {
        Waiter::Pool(waiter_id)
    }
}

#[inline]
fn complete_batch(shared: &Shared, total: usize, waiter: &Waiter) {
    // `AcqRel` publishes buffer writes to the caller and orders against
    // `ABORT_BIT`. Nothing in `BatchSlot` is touched after this line.
    let new_val = shared.batch.done.fetch_add(1, Ordering::AcqRel) + 1;
    if (new_val & COUNT_MASK) != total {
        return;
    }
    if (new_val & ABORT_BIT) != 0 {
        // The caller aborted (under `panic = "abort"`): release the gate so
        // future `for_each` calls can proceed.
        shared.batch.gate.store(false, Ordering::Release);
        return;
    }
    match waiter {
        Waiter::None | Waiter::External(None) => {}
        Waiter::Pool(id) => {
            if let Some(t) = shared.threads.get(*id).and_then(OnceLock::get) {
                t.unpark();
            }
        }
        Waiter::External(Some(t)) => t.unpark(),
    }
}

/// Completes the caller's active batch (and any remaining unclaimed batches)
/// if the caller itself panicked under `panic = "abort"`.
#[cfg(panic = "abort")]
fn caller_abort_cleanup(shared: &Shared) {
    let total = shared.batch.total;
    shared.batch.panicked.store(true, Ordering::Relaxed);
    let prev_next = shared.batch.next.swap(total, Ordering::AcqRel);
    let unclaimed = total.saturating_sub(prev_next);
    // Account for the caller's active batch (1) plus every batch nobody claimed.
    let delta = ABORT_BIT + 1 + unclaimed;
    let prev_done = shared.batch.done.fetch_add(delta, Ordering::AcqRel);
    if ((prev_done + 1 + unclaimed) & COUNT_MASK) == total {
        shared.batch.gate.store(false, Ordering::Release);
    }
}

#[inline]
fn wait_for_done(shared: &Shared, total: usize) {
    #[cfg(not(target_family = "wasm"))]
    {
        let deadline = std::time::Instant::now() + CALLER_IDLE;
        while (shared.batch.done.load(Ordering::Acquire) & COUNT_MASK) < total {
            if std::time::Instant::now() >= deadline {
                std::thread::park();
            } else {
                for _ in 0..SPIN_CHUNK {
                    spin_loop();
                }
            }
        }
    }
    #[cfg(target_family = "wasm")]
    {
        let mut spins = 0usize;
        while (shared.batch.done.load(Ordering::Acquire) & COUNT_MASK) < total {
            if spins >= WASM_CALLER_SPIN_ROUNDS {
                std::thread::park();
            } else {
                spins += 1;
                for _ in 0..SPIN_CHUNK {
                    spin_loop();
                }
            }
        }
    }
}

/// Releases [`BatchSlot::gate`] when the caller exits `for_each`.
struct GateGuard<'a>(&'a AtomicBool);

impl Drop for GateGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Monomorphized trampoline calling `W::run(index, &mut buffers[index])`.
unsafe fn run_erased<T, W>(work: *const (), buf: *mut (), index: usize)
where
    T: Send,
    W: Work<T> + Send + Sync,
{
    let work = unsafe { &*work.cast::<W>() };
    let buf = unsafe { &mut *buf.cast::<T>() };
    work.run(index, buf);
}

impl<T, W> Executor<T, W> for PoolExec
where
    T: Send,
    W: Work<T> + Send + Sync,
{
    #[inline]
    fn workers(&self) -> usize {
        self.shared.batch.total
    }

    fn for_each(&self, bufs: &mut [T], work: W) {
        let shared = &*self.shared;
        let total = shared.batch.total;
        assert_eq!(
            bufs.len(),
            total,
            "for_each expects one buffer per worker: the index is the board batch"
        );

        let pool_ptr = Arc::as_ptr(&self.shared);
        assert!(
            INSIDE_BATCH.with(Cell::get) != pool_ptr,
            "for_each on a Pool from inside one of its own batches would \
             deadlock; use a different pool"
        );

        if self.is_poisoned() {
            return;
        }

        // Single-worker fast path: run inline without touching the slot.
        if total == 1 {
            let on_panic = || self.poisoned.store(true, Ordering::Release);
            let res = {
                let _enter = BatchEnter::new(pool_ptr);
                guard::guarded(on_panic, || work.run(0, &mut bufs[0]))
            };
            if res.is_err() {
                #[cfg(panic = "unwind")]
                std::panic::resume_unwind(Box::new("a PoolExec batch panicked"));
            }
            return;
        }

        // Acquire the single BatchSlot. Instead of spinning idly when another
        // `for_each` owns the slot, help execute its batches.
        while shared
            .batch
            .gate
            .compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed)
            .is_err()
        {
            if !run_batches::<false>(shared) {
                #[cfg(not(target_family = "wasm"))]
                std::thread::yield_now();
                #[cfg(target_family = "wasm")]
                spin_loop();
            }
        }
        let gate = GateGuard(&shared.batch.gate);

        // Identify the caller: zero-cost worker index if inside this pool,
        // cloned `Thread` handle only for external callers.
        let caller_id = WORKER_CTX.with(|ctx| match ctx.get() {
            Some((ptr, id)) if ptr == pool_ptr => id,
            _ => EXTERNAL_WAITER,
        });

        // SAFETY: we hold `gate`, so no other caller or helper can read/write
        // these fields until `next.store(1, SeqCst)` below.
        unsafe {
            *shared.batch.run.get() = Some(run_erased::<T, W>);
            *shared.batch.work.get() = (&raw const work).cast();
            *shared.batch.bufs.get() = bufs.as_mut_ptr().cast();
            *shared.batch.stride.get() = size_of::<T>();
            *shared.batch.waiter_id.get() = caller_id;
            *shared.batch.external_waiter.get() = if caller_id == EXTERNAL_WAITER {
                Some(std::thread::current())
            } else {
                None
            };
        }
        shared.batch.panicked.store(false, Ordering::Relaxed);
        shared.batch.done.store(0, Ordering::Relaxed);

        // Publish batches `1..total` for helpers; caller takes batch `0`.
        shared.batch.next.store(1, Ordering::SeqCst);
        shared.wake_all_sleeping();

        // Execute batch `0` on the caller thread.
        let batch0_res = {
            let on_panic = || {
                shared.batch.panicked.store(true, Ordering::Relaxed);
                #[cfg(panic = "abort")]
                caller_abort_cleanup(shared);
            };
            let _enter = BatchEnter::new(pool_ptr);
            guard::guarded(on_panic, || work.run(0, &mut bufs[0]))
        };
        let _ = batch0_res;
        shared.batch.done.fetch_add(1, Ordering::AcqRel);

        // Steal any remaining batches if helpers are busy, starting up, or
        // died under `panic = "abort"`.
        run_batches::<true>(shared);

        wait_for_done(shared, total);

        // Clear external handle before releasing the gate so it drops promptly.
        if caller_id == EXTERNAL_WAITER {
            unsafe { *shared.batch.external_waiter.get() = None };
        }

        let panicked = shared.batch.panicked.load(Ordering::Acquire);
        drop(gate);

        if panicked {
            self.poisoned.store(true, Ordering::Release);
            #[cfg(panic = "unwind")]
            std::panic::resume_unwind(Box::new("a PoolExec batch panicked"));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    use super::*;

    const WORKERS: usize = 4;

    #[test]
    fn every_batch_runs_once() {
        let exec = Pool::with_workers(WORKERS).executor();
        let mut bufs = vec![usize::MAX; WORKERS];
        for _ in 0..1_000 {
            bufs.fill(usize::MAX);
            exec.for_each(&mut bufs, |index, buf: &mut usize| {
                assert_eq!(*buf, usize::MAX, "batch {index} ran twice");
                *buf = index;
            });
            assert!(bufs.iter().enumerate().all(|(i, &b)| i == b), "{bufs:?}");
        }
    }

    #[test]
    fn a_panicking_batch_poisons_and_the_pool_survives() {
        let pool = Pool::with_workers(WORKERS);
        let exec = pool.executor();
        let mut bufs = vec![0usize; WORKERS];
        let panicked = catch_unwind(AssertUnwindSafe(|| {
            exec.for_each(&mut bufs, |index, _: &mut usize| {
                assert_ne!(index, WORKERS - 1, "batch boom");
            });
        }))
        .is_err();
        assert!(panicked && exec.is_poisoned());

        exec.for_each(&mut bufs, |_, buf: &mut usize| *buf = 1);
        assert!(bufs.iter().all(|&b| b == 0));

        let fresh = pool.executor();
        for _ in 0..100 {
            fresh.for_each(&mut bufs, |_, buf: &mut usize| *buf += 1);
        }
        assert!(!fresh.is_poisoned());
        assert!(bufs.iter().all(|&count| count == 100), "{bufs:?}");
    }

    #[test]
    fn caller_panic_propagates_and_pool_survives() {
        let pool = Pool::with_workers(WORKERS);
        let exec = pool.executor();
        let mut bufs = vec![0usize; WORKERS];
        let panicked = catch_unwind(AssertUnwindSafe(|| {
            exec.for_each(&mut bufs, |index, _: &mut usize| {
                assert_ne!(index, 0, "caller boom");
            });
        }))
        .is_err();
        assert!(panicked && exec.is_poisoned());

        let fresh = pool.executor();
        fresh.for_each(&mut bufs, |index, buf: &mut usize| *buf = index + 1);
        assert!(bufs.iter().enumerate().all(|(i, &b)| b == i + 1));
    }

    #[test]
    fn concurrent_for_each_from_multiple_callers() {
        let pool = Pool::with_workers(WORKERS);
        let mut handles = Vec::new();
        for _ in 0..4 {
            let exec = pool.executor();
            handles.push(std::thread::spawn(move || {
                let mut bufs = vec![0usize; WORKERS];
                for _ in 0..200 {
                    exec.for_each(&mut bufs, |index, buf: &mut usize| *buf += index);
                }
                bufs
            }));
        }
        for handle in handles {
            assert_eq!(handle.join().unwrap(), [0, 200, 400, 600]);
        }
    }

    #[test]
    fn reentrant_for_each_panics_instead_of_deadlocking() {
        let pool = Pool::with_workers(WORKERS);
        let exec = pool.executor();
        let mut bufs = vec![0usize; WORKERS];
        let panicked = catch_unwind(AssertUnwindSafe(|| {
            exec.for_each(&mut bufs, |_, _: &mut usize| {
                let mut nested = vec![0usize; WORKERS];
                exec.for_each(&mut nested, |_, _: &mut usize| {});
            });
        }))
        .is_err();
        assert!(panicked && exec.is_poisoned());

        let fresh = pool.executor();
        fresh.for_each(&mut bufs, |index, buf: &mut usize| *buf = index);
        assert_eq!(bufs, [0, 1, 2, 3]);
    }

    #[test]
    fn nesting_across_different_pools_is_allowed() {
        let outer = Pool::with_workers(2).executor();
        let inner = Pool::with_workers(2).executor();
        let mut outer_bufs = vec![0usize; 2];
        let inner_runs = Arc::new(AtomicUsize::new(0));

        outer.for_each(&mut outer_bufs, |_, buf: &mut usize| {
            let mut nested = vec![0usize; 2];
            let inner_runs = Arc::clone(&inner_runs);
            inner.for_each(&mut nested, move |_, _: &mut usize| {
                inner_runs.fetch_add(1, Ordering::Relaxed);
            });
            *buf += 1;
        });

        assert_eq!(inner_runs.load(Ordering::Relaxed), 4);
        assert_eq!(outer_bufs, [1, 1]);
    }
}
