//! A global allocator that counts allocations (a preview of chapter 21).

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

// ANCHOR: counting
pub struct Counting;

static ALLOCS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);

// SAFETY: we forward every call unchanged to the system allocator,
// which upholds GlobalAlloc's contract; we only add two counters.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Ordering::Relaxed);
        BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        // SAFETY: same contract as our caller's.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: same contract as our caller's.
        unsafe { System.dealloc(ptr, layout) }
    }
}

/// (allocations, bytes) since the program started.
pub fn counts() -> (usize, usize) {
    (ALLOCS.load(Ordering::Relaxed), BYTES.load(Ordering::Relaxed))
}
// ANCHOR_END: counting

/// Run `f` and report how many allocations it made.
pub fn measure<T>(label: &str, f: impl FnOnce() -> T) -> T {
    let (a0, b0) = counts();
    let out = f();
    let (a1, b1) = counts();
    println!("{label:<28} {:>6} allocations {:>9} bytes", a1 - a0, b1 - b0);
    out
}
