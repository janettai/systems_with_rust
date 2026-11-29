//! A safe wrapper around getrusage(2), which std doesn't expose.
use std::io;
use std::time::Duration;

// ANCHOR: all
#[derive(Debug)]
pub struct Usage {
    pub user: Duration,
    pub system: Duration,
    pub max_rss_bytes: u64,
}

fn tv(t: libc::timeval) -> Duration {
    Duration::new(t.tv_sec as u64, t.tv_usec as u32 * 1000)
}

pub fn usage() -> io::Result<Usage> {
    // MaybeUninit: the kernel fills the struct; we don't pretend it's initialized before that.
    let mut ru = std::mem::MaybeUninit::<libc::rusage>::uninit();
    // SAFETY: RUSAGE_SELF is valid; ru points to writable memory of the right size and type.
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, ru.as_mut_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: getrusage returned 0, so it initialized the whole struct.
    let ru = unsafe { ru.assume_init() };
    // ru_maxrss is bytes on macOS but KiB on Linux: hide that difference here.
    let scale = if cfg!(target_os = "macos") { 1 } else { 1024 };
    Ok(Usage { user: tv(ru.ru_utime), system: tv(ru.ru_stime), max_rss_bytes: ru.ru_maxrss as u64 * scale })
}

fn main() -> io::Result<()> {
    let before = usage()?;
    let v: Vec<u8> = vec![1; 256 << 20]; // touch 256 MiB
    let sum: u64 = v.iter().map(|&b| b as u64).sum();
    let after = usage()?;
    println!("sum {sum}");
    println!("before: {before:?}");
    println!("after:  user {:?} system {:?} max RSS {} MiB", after.user, after.system, after.max_rss_bytes >> 20);
    Ok(())
}
// ANCHOR_END: all
