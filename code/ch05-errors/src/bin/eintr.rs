//! A signal interrupts a blocking read. Who retries?
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::FromRawFd;

extern "C" fn on_alarm(_: libc::c_int) {} // do nothing; just interrupt

// ANCHOR: all
fn main() -> io::Result<()> {
    // Install a SIGALRM handler *without* SA_RESTART, so blocking calls return EINTR.
    // SAFETY: zeroed sigaction is valid; the handler is async-signal-safe (it does nothing).
    unsafe {
        let mut sa: libc::sigaction = std::mem::zeroed();
        sa.sa_sigaction = on_alarm as *const () as usize;
        sa.sa_flags = 0;
        libc::sigaction(libc::SIGALRM, &sa, std::ptr::null_mut());
    }

    let mut fds = [0; 2];
    // SAFETY: `fds` has room for the two descriptors pipe() writes.
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    // SAFETY: pipe() just created fds[0]; we take sole ownership of it.
    let mut reader = unsafe { File::from_raw_fd(fds[0]) };
    // (fds[1], the write end, stays open, so the read below blocks forever.)

    // SAFETY: alarm has no memory-safety preconditions.
    unsafe { libc::alarm(1) };
    let mut buf = [0u8; 16];
    let err = reader.read(&mut buf).unwrap_err();
    println!("read() after 1s: kind={:?} errno={:?} ({err})", err.kind(), err.raw_os_error());
    println!("std's read() does not retry; read_exact/read_to_end/write_all do.");
    Ok(())
}
// ANCHOR_END: all
