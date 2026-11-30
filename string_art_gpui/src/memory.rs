//! Global budget for the large allocations of the app.
//!
//! The big buffers (boards, prepared images, imported images) are reserved
//! with `try_reserve`, so the thread that builds them gets an error instead of
//! aborting when the allocator refuses. That alone is not enough: if one of
//! them fits but leaves the memory almost full, the next ordinary allocation
//! of any other thread (rendering, decoding, another tab) cannot fail
//! gracefully and aborts. On wasm every thread shares one linear memory, so
//! this is the usual way of running out.
//!
//! Every large buffer therefore takes a [`Lease`] of its size before it is
//! allocated, and the lease is only granted while the total stays under
//! [`limit`]. The rest of the memory is left for everything that cannot fail
//! gracefully.

use std::sync::atomic::{AtomicUsize, Ordering};

const MIB: usize = 1024 * 1024;
const GIB: usize = 1024 * MIB;

/// Budget used until [`init`] runs, and on wasm when the page does not report
/// the maximum of the memory: what fits in the old 1 GiB memory.
#[cfg(target_family = "wasm")]
const DEFAULT_LIMIT: usize = 640 * MIB;
/// On native the configurable sizes never get close; the limit only guards
/// against pathological inputs.
#[cfg(all(not(target_family = "wasm"), target_pointer_width = "64"))]
const DEFAULT_LIMIT: usize = 4 * GIB;
#[cfg(all(not(target_family = "wasm"), not(target_pointer_width = "64")))]
const DEFAULT_LIMIT: usize = GIB;

static GLOBAL: Budget = Budget::new(DEFAULT_LIMIT);

/// Sizes the global budget from what the browser granted. Call it once at
/// startup, on the main thread, before anything is leased.
///
/// `index.html` creates the shared memory with the largest maximum the
/// browser accepts (up to 4 GiB) and leaves it in `stringArtMemoryMax`.
#[cfg(target_family = "wasm")]
pub fn init() {
    use wasm_bindgen::JsValue;

    let global = js_sys::global();
    let number = |target: &JsValue, key: &str| {
        js_sys::Reflect::get(target, &JsValue::from_str(key))
            .ok()
            .and_then(|value| value.as_f64())
            .filter(|value| value.is_finite() && *value > 0.)
    };
    let memory_max = number(&global, "stringArtMemoryMax").map(|bytes| bytes as usize);
    // GiB of RAM, rounded and capped (at 8) by the browser. Chromium only.
    let device_gib = js_sys::Reflect::get(&global, &JsValue::from_str("navigator"))
        .ok()
        .and_then(|navigator| number(&navigator, "deviceMemory"));

    let limit = wasm_limit(memory_max, device_gib);
    GLOBAL.limit.store(limit, Ordering::Release);
}

/// Budget for a wasm memory of `memory_max` bytes on a device with
/// `device_gib` GiB of RAM, if known.
///
/// Growing the memory past what the device can hold gets the whole tab killed
/// by the browser, which cannot be caught, so the RAM caps the budget too.
#[cfg(any(target_family = "wasm", test))]
fn wasm_limit(memory_max: Option<usize>, device_gib: Option<f64>) -> usize {
    /// Share of the device RAM the large buffers may take.
    const DEVICE_SHARE: f64 = 0.5;
    /// Cap when the browser does not tell the RAM (Firefox, Safari).
    const UNKNOWN_DEVICE_CAP: usize = 1536 * MIB;
    /// Never below what the old 1 GiB memory allowed.
    const FLOOR: usize = 640 * MIB;
    /// Left out of the memory for gpui, wgpu, fonts, thread stacks and
    /// allocator fragmentation.
    const RESERVE: usize = 384 * MIB;

    let Some(memory_max) = memory_max else {
        return FLOOR;
    };
    let from_memory = memory_max.saturating_sub(RESERVE);
    let from_device = match device_gib {
        Some(gib) => (gib * DEVICE_SHARE * GIB as f64) as usize,
        None => UNKNOWN_DEVICE_CAP,
    };
    from_memory.min(from_device.max(FLOOR))
}

/// Native has no browser to ask; the default limit stays.
#[cfg(not(target_family = "wasm"))]
pub fn init() {}

/// Bytes the large buffers may hold at the same time.
pub fn limit() -> usize {
    GLOBAL.limit.load(Ordering::Acquire)
}

/// Reserves `bytes` of the global budget, or returns `None` if they do not fit.
pub fn try_lease(bytes: usize) -> Option<Lease<'static>> {
    GLOBAL.try_lease(bytes)
}

/// Bytes of the global budget not leased yet.
pub fn available() -> usize {
    GLOBAL.available()
}

/// `bytes` as whole mebibytes, rounded up, for messages.
pub fn format_mib(bytes: usize) -> String {
    format!("{} MB", bytes.div_ceil(MIB))
}

/// A byte counter with an upper bound.
pub struct Budget {
    /// Set once at startup by [`init`], before anything is leased.
    limit: AtomicUsize,
    used: AtomicUsize,
}

impl Budget {
    pub const fn new(limit: usize) -> Self {
        Self {
            limit: AtomicUsize::new(limit),
            used: AtomicUsize::new(0),
        }
    }

    pub fn try_lease(&self, bytes: usize) -> Option<Lease<'_>> {
        let limit = self.limit.load(Ordering::Acquire);
        let mut used = self.used.load(Ordering::Acquire);
        loop {
            let total = used.checked_add(bytes).filter(|&total| total <= limit)?;
            match self
                .used
                .compare_exchange_weak(used, total, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => {
                    return Some(Lease {
                        budget: self,
                        bytes,
                    });
                }
                Err(current) => used = current,
            }
        }
    }

    pub fn available(&self) -> usize {
        self.limit
            .load(Ordering::Acquire)
            .saturating_sub(self.used.load(Ordering::Acquire))
    }
}

/// Bytes taken from a [`Budget`]; they are returned when it is dropped.
///
/// The lease has to live as long as the buffer it accounts for, so it is
/// stored next to it.
#[must_use = "the bytes are returned as soon as the lease is dropped"]
pub struct Lease<'a> {
    budget: &'a Budget,
    bytes: usize,
}

impl Lease<'_> {
    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// Returns the bytes above `bytes`, after a temporary peak (decoding a
    /// large image, for example) has been released. Never grows the lease.
    pub fn shrink_to(&mut self, bytes: usize) {
        if bytes < self.bytes {
            self.budget
                .used
                .fetch_sub(self.bytes - bytes, Ordering::AcqRel);
            self.bytes = bytes;
        }
    }
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        self.budget.used.fetch_sub(self.bytes, Ordering::AcqRel);
    }
}

impl std::fmt::Debug for Lease<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lease").field("bytes", &self.bytes).finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wasm_limit_follows_the_memory_and_the_device() {
        // 4 GiB memory: capped by the RAM, or by the unknown-device cap.
        assert_eq!(wasm_limit(Some(4 * GIB), Some(8.)), 4 * GIB - 384 * MIB);
        assert_eq!(wasm_limit(Some(4 * GIB), Some(4.)), 2 * GIB);
        assert_eq!(wasm_limit(Some(4 * GIB), None), 1536 * MIB);
        // Low-RAM device: never below the old 1 GiB budget.
        assert_eq!(wasm_limit(Some(4 * GIB), Some(0.5)), 640 * MIB);
        // The browser only granted 1 GiB, or did not say.
        assert_eq!(wasm_limit(Some(GIB), Some(8.)), 640 * MIB);
        assert_eq!(wasm_limit(None, Some(8.)), 640 * MIB);
    }

    #[test]
    fn leases_up_to_the_limit_and_no_further() {
        let budget = Budget::new(100);
        let a = budget.try_lease(60).expect("fits");
        assert!(budget.try_lease(41).is_none());
        let b = budget.try_lease(40).expect("fits exactly");
        assert_eq!(budget.available(), 0);
        assert!(budget.try_lease(1).is_none());
        drop(a);
        assert_eq!(budget.available(), 60);
        drop(b);
        assert_eq!(budget.available(), 100);
    }

    #[test]
    fn overflowing_requests_are_refused() {
        let budget = Budget::new(100);
        let _a = budget.try_lease(10).unwrap();
        assert!(budget.try_lease(usize::MAX).is_none());
        assert_eq!(budget.available(), 90);
    }

    #[test]
    fn shrink_returns_the_difference_and_never_grows() {
        let budget = Budget::new(100);
        let mut lease = budget.try_lease(80).unwrap();
        lease.shrink_to(30);
        assert_eq!((lease.bytes(), budget.available()), (30, 70));
        lease.shrink_to(50);
        assert_eq!((lease.bytes(), budget.available()), (30, 70));
        drop(lease);
        assert_eq!(budget.available(), 100);
    }

    #[test]
    fn concurrent_leases_never_exceed_the_limit() {
        let budget = Budget::new(1000);
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    for _ in 0..10_000 {
                        if let Some(lease) = budget.try_lease(300) {
                            assert!(budget.available() <= 1000);
                            drop(lease);
                        }
                    }
                });
            }
        });
        assert_eq!(budget.available(), 1000);
    }
}
