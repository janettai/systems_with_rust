//! A writer wrapper that counts write calls: on a `File`, one call = one system call.
use std::io::{self, Write};

// ANCHOR: counting
pub struct CountWrites<W> {
    pub inner: W,
    pub calls: usize,
}

impl<W: Write> Write for CountWrites<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.calls += 1;
        self.inner.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}
// ANCHOR_END: counting
