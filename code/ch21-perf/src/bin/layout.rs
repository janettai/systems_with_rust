//! The same index (1M keys -> locations) in four memory layouts.
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::hint::black_box;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

// ANCHOR: counting
/// Counts the heap blocks and bytes currently live.
struct Counting;
static ALLOCS: AtomicU64 = AtomicU64::new(0);
static LIVE: AtomicU64 = AtomicU64::new(0);

// SAFETY: forwards every call to the system allocator unchanged.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Relaxed);
        LIVE.fetch_add(layout.size() as u64, Relaxed);
        // SAFETY: the caller upholds `alloc`'s contract; we pass it on.
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        ALLOCS.fetch_sub(1, Relaxed);
        LIVE.fetch_sub(layout.size() as u64, Relaxed);
        // SAFETY: `ptr` came from `System.alloc` with this `layout`.
        unsafe { System.dealloc(ptr, layout) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;
// ANCHOR_END: counting

#[derive(Clone, Copy)]
#[allow(dead_code)] // fields are read through black_box
struct Loc {
    segment: u32,
    offset: u64,
    len: u32,
}

const N: u64 = 1_000_000;

fn key(i: u64) -> String {
    format!("user:{:08}", (i * 2_654_435_761) % N) // a permutation: random insertion order
}

// ANCHOR: arena
/// A bump arena: bytes are copied into big chunks and never moved or freed one by one.
/// Everything is freed at once when the arena is dropped.
struct Arena {
    chunks: RefCell<Vec<Vec<u8>>>,
}

impl Arena {
    const CHUNK: usize = 1 << 20;

    fn new() -> Self {
        Arena { chunks: RefCell::new(vec![Vec::with_capacity(Self::CHUNK)]) }
    }

    /// Copy `bytes` into the arena. The result borrows the arena, so it can't outlive it.
    fn alloc<'a>(&'a self, bytes: &[u8]) -> &'a [u8] {
        let mut chunks = self.chunks.borrow_mut();
        let full = chunks.last().is_some_and(|c| c.capacity() - c.len() < bytes.len());
        if full {
            chunks.push(Vec::with_capacity(Self::CHUNK.max(bytes.len())));
        }
        let chunk = chunks.last_mut().unwrap();
        let start = chunk.len();
        chunk.extend_from_slice(bytes); // never exceeds capacity, so never reallocates
        let ptr = chunk[start..].as_ptr();
        // SAFETY: the bytes live in a chunk whose buffer never moves (we never push past
        // its capacity) and is never freed before the arena itself, which `'a` borrows.
        unsafe { std::slice::from_raw_parts(ptr, bytes.len()) }
    }
}
// ANCHOR_END: arena

// ANCHOR: sorted_vec
/// All keys in one buffer, plus a sorted table of (start, len, location): two allocations.
struct SortedIndex {
    keys: Vec<u8>,
    entries: Vec<(u32, u32, Loc)>,
}

impl SortedIndex {
    fn build(mut pairs: Vec<(String, Loc)>) -> Self {
        pairs.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let mut keys = Vec::with_capacity(pairs.iter().map(|p| p.0.len()).sum());
        let mut entries = Vec::with_capacity(pairs.len());
        for (k, loc) in pairs {
            entries.push((keys.len() as u32, k.len() as u32, loc));
            keys.extend_from_slice(k.as_bytes());
        }
        SortedIndex { keys, entries }
    }

    fn key(&self, e: &(u32, u32, Loc)) -> &[u8] {
        &self.keys[e.0 as usize..(e.0 + e.1) as usize]
    }

    fn get(&self, key: &[u8]) -> Option<Loc> {
        let i = self.entries.binary_search_by(|e| self.key(e).cmp(key)).ok()?;
        Some(self.entries[i].2)
    }
}
// ANCHOR_END: sorted_vec

/// Run `build`, then report allocations, live bytes, and lookup/iteration speed.
fn measure<I>(name: &str, build: impl FnOnce() -> I, get: impl Fn(&I, &[u8]) -> Option<Loc>, iter: impl Fn(&I) -> u64) {
    let (a0, l0) = (ALLOCS.load(Relaxed), LIVE.load(Relaxed));
    let t = Instant::now();
    let index = build();
    let build_ms = t.elapsed().as_secs_f64() * 1e3;
    let (allocs, live) = (ALLOCS.load(Relaxed) - a0, LIVE.load(Relaxed) - l0);

    let probes: Vec<String> = (0..200_000).map(|i| key(i * 5 % N)).collect();
    let t = Instant::now();
    for p in &probes {
        black_box(get(&index, p.as_bytes()));
    }
    let get_ns = t.elapsed().as_nanos() as f64 / probes.len() as f64;
    let t = Instant::now();
    black_box(iter(&index));
    let iter_ms = t.elapsed().as_secs_f64() * 1e3;
    println!("{name:<22} {allocs:>9} {:>9.1} {build_ms:>9.0} {get_ns:>9.0} {iter_ms:>9.1}", live as f64 / 1e6);
}

fn loc(i: u64) -> Loc {
    Loc { segment: 1, offset: i * 100, len: 100 }
}

fn main() {
    println!("{:<22} {:>9} {:>9} {:>9} {:>9} {:>9}", "layout (1M keys)", "blocks", "live MB", "build ms", "get ns", "iter ms");
    // ANCHOR: layouts
    measure(
        "BTreeMap<Vec<u8>, _>",
        || (0..N).map(|i| (key(i).into_bytes(), loc(i))).collect::<BTreeMap<_, _>>(),
        |m, k| m.get(k).copied(),
        |m| m.values().map(|l| l.offset).sum(),
    );
    measure(
        "HashMap<Vec<u8>, _>",
        || (0..N).map(|i| (key(i).into_bytes(), loc(i))).collect::<HashMap<_, _>>(),
        |m, k| m.get(k).copied(),
        |m| m.values().map(|l| l.offset).sum(),
    );
    let arena = Arena::new();
    measure(
        "HashMap<&[u8], _>+arena",
        || (0..N).map(|i| (arena.alloc(key(i).as_bytes()), loc(i))).collect::<HashMap<_, _>>(),
        |m, k| m.get(k).copied(),
        |m| m.values().map(|l| l.offset).sum(),
    );
    measure(
        "sorted Vec + one buffer",
        || SortedIndex::build((0..N).map(|i| (key(i), loc(i))).collect()),
        |s, k| s.get(k),
        |s| s.entries.iter().map(|e| e.2.offset).sum(),
    );
    // ANCHOR_END: layouts
    println!("(arena: {} chunks, {:.1} MB)", arena.chunks.borrow().len(),
        arena.chunks.borrow().iter().map(|c| c.capacity()).sum::<usize>() as f64 / 1e6);
}
