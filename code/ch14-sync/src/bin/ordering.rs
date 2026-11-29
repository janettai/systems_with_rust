//! Message passing through two atomics: with Relaxed, can a reader see the flag
//! but not the data written before it? On a weakly ordered CPU (ARM), yes.
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;

// ANCHOR: all
static DATA: AtomicU64 = AtomicU64::new(0);
static FLAG: AtomicU64 = AtomicU64::new(0);

fn run(store: Ordering, load: Ordering, rounds: u64) -> u64 {
    DATA.store(0, Ordering::SeqCst);
    FLAG.store(0, Ordering::SeqCst);
    thread::scope(|s| {
        s.spawn(|| {
            for r in 1..=rounds {
                DATA.store(r, Ordering::Relaxed); // 1. write the data
                FLAG.store(r, store); //            2. then publish "round r is ready"
            }
        });
        s.spawn(|| {
            let (mut seen, mut stale) = (0, 0);
            while seen < rounds {
                let f = FLAG.load(load); //          a. see that round f is ready...
                if f > seen {
                    if DATA.load(Ordering::Relaxed) < f { // b. ...but data older than f?
                        stale += 1;
                    }
                    seen = f;
                }
            }
            stale
        })
        .join()
        .unwrap()
    })
}

fn main() {
    let rounds = 50_000_000;
    for (name, st, ld) in [
        ("Relaxed / Relaxed", Ordering::Relaxed, Ordering::Relaxed),
        ("Release / Acquire", Ordering::Release, Ordering::Acquire),
    ] {
        let stale = run(st, ld, rounds);
        println!("{name}: flag seen with stale data {stale} times in {rounds} rounds");
    }
}
// ANCHOR_END: all
