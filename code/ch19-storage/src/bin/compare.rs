//! Bitcask (rkv::engine) vs sorted segments (rkv::sorted) on the same workload.
use rkv::engine::{Engine, Options};
use rkv::sorted::SortedEngine;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicIsize, Ordering::Relaxed};
use std::time::Instant;

// ANCHOR: live_heap
/// Tracks bytes currently allocated (not just allocated ever), to measure index memory.
struct LiveHeap;
static LIVE: AtomicIsize = AtomicIsize::new(0);
// SAFETY: forwards to the system allocator unchanged; only adds a counter.
unsafe impl GlobalAlloc for LiveHeap {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        LIVE.fetch_add(l.size() as isize, Relaxed);
        // SAFETY: same contract as our caller's.
        unsafe { System.alloc(l) }
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        LIVE.fetch_sub(l.size() as isize, Relaxed);
        // SAFETY: same contract as our caller's.
        unsafe { System.dealloc(p, l) }
    }
}
#[global_allocator]
static A: LiveHeap = LiveHeap;
// ANCHOR_END: live_heap

const N: u32 = 300_000;

fn key(i: u32) -> Vec<u8> {
    format!("user:{:08}", (i as u64 * 2_654_435_761) % N as u64).into_bytes() // a permutation: random order
}

fn disk(dir: &std::path::Path) -> u64 {
    std::fs::read_dir(dir).unwrap().filter_map(|e| e.ok()?.metadata().ok()).map(|m| m.len()).sum()
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1e3
}

// ANCHOR: main
fn main() -> std::io::Result<()> {
    let base = std::env::current_dir()?.join("target/ch19");
    let _ = std::fs::remove_dir_all(&base);
    let opts = || Options { sync: false, max_segment_bytes: 64 << 20 };
    let value = vec![b'v'; 100];
    let (bdir, sdir) = (base.join("bitcask"), base.join("sorted"));

    println!("{N} keys x 100-byte values, written in random order, sync off\n");
    println!("{:<34} {:>12} {:>12}", "", "Bitcask", "sorted");

    let t = Instant::now();
    let mut b = Engine::open(&bdir, opts())?;
    for i in 0..N { b.set(&key(i), &value)?; }
    let b_load = ms(t);
    drop(b);
    let t = Instant::now();
    let mut s = SortedEngine::open(&sdir, opts(), 4 << 20)?;
    for i in 0..N { s.set(&key(i), &value)?; }
    s.flush()?;
    let s_load = ms(t);
    drop(s);
    println!("{:<34} {:>9.0} ms {:>9.0} ms", "load", b_load, s_load);

    let (h0, t) = (LIVE.load(Relaxed), Instant::now());
    let b = Engine::open(&bdir, opts())?;
    let (b_open, b_heap) = (ms(t), LIVE.load(Relaxed) - h0);
    let (h0, t) = (LIVE.load(Relaxed), Instant::now());
    let mut s = SortedEngine::open(&sdir, opts(), 4 << 20)?;
    let (s_open, s_heap) = (ms(t), LIVE.load(Relaxed) - h0);
    println!("{:<34} {:>9.1} ms {:>9.1} ms", "reopen (recovery)", b_open, s_open);
    println!("{:<34} {:>9.1} MB {:>9.2} MB", "memory held after reopen", b_heap as f64 / 1e6, s_heap as f64 / 1e6);
    println!("{:<34} {:>12} {:>12}", "segments / index entries", format!("{}", b.stats().segments), format!("{} / {}", s.stats().1, s.stats().2));

    let t = Instant::now();
    for i in 0..20_000 { assert!(b.get(&key(i * 7))?.is_some()); }
    let b_get = ms(t) * 1e3 / 20_000.0;
    let t = Instant::now();
    for i in 0..20_000 { assert!(s.get(&key(i * 7))?.is_some()); }
    let s_get = ms(t) * 1e3 / 20_000.0;
    println!("{:<34} {:>9.1} us {:>9.1} us", "get (20,000 random keys)", b_get, s_get);

    let t = Instant::now();
    let r1 = b.scan(b"user:00150000", b"user:00151000", 1000)?;
    let b_scan = ms(t);
    let t = Instant::now();
    let r2 = s.scan(b"user:00150000", b"user:00151000", 1000)?;
    let s_scan = ms(t);
    assert_eq!(r1.len(), 1000);
    assert!(r1 == r2, "scans differ");
    println!("{:<34} {:>9.2} ms {:>9.2} ms", "scan 1,000 consecutive keys", b_scan, s_scan);

    // Overwrite everything once, then compact.
    let mut b = b;
    for i in 0..N { b.set(&key(i), &value)?; s.set(&key(i), &value)?; }
    s.flush()?;
    println!("{:<34} {:>9.1} MB {:>9.1} MB", "disk after overwriting every key", disk(&bdir) as f64 / 1e6, disk(&sdir) as f64 / 1e6);
    let t = Instant::now();
    b.compact()?;
    let b_c = ms(t);
    let t = Instant::now();
    s.compact()?;
    let s_c = ms(t);
    println!("{:<34} {:>9.1} MB {:>9.1} MB", "disk after compaction", disk(&bdir) as f64 / 1e6, disk(&sdir) as f64 / 1e6);
    println!("{:<34} {:>9.0} ms {:>9.0} ms", "compaction time", b_c, s_c);
    let t = Instant::now();
    for i in 0..20_000 { assert!(b.get(&key(i * 7))?.is_some()); }
    let b_get = ms(t) * 1e3 / 20_000.0;
    let t = Instant::now();
    for i in 0..20_000 { assert!(s.get(&key(i * 7))?.is_some()); }
    let s_get = ms(t) * 1e3 / 20_000.0;
    println!("{:<34} {:>9.1} us {:>9.1} us", "get after compaction (1 segment)", b_get, s_get);
    Ok(())
}
// ANCHOR_END: main
