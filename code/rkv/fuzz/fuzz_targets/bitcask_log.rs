//! Recovery reads whatever a crash (or a bad disk) left behind. It must never crash.
#![no_main]
use libfuzzer_sys::fuzz_target;
use rkv::engine::{Engine, Options};
use std::sync::LazyLock;

static DIR: LazyLock<tempfile::TempDir> = LazyLock::new(|| tempfile::tempdir().unwrap());

fuzz_target!(|data: &[u8]| {
    let dir = DIR.path();
    for entry in std::fs::read_dir(dir).unwrap() {
        std::fs::remove_file(entry.unwrap().path()).unwrap();
    }
    std::fs::write(dir.join("00000001.log"), data).unwrap();
    let opts = Options { sync: false, max_segment_bytes: u64::MAX };
    if let Ok(engine) = Engine::open(dir, opts) {
        for (key, value) in engine.scan(b"", b"", usize::MAX).unwrap() {
            assert_eq!(engine.get(&key).unwrap(), Some(value));
        }
    }
});
