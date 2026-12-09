use gpui::BackgroundExecutor;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
use string_art::{Executor, Work};

use crate::guard;

/// [`Parallel`] backend on top of the gpui background pool.
///
/// `for_each` cannot run on the main thread: the caller takes part in the work
/// and then waits, with its pool thread occupied. On wasm, one more thread is
/// also left free for the thread serving the page.
#[derive(Clone)]
pub struct GpuiExec {
    exec: Arc<BackgroundExecutor>,
    workers: usize,
    /// Raised when a batch panics. The buffers of that call (and of any later
    /// one) are not trustworthy, so whoever owns the computation checks it.
    poisoned: Arc<AtomicBool>,
}

impl GpuiExec {
    pub fn new(exec: BackgroundExecutor) -> Self {
        // `workers` is set here: the trait requires it to be stable for the whole
        // life of the backend, and on wasm every query crosses into JS.
        //
        // On wasm, `BackgroundExecutor::num_cpus` delegates to `num_cpus::get()`,
        // which always returns 1 because it cannot read the system. The real value
        // is in `navigator.hardwareConcurrency`, which exposes
        // `wasm_thread::available_parallelism()`.
        //
        // On wasm, one more thread is left free for the thread serving the page.
        #[cfg(target_family = "wasm")]
        let workers = wasm_thread::available_parallelism()
            .map(|cpus| cpus.get().saturating_sub(1).max(1))
            .unwrap_or(1);
        #[cfg(not(target_family = "wasm"))]
        let workers = exec.num_cpus().max(1);

        Self {
            exec: Arc::new(exec),
            workers,
            poisoned: Arc::new(AtomicBool::new(false)),
        }
    }

    /// The same pool, with its own [`Self::is_poisoned`] flag. Every
    /// computation gets one, so a panic only discards the computation it
    /// happened in.
    pub fn fresh(&self) -> Self {
        Self {
            exec: self.exec.clone(),
            workers: self.workers,
            poisoned: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Number of batches the board must be split into.
    pub fn workers(&self) -> usize {
        self.workers
    }

    /// Whether a batch panicked. From then on `for_each` does nothing and the
    /// results of the computation must be discarded.
    pub fn is_poisoned(&self) -> bool {
        self.poisoned.load(Ordering::Acquire)
    }
}

/// State of one `for_each`, shared by the caller and the helper tasks.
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

impl<T, W> Executor<T, W> for GpuiExec
where
    T: Send,
    W: Work<T> + Send + Sync,
{
    #[inline]
    fn workers(&self) -> usize {
        self.workers
    }

    fn for_each(&self, bufs: &mut [T], work: W) {
        assert!(
            !self.exec.is_main_thread(),
            "GpuiExec::for_each blocks the caller and cannot run on the main \
             thread: launch it from a background task \
             (cx.background_executor().spawn(..))"
        );

        let total = self.workers;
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
        let bufs_addr = bufs.as_mut_ptr() as usize;
        let work_addr = &work as *const W as usize;

        // The caller is one of the workers, so it spawns one helper less. If
        // no pool thread is free (all busy, or lost to a panic on wasm), the
        // caller ends up running every batch itself instead of waiting for
        // helpers that cannot start.
        for _ in 1..total {
            let shared = shared.clone();
            self.exec
                .spawn(async move {
                    // SAFETY: the caller does not return (and so keeps `work`
                    // and `bufs` alive and untouched) until every batch is
                    // completed, and a helper only touches them after
                    // claiming a batch. A helper that starts late finds no
                    // batch left and only reads `shared`, which it co-owns.
                    unsafe { run_batches::<T, W>(&shared, bufs_addr, work_addr) }
                })
                .detach();
        }

        // SAFETY: same contract; `bufs` and `work` outlive the `wait` below.
        //
        // With abort, if a batch panics on this very thread, the thread dies
        // inside this call. Helpers still running a batch keep using `work`
        // and `bufs` on its stack; a dead thread's stack is never freed or
        // reused on wasm, so they stay valid, and the result is discarded
        // through the guard of whoever launched this computation.
        unsafe { run_batches::<T, W>(&shared, bufs_addr, work_addr) };
        shared.wait();

        if shared.panicked.load(Ordering::Acquire) {
            self.poisoned.store(true, Ordering::Release);
            // With unwind the panic goes on to the caller, as with any
            // executor. With abort the batch's thread is gone and the caller
            // checks `is_poisoned`.
            #[cfg(panic = "unwind")]
            std::panic::resume_unwind(Box::new("a GpuiExec batch panicked"));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::sync::{Arc, mpsc};
    use std::time::Duration;

    use super::GpuiExec;
    use gpui::{BackgroundExecutor, ThreadedDispatcher};
    use string_art::Executor;

    fn workers(par: &GpuiExec) -> usize {
        Executor::<usize, fn(usize, &mut usize)>::workers(par)
    }

    /// Cost of a `for_each` without work: dispatch of `workers` tasks and
    /// barrier.
    #[test]
    fn dispatch_overhead() {
        let exec = BackgroundExecutor::new(Arc::new(ThreadedDispatcher::new()));
        let par = GpuiExec::new(exec.clone());
        let (tx, rx) = mpsc::channel();

        exec.spawn(async move {
            let mut bufs = vec![0usize; workers(&par)];
            par.for_each(&mut bufs, |_, buf: &mut usize| *buf += 1); // warm-up

            const CALLS: usize = 1000;
            let start = std::time::Instant::now();
            for _ in 0..CALLS {
                par.for_each(&mut bufs, |_, buf: &mut usize| *buf += 1);
            }
            let per_call = start.elapsed().as_secs_f64() * 1e6 / CALLS as f64;
            let _ = tx.send((per_call, bufs));
        })
        .detach();

        let (per_call, bufs) = rx.recv().expect("the bench task crashed");
        assert!(bufs.iter().all(|&count| count == 1001), "{bufs:?}");
        println!("for_each no-op: {per_call:.1} µs/task");
    }

    /// Every batch runs exactly once, with its own index.
    #[test]
    fn every_batch_runs_once() {
        let exec = BackgroundExecutor::new(Arc::new(ThreadedDispatcher::new()));
        let par = GpuiExec::new(exec.clone());
        let (tx, rx) = mpsc::channel();

        exec.spawn(async move {
            let mut bufs = vec![usize::MAX; workers(&par)];
            for _ in 0..200 {
                bufs.fill(usize::MAX);
                par.for_each(&mut bufs, |index, buf: &mut usize| {
                    assert_eq!(*buf, usize::MAX, "batch {index} ran twice");
                    *buf = index;
                });
                assert!(bufs.iter().enumerate().all(|(i, &b)| i == b), "{bufs:?}");
            }
            let _ = tx.send(());
        })
        .detach();

        rx.recv_timeout(Duration::from_secs(30))
            .expect("for_each did not finish");
    }

    /// A panicking batch propagates to the caller, poisons the executor and
    /// leaves the pool working: a fresh executor on the same pool still runs.
    #[test]
    fn a_panicking_batch_poisons_and_the_pool_survives() {
        let exec = BackgroundExecutor::new(Arc::new(ThreadedDispatcher::new()));
        let par = GpuiExec::new(exec.clone());
        let (tx, rx) = mpsc::channel();

        exec.spawn(async move {
            let workers = workers(&par);
            let mut bufs = vec![0usize; workers];
            let panicked = catch_unwind(AssertUnwindSafe(|| {
                par.for_each(&mut bufs, |index, _: &mut usize| {
                    if index == workers - 1 {
                        panic!("batch boom");
                    }
                });
            }))
            .is_err();
            let poisoned = par.is_poisoned();

            // Poisoned: further calls do nothing.
            par.for_each(&mut bufs, |_, buf: &mut usize| *buf = 1);
            let skipped = bufs.iter().all(|&b| b == 0);

            let fresh = par.fresh();
            for _ in 0..50 {
                fresh.for_each(&mut bufs, |_, buf: &mut usize| *buf += 1);
            }
            let _ = tx.send((panicked, poisoned, skipped, fresh.is_poisoned(), bufs));
        })
        .detach();

        let (panicked, poisoned, skipped, fresh_poisoned, bufs) = rx
            .recv_timeout(Duration::from_secs(30))
            .expect("the pool hung after a panic");
        assert!(panicked && poisoned && skipped && !fresh_poisoned);
        assert!(bufs.iter().all(|&count| count == 50), "{bufs:?}");
    }

    /// The caller finishes the work itself when no pool thread is free.
    #[test]
    fn the_caller_runs_everything_when_the_pool_is_busy() {
        let exec = BackgroundExecutor::new(Arc::new(ThreadedDispatcher::new()));
        let par = GpuiExec::new(exec.clone());
        let threads = std::thread::available_parallelism().map_or(2, |n| n.get());
        let (release_tx, release_rx) = async_channel::unbounded::<()>();
        let (tx, rx) = mpsc::channel();

        // Block every pool thread but the one running the caller.
        for _ in 0..threads.saturating_sub(1) {
            let release = release_rx.clone();
            exec.spawn(async move {
                let _ = release.recv_blocking();
            })
            .detach();
        }
        std::thread::sleep(Duration::from_millis(100));

        exec.spawn(async move {
            let mut bufs = vec![0usize; workers(&par)];
            par.for_each(&mut bufs, |index, buf: &mut usize| *buf = index + 1);
            let _ = tx.send(bufs);
        })
        .detach();

        let result = rx.recv_timeout(Duration::from_secs(10));
        release_tx.close();
        let bufs = result.expect("for_each waited for helpers that could not start");
        assert!(
            bufs.iter().enumerate().all(|(i, &b)| b == i + 1),
            "{bufs:?}"
        );
    }
}
