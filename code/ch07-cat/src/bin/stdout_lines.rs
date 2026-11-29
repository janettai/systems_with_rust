//! Rust's stdout is line-buffered even when redirected. How much does that cost?
use std::io::{self, BufWriter, Write};

// ANCHOR: all
fn main() -> io::Result<()> {
    let mode = std::env::args().nth(1).unwrap_or_default();
    let n = 1_000_000;
    match mode.as_str() {
        "println" => {
            for i in 0..n {
                println!("line {i}"); // locks stdout, writes, flushes at the newline
            }
        }
        _ => {
            let mut out = BufWriter::new(io::stdout().lock()); // one lock, 8 KiB batches
            for i in 0..n {
                writeln!(out, "line {i}")?;
            }
            out.flush()?;
        }
    }
    Ok(())
}
// ANCHOR_END: all
