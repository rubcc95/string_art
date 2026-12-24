//! The threads of the app and the [`Executor`] that computes on them.
//!
//! One set of threads runs everything outside the thread serving the window:
//! decoding, board building, the computations and the batches of their
//! searches. On the web that thread must never block, so every lock it can
//! touch goes through [`lock`].

use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{
    Arc, Condvar, Mutex, MutexGuard, PoisonError, TryLockError,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};

use string_art::{Executor, Work};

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
            // SAFETY: `for_each` built it and keeps its side of the contract.
            Job::Batches(batches) => unsafe {
                (batches.run)(&batches.shared, batches.bufs, batches.work)
            },
        }
    }
}

/// [`Executor`] on top of a [`Pool`].
///
/// `for_each` cannot run on the browser's main thread: the caller takes part
/// in the work and then waits.
#[derive(Clone)]
pub struct PoolExec {
    pool: Pool,
    /// Raised when a batch panics. The buffers of that call (and of any later
    /// one) are not trustworthy, so whoever owns the computation checks it.
    poisoned: Arc<AtomicBool>,
}

impl PoolExec {
    /// Whether a batch panicked. From then on `for_each` does nothing and the
    /// results of the computation must be discarded.
    pub fn is_poisoned(&self) -> bool {
        self.poisoned.load(Ordering::Acquire)
    }
}

/// An invitation to help with one `for_each`.
struct Batches {
    shared: Arc<Shared>,
    bufs: usize,
    work: usize,
    /// [`run_batches`] for the types of the call. A function pointer is
    /// `'static` whatever those types borrow.
    run: unsafe fn(&Shared, usize, usize),
}

/// State of one `for_each`, shared by the caller and the helper threads.
///
/// It lives in an `Arc` so a helper that only starts after the caller has
/// returned (all batches already taken) still finds it alive. The work and the
/// buffers, which live on the caller's stack, are only touched after claiming
/// a batch, and the caller does not return while a claimed batch is pending.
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
        // publishes what every batch wrote into its buffer.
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
/// `bufs` must point to `shared.total` elements of `T` and `work` to a `W`.
/// Both must stay alive, and the buffers unused by anyone else, until
/// `shared.done == shared.total`.
unsafe fn run_batches<T, W: Work<T>>(shared: &Shared, bufs: usize, work: usize) {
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

        // SAFETY: `index < total` was claimed by this thread only, so this is
        // the only reference to that buffer; the caller keeps both alive
        // until this batch is completed (see the function contract).
        let (work, buf) = unsafe { (&*(work as *const W), &mut *(bufs as *mut T).add(index)) };

        // On a panic `on_panic` completes the batch: with unwind right here,
        // with abort from the panic hook, before this thread dies. After that
        // the thread does not touch `work` or `buf` again.
        let on_panic = || {
            shared.panicked.store(true, Ordering::Relaxed);
            shared.complete();
        };
        if guard::guarded(on_panic, || work.run(index, buf)).is_ok() {
            shared.complete();
        }
    }
}

impl<T, W> Executor<T, W> for PoolExec
where
    T: Send,
    W: Work<T> + Send + Sync,
{
    #[inline]
    fn workers(&self) -> usize {
        self.pool.workers
    }

    fn for_each(&self, bufs: &mut [T], work: W) {
        debug_assert!(may_block(), "for_each blocks the caller");

        let total = self.pool.workers;
        assert_eq!(
            bufs.len(),
            total,
            "for_each expects one buffer per worker: the index is the board batch"
        );

        if self.is_poisoned() {
            return;
        }

        let shared = Arc::new(Shared {
            next: AtomicUsize::new(0),
            done: AtomicUsize::new(0),
            total,
            panicked: AtomicBool::new(false),
            waiter: std::thread::current(),
        });
        let bufs = bufs.as_mut_ptr() as usize;
        let work = &raw const work as usize;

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
                    bufs,
                    work,
                    run: run_batches::<T, W>,
                }));
            }
            drop(jobs);
            queue.ready.notify_all();
        }

        // SAFETY: this function does not return (and so keeps `work` and
        // `bufs` alive and untouched) until every batch is completed, here
        // and in the helpers.
        //
        // With abort, if a batch panics on this very thread, the thread dies
        // inside this call. Helpers still running a batch keep using `work`
        // and `bufs` on its stack; a dead thread's stack is never freed or
        // reused on wasm, so they stay valid, and the result is discarded
        // through the guard of whoever launched this computation.
        unsafe { run_batches::<T, W>(&shared, bufs, work) };
        shared.wait();

        if shared.panicked.load(Ordering::Acquire) {
            self.poisoned.store(true, Ordering::Release);
            // With unwind the panic goes on to the caller, as with any
            // executor. With abort the batch's thread is gone and the caller
            // checks `is_poisoned`.
            #[cfg(panic = "unwind")]
            std::panic::resume_unwind(Box::new("a PoolExec batch panicked"));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    const WORKERS: usize = 4;

    /// Every batch runs exactly once, with its own index.
    #[test]
    fn every_batch_runs_once() {
        let exec = Pool::with_workers(WORKERS).executor();
        let mut bufs = vec![usize::MAX; WORKERS];
        for _ in 0..500 {
            bufs.fill(usize::MAX);
            exec.for_each(&mut bufs, |index, buf: &mut usize| {
                assert_eq!(*buf, usize::MAX, "batch {index} ran twice");
                *buf = index;
            });
            assert!(bufs.iter().enumerate().all(|(i, &b)| i == b), "{bufs:?}");
        }
    }

    /// A panicking batch propagates to the caller, poisons the executor and
    /// leaves the pool working for the next one.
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

        // Poisoned: further calls do nothing.
        exec.for_each(&mut bufs, |_, buf: &mut usize| *buf = 1);
        assert!(bufs.iter().all(|&b| b == 0));

        let fresh = pool.executor();
        for _ in 0..50 {
            fresh.for_each(&mut bufs, |_, buf: &mut usize| *buf += 1);
        }
        assert!(!fresh.is_poisoned());
        assert!(bufs.iter().all(|&count| count == 50), "{bufs:?}");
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
            let mut bufs = vec![0usize; WORKERS];
            pool.executor()
                .for_each(&mut bufs, |index, buf: &mut usize| *buf = index + 1);
            let _ = tx.send(bufs);
        });
        let bufs = rx.recv_timeout(Duration::from_secs(10));
        drop(release);
        let bufs = bufs.expect("for_each waited for helpers that could not start");
        assert!(bufs.iter().enumerate().all(|(i, &b)| b == i + 1), "{bufs:?}");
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
