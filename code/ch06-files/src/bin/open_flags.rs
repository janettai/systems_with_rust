//! OpenOptions is a typed front end for open(2)'s flags.
use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};

// ANCHOR: all
fn main() -> io::Result<()> {
    let path = std::env::temp_dir().join("ch06-flags.txt");
    let _ = fs::remove_file(&path);

    // O_WRONLY | O_CREAT | O_EXCL: create, but fail if it already exists.
    let mut f = OpenOptions::new().write(true).create_new(true).open(&path)?;
    f.write_all(b"first version\n")?;
    let again = OpenOptions::new().write(true).create_new(true).open(&path);
    println!("create_new twice: {:?}", again.map(|_| ()).map_err(|e| e.kind()));

    // O_WRONLY without O_TRUNC: overwrite in place from offset 0.
    OpenOptions::new().write(true).open(&path)?.write_all(b"FIRST")?;
    println!("after overwrite:  {:?}", fs::read_to_string(&path)?);

    // O_WRONLY | O_APPEND: every write goes to the current end.
    OpenOptions::new().append(true).open(&path)?.write_all(b"appended\n")?;
    println!("after append:     {:?}", fs::read_to_string(&path)?);

    // O_WRONLY | O_TRUNC: cut to length 0 on open.
    OpenOptions::new().write(true).truncate(true).open(&path)?.write_all(b"fresh\n")?;
    println!("after truncate:   {:?}", fs::read_to_string(&path)?);

    // O_RDONLY: the default. Writing through it fails (chapter 5: EBADF).
    let mut ro = OpenOptions::new().read(true).open(&path)?;
    let mut s = String::new();
    ro.read_to_string(&mut s)?;
    println!("read-only write:  {:?}", ro.write(b"x").map_err(|e| e.raw_os_error()));
    Ok(())
}
// ANCHOR_END: all
