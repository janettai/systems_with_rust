//! Storage engine, sorted-segment design (book ch. 19).
//!
//! Writes go to a write-ahead log (`wal.log`) and an in-memory sorted **memtable**.
//! When the memtable grows past a limit it is **flushed** to an immutable, sorted
//! **segment** file. Reads check the memtable, then segments from newest to oldest.
//! Only a **sparse index** (every `INDEX_EVERY`-th key of each segment) is kept in
//! memory, so memory no longer grows with the number of keys.
//!
//! ```text
//! segment file = record* index_entry* footer
//!   record      = same format as engine.rs (crc, flags, key_len, val_len, key, value), sorted by key
//!   index_entry = key_len:u32be key offset:u64be       (one per INDEX_EVERY records)
//!   footer      = index_offset:u64be index_count:u32be magic:u32be ("RKVS")
//! MANIFEST    = the live segment ids, one per line (replaced atomically)
//! ```

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::ops::Bound;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};

use crate::engine::{HEADER, Options, TOMBSTONE, decode_record, encode_record, intact_record_after};

const INDEX_EVERY: usize = 16;
const FOOTER: usize = 8 + 4 + 4;
const MAGIC: u32 = u32::from_be_bytes(*b"RKVS");

type Value = Option<Vec<u8>>; // None = deleted (a tombstone)

fn invalid(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

// ANCHOR: read_record
/// Read one record from a sequential reader, verifying its checksum.
/// Ok(None) = clean end of input; Err(InvalidData) = torn or corrupt.
fn read_record<R: Read>(r: &mut R) -> io::Result<Option<(Vec<u8>, Value)>> {
    let mut header = [0u8; HEADER];
    let mut got = 0;
    while got < HEADER {
        match r.read(&mut header[got..])? {
            0 if got == 0 => return Ok(None),
            0 => return Err(invalid("torn record header")),
            n => got += n,
        }
    }
    let key_len = u32::from_be_bytes(header[5..9].try_into().unwrap()) as usize;
    let val_len = u32::from_be_bytes(header[9..13].try_into().unwrap()) as usize;
    let mut rec = header.to_vec();
    let body = (key_len + val_len) as u64;
    if r.take(body).read_to_end(&mut rec)? as u64 != body {
        return Err(invalid("torn record body"));
    }
    let d = decode_record(&rec).ok_or_else(|| invalid("record checksum mismatch"))?;
    let value = if d.flags & TOMBSTONE != 0 { None } else { Some(d.value.to_vec()) };
    Ok(Some((d.key.to_vec(), value)))
}
// ANCHOR_END: read_record

// ======================= segments =======================

// ANCHOR: segment
/// An immutable sorted file plus its sparse index (held in memory).
struct Segment {
    id: u64,
    file: File,
    index: Vec<(Vec<u8>, u64)>, // (first key of a block, offset of that block)
    data_end: u64,              // where the records end and the index begins
}

fn segment_path(dir: &Path, id: u64) -> PathBuf {
    dir.join(format!("{id:08}.sst"))
}

/// Write `entries` (already sorted) as segment `id`, durably and atomically.
fn write_segment(dir: &Path, id: u64, entries: impl Iterator<Item = io::Result<(Vec<u8>, Value)>>) -> io::Result<Segment> {
    let tmp = dir.join(format!("{id:08}.sst.tmp"));
    let mut w = BufWriter::new(File::create(&tmp)?);
    let (mut offset, mut index, mut rec) = (0u64, Vec::new(), Vec::new());
    for (i, entry) in entries.enumerate() {
        let (key, value) = entry?;
        if i % INDEX_EVERY == 0 {
            index.push((key.clone(), offset)); // every 16th key marks the start of a block
        }
        rec.clear();
        match &value {
            Some(v) => encode_record(&key, v, 0, &mut rec)?,
            None => encode_record(&key, &[], TOMBSTONE, &mut rec)?,
        }
        w.write_all(&rec)?;
        offset += rec.len() as u64;
    }
    let data_end = offset;
    for (key, off) in &index {
        w.write_all(&(key.len() as u32).to_be_bytes())?;
        w.write_all(key)?;
        w.write_all(&off.to_be_bytes())?;
    }
    w.write_all(&data_end.to_be_bytes())?;
    w.write_all(&(index.len() as u32).to_be_bytes())?;
    w.write_all(&MAGIC.to_be_bytes())?;
    w.into_inner().map_err(|e| e.into_error())?.sync_all()?; // data durable before the name appears
    fs::rename(&tmp, segment_path(dir, id))?;
    sync_dir(dir)?;
    Ok(Segment { id, file: File::open(segment_path(dir, id))?, index, data_end })
}

impl Segment {
    /// Open an existing segment: read only its footer and sparse index, not its records.
    fn open(dir: &Path, id: u64) -> io::Result<Segment> {
        let file = File::open(segment_path(dir, id))?;
        let len = file.metadata()?.len();
        if len < FOOTER as u64 {
            return Err(invalid(format!("segment {id} too short")));
        }
        let mut footer = [0u8; FOOTER];
        file.read_exact_at(&mut footer, len - FOOTER as u64)?;
        let data_end = u64::from_be_bytes(footer[0..8].try_into().unwrap());
        let count = u32::from_be_bytes(footer[8..12].try_into().unwrap()) as usize;
        if u32::from_be_bytes(footer[12..16].try_into().unwrap()) != MAGIC || data_end > len - FOOTER as u64 {
            return Err(invalid(format!("segment {id} has a bad footer")));
        }
        let mut raw = vec![0u8; (len - FOOTER as u64 - data_end) as usize];
        file.read_exact_at(&mut raw, data_end)?;
        // `count` comes from the file: never let it size an allocation by itself.
        // Each index entry takes at least 12 bytes, so `raw` bounds the real count.
        let (mut index, mut p) = (Vec::with_capacity(count.min(raw.len() / 12)), &raw[..]);
        for _ in 0..count {
            let take = |p: &mut &[u8], n: usize| -> io::Result<Vec<u8>> {
                if p.len() < n { return Err(invalid("truncated index")); }
                let (a, b) = p.split_at(n);
                *p = b;
                Ok(a.to_vec())
            };
            let klen = u32::from_be_bytes(take(&mut p, 4)?.try_into().unwrap()) as usize;
            let key = take(&mut p, klen)?;
            let off = u64::from_be_bytes(take(&mut p, 8)?.try_into().unwrap());
            // Lookups assume keys ascend and blocks lie in order inside the data region.
            if let Some((prev_key, prev_off)) = index.last()
                && (key <= *prev_key || off < *prev_off)
            {
                return Err(invalid(format!("segment {id} index is out of order")));
            }
            if off > data_end {
                return Err(invalid(format!("segment {id} index points past its data")));
            }
            index.push((key, off));
        }
        if !p.is_empty() {
            return Err(invalid(format!("segment {id} index has trailing bytes")));
        }
        Ok(Segment { id, file, index, data_end })
    }

    /// Read the block that may contain keys >= `from`: one positioned read, no seeks.
    fn block_from(&self, from: &[u8]) -> io::Result<(Vec<u8>, usize)> {
        // Last block whose first key <= `from` (or the first block).
        let i = self.index.partition_point(|(k, _)| k.as_slice() <= from).saturating_sub(1);
        let start = self.index.get(i).map_or(self.data_end, |(_, o)| *o);
        let end = self.index.get(i + 1).map_or(self.data_end, |(_, o)| *o);
        let mut buf = vec![0u8; (end - start) as usize];
        self.file.read_exact_at(&mut buf, start)?;
        Ok((buf, i))
    }

    /// Point lookup: Some(None) means "deleted here"; None means "not in this segment".
    fn get(&self, key: &[u8]) -> io::Result<Option<Value>> {
        if self.index.is_empty() || key < self.index[0].0.as_slice() {
            return Ok(None);
        }
        let (block, _) = self.block_from(key)?;
        let mut r = &block[..];
        while let Some((k, v)) = read_record(&mut r)? {
            match k.as_slice().cmp(key) {
                std::cmp::Ordering::Less => continue,
                std::cmp::Ordering::Equal => return Ok(Some(v)),
                std::cmp::Ordering::Greater => break, // sorted: it isn't here
            }
        }
        Ok(None)
    }

    /// Every record, in key order, read sequentially (for scans and compaction).
    fn iter(&self) -> io::Result<impl Iterator<Item = io::Result<(Vec<u8>, Value)>> + use<>> {
        let mut r = BufReader::new(self.file.try_clone()?.take(self.data_end));
        Ok(std::iter::from_fn(move || read_record(&mut r).transpose()))
    }
}
// ANCHOR_END: segment

// ======================= the engine =======================

// ANCHOR: engine
pub struct SortedEngine {
    dir: PathBuf,
    opts: Options,
    wal: File,
    memtable: BTreeMap<Vec<u8>, Value>,
    memtable_bytes: usize,
    memtable_limit: usize,
    segments: Vec<Segment>, // newest first
    next_id: u64,
}

impl SortedEngine {
    pub fn open(dir: impl AsRef<Path>, opts: Options, memtable_limit: usize) -> io::Result<Self> {
        let dir = dir.as_ref().to_path_buf();
        fs::create_dir_all(&dir)?;

        // 1. Which segments are live? Only those listed in MANIFEST; anything else is garbage
        //    from a flush or compaction that crashed before publishing.
        let live: Vec<u64> = match fs::read_to_string(dir.join("MANIFEST")) {
            Ok(s) => s.lines().map(|l| l.trim().parse().map_err(|_| invalid("bad MANIFEST"))).collect::<Result<_, _>>()?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        for entry in fs::read_dir(&dir)? {
            let path = entry?.path();
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let id = name.strip_suffix(".sst").and_then(|s| s.parse::<u64>().ok());
            if name.ends_with(".tmp") || id.is_some_and(|id| !live.contains(&id)) {
                fs::remove_file(&path)?;
            }
        }
        let mut segments = live.iter().map(|&id| Segment::open(&dir, id)).collect::<io::Result<Vec<_>>>()?;
        segments.sort_by_key(|s| std::cmp::Reverse(s.id));
        let next_id = live.iter().max().map_or(1, |m| m + 1);

        // 2. Replay the WAL into the memtable; a torn tail is cut off (chapter 18).
        let wal_path = dir.join("wal.log");
        let wal = OpenOptions::new().read(true).append(true).create(true).open(&wal_path)?;
        let mut memtable = BTreeMap::new();
        let (mut good, mut bytes) = (0u64, 0usize);
        let mut r = BufReader::new(&wal);
        loop {
            match read_record(&mut r) {
                Ok(Some((k, v))) => {
                    let rec_len = HEADER + k.len() + v.as_ref().map_or(0, Vec::len);
                    good += rec_len as u64;
                    bytes += rec_len;
                    memtable.insert(k, v);
                }
                Ok(None) => break,
                Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                    // Only the end can be torn; damage followed by an intact record is
                    // corruption, and truncating would drop acknowledged writes (ch. 20, 22).
                    if let Some(at) = intact_record_after(&wal, good + 1, wal.metadata()?.len())? {
                        return Err(invalid(format!("corrupt WAL record at offset {good}, intact record at {at}")));
                    }
                    wal.set_len(good)?; // torn tail: never acknowledged
                    wal.sync_all()?;
                    break;
                }
                Err(e) => return Err(e),
            }
        }
        drop(r);
        Ok(SortedEngine { dir, opts, wal, memtable, memtable_bytes: bytes, memtable_limit, segments, next_id })
    }

    fn log_and_apply(&mut self, key: &[u8], value: Value) -> io::Result<()> {
        let mut rec = Vec::with_capacity(HEADER + key.len() + value.as_ref().map_or(0, Vec::len));
        match &value {
            Some(v) => encode_record(key, v, 0, &mut rec)?,
            None => encode_record(key, &[], TOMBSTONE, &mut rec)?,
        }
        (&self.wal).write_all(&rec)?;
        if self.opts.sync {
            self.wal.sync_data()?; // durable before we acknowledge (chapter 18)
        }
        self.memtable_bytes += rec.len();
        self.memtable.insert(key.to_vec(), value);
        if self.memtable_bytes >= self.memtable_limit {
            self.flush()?;
        }
        Ok(())
    }

    pub fn set(&mut self, key: &[u8], value: &[u8]) -> io::Result<()> {
        self.log_and_apply(key, Some(value.to_vec()))
    }

    /// Returns whether the key existed.
    pub fn delete(&mut self, key: &[u8]) -> io::Result<bool> {
        let existed = self.get(key)?.is_some();
        if existed {
            self.log_and_apply(key, None)?; // a tombstone: it must shadow older segments
        }
        Ok(existed)
    }

    pub fn get(&self, key: &[u8]) -> io::Result<Option<Vec<u8>>> {
        if let Some(v) = self.memtable.get(key) {
            return Ok(v.clone()); // newest data first
        }
        for seg in &self.segments {
            if let Some(v) = seg.get(key)? {
                return Ok(v); // the newest segment that mentions the key decides
            }
        }
        Ok(None)
    }
}
// ANCHOR_END: engine

// ANCHOR: flush
impl SortedEngine {
    fn write_manifest(&self, ids: &[u64]) -> io::Result<()> {
        let tmp = self.dir.join("MANIFEST.tmp");
        let mut f = File::create(&tmp)?;
        for id in ids {
            writeln!(f, "{id}")?;
        }
        f.sync_all()?;
        fs::rename(&tmp, self.dir.join("MANIFEST"))?; // atomic replace (chapter 18)
        sync_dir(&self.dir)
    }

    /// Turn the memtable into a new sorted segment and start a fresh WAL.
    pub fn flush(&mut self) -> io::Result<()> {
        if self.memtable.is_empty() {
            return Ok(());
        }
        let id = self.next_id;
        self.next_id += 1;
        let seg = write_segment(&self.dir, id, std::mem::take(&mut self.memtable).into_iter().map(Ok))?;
        let mut ids: Vec<u64> = self.segments.iter().map(|s| s.id).collect();
        ids.push(id);
        self.write_manifest(&ids)?; // publish: from now on the segment is part of the database
        self.segments.insert(0, seg);
        self.wal.set_len(0)?; // its records are now in the segment
        self.wal.sync_all()?;
        self.memtable_bytes = 0;
        Ok(())
    }
}
// ANCHOR_END: flush

// ANCHOR: scan_compact
impl SortedEngine {
    /// Keys in `[start, end)` (empty `end` = unbounded), newest version of each, no tombstones.
    pub fn scan(&self, start: &[u8], end: &[u8], limit: usize) -> io::Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let in_range = |k: &[u8]| k >= start && (end.is_empty() || k < end);
        let mut merged: BTreeMap<Vec<u8>, Value> = BTreeMap::new();
        for seg in self.segments.iter().rev() {
            // oldest first, so newer versions overwrite older ones
            let (block, first) = seg.block_from(start)?;
            let mut r = &block[..];
            let mut add = |k: Vec<u8>, v: Value| if in_range(&k) { merged.insert(k, v); };
            while let Some((k, v)) = read_record(&mut r)? {
                add(k, v);
            }
            for i in first + 1..seg.index.len() {
                if !end.is_empty() && seg.index[i].0.as_slice() >= end {
                    break; // later blocks start beyond the range
                }
                let (block, _) = seg.block_from(&seg.index[i].0)?;
                let mut r = &block[..];
                while let Some((k, v)) = read_record(&mut r)? {
                    add(k, v);
                }
            }
        }
        let upper = if end.is_empty() { Bound::Unbounded } else { Bound::Excluded(end) };
        for (k, v) in self.memtable.range::<[u8], _>((Bound::Included(start), upper)) {
            merged.insert(k.clone(), v.clone());
        }
        Ok(merged.into_iter().filter_map(|(k, v)| Some((k, v?))).take(limit).collect())
    }

    /// Merge every segment into one, dropping overwritten values and tombstones.
    pub fn compact(&mut self) -> io::Result<()> {
        self.flush()?;
        if self.segments.len() < 2 {
            return Ok(());
        }
        // Streaming k-way merge: one sequential reader per segment, newest first.
        let mut heads: Vec<_> = Vec::new();
        for seg in &self.segments {
            let mut it = seg.iter()?;
            let first = it.next().transpose()?;
            heads.push((it, first));
        }
        let merged = std::iter::from_fn(|| {
            // smallest key among the heads; on ties, the earliest (= newest) segment wins
            let min = heads.iter().filter_map(|(_, h)| h.as_ref().map(|(k, _)| k.clone())).min()?;
            let mut winner = None;
            for (it, head) in heads.iter_mut() {
                if head.as_ref().is_some_and(|(k, _)| *k == min) {
                    let (k, v) = head.take().unwrap();
                    winner.get_or_insert((k, v)); // first match = newest
                    *head = match it.next().transpose() {
                        Ok(h) => h,
                        Err(e) => return Some(Err(e)),
                    };
                }
            }
            winner.map(Ok)
        });
        // Drop tombstones: nothing older than this new segment will remain to be shadowed.
        let live = merged.filter(|item| !matches!(item, Ok((_, None))));
        let id = self.next_id;
        self.next_id += 1;
        let seg = write_segment(&self.dir, id, live)?; // streamed: never all in memory at once
        self.write_manifest(&[id])?; // publish first...
        for old in std::mem::replace(&mut self.segments, vec![seg]) {
            fs::remove_file(segment_path(&self.dir, old.id))?; // ...then delete
        }
        sync_dir(&self.dir)
    }

    /// (memtable keys, segments, total sparse-index entries held in memory)
    pub fn syncs_writes(&self) -> bool {
        self.opts.sync
    }

    pub fn stats(&self) -> (usize, usize, usize) {
        (self.memtable.len(), self.segments.len(), self.segments.iter().map(|s| s.index.len()).sum())
    }
}
// ANCHOR_END: scan_compact

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn opts() -> Options {
        Options { sync: false, max_segment_bytes: u64::MAX }
    }

    #[test]
    fn bit_flip_early_in_wal_is_an_error_not_a_torn_tail() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = SortedEngine::open(dir.path(), opts(), 1 << 20).unwrap();
        for i in 0..10u32 {
            e.set(&i.to_be_bytes(), b"value").unwrap();
        }
        drop(e);
        let path = dir.path().join("wal.log");
        let mut data = fs::read(&path).unwrap();
        data[HEADER + 1] ^= 0x01;
        fs::write(&path, data).unwrap();
        let err = SortedEngine::open(dir.path(), opts(), 1 << 20).err().expect("must not drop 9 good records");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

// ANCHOR: fuzz_regressions
    /// Inputs `cargo fuzz` found (ch. 20). Each once crashed `open` or `get`.
    #[test]
    fn fuzz_regressions() {
        let cases: [(&str, &[u8]); 3] = [
            ("count_drives_allocation", &[226, 226, 1, 0, 0, 0, 226, 226, 0, 59, 226, 226, 64, 226, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 226, 10, 0, 0, 82, 75, 86, 83]),
            ("data_end_inside_footer", &[0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 9, 0, 0, 0, 0, 82, 75, 86, 83]),
            ("index_offsets_backwards", &[0, 0, 0, 0, 0, 0, 93, 82, 75, 6, 0, 0, 0, 0, 0, 0, 93, 82, 75, 86, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 63, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 82, 75, 86, 83]),
        ];
        for (name, bytes) in cases {
            let dir = tempfile::tempdir().unwrap();
            fs::write(dir.path().join("00000001.sst"), bytes).unwrap();
            fs::write(dir.path().join("MANIFEST"), "1\n").unwrap();
            if let Ok(e) = SortedEngine::open(dir.path(), opts(), 1 << 20) {
                let _ = e.get(b"k");
                let _ = e.scan(b"", b"", usize::MAX);
                panic!("{name}: a corrupt segment should be refused");
            }
        }
    }
// ANCHOR_END: fuzz_regressions

    #[test]
    fn get_across_memtable_and_segments() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = SortedEngine::open(dir.path(), opts(), 200).unwrap();
        for i in 0..100u32 {
            e.set(format!("k{i:03}").as_bytes(), format!("v{i}").as_bytes()).unwrap();
        }
        assert!(e.stats().1 > 1, "expected several segments");
        e.delete(b"k050").unwrap();
        assert_eq!(e.get(b"k007").unwrap(), Some(b"v7".to_vec()));
        assert_eq!(e.get(b"k050").unwrap(), None);
        let scan = e.scan(b"k048", b"k053", 100).unwrap();
        let keys: Vec<_> = scan.iter().map(|(k, _)| String::from_utf8_lossy(k).into_owned()).collect();
        assert_eq!(keys, ["k048", "k049", "k051", "k052"]);
        drop(e);
        let e = SortedEngine::open(dir.path(), opts(), 200).unwrap();
        assert_eq!(e.get(b"k050").unwrap(), None);
        assert_eq!(e.get(b"k099").unwrap(), Some(b"v99".to_vec()));
    }

    #[derive(Debug, Clone)]
    enum Op { Set(u8, Vec<u8>), Del(u8), Reopen, Flush, Compact }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            6 => (0..24u8, proptest::collection::vec(any::<u8>(), 0..20)).prop_map(|(k, v)| Op::Set(k, v)),
            3 => (0..24u8).prop_map(Op::Del),
            1 => Just(Op::Reopen),
            1 => Just(Op::Flush),
            1 => Just(Op::Compact),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]
        /// The sorted engine must behave exactly like a BTreeMap, through flushes,
        /// compactions and restarts.
        #[test]
        fn matches_btreemap_model(ops in proptest::collection::vec(op(), 1..100)) {
            let dir = tempfile::tempdir().unwrap();
            let mut e = SortedEngine::open(dir.path(), opts(), 120).unwrap();
            let mut model = BTreeMap::<Vec<u8>, Vec<u8>>::new();
            for op in ops {
                match op {
                    Op::Set(k, v) => { e.set(&[k], &v).unwrap(); model.insert(vec![k], v); }
                    Op::Del(k) => prop_assert_eq!(e.delete(&[k]).unwrap(), model.remove(&vec![k]).is_some()),
                    Op::Reopen => { drop(e); e = SortedEngine::open(dir.path(), opts(), 120).unwrap(); }
                    Op::Flush => e.flush().unwrap(),
                    Op::Compact => e.compact().unwrap(),
                }
            }
            for k in 0..24u8 {
                prop_assert_eq!(e.get(&[k]).unwrap(), model.get(&vec![k]).cloned());
            }
            let all = e.scan(b"", b"", usize::MAX).unwrap();
            prop_assert_eq!(all, model.into_iter().collect::<Vec<_>>());
        }
    }
}
