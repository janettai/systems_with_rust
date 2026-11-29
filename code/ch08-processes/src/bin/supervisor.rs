//! A parent with children: what happens to them when the parent is told to stop?
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

// ANCHOR: all
fn main() -> std::io::Result<()> {
    let forward = std::env::args().nth(1).as_deref() == Some("forward");
    let mut children: Vec<_> = (0..2).map(|_| Command::new("sleep").arg("30").spawn()).collect::<Result<_, _>>()?;
    let pids: Vec<u32> = children.iter().map(|c| c.id()).collect();
    eprintln!("supervisor {} started children {pids:?}", std::process::id());

    if !forward {
        // Default SIGTERM action: the supervisor dies instantly. Children are not told.
        loop { std::thread::sleep(Duration::from_secs(1)); }
    }

    let stop = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(signal_hook::consts::SIGTERM, Arc::clone(&stop))?;
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(50));
    }
    for child in &children {
        // SAFETY: kill has no memory-safety preconditions; the pid is our own child,
        // which we haven't waited for, so it can't have been reused.
        unsafe { libc::kill(child.id() as i32, libc::SIGTERM) };
    }
    for child in &mut children {
        let status = child.wait()?;
        eprintln!("child {} -> {status}", child.id());
    }
    eprintln!("supervisor exiting cleanly");
    Ok(())
}
// ANCHOR_END: all
