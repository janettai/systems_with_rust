//! Does a write() wait for an fsync running on the same file? On another file?
use std::fs::OpenOptions;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

fn trial(same_file: bool) {
    let dir = std::env::current_dir().unwrap().join("target/ch21-wds");
    std::fs::create_dir_all(&dir).unwrap();
    let open = |name: &str| OpenOptions::new().create(true).append(true).open(dir.join(name)).unwrap();
    let synced = open("a.log");
    let mut written = if same_file { synced.try_clone().unwrap() } else { open("b.log") };
    let stop = Arc::new(AtomicBool::new(false));
    let s2 = stop.clone();
    let syncer = std::thread::spawn(move || {
        let mut f = &synced;
        let mut n = 0;
        while !s2.load(Ordering::Relaxed) {
            f.write_all(&[1; 118]).unwrap();
            synced.sync_data().unwrap(); // F_FULLFSYNC on macOS
            n += 1;
        }
        n
    });
    let mut lat = Vec::new();
    let end = Instant::now() + Duration::from_secs(2);
    while Instant::now() < end {
        let t = Instant::now();
        written.write_all(&[7; 118]).unwrap();
        lat.push(t.elapsed().as_secs_f64() * 1e6);
        std::thread::sleep(Duration::from_micros(200));
    }
    stop.store(true, Ordering::Relaxed);
    let syncs = syncer.join().unwrap();
    lat.sort_by(f64::total_cmp);
    let p = |q: f64| lat[((lat.len() - 1) as f64 * q) as usize];
    println!("{:<15} {:>5} writes  p50 {:>7.1} µs  p90 {:>7.1} µs  p99 {:>7.1} µs  ({syncs} syncs)",
        if same_file { "same file" } else { "different file" }, lat.len(), p(0.5), p(0.9), p(0.99));
}

fn main() {
    trial(true);
    trial(false);
}
