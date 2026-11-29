//! Many small writes: straight to the kernel vs through a BufWriter.
use ch07_cat::CountWrites;
use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::time::Instant;

// ANCHOR: all
fn number_lines(out: &mut impl Write, lines: usize) -> io::Result<()> {
    for i in 1..=lines {
        writeln!(out, "{i:>6}  the quick brown fox")?; // formats in pieces: several write calls
    }
    out.flush()
}

fn main() -> io::Result<()> {
    let lines = 100_000;
    let path = std::env::temp_dir().join("ch07-lines.txt");

    let mut raw = CountWrites { inner: File::create(&path)?, calls: 0 };
    let t = Instant::now();
    number_lines(&mut raw, lines)?;
    println!("direct to File:  {:>7} write calls  {:>6.1} ms", raw.calls, t.elapsed().as_secs_f64() * 1e3);

    let counted = CountWrites { inner: File::create(&path)?, calls: 0 };
    let mut buffered = BufWriter::new(counted); // 8 KiB buffer by default
    let t = Instant::now();
    number_lines(&mut buffered, lines)?;
    let calls = buffered.get_ref().calls;
    println!("via BufWriter:   {:>7} write calls  {:>6.1} ms", calls, t.elapsed().as_secs_f64() * 1e3);
    println!("file size: {} bytes", std::fs::metadata(&path)?.len());
    Ok(())
}
// ANCHOR_END: all
