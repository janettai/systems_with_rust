//! Replacing a file's contents: the naive way, the atomic way, and a crash in between.
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;
use std::process::Command;
use std::time::Duration;

// ANCHOR: naive
fn replace_naive(path: &Path, data: &[u8]) -> io::Result<()> {
    let mut f = File::create(path)?; // O_TRUNC: the old contents are gone right now
    for chunk in data.chunks(64 * 1024) {
        f.write_all(chunk)?;
        std::thread::sleep(Duration::from_millis(5)); // a slow write: a wide crash window
    }
    f.sync_all()
}
// ANCHOR_END: naive

// ANCHOR: atomic
fn replace_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    let mut f = File::create(&tmp)?; // 1. write the new version beside the old one
    for chunk in data.chunks(64 * 1024) {
        f.write_all(chunk)?;
        std::thread::sleep(Duration::from_millis(5));
    }
    f.sync_all()?; //                      2. its data is on disk
    fs::rename(&tmp, path)?; //            3. atomically swap the name to the new inode
    File::open(path.parent().unwrap())?.sync_all() // 4. make the rename itself durable
}
// ANCHOR_END: atomic

// ANCHOR: crash_test
fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let path = std::env::current_dir()?.join("target/ch18-config.dat");
    if args.len() == 3 {
        // Child mode: replace the file with 4 MiB of 'N's, the requested way.
        let new = vec![b'N'; 4 << 20];
        return if args[1] == "atomic" { replace_atomic(&path, &new) } else { replace_naive(&path, &new) };
    }
    for mode in ["naive", "atomic"] {
        let mut outcomes = std::collections::BTreeMap::new();
        for trial in 0..20u64 {
            fs::write(&path, vec![b'O'; 4 << 20])?; // the old version: 4 MiB of 'O's
            let _ = fs::remove_file(path.with_extension("tmp"));
            let mut child = Command::new(&args[0]).args([mode, "child"]).spawn()?;
            std::thread::sleep(Duration::from_millis(20 + trial * 29 % 480)); // crash at various points
            child.kill()?; // SIGKILL: no chance to clean up
            child.wait()?;
            let data = fs::read(&path).unwrap_or_default();
            let outcome = match (data.len(), data.first(), data.last()) {
                (n, Some(b'O'), Some(b'O')) if n == 4 << 20 => "old version, complete".to_string(),
                (n, Some(b'N'), Some(b'N')) if n == 4 << 20 => "new version, complete".to_string(),
                (0, _, _) => "EMPTY FILE".to_string(),
                (n, _, _) => format!("TRUNCATED ({} KiB of 4096)", n >> 10),
            };
            let key = if outcome.starts_with("TRUNC") { "TRUNCATED (partial new version)".to_string() } else { outcome };
            *outcomes.entry(key).or_insert(0) += 1;
        }
        println!("{mode:<7} 20 crashes -> {outcomes:?}");
    }
    Ok(())
}
// ANCHOR_END: crash_test
