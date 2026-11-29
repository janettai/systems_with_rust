//! Damage an rkv data directory in two ways and reopen it.
use rkv::engine::{Engine, Options};
use std::fs::{self, OpenOptions};

// ANCHOR: all
fn main() -> std::io::Result<()> {
    let dir = std::env::current_dir()?.join("target/ch18-recovery");
    let _ = fs::remove_dir_all(&dir);
    let opts = || Options { sync: true, max_segment_bytes: 4096 };
    {
        let mut e = Engine::open(&dir, opts())?;
        for i in 0..100u32 {
            e.set(format!("key{i:03}").as_bytes(), &[b'v'; 50])?;
        }
        println!("wrote 100 keys: {:?}", e.stats());
    }
    let mut segs: Vec<_> = fs::read_dir(&dir)?.filter_map(|e| e.ok()).map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "log")).collect();
    segs.sort();

    // 1. A torn write: the last record of the newest segment is cut short.
    let newest = segs.last().unwrap();
    let len = fs::metadata(newest)?.len();
    OpenOptions::new().write(true).open(newest)?.set_len(len - 20)?;
    let e = Engine::open(&dir, opts())?;
    println!("after tearing the tail: {:?} (key099 = {:?})", e.stats(), e.get(b"key099")?.map(|v| v.len()));
    drop(e);

    // 2. A flipped bit in an older, sealed segment.
    let oldest = &segs[0];
    let mut bytes = fs::read(oldest)?;
    bytes[30] ^= 0x01;
    fs::write(oldest, bytes)?;
    match Engine::open(&dir, opts()) {
        Ok(_) => println!("opened?!"),
        Err(e) => println!("after flipping one bit: refused to open: {e}"),
    }
    Ok(())
}
// ANCHOR_END: all
