//! A descriptor that closes itself: ownership as resource management.
use std::ffi::CString;
use std::io;

// ANCHOR: fd
/// Owns one open file descriptor. Closing happens exactly once, in `drop`.
pub struct Fd(libc::c_int);

impl Fd {
    pub fn open(path: &str) -> io::Result<Fd> {
        let c = CString::new(path)?;
        // SAFETY: `c` is a valid NUL-terminated string for the call.
        let fd = unsafe { libc::open(c.as_ptr(), libc::O_WRONLY | libc::O_CREAT | libc::O_TRUNC, 0o644) };
        if fd < 0 { Err(io::Error::last_os_error()) } else { Ok(Fd(fd)) }
    }

    pub fn write(&self, msg: &str) -> io::Result<usize> {
        // SAFETY: `self.0` is open (we own it); the pointer/length describe `msg`.
        let n = unsafe { libc::write(self.0, msg.as_ptr().cast(), msg.len()) };
        if n < 0 { Err(io::Error::last_os_error()) } else { Ok(n as usize) }
    }

    // ANCHOR: close
    /// Close now and report failure. `drop` can't return an error; this can.
    pub fn close(self) -> io::Result<()> {
        let fd = self.0;
        std::mem::forget(self); // we close it ourselves, so `drop` must not run
        // SAFETY: we owned `fd`, and `self` is forgotten, so nothing else closes it.
        if unsafe { libc::close(fd) } < 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }
    // ANCHOR_END: close
}

impl Drop for Fd {
    fn drop(&mut self) {
        println!("  closing fd {}", self.0);
        // SAFETY: we own this descriptor and nothing else will close it.
        unsafe { libc::close(self.0) };
    }
}
// ANCHOR_END: fd

// ANCHOR: main
fn consume(fd: Fd) {
    println!("  consume() now owns fd {}", fd.0);
} // `fd` goes out of scope here: dropped, closed

fn main() -> io::Result<()> {
    let dir = std::env::temp_dir();
    let a = Fd::open(dir.join("ch03-a.txt").to_str().unwrap())?;
    println!("opened fd {}", a.0);
    a.write("hello\n")?;

    let b = a; // move: `b` is now responsible; `a` is unusable
    println!("moved to b");
    consume(b); // move again, into the function
    println!("back in main");

    let c = Fd::open(dir.join("ch03-c.txt").to_str().unwrap())?;
    println!("opened fd {} (the number was reused)", c.0);
    c.close()?; // explicit: a failed close becomes an error we return
    println!("closed c explicitly");
    Ok(())
}
// ANCHOR_END: main
