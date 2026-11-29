//! Group commit without the network: N threads writing straight into the engine.
use rkv::engine::{Engine, Options};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn main() {
    let dir = std::env::current_dir().unwrap().join("target/ch21-inproc");
    for threads in std::env::var("T").map(|t| vec![t.parse().unwrap()]).unwrap_or(vec![1, 4, 16, 64, 256]) {
        let _ = std::fs::remove_dir_all(&dir);
        let mut e = Engine::open(&dir, Options::default()).unwrap();
        e.set_group_commit(true);
        let e = Arc::new(Mutex::new(e));
        let deadline = Instant::now() + Duration::from_secs(2);
        let hs: Vec<_> = (0..threads)
            .map(|t| {
                let e = e.clone();
                std::thread::spawn(move || {
                    let mut n = 0u64;
                    while Instant::now() < deadline {
                        let mut g = e.lock().unwrap();
                        let ticket = g.set_deferred(format!("t{t}-{n}").as_bytes(), &[7; 100]).unwrap();
                        let commit = g.commit();
                        drop(g);
                        commit.wait(ticket, || e.lock().unwrap().write_batch()).unwrap();
                        n += 1;
                    }
                    n
                })
            })
            .collect();
        let total: u64 = hs.into_iter().map(|h| h.join().unwrap()).sum();
        let syncs = e.lock().unwrap().commit().syncs();
        let written = total;
        println!("{threads:>4} threads: {:>7.0} writes/s, {syncs} syncs, {:.1} writes per sync",
            total as f64 / 2.0, written as f64 / syncs as f64);
    }
}
