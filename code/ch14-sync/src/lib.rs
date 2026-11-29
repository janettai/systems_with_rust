//! A lock-free single-producer, single-consumer queue, testable under loom.

mod sync {
    #[cfg(loom)]
    pub(crate) use loom::cell::UnsafeCell;
    #[cfg(loom)]
    pub(crate) use loom::sync::atomic::{AtomicUsize, Ordering};

    #[cfg(not(loom))]
    pub(crate) use std::sync::atomic::{AtomicUsize, Ordering};

    /// std's UnsafeCell with loom's closure-based API, so the queue compiles both ways.
    #[cfg(not(loom))]
    pub(crate) struct UnsafeCell<T>(std::cell::UnsafeCell<T>);
    #[cfg(not(loom))]
    impl<T> UnsafeCell<T> {
        pub(crate) fn new(v: T) -> Self {
            UnsafeCell(std::cell::UnsafeCell::new(v))
        }
        pub(crate) fn with_mut<R>(&self, f: impl FnOnce(*mut T) -> R) -> R {
            f(self.0.get())
        }
    }
}

use std::mem::MaybeUninit;
use sync::{AtomicUsize, Ordering, UnsafeCell};

// ANCHOR: queue
/// Fixed-capacity queue for exactly one producer thread and one consumer thread.
///
/// `head` and `tail` count items ever popped / pushed (they only grow). Invariants:
/// - `head <= tail <= head + N`
/// - slots `head..tail` (mod N) hold initialized values; the others don't.
/// - only the producer writes `tail` and the slots in `tail..head+N`;
///   only the consumer writes `head` and reads the slots in `head..tail`.
pub struct Spsc<T, const N: usize> {
    slots: Box<[UnsafeCell<MaybeUninit<T>>]>,
    head: AtomicUsize,
    tail: AtomicUsize,
    publish: Ordering, // Release in the correct queue (see new_buggy)
    observe: Ordering, // Acquire in the correct queue
}

// SAFETY: the invariants above give each slot exactly one accessor at a time, and the
// Release/Acquire pairs on head/tail order the slot accesses between the two threads.
// T must be Send because values move from the producer's thread to the consumer's.
unsafe impl<T: Send, const N: usize> Sync for Spsc<T, N> {}

impl<T, const N: usize> Spsc<T, N> {
    pub fn new() -> Self {
        Self::with_orderings(Ordering::Release, Ordering::Acquire)
    }

    /// A deliberately broken queue for the loom demo: Relaxed everywhere.
    pub fn new_buggy() -> Self {
        Self::with_orderings(Ordering::Relaxed, Ordering::Relaxed)
    }

    fn with_orderings(publish: Ordering, observe: Ordering) -> Self {
        assert!(N > 0);
        let slots = (0..N).map(|_| UnsafeCell::new(MaybeUninit::uninit())).collect();
        Spsc { slots, head: AtomicUsize::new(0), tail: AtomicUsize::new(0), publish, observe }
    }

    /// Producer side. Returns the value back if the queue is full.
    pub fn push(&self, value: T) -> Result<(), T> {
        let tail = self.tail.load(Ordering::Relaxed); // only we write tail
        let head = self.head.load(self.observe); // see the consumer's progress
        if tail - head == N {
            return Err(value);
        }
        // SAFETY: tail - head < N, so slot `tail` is outside head..tail: the consumer
        // won't touch it until we publish the new tail below.
        self.slots[tail % N].with_mut(|p| unsafe { (*p).write(value) });
        self.tail.store(tail + 1, self.publish); // publish: "slot `tail` is ready"
        Ok(())
    }

    /// Consumer side.
    pub fn pop(&self) -> Option<T> {
        let head = self.head.load(Ordering::Relaxed); // only we write head
        let tail = self.tail.load(self.observe); // see the producer's progress
        if head == tail {
            return None;
        }
        // SAFETY: head < tail, so slot `head` was written and published by the producer,
        // and the Acquire load of `tail` makes that write visible to us.
        let value = self.slots[head % N].with_mut(|p| unsafe { (*p).assume_init_read() });
        self.head.store(head + 1, self.publish); // publish: "slot `head` is free again"
        Some(value)
    }
}
// ANCHOR_END: queue

impl<T, const N: usize> Default for Spsc<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T, const N: usize> Drop for Spsc<T, N> {
    fn drop(&mut self) {
        while self.pop().is_some() {}
    }
}
