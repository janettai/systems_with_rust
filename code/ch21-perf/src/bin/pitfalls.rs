//! Three ways a benchmark lies.
use std::hint::black_box;
use std::time::Instant;

fn sum_to(n: u64) -> u64 {
    (0..n).fold(0, |acc, x| acc ^ x.wrapping_mul(0x9E37_79B9_7F4A_7C15))
}

fn time<T>(label: &str, iters: u32, mut f: impl FnMut() -> T) {
    let t = Instant::now();
    for _ in 0..iters {
        black_box(f());
    }
    println!("{label:<44} {:>10.1} ns/iter", t.elapsed().as_nanos() as f64 / iters as f64);
}

fn main() {
    // ANCHOR: fold
    // 1a. The result is never used, so the optimizer deletes the work.
    let t = Instant::now();
    for _ in 0..1_000 {
        let _ = sum_to(1_000_000);
    }
    println!("{:<44} {:>10.1} ns/iter", "sum_to(1M), result unused", t.elapsed().as_nanos() as f64 / 1e3);
    // 1b. black_box(result) forces the computation to happen.
    time("sum_to(1M), result black_boxed", 1_000, || sum_to(1_000_000));
    // 1c. The optimizer recognizes 0 + 1 + ... + (n-1) and replaces the loop with
    //     n(n-1)/2. Hiding the input doesn't help: there is no loop left to run.
    time("(0..black_box(1M)).sum()", 1_000, || (0..black_box(1_000_000u64)).sum::<u64>());
    // ANCHOR_END: fold

    // ANCHOR: cold
    // 2. Fresh memory costs a page fault per page; memory the allocator already has doesn't.
    let mut v = Vec::new();
    for round in 1..=3 {
        let t = Instant::now();
        v = vec![1u8; 256 << 20]; // the old `v` is freed only after the new one exists
        black_box(&v);
        println!("round {round}: allocate and fill 256 MiB: {:>5.1} ms", t.elapsed().as_secs_f64() * 1e3);
    }
    drop(v);
    // ANCHOR_END: cold

    // ANCHOR: noise
    // 3. One measurement is an anecdote: the same work, timed ten times.
    let mut samples: Vec<f64> = (0..10)
        .map(|_| {
            let t = Instant::now();
            black_box(sum_to(black_box(2_000_000)));
            t.elapsed().as_secs_f64() * 1e6
        })
        .collect();
    let first = samples[0];
    samples.sort_by(f64::total_cmp);
    println!("10 runs of sum_to(2M): first {first:.0} µs, min {:.0} µs, median {:.0} µs, max {:.0} µs",
        samples[0], samples[5], samples[9]);
    // ANCHOR_END: noise
}
