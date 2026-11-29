//! What the kernel knows about a file, and what a name really is.
use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::{MetadataExt, PermissionsExt};

fn show(label: &str, m: &fs::Metadata) {
    println!("{label:<22} ino {:<10} links {}  size {:>3}  mode {:o}", m.ino(), m.nlink(), m.len(), m.permissions().mode() & 0o7777);
}

// ANCHOR: all
fn main() -> io::Result<()> {
    let dir = std::env::temp_dir().join("ch06-meta");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir(&dir)?;
    let (a, b) = (dir.join("a.txt"), dir.join("b.txt"));

    fs::write(&a, "hello, inode\n")?; // created with mode 0o666, minus the umask
    show("a.txt", &fs::metadata(&a)?);

    fs::hard_link(&a, &b)?; // a second name for the same inode
    show("b.txt (hard link)", &fs::metadata(&b)?);

    let mut open = File::open(&a)?;
    fs::remove_file(&a)?; // remove one name
    fs::remove_file(&b)?; // and the other: no names left
    show("open handle", &open.metadata()?);
    let mut s = String::new();
    open.read_to_string(&mut s)?;
    println!("still readable: {s:?}");
    println!("directory now: {:?}", fs::read_dir(&dir)?.count());
    Ok(())
} // `open` dropped: last reference gone, the kernel frees the inode and its data
// ANCHOR_END: all
