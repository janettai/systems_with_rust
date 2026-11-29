//! What does it cost to make an append durable?
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::time::Instant;

// ANCHOR: full_fsync
/// macOS: fsync() reaches the drive, but the drive may still hold the data in its own
/// volatile cache. F_FULLFSYNC asks the drive to flush that cache too.
#[cfg(target_os = "macos")]
fn full_fsync(f: &std::fs::File) -> io::Result<()> {
    // SAFETY: F_FULLFSYNC takes no pointer arguments; the fd is open.
    if unsafe { libc::fcntl(f.as_raw_fd(), libc::F_FULLFSYNC) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}
// ANCHOR_END: full_fsync

#[cfg(not(target_os = "macos"))]
fn full_fsync(f: &std::fs::File) -> io::Result<()> {
    f.sync_data() // on Linux, fsync/fdatasync already flush the device cache
}

// ANCHOR: bench
fn bench(name: &str, n: usize, sync: impl Fn(&std::fs::File) -> io::Result<()>) -> io::Result<()> {
    let path = std::env::current_dir()?.join("target/ch18-sync-bench.log"); // on the real disk, not tmpfs
    let mut f = OpenOptions::new().create(true).write(true).truncate(true).open(&path)?;
    let record = [b'x'; 100];
    let t = Instant::now();
    for _ in 0..n {
        f.write_all(&record)?; // into the page cache
        sync(&f)?; //             then (maybe) make it durable
    }
    let per = t.elapsed().as_secs_f64() / n as f64;
    println!("{name:<24} {:>9.2} us per 100-byte append  ({:>8.0} appends/s)", per * 1e6, 1.0 / per);
    std::fs::remove_file(&path)
}

/// The raw system call, bypassing std.
fn raw_fsync(f: &std::fs::File) -> io::Result<()> {
    // SAFETY: fsync takes only a descriptor, which is open.
    if unsafe { libc::fsync(f.as_raw_fd()) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn main() -> io::Result<()> {
    bench("write only", 20_000, |_| Ok(()))?;
    bench("write + libc::fsync", 2_000, raw_fsync)?;
    bench("write + File::sync_data", 500, |f| f.sync_data())?;
    bench("write + F_FULLFSYNC", 500, full_fsync)?;
    Ok(())
}
// ANCHOR_END: bench
