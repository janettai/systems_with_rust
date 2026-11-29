# 18. Durable Writes, WALs, and Crash Recovery

## 1. Why This Exists

When `rkv` answers `OK` to a `SET`, it makes a promise: the value is stored. A promise like that has to survive the process being killed, the machine losing power, and the disk being slow or lying. Most programs never think about this. They call `write`, get `Ok`, and assume the bytes are "on disk". This chapter shows how far that is from true, measures what it costs to make it true, and builds the two techniques every database uses to keep its promises: **atomic replacement** for whole files and a **write-ahead log** with checksums and replay for a stream of updates.

It's also where the book's capstone gets its foundation. `rkv`'s storage engine (`code/rkv/src/engine.rs`) is an append-only log; this chapter explains each line of its write and recovery paths, then attacks them with torn writes, flipped bits, and `kill -9`.

## 2. Mental Model

A byte you write passes through several places before it's safe, and each one survives a different kind of failure:

![Where a written byte is, and what it survives](../diagrams/ch18-layers.svg)

`write` returning `Ok` means only that the kernel has copied your bytes into its **page cache**. The kernel will write them to the device later, usually within seconds. If your process is killed, that's fine: the page cache belongs to the kernel. If the machine loses power or the kernel crashes before the writeback, the bytes are gone, and `write` already told you `Ok`.

`fsync` (and `fdatasync`) is the request "don't return until this file's data is on stable storage". It's the only way to know. And on macOS there's one more layer: raw `fsync` hands the data to the drive, but the drive may keep it in its own volatile cache; only `fcntl(F_FULLFSYNC)` asks the drive to flush that cache to the media.

Two more facts shape everything:

- **Files are not updated atomically.** A crash during a multi-block write can leave some blocks new and some old, or a file that is shorter than intended: a **torn write**.
- **Names are separate from data** (chapter 6). Creating, renaming and deleting files changes *directory* contents, which need their own `fsync` to be durable.

So durable storage comes down to ordering: decide what must be on disk before you acknowledge anything, and make sure that every state a crash can leave behind is one you can recover from.

## 3. The Raw Interface

```c
int fsync(int fd);            // flush file data and metadata to the device
int fdatasync(int fd);        // flush data (and only the metadata needed to read it back)
int fcntl(fd, F_FULLFSYNC);   // macOS: also make the drive flush its write cache
int rename(const char *old, const char *new);  // atomically replace `new` with `old`
int ftruncate(int fd, off_t len);              // cut a file to `len` bytes
```

In Rust:

```rust,ignore
file.sync_all()       // fsync, or F_FULLFSYNC on macOS
file.sync_data()      // fdatasync, or F_FULLFSYNC on macOS
std::fs::rename(a, b) // rename(2)
file.set_len(n)       // ftruncate(2)
File::open(dir)?.sync_all()   // fsync a directory: makes creates/renames/deletes in it durable
```

And a checksum to detect damage: `rkv` uses CRC-32 (the `crc32fast` crate), which catches all burst errors up to 32 bits and almost all others, at several gigabytes per second.

## 4. Small Example

First, what each level of durability costs. Append 100-byte records to a file, with and without syncing each one:

```rust,ignore
{{#include ../../code/ch18-durability/src/bin/sync_cost.rs:bench}}
```

```rust,ignore
{{#include ../../code/ch18-durability/src/bin/sync_cost.rs:full_fsync}}
```

## 5. Build and Run

```console
$ cargo run -q --release -p ch18-durability --bin sync_cost
write only                    2.05 us per 100-byte append  (  486826 appends/s)
write + libc::fsync          19.87 us per 100-byte append  (   50338 appends/s)
write + File::sync_data    3192.17 us per 100-byte append  (     313 appends/s)
write + F_FULLFSYNC        3083.01 us per 100-byte append  (     324 appends/s)
```

![Cost of one durable 100-byte append](../diagrams/ch18-costs.svg)

(Apple M5, internal SSD, the file on the APFS boot volume.) Three facts in four lines:

- A buffered append takes 2 µs. A durable one takes 3 ms: **1,400 times slower**, about 310 per second.
- Raw `fsync` on macOS takes only 20 µs, because it doesn't wait for the drive to flush its cache. It looks durable and isn't.
- `std`'s `sync_data` costs the same as `F_FULLFSYNC`, because on macOS that's what it calls. The prototype's notes for this chapter said "macOS `fsync` doesn't flush the drive cache, so use `F_FULLFSYNC`". Measuring showed that's true of the raw system call, and that `std` already does the right thing.

On Linux, `fsync`/`fdatasync` already flush the device cache; typical numbers on an NVMe SSD range from tens of microseconds (drives with power-loss protection) to milliseconds (consumer drives).

## 6. What the Machine Did

`write` copied 100 bytes into a page of the kernel's page cache and marked the page dirty: about the cost of a system call plus a `memcpy`. `sync_data` then made the kernel write that dirty page to the device, wait for the device to report completion, and, through `F_FULLFSYNC`, send a cache-flush command and wait for *that* to finish, too. The flush is the expensive part: the drive must commit everything in its cache to flash, and it won't report success until it has.

### Replacing a file without ever leaving it half-written

Here are two ways to replace a file's contents. The naive one truncates and rewrites:

```rust,ignore
{{#include ../../code/ch18-durability/src/bin/replace.rs:naive}}
```

The atomic one writes a new file beside the old, makes it durable, and swaps the name:

```rust,ignore
{{#include ../../code/ch18-durability/src/bin/replace.rs:atomic}}
```

To test them, a parent process starts a child that replaces a 4 MiB file, and kills it with `SIGKILL` at a different moment each time:

```rust,ignore
{{#include ../../code/ch18-durability/src/bin/replace.rs:crash_test}}
```

```console
$ cargo run -q --release -p ch18-durability --bin replace
naive   20 crashes -> {"TRUNCATED (partial new version)": 16, "new version, complete": 4}
atomic  20 crashes -> {"new version, complete": 3, "old version, complete": 17}
```

![Replacing config.dat: crash at any moment](../diagrams/ch18-replace.svg)

The naive version destroyed the old contents the moment it opened the file, so 16 of 20 crashes left a file that was neither old nor new. The atomic version never did: every crash left either the complete old version (crash before `rename`) or the complete new one (crash after). `rename` replaces a directory entry in a single step; any reader, or any recovery after a crash, sees one inode or the other. The final directory `fsync` makes the rename itself durable, so that after a power loss the name doesn't point back at the old file.

`rkv` uses exactly this pattern for its `MANIFEST` file during compaction (chapter 19).

### Appending instead of rewriting: `rkv`'s log

For a stream of small updates, rewriting the whole file each time is far too slow. Instead, databases **append** each change to a log and replay the log on startup. `rkv`'s engine is a log. Each record carries its own checksum:

```rust,ignore
{{#include ../../code/rkv/src/engine.rs:encode_record}}
```

![rkv's log record, and how recovery reads it](../diagrams/ch18-record.svg)

Appending a record is one `write_all` of the whole encoded record, followed (with `sync` on) by `sync_data` *before* the caller is told it succeeded:

```rust,ignore
{{#include ../../code/rkv/src/engine.rs:append}}
```

Recovery reads records one at a time and verifies each:

```rust,ignore
{{#include ../../code/rkv/src/engine.rs:scan_record}}
```

```rust,ignore
{{#include ../../code/rkv/src/engine.rs:replay}}
```

The crucial decision is in `replay_segment`. A bad record at the end of the **newest** segment is a torn write from a crash mid-append. That append was never acknowledged (the `sync_data` hadn't returned), so it's safe and correct to cut it off and continue. Only the *end* of the log can be torn, though: if an intact record follows the bad one, the damage isn't from a crash, and the engine refuses to open. (The first version of this code didn't make that check. Chapter 20's fault injection found the hole: one flipped bit near the start of the newest segment silently threw away every record after it.) A bad record anywhere in an **older** segment can't be explained by a crash, since those segments were complete and synced before the next one began, so it's real corruption, and the engine refuses to open rather than silently dropping data. The read path checks the CRC again on every `get`, so bit rot discovered later becomes an error, never a wrong value. (`read_to_end` through `take(body)` is chapter 12's lesson again: a corrupt length field mustn't make recovery allocate gigabytes.)

## 7. What the Compiler Proved

**Proved by the compiler:**

- **Every record is fully encoded before it's written.** The buffer is built in memory, then written in one call; there's no code path that writes a header without its body.
- **Recovery can't index out of bounds.** Truncated records become `Scanned::Corrupt`, not panics.
- **Files are closed and descriptors released** on every path, including errors in the middle of recovery.

**Not proved: still your job.**

- **That `sync` happens before the acknowledgment.** Move `sync_data` after the `Ok` (or forget it) and every test that doesn't cut the power still passes (section 9).
- **That the directory is synced** after creating, renaming or deleting files.
- **That recovery's decisions are right.** Truncating the tail is correct only because unacknowledged writes are the only ones that can be torn; the reasoning lives in comments and tests, not types.
- **That the hardware doesn't lie.** Some drives acknowledge flushes they haven't done. Checksums let you *detect* the result.

## 8. Observe

**Watch the syncs.** On Linux, `strace -e trace=write,fdatasync,fsync,rename target/release/rkv serve ...` shows one `write` followed by one `fdatasync` per `SET`. `strace -c` gives their total time; when `fdatasync` dominates, the disk is your bottleneck. On macOS, `sudo fs_usage -f filesys <pid>` shows the `fcntl` (`F_FULLFSYNC`) calls.

**Inspect the log.** The format is simple enough to read with `xxd target/.../00000001.log | head`: a CRC, a flags byte, two lengths, the key, the value. Being able to read your storage format by hand is what makes corruption debuggable.

**Measure your own disk.** Run `sync_cost` on each machine you deploy to. The difference between a laptop SSD, a server NVMe drive with power-loss protection, and a network volume can be 100× or more, and it decides how your system must batch writes.

## 9. Break It

### Tear the tail, flip a bit

```rust,ignore
{{#include ../../code/ch18-durability/src/bin/recovery.rs:all}}
```

```console
$ cargo run -q --release -p ch18-durability --bin recovery
wrote 100 keys: Stats { keys: 100, segments: 2, live_bytes: 6900, total_bytes: 6900 }
after tearing the tail: Stats { keys: 99, segments: 2, live_bytes: 6831, total_bytes: 6831 } (key099 = None)
after flipping one bit: refused to open: corrupt record in sealed segment …/00000001.log at offset 0 (file length 4071)
```

Cutting 20 bytes off the newest segment simulated a crash in the middle of the last append: recovery dropped exactly that record and kept the other 99. Flipping one bit in the first segment simulated media corruption: the CRC caught it and the engine refused to start, naming the file and offset. The engine's own tests do the same exhaustively. Here is the torn-tail test, which cuts every possible number of bytes off the last record:

```rust,ignore
{{#include ../../code/rkv/src/engine.rs:torn_test}}
```

### `kill -9` with and without `fsync`

Write to an `rkv` server as fast as possible, kill it with `SIGKILL` after half a second, restart it, and check every write it acknowledged:

```rust,ignore
{{#include ../../code/ch18-durability/src/bin/kill_test.rs:all}}
```

```console
$ cargo run -q --release -p ch18-durability --bin kill_test
sync=true      139 writes acknowledged in 0.5 s (   275/s), 0 lost after kill -9
sync=false   18655 writes acknowledged in 0.5 s ( 36905/s), 0 lost after kill -9
```

Both versions lost **nothing**, and the unsynced one was 130 times faster. That isn't proof that syncing is unnecessary. It's the page-cache layer in the diagram at work: `kill -9` destroys the process, not the kernel, and the kernel still had every byte the server had written. The same test after a power cut would show the unsynced server losing up to the last several seconds of acknowledged writes. Power-loss testing needs tools that simulate it: a VM whose disk cache is discarded, Linux's `dm-flakey`/`dm-log-writes`, or LazyFS. This is the most important limitation of crash testing on a running machine, and the reason `rkv` syncs by default and calls `--no-sync` out as unsafe.

## 10. Improve It

**Decide what "acknowledged" means, then enforce it.** For `rkv`, `OK` means "synced to stable storage". Write that down (it's in `Options::sync`'s doc comment), test it, and make any weaker mode an explicit, documented option.

**Replace whole files atomically.** Write a temporary file in the same directory (same file system, so `rename` is atomic), `sync_all` it, `rename` over the target, and `sync_all` the directory. Never truncate a file you care about in place.

**Checksum everything you read back.** Per-record CRCs turn silent corruption into a detectable error, and let recovery tell a torn tail (truncate and continue) from real damage (refuse). Verify on every read, not just at startup.

**Batch your syncs: group commit.** At 3 ms per sync, a server that syncs every write separately can't exceed about 300 writes per second, however many clients it has. But one sync can cover many writes: collect all the appends that arrived while the previous sync was in progress, write them together, sync once, then acknowledge them all. With 100 concurrent clients that's up to 100× the throughput with the same guarantee. Chapter 21 adds this to `rkv` and measures it.

**Test recovery, not just writing.** Crash-injection tests (kill the process at random points), torn-write tests (truncate at every byte), and corruption tests (flip bits) belong in the normal test suite. `rkv`'s engine and end-to-end tests do all three. For power loss, test in a VM or with a fault-injecting file system.

## 11. Exercises

1. Run `sync_cost` on another machine or file system (an external drive, a network share, a Linux VM). How do the four numbers compare?
2. Change `replace_atomic` to skip the final directory `sync_all`. Is the result still atomic? Still durable? Which failure would show the difference?
3. Change `rkv`'s `append` to call `sync_data` *after* updating `active_len` and returning the location. Do any tests fail? Which failure would the change actually affect?
4. Write a test that writes 1,000 records with `sync: true`, then truncates the newest segment at a random offset 100 times, reopening each time. Check that the recovered keys are always a prefix of the written ones.
5. Add a `--sync-every N` option to `rkv`: sync after every N writes, acknowledging each write immediately. What guarantee does it give? How would you describe it to a user?
6. Implement group commit in a standalone program: four threads append records through a shared writer that syncs once per batch. Measure appends per second against syncing each record.
7. Read the "fsyncgate" story (PostgreSQL, 2018): what happens on Linux when `fsync` fails and you call it again? What should `rkv` do if `sync_data` returns an error?

## 12. Checkpoint

You should now be able to answer:

- What has happened when `write` returns `Ok`? What survives a process crash, and what survives a power loss?
- What does `fsync` cost on this machine, and why is raw `fsync` on macOS not enough?
- Why did the naive file replacement leave truncated files, and what four steps make replacement atomic and durable?
- What's in an `rkv` log record, and what does the checksum cover?
- Why does recovery truncate a bad record at the end of the newest segment but refuse to open with a bad record in an older one?
- Why did the unsynced server lose nothing after `kill -9`, and why doesn't that mean syncing is unnecessary?
- How does group commit raise write throughput without weakening the guarantee?

Next, [chapter 19](19-a-log-structured-storage-engine.md) builds the rest of the storage engine on this log: an index, compaction, and the move from a Bitcask design to sorted segments.
