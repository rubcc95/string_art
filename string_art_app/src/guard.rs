//! Keeps a panic in background work from leaving anyone waiting for it.
//!
//! [`guarded`] runs a closure and guarantees that, if it panics, its
//! `on_panic` callback runs exactly once, on the panicking thread:
//!
//! * With `panic = "unwind"` (native) the panic is caught, `on_panic` runs and
//!   `guarded` returns [`Panicked`]. The thread keeps working.
//! * With `panic = "abort"` (wasm) nothing can stop the thread from dying, but
//!   the panic hook still runs on it before the abort. The hook walks the
//!   `guarded` calls active on that thread and runs their `on_panic`, so the
//!   code waiting for the work (a `for_each`, the main thread) is released
//!   instead of waiting forever. `guarded` itself never returns in that case.
//!
//! Panics outside any `guarded` call are not expected; they raise the flag
//! [`fatal`] reports so the UI can recommend restarting.
//!
//! The hook has to be installed once at startup with [`install_hook`].

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

/// The guarded closure panicked.
#[derive(Debug, Clone, Copy)]
pub struct Panicked;

static FATAL: AtomicBool = AtomicBool::new(false);

/// Whether a panic happened outside every [`guarded`] call. Something we do
/// not control (gpui, a dependency) may have lost a thread.
pub fn fatal() -> bool {
    FATAL.load(Ordering::Acquire)
}

/// Runs `f`. If it panics, `on_panic` runs once on this thread.
///
/// `on_panic` may run from inside the panic hook (with `panic = "abort"`), so
/// it must not take locks, allocate or panic: atomics and `Thread::unpark`
/// only.
#[cfg(panic = "unwind")]
pub fn guarded<R>(on_panic: impl Fn(), f: impl FnOnce() -> R) -> Result<R, Panicked> {
    use std::panic::{AssertUnwindSafe, catch_unwind};

    // Callers only keep state that the panic invalidates as a whole (a
    // half-built computation, a batch result), and they discard it.
    DEPTH.with(|depth| depth.set(depth.get() + 1));
    let result = catch_unwind(AssertUnwindSafe(f));
    DEPTH.with(|depth| depth.set(depth.get() - 1));
    result.map_err(|_| {
        on_panic();
        Panicked
    })
}

#[cfg(panic = "unwind")]
thread_local! {
    /// Number of `guarded` calls active on this thread. A panic with depth 0
    /// is not caught by us.
    static DEPTH: Cell<usize> = const { Cell::new(0) };
}

/// Runs `f`. If it panics, `on_panic` runs once on this thread.
///
/// `on_panic` runs from inside the panic hook, right before the thread
/// aborts, so it must not take locks, allocate or panic: atomics and
/// `Thread::unpark` only.
#[cfg(panic = "abort")]
pub fn guarded<R>(on_panic: impl Fn(), f: impl FnOnce() -> R) -> Result<R, Panicked> {
    let node = Node::new(&on_panic, TOP.get());
    TOP.set(&node);
    let result = f();
    // Only reached without a panic: with abort the thread never comes back.
    TOP.set(node.prev);
    Ok(result)
}

/// One active [`guarded`] call, kept on the stack of the thread running it.
/// They form a list from the innermost call to the outermost.
#[cfg(panic = "abort")]
struct Node {
    call: unsafe fn(*const ()),
    data: *const (),
    prev: *const Node,
}

#[cfg(panic = "abort")]
impl Node {
    fn new<F: Fn()>(on_panic: &F, prev: *const Node) -> Self {
        /// # Safety
        ///
        /// `data` must point to a live `F`.
        unsafe fn call<F: Fn()>(data: *const ()) {
            unsafe { (*data.cast::<F>())() }
        }
        Self {
            call: call::<F>,
            data: (on_panic as *const F).cast(),
            prev,
        }
    }
}

#[cfg(panic = "abort")]
thread_local! {
    /// Innermost active `guarded` call of this thread, or null.
    static TOP: Cell<*const Node> = const { Cell::new(std::ptr::null()) };
}

/// Installs the panic hook, chained before the existing one (which logs the
/// message). Call it once, at startup.
pub fn install_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        // Release the waiters first: logging allocates and calls into JS,
        // and must not be able to prevent it.
        on_panic_hook();
        previous(info);
    }));
}

#[cfg(panic = "unwind")]
fn on_panic_hook() {
    // `try_with`: the hook may run while the thread's locals are being
    // destroyed.
    let caught = DEPTH.try_with(Cell::get).unwrap_or(0) > 0;
    if !caught {
        FATAL.store(true, Ordering::Release);
    }
}

#[cfg(panic = "abort")]
fn on_panic_hook() {
    // Taken, not read: if an `on_panic` panicked anyway, the nested hook
    // would find the list empty instead of running it again.
    let mut node = TOP
        .try_with(|top| top.replace(std::ptr::null()))
        .unwrap_or(std::ptr::null());
    if node.is_null() {
        FATAL.store(true, Ordering::Release);
        return;
    }
    while !node.is_null() {
        // SAFETY: every node lives on this thread's stack inside its
        // `guarded` call, which has not returned: the thread is panicking
        // from within it and will abort without unwinding, so the frames
        // (and the `on_panic` closures they point to) are still intact.
        unsafe {
            let current = &*node;
            (current.call)(current.data);
            node = current.prev;
        }
    }
}

/// Awaits `task`, unless `crashed` is raised first, in which case it returns
/// `None`.
///
/// With `panic = "abort"`, a task whose thread dies never completes, so
/// awaiting it directly would hang the caller. The task's work raises
/// `crashed` from its `on_panic`; this polls the flag alongside the task.
/// With `panic = "unwind"` the task always completes and this is a plain
/// await.
pub async fn watch<T: 'static>(
    exec: &gpui::BackgroundExecutor,
    task: gpui::Task<T>,
    crashed: &AtomicBool,
) -> Option<T> {
    #[cfg(panic = "unwind")]
    {
        let _ = (exec, crashed);
        Some(task.await)
    }
    #[cfg(panic = "abort")]
    {
        use futures_lite::FutureExt as _;
        let poll = async {
            loop {
                exec.timer(CRASH_POLL).await;
                if crashed.load(Ordering::Acquire) {
                    return None;
                }
            }
        };
        async { Some(task.await) }.or(poll).await
    }
}

/// How often [`watch`] and the UI check for a dead thread.
pub const CRASH_POLL: std::time::Duration = std::time::Duration::from_millis(500);

#[cfg(all(test, panic = "unwind"))]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    #[test]
    fn a_panic_runs_on_panic_once_and_is_caught() {
        let calls = AtomicUsize::new(0);
        let result = guarded(
            || {
                calls.fetch_add(1, Ordering::Relaxed);
            },
            || -> u32 { panic!("boom") },
        );
        assert!(result.is_err());
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn without_a_panic_on_panic_does_not_run() {
        let calls = AtomicUsize::new(0);
        let result = guarded(
            || {
                calls.fetch_add(1, Ordering::Relaxed);
            },
            || 7,
        );
        assert_eq!(result.ok(), Some(7));
        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn nested_calls_only_notify_the_one_that_caught() {
        let outer = AtomicUsize::new(0);
        let inner = AtomicUsize::new(0);
        let result = guarded(
            || {
                outer.fetch_add(1, Ordering::Relaxed);
            },
            || {
                guarded(
                    || {
                        inner.fetch_add(1, Ordering::Relaxed);
                    },
                    || panic!("inner"),
                )
                .is_err()
            },
        );
        assert_eq!(result.ok(), Some(true));
        assert_eq!(inner.load(Ordering::Relaxed), 1);
        assert_eq!(outer.load(Ordering::Relaxed), 0);
    }
}
