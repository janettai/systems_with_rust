# Book Plan: Systems Programming and Engineering from First Principles in Rust

Status: **first full draft complete; published at https://janettai.github.io/systems_with_rust/ (2026-11-29)**. 22 chapters + appendices A–D, all code tested (`cargo test --workspace`: 45 passing). Revision pass: consistency read-through done (2026-11-29: commands, identifiers, paths, cross-references, stale `rkv` output in ch17, section-7 structure in ch9/14/18, two unkept forward promises now backed by tests, landing page). Next: re-run every chapter's numbers on one quiet machine (ch18's `kill_test` first, since group commit is now the default), then an outside reader.

## 1. Positioning

This is the sibling of *Systems Programming from First Principles in OCaml*, written in the same form: an mdBook in `tutorials/`, a fixed chapter structure, and one system that grows across the book. It is not a translation of that book. Rust changes three things, and the book is built around them:

1. **Ownership is resource management.** In the OCaml book the reader asks "who closes this descriptor?". In Rust the type system answers it. `Drop`, `OwnedFd`, moves, and borrows become the way the book talks about descriptors, buffers, locks, and mappings.
2. **`unsafe` and FFI are first-class topics.** Rust lets us write the layer the OCaml book could only call into: raw syscalls, C bindings, allocators, memory maps. Each one is a contract the reader has to state and then check.
3. **"Engineering" earns its place in the title.** Testing, performance, and shipping each get a full chapter, not a final appendix.

**Reader:** knows basic Rust (has read most of *The Rust Programming Language*: ownership, traits, generics, `Result`, modules, Cargo). Has no prior systems background. The OCaml book is not a prerequisite.

**Not a goal:** teaching Rust from scratch, kernel, embedded or `no_std` development, or serving as a reference for the full Tokio/async ecosystem.

## 2. Chapter structure

Each chapter keeps the OCaml book's 12-section structure, with two sections adapted for Rust (marked *):

```text
 1. Why This Exists
 2. Mental Model
 3. The Raw Interface
 4. Small Example
 5. Build and Run                 * was "Compile and Run" (cargo, features, targets)
 6. What the Machine Did
 7. What the Compiler Proved      * new: which bugs the types ruled out, and which they did not
 8. Observe
 9. Break It
10. Improve It
11. Exercises
12. Checkpoint
```

Teaching loop (same as the OCaml book):

```text
problem -> machine model -> raw interface -> tiny implementation
        -> observe -> break -> improve -> abstraction
```

Questions every chapter comes back to: Which bytes exist? Who owns this resource? What can block? What did the compiler prove, and what is still my job? What survives a crash?

## 3. Destination: what the reader builds

```text
                 framed binary protocol over TCP
 clients ───────────────────────────────────────────┐
                                                    v
                                     ┌───────────────────────────┐
                                     │  rkv server (async, Tokio) │
                                     │  graceful shutdown, limits │
                                     └─────────────┬─────────────┘
                     tracing + metrics             │
                   <───────────────────────────────┤
                                                   v
                                ┌──────────────────────────────────┐
                                │ storage engine                    │
                                │  WAL -> Bitcask log + index       │
                                │  -> sorted segments + compaction  │
                                │  crash recovery                   │
                                └──────────────────────────────────┘
```

`rkv` accepts `GET`/`SET`/`DELETE`/`SCAN` and handles many clients concurrently. It survives `kill -9` and torn writes, applies backpressure and shuts down cleanly, exports traces and counters, and ships with a property-test, fuzz, and crash-injection suite. It stays small enough that the reader can point to every descriptor, copy, lock, and fsync in the code.

## 4. Outline (7 parts, 22 chapters, 4 appendices)

### Part I: The Machine and the Language Boundary

**1. Programs, Processes, and the OS**
What a Rust binary is: `main`, `std` vs `core`, the libc underneath, exit codes, argv/env, and the syscall boundary.
*Observe:* `strace`/`dtruss` on `hello`; release build size; `ldd`/`otool -L`.
*Break:* a panic vs `process::exit` vs `abort`, and which destructors run in each.

**2. Memory: Stack, Heap, and Layout**
Address space, stack frames, the heap, `size_of`/`align_of`, `#[repr(C)]`, padding, niche optimization (`Option<Box<T>>`), and how `Box`, `Vec`, and `String` are laid out.
*Observe:* print addresses; `Vec` capacity growth; `size_of::<Option<&T>>()`.

**3. Ownership as Resource Management**
RAII, `Drop`, moves as transfer of responsibility, `mem::forget`, and why leaks are "safe". Wrapping a raw fd by hand, then `OwnedFd`/`BorrowedFd`.
*Break:* double close and use-after-close in C-style code, then the same program in Rust.

**4. Borrowing, Slices, and Buffers**
`&[u8]`/`&mut [u8]` as the `(buffer, offset, length)` triple, lifetimes as regions of validity, `split_at_mut`, owned vs borrowed buffers, and `str` vs `[u8]` vs `OsStr`.
*Observe:* where copies happen; when a borrow forces a copy and when it doesn't.

**5. Errors at the System Boundary**
errno → `io::Error`, `ErrorKind`, `EINTR`/`EAGAIN`, `?`, library vs application errors (`thiserror` vs `anyhow`), and panics vs recoverable failures.
*Break:* ignored partial writes and swallowed errors.

### Part II: Files, Processes, and IPC

**6. File Descriptors and Files**
The fd table, `open` flags, `std::fs` vs `rustix`/`libc`, metadata, permissions, and directories.
*Observe:* `lsof`, `/proc/self/fd`.

**7. Building `cat`: Buffering and Syscall Cost**
The `Read`/`Write` traits, short reads/writes, `read_exact`/`write_all`, `BufReader`/`BufWriter`, syscall cost, `io::copy`, and `sendfile`/`copy_file_range`.
*Observe:* `hyperfine` across buffer sizes; syscall counts.
*Break:* a 1-byte buffer; forgetting to flush `BufWriter` before exit.

**8. Processes, Pipes, and Signals**
`std::process::Command`, `posix_spawn`, why `fork` is dangerous in multithreaded Rust, fd inheritance and `CLOEXEC`, zombies and `wait`. Pipes and EOF, signal safety, `signal-hook`, the self-pipe trick, and the shape of graceful shutdown.
*Build:* a mini shell that runs a pipeline.
*Break:* a pipeline that hangs because one write end stayed open.

### Part III: `unsafe` and the Foreign Boundary

**9. `unsafe` Rust and Raw Pointers**
What `unsafe` unlocks and what it doesn't, invariants and `// SAFETY:` comments, aliasing rules (Stacked/Tree Borrows), `MaybeUninit`, and checking with Miri.
*Build:* a fixed-capacity ring buffer with a safe API over unsafe internals.
*Case study:* memory-mapped files (`memmap2`, page faults, the page cache) as an unsafe contract that another process can break. *Break:* SIGBUS after truncation.

**10. FFI: Calling C and Being Called by C**
`extern "C"`, `CStr`/`CString`, ownership across the boundary, `bindgen`, `cbindgen`, callbacks, and panics across FFI.
*Build:* a safe wrapper around a real libc API with no std wrapper.

### Part IV: Networking and Protocols

**11. TCP Sockets and a Blocking Server**
Sockets as fds, `TcpListener`/`TcpStream`, the backlog, `SO_REUSEADDR`, half-close, Nagle and `TCP_NODELAY`, and one-thread-per-connection.
*Break:* a stalled client blocks everyone; too many threads exhaust resources.

**12. Protocols, Framing, and Encoding**
Streams aren't messages: length-prefixed framing, incremental parsers, zero-copy parsing with borrowed slices, `bytes::BytesMut`, and limits against hostile input. Endianness, varints, hand-rolled codecs vs `serde` + `postcard`, and versioning.
*Build:* the `rkv` wire protocol.
*Break:* a truncated frame, a 4 GB length prefix, a v1 message read by a v2 decoder.

### Part V: Concurrency

**13. Threads, `Send`, and `Sync`**
OS threads, `thread::scope`, how `Send`/`Sync` rule out data races, channels (`mpsc`, crossbeam), and thread pools.
*Compiler proved:* the classic shared-counter race doesn't compile.

**14. Locks, Atomics, and Memory Ordering**
`Arc`, `Mutex`, `RwLock`, poisoning, deadlock (which Rust does *not* prevent), atomics, the Acquire/Release/SeqCst orderings, and testing with `loom`.
*Build:* a lock-free SPSC queue, checked with loom.

**15. Event-Driven I/O from Scratch**
Readiness vs completion, `epoll`/`kqueue` through `mio`, non-blocking sockets, per-connection state machines, and edge- vs level-triggered events.
*Build:* a single-threaded event-loop echo server.

**16. Futures: Building a Tiny Async Runtime**
`Future`, `Poll`, `Waker`, `Pin` and why it exists, `async fn` as a compiler-generated state machine, a minimal executor, and a reactor on top of ch. 15.
*Build:* a ~300-line runtime that runs the echo server.

**17. Async in Practice with Tokio**
Tasks, the multi-threaded scheduler, blocking in async, cancellation safety, `select!`, backpressure with bounded channels, timeouts, and structured shutdown (`JoinSet`, `CancellationToken`).
*Break:* a cancelled future that loses a half-read frame.

### Part VI: Storage and Durability

**18. Durable Writes, WALs, and Crash Recovery**
What `write` returns vs what's on disk, `fsync`/`fdatasync`, directory fsync, atomic rename, checksums, torn writes, and a write-ahead log with replay.
*Break:* crash-injection harness: kill mid-write, truncate, flip bits.

**19. A Log-Structured Storage Engine**
First a Bitcask design: an append-only log plus an in-memory hash index, with recovery that can be reasoned about completely. Then the upgrade: a memtable plus immutable sorted segments, merge-on-read, `SCAN`, and compaction.
*Build:* the `rkv` storage engine.

### Part VII: Engineering the System

**20. Testing Systems Code**
Unit and integration tests, property testing (`proptest`), fuzzing (`cargo-fuzz`), model-based testing against a `BTreeMap`, fault injection, and deterministic simulation testing.

**21. Performance and Allocators**
Benchmarking pitfalls, `criterion`/`divan`, `perf`/flamegraphs/Instruments. `GlobalAlloc`, `Layout`, a counting allocator, bump/arena allocators, and when arenas pay off. Cache behavior and data layout, and release profile settings (LTO, codegen-units, PGO).

**22. Capstone: Shipping `rkv`**
Wiring it together: async server + protocol + engine + graceful shutdown. Observability with `tracing` spans and metrics, configuration and resource limits, and packaging (static musl build, container, systemd/launchd). Then a load test, a crash test, a profile, and a written design review.

### Appendices

- **A. Rust Refresher for Systems Readers:** the subset of Rust the book assumes, with pointers into *The Rust Programming Language*.
- **B. Stretch Goal: Replicating `rkv`:** leader/follower log shipping, follower catch-up, and what breaks without consensus.
- **C. io_uring and Completion-Based I/O:** the completion model vs ch. 15's readiness model, and buffer ownership problems in async Rust.
- **D. Reading List:** OSTEP, TLPI, *Rust Atomics and Locks*, DDIA, and *Database Internals*.

## 5. Dependency map

```text
1 ─ 2 ─ 3 ─ 4 ─ 5
            │
            6 ─ 7 ─ 8 ──────────────┐
                                    │
            9 ─ 10                  │
                                    │
           11 ─ 12                  │
            │                       │
           13 ─ 14 ─ 15 ─ 16 ─ 17 ──┤
                                    │
                18 ─ 19 ────────────┤
                                    │
                     20 ─ 21 ─ 22 <─┘
```

## 6. Conventions

- **Toolchain:** stable Rust via rustup, edition 2024, version pinned in `code/rust-toolchain.toml`. Nightly (installed with the `miri` component) only for Miri and `cargo-fuzz`, and called out where used.
- **Platform:** Linux is the primary target (`epoll`, `strace`, `/proc`). Each chapter carries a "macOS notes" box (`kqueue`, `dtruss`/Instruments, `otool`).
- **Dependencies:** each chapter writes the mechanism by hand first, then shows the crate (`rustix`, `mio`, `bytes`, `tokio`, `tracing`, `proptest`). No crate appears before the reader has built a small version of it.
- **Code:** every listing compiles. Listings live in the `code/` Cargo workspace and are pulled into chapters with mdBook `{{#include ../code/...}}` (use `ANCHOR:` markers for excerpts). CI runs `cargo test --workspace` and `mdbook build`.
- **Crate naming:** `code/chNN-slug/` per chapter (added as chapters are written); `code/rkv/` is the growing capstone.
- **Diagrams:** each chapter gets 2–4 Excalidraw-style diagrams for ideas that are spatial or temporal (layers, lifecycles, memory layouts, state machines); small byte-level pictures stay as ASCII in code blocks. Source is `diagrams/<chNN-name>.json` (Excalidraw element format with `title` as alt text); `python3 tools/diagrams.py` renders `src/diagrams/<name>.svg` (embedded with `![alt](../diagrams/<name>.svg)`) and `diagrams/<name>.excalidraw` (open at excalidraw.com to tweak; port changes back to the JSON). Check renders with headless Chrome before committing.
- **Tools for observing:** `strace`/`dtruss`, `lsof`, `ss`, `hyperfine`, `perf`/`cargo flamegraph`, `nc`, `od`/`xxd`, Miri, loom.

## 7. Repository layout

```text
systems_with_rust/
├── book.toml            # src = "src" (keeps code/target out of the rendered book)
├── README.md            # repo pointer
├── PLAN.md              # this file
├── src/
│   ├── README.md        # book landing page
│   ├── SUMMARY.md       # chapter order
│   ├── tutorials/       # 01-....md … 22-....md
│   ├── appendices/      # a-....md … d-....md
│   └── diagrams/        # rendered SVGs
├── diagrams/            # diagram sources (*.json) + editable *.excalidraw
├── tools/diagrams.py    # JSON -> SVG + .excalidraw
└── code/                # Cargo workspace
    ├── Cargo.toml
    ├── rust-toolchain.toml
    ├── chNN-slug/       # one small crate per chapter
    └── rkv/             # the growing capstone crate
```

## 8. Work plan

1. ~~**Prototype `rkv` end-to-end**: protocol, blocking server, Bitcask engine, Tokio server.~~ Done 2026-11-29 (see §9).
2. Write chapters in order, extracting and polishing code from the prototype into `chNN` crates and `rkv`.
3. Prototype the remaining pieces just before their chapters: ~~event loop (15), hand-built runtime (16), sorted segments (19, now `rkv::sorted`), loom (14), fuzz targets (20, `code/rkv/fuzz`, nightly), group commit (21)~~, `tracing`/metrics (22).
4. Write appendices last, then revise `README.md`.

## 9. Prototype status and findings

`code/rkv` (~1,100 lines including tests). `cargo test` runs 20 tests, all passing, and clippy is clean.

| Module | Chapters | What it has |
|---|---|---|
| `protocol.rs` | 12 | Length-prefixed frames, incremental `parse_frame`, `MAX_FRAME` limit, borrowed-slice decoder; proptest round-trip / never-panics / every-prefix-rejected |
| `engine.rs` | 18, 19 | Checksummed records, segment rotation, `pread` reads with CRC verification, torn-tail truncation, sealed-segment corruption = error, compaction published via `MANIFEST` atomic rename; model-based proptest against `BTreeMap` |
| `server.rs` | 11, 17, 22 | Thread-per-connection server; Tokio server with connection semaphore, idle timeout, pipelining, `spawn_blocking` for fsync, graceful shutdown with a grace period |
| `client.rs`, `main.rs` | 22 | Blocking client; CLI `serve/get/set/del/scan/compact/stats` |
| `tests/e2e.rs` | 11, 17, 18, 20, 22 | Both servers, 16 concurrent clients, pipelining, malformed and oversized frames, **acknowledged writes survive `kill -9`** (5 rounds), SIGTERM clean shutdown |

**Teaching material found while building** (use these in Break It / What the Compiler Proved):

- **ch. 8:** `kill -TERM` on `cargo run` doesn't reach the server child, so the smoke test hung. Good motivation for process groups and signal forwarding.
- **ch. 12:** don't trust a count field for preallocation (`Vec::with_capacity(count)` from the wire is a memory DoS).
- **ch. 17:** a first draft passed `&Metrics` into `spawn_blocking` via a raw pointer. That's unsound, because aborting the connection task during shutdown doesn't stop the blocking task. A real "the compiler was right, `'static` exists for a reason" example.
- **ch. 18:** a corrupt length field during recovery must not drive allocation; read through `Read::take`. The `kill -9` test passes even without fsync, because the page cache survives process death. The chapter must separate *process* crash from *power* crash. On macOS, raw `fsync` doesn't flush the drive cache (`F_FULLFSYNC` does); measured in ch. 18, `std`'s `sync_all`/`sync_data` already use `F_FULLFSYNC` (≈3 ms vs ≈20 µs for raw `fsync`).
- **ch. 19:** naive compaction (write new segments, then delete old ones) can **resurrect deleted keys** if it crashes midway: an old tombstone is deleted while an older value survives. The fix is to publish the new lowest live segment id in a `MANIFEST` via atomic rename. A test covers it.
- **ch. 20:** fault injection (`ch20-testing/src/bin/crash_points.rs`) found that Bitcask recovery treated *any* bad record in the newest segment as a torn tail: one flipped bit silently dropped up to 30 acknowledged writes. Fixed: refuse if an intact record follows the damage. `cargo fuzz` found three crashes in `sorted::Segment::open` (footer count drives a 121 GB allocation; `data_end` inside footer underflows; backwards index offsets underflow in `block_from`), each in under 10 s; fixed and kept as `fuzz_regressions`. The sorted engine's WAL replay had the same torn-tail flaw; fixed in ch. 22 (`bit_flip_early_in_wal…`).
- **ch. 21:** group commit (`Engine::set_deferred` + `Commit::wait`, server default; `--no-group-commit` to compare): 64 clients 298 → 8,192 durable writes/s, p99 2.2 s → 9.9 ms. First design (writers `write()` themselves, leader only syncs) plateaued at ~1,400/s: on macOS APFS, `write()` stalls during `F_FULLFSYNC`, even on other files (`write_during_sync.rs`); fix = writers append to an in-memory batch, leader writes + syncs. Profiling `--no-sync` with `sample` showed blocking-pool threads queued on the engine mutex; requests that can't fsync now run inline (SET 77k → 99k/s, GET 118k → 180k/s). LTO: −31% binary, no speedup. Next bottleneck: engine `Mutex` for reads (exercise: `RwLock`).
- **ch. 19 motivation:** the `BTreeMap` index makes `SCAN` easy but holds every key in memory, which is the reason to move to sorted segments.

## 10. Decision log

| Date | Decision |
|---|---|
| 2026-11-29 | 22 chapters + 4 appendices (merged: processes/pipes/signals; memory maps into `unsafe`; framing/encoding; allocators into performance; observability into capstone). |
| 2026-11-29 | Companion code is a CI-tested Cargo workspace; listings pulled in with `{{#include}}`. |
| 2026-11-29 | Capstone engine: Bitcask first, upgraded to sorted segments + compaction in ch. 19. Replication is appendix B. |
| 2026-11-29 | Hand-built async runtime (ch. 16) comes before Tokio (ch. 17). |
| 2026-11-29 | No `no_std` appendix. |
| 2026-11-29 | `rkv::sorted` (memtable + WAL + sorted segments + sparse index + streaming compaction) added beside the Bitcask engine; Bitcask stays the default, ch. 22 lets the server choose. |
| 2026-11-29 | ch. 22: engine chosen via `rkv::store::Store` enum (detected from files; mismatch refused), metrics as hand-rolled Prometheus text on `--metrics-addr`, `tracing` logs to stderr, config = flags > `RKV_*` env > defaults. Packaging in `code/rkv/packaging/` (scratch Dockerfile, hardened systemd unit run under real systemd in a container, launchd plist). Design review in `code/rkv/DESIGN.md`, included into ch. 22. |
| 2026-11-29 | Appendices: B and C backed by crates (`appb-replication`: deterministic leader/follower model with 5 failure scenarios; `appc-uring`: Linux-only io_uring benchmark, run in colima). A's samples compile with `-D warnings`. |
| 2026-11-29 | Book source moved under `src/` (mdBook copied `code/target` into the build: 303 MB). Diagrams: JSON source -> SVG + .excalidraw via `tools/diagrams.py`. |
