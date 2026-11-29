//! A BufWriter holds data until it is flushed. Some exits never flush it.
use std::io::{BufWriter, Write};

// ANCHOR: all
fn main() {
    let path = std::env::temp_dir().join("ch07-lost.txt");
    let mut out = BufWriter::new(std::fs::File::create(&path).unwrap());
    for i in 0..1000 {
        writeln!(out, "record {i}").unwrap();
    }
    let mode = std::env::args().nth(1).unwrap_or_default();
    if mode == "exit" {
        std::process::exit(0); // destructors don't run: the buffered tail is lost
    }
    if mode == "flush" {
        out.flush().unwrap(); // errors surface here, where we can handle them
    }
    drop(out); // a drop flushes too, but ignores any error
    let text = std::fs::read_to_string(&path).unwrap();
    println!("lines on disk: {}", text.lines().count());
}
// ANCHOR_END: all
