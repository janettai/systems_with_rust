//! A producer much faster than its consumer: unbounded vs bounded channel.
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

// ANCHOR: all
const N: usize = 2_000;

/// Counts messages in flight, and remembers the peak.
#[derive(Default)]
struct Depth { now: AtomicUsize, peak: AtomicUsize }
impl Depth {
    fn push(&self) { let d = self.now.fetch_add(1, Relaxed) + 1; self.peak.fetch_max(d, Relaxed); }
    fn pop(&self) { self.now.fetch_sub(1, Relaxed); }
}

async fn slow_consume(mut next: impl AsyncNext, depth: Arc<Depth>) {
    while next.next().await {
        depth.pop();
        tokio::time::sleep(Duration::from_micros(50)).await; // the slow part
    }
}

#[tokio::main]
async fn main() {
    // Unbounded: send() never waits; the queue absorbs the difference.
    let depth = Arc::new(Depth::default());
    let (tx, rx) = mpsc::unbounded_channel::<Vec<u8>>();
    let consumer = tokio::spawn(slow_consume(rx, depth.clone()));
    let t = Instant::now();
    for _ in 0..N {
        depth.push();
        tx.send(vec![0u8; 1024]).unwrap(); // 1 KiB per message
    }
    let produced = t.elapsed();
    drop(tx);
    consumer.await.unwrap();
    println!("unbounded: producer finished in {:>5.1} ms; peak queue {:>5} msgs (~{} KiB); total {:>5} ms",
        produced.as_secs_f64() * 1e3, depth.peak.load(Relaxed), depth.peak.load(Relaxed), t.elapsed().as_millis());

    // Bounded: send().await waits while 100 messages are queued.
    let depth = Arc::new(Depth::default());
    let (tx, rx) = mpsc::channel::<Vec<u8>>(100);
    let consumer = tokio::spawn(slow_consume(rx, depth.clone()));
    let t = Instant::now();
    for _ in 0..N {
        depth.push();
        tx.send(vec![0u8; 1024]).await.unwrap(); // waits when the queue is full
    }
    let produced = t.elapsed();
    drop(tx);
    consumer.await.unwrap();
    println!("bounded:   producer finished in {:>5.1} ms; peak queue {:>5} msgs (~{} KiB); total {:>5} ms",
        produced.as_secs_f64() * 1e3, depth.peak.load(Relaxed), depth.peak.load(Relaxed), t.elapsed().as_millis());
}

/// Lets one consumer function take either kind of receiver.
trait AsyncNext { async fn next(&mut self) -> bool; }
impl<T> AsyncNext for mpsc::UnboundedReceiver<T> { async fn next(&mut self) -> bool { self.recv().await.is_some() } }
impl<T> AsyncNext for mpsc::Receiver<T> { async fn next(&mut self) -> bool { self.recv().await.is_some() } }
// ANCHOR_END: all
