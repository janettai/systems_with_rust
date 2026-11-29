# 20. Testing Systems Code

## 1. Why This Exists

By the end of Part VI, `rkv` had 22 passing tests. They included model-based tests against a `BTreeMap`, torn-tail tests, a bit-flip test, and an end-to-end test that kills the server with `kill -9` five times and checks every acknowledged write. That's more testing than most production code gets.

This chapter finds four more bugs in that code anyway:

- **Three crashes.** A damaged segment file could crash the sorted engine three different ways, and a fuzzer found each one in under ten seconds.
- **Silent data loss.** One flipped bit near the start of the Bitcask log made recovery quietly throw away every acknowledged write after it.

Then it builds a simulator that tests what chapter 18 admitted it couldn't test, losing power, at about 100,000 power cuts per second.

The existing tests weren't careless. They checked the cases their author thought of. Systems code fails in the cases nobody thought of:

- a length field that is almost, but not quite, valid
- a crash between two particular writes
- a second crash during recovery from the first

There are too many such cases to list, so the only way to cover them is to generate them. This chapter is about generating cases, and about deciding automatically whether each one passed.

## 2. Mental Model

Every test answers two questions:

- **Where do the cases come from?** You can write them yourself, generate them from a description, mutate them toward unexplored code, or enumerate them exhaustively.
- **How do you know the answer is right?** This part is called the *oracle*. It can be a known answer, a property that must always hold, a simpler model of the same behaviour, "it didn't crash", or a history of what was promised.

The techniques in this chapter are different combinations of those two answers:

![Six kinds of test: what each explores, and what decides pass or fail](../diagrams/ch20-spectrum.svg)

Moving right along the diagram, each technique explores more of the program's possible states with less human effort per bug, but needs more setup:

- **Property tests** need a generator and a property.
- **Model-based tests** need a model.
- **Fuzzing** needs a build that records which code each input reached.
- **Fault injection** needs a way to break things on purpose.
- **Simulation** needs every source of nondeterminism (I/O, time, randomness) behind an interface you control.

The rule that ties all of these together is **determinism**. A failure you can't reproduce is only a rumour. Every generated case must be replayable:

- proptest prints a seed and the shrunk input
- the fuzzer saves the exact bytes
- the simulator takes a seed and replays the same history, step for step

## 3. The Raw Interface

| Tool | What you write | How you run it |
|---|---|---|
| `#[test]` | a function that panics on failure | `cargo test` |
| `proptest!` (crate `proptest`) | a generator (`Strategy`) and a property | `cargo test`; failures are shrunk and saved to `proptest-regressions/` |
| `fuzz_target!` (crate `libfuzzer-sys`) | a function from `&[u8]` that panics on a bug | `cargo +nightly fuzz run <target>` (install with `cargo install cargo-fuzz`) |
| a fault injector | code that damages files, or kills processes, at every point | a normal binary or test |
| a simulator | a trait at the I/O boundary, plus a fake implementation driven by a seeded RNG | a normal binary or test |

Fuzzing is the one technique that needs the nightly toolchain, because it relies on sanitizer flags that stable Rust doesn't accept. The fuzz targets live in their own crate, `code/rkv/fuzz`. It's excluded from the book's workspace so the stable build never sees it. Everything else runs on stable, in plain `cargo test`.

The simulator's interface is one trait:

```rust,ignore
{{#include ../../code/ch20-testing/src/lib.rs:disk}}
```

A store written against `D: Disk` doesn't know whether it's writing to a file or to a simulation. The generic is resolved at compile time, so production code pays nothing for the seam.

## 4. Small Example

Chapter 12 already used property tests on the wire protocol:

```rust,ignore
{{#include ../../code/rkv/src/protocol.rs:proptests}}
```

`request_roundtrip` generates *valid* requests from a description of their structure and checks a property that must hold for all of them. `decode_never_panics` throws random bytes at the decoder.

That second test is weaker than it looks. Random bytes almost always fail on the first byte, the tag, which has only four valid values. The test rarely gets deeper into the decoder than that.

A fuzz target states the same idea more strongly:

```rust,ignore
{{#include ../../code/rkv/fuzz/fuzz_targets/request.rs:target}}
```

The property is stronger than "doesn't panic". **Any bytes the decoder accepts must re-encode to exactly the same bytes.** If two different byte strings decoded to the same request, one of them would fail this check. So would a decoder that accepted trailing garbage, or one that read a length field one way and wrote it another.

The inputs also come from somewhere better: the fuzzer keeps the inputs that reached new code and mutates them further.

## 5. Build and Run

```console
$ cargo install cargo-fuzz
$ cd code/rkv
$ cargo +nightly fuzz run request -- -max_total_time=30
#464495  REDUCE cov: 354 ft: 535 corp: 99/3435b exec/s: 92899 ...
Done 2857507 runs in 31 second(s)
```

In 30 seconds the fuzzer ran 2.86 million inputs, about 92,000 per second. It kept 99 of them in its *corpus*, because each one reached code (354 branch edges in all) or produced behaviour that no earlier input had. None failed. The protocol decoder from chapter 12 really is total and canonical, at least as far as 2.86 million directed attempts can show.

Next, the sorted engine's segment files. Those files are untrusted input too: disks rot, and files get copied, truncated and restored from old backups. Whatever a segment file contains, opening it and reading from it must return data or an error, never crash:

```rust,ignore
{{#include ../../code/rkv/fuzz/fuzz_targets/sorted_segment.rs:target}}
```

```console
$ cargo +nightly fuzz run sorted_segment
==74159== ERROR: libFuzzer: out-of-memory (malloc(121353797632))
    ...
    #8 alloc::raw_vec::RawVecInner::with_capacity_in
    #9 rkv::sorted::Segment::open
Test unit written to fuzz/artifacts/sorted_segment/oom-95a30d12...
```

It failed in about a second. The failing input is 42 bytes long, and it ends in a footer that is valid except for one field:

```text
... 00 00 00 00 00 00 00 00   e2 0a 00 00   52 4b 56 53
    index_offset = 0          count = 3,792,306,176   "RKVS"
```

`Segment::open` passed that count straight to `Vec::with_capacity`. That's 3.8 billion index entries at 32 bytes each, a 121 GB allocation request, driven by four bytes read from a file. It's chapter 12's lesson again (never let a length field size an allocation by itself), in code written seven chapters later.

The fix bounds the capacity by the bytes actually present: `count.min(raw.len() / 12)`, because every index entry takes at least 12 bytes. With that in place, the fuzzer ran again and found a second bug, then a third:

| # | Input | Crash | Fix |
|---|---|---|---|
| 1 | footer `count` of 3.8 billion | 121 GB allocation | cap the capacity by the bytes present |
| 2 | `data_end` pointing into the footer | `len - FOOTER - data_end` underflows | require `data_end <= len - FOOTER` |
| 3 | index offsets that go backwards | `end - start` underflows in `block_from` | check index order and bounds on open |

To measure how hard these were to find, I restored each bug and fuzzed from an *empty* corpus three times. Every run found it in 0.8 to 8 seconds. With all three fixed, a five-minute run of 2.75 million inputs found nothing more.

Each failing input then became a unit test, `fuzz_regressions` in `sorted.rs`, so the bugs can't come back even on machines that never run the fuzzer. A fuzzer finds bugs; a regression test keeps them fixed.

## 6. What the Machine Did

A crash in a second, from a 1-in-4-billion magic number: random bytes would match `RKVS` once in 4.3 billion tries. The fuzzer did better because `cargo fuzz` compiles the target with these flags:

```text
-Cpasses=sancov-module
-Cllvm-args=-sanitizer-coverage-level=4
-Cllvm-args=-sanitizer-coverage-inline-8bit-counters
-Cllvm-args=-sanitizer-coverage-trace-compares
-Zsanitizer=address
-Cdebug-assertions  --cfg fuzzing
```

![Coverage-guided fuzzing: keep the inputs that reach new code](../diagrams/ch20-fuzz.svg)

Each flag gives the fuzzer one piece of information:

- **Edge counters.** The compiler inserts a counter increment on every edge of the control-flow graph. After each input, libFuzzer checks which counters changed. An input that reaches a new edge, or runs an old edge a new number of times, joins the corpus. This is what turns random search into a guided one: the fuzzer gets past a check once, and it keeps building on that input.
- **Compare tracing.** Every comparison instruction reports both of its operands. When `Segment::open` compared the last four bytes of the file with `0x524B5653`, the fuzzer saw that value and added `RKVS` to its dictionary of words to splice into inputs. A magic number, a length check or an expected tag becomes a hint instead of a wall.
- **AddressSanitizer.** Every memory access is checked against shadow memory. The safe Rust in `rkv` didn't need it, but any `unsafe` code or C library behind FFI (chapter 10) would.
- **Debug assertions and overflow checks** are on even though the build is optimized. That's why bugs 2 and 3 panicked instead of silently wrapping around.
- **An allocation limit.** libFuzzer treats any single allocation over 2 GB as a bug (`-malloc_limit_mb`).

The target runs **in-process**: one process calls the target function millions of times, with no `fork` or `exec` per input. That's why the decoder ran at 92,000 inputs per second.

The other targets show what happens when a target touches the file system:

| Target | Per input | Inputs per second |
|---|---|---|
| `request` | pure function over `&[u8]` | 92,000 |
| `sorted_segment` | write files, open the engine | 9,100 |
| `bitcask_log` | same, but `Engine::open` syncs the directory (3 ms) | 228 |

The lesson is a design rule: **keep parsers pure.** A function from `&[u8]` to `Result` can be fuzzed 400 times faster than the same logic buried behind `File::open`.

## 7. What the Compiler Proved

**None of the four bugs was memory corruption.** Bug 3 in C would have been an out-of-bounds read driven by attacker-controlled offsets, the same shape as Heartbleed. In safe Rust, the worst outcomes were a panic or a failed allocation. Bounds checks and `Result` turned exploitable bugs into crashes.

**The compiler doesn't prove the absence of panics.** A panic in the server is still an outage, and a crash on open is still a database you can't start. Indexing, arithmetic and allocation are all fallible, and the type system lets you write them without saying so. Fuzzing searches for exactly those spots.

**Overflow checks depend on the build profile.** `cargo test` and `cargo fuzz` turn them on. The default release profile turns them off, so in production, bug 2's `len - FOOTER - data_end` would *wrap around* to a value near 2⁶⁴ instead of panicking. The next line, `vec![0u8; huge]`, would then fail inside the allocator.

Code that does arithmetic on untrusted numbers should say what it means:

- `checked_sub` and similar functions return `None` instead of a wrong value.
- A validation step can reject the input before any arithmetic happens.

**An allocation can succeed and still be wrong.** With bug 1 restored, the regression test did *not* fail on that input. On macOS, memory is reserved lazily, so a 121 GB `Vec::with_capacity` returned successfully, and the loop then failed harmlessly on a truncated index. Only libFuzzer's allocation limit made the bug visible. Linux's default overcommit heuristic refuses an allocation this far beyond RAM plus swap, and a container's memory limit can do the same, so there the same input kills the process. Tests that run under one environment's forgiving defaults can hide bugs that another environment exposes.

**Generics make the simulation seam free.** `Store<FileDisk>` and `Store<SimDisk>` are compiled separately (monomorphized), so production code has no virtual calls and no test hooks. Nothing in the production code path even knows the simulator exists.

What the compiler can't prove at all is a property of the world: *after a power cut, every acknowledged write is still there.* That depends on what the disk does, so it has to be tested, and the next two sections do that.

## 8. Observe

### Fault injection: damage the real engine at every point

Chapter 18 tested torn tails by cutting a few bytes off the last record. A fault injector does it exhaustively. It writes a known history (30 writes, with overwrites and deletes), remembers the log length and the expected state after every write, then damages a copy of the log in every possible way and reopens it:

```rust,ignore
{{#include ../../code/ch20-testing/src/bin/crash_points.rs:history}}
```

**Truncation.** A crash can cut the log at any byte, so the injector tries every cut. It also checks that the database is still writable after recovery, by writing after recovery and recovering again:

```rust,ignore
{{#include ../../code/ch20-testing/src/bin/crash_points.rs:truncate}}
```

**Bit flips.** A bad sector or a bad cable can flip any bit. A damaged log may be refused, but the engine must never serve wrong data, and it must never quietly drop writes it acknowledged:

```rust,ignore
{{#include ../../code/ch20-testing/src/bin/crash_points.rs:flip}}
```

The first run, against the engine as chapter 19 left it:

```console
$ cargo run --release -p ch20-testing --bin crash_points
log: 634 bytes, 30 records
truncation: 635 cut points, 0 wrong
bit flips: 5072 total
  refused to open:          0
  served wrong data:        0
  opened, lost last write:  184
  opened, lost 2+ writes:   4888
  worst silent loss:        30 writes
```

Every truncation recovered correctly, and the CRCs meant no flip ever produced wrong data. But **not one damaged log was refused.** A flip anywhere in the newest segment made recovery treat that record as a torn tail, so it truncated the file there and opened happily. Flip one bit in the first record, and 29 acknowledged writes after it disappear, with nothing in the logs.

Chapter 18's rule had a gap. A torn write can only damage the *end* of the log, because appends are sequential, and with sync on, each append completes before the next one starts. So if an intact record follows the damage, the damage wasn't caused by a crash:

```rust,ignore
{{#include ../../code/rkv/src/engine.rs:intact_after}}
```

`replay_segment` now calls this before truncating, and refuses to open if it finds an intact record. After the fix:

```console
bit flips: 5072 total
  refused to open:          4888
  served wrong data:        0
  opened, lost last write:  184
  opened, lost 2+ writes:   0
  worst silent loss:        1 writes
```

The 184 remaining cases are flips inside the *last* record. Without more redundancy, they look exactly like a torn write: a bad record with nothing after it. A test, `bit_flip_mid_active_segment_is_an_error_not_a_torn_tail`, now guards the fix. The whole run, 5,707 damaged logs, takes about 9 seconds.

The fix has a cost worth stating. With `sync: false`, a power cut can leave a hole of unwritten data with later data after it. The engine now refuses to open such a log instead of silently discarding the data after the hole. That's the right default for a database that promises durability, but it means an operator has to decide what to do with such a log.

### Simulation: losing power 100,000 times a second

Chapter 18 couldn't test power loss: `kill -9` leaves the page cache intact, so even a store that never calls `fsync` passes. Testing power loss for real means pulling a plug, millions of times. A simulator does it in software instead. It models the difference between what the process wrote and what the platter holds, and it can cut the power during any operation:

![SimDisk: a page cache, a platter, and a power switch](../diagrams/ch20-simdisk.svg)

```rust,ignore
{{#include ../../code/ch20-testing/src/lib.rs:simdisk}}
```

The system under test is a small write-ahead-logged store, written against `Disk`. It uses the same design as `rkv`'s engines, small enough to read in one sitting:

```rust,ignore
{{#include ../../code/ch20-testing/src/lib.rs:store}}
```

The simulator drives it with a seeded random workload. When an operation fails because of a power cut, the simulator turns the power back on, recovers (which can also lose power), and checks every key against a model of *what was promised*.

The write that was in flight during the crash is allowed either outcome. Its caller never got an answer, so the write may or may not have landed. Every write acknowledged before it must be there:

```rust,ignore
{{#include ../../code/ch20-testing/src/lib.rs:simulate}}
```

```console
$ cargo run --release -p ch20-testing --bin sim
10000 seeds ok: 2000000 operations, 83299 power cuts in 0.85 s
(97726 power cuts per second)
```

That's 83,299 power failures in under a second, a number no physical test rig could reach. Each one landed at a random point and kept a random amount of unsynced data, sometimes ending in a torn sector of garbage. Because the simulation has no threads, no clock and no real I/O, **seed 4,711 means the same history on every machine, forever.**

A 1,000-seed version runs in `cargo test` in 0.7 seconds (`tests/sim.rs`).

## 9. Break It

### Acknowledge before durable

In `Store::log`, replace `self.disk.sync()` with `Ok(())`. The store now answers "ok" as soon as the write reaches the page cache:

```console
$ cargo run --release -p ch20-testing --bin sim
FAILED after 0 good seeds: seed 0 step 19: key a is None, but Some("v16") was acknowledged
replay with: --seed 0 --trace
```

It fails on the first seed, and with `--keep-going`, 9,798 of 10,000 seeds fail. Chapter 18's `kill -9` test passes this exact bug every time, because killing the process doesn't empty the page cache. Only something that models the page cache going away, a simulator or a real power cut, can tell "written" from "durable".

### Don't cut off the torn tail

Restore the sync, and delete the `self.disk.truncate(good as u64)?` line in `recover`. Recovery still *reads* correctly: it stops at the first bad record. What changes is where later writes go. Replay the failure:

```console
$ cargo run --release -p ch20-testing --bin sim -- --seed 0 --steps 40 --trace
   ...
   7 b = v7         ok
   8 f = v8         ok
   9 e = <delete>   CRASH
     (power cycled, recovered)
  10 h = v10        CRASH
     (power cycled, recovered)
  11 c = v11        ok
   ...
  36 a = <delete>   ok
  37 b = <delete>   CRASH
     (power cycled, recovered)
FAILED: seed 0 step 37: key b is Some("v7"), but None was acknowledged
```

![The double-crash bug: a torn tail left in place swallows later writes](../diagrams/ch20-double-crash.svg)

Here's what happened:

1. The power cut during write 10 left a torn record at the end of the log.
2. Recovery stopped at the torn record, as it should, and the state it rebuilt was correct. But it left the garbage in the file.
3. Writes 11 to 36 were appended *after* the garbage. Each was synced and acknowledged.
4. At the next crash, recovery stopped at the garbage, and all 26 of those acknowledged writes vanished. Key `b` went back to `v7`, a value that had been overwritten at step 12 and deleted at step 25.

The bug needs two crashes, the first of them during a write. Unit tests and chapter 18's torn-tail test both reopen once and check, so they pass. In the simulator, 9,948 of 10,000 seeds catch it. With only 20 operations per seed, 1,508 still do.

### Trust the footer again

Revert the three `Segment::open` fixes from section 5 and run `cargo test -p rkv`. `fuzz_regressions` fails at once with `attempt to subtract with overflow`. The fuzzer is no longer needed to catch these three bugs: a few dozen bytes of saved input, checked into the repository, do it in every build.

## 10. Improve It

**Run each tool at the right frequency.**

| Tier | What runs | How long |
|---|---|---|
| every `cargo test` | unit, property and model tests; 1,000 simulator seeds; fuzz regressions | seconds |
| every merge | a few minutes per fuzz target, starting from the saved corpus; 100,000 simulator seeds | minutes |
| nightly | hours of fuzzing; millions of simulator seeds starting from a random offset | hours |

Check the fuzz corpus into the repository. It's the fuzzer's memory, and starting from it, a short run picks up where the last one stopped.

**Vary the faults per seed (swarm testing).** A single fault rate of 2% tests one kind of history. Choosing the fault rate, the key space and the mix of operations per seed explores different kinds of history: long runs without a crash, crash storms, one hot key.

**Make the simulated disk nastier.** `SimDisk` keeps a *prefix* of unsynced writes. Real disks can also persist later writes before earlier ones, return success from `fsync` without flushing, write a block to the wrong place, or return errors on read. Each is a few lines in `power_cycle` or `read_all`, and each one tests a promise the store makes.

**Design for simulation from the start.** `rkv`'s engines call `std::fs` directly, so they can only be tested with real files: by the fault injector, and by `kill -9`. The `Store` here can be simulated because its only I/O is the `Disk` trait.

Systems built around deterministic simulation, such as FoundationDB and TigerBeetle, put *all* nondeterminism behind interfaces like that one: disk, network, clock, randomness, and thread scheduling. Then a whole cluster runs in one thread, from one seed. Chapter 14's loom tests are the same idea applied to thread interleavings. Moving an existing engine onto such a seam is real work (see exercise 2), which is why it's worth doing before the code grows.

**Test the oracle.** A simulator that never fails proves nothing until you've seen it fail. Every Break It in this chapter is a check that the test can catch the bug it exists for. Do the same for your own tests: break the code on purpose, and watch the test fail.

## 11. Exercises

1. The sorted engine's WAL replay (`SortedEngine::open`) has the same flaw that section 8 found in Bitcask: any bad record is treated as a torn tail. Point `crash_points` at `wal.log` and confirm it, then fix it the same way.
2. Make `rkv::engine` generic over a storage trait (a directory of append-only files), implement it for the real file system and for a simulated one, and run the simulator's checker against Bitcask, including compaction.
3. Add write reordering to `SimDisk::power_cycle`: split unsynced data into 512-byte sectors and keep a random *subset* of them, not a prefix. Does `Store` still pass? Should it? What would `Store` need to stay correct?
4. Add a "lying `fsync`" mode where `sync` returns `Ok` but does nothing, with probability 1%. Which check fails first? What does this tell you about trusting hardware?
5. Write a fuzz target for `rkv::protocol::parse_frame` that splits the input at fuzzer-chosen points and feeds it in chunks, checking that the frames produced don't depend on how the input was split.
6. Write a proptest strategy that generates a *structurally valid* segment file (sorted records, correct CRCs, a correct footer), then mutates one field. Compare how quickly it finds bug 3 with how quickly the fuzzer did.
7. Measure the simulator's fault-finding rate as a function of `steps` and `fault_rate` for the two bugs in section 9. Where's the sweet spot?

## 12. Checkpoint

You should now be able to answer:

- What two questions does every test answer? Name an oracle that isn't a known answer.
- Why does coverage guidance find a 4-byte magic number almost at once, when random inputs essentially never would?
- What did each of the three segment-file bugs have in common, and what rule prevents that whole class?
- Why was none of them memory corruption, and why are they still serious? Why might bug 2 behave differently in a release build?
- Why can't a torn write damage the middle of a log, and how did recovery use that fact after the fix?
- Why does `kill -9` miss an acknowledge-before-sync bug that a power-loss simulator catches at once?
- What does a deterministic simulator need from the code it tests, and what does it give you in return?

[Chapter 21](21-performance-and-allocators.md) turns from "is it correct?" to "is it fast?": measuring `rkv` honestly, finding where the time goes, and making the slow parts faster without breaking anything this chapter checks.
