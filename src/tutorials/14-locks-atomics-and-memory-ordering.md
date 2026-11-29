# 14. Locks, Atomics, and Memory Ordering

## 1. Why This Exists

Chapter 13 established the rule (shared mutation needs a type that synchronizes) and measured what it costs. This chapter opens those types up. A `Mutex` can still deadlock, and a panicking thread can leave its data half-updated. An `RwLock` sounds strictly better for read-heavy data and, as section 9 shows, can be eight times slower. And atomics come with an `Ordering` argument that most programmers copy from somewhere without knowing what it means, which is fine until the code runs on a CPU that reorders memory operations.

The goal isn't to make you write lock-free code often (you rarely should). It's to make you able to *read* it, choose the right primitive, and **test** concurrent code properly. Running it a million times proves almost nothing, as section 6 demonstrates. Instead we use `loom`, a tool that explores every interleaving of a small concurrent program.

## 2. Mental Model

**A mutex** turns a section of code into one that only one thread can be inside at a time. In Rust, the `Mutex<T>` *owns* the data, and `lock()` returns a `MutexGuard` that is the only way to reach it. The lock is released when the guard is dropped. You can't forget to lock and you can't forget to unlock. What you *can* still get wrong:

- **Deadlock**: two threads each holding a lock the other is waiting for.
- **Holding a lock too long**: across I/O, or across a call to code you don't control.
- **Poisoning**: if a thread panics while holding the guard, the data may be half-updated, so later `lock()` calls return an error that says so.

**An atomic** is a single value (a `bool`, an integer, a pointer) that hardware can read and modify indivisibly: `fetch_add`, `swap`, `compare_exchange`. No lock, no waiting. Atomics are what mutexes, channels, and `Arc` are built from.

**Memory ordering** is the subtle part. Modern CPUs and compilers reorder memory operations for speed: a store can become visible to other cores later than a store that came after it, and loads can be performed early. On one thread you never notice. Across threads, reordering means "I wrote the data, then set the flag" doesn't imply "if you see the flag, you'll see the data". Each atomic operation's `Ordering` says how much reordering around it is allowed:

| Ordering | Guarantees | Typical use |
|---|---|---|
| `Relaxed` | the operation itself is atomic; no ordering with anything else | counters, statistics |
| `Release` (on a store) | everything this thread wrote before is visible to whoever `Acquire`-loads this value | publishing data ("it's ready") |
| `Acquire` (on a load) | if this load sees a `Release` store, everything before that store is visible after this load | consuming published data |
| `AcqRel` | both, for read-modify-write operations | `compare_exchange` in locks |
| `SeqCst` | all `SeqCst` operations appear in one global order | when in doubt; rarely necessary |

The pair to learn is **Release/Acquire**. It is the "message passing" pattern, and it's how a mutex hands data from one thread to the next: unlocking is a `Release`, locking is an `Acquire`.

![Release / Acquire: publishing a slot to another thread](../diagrams/ch14-release-acquire.svg)

## 3. The Raw Interface

The CPU provides atomic instructions (`ldxr`/`stxr` or `cas` on ARM, `lock`-prefixed instructions on x86) and memory **fences** (barriers). The OS provides a way to *sleep* until a value changes, so a waiting thread doesn't burn CPU: `futex` on Linux, `os_unfair_lock` and `__ulock_wait` on macOS. `std::sync::Mutex` is a single atomic integer plus that sleep/wake mechanism.

In Rust:

```rust,ignore
let m = Mutex::new(value);       m.lock() -> LockResult<MutexGuard<T>>
let rw = RwLock::new(value);     rw.read() / rw.write()
let a = AtomicU64::new(0);       a.load(o), a.store(v, o), a.fetch_add(n, o),
                                 a.compare_exchange(current, new, success_o, failure_o)
std::sync::atomic::fence(o)      // order without an atomic variable
std::hint::spin_loop()           // tell the CPU we're busy-waiting
Condvar, Barrier, OnceLock, LazyLock   // higher-level building blocks
```

And for testing: the `loom` crate replaces `std`'s atomics, `UnsafeCell` and threads with versions that let it run a test under *every* possible interleaving and reordering allowed by the memory model.

## 4. Small Example

Two bank transfers in opposite directions, each locking the source account and then the destination:

```rust,ignore
{{#include ../../code/ch14-sync/src/bin/deadlock.rs:all}}
```

## 5. Build and Run

```console
$ cargo run -q --release -p ch14-sync --bin deadlock
ordered=false: 0 of 2 transfers finished after 1 s: DEADLOCK
ordered=true: both transfers done, total = 200
```

![Deadlock: each thread holds the lock the other needs](../diagrams/ch14-deadlock.svg)

Thread 1 locked alice and, 10 ms later, asked for bob. Thread 2 had locked bob and was asking for alice. Neither can proceed, ever. There's no error and no panic: both threads are asleep in the kernel, waiting for a wake-up that will never come. (The program detects it only because `main` waits with a timeout.)

The fixed version locks the two accounts in a **global order** (here, by memory address) regardless of transfer direction. Both threads then try to lock the same account first, one of them waits, and there's no cycle. Lock ordering is the standard cure: define an order over every lock in the program, and always acquire in that order.

## 6. What the Machine Did

### Locks sleep; atomics don't

When thread 2 called `bob.lock()` and found it held, it didn't spin. It made a system call asking the kernel to put it to sleep until the lock word changed. When the holder unlocks, it sees that someone is waiting and makes a system call to wake them. That's why chapter 13's contended mutex took about 100 ns per increment: much of it is handing the lock (and its cache line) between cores, and sometimes going through the kernel. Uncontended, a lock and unlock is two atomic operations: a few nanoseconds.

### Trying to see reordering

Message passing through two atomics: write the data, then publish a flag. Can a reader see the new flag but the old data?

```rust,ignore
{{#include ../../code/ch14-sync/src/bin/ordering.rs:all}}
```

```console
$ cargo run -q --release -p ch14-sync --bin ordering
Relaxed / Relaxed: flag seen with stale data 0 times in 50000000 rounds
Release / Acquire: flag seen with stale data 0 times in 50000000 rounds
```

The M5 is an ARM processor, and ARM's memory model allows exactly this reordering. Yet in 150 million rounds across three runs, the `Relaxed` version never showed it. That's the trap. The *language* says `Relaxed` here is wrong (nothing orders the data store before the flag store, as seen by another thread), and the compiler and CPU are allowed to exploit that. Whether they do depends on the chip, its microarchitecture, the compiler version, what else the program is doing, and the phase of the moon. A test that passes 150 million times proves nothing about the next CPU or the next build. **You can't test memory ordering by running code.** You need a tool that explores what's *permitted*, not just what happened.

### A lock-free queue, checked by `loom`

Here is a lock-free queue for exactly one producer thread and one consumer thread: the classic structure for handing work from one thread to another (an audio callback, a network thread feeding a parser) without locks:

```rust,ignore
{{#include ../../code/ch14-sync/src/lib.rs:queue}}
```

![Spsc<T, 8>: each index has exactly one writer](../diagrams/ch14-spsc.svg)

Each index has exactly one writer. The producer writes a slot, then publishes it with `tail.store(.., Release)`; the consumer loads `tail` with `Acquire` before reading the slot. In the other direction, the consumer frees a slot with `head.store(.., Release)` and the producer loads `head` with `Acquire` before reusing it. Each side reads its *own* index with `Relaxed`, since nobody else writes it.

An ordinary stress test (a million items through a 64-slot queue) passes. So does a stress test of a version with `Relaxed` everywhere. To tell them apart, run them under `loom`:

```rust,ignore
{{#include ../../code/ch14-sync/tests/loom.rs:loom}}
```

```console
$ RUSTFLAGS="--cfg loom" cargo test --release -p ch14-sync --test loom
running 2 tests
test relaxed_is_caught - should panic ... ok
test release_acquire_is_correct ... ok
```

With `LOOM_LOG=info`, `loom` reports that it checked the correct version in **6,096 iterations**: every distinct interleaving of the two threads and every reordering the memory model allows. For the `Relaxed` version it stops at the first violation:

```console
thread 'relaxed_is_caught' panicked at …/loom-0.7.3/src/rt/location.rs:115:9:
Causality violation: Concurrent write accesses to `UnsafeCell`.
```

`loom` found an execution where the consumer saw the new `tail` and read the slot while the producer's write to it wasn't yet ordered before the read: exactly the stale read that 150 million native rounds never showed.

## 7. What the Compiler Proved

**Proved by the compiler:**

- **Data behind a `Mutex` is only reachable while locked.** The guard is the only path to it, and it unlocks on drop, on every path out of the scope.
- **Atomics can't be torn.** No thread sees half of an `AtomicU64` update.
- **The `Spsc` is `Sync` only for `T: Send`**, because of the bound on our `unsafe impl`, so it can't smuggle an `Rc` between threads.

**Not proved: still your job.**

- **No deadlocks.** Lock ordering is a convention. The compiler doesn't see it.
- **That the `Ordering` arguments are right.** `Relaxed` compiles everywhere. Only reasoning, and `loom`, tell you whether it's enough.
- **That the `unsafe impl Sync` is true.** The single-producer/single-consumer rule is enforced here by documentation; a better API would hand out one `Producer` and one `Consumer` handle (exercise 5).
- **That lock-free is faster.** Measure it (section 9).

## 8. Observe

**Find a deadlock in a live process.** A deadlocked program uses no CPU. Attach a debugger (`lldb -p <pid>` then `bt all`, or `gdb -p <pid>` then `thread apply all bt`) and look for threads parked inside `lock` calls; the stack shows which lock each is waiting for and where it took the locks it holds. Naming threads (chapter 13) makes this much easier.

**Measure contention.** On Linux, `perf lock` and `perf c2c` (cache-to-cache transfers) show contended locks and cache lines. On macOS, Instruments' System Trace shows threads blocked on locks.

**Run `loom` in CI** for any crate containing atomics or `unsafe` concurrent code. Keep `loom` tests small (2–3 threads, a few operations): the number of interleavings grows exponentially.

## 9. Break It

### Panic while holding a lock

```rust
{{#include ../../code/ch14-sync/src/bin/poison.rs:all}}
```

```console
$ cargo run -q --release -p ch14-sync --bin poison
thread '<unnamed>' panicked at ch14-sync/src/bin/poison.rs:12:9:
crashed mid-transfer
worker panicked: true
lock is poisoned: the data may be inconsistent
contents: [50, 100] (total 150, should be 200)
```

The worker took 50 from the first account and panicked before adding it to the second. The guard was dropped during unwinding, so the lock was released, but `Mutex` marked itself **poisoned**: every later `lock()` returns `Err(PoisonError)`, because the data may violate its invariants. Here it does: 50 units have vanished. That's why `lock().unwrap()` is so common: it turns "another thread panicked mid-update" into a panic here too, instead of silently continuing with broken data. `into_inner()` lets you take the data anyway when you know how to repair it. (`rkv`'s server does this deliberately; see the comment in `handle`.)

### Reach for `RwLock`

A read-mostly map seems like the textbook case for `RwLock`: many readers can hold it at once.

```rust,ignore
{{#include ../../code/ch14-sync/src/bin/rw.rs:all}}
```

```console
$ cargo run -q --release -p ch14-sync --bin rw
Mutex      62.9 ms  (checksum 1598400000)
RwLock    394.2 ms  (checksum 1598400000)
Mutex      45.4 ms  (checksum 1598400000)
RwLock    389.7 ms  (checksum 1598400000)
```

`RwLock` was about **8 times slower**. Every `read()` must atomically increment a shared reader count and every guard drop must decrement it, so eight threads doing 1.6 million tiny reads fight over that counter's cache line exactly as chapter 13's atomic counter did, plus the extra bookkeeping a reader-writer lock needs. The critical section (one hash lookup) is so short that letting readers overlap gains nothing. `RwLock` pays off when read sections are long (scanning, serializing) and writers are rare. For short sections, a `Mutex`, sharding the data across several locks, or no sharing at all usually wins. Measure on your own workload.

### Order your atomics wrong

Change `Spsc::new` to use `Relaxed` (as `new_buggy` does) and run the native stress test: it still passes. Run the `loom` test: it fails. Then change only the consumer's `tail` load back to `Acquire`, leaving the producer's store `Relaxed`. Does `loom` accept it? Why not? Release and Acquire only work as a pair.

## 10. Improve It

**Prefer the highest-level tool that fits.** In rough order: don't share (chapter 13); message passing (channels); `Mutex`; `RwLock` (measured!); atomics for counters and flags; hand-written lock-free structures only when measurements demand it, and only with `loom`. For common lock-free needs, use a crate (`crossbeam`'s channels and queues, `arc-swap`, `dashmap`) whose authors have already done the `loom` work.

**Keep critical sections short and I/O-free.** Compute outside the lock, lock, update, unlock. `rkv`'s blocking server computes the response under the engine lock but writes to the network only after releasing it.

**Fix a lock order, write it down, and follow it.** For a few locks, a comment ("always lock `engine` before `stats`") is enough. For data structures with many locks (per-account, per-shard), order by a stable key such as an ID or address, as the fixed transfer does.

**Treat poisoning as a signal.** `unwrap()` on `lock()` is a reasonable default: it propagates the original panic. Use `into_inner()` only when you can reason that the data is still consistent, or can repair it.

**Use `Relaxed` only for values that aren't used to publish other data**: counters, statistics, "should I stop?" flags polled in a loop (chapter 8's shutdown flag). When one thread's atomic store means "some other memory is now ready", use `Release` on the store and `Acquire` on the load. When unsure, `SeqCst` is never *less* correct, just sometimes slower.

**Test concurrent code with `loom`**, abstracting the atomics behind a small `sync` module as `ch14-sync/src/lib.rs` does, so the same code compiles against `std` normally and against `loom` under `--cfg loom`.

## 11. Exercises

1. Add a third account and a third thread that transfers from carol to alice. Does the address-ordered version still avoid deadlock? Write the lock-ordering rule as a function `lock_two(a, b)` that returns both guards.
2. Replace the deadlock detector's timeout with `try_lock` in a retry loop with backoff. What new problem does that introduce (look up "livelock")?
3. Build a spinlock from an `AtomicBool` with `compare_exchange(false, true, Acquire, Relaxed)` to lock and `store(false, Release)` to unlock. Benchmark it against `Mutex` with chapter 13's counter. Then change `Acquire`/`Release` to `Relaxed` and check it with `loom`.
4. Rerun `rw` with each read doing more work: serialize the whole map to a `String` under the lock. At what amount of work does `RwLock` start winning?
5. Give `Spsc` a safe split API: `fn split(&mut self) -> (Producer<'_, T, N>, Consumer<'_, T, N>)`, where only `Producer` has `push` and only `Consumer` has `pop`, and neither is `Clone`. Why does taking `&mut self` guarantee a single producer and consumer?
6. Run the `loom` test with three items through a queue of capacity 1. How many iterations does `loom` need now? What happens to the count when you add a fourth item?
7. Read the source of `std::sync::OnceLock::get_or_init` (or `LazyLock`). Which orderings does it use, and why?

## 12. Checkpoint

You should now be able to answer:

- What does a `MutexGuard` guarantee, and what can a `Mutex` still not protect you from?
- What is a deadlock, why did the two transfers deadlock, and how does a global lock order fix it?
- What does lock poisoning tell you, and when is `into_inner()` the right response?
- What do `Relaxed`, `Release`, and `Acquire` each guarantee? Why must Release and Acquire be paired?
- Why did 150 million runs of the `Relaxed` message-passing test show no problem, and why is that not evidence it's correct?
- How does `loom` test concurrent code, and what did it report for the `Relaxed` queue?
- Why was `RwLock` slower than `Mutex` for the read-mostly map?

Next, [chapter 15](15-event-driven-io-from-scratch.md) leaves threads behind for a different model of concurrency: one thread, many sockets, and an event loop built on `kqueue`/`epoll`.
