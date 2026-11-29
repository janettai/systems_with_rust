//! Choosing a storage engine at run time (book ch. 22).
//!
//! The server talks to a `Store`, which is one of the two engines. An enum, not a
//! trait object: there are exactly two, and `match` makes every place where they
//! differ (group commit, statistics) visible.

use std::fs::{self, File};
use std::io;
use std::path::Path;
use std::sync::Arc;

use crate::engine::{Commit, Engine, Options, Ticket};
use crate::sorted::SortedEngine;

// ANCHOR: store
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Bitcask,
    Sorted,
}

pub enum Store {
    Bitcask(Engine),
    Sorted(SortedEngine),
}

/// Memtable size for the sorted engine before it flushes a segment.
pub const MEMTABLE_LIMIT: usize = 4 << 20;

impl Kind {
    pub fn parse(s: &str) -> Option<Kind> {
        match s {
            "bitcask" => Some(Kind::Bitcask),
            "sorted" => Some(Kind::Sorted),
            _ => None,
        }
    }

    /// Which engine wrote the files in `dir`, if any.
    pub fn detect(dir: &Path) -> io::Result<Option<Kind>> {
        let entries = match fs::read_dir(dir) {
            Ok(e) => e,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut found = None;
        for entry in entries {
            let name = entry?.file_name();
            let name = name.to_string_lossy();
            if name == "wal.log" || name.ends_with(".sst") {
                return Ok(Some(Kind::Sorted));
            }
            if name.strip_suffix(".log").is_some_and(|s| s.len() == 8 && s.bytes().all(|b| b.is_ascii_digit())) {
                found = Some(Kind::Bitcask);
            }
        }
        Ok(found)
    }
}

impl Store {
    /// Open `dir` with the engine that created it. `wanted` picks the engine for a new
    /// directory; asking for the other engine on an existing one is an error, never a
    /// silent reformat.
    pub fn open(dir: &Path, wanted: Option<Kind>, opts: Options) -> io::Result<Store> {
        let kind = match (Kind::detect(dir)?, wanted) {
            (Some(have), Some(want)) if have != want => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("{} holds a {have:?} database, not {want:?}", dir.display()),
                ));
            }
            (Some(have), _) => have,
            (None, want) => want.unwrap_or(Kind::Bitcask),
        };
        Ok(match kind {
            Kind::Bitcask => Store::Bitcask(Engine::open(dir, opts)?),
            Kind::Sorted => Store::Sorted(SortedEngine::open(dir, opts, MEMTABLE_LIMIT)?),
        })
    }
// ANCHOR_END: store

    pub fn kind(&self) -> Kind {
        match self {
            Store::Bitcask(_) => Kind::Bitcask,
            Store::Sorted(_) => Kind::Sorted,
        }
    }

    pub fn get(&self, key: &[u8]) -> io::Result<Option<Vec<u8>>> {
        match self {
            Store::Bitcask(e) => e.get(key),
            Store::Sorted(e) => e.get(key),
        }
    }

    pub fn set(&mut self, key: &[u8], value: &[u8]) -> io::Result<()> {
        match self {
            Store::Bitcask(e) => e.set(key, value),
            Store::Sorted(e) => e.set(key, value),
        }
    }

    pub fn delete(&mut self, key: &[u8]) -> io::Result<bool> {
        match self {
            Store::Bitcask(e) => e.delete(key),
            Store::Sorted(e) => e.delete(key),
        }
    }

    pub fn scan(&self, start: &[u8], end: &[u8], limit: usize) -> io::Result<Vec<(Vec<u8>, Vec<u8>)>> {
        match self {
            Store::Bitcask(e) => e.scan(start, end, limit),
            Store::Sorted(e) => e.scan(start, end, limit),
        }
    }

    pub fn compact(&mut self) -> io::Result<()> {
        match self {
            Store::Bitcask(e) => e.compact(),
            Store::Sorted(e) => e.compact(),
        }
    }

    /// Can a write call fsync?
    pub fn syncs_writes(&self) -> bool {
        match self {
            Store::Bitcask(e) => e.syncs_writes(),
            Store::Sorted(e) => e.syncs_writes(),
        }
    }

    /// Group commit is implemented for Bitcask only (an exercise for the sorted engine).
    pub fn set_group_commit(&mut self, on: bool) {
        if let Store::Bitcask(e) = self {
            e.set_group_commit(on);
        }
    }

    pub fn group_commit(&self) -> bool {
        matches!(self, Store::Bitcask(e) if e.group_commit())
    }

    pub fn set_deferred(&mut self, key: &[u8], value: &[u8]) -> io::Result<Ticket> {
        self.bitcask()?.set_deferred(key, value)
    }

    pub fn delete_deferred(&mut self, key: &[u8]) -> io::Result<Option<Ticket>> {
        self.bitcask()?.delete_deferred(key)
    }

    pub fn write_batch(&mut self) -> io::Result<(File, u64)> {
        self.bitcask()?.write_batch()
    }

    pub fn commit(&self) -> Option<Arc<Commit>> {
        match self {
            Store::Bitcask(e) => Some(e.commit()),
            Store::Sorted(_) => None,
        }
    }

    /// (deferred writes issued, batches synced), for metrics.
    pub fn group_commit_counts(&self) -> Option<(u64, u64)> {
        match self {
            Store::Bitcask(e) => Some((e.deferred_writes(), e.commit().syncs())),
            Store::Sorted(_) => None,
        }
    }

    /// One line for logs and `rkv stats`.
    pub fn describe(&self) -> String {
        match self {
            Store::Bitcask(e) => format!("bitcask {:?}", e.stats()),
            Store::Sorted(e) => {
                let (memtable, segments, index) = e.stats();
                format!("sorted {{ memtable_keys: {memtable}, segments: {segments}, index_entries: {index} }}")
            }
        }
    }

    fn bitcask(&mut self) -> io::Result<&mut Engine> {
        match self {
            Store::Bitcask(e) => Ok(e),
            Store::Sorted(_) => Err(io::Error::other("group commit is not supported by the sorted engine")),
        }
    }
}
