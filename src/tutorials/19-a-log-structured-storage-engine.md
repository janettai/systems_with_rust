# 19. A Log-Structured Storage Engine

## 1. Why This Exists

Chapter 18 made each write durable and each crash recoverable. A storage engine needs more than a durable log, though: it has to *find* values again quickly, keep the files from growing forever as keys are overwritten, and fit its bookkeeping in memory as the data grows. Every design that solves these problems makes trade-offs between write speed, read speed, memory, and disk space, and the trade-offs are easiest to understand by building two designs and measuring them side by side.

`rkv` has both. Its first engine (`rkv::engine`) is the **Bitcask** design: an append-only log plus an in-memory map from every key to its value's location. Simple, fast, and limited by memory. Its second (`rkv::sorted`, written for this chapter) is a **sorted-segment** design, the core of a log-structured merge tree (LSM tree) like those in LevelDB, RocksDB and Cassandra: a memtable, immutable sorted files, sparse indexes, and compaction. This chapter builds the second from the first and benchmarks them on the same 300,000 keys.

## 2. Mental Model

**Log-structured** means *never update in place*. Every write, overwrite and delete appends a new record; old records become garbage that a background process, **compaction**, later removes. Appending is the fastest way to write to any storage device, and it makes crash recovery simple (chapter 18). The question is how to read.

**Bitcask** answers with an index of every key:

![Bitcask: every key in memory, values in append-only logs](../diagrams/ch19-bitcask.svg)

A lookup is one map lookup and one positioned read. But the map holds every key, so memory grows with the number of keys, and on startup the map must be rebuilt by reading every segment from beginning to end.

**Sorted segments** answer differently. Writes go to an in-memory sorted map (the **memtable**) and a write-ahead log. When the memtable is full, it's written out as a new **immutable, sorted** segment file, and the log is reset:

![Sorted segments: write to a memtable, flush to sorted files](../diagrams/ch19-lsm.svg)

Because each segment is sorted, it doesn't need an index entry for every key: a **sparse index** (every 16th key, with its offset) is enough to find the right block, and the index can live in the file's footer. A lookup checks the memtable, then each segment from newest to oldest; the first one that mentions the key decides, even if what it says is "deleted" (a **tombstone**). Compaction merges segments into one, keeping only the newest version of each key.

## 3. The Raw Interface

The building blocks are all from earlier chapters:

- **Append and sync** (chapter 18) for the write-ahead log.
- **`BTreeMap`** for the memtable: sorted, so flushing is a single ordered pass.
- **Positioned reads** (`read_exact_at`, chapter 6) to fetch one block of a segment without seeking.
- **Atomic replacement** (chapter 18) for publishing new segments and the `MANIFEST`.
- **The same record format** as chapter 18 (CRC, flags, lengths, key, value), so segments are checksummed record by record.

A segment file's layout:

```text
segment file = record* index_entry* footer
  record      = crc flags key_len val_len key value     (sorted by key)
  index_entry = key_len:u32be key offset:u64be          (one per 16 records)
  footer      = index_offset:u64be index_count:u32be magic "RKVS"
MANIFEST     = the live segment ids, one per line
```

Both engines expose the same operations, `open`, `set`, `get`, `delete`, `scan(start, end, limit)`, `compact`, so the server can use either.

## 4. Small Example

Start with the Bitcask engine's state, which chapter 18 already showed writing and recovering. Each record's location is stored in the in-memory index:

```rust,ignore
#[derive(Debug, Clone, Copy)]
struct Loc { segment: u32, offset: u64, len: u32 }

pub struct Engine {
    index: BTreeMap<Vec<u8>, Loc>,      // every live key -> where its latest record is
    segments: BTreeMap<u32, File>,      // append-only log files
    ...
}
```

A `get` is `index.get(key)` followed by one `read_exact_at`, with the CRC checked. Because the index is a `BTreeMap`, `scan` is a range query on the index plus one read per key. And compaction rewrites the live records into new segments, then publishes the new lowest segment id in a `MANIFEST` before deleting the old files:

```rust,ignore
{{#include ../../code/rkv/src/engine.rs:compact}}
```

The order matters. The first draft deleted the old segments and *then* considered the job done. A crash halfway through deletion could leave an old segment containing a value whose tombstone lived in an already-deleted segment, and on restart the deleted key **came back to life**. Publishing the `MANIFEST` first (atomically, chapter 18) makes the old segments garbage the instant the rename lands; recovery deletes anything below the manifest's id. A test (`crash_after_manifest_before_deletes`) puts an old segment back after compaction and checks the key stays deleted.

## 5. Build and Run

The sorted engine starts with its segments. Writing one is a single sorted pass, building the sparse index on the way, then the footer, then sync and rename:

```rust,ignore
{{#include ../../code/rkv/src/sorted.rs:segment}}
```

`Segment::open` trusts nothing it reads from the footer: the count can't size an allocation by itself, `data_end` must lie before the footer, and the index must be in order and inside the data. Those checks weren't in the first draft. Chapter 20's fuzzer found that a damaged segment could crash the engine in three different ways, each within seconds.

The engine itself: open, write, read.

```rust,ignore
{{#include ../../code/rkv/src/sorted.rs:engine}}
```

Flushing turns the memtable into a segment and publishes it:

```rust,ignore
{{#include ../../code/rkv/src/sorted.rs:flush}}
```

Then load the same workload into both engines, 300,000 keys of 16 bytes with 100-byte values, written in random order with sync off, and measure:

```console
$ cargo run -q --release -p ch19-storage --bin compare
300000 keys x 100-byte values, written in random order, sync off

                                        Bitcask       sorted
load                                     513 ms       676 ms
reopen (recovery)                       52.9 ms       0.4 ms
memory held after reopen                24.8 MB      0.84 MB
segments / index entries                      1   10 / 18754
get (20,000 random keys)                 0.6 us      11.8 us
scan 1,000 consecutive keys             0.66 ms      0.23 ms
disk after overwriting every key        75.6 MB      76.5 MB
disk after compaction                   37.8 MB      38.3 MB
compaction time                          643 ms       208 ms
get after compaction (1 segment)         0.7 us       1.4 us
```

(Memory is measured with an allocator that tracks live heap bytes, a variant of chapter 4's counting allocator.)

## 6. What the Machine Did

Read the table line by line; each row is a consequence of the design.

**Memory: 24.8 MB vs 0.84 MB.** Bitcask holds a `BTreeMap` entry for each of 300,000 keys: the key itself (a heap-allocated `Vec`), a 24-byte location, and the tree's own overhead, about 80 bytes per key. The sorted engine holds one index entry per 16 keys: 18,754 entries in total. At a billion keys, Bitcask would need about 80 GB of RAM; the sorted engine about 3 GB, and less with larger blocks.

**Recovery: 53 ms vs 0.4 ms.** Reopening Bitcask means reading all 38 MB of segments, checking every CRC, and rebuilding the map. Reopening the sorted engine means reading ten footers and their sparse indexes, plus replaying a WAL no bigger than one memtable. Recovery time no longer grows with the data.

**Point reads: 0.6 µs vs 11.8 µs.** Here Bitcask wins. Its `get` is one map lookup and one read. The sorted engine's `get` may have to check up to ten segments, newest first, each requiring a binary search of its index, a positioned read of one block (up to 16 records), and decoding until the key is found or passed:

![Inside a segment file, and how get finds a key](../diagrams/ch19-segment.svg)

A key that's only in the oldest segment costs ten block reads. That's the central cost of the design, called **read amplification**. Compaction attacks it directly: after merging everything into one segment, `get` drops to 1.4 µs, within a factor of two of Bitcask. Production LSM engines also keep a **Bloom filter** per segment, a compact bitmap that says "definitely not here" for most absent keys without reading any block.

**Scans: 0.66 ms vs 0.23 ms.** Here the sorted engine wins. Its records are physically in key order, so 1,000 consecutive keys occupy a few consecutive blocks in each of the ten segments, a few dozen block reads in all. Bitcask's index is sorted, but the values are scattered through the log in write order, so a scan does 1,000 separate positioned reads.

**Disk and compaction.** Overwriting every key doubled both engines' disk use (every old value is now garbage), and compaction brought it back. The sorted engine compacted three times faster, because merging sorted files is one sequential pass over each, while Bitcask's compaction does a random read for every live key:

```rust,ignore
{{#include ../../code/rkv/src/sorted.rs:scan_compact}}
```

![Compaction: merge segments, newest wins, drop tombstones](../diagrams/ch19-compaction.svg)

The merge keeps one sequential reader per segment and repeatedly takes the smallest key among them; when several segments have the same key, the newest wins. Tombstones can be dropped because the merged segment replaces *all* the old ones: nothing older remains for them to shadow. (In a real LSM tree with levels, compaction merges only some segments, and a tombstone may only be dropped when it reaches the oldest level.) The output is written straight to the new segment as it's merged, so memory use doesn't depend on the data size.

## 7. What the Compiler Proved

**Proved by the compiler:**

- **Segments are immutable.** A `Segment` exposes only reads. There's no method that writes to a published segment, so no code path can modify one in place.
- **The merge produces what it consumes.** The compaction iterator's item type is `io::Result<(Vec<u8>, Option<Vec<u8>>)>`; every read error propagates to the caller instead of being silently skipped.
- **Old segments can't be used after compaction removes them.** They're moved out of `self.segments` (`mem::replace`) and dropped as their files are deleted.

**Not proved: still your job.**

- **That newest-wins ordering is right everywhere.** `get`, `scan`, and `compact` must all agree on which segment is newer. The types don't know.
- **That tombstones are kept as long as they're needed.** Dropping one too early resurrects data, which type-checks perfectly.
- **That publishing happens in the right order.** Segment synced, then `MANIFEST` replaced, then old files deleted; then (for flush) the WAL reset. Each step's position is a correctness argument written in comments.
- **That the two engines behave identically.** That's what the tests are for, next.

The evidence is a **model-based property test**: random sequences of sets, deletes, flushes, compactions and restarts, checked against a plain `BTreeMap`:

```rust,ignore
#[test]
fn matches_btreemap_model(ops in proptest::collection::vec(op(), 1..100)) {
    let mut e = SortedEngine::open(dir.path(), opts(), 120).unwrap(); // tiny memtable: many flushes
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
    // every key agrees, and a full scan equals the model
}
```

A 120-byte memtable forces a flush every few writes, so 64 random cases exercise hundreds of segment files, tombstones crossing segment boundaries, compactions in between, and restarts at every stage. Chapter 20 is about tests like this.

## 8. Observe

**Look at the files.** After the benchmark, `ls -l target/ch19/sorted` shows the segment files and `MANIFEST`; `cat MANIFEST` lists the live ones. `xxd` on the last 16 bytes of a segment shows the footer: the index offset, the entry count, and `RKVS`.

**Count what you read.** Instrument `Segment::get` to count block reads per lookup, and the read amplification becomes a number. Before compaction, a lookup for a key in the oldest segment reads ten blocks; after, one.

**Measure memory directly.** The live-heap allocator in `compare.rs` is ten lines and answers the question "what does this data structure cost in RAM?" precisely, where RSS includes everything else in the process:

```rust,ignore
{{#include ../../code/ch19-storage/src/bin/compare.rs:live_heap}}
```

## 9. Break It

### Delete without a tombstone

Change `delete` in the sorted engine to remove the key from the memtable instead of writing a tombstone. Run the model test. It fails within a few cases: a key deleted while its value sits in an older segment reappears on the next `get`, because nothing in the newer layers says it's gone. In a log-structured design, **deletion is a write**.

### Drop tombstones too early

Make `flush` skip tombstones when writing a segment ("they take space, and the memtable already knows"). The model test fails again: after a flush, the older segment's value is visible. Tombstones may only be dropped when no older data remains anywhere, which is only true during a full compaction.

### Publish in the wrong order

In `flush`, reset the WAL *before* writing the `MANIFEST`. Now there's a window where the memtable's records are in neither the WAL nor a published segment: a crash there loses acknowledged writes. In `compact`, delete the old segments *before* replacing the `MANIFEST`, and you have the resurrection bug from section 4. Neither shows up in tests that don't crash at exactly the wrong moment, which is why chapter 20 injects crashes deliberately.

## 10. Improve It

**Choose the design for the workload.**

| | Bitcask | Sorted segments |
|---|---|---|
| Point reads | best: one read | good after compaction; Bloom filters help |
| Range scans | one random read per key | sequential blocks: fast |
| Memory | grows with key count | grows with segment count |
| Recovery | reads all data | reads footers + one WAL |
| Best for | key counts that fit in RAM, point lookups | large datasets, range queries |

For `rkv` as a teaching system, either works. Bitcask stays the default because its whole logic fits in one file you can read in an afternoon; `rkv::sorted` is there for datasets that outgrow memory, and the capstone (chapter 22) lets you pick.

**Add a Bloom filter per segment** to skip segments that don't contain a key: about 10 bits per key gives a 1% false-positive rate, and most of the 11.8 µs disappears for keys that are only in old segments, or absent altogether.

**Compact incrementally.** Merging everything at once (as both engines do) needs disk space for a full copy and does a lot of I/O at once. Real LSM trees organize segments into **levels** of increasing size and merge a few at a time, trading some space and complexity for steady performance.

**Cache hot blocks.** A small LRU cache of decoded blocks makes repeated reads of popular keys as fast as Bitcask's.

**Keep the failure argument next to the code.** Every publishing step in `flush` and `compact` has a comment saying what a crash right there would leave behind and why recovery handles it. When you change the order, change the argument, and add a crash test.

## 11. Exercises

1. Instrument `Segment::get` to count block reads, and print the average per lookup before and after compaction for the benchmark workload.
2. Add a Bloom filter to each segment (computed during `write_segment`, stored before the index, loaded on open). Re-run the benchmark. How much faster are lookups for keys in the oldest segment? For absent keys?
3. Change `INDEX_EVERY` to 4 and to 128. What happens to index memory, `get` latency, and `scan` latency?
4. Implement a `get` path for Bitcask that uses `mmap` (chapter 9) instead of `read_exact_at`. What's faster? What new failure mode does it introduce?
5. Make the sorted engine's `compact` merge only the two oldest segments, keeping tombstones unless the output is the oldest segment. Extend the model test to call it.
6. Add `--engine sorted` to `rkv serve`, using a small trait (`Storage`) that both engines implement. Run the end-to-end tests against both.
7. Write a crash test for `flush`: kill a child process at random points while it writes, restart, and check that every acknowledged write is present (chapter 18's `kill_test`, aimed at `SortedEngine`).

## 12. Checkpoint

You should now be able to answer:

- What does "log-structured" mean, and why does it make writes and recovery simple?
- How does Bitcask find a value? What limits how much data it can hold?
- What are a memtable, a segment, a sparse index, and a tombstone, and how does `get` use each?
- Why did the sorted engine use 30 times less memory and recover 100 times faster than Bitcask?
- Why are its point reads slower before compaction, and what two techniques fix that?
- Why are its range scans and compactions faster?
- When may compaction drop a tombstone, and what goes wrong if it does so earlier? Why must the `MANIFEST` be replaced before old segments are deleted?

This completes Part VI. [Chapter 20](20-testing-systems-code.md) turns to the engineering that makes all of this trustworthy: property tests, model-based tests, fuzzing, and fault injection.
