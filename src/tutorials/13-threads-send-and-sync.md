# 13. Threads, `Send`, and `Sync`

## 1. Why This Exists

Chapter 11's server already used threads: one per connection, each blocked in its own `read`. This chapter is about what that took for granted. A thread runs concurrently with every other thread in the process, in the same address space, so any memory one thread can reach, another can reach too. When two threads touch the same memory at the same time and at least one is writing, the result is a **data race**: in C or C++, undefined behavior, and in practice corrupted data that shows up rarely and can't be reproduced on demand.

Rust's claim is that safe code can't have data races at all, and it backs the claim with two traits checked at compile time: **`Send`** and **`Sync`**. This chapter measures what threads buy you on this machine, shows the compiler rejecting the classic mistakes, builds a real data race with `unsafe` to see what the traits prevent, and compares the ways to share state: locks, atomics, messages, and not sharing at all.

## 2. Mental Model

An OS **thread** is an independent sequence of execution with its own stack and registers, scheduled by the kernel onto a CPU core. Threads in one process share everything else: the heap, statics, open file descriptors. Two threads running "at the same time" really are simultaneous on a multicore machine, and the kernel can pause any thread between any two instructions.

That makes even `count += 1` dangerous. It's three steps (load, add, store), and two threads can interleave them:

![How `count += 1` loses updates when two threads race](../diagrams/ch13-lost-update.svg)

Rust prevents this with ownership extended across threads:

- A type is **`Send`** if it's safe to *move* a value of it to another thread.
- A type is **`Sync`** if it's safe to *share* it, that is, to let several threads hold `&T` at once. (Precisely: `T` is `Sync` when `&T` is `Send`.)

![Send: can be moved to another thread. Sync: can be shared between threads.](../diagrams/ch13-send-sync.svg)

Most types are both. The exceptions are the types whose correctness depends on not being shared: `Rc` updates its reference count without atomic instructions, so two threads cloning it at once could corrupt the count. `Cell` and `RefCell` allow mutation through a shared reference with no locking at all. The compiler computes `Send` and `Sync` automatically from a type's fields, and `thread::spawn` requires its closure to be `Send` (and `'static`), so a closure that captures something unsafe to share simply doesn't compile.

Combine that with chapter 4's rule (many readers or one writer) and data races become impossible in safe code: to mutate shared data from several threads, you need a type that makes the mutation safe, like `Mutex` or an atomic, and those types are `Sync` precisely because they synchronize.

## 3. The Raw Interface

The kernel interface is POSIX threads:

```c
int pthread_create(pthread_t *t, const pthread_attr_t *attr, void *(*start)(void *), void *arg);
int pthread_join(pthread_t t, void **result);
int pthread_mutex_lock(pthread_mutex_t *m);   // and _unlock
```

`std::thread` wraps them:

```rust,ignore
thread::spawn(f) -> JoinHandle<T>            // F: FnOnce() -> T + Send + 'static
handle.join() -> Result<T, Box<dyn Any>>     // wait; Err if the thread panicked
thread::scope(|s| { s.spawn(|| ...); })      // threads that may borrow; all joined at scope end
thread::available_parallelism()              // how many threads can run at once
thread::Builder::new().name(..).stack_size(..).spawn(f)
```

Sharing tools, from coarse to fine:

```rust,ignore
Arc<T>                         // shared ownership across threads (atomic reference count)
Mutex<T>, RwLock<T>            // exclusive / reader-writer locking around a value (chapter 14)
AtomicU64, AtomicBool, ...     // lock-free single values (chapter 14)
mpsc::channel(), sync_channel(n)  // send values from thread to thread
```

## 4. Small Example

Split a sum over threads that **borrow** a slice of the caller's data:

```rust,ignore
{{#include ../../code/ch13-threads/src/bin/scoped_sum.rs:sum}}
```

`thread::spawn` can't do this: its closure must be `'static`, because the spawned thread might outlive the function that started it, so it can't borrow `data`. `thread::scope` guarantees that every thread spawned inside it is joined before `scope` returns, so the compiler can allow plain borrows:

![thread::scope: borrow the caller's data, joined before the scope ends](../diagrams/ch13-scope.svg)

## 5. Build and Run

```console
$ cargo run -q --release -p ch13-threads --bin scoped_sum
cores reported: 10, items: 200000000
  1 threads:   71.4 ms  speedup  1.0x  (sum 399999999)
  2 threads:   36.0 ms  speedup  2.0x  (sum 399999999)
  4 threads:   19.5 ms  speedup  3.7x  (sum 399999999)
  8 threads:   16.4 ms  speedup  4.4x  (sum 399999999)
 10 threads:   15.2 ms  speedup  4.7x  (sum 399999999)
 20 threads:   14.9 ms  speedup  4.8x  (sum 399999999)
```

(Best of 5 runs each, after a warm-up run. The first unwarmed version of this benchmark gave single-thread times anywhere from 102 to 253 ms, a reminder of chapter 7's advice to benchmark carefully.)

Two threads are twice as fast, four are 3.7 times as fast, and then the curve flattens. This M5 has 4 performance cores and 6 slower efficiency cores, so threads 5–10 add less. And at 15 ms the program is reading 1.6 GB at over 100 GB/s, close to what the memory system can deliver: the cores are waiting on memory, not computing. Twenty threads are no faster than ten; beyond the number of cores, extra threads only add scheduling overhead.

## 6. What the Machine Did

`thread::scope` called `pthread_create` once per chunk. Each new thread got its own stack (2 MiB of address space, chapter 11), started running the closure on some core, summed its slice, and returned a `u64`. `join` waited for each thread to finish and collected its result. The main thread was blocked in `join` most of the time; the kernel ran the workers on separate cores simultaneously.

The workers shared `data`, but only for reading: each got a `&[u64]`, and `&[u64]` is `Send` because `u64` is `Sync`. No locks were needed, because no thread wrote to shared memory. Each thread's running total lived in a register or on its own stack. **Splitting the data so each thread works on its own part** is the simplest and fastest concurrency pattern there is, and you should reach for it first.

## 7. What the Compiler Proved

Three mistakes, three compile errors. A thread mutating a local variable it borrowed:

```rust,compile_fail
use std::thread;
fn main() {
    let mut count = 0;
    let h = thread::spawn(|| {
        count += 1;
    });
    h.join().unwrap();
    println!("{count}");
}
```

```console
error[E0373]: closure may outlive the current function, but it borrows `count`, which is owned by the current function
 --> e1.rs:4:27
  |
4 |     let h = thread::spawn(|| {
  |                           ^^ may outlive borrowed value `count`
5 |         count += 1;
  |         ----- `count` is borrowed here
```

An `Rc` sent to another thread:

```rust,compile_fail
use std::rc::Rc;
use std::thread;
fn main() {
    let shared = Rc::new(vec![1, 2, 3]);
    let s2 = Rc::clone(&shared);
    thread::spawn(move || println!("{}", s2.len())).join().unwrap();
}
```

```console
error[E0277]: `Rc<Vec<i32>>` cannot be sent between threads safely
  = help: within `{closure@e2.rs:6:19}`, the trait `Send` is not implemented for `Rc<Vec<i32>>`
```

And a `RefCell` shared through an `Arc`:

```rust,compile_fail
use std::cell::RefCell;
use std::sync::Arc;
use std::thread;
fn main() {
    let shared = Arc::new(RefCell::new(0));
    let s2 = Arc::clone(&shared);
    thread::spawn(move || *s2.borrow_mut() += 1).join().unwrap();
}
```

```console
error[E0277]: `RefCell<i32>` cannot be shared between threads safely
  = help: the trait `Sync` is not implemented for `RefCell<i32>`
  = note: if you want to do aliasing and mutation between multiple threads, use `std::sync::RwLock` instead
  = note: required for `Arc<RefCell<i32>>` to implement `Send`
```

The last error shows how the traits compose: `Arc<T>` is `Send` only if `T` is `Sync`, because sending an `Arc` to another thread means two threads can reach the same `T`. `RefCell` isn't `Sync`, so `Arc<RefCell<_>>` isn't `Send`, so the closure isn't `Send`, so `spawn` refuses it. The error even suggests the thread-safe equivalent.

**Proved by the compiler:**

- **No data races in safe code.** Shared data is either immutable, or behind a type (lock, atomic) that makes mutation safe.
- **No borrowed data outlives its owner across threads.** `spawn` requires `'static`; `scope` joins before returning.
- **Thread-unsafe types stay on one thread.** `Rc`, `Cell`, `RefCell` and raw pointers can't cross by accident.

**Not proved: still your job.**

- **Deadlocks.** Two threads each waiting for a lock the other holds compiles fine (chapter 14).
- **Race conditions above the level of memory.** "Check the balance, then withdraw" with two separate lock acquisitions is free of data races and still wrong.
- **Performance.** A `Mutex` around a hot counter is correct and, as section 9 shows, two orders of magnitude slower than not sharing.
- **That `unsafe impl Send/Sync` is true.** Both traits are `unsafe` to implement by hand, for good reason (section 9).

## 8. Observe

**See threads in a running process.** `ps -M -p <pid>` (macOS) or `ps -T -p <pid>` (Linux), and `top` (press `H` on Linux for per-thread rows). Name your threads with `thread::Builder::new().name("worker-3".into())`; names show up in debuggers, profilers, and panic messages (`thread 'worker-3' panicked at ...`).

**Measure scaling.** Run the same work with 1, 2, 4, ... threads, as `scoped_sum` does. When speedup stops growing, ask what's saturated: cores (CPU-bound), memory bandwidth (as here), a lock (section 9), or the disk or network.

**Look at CPU time versus wall time.** `/usr/bin/time` reports user time summed across all threads. A parallel program whose user time is much larger than its wall time is using several cores; one where they're equal is effectively single-threaded.

## 9. Break It

### Lie about `Sync`

`Send` and `Sync` are `unsafe` traits: implementing one by hand is a promise the compiler can't check. Here is a counter that makes the promise falsely:

```rust,ignore
{{#include ../../code/ch13-threads/src/bin/counters.rs:lie}}
```

```console
$ cargo run -q --release -p ch13-threads --bin counters
expected 8000000
racy (lying Sync)        1424914      2.1 ms  <- LOST UPDATES
racy, volatile           1291635      2.3 ms  <- LOST UPDATES
Arc<Mutex<u64>>          8000000    115.8 ms
AtomicU64                8000000    197.3 ms
per-thread, then sum     8000000      1.5 ms
```

Eight threads made 8 million increments; the racy counter recorded 1.4 million. 82% of the updates vanished, exactly as in the lost-update diagram, millions of times per second. The `volatile` variant forces a real load and store on every increment, and loses just as many.

There's a stranger lesson in an earlier build of this same program. The non-volatile version printed **exactly 8,000,000**, in 0.1 ms. Because a data race is undefined behavior, the compiler is allowed to assume it never happens, and it did: it concluded that no other thread could be touching the counter and turned each thread's million `+= 1` operations into a single `+= 1_000_000`. The "correct" answer was a side effect of the optimizer trusting the lie. Undefined behavior can look like success (chapter 9), and that's the most dangerous way for it to look.

`Mutex`, `AtomicU64` and per-thread counting all get the right answer, because they don't lie: they're `Sync` because they actually synchronize.

### Share a hot variable

Look at the times again, and at the chart:

![8 threads x 1,000,000 increments](../diagrams/ch13-counters.svg)

```rust,ignore
{{#include ../../code/ch13-threads/src/bin/counters.rs:correct}}
```

The mutex took about 110 ms and the atomic about 230 ms (across runs: 102–116 and 197–260), while per-thread counting took about 1.4 ms: roughly 100 times faster than either. Correct sharing is expensive because of **contention**. Every increment of a shared counter must own the cache line holding it, and the line has to travel between cores, which takes tens of nanoseconds each time. The atomic was even slower than the mutex here: a thread holding the lock can do many increments in a row with the line already in its cache, while eight threads hammering one atomic fight over the line on every single operation.

The fastest correct version shares nothing until the end. Each thread counts in a local variable, then the results are added once.

## 10. Improve It

**Split the work; share only the result.** Give each thread its own data (`chunks`, `chunks_mut`, `split_at_mut`) and combine results after joining, as `scoped_sum` and `per_thread_then_sum` do. For bigger jobs, the `rayon` crate does this splitting for you: `data.par_iter().map(f).sum()`.

**Prefer `thread::scope` for fork-join work.** Threads that borrow instead of owning need no `Arc`, no cloning, and can't be accidentally leaked or forgotten.

**Communicate with channels when work flows between stages.** A channel moves ownership of each value from one thread to another, so no memory is shared at all:

```rust,ignore
{{#include ../../code/ch13-threads/src/bin/pipeline.rs:all}}
```

```console
$ cargo run -q --release -p ch13-threads --bin pipeline
   0 ms  queued job 1
…
   0 ms  queued job 7
  22 ms  queued job 8
  22 ms  queued job 9
  25 ms  queued job 10
  46 ms  queued job 11
  46 ms  queued job 12
  46 ms  worker 2: 3^2 = 9
…
  96 ms  worker 2: 12^2 = 144
total 650 in 96 ms
```

Three patterns in one program:

- **A worker pool**: three threads take jobs from one shared queue. That's how to bound concurrency, which chapter 11's thread-per-connection server lacked.
- **Backpressure**: `sync_channel(4)` holds at most 4 waiting jobs. Jobs 1–7 were accepted instantly (3 being worked on, 4 waiting); job 8 had to wait 22 ms for a worker to finish something. A producer that's faster than its consumers is slowed down instead of filling memory.
- **Shutdown by closing**: dropping `jobs_tx` closes the channel, and each worker's `recv` returns `Err` once the queue is empty, which ends its loop. Dropping the original `results_tx` means the results loop ends when the last worker exits. No flags, no special "stop" messages.

**Use `Arc<Mutex<T>>` for shared state that is genuinely shared**, like `rkv`'s storage engine. Keep the critical section short, and never hold a lock while doing I/O or waiting on another thread. Chapter 14 is about doing this well.

## 11. Exercises

1. Run `scoped_sum` with the work changed from `x * x % 7` to something CPU-heavy (say, 50 iterations of a hash per element). How does the speedup curve change, and why?
2. Rewrite `scoped_sum` with `thread::spawn` instead of `thread::scope`. What do you have to change so it compiles?
3. Make a struct containing an `Rc<u32>` field and try to send it to a thread. Read the error. Then replace `Rc` with `Arc`. Why does that fix it?
4. Change `with_mutex` so each thread locks once and does all its million increments while holding the lock. How fast is it? Is it still concurrent?
5. Add a fourth worker to `pipeline` and change the channel bound to 1. Predict when each job is queued, then run it.
6. Implement a minimal thread pool: `ThreadPool::new(n)` and `pool.execute(|| ...)` taking `Box<dyn FnOnce() + Send + 'static>` jobs, with a `Drop` impl that closes the queue and joins all workers.
7. Use the thread pool to make chapter 11's echo server handle at most 8 connections concurrently. What happens to the ninth client?

## 12. Checkpoint

You should now be able to answer:

- What do threads in one process share, and what does each have of its own?
- How can `count += 1` lose updates? How many were lost in the racy counter?
- What do `Send` and `Sync` mean? Why is `Rc` neither, and why is `Arc<RefCell<T>>` not `Send`?
- Why does `thread::spawn` require `'static`, and how does `thread::scope` avoid that requirement?
- Why are `Send` and `Sync` `unsafe` to implement, and what happened when the racy counter implemented `Sync` falsely?
- Why were the mutex and atomic counters about 100 times slower than per-thread counting?
- How does a bounded channel provide backpressure, and how do workers learn there's no more work?

Next, [chapter 14](14-locks-atomics-and-memory-ordering.md) looks inside `Mutex` and the atomics: locking, deadlock, memory ordering, and testing lock-free code with `loom`.
