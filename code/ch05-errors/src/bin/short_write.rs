//! The kernel may accept less than you asked it to write.
use std::fs::File;
use std::io::{self, Write};
use std::os::fd::FromRawFd;

// ANCHOR: all
fn main() -> io::Result<()> {
    let mut fds = [0; 2];
    // SAFETY: `fds` has room for the two descriptors pipe() writes.
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    // Make the write end non-blocking, so a full pipe returns instead of waiting.
    // SAFETY: fds[1] is a valid descriptor we just created.
    unsafe { libc::fcntl(fds[1], libc::F_SETFL, libc::O_NONBLOCK) };
    // SAFETY: we take sole ownership of each new descriptor.
    let (_reader, mut writer) = unsafe { (File::from_raw_fd(fds[0]), File::from_raw_fd(fds[1])) };

    let data = vec![b'x'; 1024 * 1024]; // 1 MiB, far more than a pipe holds
    let n = writer.write(&data)?;
    println!("asked to write {} bytes, kernel accepted {n}", data.len());

    match writer.write(&data[n..]) {
        Ok(m) => println!("second write accepted {m}"),
        Err(e) => println!("second write: kind={:?} errno={:?} ({e})", e.kind(), e.raw_os_error()),
    }
    Ok(())
}
// ANCHOR_END: all
