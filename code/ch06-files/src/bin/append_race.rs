//! Two writers, one file: with and without O_APPEND.
use std::fs::{self, OpenOptions};
use std::io::{self, Write};

// ANCHOR: all
fn two_writers(append: bool) -> io::Result<String> {
    let path = std::env::temp_dir().join("ch06-race.log");
    fs::write(&path, "")?;
    let open = || OpenOptions::new().write(true).append(append).open(&path);
    let (mut w1, mut w2) = (open()?, open()?);
    w1.write_all(b"writer-1 line A\n")?;
    w2.write_all(b"writer-2 line A\n")?;
    w1.write_all(b"writer-1 line B\n")?;
    w2.write_all(b"writer-2 line B\n")?;
    fs::read_to_string(&path)
}

fn main() -> io::Result<()> {
    println!("without O_APPEND:\n{}", two_writers(false)?);
    println!("with O_APPEND:\n{}", two_writers(true)?);
    Ok(())
}
// ANCHOR_END: all
