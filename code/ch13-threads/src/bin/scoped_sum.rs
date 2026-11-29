//! Split work across threads that borrow from the caller's stack.
use std::thread;
use std::time::Instant;

// ANCHOR: sum
fn parallel_sum(data: &[u64], threads: usize) -> u64 {
    let chunk = data.len().div_ceil(threads);
    thread::scope(|s| {
        let handles: Vec<_> = data
            .chunks(chunk)
            .map(|part| s.spawn(move || part.iter().map(|&x| x * x % 7).sum::<u64>()))
            .collect();
        handles.into_iter().map(|h| h.join().unwrap()).sum()
    }) // every thread spawned in the scope has been joined by here
}
// ANCHOR_END: sum

fn main() {
    let cores = thread::available_parallelism().map_or(1, |n| n.get());
    let data: Vec<u64> = (0..200_000_000).collect(); // 200 million u64s = 1.6 GB
    println!("cores reported: {cores}, items: {}", data.len());
    parallel_sum(&data, cores); // warm up: caches, page tables, CPU clocks
    let mut base = 0.0;
    for t in [1, 2, 4, 8, cores, cores * 2] {
        let (mut best, mut s) = (f64::MAX, 0);
        for _ in 0..5 {
            let start = Instant::now();
            s = parallel_sum(&data, t);
            best = best.min(start.elapsed().as_secs_f64() * 1e3); // best of 5 runs
        }
        if t == 1 {
            base = best;
        }
        println!("{t:>3} threads: {best:>6.1} ms  speedup {:>4.1}x  (sum {s})", base / best);
    }
}
