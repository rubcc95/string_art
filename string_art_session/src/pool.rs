//! The threads of the app and the [`Executor`] that computes on them.
//!
//! One set of threads runs everything outside the thread serving the window:
//! decoding, board building, the computations and the batches of their
//! searches. On the web that thread must never block, so every lock it can
//! touch goes through [`lock`].

use std::cell::UnsafeCell;
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{
    Arc, Condvar, Mutex, MutexGuard, PoisonError, TryLockError,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use string_art::executor::{Executor, Work, block};

#[cfg(not(target_family = "wasm"))]
use std::thread;
#[cfg(target_family = "wasm")]
use wasm_thread as thread;

use crate::guard;

/// Locks `mutex` from any thread, including the browser's main one, where
/// waiting is a trap: there it spins. Only for critical sections of a few
/// instructions that cannot panic.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    loop {
        match mutex.try_lock() {
            Ok(guard) => return guard,
            Err(TryLockError::Poisoned(error)) => return error.into_inner(),
            Err(TryLockError::WouldBlock) => {}
        }
        // Only asked on contention: on the web it crosses into JS.
        if may_block() {
            return mutex.lock().unwrap_or_else(PoisonError::into_inner);
        }
        std::hint::spin_loop();
    }
}

/// Whether the current thread is allowed to wait.
fn may_block() -> bool {
    #[cfg(target_family = "wasm")]
    return thread::is_web_worker_thread();
    #[cfg(not(target_family = "wasm"))]
    true
}

enum Job {
    Task(Box<dyn FnOnce() + Send>),
    Batches(Batches),
}

struct Queue {
    jobs: Mutex<VecDeque<Job>>,
    ready: Condvar,
    /// Tasks waiting for a thread. Batches do not count: whoever queued them
    /// also runs them.
    tasks: AtomicUsize,
}

/// Handle to the threads of the app. They live as long as the process.
#[derive(Clone)]
pub struct Pool {
    queue: Arc<Queue>,
    workers: usize,
}

impl Default for Pool {
    fn default() -> Self {
        Self::new()
    }
}

impl Pool {
    /// Starts one thread per CPU. On the web, one CPU is left for the thread
    /// serving the page, and this must be called from it.
    pub fn new() -> Self {
        let cpus = thread::available_parallelism().map_or(1, |cpus| cpus.get());
        let workers = if cfg!(target_family = "wasm") {
            cpus.saturating_sub(1).max(1)
        } else {
            cpus
        };
        Self::with_workers(workers)
    }

    fn with_workers(workers: usize) -> Self {
        let queue = Arc::new(Queue {
            jobs: Mutex::new(VecDeque::new()),
            ready: Condvar::new(),
            tasks: AtomicUsize::new(0),
        });
        for index in 0..workers {
            let queue = queue.clone();
            // A thread that cannot start leaves the pool with the others.
            let _ = thread::Builder::new()
                .name(format!("string-art-{index}"))
                .spawn(move || work(&queue));
        }
        Self { queue, workers }
    }

    /// Runs `task` on the pool.
    pub fn spawn(&self, task: impl FnOnce() + Send + 'static) {
        self.queue.tasks.fetch_add(1, Ordering::Relaxed);
        lock(&self.queue.jobs).push_back(Job::Task(Box::new(task)));
        self.queue.ready.notify_one();
    }

    /// Whether some task is waiting for a thread. A long task asks to know
    /// when to step aside.
    pub(crate) fn is_contended(&self) -> bool {
        self.queue.tasks.load(Ordering::Relaxed) > 0
    }

    /// An executor on these threads, with its own
    /// [`PoolExec::is_poisoned`] flag. Every computation gets one, so a panic
    /// only discards the computation it happened in.
    pub fn executor(&self) -> PoolExec {
        PoolExec {
            pool: self.clone(),
            poisoned: Arc::new(AtomicBool::new(false)),
        }
    }
}

/// The life of one thread of the pool.
fn work(queue: &Queue) {
    loop {
        let job = {
            let mut jobs = lock(&queue.jobs);
            loop {
                if let Some(job) = jobs.pop_front() {
                    break job;
                }
                jobs = queue
                    .ready
                    .wait(jobs)
                    .unwrap_or_else(PoisonError::into_inner);
            }
        };
        match job {
            Job::Task(task) => {
                queue.tasks.fetch_sub(1, Ordering::Relaxed);
                // Tasks guard themselves; one that did not is reported by
                // `guard::fatal`, and the thread goes on.
                let _ = catch_unwind(AssertUnwindSafe(task));
            }
            // SAFETY: `execute` built it and keeps its side of the contract.
            Job::Batches(batches) => unsafe { (batches.run)(&batches.shared, batches.call) },
        }
    }
}

/// [`Executor`] on top of a [`Pool`].
///
/// `execute` cannot run on the browser's main thread: the caller takes part
/// in the work and then waits.
#[derive(Clone)]
pub struct PoolExec {
    pool: Pool,
    /// Raised when a batch panics. That call has no result (nor does any later
    /// one), so whoever owns the computation checks it.
    poisoned: Arc<AtomicBool>,
}

impl PoolExec {
    /// Whether a batch panicked. From then on `execute` returns `Default` and
    /// the results of the computation must be discarded.
    pub fn is_poisoned(&self) -> bool {
        self.poisoned.load(Ordering::Acquire)
    }
}

/// An invitation to help with one `execute`.
struct Batches {
    shared: Arc<Shared>,
    /// Address of the [`Call`].
    call: usize,
    /// [`run_batches`] for the type of the work. A function pointer is
    /// `'static` whatever that type borrows.
    run: unsafe fn(&Shared, usize),
}

/// The work of one `execute` and its partial results, on the caller's stack.
struct Call<W: Work> {
    work: W,
    len: usize,
    /// The result of every batch, written only by the thread that claimed it.
    partials: Vec<UnsafeCell<Option<W::Output>>>,
}

/// State of one `execute`, shared by the caller and the helper threads.
///
/// It lives in an `Arc` so a helper that only starts after the caller has
/// returned (all batches already taken) still finds it alive. The [`Call`],
/// which lives on the caller's stack, is only touched after claiming a batch,
/// and the caller does not return while a claimed batch is pending.
struct Shared {
    /// Next batch to claim. Grows past `total` once every batch is taken.
    next: AtomicUsize,
    /// Batches finished (or abandoned by a panic).
    done: AtomicUsize,
    total: usize,
    panicked: AtomicBool,
    waiter: std::thread::Thread,
}

impl Shared {
    /// Marks one claimed batch as finished. Lock-free: it also runs from the
    /// panic hook.
    fn complete(&self) {
        // `AcqRel` pairs with the `Acquire` of `wait`: seeing `done == total`
        // publishes the partial result of every batch.
        if self.done.fetch_add(1, Ordering::AcqRel) + 1 == self.total {
            self.waiter.unpark();
        }
    }

    /// Called by the caller once it cannot claim more batches.
    ///
    /// `unpark` leaves a token if the caller is not asleep yet, so a
    /// completion is never lost; `park` may also wake spuriously, hence the
    /// loop.
    fn wait(&self) {
        while self.done.load(Ordering::Acquire) < self.total {
            std::thread::park();
        }
    }
}

/// Claims and runs batches until none is left.
///
/// # Safety
///
/// `call` must be the address of a `Call<W>` with `shared.total` partials. It
/// must stay alive, and the partials unused by anyone else, until
/// `shared.done == shared.total`.
unsafe fn run_batches<W: Work>(shared: &Shared, call: usize) {
    loop {
        let index = shared.next.fetch_add(1, Ordering::Relaxed);
        if index >= shared.total {
            return;
        }

        // A batch after a panic is not run: the result is discarded anyway
        // and the same input could panic again (on wasm, killing another
        // thread). It is still completed so the caller is released.
        if shared.panicked.load(Ordering::Relaxed) {
            shared.complete();
            continue;
        }

        // SAFETY: the caller keeps it alive until this batch is completed (see
        // the function contract).
        let call = unsafe { &*(call as *const Call<W>) };

        // On a panic `on_panic` completes the batch: with unwind right here,
        // with abort from the panic hook, before this thread dies. After that
        // the thread does not touch `call` again.
        let on_panic = || {
            shared.panicked.store(true, Ordering::Relaxed);
            shared.complete();
        };
        let run = || {
            let output = call.work.run(block(call.len, shared.total, index));
            // SAFETY: this thread claimed `index`, so nobody else touches its
            // partial.
            unsafe { *call.partials[index].get() = Some(output) };
        };
        if guard::guarded(on_panic, run).is_ok() {
            shared.complete();
        }
    }
}

impl<W> Executor<W> for PoolExec
where
    W: Work + Sync,
    W::Output: Send,
{
    fn execute(&self, len: usize, work: W) -> W::Output {
        debug_assert!(may_block(), "execute blocks the caller");

        // One batch per worker, without empty ones.
        let total = self.pool.workers.min(len);
        if total == 0 || self.is_poisoned() {
            return W::Output::default();
        }

        let shared = Arc::new(Shared {
            next: AtomicUsize::new(0),
            done: AtomicUsize::new(0),
            total,
            panicked: AtomicBool::new(false),
            waiter: std::thread::current(),
        });
        let call = Call {
            work,
            len,
            partials: (0..total).map(|_| UnsafeCell::new(None)).collect(),
        };
        let address = &raw const call as usize;

        // The caller is one of the workers, so it asks for one helper less.
        // If no thread is free (all busy, or lost to a panic on wasm), the
        // caller ends up running every batch itself instead of waiting for
        // helpers that cannot start.
        if total > 1 {
            let queue = &self.pool.queue;
            let mut jobs = lock(&queue.jobs);
            for _ in 1..total {
                // To the front: these are short and someone waits for them,
                // while a task may take seconds. A helper that starts late
                // finds no batch left and only reads `shared`, which it
                // co-owns.
                jobs.push_front(Job::Batches(Batches {
                    shared: shared.clone(),
                    call: address,
                    run: run_batches::<W>,
                }));
            }
            drop(jobs);
            queue.ready.notify_all();
        }

        // SAFETY: this function does not return (and so keeps `call`
        // alive and untouched) until every batch is completed, here and in the
        // helpers.
        //
        // With abort, if a batch panics on this very thread, the thread dies
        // inside this call. Helpers still running a batch keep using `call`
        // on its stack; a dead thread's stack is never freed or reused on
        // wasm, so it stays valid, and the result is discarded
        // through the guard of whoever launched this computation.
        unsafe { run_batches::<W>(&shared, address) };
        shared.wait();

        if shared.panicked.load(Ordering::Acquire) {
            self.poisoned.store(true, Ordering::Release);
            // With unwind the panic goes on to the caller, as with any
            // executor. With abort the batch's thread is gone and the caller
            // checks `is_poisoned`.
            #[cfg(panic = "unwind")]
            std::panic::resume_unwind(Box::new("a PoolExec batch panicked"));
            #[cfg(panic = "abort")]
            return W::Output::default();
        }

        let Call { work, partials, .. } = call;
        partials
            .into_iter()
            .filter_map(UnsafeCell::into_inner)
            .reduce(|left, right| work.merge(left, right))
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use string_art::executor::{Positions, assert_contract, work_fn};

    use super::*;

    const WORKERS: usize = 4;

    #[test]
    fn keeps_the_contract() {
        let exec = Pool::with_workers(WORKERS).executor();
        for _ in 0..10 {
            assert_contract(&exec);
        }
    }

    /// A panicking batch propagates to the caller, poisons the executor and
    /// leaves the pool working for the next one.
    #[test]
    fn a_panicking_batch_poisons_and_the_pool_survives() {
        let pool = Pool::with_workers(WORKERS);
        let exec = pool.executor();
        let work = work_fn(
            |range| assert!(!range.contains(&(WORKERS - 1)), "batch boom"),
            |(), ()| (),
        );
        let panicked = catch_unwind(AssertUnwindSafe(|| exec.execute(WORKERS, work))).is_err();
        assert!(panicked && exec.is_poisoned());

        // Poisoned: further calls do nothing.
        assert!(exec.execute(100, Positions).is_empty());

        let fresh = pool.executor();
        assert_contract(&fresh);
        assert!(!fresh.is_poisoned());
    }

    /// The caller finishes the work itself when no thread is free.
    #[test]
    fn the_caller_runs_everything_when_the_pool_is_busy() {
        let pool = Pool::with_workers(WORKERS);
        let (release, wait) = mpsc::channel::<()>();
        let wait = Arc::new(Mutex::new(wait));
        for _ in 0..WORKERS {
            let wait = wait.clone();
            pool.spawn(move || {
                let _ = wait.lock().map(|wait| wait.recv());
            });
        }
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(pool.executor().execute(100, Positions));
        });
        let positions = rx.recv_timeout(Duration::from_secs(10));
        drop(release);
        let positions = positions.expect("execute waited for helpers that could not start");
        assert!(positions.into_iter().eq(0..100));
    }

    #[test]
    fn a_panicking_task_does_not_take_its_thread() {
        let pool = Pool::with_workers(1);
        pool.spawn(|| panic!("task boom"));
        let (tx, rx) = mpsc::channel();
        pool.spawn(move || {
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_secs(10))
            .expect("the only thread died");
    }
}
