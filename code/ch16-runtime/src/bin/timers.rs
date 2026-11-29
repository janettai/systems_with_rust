//! Three tasks, one thread: their waits overlap.
use ch16_runtime::{block_on, sleep, spawn};
use std::time::{Duration, Instant};

// ANCHOR: all
fn main() {
    let start = Instant::now();
    block_on(async move {
        for (name, ms) in [("a", 300), ("b", 100), ("c", 200)] {
            spawn(async move {
                println!("{:>4} ms  task {name} starts sleeping {ms} ms", start.elapsed().as_millis());
                sleep(Duration::from_millis(ms)).await;
                println!("{:>4} ms  task {name} woke up", start.elapsed().as_millis());
            });
        }
        sleep(Duration::from_millis(350)).await; // main waits too
    });
    let (_, polls) = ch16_runtime::stats();
    println!("total {} ms on one thread, {polls} polls", start.elapsed().as_millis());
}
// ANCHOR_END: all
