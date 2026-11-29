//! What `write_all` does for you: loop on short writes, retry on EINTR.
use std::io::{self, ErrorKind, Write};

// ANCHOR: write_all
fn my_write_all(w: &mut impl Write, mut buf: &[u8]) -> io::Result<usize> {
    let mut calls = 0;
    while !buf.is_empty() {
        calls += 1;
        match w.write(buf) {
            Ok(0) => return Err(io::Error::new(ErrorKind::WriteZero, "wrote 0 bytes")),
            Ok(n) => buf = &buf[n..], // the kernel took n bytes; the rest is still ours
            Err(e) if e.kind() == ErrorKind::Interrupted => continue, // a signal: just retry
            Err(e) => return Err(e),
        }
    }
    Ok(calls)
}
// ANCHOR_END: write_all

// ANCHOR: flaky
/// A test double: accepts at most 1000 bytes per call, and every third call
/// fails with `Interrupted`, as a real descriptor might under signals.
struct Flaky<W> {
    inner: W,
    calls: usize,
}

impl<W: Write> Write for Flaky<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.calls += 1;
        if self.calls.is_multiple_of(3) {
            return Err(ErrorKind::Interrupted.into());
        }
        let n = buf.len().min(1000);
        self.inner.write(&buf[..n])
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}
// ANCHOR_END: flaky

// ANCHOR: main
fn main() -> io::Result<()> {
    let data = vec![b'x'; 10_000];

    let mut naive = Flaky { inner: Vec::new(), calls: 0 };
    let n = naive.write(&data)?; // one call, result ignored beyond `n`
    println!("single write():  {n} of {} bytes written", data.len());

    let mut looped = Flaky { inner: Vec::new(), calls: 0 };
    let calls = my_write_all(&mut looped, &data)?;
    println!("my_write_all():  {} of {} bytes in {calls} calls", looped.inner.len(), data.len());
    Ok(())
}
// ANCHOR_END: main
