# 21. Performance and Allocators

## 1. Why This Exists

`rkv` is correct now, and chapter 20 checked that it stays correct under crashes and damaged files. It isn't fast. With durability on, it acknowledges about 300 writes per second, whether 1 client is writing or 64. With durability off, a single global lock and a thread handoff on every request cap it well below what the hardware can do.

Performance work is easy to get wrong in two ways. You can optimize something that doesn't matter, or you can "measure" something the compiler, the caches or the operating system has quietly changed. This chapter does it carefully on real problems. It takes `rkv` from 300 to 8,200 durable writes per second for 64 clients, and from 118,000 to 180,000 reads per second.

Along the way it shows three things:

- **Benchmarks lie.** Here are the specific ways, and how to catch them.
- **A profiler shows what the code is doing, not what you expected.** Here, that was threads waiting in line for a lock.
- **Memory layout and allocation matter.** The same million-key index uses anywhere from 37 MB to 106 MB, and from 2 heap blocks to 1.1 million, depending on how it's laid out.

The chapter also contains a mistake I made: the first version of group commit was barely faster than no group commit at all, for a reason nobody would guess without measuring.

## 2. Mental Model

**Performance work is a loop:**

1. Measure the real thing.
2. Find where the time goes.
3. Form a hypothesis.
4. Test the hypothesis on its own.
5. Change one thing.
6. Measure again.

Skipping step 4 is how plausible fixes end up doing nothing. Skipping step 6 is how they end up making things slower.

**Know which resource you're waiting for.** A request's time is spent in one of four places:

- computing (CPU)
- waiting for memory (cache misses)
- waiting for the kernel (system calls, I/O, page faults)
- waiting for another thread (locks, queues, handoffs)

Each needs a different fix. Faster code doesn't help a program that's waiting for a disk, and a better allocator doesn't help a program that's waiting for a lock.

**Throughput and latency are different numbers.** For a closed loop of N clients that each wait for their answer before sending again, *throughput = N / latency* (Little's law). That gives two ways to get more throughput:

- Make each request faster.
- Let more requests share the slow part.

Group commit is the second kind. It doesn't make `fsync` any faster; it lets one `fsync` cover many writes.

## 3. The Raw Interface

| Tool | Use it for |
|---|---|
| `std::hint::black_box(x)` | stopping the optimizer from deleting or precomputing the work you're timing |
| `divan`, `criterion` | statistically sound microbenchmarks, with many samples, warm-up and outlier handling (`cargo bench`) |
| `divan::AllocProfiler` | counting allocations per benchmark iteration |
| a closed-loop load generator | measuring a whole server: N clients, throughput, p50 and p99 latency |
| `sample PID SECONDS` (macOS) | a quick text call-tree profile of a running process; `perf record -g` / `perf report` on Linux, plus `samply` or Instruments for a graphical view |
| `#[global_allocator]` + `GlobalAlloc` | replacing or wrapping the allocator, for example to count allocations |
| `[profile.*]` in `Cargo.toml` | `lto`, `codegen-units`, `opt-level`, `panic` |

A `GlobalAlloc` implementation is two `unsafe` functions that receive a `Layout` (a size and an alignment) and must hand back memory that satisfies it. Here's one that forwards to the system allocator and counts what's live:

```rust,ignore
{{#include ../../code/ch21-perf/src/bin/layout.rs:counting}}
```

It's `unsafe` to *implement*, because the allocator promises every caller in the program valid, unaliased, correctly aligned memory, and the compiler can't check that promise. Wrapping `System` and only adding counters keeps the promise trivially true.

## 4. Small Example

Before measuring `rkv`, it's worth seeing how a benchmark can be wrong. `pitfalls.rs` times a loop three ways, then shows two other traps:

```rust,ignore
{{#include ../../code/ch21-perf/src/bin/pitfalls.rs:fold}}
```

```console
$ cargo run --release -p ch21-perf --bin pitfalls
sum_to(1M), result unused                           0.0 ns/iter
sum_to(1M), result black_boxed                 101598.6 ns/iter
(0..black_box(1M)).sum()                            0.4 ns/iter
round 1: allocate and fill 256 MiB:  33.6 ms
round 2: allocate and fill 256 MiB:  47.6 ms
round 3: allocate and fill 256 MiB:  16.9 ms
10 runs of sum_to(2M): first 281 µs, min 224 µs, median 233 µs, max 283 µs
```

Each line shows a different way to fool yourself:

- **Dead code.** The first loop took 0.0 ns: its result was never used, so the optimizer deleted it. `black_box` on the *result* forces the work to happen, and the real cost is 0.1 ms.
- **The optimizer knows algebra.** Summing `0..n` took 0.4 ns even with the *input* hidden, because LLVM recognizes the loop as `n(n-1)/2` and replaces it with three instructions. A benchmark of that loop measures nothing about loops.
- **Cold starts.** The first two rounds of allocating 256 MiB paid for fresh pages from the kernel: a page fault for each one, plus zeroing. By round 3, the allocator reused memory it already had. (Round 2 is slow because the old vector is freed only *after* the new one exists.) The exact numbers vary from run to run, but the cold rounds are always slower.
- **Noise.** Ten runs of identical work ranged from 224 µs to 283 µs. On another run the median was 280 µs. The two clusters are probably the scheduler putting the thread on an efficiency core or a performance core. A single measurement could have been either.

Benchmark harnesses exist to deal with all of this. They run warm-up iterations, collect many samples, black-box inputs and outputs, and report a distribution:

```rust,ignore
{{#include ../../code/ch21-perf/benches/codec.rs:alloc_profiler}}
```

```rust,ignore
{{#include ../../code/ch21-perf/benches/codec.rs:benches}}
```

```console
$ cargo bench -p ch21-perf
                          fastest   median    alloc
crc32_bitwise  65536     345.6 µs  367.5 µs
crc32_fast     65536     587.8 ns  593.1 ns
decode_set     16        13.62 ns  14.27 ns  2 allocs, 29 B
decode_set     1024      20.79 ns  25.02 ns  2 allocs, 1.037 KB
decode_set     65536     722.4 ns  784.9 ns  2 allocs, 65.54 KB
```

(The output is condensed from divan's table.) Two findings:

- **The algorithm can be 600× of the answer.** Chapter 20's simulator used a bit-at-a-time CRC-32 to avoid a dependency, and it runs at 178 MB/s. `crc32fast` uses the CPU's dedicated CRC-32 instructions (carry-less multiplication on x86) to process 8 or more bytes per step, and does the same 64 KiB in 593 ns.
- **Decoding a request makes exactly two allocations,** one for the key and one for the value, whatever their size. Decoding a 16-byte value takes 14 ns. At 180,000 requests per second, decoding is not where the time goes.

## 5. Build and Run

### The real benchmark: durable writes

`load.rs` starts a fresh `rkv` server and runs N clients, each sending 100-byte `SET`s back to back for two seconds. It records every request's latency:

```rust,ignore
{{#include ../../code/ch21-perf/src/bin/load.rs:run}}
```

Here's the server as Part VI left it, with every write followed by `sync_data`:

```console
$ cargo build --release -p rkv && cargo run --release -p ch21-perf --bin load -- --mode per-write
mode       clients     writes/s     p50 µs     p99 µs
per-write        1          268       3973       4265
per-write        4          268      11969      15144
per-write       16          278      34994    1688899
per-write       64          298     130830    2193445
```

Throughput is flat at one `fsync` per write, about 270 per second, no matter how many clients there are. Latency grows with the queue, and at 16 clients, p99 is **1.7 seconds**. The engine mutex isn't fair: an unlucky client can lose the race for it again and again while others go ahead.

### Group commit

There's no way to make one `fsync` faster, so the fix is to make each one cover many writes. That's **group commit**: writers that arrive while a sync is running wait together, and the next sync covers all of them.

![Group commit: who does what](../diagrams/ch21-leader.svg)

The engine side has two parts. The first queues a write in memory and hands back a ticket; the second is the leader's job, run under the engine lock:

```rust,ignore
{{#include ../../code/rkv/src/engine.rs:deferred}}
```

The coordination lives in `Commit`. Whichever waiter finds no sync running becomes the leader:

```rust,ignore
{{#include ../../code/rkv/src/engine.rs:group_commit}}
```

The server appends while holding the lock, and waits after releasing it:

```rust,ignore
{{#include ../../code/rkv/src/server.rs:handle_group}}
```

```console
$ cargo run --release -p ch21-perf --bin load -- --mode group --clients 1,4,16,64,256
mode       clients     writes/s     p50 µs     p99 µs
group            1          267       3971       4169
group            4          522       7964       9878
group           16         2080       7918       8536
group           64         8192       7888       9880
group          256        30366       8268      12198
```

At 64 clients, throughput went from 298 to **8,192 writes per second (27×)**, and p99 latency from 2.2 seconds to **9.9 ms**.

Latency now hardly depends on load: every write waits for at most the sync in progress plus its own, about two syncs or 8 ms. By Little's law, throughput is then simply clients ÷ 8 ms, which is why 4 clients get only 2× (522/s) while 256 clients get 30,000/s. One client sees no benefit at all, because there's nobody to share a sync with.

Durability still holds:

```console
$ cargo run --release -p ch21-perf --bin load -- --kill
8512 writes acknowledged by 64 clients, 0 lost after kill -9
```

I ran it three times, and lost 0 writes each time. This test can't check that `fsync` really happened: as chapter 18 showed, `kill -9` leaves the page cache intact. What it *can* check is that no write is acknowledged while it's still sitting in the in-memory batch (see section 9).

## 6. What the Machine Did

### Why the first group commit barely worked

The code above is the *second* version. In the first, writers called `write()` themselves, under the engine lock, and only the leader's `fsync` was shared. That looks equivalent: `write()` takes 2 µs, so why would it matter who calls it? The measurements said otherwise:

![Three ways to make writes durable](../diagrams/ch21-group-commit.svg)

The first version reached only 1,400 writes per second at 64 clients, with a p50 of 47 ms. Taking the network out of the picture with 64 threads writing straight into the engine (`group_inproc.rs`) gave the same plateau, so the server wasn't the problem. Tracing every sync showed the real number: **each fsync covered about 6 writes**, though 64 threads were writing. The other 58 weren't getting their records into the file while the sync ran.

The hypothesis was that a `write()` might wait for an `F_FULLFSYNC` already running. Testing that hypothesis on its own (`write_during_sync.rs`) means timing small writes while another thread syncs in a loop:

```console
$ cargo run --release -p ch21-perf --bin write_during_sync
same file        1061 writes  p50   174.9 µs  p90  3470.5 µs  p99  4603.2 µs  (516 syncs)
different file   1184 writes  p50  1853.6 µs  p90  3402.8 µs  p99  3594.3 µs  (612 syncs)
```

A 118-byte write normally takes about 2 µs (chapter 18). During an `F_FULLFSYNC` on this Mac's APFS volume, writes **stall for milliseconds**, even writes to a *different file*.

So in the first design, a writer would take the engine lock, call `write()`, and sit there until the sync finished, with every other writer queued behind it on the lock. Only the handful that got their writes in before the sync started could join it.

The fix follows from the cause: **during a sync, writers don't touch the file at all.** They append to a `Vec<u8>` in memory, and the leader does one `write()` for the whole batch just before it syncs.

How bad the stall is depends on the platform. The same experiment in a Linux VM (ext4 under Docker's overlay file system, chapter 22) gave:

```console
same file        4938 writes  p50     5.2 µs  p90    15.5 µs  p99  3071.8 µs  (485 syncs)
different file   5098 writes  p50     4.7 µs  p90    12.5 µs  p99  2862.3 µs  (351 syncs)
```

There, most writes go through during an fsync, and only about 1 in 100 stalls. The first design would have done much better on Linux than on macOS, and the batched design is better on both. That's the whole lesson: the design that works everywhere comes from measuring the places it runs, not from reasoning about what a system call ought to cost.

### Profiling the no-sync path

With `--no-sync`, 64 clients reached 78,000 `SET`s and 118,000 `GET`s per second. To find out what limits that, `sample` profiles the server while it's under load:

```console
$ ./target/release/rkv serve --no-sync --addr 127.0.0.1:7979 &
$ ./target/release/hammer 127.0.0.1:7979 64 8 &
$ sample $(pgrep -f 'rkv serve') 4 -file profile.txt
Sort by top of stack:
    __psynch_mutexwait   10024
    __psynch_cvwait       9607
    __psynch_mutexdrop      97
    kevent                  90
    write                   77
    ...
```

Almost every sample is a thread *waiting*. The process had 117 threads, most of them in Tokio's blocking pool. Following the call tree up from `__psynch_mutexwait` leads to `respond` → `handle_group` → `Mutex::lock` on the engine, plus some contention on the blocking pool's own lock in `spawn_task`. The work itself, the `write` and the B-tree insert, barely shows up.

Here's what each request did:

1. A worker handed the request to a blocking-pool thread.
2. That thread queued for a lock held for about 2 µs at a time.
3. When the lock was released, the kernel woke the next thread in line.
4. The result went back to the worker.

The handoffs and wake-ups cost several times more than the work.

Chapter 17 put every engine call on `spawn_blocking` because an `fsync` can take milliseconds. But only a `SET` or `DEL` with sync on can call `fsync`. Everything else takes microseconds, and for work that short, a thread handoff costs more than the work itself. So `async_conn` now sends only the requests that might sync to the blocking pool:

```rust,ignore
let may_sync = syncs && matches!(body.first(), Some(2 | 3)); // SET, DEL
let resp = if may_sync {
    let (engine, metrics) = (engine.clone(), metrics.clone());
    tokio::task::spawn_blocking(move || respond(&engine, &metrics, &body)).await.map_err(io::Error::other)?
} else {
    respond(&engine, &metrics, &body)
};
```

```console
$ ./ch21-perf/bench.sh --no-sync          before          after
set    1 clients                        37,572/s   →   51,473/s
set   64 clients                        77,339/s   →   98,660/s
get    1 clients                        40,301/s   →   61,867/s
get   64 clients                       117,512/s   →  180,357/s
```

That's +27% for writes and +53% for reads, from *removing* concurrency. The reads benefit with sync on as well (179,060/s at 64 clients), since a `GET` never syncs.

## 7. What the Compiler Proved

**`#[must_use]` on `Ticket`.** A deferred write isn't durable until its ticket is waited on. If a caller drops the ticket without waiting, the compiler warns:

```text
warning: unused `Ticket` that must be used
   = note: a deferred write is not durable until its ticket is waited on
```

That isn't a proof, since a warning can be ignored, but it turns the most likely mistake into a visible one.

**`Send` and `Sync` made the leader design checkable.**

- `Commit` is shared through an `Arc` between blocking threads, so it must be `Sync`. It is, because its state sits behind a `Mutex`.
- The leader syncs a `File` *after* releasing both locks. That works because `write_batch` returns an owned, duplicated handle (`try_clone`), not a reference into the engine. A reference would have kept the engine borrowed, and therefore locked, during the sync. The borrow checker would have rejected `drop(guard)` while the reference was alive.

**Lifetimes make the arena safe to use.** A bump arena (section 8) hands out `&'a [u8]` tied to `&'a self`. A `HashMap<&[u8], Loc>` built from it can't outlive the arena, and the arena can't be dropped or reset while the map exists. The single `unsafe` block inside `alloc` relies on two facts: a chunk's buffer never moves, because we never push past its capacity, and it's only freed when the arena is. Everything outside that block is checked.

**What the compiler can't see.** Lock contention, thread handoffs, cache misses and an `F_FULLFSYNC` that blocks unrelated writes are all invisible to the type system. Zero-cost abstractions keep *code* cheap; they say nothing about *waiting*. Every result in this chapter came from a measurement, not from reading the code.

## 8. Observe

### Memory layout: one index, four ways

Bitcask keeps every key in a `BTreeMap<Vec<u8>, Loc>`. Chapter 19 measured that as 24.8 MB for 300,000 keys. `layout.rs` builds a million-key index four ways and measures each with the counting allocator.

The arena hands out slices from big chunks, which are freed all at once:

```rust,ignore
{{#include ../../code/ch21-perf/src/bin/layout.rs:arena}}
```

The sorted layout stores all the keys in one buffer, with a sorted table of offsets:

```rust,ignore
{{#include ../../code/ch21-perf/src/bin/layout.rs:sorted_vec}}
```

```console
$ cargo run --release -p ch21-perf --bin layout
layout (1M keys)          blocks   live MB  build ms    get ns   iter ms
BTreeMap<Vec<u8>, _>     1090913      62.2       191       303       1.1
HashMap<Vec<u8>, _>      1000001     106.0        56        41       2.0
HashMap<&[u8], _>+arena       13      81.8        55        36       2.0
sorted Vec + one buffer        2      37.0       143       549       0.4
```

![The same index, two layouts](../diagrams/ch21-layout.svg)

Reading the table:

- **One allocation per key adds up.** The `BTreeMap` holds 1.09 million live heap blocks: a million keys plus about 90,000 tree nodes. Each `Vec<u8>` key costs a 24-byte header (pointer, length, capacity) on top of its 13 bytes of data. Those are the sizes requested; the allocator rounds each block up, so the real footprint is larger still.
- **A `HashMap` trades memory for speed.** Lookups take 41 ns instead of 303 ns, because there's one hash and about one cache miss, instead of dozens of key comparisons spread over several tree nodes, each node a likely cache miss. But it keeps its table at most 7/8 full and grows by doubling, so a million entries live in 2.1 million slots of 40 bytes each: 106 MB.
- **An arena removes the per-key blocks.** With the keys in the arena, the map holds 16-byte `&[u8]` slices, and the heap holds 13 blocks instead of a million. Building and lookups get slightly faster, since there are fewer allocator calls and more compact keys. Memory drops by 24 MB.
- **Contiguous data is fastest to scan and slowest to search.** The sorted vector plus one buffer is the smallest (37 MB, two blocks) and iterates fastest (0.4 ms: a linear scan the prefetcher can follow). But each lookup is a binary search with about 20 random jumps into a 24 MB table, each jump a likely cache miss, so lookups take 549 ns.

That's the same trade-off as chapter 19's sorted segments, in memory instead of on disk. No layout is best at everything. Pick the one whose weaknesses your workload doesn't touch.

**When arenas pay off:** many small objects with one shared lifetime. Examples are the keys of an index that is rebuilt as a whole, the nodes of a parse tree, or the temporaries of one request. You get fewer allocator calls, better locality, and freeing all of it at once costs about nothing. They don't pay off when objects die one at a time and the memory needs to be reused: an arena never gives back individual allocations.

### Release profiles

```toml
[profile.release-lto]
inherits = "release"
lto = "fat"
codegen-units = 1
```

| | `release` | `release-lto` |
|---|---|---|
| incremental build (touch `rkv`) | 1.2 s | 7.7 s |
| `rkv` binary size | 1,284,784 B | 885,088 B (−31%) |
| `layout` timings | — | within noise |
| server, 64 clients, `GET` | 180,813/s | 179,149/s (no change) |

Whole-program optimization made the binary 31% smaller and nothing measurably faster. That's expected for a program that spends its time in system calls and lock waits. LTO and profile-guided optimization (PGO) help CPU-bound hot loops, the kind `divan` measures. Measure before paying the build-time cost: here it buys only size.

## 9. Break It

### Acknowledge before the batch is written

In `handle_group`, skip the wait: replace `ticket.map(|t| commit.wait(engine, t))` with `None`. Every write is acknowledged as soon as it's queued:

```console
$ cargo run --release -p ch21-perf --bin load -- --kill
121796 writes acknowledged by 64 clients, 121796 lost after kill -9
```

Throughput looks spectacular, and every single acknowledged write is lost. Nobody waited, so nobody ever became a leader, and the batch never reached the file. This is the in-memory version of chapter 18's ack-before-sync bug, and here even `kill -9` catches it. The kill check now belongs in the test suite next to the e2e tests.

### Let writers write during the sync

Change `set_deferred` to call `write_all` on the active segment immediately, under the engine lock, and have the leader only sync. That's the first design from section 6. On macOS, `group_inproc` drops from 9,432 to about 1,750 writes per second at 64 threads, and the trace shows about 6 writes per sync. It's correct but slow, and the two locks interact in a way that no reading of the code reveals.

### Hold the lock across the fsync

In `Commit::wait`, keep the engine guard alive through `file.sync_data()`. That means taking the lock once around both the write and the sync. I expected this to fall all the way back to one write per sync. It didn't:

```console
  64 threads:    3912 writes/s, 519 syncs, 15.1 writes per sync
```

Writers can't queue during a sync, but they pile up on the engine lock. When the leader releases it, several get in before the next leader takes it. So throughput is less than half of the correct design (9,432/s with 36 writes per sync). The cost to readers is worse: every `GET` now waits up to a full 3.7 ms sync for a lock it needs for a microsecond. The comment `// <- the whole point` in `handle_group`, and the equivalent in `wait`, mark the two places where releasing a lock *is* the optimization.

## 10. Improve It

**Read without the writers' lock.** `get` and `scan` take `&self`, and positioned reads (`read_exact_at`) don't move a file cursor, so readers could share an `RwLock`, or skip locking entirely with an index that supports concurrent readers. The profile says the engine mutex is the next bottleneck for read-heavy loads (exercise 1).

**Batch the network side too.** Each response is one `write` system call. When a client pipelines requests, sending several before reading any response (chapter 12's framing allows it), a connection can collect all the responses that are ready and send them with one write, the same idea as group commit applied to sockets.

**Bound the batch.** Under extreme load, a batch could grow to megabytes, and the leader's `write` with it. Real databases cap the batch size, and let the leader wait a few microseconds for more writers when the queue is almost empty (`commit_delay` in PostgreSQL).

**Use the right tool for the question:**

| Question | Tool |
|---|---|
| Is this function faster than that one? | a benchmark harness (`divan`, `criterion`), with `black_box` |
| What is this server bound by? | a load generator plus a sampling profiler (`perf`, `sample`, `samply`, Instruments) |
| Where does the memory go? | a counting `GlobalAlloc`, or a heap profiler (`dhat`, `heaptrack`, Instruments Allocations) |
| Is the hypothesis right? | a small experiment that tests only that hypothesis (`write_during_sync.rs`) |

**Keep the performance tests.** `load.rs`, `bench.sh` and the `divan` benches are code. Rerun them before and after every change that touches the write path, and keep the numbers in the commit message.

## 11. Exercises

1. Change `SharedEngine` to `Arc<RwLock<Store>>` so `GET`s can run in parallel. Measure 64-client `GET` throughput. Then profile again: what's the next bottleneck?
2. Add a batch-size limit (say, 1 MiB) to group commit. Which `Break It` property must you preserve when a writer finds the batch full?
3. Implement PostgreSQL's `commit_delay`: when the leader finds fewer than K writes queued, it sleeps for D µs before writing. Plot throughput and p50 latency at 4 and 64 clients for several values of D. When does waiting help?
4. Run `write_during_sync.rs` on a Linux machine with a real disk (not a VM), on ext4 and on XFS. How do the p99s compare with the VM's 3 ms? Run `group_inproc` with the first group commit design from section 9 there. Does it still plateau?
5. Replace Bitcask's `BTreeMap<Vec<u8>, Loc>` index with keys stored in an arena. Rerun chapter 19's `compare` benchmark. How much memory does it save? What does compaction need to do with the arena?
6. Write a `divan` benchmark for `Engine::get` on a warm page cache. How does it compare with the 180,000 requests per second the server achieves? Where does the rest of each request's time go?
7. Try PGO: build `layout` with `-Cprofile-generate`, run it, merge the profile with `llvm-profdata` (`rustup component add llvm-tools`), rebuild with `-Cprofile-use`. Does any row change by more than the run-to-run noise?

## 12. Checkpoint

You should now be able to answer:

- Name three ways a microbenchmark can measure the wrong thing, and what `black_box` does and doesn't fix.
- Why was `rkv` stuck at about 300 durable writes per second regardless of clients, and why does Little's law predict group commit's throughput?
- Why did the first group commit design barely help on macOS? How was the hypothesis tested in isolation?
- In group commit, which lock must be released before the `fsync`, and what breaks if a writer is acknowledged before waiting on its ticket?
- What did the profile of the no-sync server show, and why did running cheap requests inline speed it up?
- Why does a `BTreeMap<Vec<u8>, _>` use more memory than its keys? When does an arena pay off, and when doesn't it?
- Why did LTO shrink the binary but not speed up the server?

[Chapter 22](22-capstone-shipping-rkv.md) puts `rkv` together for real: observability with `tracing` and metrics (including the group commit's syncs per second), configuration, packaging, and a final round of load, crash and profile tests.
