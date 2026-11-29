//! Graceful shutdown: finish the current job when SIGTERM or SIGINT arrives.
use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

// ANCHOR: all
fn main() -> std::io::Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    // The handler only sets a flag: about the only thing that's safe inside a signal handler.
    signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&stop))?;
    signal_hook::flag::register(signal_hook::consts::SIGINT, Arc::clone(&stop))?;

    let log_path = std::env::temp_dir().join("ch08-worker.log");
    let mut log = std::io::BufWriter::new(std::fs::File::create(&log_path)?);
    eprintln!("worker pid {}", std::process::id());

    let mut done = 0;
    while !stop.load(Ordering::Relaxed) {
        // One "job": three steps that must not be interrupted halfway.
        writeln!(log, "job {done} start")?;
        std::thread::sleep(Duration::from_millis(100));
        writeln!(log, "job {done} end")?;
        done += 1;
    }
    log.flush()?;
    eprintln!("stop requested: finished {done} jobs cleanly, log flushed");
    Ok(())
}
// ANCHOR_END: all
