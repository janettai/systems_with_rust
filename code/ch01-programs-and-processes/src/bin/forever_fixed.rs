//! Same loop, but treat a closed pipe as "the reader is done".
#![allow(clippy::for_unbounded_range)] // the loop ends when the write fails
use std::io::{self, Write};

// ANCHOR: all
fn main() -> io::Result<()> {
    let mut out = io::stdout().lock();
    for i in 0u64.. {
        if let Err(e) = writeln!(out, "line {i}") {
            if e.kind() == io::ErrorKind::BrokenPipe {
                return Ok(()); // the reader went away: a normal way to finish
            }
            return Err(e);
        }
    }
    Ok(())
}
// ANCHOR_END: all
