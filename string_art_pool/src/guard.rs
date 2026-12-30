//! Panic guard for background work under both `panic = "unwind"` and
//! `panic = "abort"`.
//!
//! [`guarded`] runs a closure and guarantees that, if it panics, its
//! `on_panic` callback runs once on the panicking thread:
//!
//! * With `panic = "unwind"` (native) the panic is caught, `on_panic` runs and
//!   `guarded` returns [`Panicked`].
//! * With `panic = "abort"` (wasm) the panic hook walks the stack-linked list
//!   of active `guarded` frames on that thread and invokes their `on_panic`
//!   before the thread aborts.
//!
//! Install the hook once at startup with [`install_hook`] when using
//! `panic = "abort"`.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};

/// Marker returned when a guarded closure panicked under `panic = "unwind"`.
#[derive(Debug, Clone, Copy)]
pub struct Panicked;

static FATAL: AtomicBool = AtomicBool::new(false);

/// Whether a panic occurred outside every [`guarded`] call.
pub fn fatal() -> bool {
    FATAL.load(Ordering::Acquire)
}

/// Runs `f`. If it panics, `on_panic` runs once on this thread.
///
/// Under `panic = "abort"`, `on_panic` executes inside the panic hook, so it
/// must only use lock-free operations (atomics and `Thread::unpark`).
#[cfg(panic = "unwind")]
pub fn guarded<R>(on_panic: impl Fn(), f: impl FnOnce() -> R) -> Result<R, Panicked> {
    use std::panic::{AssertUnwindSafe, catch_unwind};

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
    static DEPTH: Cell<usize> = const { Cell::new(0) };
}

/// Runs `f`. If it panics, `on_panic` runs once from the panic hook before
/// aborting.
#[cfg(panic = "abort")]
pub fn guarded<R>(on_panic: impl Fn(), f: impl FnOnce() -> R) -> Result<R, Panicked> {
    let node = Node::new(&on_panic, TOP.get());
    TOP.set(&node);
    let result = f();
    TOP.set(node.prev);
    Ok(result)
}

#[cfg(panic = "abort")]
struct Node {
    call: unsafe fn(*const ()),
    data: *const (),
    prev: *const Node,
}

#[cfg(panic = "abort")]
impl Node {
    fn new<F: Fn()>(on_panic: &F, prev: *const Node) -> Self {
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
    static TOP: Cell<*const Node> = const { Cell::new(std::ptr::null()) };
}

/// Installs the panic hook, chained before the previous one.
pub fn install_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        on_panic_hook();
        previous(info);
    }));
}

#[cfg(panic = "unwind")]
fn on_panic_hook() {
    let caught = DEPTH.try_with(Cell::get).unwrap_or(0) > 0;
    if !caught {
        FATAL.store(true, Ordering::Release);
    }
}

#[cfg(panic = "abort")]
fn on_panic_hook() {
    let mut node = TOP
        .try_with(|top| top.replace(std::ptr::null()))
        .unwrap_or(std::ptr::null());
    if node.is_null() {
        FATAL.store(true, Ordering::Release);
        return;
    }
    while !node.is_null() {
        // SAFETY: each node lives on this thread's stack inside an active
        // `guarded` call that will abort without unwinding.
        unsafe {
            let current = &*node;
            (current.call)(current.data);
            node = current.prev;
        }
    }
}
