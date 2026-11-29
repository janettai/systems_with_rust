//! Read lines through a small fixed buffer, handling lines split across reads.
use std::io::{self, Read};

// ANCHOR: reader
/// Calls `on_line` with each complete line (without the newline).
/// Uses one fixed buffer for the whole input; lines must fit in it.
fn for_each_line<R: Read>(mut src: R, buf: &mut [u8], mut on_line: impl FnMut(&[u8])) -> io::Result<()> {
    let mut filled = 0; // buf[..filled] holds bytes not yet processed
    loop {
        // Read into the unfilled part: (buffer, offset = filled, length = rest).
        let n = src.read(&mut buf[filled..])?;
        if n == 0 {
            if filled > 0 {
                on_line(&buf[..filled]); // last line had no trailing newline
            }
            return Ok(());
        }
        filled += n;

        // Hand out every complete line as a borrowed view.
        let mut start = 0;
        while let Some(pos) = buf[start..filled].iter().position(|&b| b == b'\n') {
            on_line(&buf[start..start + pos]);
            start += pos + 1;
        }

        // Move the partial line (if any) to the front, ready for the next read.
        buf.copy_within(start..filled, 0);
        filled -= start;
        if filled == buf.len() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "line longer than buffer"));
        }
    }
}
// ANCHOR_END: reader

// ANCHOR: main
fn main() -> io::Result<()> {
    let mut buf = [0u8; 16]; // deliberately tiny, to force lines across reads
    let mut count = 0;
    for_each_line(io::stdin().lock(), &mut buf, |line| {
        count += 1;
        println!("{count:>3}: {}", String::from_utf8_lossy(line));
    })?;
    Ok(())
}
// ANCHOR_END: main
