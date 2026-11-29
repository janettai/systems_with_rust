//! std's typed descriptors: OwnedFd closes, BorrowedFd can't, RawFd promises nothing.
use std::fs::File;
use std::io::Write;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd};

// ANCHOR: all
/// Works with anything that has a descriptor, and can't close it.
fn describe(fd: BorrowedFd<'_>) {
    // SAFETY: `stat` is plain old data, so all-zero bytes are a valid value.
    let mut st: libc::stat = unsafe { std::mem::zeroed() };
    // SAFETY: `fd` is open for the borrow's lifetime; `st` is a valid out-pointer.
    let rc = unsafe { libc::fstat(fd.as_raw_fd(), &mut st) };
    assert_eq!(rc, 0);
    println!("  fd {} -> {} bytes", fd.as_raw_fd(), st.st_size);
}

fn main() -> std::io::Result<()> {
    let path = std::env::temp_dir().join("ch03-owned.txt");
    let mut file = File::create(&path)?;
    file.write_all(b"hello, owned fd\n")?;

    describe(file.as_fd()); // lend it

    let owned: OwnedFd = file.into(); // File -> OwnedFd: same descriptor, no syscall
    println!("  now an OwnedFd: {}", owned.as_raw_fd());
    let file_again = File::from(owned); // and back
    println!("  a File again:   {}", file_again.as_raw_fd());
    Ok(())
} // file_again dropped: close() runs exactly once
// ANCHOR_END: all
