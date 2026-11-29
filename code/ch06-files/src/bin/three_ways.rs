//! The same open + read, three layers down.
use std::ffi::CString;
use std::io::{self, Read};

// ANCHOR: std
fn with_std(path: &str) -> io::Result<String> {
    let mut s = String::new();
    std::fs::File::open(path)?.read_to_string(&mut s)?;
    Ok(s)
}
// ANCHOR_END: std

// ANCHOR: rustix
fn with_rustix(path: &str) -> io::Result<String> {
    use rustix::fs::{Mode, OFlags, open};
    let fd = open(path, OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty())?; // an OwnedFd
    let mut buf = vec![0u8; 4096];
    let n = rustix::io::read(&fd, &mut buf)?; // one read, typed errors, no unsafe
    buf.truncate(n);
    Ok(String::from_utf8_lossy(&buf).into_owned())
}
// ANCHOR_END: rustix

// ANCHOR: libc
fn with_libc(path: &str) -> io::Result<String> {
    let c = CString::new(path)?;
    // SAFETY: `c` is NUL-terminated and outlives the call.
    let fd = unsafe { libc::open(c.as_ptr(), libc::O_RDONLY | libc::O_CLOEXEC) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    let mut buf = vec![0u8; 4096];
    // SAFETY: `buf` is valid for writes of buf.len() bytes; fd is open.
    let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
    let err = io::Error::last_os_error(); // read errno before close can change it
    // SAFETY: we opened fd above and close it exactly once.
    unsafe { libc::close(fd) };
    if n < 0 {
        return Err(err);
    }
    buf.truncate(n as usize);
    Ok(String::from_utf8_lossy(&buf).into_owned())
}
// ANCHOR_END: libc

fn main() -> io::Result<()> {
    for (name, f) in [("std", with_std as fn(&str) -> io::Result<String>), ("rustix", with_rustix), ("libc", with_libc)] {
        let s = f("/etc/hosts")?;
        println!("{name:<7} {} bytes, first line {:?}", s.len(), s.lines().next().unwrap_or(""));
    }
    println!("missing: {:?}", with_rustix("/no/such").map_err(|e| e.kind()));
    Ok(())
}
