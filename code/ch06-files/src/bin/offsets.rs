//! Who owns the file offset? Two opens vs one open plus dup.
use std::fs::{self, File};
use std::io::{self, Read};

fn read5(f: &mut File) -> io::Result<String> {
    let mut buf = [0u8; 5];
    f.read_exact(&mut buf)?;
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

// ANCHOR: all
fn main() -> io::Result<()> {
    let path = std::env::temp_dir().join("ch06-offsets.txt");
    fs::write(&path, "AAAAABBBBBCCCCCDDDDD")?;

    // Two independent opens: two open file descriptions, two offsets.
    let mut a = File::open(&path)?;
    let mut b = File::open(&path)?;
    println!("separate opens: a={} b={} a={}", read5(&mut a)?, read5(&mut b)?, read5(&mut a)?);

    // try_clone() is dup(): a second descriptor for the SAME open file description.
    let mut c = File::open(&path)?;
    let mut d = c.try_clone()?;
    println!("dup'd handles:  c={} d={} c={}", read5(&mut c)?, read5(&mut d)?, read5(&mut c)?);
    Ok(())
}
// ANCHOR_END: all
