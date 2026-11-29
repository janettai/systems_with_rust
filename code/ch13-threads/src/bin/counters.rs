//! Eight threads each add 1 to a shared counter a million times. Four ways.
use std::cell::UnsafeCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

const THREADS: usize = 8;
const PER_THREAD: u64 = 1_000_000;

// ANCHOR: lie
/// A counter that *claims* to be safe to share between threads. It isn't.
struct RacyCounter(UnsafeCell<u64>);
// SAFETY: this is a lie, on purpose, to show what Sync protects you from.
unsafe impl Sync for RacyCounter {}

impl RacyCounter {
    fn bump(&self) {
        // SAFETY: none. Two threads can be here at once: a data race (UB).
        unsafe { *self.0.get() += 1 };
    }
    /// The same race, with volatile accesses so the compiler must really load and
    /// store on every call instead of folding the loop into one big addition.
    fn bump_volatile(&self) {
        let p = self.0.get();
        // SAFETY: none, as above.
        unsafe { p.write_volatile(p.read_volatile() + 1) };
    }
}

fn racy_with(bump: fn(&RacyCounter)) -> u64 {
    let c = RacyCounter(UnsafeCell::new(0));
    thread::scope(|s| {
        for _ in 0..THREADS {
            s.spawn(|| {
                for _ in 0..PER_THREAD {
                    bump(&c);
                }
            });
        }
    });
    c.0.into_inner()
}

fn racy() -> u64 {
    racy_with(RacyCounter::bump)
}

fn racy_volatile() -> u64 {
    racy_with(RacyCounter::bump_volatile)
}
// ANCHOR_END: lie

// ANCHOR: correct
fn with_mutex() -> u64 {
    let c = Arc::new(Mutex::new(0u64));
    let handles: Vec<_> = (0..THREADS)
        .map(|_| {
            let c = Arc::clone(&c);
            thread::spawn(move || {
                for _ in 0..PER_THREAD {
                    *c.lock().unwrap() += 1;
                }
            })
        })
        .collect();
    handles.into_iter().for_each(|h| h.join().unwrap());
    *c.lock().unwrap()
}

fn with_atomic() -> u64 {
    let c = AtomicU64::new(0);
    thread::scope(|s| {
        for _ in 0..THREADS {
            s.spawn(|| {
                for _ in 0..PER_THREAD {
                    c.fetch_add(1, Ordering::Relaxed);
                }
            });
        }
    });
    c.into_inner()
}

fn per_thread_then_sum() -> u64 {
    thread::scope(|s| {
        let hs: Vec<_> = (0..THREADS)
            .map(|_| s.spawn(|| {
                let mut local = 0u64;
                for _ in 0..PER_THREAD {
                    local = std::hint::black_box(local + 1); // keep the loop from being folded away
                }
                local
            }))
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).sum()
    })
}
// ANCHOR_END: correct

fn main() {
    let expected = THREADS as u64 * PER_THREAD;
    println!("expected {expected}");
    type Case = (&'static str, fn() -> u64);
    let cases: [Case; 5] = [
        ("racy (lying Sync)", racy),
        ("racy, volatile", racy_volatile),
        ("Arc<Mutex<u64>>", with_mutex),
        ("AtomicU64", with_atomic),
        ("per-thread, then sum", per_thread_then_sum),
    ];
    for (name, f) in cases {
        let t = Instant::now();
        let got = f();
        println!("{name:<22} {got:>9}  {:>7.1} ms  {}", t.elapsed().as_secs_f64() * 1e3, if got == expected { "" } else { "<- LOST UPDATES" });
    }
}
