//! Read and write at an explicit offset, without moving the shared one.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::FileExt;

// ANCHOR: all
fn main() -> io::Result<()> {
    let path = std::env::temp_dir().join("ch06-records.bin");
    fs::write(&path, [0u8; 32])?;
    let f = OpenOptions::new().read(true).write(true).open(&path)?;

    // Fixed-size records: record i lives at offset i * 8. pwrite/pread need no seek.
    for i in 0..4u64 {
        f.write_all_at(&(i * 100).to_be_bytes(), i * 8)?;
    }
    let mut rec = [0u8; 8];
    f.read_exact_at(&mut rec, 2 * 8)?;
    println!("record 2 = {}", u64::from_be_bytes(rec));

    // The ordinary offset never moved:
    let mut f2: &File = &f;
    println!("offset after pread/pwrite: {}", f2.stream_position()?);

    // Seek-then-read is two steps; another user of the same description could move it in between.
    f2.seek(SeekFrom::Start(3 * 8))?;
    f2.read_exact(&mut rec)?;
    println!("record 3 = {}, offset now {}", u64::from_be_bytes(rec), f2.stream_position()?);
    Ok(())
}
// ANCHOR_END: all
