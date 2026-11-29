//! Three ways to get the ring buffer wrong. Run under Miri:
//!     cargo +nightly miri run -p ch09-unsafe --bin ring_bugs -- <mode>
use std::mem::MaybeUninit;

struct Ring<T, const N: usize> {
    slots: [MaybeUninit<T>; N],
    head: usize,
    len: usize,
}

impl<T, const N: usize> Ring<T, N> {
    fn new() -> Self {
        Ring { slots: [const { MaybeUninit::uninit() }; N], head: 0, len: 0 }
    }
    fn push(&mut self, v: T) {
        assert!(self.len < N);
        self.slots[(self.head + self.len) % N].write(v);
        self.len += 1;
    }

    // ANCHOR: double
    /// BUG: reads the value out but forgets to shrink the range.
    fn pop_buggy(&mut self) -> Option<T> {
        if self.len == 0 {
            return None;
        }
        // SAFETY: (claimed) slot `head` is initialized. True, but after this read we
        // leave it counted as initialized, so it will be read (and dropped) again.
        Some(unsafe { self.slots[self.head].assume_init_read() })
    }
    // ANCHOR_END: double

    // ANCHOR: unsound
    /// BUG: a *safe* function that lets safe callers read any slot.
    fn get(&self, i: usize) -> &T {
        // SAFETY: (claimed) "callers only pass valid indices". A safe fn can't demand
        // that: nothing stops `ring.get(5)`, which reads an uninitialized slot.
        unsafe { self.slots[i].assume_init_ref() }
    }
    // ANCHOR_END: unsound
}

// Note: no Drop impl at all. Items still inside when a Ring is dropped are leaked.

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("double-drop") => {
            let mut r: Ring<String, 4> = Ring::new();
            r.push("hello".to_string());
            let a = r.pop_buggy();
            let b = r.pop_buggy(); // the same String, a second time
            drop(a);
            drop(b); // frees the same heap buffer twice
        }
        Some("unsound") => {
            let mut r: Ring<u64, 8> = Ring::new();
            r.push(1);
            println!("{}", r.get(5)); // 100% safe code at the call site
        }
        Some("leak") => {
            let mut r: Ring<String, 4> = Ring::new();
            r.push("never freed".to_string());
        } // `r` dropped: MaybeUninit doesn't drop contents, and Ring has no Drop impl
        _ => eprintln!("modes: double-drop unsound leak"),
    }
}
