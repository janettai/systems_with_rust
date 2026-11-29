//! A fixed-capacity ring buffer: a safe API over unsafe internals.

use std::mem::MaybeUninit;

// ANCHOR: struct
/// A FIFO queue holding at most `N` items, with no heap allocation.
///
/// Invariants (every `unsafe` block below relies on these):
/// 1. `len <= N`
/// 2. the slots `head, head+1, ..., head+len-1` (mod N) are initialized;
///    every other slot is uninitialized and must never be read.
pub struct RingBuf<T, const N: usize> {
    slots: [MaybeUninit<T>; N],
    head: usize, // index of the oldest item
    len: usize,
}
// ANCHOR_END: struct

// ANCHOR: impl
impl<T, const N: usize> RingBuf<T, N> {
    pub fn new() -> Self {
        assert!(N > 0, "capacity must be non-zero");
        // An array of MaybeUninit needs no initialization: "uninitialized" is a valid state for it.
        RingBuf { slots: [const { MaybeUninit::uninit() }; N], head: 0, len: 0 }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Add to the back. Gives the value back if the buffer is full.
    pub fn push(&mut self, value: T) -> Result<(), T> {
        if self.len == N {
            return Err(value);
        }
        let tail = (self.head + self.len) % N;
        self.slots[tail].write(value); // tail is outside the initialized range (invariant 2)
        self.len += 1; // now it's inside it
        Ok(())
    }

    /// Remove from the front.
    pub fn pop(&mut self) -> Option<T> {
        if self.len == 0 {
            return None;
        }
        // SAFETY: len > 0, so slot `head` is initialized (invariant 2). We move the value
        // out and immediately shrink the range so the slot counts as uninitialized again:
        // nobody can read (or drop) this value a second time.
        let value = unsafe { self.slots[self.head].assume_init_read() };
        self.head = (self.head + 1) % N;
        self.len -= 1;
        Some(value)
    }

    /// Look at the front item without removing it.
    pub fn peek(&self) -> Option<&T> {
        if self.len == 0 {
            return None;
        }
        // SAFETY: as in `pop`, slot `head` is initialized; the returned reference
        // borrows `self`, so the slot can't be popped while the reference lives.
        Some(unsafe { self.slots[self.head].assume_init_ref() })
    }
}

impl<T, const N: usize> Drop for RingBuf<T, N> {
    fn drop(&mut self) {
        // MaybeUninit never drops its contents, so we must drop the live items ourselves.
        while self.pop().is_some() {}
    }
}
// ANCHOR_END: impl

impl<T, const N: usize> Default for RingBuf<T, N> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::rc::Rc;

    // ANCHOR: tests
    #[test]
    fn fifo_order_and_wraparound() {
        let mut r: RingBuf<String, 3> = RingBuf::new();
        for round in 0..5 {
            r.push(format!("a{round}")).unwrap();
            r.push(format!("b{round}")).unwrap();
            assert_eq!(r.pop().as_deref(), Some(format!("a{round}").as_str()));
            assert_eq!(r.pop().as_deref(), Some(format!("b{round}").as_str()));
        }
        assert!(r.is_empty());
    }

    #[test]
    fn full_buffer_returns_value() {
        let mut r: RingBuf<u32, 2> = RingBuf::new();
        r.push(1).unwrap();
        r.push(2).unwrap();
        assert_eq!(r.push(3), Err(3));
        assert_eq!(r.peek(), Some(&1));
    }

    #[test]
    fn drops_every_item_exactly_once() {
        let counter = Rc::new(());
        {
            let mut r: RingBuf<Rc<()>, 4> = RingBuf::new();
            for _ in 0..4 {
                r.push(Rc::clone(&counter)).unwrap();
            }
            drop(r.pop()); // one popped and dropped by us
            // three still inside when `r` is dropped
        }
        assert_eq!(Rc::strong_count(&counter), 1, "leaked or double-dropped");
    }
    // ANCHOR_END: tests
}
