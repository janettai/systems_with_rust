//! A read-mostly map: Mutex vs RwLock with 8 reader threads.
use std::collections::HashMap;
use std::sync::{Mutex, RwLock};
use std::thread;
use std::time::Instant;

// ANCHOR: all
const READERS: usize = 8;
const READS: usize = 200_000;

fn bench(name: &str, read: impl Fn(u64) -> u64 + Sync) {
    let t = Instant::now();
    let total: u64 = thread::scope(|s| {
        let hs: Vec<_> = (0..READERS)
            .map(|r| {
                let read = &read;
                s.spawn(move || (0..READS).map(|i| read(((i * 31 + r) % 1000) as u64)).sum::<u64>())
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).sum()
    });
    println!("{name:<8} {:>6.1} ms  (checksum {total})", t.elapsed().as_secs_f64() * 1e3);
}

fn main() {
    let map: HashMap<u64, u64> = (0..1000).map(|k| (k, k * 2)).collect();
    let m = Mutex::new(map.clone());
    let rw = RwLock::new(map);
    for _ in 0..2 {
        bench("Mutex", |k| m.lock().unwrap()[&k]);
        bench("RwLock", |k| rw.read().unwrap()[&k]);
    }
}
// ANCHOR_END: all
