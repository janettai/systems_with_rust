//! Threads that communicate by sending messages instead of sharing memory.
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

// ANCHOR: all
fn main() {
    let (jobs_tx, jobs_rx) = mpsc::sync_channel::<u64>(4); // bounded: at most 4 waiting jobs
    let (results_tx, results_rx) = mpsc::channel::<(usize, u64, u64)>();
    let jobs_rx = std::sync::Arc::new(std::sync::Mutex::new(jobs_rx)); // share one receiver

    let workers: Vec<_> = (0..3)
        .map(|id| {
            let (jobs_rx, results_tx) = (jobs_rx.clone(), results_tx.clone());
            thread::spawn(move || {
                loop {
                    let job = jobs_rx.lock().unwrap().recv(); // lock only while taking a job
                    let Ok(n) = job else { break }; // channel closed and empty: no more work
                    thread::sleep(Duration::from_millis(20)); // pretend to work
                    results_tx.send((id, n, n * n)).unwrap();
                }
            })
        })
        .collect();
    drop(results_tx); // keep only the workers' clones, so results_rx ends when they exit

    let t = Instant::now();
    for n in 1..=12 {
        jobs_tx.send(n).unwrap(); // blocks while 4 jobs are already waiting: backpressure
        println!("{:>4} ms  queued job {n}", t.elapsed().as_millis());
    }
    drop(jobs_tx); // closing the channel is how workers learn there's no more work

    let mut total = 0;
    for (id, n, sq) in results_rx {
        println!("{:>4} ms  worker {id}: {n}^2 = {sq}", t.elapsed().as_millis());
        total += sq;
    }
    workers.into_iter().for_each(|w| w.join().unwrap());
    println!("total {total} in {} ms", t.elapsed().as_millis());
}
// ANCHOR_END: all
