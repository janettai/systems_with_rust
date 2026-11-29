//! What happens to everyone else when one task blocks a worker thread?
use std::time::{Duration, Instant};

// ANCHOR: all
async fn heartbeat_latency(label: &str) {
    // Ask for a 10 ms sleep 20 times and record how late each wake-up is.
    let mut worst = Duration::ZERO;
    for _ in 0..20 {
        let t = Instant::now();
        tokio::time::sleep(Duration::from_millis(10)).await;
        worst = worst.max(t.elapsed().saturating_sub(Duration::from_millis(10)));
    }
    println!("{label:<34} worst heartbeat delay: {:>6.1} ms", worst.as_secs_f64() * 1e3);
}

fn blocking_work() {
    std::thread::sleep(Duration::from_millis(200)); // stands in for fsync, a big parse, a sync library...
}

fn main() {
    // Two worker threads, so we can occupy them all with two misbehaving tasks.
    let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
    rt.block_on(async {
        heartbeat_latency("nothing else running").await;

        let hogs: Vec<_> = (0..2).map(|_| tokio::spawn(async { for _ in 0..2 { blocking_work(); } })).collect();
        heartbeat_latency("2 tasks blocking both workers").await;
        for h in hogs { h.await.unwrap(); }

        let hogs: Vec<_> = (0..2).map(|_| tokio::spawn(async {
            for _ in 0..2 { tokio::task::spawn_blocking(blocking_work).await.unwrap(); }
        })).collect();
        heartbeat_latency("same work via spawn_blocking").await;
        for h in hogs { h.await.unwrap(); }
    });
}
// ANCHOR_END: all
