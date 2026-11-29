//! Fault injection by brute force: damage rkv's log at every byte and every bit,
//! reopen, and check what the engine believes.
use rkv::engine::{Engine, Options};
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

type State = BTreeMap<Vec<u8>, Vec<u8>>;

fn opts() -> Options {
    Options { sync: false, max_segment_bytes: u64::MAX } // one segment: the newest
}

// ANCHOR: history
/// Run a workload, remembering the log length and the expected state after every write.
fn history(dir: &Path) -> (Vec<u64>, Vec<State>) {
    let mut e = Engine::open(dir, opts()).unwrap();
    let (mut ends, mut states, mut model) = (vec![0], vec![State::new()], State::new());
    for i in 0..30u32 {
        let key = format!("k{}", i % 10).into_bytes();
        if i % 7 == 6 {
            e.delete(&key).unwrap();
            model.remove(&key);
        } else {
            let value = format!("value-{i}").into_bytes();
            e.set(&key, &value).unwrap();
            model.insert(key, value);
        }
        ends.push(e.stats().total_bytes);
        states.push(model.clone());
    }
    (ends, states)
}

/// Open `log` as a fresh database and read back everything in it.
fn recover(dir: &Path, log: &[u8]) -> std::io::Result<State> {
    let _ = fs::remove_dir_all(dir);
    fs::create_dir_all(dir)?;
    fs::write(dir.join("00000001.log"), log)?;
    let e = Engine::open(dir, opts())?;
    Ok(e.scan(b"", b"", usize::MAX)?.into_iter().collect())
}
// ANCHOR_END: history

fn main() {
    let tmp = tempfile::tempdir().unwrap();
    let (ends, states) = history(&tmp.path().join("orig"));
    let log = fs::read(tmp.path().join("orig/00000001.log")).unwrap();
    let scratch = tmp.path().join("scratch");
    let n = states.len() - 1;
    println!("log: {} bytes, {n} records", log.len());

    // ANCHOR: truncate
    // 1. A crash can cut the log at any byte. Every cut must recover exactly the
    //    writes that were completely on disk, and the database must stay writable.
    let mut bad = 0;
    for cut in 0..=log.len() {
        let complete = ends.iter().rposition(|&e| e <= cut as u64).unwrap();
        let got = recover(&scratch, &log[..cut]).unwrap();
        // Write after recovery, then recover again: the new write must survive.
        let mut e = Engine::open(&scratch, opts()).unwrap();
        e.set(b"after", b"crash").unwrap();
        drop(e);
        let again = Engine::open(&scratch, opts()).unwrap();
        let survived = again.get(b"after").unwrap().is_some();
        if got != states[complete] || !survived {
            bad += 1;
        }
    }
    println!("truncation: {} cut points, {bad} wrong", log.len() + 1);
    // ANCHOR_END: truncate

    // ANCHOR: flip
    // 2. Media errors flip bits anywhere. A damaged log may be refused, but the engine
    //    must never serve wrong data, and it must never silently drop acknowledged writes.
    let (mut refused, mut wrong, mut lost_hist) = (0, 0, BTreeMap::<usize, usize>::new());
    for pos in 0..log.len() {
        for bit in 0..8 {
            let mut damaged = log.clone();
            damaged[pos] ^= 1 << bit;
            match recover(&scratch, &damaged) {
                Err(_) => refused += 1,
                Ok(got) => match states.iter().rposition(|s| *s == got) {
                    Some(k) => *lost_hist.entry(n - k).or_default() += 1,
                    None => wrong += 1,
                },
            }
        }
    }
    println!("bit flips: {} total", log.len() * 8);
    println!("  refused to open:          {refused}");
    println!("  served wrong data:        {wrong}");
    let last = lost_hist.get(&1).copied().unwrap_or(0);
    let more: usize = lost_hist.iter().filter(|(l, _)| **l > 1).map(|(_, c)| c).sum();
    println!("  opened, lost last write:  {last}");
    println!("  opened, lost 2+ writes:   {more}");
    println!("  worst silent loss:        {} writes", lost_hist.keys().max().unwrap_or(&0));
    // ANCHOR_END: flip
}
