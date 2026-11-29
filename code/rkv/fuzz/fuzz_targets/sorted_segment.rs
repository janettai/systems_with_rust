//! A segment file is untrusted input too: disks rot, and files get copied around.
//! Whatever is in it, opening and reading must return data or an error, never crash.
#![no_main]
use libfuzzer_sys::fuzz_target;
use rkv::engine::Options;
use rkv::sorted::SortedEngine;
use std::sync::LazyLock;

// ANCHOR: target
static DIR: LazyLock<tempfile::TempDir> = LazyLock::new(|| tempfile::tempdir().unwrap());

fuzz_target!(|data: &[u8]| {
    let dir = DIR.path();
    let _ = std::fs::remove_file(dir.join("wal.log"));
    std::fs::write(dir.join("00000001.sst"), data).unwrap();
    std::fs::write(dir.join("MANIFEST"), "1\n").unwrap();
    let opts = Options { sync: false, ..Options::default() };
    if let Ok(engine) = SortedEngine::open(dir, opts, 1 << 20) {
        let _ = engine.get(b"k");
        let _ = engine.scan(b"", b"", usize::MAX);
    }
});
// ANCHOR_END: target
