//! Descriptors as bare integers: nothing stops you using one after close.
use std::ffi::CString;

fn open(path: &str, flags: libc::c_int) -> libc::c_int {
    let c = CString::new(path).unwrap();
    // SAFETY: `c` is a valid NUL-terminated string for the duration of the call.
    unsafe { libc::open(c.as_ptr(), flags | libc::O_CREAT, 0o644) }
}

fn write(fd: libc::c_int, msg: &str) -> isize {
    // SAFETY: the pointer and length describe `msg`, valid for the whole call.
    unsafe { libc::write(fd, msg.as_ptr().cast(), msg.len()) }
}

// ANCHOR: all
fn main() {
    let dir = std::env::temp_dir();
    let log = dir.join("ch03-log.txt");
    let secret = dir.join("ch03-secret.txt");

    let log_fd = open(log.to_str().unwrap(), libc::O_WRONLY | libc::O_TRUNC);
    println!("log.txt    opened as fd {log_fd}");
    write(log_fd, "log line 1\n");
    // SAFETY: close takes any integer; the kernel validates it.
    unsafe { libc::close(log_fd) }; // done with the log... or are we?

    let secret_fd = open(secret.to_str().unwrap(), libc::O_WRONLY | libc::O_TRUNC);
    println!("secret.txt opened as fd {secret_fd}");
    write(secret_fd, "password=hunter2\n");

    // A stale copy of log_fd is still around and gets used:
    let n = write(log_fd, "log line 2\n");
    println!("write to stale fd {log_fd} returned {n}");

    println!("\nlog.txt:\n{}", std::fs::read_to_string(&log).unwrap());
    println!("secret.txt:\n{}", std::fs::read_to_string(&secret).unwrap());
}
// ANCHOR_END: all
