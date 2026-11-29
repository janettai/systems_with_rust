//! Memory-mapped files: fast, simple, and an unsafe contract with the rest of the system.
use memmap2::Mmap;
use std::fs::{File, OpenOptions};
use std::io::Write;

// ANCHOR: all
fn main() -> std::io::Result<()> {
    let path = std::env::temp_dir().join("ch09-mapped.bin");
    let mut f = File::create(&path)?;
    f.write_all(&vec![1u8; 1 << 20])?; // 1 MiB of ones
    drop(f);

    let file = File::open(&path)?;
    // SAFETY: we promise that nobody modifies or truncates the file while `map` is alive.
    // (Section 9 breaks that promise.)
    let map = unsafe { Mmap::map(&file)? };
    let sum: u64 = map.iter().map(|&b| b as u64).sum(); // the file, read as a &[u8]
    println!("mapped {} bytes at {:p}, sum = {sum}", map.len(), map.as_ptr());

    if std::env::args().nth(1).as_deref() == Some("truncate") {
        // Another handle (in real life: another process) shrinks the file underneath us.
        OpenOptions::new().write(true).open(&path)?.set_len(0)?;
        println!("file truncated to 0 bytes; reading map[0]...");
        let first = map[0]; // a plain slice index, bounds-checked against the OLD length
        println!("map[0] = {first}");
    }
    Ok(())
}
// ANCHOR_END: all
