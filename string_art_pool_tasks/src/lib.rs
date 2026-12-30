//! Lock-free background task queue composed on top of [`string_art_pool`].
//!
//! [`TaskPool`] wraps a [`Pool`] with an [`IdleWork`] queue backed by
//! `concurrent_queue::ConcurrentQueue`, so workers run general background tasks
//! whenever no `for_each` batch is active, while keeping [`PoolExec`] identical
//! to the base crate.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use concurrent_queue::ConcurrentQueue;
use crossbeam_utils::CachePadded;
use string_art_pool::IdleWork;

pub use string_art_pool::{Pool, PoolExec, guard};

#[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
use std::thread;
#[cfg(all(target_family = "wasm", target_os = "unknown"))]
use wasm_thread as thread;

type Task = Box<dyn FnOnce() + Send>;

struct TaskQueue {
    tasks: ConcurrentQueue<Task>,
    /// Count of queued tasks; read on the worker hot loop so `tasks.pop()` is
    /// skipped completely when no tasks are waiting.
    pending: CachePadded<AtomicUsize>,
}

impl TaskQueue {
    fn new() -> Self {
        Self {
            tasks: ConcurrentQueue::unbounded(),
            pending: CachePadded::new(AtomicUsize::new(0)),
        }
    }
}

impl IdleWork for TaskQueue {
    #[inline]
    fn has_work(&self, order: Ordering) -> bool {
        self.pending.load(order) > 0
    }

    #[inline]
    fn try_run(&self) -> bool {
        if self.pending.load(Ordering::Acquire) == 0 {
            return false;
        }
        if let Ok(task) = self.tasks.pop() {
            self.pending.fetch_sub(1, Ordering::Relaxed);
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(task));
            true
        } else {
            false
        }
    }
}

/// Thread pool supporting both lock-free `for_each` batches (via [`PoolExec`])
/// and general background tasks (via [`Self::spawn`]).
#[derive(Clone)]
pub struct TaskPool {
    pool: Pool,
    queue: Arc<TaskQueue>,
}

impl Default for TaskPool {
    fn default() -> Self {
        Self::new()
    }
}

impl TaskPool {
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

    /// Starts a task pool with `workers` threads (minimum `1`).
    pub fn with_workers(workers: usize) -> Self {
        let queue = Arc::new(TaskQueue::new());
        let pool = Pool::with_idle(workers, Arc::clone(&queue));
        Self { pool, queue }
    }

    /// Number of worker threads in this pool.
    #[inline]
    pub fn workers(&self) -> usize {
        self.pool.workers()
    }

    /// Underlying batch [`Pool`].
    #[inline]
    pub fn pool(&self) -> &Pool {
        &self.pool
    }

    /// Enqueues a background task on the lock-free task queue.
    pub fn spawn(&self, task: impl FnOnce() + Send + 'static) {
        // Increment before push so a worker popping this task can never
        // observe `pending == 0` and underflow on `fetch_sub`.
        self.queue.pending.fetch_add(1, Ordering::Release);
        let _ = self.queue.tasks.push(Box::new(task));
        // Pairs with the worker's `SeqCst` sleeping bit + `has_work` check.
        std::sync::atomic::fence(Ordering::SeqCst);
        self.pool.wake_one_sleeping();
    }

    /// Whether at least one task is waiting in the queue.
    #[inline]
    pub fn is_contended(&self) -> bool {
        self.queue.pending.load(Ordering::Relaxed) > 0
    }

    /// Creates a [`PoolExec`] sharing these workers, with its own isolated
    /// [`PoolExec::is_poisoned`] flag.
    #[inline]
    pub fn executor(&self) -> PoolExec {
        self.pool.executor()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use string_art_executor::Executor;

    use super::*;

    const WORKERS: usize = 4;

    #[test]
    fn the_caller_runs_everything_when_the_pool_is_busy() {
        let pool = TaskPool::with_workers(WORKERS);
        let (release, wait) = mpsc::channel::<()>();
        let wait = Arc::new(std::sync::Mutex::new(wait));
        for _ in 0..WORKERS {
            let wait = wait.clone();
            pool.spawn(move || {
                let _ = wait.lock().map(|wait| wait.recv());
            });
        }
        let (tx, rx) = mpsc::channel();
        let pool_exec = pool.executor();
        std::thread::spawn(move || {
            let mut bufs = vec![0usize; WORKERS];
            pool_exec.for_each(&mut bufs, |index, buf: &mut usize| *buf = index + 1);
            let _ = tx.send(bufs);
        });
        let bufs = rx.recv_timeout(Duration::from_secs(10));
        drop(release);
        let bufs = bufs.expect("for_each waited for helpers that could not start");
        assert!(bufs.iter().enumerate().all(|(i, &b)| b == i + 1), "{bufs:?}");
    }

    #[test]
    fn a_panicking_task_does_not_take_its_thread() {
        let pool = TaskPool::with_workers(1);
        pool.spawn(|| panic!("task boom"));
        let (tx, rx) = mpsc::channel();
        pool.spawn(move || {
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_secs(10))
            .expect("the only thread died");
    }

    #[test]
    fn pool_worker_calling_for_each_uses_fast_waiter() {
        let pool = TaskPool::with_workers(WORKERS);
        let exec = pool.executor();
        let (tx, rx) = mpsc::channel();
        pool.spawn(move || {
            let mut bufs = vec![0usize; WORKERS];
            for _ in 0..200 {
                exec.for_each(&mut bufs, |index, buf: &mut usize| *buf += index + 1);
            }
            let _ = tx.send(bufs);
        });
        let bufs = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(bufs, [200, 400, 600, 800]);
    }

    #[test]
    fn concurrent_spawns_wake_multiple_sleeping_workers() {
        let pool = TaskPool::with_workers(WORKERS);
        // Let workers park.
        std::thread::sleep(Duration::from_millis(50));

        let barrier = Arc::new(std::sync::Barrier::new(WORKERS));
        let done = Arc::new(AtomicUsize::new(0));
        let mut spawners = Vec::new();
        for _ in 0..WORKERS {
            let pool = pool.clone();
            let barrier = Arc::clone(&barrier);
            let done = Arc::clone(&done);
            spawners.push(std::thread::spawn(move || {
                pool.spawn(move || {
                    // Only completes if all `WORKERS` threads are woken concurrently.
                    barrier.wait();
                    done.fetch_add(1, Ordering::AcqRel);
                });
            }));
        }
        for h in spawners {
            h.join().unwrap();
        }
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while done.load(Ordering::Acquire) < WORKERS {
            assert!(
                std::time::Instant::now() < deadline,
                "not all sleeping workers were woken"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}
