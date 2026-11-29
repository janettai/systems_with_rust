# 16. Futures: Building a Tiny Async Runtime

## 1. Why This Exists

Chapter 15 ended with a trade-off. The event loop handled 2,000 connections on one thread in 2.4 MB, but even an echo server needed hand-written buffers, interest management, and an EOF state, and the first version still lost data. A real protocol (read a header, read a body, call the engine, write a reply) chops every connection's logic into callbacks and state transitions written by hand.

Rust's answer is `async`/`await`. You write code that looks like chapter 11's blocking server, and the compiler turns each `async fn` into a state machine like the one chapter 15 wrote by hand. Something then has to *run* those state machines: an **async runtime**. Tokio is the standard one (chapter 17), but it's big, and its internals are easy to treat as magic. So this chapter builds a runtime: an executor, a reactor on `mio`, timers, and async TCP types, about 230 lines in total. Afterwards `Future`, `Poll`, `Waker` and `Pin` are no longer abstractions: they're code you've read.

## 2. Mental Model

A **future** is a value representing work that may not be finished. Its one method is `poll`: "make as much progress as you can without blocking, then tell me whether you're done."

```rust,ignore
pub trait Future {
    type Output;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output>;
}
pub enum Poll<T> { Ready(T), Pending }
```

If it returns `Pending`, the future promises one more thing: it has arranged for `cx.waker()` to be called when it's worth polling again. That's the whole contract, and the rest of the system is built to honor it:

![tiny: an executor, a reactor, and wakers between them](../diagrams/ch16-pieces.svg)

- The **executor** owns the tasks (top-level futures) and a queue of the ones that are ready. It polls ready tasks, and when none are ready, it asks the reactor to wait.
- The **reactor** is chapter 15's event loop, minus the application logic. It holds `mio::Poll` plus a table from each socket and timer to the waker of whichever task is waiting on it. When the kernel reports readiness, it calls that waker.
- A **waker** is a handle that means "put task N back on the ready queue". Futures that can't progress leave a clone of theirs with the reactor.

An `async fn` is sugar for a function returning a future. The compiler turns its body into a state machine whose states are the points where it can be suspended, the `.await`s, and whose fields are the local variables that are still alive at each one:

![`async fn handle` is compiled into a state machine](../diagrams/ch16-state-machine.svg)

`.await` on an inner future means: poll it; if it's `Pending`, return `Pending` from this state machine too (staying in the same state); if it's `Ready`, take the value and continue to the next state.

## 3. The Raw Interface

From `std::task` and `std::future`, everything a runtime needs:

```rust,ignore
Future, Poll::{Ready, Pending}           // the contract
Context::from_waker(&waker)              // what poll receives
Waker, Wake                              // impl Wake for Arc<T> -> Waker::from(arc)
waker.wake() / wake_by_ref() / clone()
std::future::poll_fn(|cx| ...)           // make a future from a closure
Pin<P>, Box::pin(f), std::pin::pin!(f)   // promise a value won't move
```

From the operating system: chapter 15's non-blocking sockets and kqueue/epoll, through `mio`. Nothing else. An async runtime is an ordinary library built on those two layers.

## 4. Small Example

A future written by hand, to watch the protocol:

```rust
{{#include ../../code/ch16-runtime/src/bin/countdown.rs:all}}
```

```console
$ cargo run -q --release -p ch16-runtime --bin countdown
before await
  poll: 3 left
  poll: 2 left
  poll: 1 left
  poll: 0 left
after await: liftoff
block_on returned "liftoff"; polls = 4
```

Four polls: three `Pending` and one `Ready`. Each `Pending` came with `wake_by_ref()`, which put the task straight back on the ready queue: a future that is always immediately ready to try again. A real I/O future instead leaves its waker with the reactor and is polled again only when the kernel says its socket is ready.

## 5. Build and Run

The executor: a map of tasks, a ready queue, and a waker that pushes onto it.

```rust,ignore
{{#include ../../code/ch16-runtime/src/lib.rs:executor}}
```

The reactor: chapter 15's loop, but instead of running application code it calls wakers:

```rust,ignore
{{#include ../../code/ch16-runtime/src/lib.rs:reactor}}
```

And async I/O built on both. Every operation follows the same pattern: *try it; if it would block, leave the waker with the reactor and return `Pending`*:

```rust,ignore
{{#include ../../code/ch16-runtime/src/lib.rs:net}}
```

With that, chapter 11's echo server can be written almost word for word, `.await` added at each point that might wait:

```rust
{{#include ../../code/ch16-runtime/src/bin/echo.rs:all}}
```

```console
$ cargo run -q --release -p ch16-runtime --bin echo 127.0.0.1:7310 &
$ printf 'hi' | nc -w 1 127.0.0.1 7310
hi
$ target/release/probe stall 127.0.0.1:7310 &
$ target/release/probe ping 127.0.0.1:7310
ping: connect() returned after 0 ms
ping: echo after 1 ms
$ target/release/probe send100 127.0.0.1:7310
send100: sent 100 bytes, got 100 back
$ target/release/many_idle 2000 127.0.0.1:7310 --pace &
$ ps -M -p <pid> | tail -n +2 | wc -l;  ps -o rss= -p <pid>;  lsof -p <pid> | grep -c TCP
       1
   12992
    2002
```

Every test from chapters 11 and 15 passes: a half-closed client gets its echo, a silent client doesn't block the ping, data arriving in one burst is fully drained, and 2,000 idle connections live on **one thread**. The code is shaped like the blocking server and has none of chapter 15's hand-written state.

## 6. What the Machine Did

![One `stream.read(&mut buf).await`, step by step](../diagrams/ch16-poll-sequence.svg)

Follow one connection. `spawn` boxed the `async move { handle(stream).await }` future, gave it an id, and put the id on the ready queue. The executor polled it: `handle` entered its loop and called `stream.read`, whose `poll_fn` tried a non-blocking `read`, got `WouldBlock`, stored the task's waker in the reactor's table under the socket's token, and returned `Pending`. `handle` returned `Pending` too, and so did the outer task. Its state machine now remembers it's suspended at the `read` and holds `buf` and `stream` as fields.

With nothing on the ready queue, the executor called `reactor_wait`, which slept in `kevent`. When the client's bytes arrived, `kevent` returned the token as readable; the reactor took the stored waker and called it, which pushed the task's id onto the ready queue. Next time round the executor polled the task again; it resumed at the `read`, which now returned the bytes, and continued to `write_all`.

The **only** place the thread ever blocked was `kevent`. Every `.await` that "waited" was really a return to the executor with the task's state saved in its future.

### What a future costs

Those saved states take memory, and you can measure exactly how much:

```rust
{{#include ../../code/ch16-runtime/src/bin/sizes.rs:all}}
```

```console
$ cargo run -q --release -p ch16-runtime --bin sizes
small                8 bytes
holds_buffer      1026 bytes
buffer_not_held     16 bytes
sequential        1027 bytes
a thread's stack 2097152 bytes (2 MiB reserved, chapter 11)
```

A future holds only what's alive across an `.await`. `holds_buffer` keeps its 1 KiB array across the await, so the array is a field of the future; `buffer_not_held` drops it first and is 16 bytes. Two awaits in sequence reuse the same space (`sequential` is barely bigger than one). Compare a thread: 2 MiB of reserved stack whatever it does.

That explains the echo server's memory: 13 MB for 2,000 connections, against 2.4 MB for chapter 15's hand-written loop. Each `handle` future holds `buf: [u8; 4096]` across its `read().await`, so 2,000 connections hold 8 MB of buffers. The hand-written loop used one shared stack buffer for reading and stored only pending output. Same idea, different trade-off, and now it's visible in the type.

### Timers

The reactor also keeps a heap of deadlines. `sleep` registers one and leaves its waker:

```rust,ignore
{{#include ../../code/ch16-runtime/src/lib.rs:sleep}}
```

```rust
{{#include ../../code/ch16-runtime/src/bin/timers.rs:all}}
```

```console
$ cargo run -q --release -p ch16-runtime --bin timers
   0 ms  task a starts sleeping 300 ms
   0 ms  task b starts sleeping 100 ms
   0 ms  task c starts sleeping 200 ms
 101 ms  task b woke up
 201 ms  task c woke up
 301 ms  task a woke up
total 351 ms on one thread, 8 polls
```

Three sleeps of 300, 100 and 200 ms overlapped on one thread; the program took 351 ms (the longest sleep, plus `main`'s own 350 ms wait), not 600. The executor polled tasks only 8 times in total: once to start each of the four tasks, then once per wake-up. The rest of the time the thread was asleep in `kevent` with a timeout set to the nearest deadline.

## 7. What the Compiler Proved

**Proved by the compiler:**

- **The state machine is correct by construction.** You didn't write the states or transitions; the compiler derived them from straight-line code. Chapter 15's EOF bug (losing output) can't happen here, because `write_all(...).await` finishes before the loop reads again.
- **Borrows across `.await` are checked.** `stream.read(&mut buf).await` borrows `buf` inside the future; the compiler makes sure nothing else uses `buf` until the read completes, even though other tasks run in between.
- **A future can't move once it might hold self-references.** That's what `Pin` enforces, below.
- **Task data stays on one thread.** `tiny`'s `spawn` doesn't require `Send` because it never moves tasks between threads. Tokio's multi-threaded `spawn` does (chapter 17), and the compiler then checks every future you give it.

Here is what `Pin` is for. This future holds a reference to its own local across an `.await`:

```rust,compile_fail
use std::future::Future;
use std::task::{Context, Waker};

async fn work() -> u32 {
    let buf = [0u8; 16];
    let r = &buf; // a reference into the future's own state...
    std::future::ready(()).await; // ...held across an await
    r.len() as u32
}

fn main() {
    let mut fut = work();
    let mut cx = Context::from_waker(Waker::noop());
    let _ = fut.poll(&mut cx);
}
```

```console
error[E0599]: no method named `poll` found for opaque type `impl Future<Output = u32>` in the current scope
  = help: method `poll` found on `Pin<&mut impl Future<Output = u32>>`, see documentation for `std::pin::Pin`
  = help: self type must be pinned to call `Future::poll`
help: consider pinning the expression
   |
14 ~     let mut pinned = std::pin::pin!(fut);
15 ~     let _ = pinned.as_mut().poll(&mut cx);
```

![Why futures must not move once polled: Pin](../diagrams/ch16-pin.svg)

After the first poll, the future contains both `buf` and `r`, a pointer to `buf`. Moving the future (a `memcpy` to a new address) would copy `r`'s old address along with it, leaving it pointing at the place the future *used* to be. `Pin<&mut Self>` is a promise that the value won't move again, so `Future::poll` demands it. `Box::pin` (heap, used by `spawn`) and `std::pin::pin!` (stack, used by `block_on`-style code) are the two ways to make the promise. Most futures you write never need to think about it beyond that.

**Not proved: still your job.**

- **That a `Pending` future arranges a wake-up.** Return `Pending` without storing or calling the waker, and the task is never polled again (section 9).
- **That nothing blocks.** `std::thread::sleep` or a blocking `std::fs` call inside an `async fn` compiles and stalls every task on the thread, exactly as in chapter 15.
- **That futures are polled at all.** Futures are lazy: calling an `async fn` without `.await`ing (or spawning) its result does nothing. The compiler warns (`unused_must_use`), but only if you discard the value.
- **Cancellation safety.** Dropping a future mid-operation (for example in `select!`, chapter 17) abandons it at its current `.await`; what that means for half-read data is up to you.

## 8. Observe

**Count polls.** `tiny::stats()` returns the number of polls since start. A healthy async program polls each task roughly once per event that concerns it. A task polled thousands of times while waiting is a sign of a busy-looping future (one that wakes itself immediately, like `Countdown`), and shows up as high CPU with no progress.

**Measure future sizes.** `std::mem::size_of_val(&fut)` before spawning tells you what each task costs. Large futures usually mean a big buffer held across an `.await`; consider a heap buffer (`Vec`, allocated once) or a smaller array. Clippy's `large_futures` lint flags them.

**Profile like a single thread.** An async program on `tiny` (or Tokio's current-thread runtime) is one thread: a CPU profiler (chapter 21) shows where it spends its time, and time not in `kevent`/`epoll_wait` is time spent running tasks. Tokio adds `tokio-console` for per-task views.

## 9. Break It

### Forget the waker

```rust
{{#include ../../code/ch16-runtime/src/bin/lost_wakeup.rs:all}}
```

```console
$ cargo run -q --release -p ch16-runtime --bin lost_wakeup
awaiting a forgetful future...
thread 'main' panicked at ch16-runtime/src/lib.rs:79:17:
tiny: deadlock: tasks are waiting, but nothing is registered to wake them
```

`Forgetful` returned `Pending` without calling or storing the waker. Its task is waiting, the ready queue is empty, and the reactor has no sockets or timers registered. Nothing can ever wake it. `tiny` notices that this state is hopeless and panics with an explanation. A production runtime can't usually tell: there may be a socket registered for some other task, so it just sleeps forever, and the symptom is a request that never completes, with zero CPU use. Every `Pending` must be backed by a stored waker that something will call.

### Block a task

Add `std::thread::sleep(Duration::from_secs(1))` to `handle` before the `write_all`, and run three pings at once: one waits a second, the next two seconds, the next three. Exactly chapter 15's `--slow` result, for exactly the same reason: `tiny` has one thread, and a task that blocks it blocks everyone. The fix is an async sleep (`tiny::sleep`, `tokio::time::sleep`) for waiting, and a separate thread (Tokio's `spawn_blocking`) for blocking work you can't avoid.

### Forget to `.await`

Remove the `.await` from `stream.write_all(&buf[..n])`. It compiles, with a warning that the future is unused, and the server never echoes anything: calling `write_all` built a future and dropped it unpolled. Futures do nothing until polled.

## 10. Improve It

**Keep futures small.** Hold big buffers in a `Vec` allocated once per connection, or borrow from a shared pool, rather than in arrays that live across `.await`. Measure with `size_of_val`.

**Never block in async code.** Use the runtime's async versions of sleep, I/O and locks. Move unavoidable blocking work (CPU-heavy computation, `fsync`, blocking libraries) to a thread pool and `.await` the result. `rkv`'s server does this for every storage-engine call.

**Write leaf futures carefully; compose the rest with `async fn`.** Only the bottom layer, the futures that talk to the reactor (`poll_op`, `sleep`), implements `poll` by hand, and each must follow the try / store waker / return `Pending` pattern exactly. Everything above it should be ordinary `async fn` code.

**Use a real runtime for real programs.** `tiny` is missing things a production runtime needs: multiple threads and work stealing, `spawn_blocking`, cancellation-safe primitives (`select!`, timeouts), async channels and locks, signal handling, task-local storage, and years of edge cases (a connection reset between registration and readiness, wake-ups from other threads, fairness under load). That's Tokio, and chapter 17 builds `rkv`'s server on it. Now you know what it's doing underneath.

## 11. Exercises

1. Add a `JoinHandle<T>` to `tiny`: `spawn` returns a future that completes with the task's output. What does it need to store, and who wakes it?
2. Make `Countdown` sleep 10 ms between counts using `tiny::sleep` instead of `wake_by_ref`. How does the poll count change?
3. Print `size_of_val` for the future returned by `handle` in `echo.rs` (you'll need a `TcpStream`; create one in a test). Then change the buffer to a `Vec<u8>` of the same size. What happens to the future's size and to the server's RSS under `many_idle`?
4. Implement `async fn read_exact(&mut self, buf: &mut [u8])` on `tiny::TcpStream` using `read`. Is it cancellation-safe: what happens to partially read data if the future is dropped halfway?
5. Implement a `timeout(d, fut)` future that returns `Err(Elapsed)` if `fut` doesn't finish within `d`. (Poll both the inner future and a `sleep`.)
6. Make `tiny` run the `rkv` protocol: replace the echo in `echo.rs` with chapter 12's `parse_frame` loop and a `HashMap` store behind an `Rc<RefCell<_>>`. Why is `RefCell` enough here, when chapter 11 needed a `Mutex`?
7. Find `Registered::poll_op`'s assumption about edge-triggered readiness. Construct a case where a readiness event arrives while no waker is stored. Is data lost? Why or why not?

## 12. Checkpoint

You should now be able to answer:

- What does `Future::poll` promise when it returns `Pending`?
- What do the executor, the reactor, and a waker each do, and how do they interact during one `read().await`?
- What does the compiler turn an `async fn` into? What determines the size of the resulting future?
- Why did the async echo server use 13 MB for 2,000 connections, where chapter 15's loop used 2.4 MB?
- Why must a future be pinned before it's polled? What would go wrong if it moved?
- What happens when a future returns `Pending` without arranging to be woken?
- Where is the only place a single-threaded async program's thread should ever block?

Next, [chapter 17](17-async-in-practice-with-tokio.md) moves `rkv` onto Tokio: multi-threaded scheduling, cancellation, backpressure, timeouts, and graceful shutdown.
