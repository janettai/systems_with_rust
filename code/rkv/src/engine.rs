//! Storage engine, Bitcask design (book ch. 18–19).
//!
//! Data lives in append-only segment files `NNNNNNNN.log`. An in-memory ordered
//! index maps each live key to the location of its latest record. Recovery replays
//! every segment in id order and truncates a torn tail in the newest one.
//!
//! ```text
//! record = crc:u32be flags:u8 key_len:u32be val_len:u32be key val
//!          crc covers everything after itself; flags bit 0 = tombstone
//! ```
//!
//! Compaction rewrites live records into fresh segments, then publishes the new
//! lowest live segment id in `MANIFEST` (written via atomic rename) before deleting
//! the old files. On open, any segment below the manifest's id is garbage.
//!
//! Prototype limitation (fixed by the sorted-segment upgrade in ch. 19): the whole
//! key set must fit in memory.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Write};
use std::ops::Bound;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

pub(crate) const HEADER: usize = 4 + 1 + 4 + 4;
pub(crate) const TOMBSTONE: u8 = 1;
const MANIFEST: &str = "MANIFEST";

#[derive(Debug, Clone)]
pub struct Options {
    /// fsync after every write. Off = faster, but acknowledged writes can be lost on power failure.
    pub sync: bool,
    /// Start a new segment once the active one reaches this size.
    pub max_segment_bytes: u64,
}

impl Default for Options {
    fn default() -> Self {
        Options { sync: true, max_segment_bytes: 64 * 1024 * 1024 }
    }
}

#[derive(Debug, Clone, Copy)]
struct Loc {
    segment: u32,
    offset: u64,
    len: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stats {
    pub keys: usize,
    pub segments: usize,
    pub live_bytes: u64,
    pub total_bytes: u64,
}

pub struct Engine {
    dir: PathBuf,
    opts: Options,
    index: BTreeMap<Vec<u8>, Loc>,
    segments: BTreeMap<u32, File>,
    active: u32,
    active_len: u64,
    total_bytes: u64,
    live_bytes: u64,
    commit: Arc<Commit>,
    group_commit: bool,
    batch: Vec<u8>,                       // encoded records not yet written (group commit)
    batch_entries: Vec<(Vec<u8>, u8, u32)>, // (key, flags, record length) for each of them
    seq: u64,                             // deferred writes issued so far
}

fn segment_path(dir: &Path, id: u32) -> PathBuf {
    dir.join(format!("{id:08}.log"))
}

fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

fn invalid(msg: String) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg)
}

// ANCHOR: encode_record
pub(crate) fn encode_record(key: &[u8], value: &[u8], flags: u8, out: &mut Vec<u8>) -> io::Result<()> {
    let too_big = |what| io::Error::new(io::ErrorKind::InvalidInput, format!("{what} too large"));
    let key_len = u32::try_from(key.len()).map_err(|_| too_big("key"))?;
    let val_len = u32::try_from(value.len()).map_err(|_| too_big("value"))?;
    let start = out.len();
    out.extend_from_slice(&[0; 4]);
    out.push(flags);
    out.extend_from_slice(&key_len.to_be_bytes());
    out.extend_from_slice(&val_len.to_be_bytes());
    out.extend_from_slice(key);
    out.extend_from_slice(value);
    let crc = crc32fast::hash(&out[start + 4..]);
    out[start..start + 4].copy_from_slice(&crc.to_be_bytes());
    Ok(())
}
// ANCHOR_END: encode_record

pub(crate) struct Decoded<'a> {
    pub(crate) flags: u8,
    pub(crate) key: &'a [u8],
    pub(crate) value: &'a [u8],
}

// ANCHOR: decode_record
/// Decode a record from exactly `buf`, verifying its checksum.
pub(crate) fn decode_record(buf: &[u8]) -> Option<Decoded<'_>> {
    let header = buf.get(..HEADER)?;
    let crc = u32::from_be_bytes(header[0..4].try_into().unwrap());
    let flags = header[4];
    let key_len = u32::from_be_bytes(header[5..9].try_into().unwrap()) as usize;
    let val_len = u32::from_be_bytes(header[9..13].try_into().unwrap()) as usize;
    if buf.len() != HEADER + key_len + val_len || crc32fast::hash(&buf[4..]) != crc {
        return None;
    }
    let (key, value) = buf[HEADER..].split_at(key_len);
    Some(Decoded { flags, key, value })
}
// ANCHOR_END: decode_record

// ANCHOR: scan_record
enum Scanned {
    Record { flags: u8, key: Vec<u8>, len: u32 },
    Eof,
    Corrupt,
}

/// Read the next record from a sequential reader during recovery.
fn scan_record<R: Read>(r: &mut R, buf: &mut Vec<u8>) -> io::Result<Scanned> {
    buf.clear();
    buf.resize(HEADER, 0);
    let mut got = 0;
    while got < HEADER {
        match r.read(&mut buf[got..])? {
            0 if got == 0 => return Ok(Scanned::Eof),
            0 => return Ok(Scanned::Corrupt), // torn header
            n => got += n,
        }
    }
    let key_len = u32::from_be_bytes(buf[5..9].try_into().unwrap()) as usize;
    let val_len = u32::from_be_bytes(buf[9..13].try_into().unwrap()) as usize;
    let body = key_len + val_len;
    // A corrupt length field must not make us allocate gigabytes: read via `take`.
    let read = r.take(body as u64).read_to_end(buf)?;
    if read < body {
        return Ok(Scanned::Corrupt); // torn body
    }
    match decode_record(buf) {
        Some(d) => Ok(Scanned::Record {
            flags: d.flags,
            key: d.key.to_vec(),
            len: buf.len() as u32,
        }),
        None => Ok(Scanned::Corrupt),
    }
}
// ANCHOR_END: scan_record

// ANCHOR: group_commit
/// Group commit (ch. 21): many writers share one `write` and one fsync.
///
/// Writers queue records in memory under the engine lock, then call `wait` *outside*
/// it. A waiter that finds no sync in progress becomes the leader: it writes the
/// whole batch, syncs it, and wakes every writer that sync covered. Writes queued
/// while a sync runs form the next batch, so the busier the server, the bigger
/// the batches. (Writers must not call `write` themselves during a sync: on macOS,
/// writes stall until an F_FULLFSYNC finishes, even writes to other files.)
#[derive(Default)]
pub struct Commit {
    state: Mutex<CommitState>,
    synced: Condvar,
}

#[derive(Default)]
struct CommitState {
    durable: u64,  // every ticket up to here is on stable storage
    syncing: bool, // a leader is writing and syncing right now
    failed: bool,  // a write or sync failed: nothing after `durable` can be trusted
    syncs: u64,    // how many batches have been synced (for metrics)
}

/// Proof of a queued write that may not be durable yet.
#[derive(Debug, Clone, Copy)]
#[must_use = "a deferred write is not durable until its ticket is waited on"]
pub struct Ticket(u64);

impl Commit {
    /// Block until the write behind `ticket` is on stable storage. If this caller has
    /// to lead, `write_batch` must lock the engine and call `Engine::write_batch`.
    pub fn wait(&self, ticket: Ticket, mut write_batch: impl FnMut() -> io::Result<(File, u64)>) -> io::Result<()> {
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            if s.failed {
                return Err(io::Error::other("an earlier write or fsync failed; refusing to acknowledge writes"));
            }
            if s.durable >= ticket.0 {
                return Ok(());
            }
            if s.syncing {
                s = self.synced.wait(s).unwrap_or_else(|p| p.into_inner());
                continue;
            }
            // Lead. Hold the engine lock only for the write, never for the sync.
            s.syncing = true;
            drop(s);
            let result = (|| {
                let (file, upto) = write_batch()?; // takes and releases the engine lock
                file.sync_data()?;
                Ok::<_, io::Error>(upto)
            })();
            s = self.state.lock().unwrap_or_else(|p| p.into_inner());
            s.syncing = false;
            s.syncs += 1;
            match result {
                Ok(upto) => s.durable = s.durable.max(upto),
                Err(_) => s.failed = true, // fsync errors can't be retried safely
            }
            self.synced.notify_all();
        }
    }

    /// How many batches have been synced so far.
    pub fn syncs(&self) -> u64 {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).syncs
    }
}
// ANCHOR_END: group_commit

// ANCHOR: intact_after
/// Is there a complete, checksummed record starting anywhere in `file[from..len]`?
/// Only called on the rare recovery path, so a byte-by-byte search is fine.
pub(crate) fn intact_record_after(file: &File, from: u64, len: u64) -> io::Result<Option<u64>> {
    if from >= len {
        return Ok(None);
    }
    let mut tail = vec![0u8; (len - from) as usize];
    file.read_exact_at(&mut tail, from)?;
    for p in 0..tail.len() {
        let rest = &tail[p..];
        let Some(h) = rest.get(..HEADER) else { break };
        let key_len = u32::from_be_bytes(h[5..9].try_into().unwrap()) as usize;
        let val_len = u32::from_be_bytes(h[9..13].try_into().unwrap()) as usize;
        let n = HEADER + key_len + val_len;
        if n <= rest.len() && decode_record(&rest[..n]).is_some() {
            return Ok(Some(from + p as u64));
        }
    }
    Ok(None)
}
// ANCHOR_END: intact_after

impl Engine {
    pub fn open(dir: impl AsRef<Path>, opts: Options) -> io::Result<Self> {
        let dir = dir.as_ref().to_path_buf();
        fs::create_dir_all(&dir)?;

        let min_live = match fs::read_to_string(dir.join(MANIFEST)) {
            Ok(s) => s.trim().parse::<u32>().map_err(|e| invalid(format!("bad MANIFEST: {e}")))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => 0,
            Err(e) => return Err(e),
        };

        let mut ids = Vec::new();
        for entry in fs::read_dir(&dir)? {
            let name = entry?.file_name();
            let Some(stem) = name.to_str().and_then(|n| n.strip_suffix(".log")) else { continue };
            let Ok(id) = stem.parse::<u32>() else { continue };
            if id < min_live {
                // Leftover from a compaction that crashed after publishing MANIFEST.
                fs::remove_file(segment_path(&dir, id))?;
            } else {
                ids.push(id);
            }
        }
        ids.sort_unstable();
        if ids.is_empty() {
            ids.push(min_live.max(1));
        }

        let mut engine = Engine {
            dir,
            opts,
            index: BTreeMap::new(),
            segments: BTreeMap::new(),
            active: *ids.last().unwrap(),
            active_len: 0,
            total_bytes: 0,
            live_bytes: 0,
            commit: Arc::new(Commit::default()),
            group_commit: false,
            batch: Vec::new(),
            batch_entries: Vec::new(),
            seq: 0,
        };
        let newest = engine.active;
        for id in ids {
            engine.replay_segment(id, id == newest)?;
        }
        sync_dir(&engine.dir)?;
        Ok(engine)
    }

// ANCHOR: replay
    fn replay_segment(&mut self, id: u32, is_newest: bool) -> io::Result<()> {
        let path = segment_path(&self.dir, id);
        let file = OpenOptions::new().read(true).append(true).create(true).open(&path)?;
        let file_len = file.metadata()?.len();
        let mut reader = BufReader::new(&file);
        let mut buf = Vec::new();
        let mut offset = 0u64;
        loop {
            match scan_record(&mut reader, &mut buf)? {
                Scanned::Eof => break,
                Scanned::Record { flags, key, len } => {
                    let loc = Loc { segment: id, offset, len };
                    self.apply(key, flags, loc);
                    offset += len as u64;
                }
                Scanned::Corrupt if is_newest => {
                    // A crash mid-append can only damage the *end* of the log. If an intact
                    // record follows the damage, this is corruption, not a torn write, and
                    // truncating would silently drop acknowledged writes (ch. 20).
                    if let Some(at) = intact_record_after(&file, offset + 1, file_len)? {
                        return Err(invalid(format!(
                            "corrupt record in {} at offset {offset}, but an intact record follows at {at}",
                            path.display()
                        )));
                    }
                    // Torn tail from a crash mid-append: those writes were never acknowledged
                    // (with sync on), so discard them.
                    file.set_len(offset)?;
                    file.sync_all()?;
                    break;
                }
                Scanned::Corrupt => {
                    return Err(invalid(format!(
                        "corrupt record in sealed segment {} at offset {offset} (file length {file_len})",
                        path.display()
                    )));
                }
            }
        }
        drop(reader);
        self.total_bytes += offset;
        if is_newest {
            self.active_len = offset;
        }
        self.segments.insert(id, file);
        Ok(())
    }
// ANCHOR_END: replay

    fn apply(&mut self, key: Vec<u8>, flags: u8, loc: Loc) {
        let old = if flags & TOMBSTONE != 0 {
            self.index.remove(&key)
        } else {
            self.live_bytes += loc.len as u64;
            self.index.insert(key, loc)
        };
        if let Some(old) = old {
            self.live_bytes -= old.len as u64;
        }
    }

// ANCHOR: append
    fn append(&mut self, key: &[u8], value: &[u8], flags: u8) -> io::Result<Loc> {
        let mut rec = Vec::with_capacity(HEADER + key.len() + value.len());
        encode_record(key, value, flags, &mut rec)?;
        if self.active_len > 0 && self.active_len + rec.len() as u64 > self.opts.max_segment_bytes {
            self.rotate()?;
        }
        let file = &self.segments[&self.active];
        let mut f = file;
        f.write_all(&rec)?;
        if self.opts.sync {
            file.sync_data()?;
        }
        let loc = Loc { segment: self.active, offset: self.active_len, len: rec.len() as u32 };
        self.active_len += rec.len() as u64;
        self.total_bytes += rec.len() as u64;
        Ok(loc)
    }
// ANCHOR_END: append

    fn rotate(&mut self) -> io::Result<()> {
        let old = &self.segments[&self.active];
        old.sync_all()?;
        let id = self.active + 1;
        let file = OpenOptions::new().read(true).append(true).create_new(true)
            .open(segment_path(&self.dir, id))?;
        sync_dir(&self.dir)?;
        self.segments.insert(id, file);
        self.active = id;
        self.active_len = 0;
        Ok(())
    }

    pub fn get(&self, key: &[u8]) -> io::Result<Option<Vec<u8>>> {
        match self.index.get(key) {
            None => Ok(None),
            Some(&loc) => self.read_value(loc).map(Some),
        }
    }

    fn read_value(&self, loc: Loc) -> io::Result<Vec<u8>> {
        let mut buf = vec![0u8; loc.len as usize];
        self.segments[&loc.segment].read_exact_at(&mut buf, loc.offset)?;
        let rec = decode_record(&buf).ok_or_else(|| {
            invalid(format!("checksum mismatch in segment {} at offset {}", loc.segment, loc.offset))
        })?;
        Ok(rec.value.to_vec())
    }

    pub fn set(&mut self, key: &[u8], value: &[u8]) -> io::Result<()> {
        let loc = self.append(key, value, 0)?;
        self.apply(key.to_vec(), 0, loc);
        Ok(())
    }

    /// Returns whether the key existed.
    pub fn delete(&mut self, key: &[u8]) -> io::Result<bool> {
        if !self.index.contains_key(key) {
            return Ok(false);
        }
        let loc = self.append(key, &[], TOMBSTONE)?;
        self.apply(key.to_vec(), TOMBSTONE, loc);
        Ok(true)
    }

// ANCHOR: deferred
    /// Group commit: queue a write in memory, with no system call at all. It becomes
    /// visible when a leader writes the batch, and must not be acknowledged until
    /// `commit().wait(engine, ticket)` returns (called *after* releasing the lock).
    pub fn set_deferred(&mut self, key: &[u8], value: &[u8]) -> io::Result<Ticket> {
        self.queue(key, value, 0)
    }

    /// Group-commit `delete`: `None` if the key doesn't exist (nothing is queued).
    pub fn delete_deferred(&mut self, key: &[u8]) -> io::Result<Option<Ticket>> {
        let queued = self.batch_entries.iter().rev().find(|(k, ..)| k.as_slice() == key);
        let exists = queued.map_or_else(|| self.index.contains_key(key), |(_, flags, _)| flags & TOMBSTONE == 0);
        if !exists {
            return Ok(None);
        }
        self.queue(key, &[], TOMBSTONE).map(Some)
    }

    fn queue(&mut self, key: &[u8], value: &[u8], flags: u8) -> io::Result<Ticket> {
        let before = self.batch.len();
        encode_record(key, value, flags, &mut self.batch)?;
        self.batch_entries.push((key.to_vec(), flags, (self.batch.len() - before) as u32));
        self.seq += 1;
        Ok(Ticket(self.seq))
    }

    /// The leader's half: one `write` for the whole batch, then index it. Returns a
    /// handle to sync (outside the lock) and the last ticket that sync will cover.
    pub fn write_batch(&mut self) -> io::Result<(File, u64)> {
        if !self.batch.is_empty() {
            if self.active_len > 0 && self.active_len + self.batch.len() as u64 > self.opts.max_segment_bytes {
                self.rotate()?;
            }
            let mut f = &self.segments[&self.active];
            f.write_all(&self.batch)?;
            let mut offset = self.active_len;
            for (key, flags, len) in std::mem::take(&mut self.batch_entries) {
                self.apply(key, flags, Loc { segment: self.active, offset, len });
                offset += len as u64;
            }
            self.total_bytes += self.batch.len() as u64;
            self.active_len = offset;
            self.batch.clear();
        }
        Ok((self.segments[&self.active].try_clone()?, self.seq))
    }

    pub fn commit(&self) -> Arc<Commit> {
        self.commit.clone()
    }

    /// Deferred writes issued so far (for metrics).
    pub fn deferred_writes(&self) -> u64 {
        self.seq
    }
// ANCHOR_END: deferred

    /// Ask servers to use group commit. Only meaningful with `sync` on.
    pub fn set_group_commit(&mut self, on: bool) {
        self.group_commit = on;
    }

    pub fn group_commit(&self) -> bool {
        self.group_commit && self.opts.sync
    }

    /// Can a write call fsync? (If not, every engine call takes microseconds.)
    pub fn syncs_writes(&self) -> bool {
        self.opts.sync
    }

    /// Keys in `[start, end)`; an empty `end` means unbounded.
    pub fn scan(&self, start: &[u8], end: &[u8], limit: usize) -> io::Result<Vec<(Vec<u8>, Vec<u8>)>> {
        let upper = if end.is_empty() { Bound::Unbounded } else { Bound::Excluded(end) };
        self.index
            .range::<[u8], _>((Bound::Included(start), upper))
            .take(limit)
            .map(|(k, &loc)| Ok((k.clone(), self.read_value(loc)?)))
            .collect()
    }

    pub fn stats(&self) -> Stats {
        Stats {
            keys: self.index.len(),
            segments: self.segments.len(),
            live_bytes: self.live_bytes,
            total_bytes: self.total_bytes,
        }
    }

// ANCHOR: compact
    /// Rewrite live records into new segments and drop the old ones.
    pub fn compact(&mut self) -> io::Result<()> {
        self.write_batch()?; // pending group-commit writes must be in the index first
        let old_ids: Vec<u32> = self.segments.keys().copied().collect();
        self.rotate()?;
        let first_new = self.active;

        let entries: Vec<(Vec<u8>, Loc)> = self.index.iter().map(|(k, &l)| (k.clone(), l)).collect();
        let sync = std::mem::replace(&mut self.opts.sync, false);
        let result = (|| {
            for (key, loc) in entries {
                let value = self.read_value(loc)?;
                let new = self.append(&key, &value, 0)?;
                self.index.insert(key, new);
            }
            self.segments[&self.active].sync_all()
        })();
        self.opts.sync = sync;
        result?;

        // Publish: after this rename, old segments are garbage even if we crash now.
        let tmp = self.dir.join("MANIFEST.tmp");
        let mut f = File::create(&tmp)?;
        writeln!(f, "{first_new}")?;
        f.sync_all()?;
        fs::rename(&tmp, self.dir.join(MANIFEST))?;
        sync_dir(&self.dir)?;

        for id in old_ids {
            self.segments.remove(&id);
            fs::remove_file(segment_path(&self.dir, id))?;
        }
        sync_dir(&self.dir)?;
        self.live_bytes = self.index.values().map(|l| l.len as u64).sum();
        self.total_bytes = self.live_bytes;
        Ok(())
    }
}
// ANCHOR_END: compact

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn opts() -> Options {
        Options { sync: false, max_segment_bytes: 256 }
    }

    /// Chapter 2's advice: pin the size of hot structs. `Loc` is stored once per key
    /// in the index, so growing it costs memory for every key (ch. 21 measures this).
    #[test]
    fn loc_is_16_bytes() {
        assert_eq!(std::mem::size_of::<Loc>(), 16);
    }

    #[test]
    fn set_get_delete_reopen() {
        let dir = tempfile::tempdir().unwrap();
        {
            let mut e = Engine::open(dir.path(), opts()).unwrap();
            e.set(b"a", b"1").unwrap();
            e.set(b"b", b"2").unwrap();
            e.set(b"a", b"3").unwrap();
            assert!(e.delete(b"b").unwrap());
            assert!(!e.delete(b"zzz").unwrap());
            assert_eq!(e.get(b"a").unwrap(), Some(b"3".to_vec()));
            assert_eq!(e.get(b"b").unwrap(), None);
        }
        let e = Engine::open(dir.path(), opts()).unwrap();
        assert_eq!(e.get(b"a").unwrap(), Some(b"3".to_vec()));
        assert_eq!(e.get(b"b").unwrap(), None);
    }

// ANCHOR: torn_test
    #[test]
    fn torn_tail_is_truncated() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = Engine::open(dir.path(), Options { max_segment_bytes: u64::MAX, ..opts() }).unwrap();
        e.set(b"k1", b"v1").unwrap();
        e.set(b"k2", b"v2").unwrap();
        drop(e);
        let path = segment_path(dir.path(), 1);
        let len = fs::metadata(&path).unwrap().len();
        // Cut every possible number of bytes off the last record.
        let rec2 = (HEADER + 4) as u64;
        for cut in 1..=rec2 {
            let f = OpenOptions::new().write(true).open(&path).unwrap();
            f.set_len(len - cut).unwrap();
            drop(f);
            let e = Engine::open(dir.path(), opts()).unwrap();
            assert_eq!(e.get(b"k1").unwrap(), Some(b"v1".to_vec()));
            assert_eq!(e.get(b"k2").unwrap(), None, "cut={cut}");
            drop(e);
            // Restore k2 for the next iteration.
            let mut e = Engine::open(dir.path(), Options { max_segment_bytes: u64::MAX, ..opts() }).unwrap();
            e.set(b"k2", b"v2").unwrap();
        }
    }
// ANCHOR_END: torn_test

    #[test]
    fn bit_flip_in_sealed_segment_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = Engine::open(dir.path(), opts()).unwrap();
        for i in 0..50u32 {
            e.set(&i.to_be_bytes(), &[7; 32]).unwrap();
        }
        assert!(e.stats().segments > 1);
        drop(e);
        let path = segment_path(dir.path(), 1);
        let mut data = fs::read(&path).unwrap();
        data[HEADER + 2] ^= 0xff;
        fs::write(&path, data).unwrap();
        let err = Engine::open(dir.path(), opts()).err().expect("should fail");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn bit_flip_mid_active_segment_is_an_error_not_a_torn_tail() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = Engine::open(dir.path(), Options { max_segment_bytes: u64::MAX, ..opts() }).unwrap();
        for i in 0..10u32 {
            e.set(&i.to_be_bytes(), b"value").unwrap();
        }
        drop(e);
        let path = segment_path(dir.path(), 1);
        let mut data = fs::read(&path).unwrap();
        data[HEADER + 1] ^= 0x01; // inside the first record's key
        fs::write(&path, data).unwrap();
        let err = Engine::open(dir.path(), opts()).err().expect("must not truncate 9 good records");
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn group_commit_shares_syncs_and_loses_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = Engine::open(dir.path(), Options { sync: true, max_segment_bytes: 4096 }).unwrap();
        e.set_group_commit(true);
        let e = Arc::new(Mutex::new(e));
        let threads: Vec<_> = (0..16u32)
            .map(|t| {
                let e = e.clone();
                std::thread::spawn(move || {
                    for i in 0..50u32 {
                        let mut g = e.lock().unwrap();
                        let ticket = g.set_deferred(&(t * 1000 + i).to_be_bytes(), b"v").unwrap();
                        let commit = g.commit();
                        drop(g);
                        commit.wait(ticket, || e.lock().unwrap().write_batch()).unwrap();
                    }
                })
            })
            .collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
        let syncs = e.lock().unwrap().commit().syncs();
        assert!(syncs < 400, "{syncs} syncs for 800 writes: no batching");
        drop(e);
        let e = Engine::open(dir.path(), opts()).unwrap();
        assert_eq!(e.stats().keys, 800);
    }

    #[test]
    fn compaction_preserves_data_and_reclaims_space() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = Engine::open(dir.path(), opts()).unwrap();
        for round in 0..10u8 {
            for k in 0..20u8 {
                e.set(&[k], &[round; 16]).unwrap();
            }
        }
        for k in 0..10u8 {
            e.delete(&[k]).unwrap();
        }
        let before = e.stats();
        e.compact().unwrap();
        let after = e.stats();
        assert_eq!(after.keys, 10);
        assert!(after.total_bytes < before.total_bytes / 5, "{before:?} -> {after:?}");
        drop(e);
        let e = Engine::open(dir.path(), opts()).unwrap();
        for k in 0..20u8 {
            let expect = (k >= 10).then(|| vec![9u8; 16]);
            assert_eq!(e.get(&[k]).unwrap(), expect);
        }
    }

    #[test]
    fn crash_after_manifest_before_deletes() {
        let dir = tempfile::tempdir().unwrap();
        let mut e = Engine::open(dir.path(), opts()).unwrap();
        e.set(b"gone", b"x").unwrap();
        for i in 0..30u8 {
            e.set(&[i], &[i; 16]).unwrap();
        }
        e.delete(b"gone").unwrap();
        // Simulate: keep a copy of an old segment, compact, then put it back as if
        // the crash happened before deletion.
        let old = fs::read(segment_path(dir.path(), 1)).unwrap();
        e.compact().unwrap();
        drop(e);
        fs::write(segment_path(dir.path(), 1), old).unwrap();
        let e = Engine::open(dir.path(), opts()).unwrap();
        assert_eq!(e.get(b"gone").unwrap(), None, "deleted key resurrected");
        assert!(!segment_path(dir.path(), 1).exists());
    }

    #[derive(Debug, Clone)]
    enum Op {
        Set(u8, Vec<u8>),
        Del(u8),
        Reopen,
        Compact,
    }

    fn op() -> impl Strategy<Value = Op> {
        prop_oneof![
            6 => (0..16u8, proptest::collection::vec(any::<u8>(), 0..40)).prop_map(|(k, v)| Op::Set(k, v)),
            3 => (0..16u8).prop_map(Op::Del),
            1 => Just(Op::Reopen),
            1 => Just(Op::Compact),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        /// Model-based test: the engine must behave like a BTreeMap.
        #[test]
        fn matches_btreemap_model(ops in proptest::collection::vec(op(), 1..80)) {
            let dir = tempfile::tempdir().unwrap();
            let mut e = Engine::open(dir.path(), opts()).unwrap();
            let mut model = BTreeMap::<Vec<u8>, Vec<u8>>::new();
            for op in ops {
                match op {
                    Op::Set(k, v) => { e.set(&[k], &v).unwrap(); model.insert(vec![k], v); }
                    Op::Del(k) => {
                        prop_assert_eq!(e.delete(&[k]).unwrap(), model.remove(&vec![k]).is_some());
                    }
                    Op::Reopen => { drop(e); e = Engine::open(dir.path(), opts()).unwrap(); }
                    Op::Compact => e.compact().unwrap(),
                }
            }
            let all = e.scan(b"", b"", usize::MAX).unwrap();
            let expect: Vec<_> = model.into_iter().collect();
            prop_assert_eq!(all, expect);
        }
    }
}
