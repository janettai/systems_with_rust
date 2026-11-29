//! Run many simulated histories, or replay one.
//!   sim [--seeds N] [--steps N] [--keep-going]   explore seeds 0..N
//!   sim --seed S [--steps N] --trace   replay one seed, printing every step
use ch20_testing::simulate;
use std::time::Instant;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let arg = |name: &str| args.iter().position(|a| a == name).map(|i| args[i + 1].parse::<u64>().unwrap());
    let steps = arg("--steps").unwrap_or(200) as usize;

    if let Some(seed) = arg("--seed") {
        match simulate(seed, steps, args.iter().any(|a| a == "--trace")) {
            Ok(o) => println!("seed {seed}: ok ({} ops, {} power cuts)", o.ops, o.crashes),
            Err(e) => println!("FAILED: {e}"),
        }
        return;
    }

    // ANCHOR: explore
    let seeds = arg("--seeds").unwrap_or(10_000);
    let start = Instant::now();
    let keep_going = args.iter().any(|a| a == "--keep-going");
    let (mut ops, mut crashes, mut failed) = (0, 0, 0);
    for seed in 0..seeds {
        match simulate(seed, steps, false) {
            Ok(o) => (ops, crashes) = (ops + o.ops, crashes + o.crashes),
            Err(e) if keep_going => {
                if failed == 0 {
                    println!("first failure: {e}");
                }
                failed += 1;
            }
            Err(e) => {
                println!("FAILED after {seed} good seeds: {e}");
                println!("replay with: --seed {seed} --trace");
                std::process::exit(1);
            }
        }
    }
    if failed > 0 {
        println!("{failed} of {seeds} seeds failed");
        std::process::exit(1);
    }
    let secs = start.elapsed().as_secs_f64();
    println!("{seeds} seeds ok: {ops} operations, {crashes} power cuts in {secs:.2} s");
    println!("({:.0} power cuts per second)", crashes as f64 / secs);
    // ANCHOR_END: explore
}
