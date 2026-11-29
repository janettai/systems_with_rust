# 17. Async in Practice with Tokio

## 1. Why This Exists

Chapter 16's `tiny` runtime showed what async Rust is underneath: futures, an executor, a reactor, wakers. It also listed what a real server needs that `tiny` lacks: more than one thread, a place for blocking work, timeouts, cancellation, backpressure, signal handling, and a clean way to stop. Tokio provides all of those, and it's what `rkv`'s server runs on.

This chapter isn't a Tokio tutorial; its documentation is excellent. It's about the handful of things that go wrong in real async servers, each demonstrated and measured: a task that blocks a worker thread, a future that loses data when it's cancelled, a queue that grows without bound, and a shutdown that cuts replies in half. Then we read `rkv`'s server line by line and see how each is handled.

## 2. Mental Model

Tokio's default runtime is `tiny` scaled up:

![Tokio's multi-threaded runtime](../diagrams/ch17-scheduler.svg)

- **Worker threads** (one per core by default) run tasks. Each has its own run queue; idle workers **steal** tasks from busy ones. A task may be polled on a different thread each time it wakes, which is why `tokio::spawn` requires futures to be `Send`.
- **The I/O driver and timer** are the reactor: kqueue/epoll plus a timer wheel, driven by whichever worker would otherwise be idle.
- **The blocking pool** is a separate set of threads (up to 512, created on demand) for work that *must* block: `spawn_blocking(f)` runs `f` there and gives you a future for its result.

Four ideas carry most of the weight in practice:

1. **Never block a worker.** A worker running a blocking call can't poll anything else. Block every worker and the whole runtime stops.
2. **Cancellation is dropping.** Any future can be stopped at any `.await` by dropping it: `select!`, `timeout`, and aborting a task all work this way. Code must be correct if it stops at any `.await`.
3. **Bound every queue.** Async makes it cheap to accept work, so a fast producer can bury a slow consumer. Bounded channels and semaphores turn "too much" into "wait".
4. **Shutdown is a protocol**: stop accepting, tell everyone, let in-flight work finish (within a limit), then exit.

## 3. The Raw Interface

The pieces of Tokio this chapter uses, by job:

```rust,ignore
// running
#[tokio::main] / runtime::Builder::new_multi_thread().worker_threads(n).enable_all().build()
tokio::spawn(fut) -> JoinHandle<T>          // F: Future + Send + 'static
tokio::task::spawn_blocking(f) -> JoinHandle<T>
tokio::task::JoinSet                        // a group of tasks to await or abort together

// waiting
tokio::select! { a = fut1 => .., b = fut2 => .. }   // first to finish wins; the others are dropped
tokio::time::{sleep, timeout, interval}

// talking
tokio::sync::{mpsc, oneshot, watch, broadcast, Semaphore, Mutex}
tokio::net::{TcpListener, TcpStream};  tokio::io::{AsyncReadExt, AsyncWriteExt}
tokio::signal::{ctrl_c, unix::signal}
```

Each `tokio::sync` type documents whether its methods are **cancellation-safe**: whether dropping the future before it completes can lose data. `mpsc::Receiver::recv` is; `AsyncReadExt::read_exact` isn't.

## 4. Small Example

The `Send` requirement in action. A task holding an `Rc` across an `.await`:

```rust,compile_fail
use std::rc::Rc;

#[tokio::main]
async fn main() {
    tokio::spawn(async {
        let counter = Rc::new(1);
        tokio::task::yield_now().await; // the Rc is alive across this await
        println!("{counter}");
    })
    .await
    .unwrap();
}
```

```console
error: future cannot be sent between threads safely
  |     tokio::spawn(async {
  |     ^ future created by async block is not `Send`
  = help: within `{async block}`, the trait `Send` is not implemented for `Rc<i32>`
note: future is not `Send` as this value is used across an await
  |         let counter = Rc::new(1);
  |             ------- has type `Rc<i32>` which is not `Send`
  |         tokio::task::yield_now().await; // the Rc is alive across this await
  |                                  ^^^^^ await occurs here, with `counter` maybe used later
```

Chapter 13's rules, applied to futures. At the `.await`, the task might be suspended and resumed on another worker thread, carrying its state, including the `Rc`, along with it. The error pinpoints the value and the `.await` it lives across. (Dropping the `Rc` before the `.await`, or using `Arc`, fixes it.)

## 5. Build and Run

`rkv`'s async server is about 100 lines. The listings below are the code as it stands at the end of the book, so they contain three things later chapters add. Read past them for now:

- `info!`, `warn!`, `info_span!` and `.instrument(span)` are structured logging from the `tracing` crate (chapter 22). Read each as a log line.
- `metrics` counts connections and requests (chapter 22).
- `respond` decodes one request body, calls `handle`, encodes the reply and records metrics. `may_sync` decides whether that runs inline or on the blocking pool (section 6, and chapter 21).

The shared request handler is the same one the blocking server uses:

```rust,ignore
{{#include ../../code/rkv/src/server.rs:handle}}
```

The accept loop, with a connection limit and graceful shutdown:

```rust,ignore
{{#include ../../code/rkv/src/server.rs:serve_async}}
```

And each connection: chapter 12's framing loop, written as async code:

```rust,ignore
{{#include ../../code/rkv/src/server.rs:async_conn}}
```

```console
$ cargo run -q --release -p rkv -- serve --dir /tmp/rkv-demo &
listening on 127.0.0.1:7878
$ target/release/rkv set lang rust
$ target/release/rkv get lang
rust
$ cargo test -q --release -p rkv --test e2e
test result: ok. 11 passed; 0 failed
```

The end-to-end tests run both servers through basic operations, 16 concurrent clients, pipelined requests, malformed and oversized frames, `kill -9` crashes, and `SIGTERM`. (Three of the 11 come from chapter 22: the sorted engine, engine detection, and the metrics endpoint.)

## 6. What the Machine Did

Read `serve_async` and `async_conn` with this chapter's four ideas in mind.

**Never block a worker.** Every engine call that might call `fsync` (a `SET` or `DEL` with sync on) goes through `spawn_blocking`, because `fsync` can take milliseconds (chapter 18). Everything else runs inline: chapter 21 measured that handing a microsecond-long `GET` to another thread cost more than the `GET` itself. The worker that was running the connection is free to poll other connections while the blocking pool waits on the disk. The comment in `async_conn` records a mistake from the first draft: it passed `&Metrics` into `spawn_blocking` through a raw pointer, which is unsound, because a blocking task can outlive the connection task that started it (an aborted connection doesn't stop it). The compiler's `'static` requirement on `spawn_blocking` was right; the fix is an owned `Arc`.

**Cancellation is dropping.** The read is `stream.read_buf(&mut buf)` inside a `select!` with the shutdown signal and an idle timeout. `read_buf` appends to `buf`, which lives *outside* the `select!`, so if the timeout or shutdown branch wins, nothing that was read is lost. The `select!` sits only between requests, so shutdown never interrupts a request halfway.

**Bound every queue.** A `Semaphore` with `max_connections` permits gates `accept`: the loop waits for a permit *before* accepting, so beyond the limit new clients wait in the kernel's accept queue (chapter 11) instead of costing memory in the server. Each connection holds its permit until it ends. And `MAX_FRAME` (chapter 12) bounds each connection's buffer.

**Shutdown is a protocol.** Here it is as a picture:

![rkv's graceful shutdown (serve_async)](../diagrams/ch17-shutdown.svg)

```console
$ target/release/rkv serve --dir /tmp/rkv-demo &
$ target/release/rkv set lang rust;  target/release/rkv get lang
rust
$ sleep 30 | nc 127.0.0.1 7878 &          # an idle client, connected
$ kill -TERM <rkv pid>
INFO rkv: shutdown requested
INFO rkv::server: stopped accepting; draining connections open=1
INFO rkv: shut down cleanly metrics=Metrics { connections: 3, requests: 2, errors: 0 }
```

(Timestamps trimmed.) The server exited 27 ms after `SIGTERM`, with an idle client still connected: the `watch` channel told that connection to stop at its `select!`, and it did. A connection in the middle of a request would have finished the request and sent the reply first. One that took too long would have been aborted when `shutdown_grace` expired.

## 7. What the Compiler Proved

**Proved by the compiler:**

- **Tasks are safe to move between threads.** Every future passed to `tokio::spawn` is checked for `Send`, down to the values alive at each `.await` (section 4).
- **Blocking closures own their data.** `spawn_blocking` requires `'static`, which is exactly what caught the raw-pointer bug in `async_conn`.
- **Shared state is synchronized.** The engine is a `SharedEngine`, an `Arc<Mutex<Store>>`; nothing reaches it without the lock.

**Not proved: still your job.**

- **That nothing blocks a worker.** `std::thread::sleep`, `std::fs`, a `std::sync::Mutex` held for a long time, a CPU-heavy loop: all compile inside `async fn` (section 9).
- **Cancellation safety.** Whether a future can be dropped at an `.await` without losing data is documented per method, not checked (section 9).
- **Bounded resources.** `unbounded_channel` and `tokio::spawn` in a loop compile fine and grow without limit.
- **That shutdown is clean.** Tasks that ignore the stop signal, or a grace period that's too short, compile fine.

## 8. Observe

**Watch the runtime.** `tokio-console` (with the `console-subscriber` crate) shows every task, how often it's polled, how long each poll takes, and tasks that have been idle too long. A task whose polls take milliseconds is blocking a worker.

**Measure timer lateness.** The heartbeat in section 9's `blocking` program is a cheap, general health check: ask for a short sleep repeatedly and record how late it wakes. If wake-ups are late, workers are busy or blocked. Production servers export this as a metric.

**Count connections and in-flight work.** `rkv` keeps `Metrics` (connections, requests, errors) in atomics and prints them at shutdown; chapter 22 exports them while running. A count that only grows is a leak.

## 9. Break It

### Block every worker

```rust
{{#include ../../code/ch17-tokio/src/bin/blocking.rs:all}}
```

```console
$ cargo run -q --release -p ch17-tokio --bin blocking
nothing else running               worst heartbeat delay:    3.3 ms
2 tasks blocking both workers      worst heartbeat delay:  401.4 ms
same work via spawn_blocking       worst heartbeat delay:    3.6 ms
```

![Two tasks block both worker threads; a timer waits behind them](../diagrams/ch17-blocking.svg)

With two workers and two tasks each calling `std::thread::sleep` twice, an unrelated 10 ms timer woke up **401 ms late**: there was no worker free to run it. A multi-threaded runtime doesn't make blocking safe; it only takes more blocking calls to stall everything. Moving the same work to `spawn_blocking` brought the worst delay back to 3.6 ms.

### Cancel a half-finished read

A sender writes five 8-byte frames (a length byte and 7 payload bytes), each in two halves 15 ms apart:

```rust,ignore
{{#include ../../code/ch17-tokio/src/bin/cancel.rs:sender}}
```

A reader waits for a frame or a 10 ms "housekeeping" tick, whichever comes first:

```rust,ignore
{{#include ../../code/ch17-tokio/src/bin/cancel.rs:unsafe_reader}}
```

```console
$ cargo run -q --release -p ch17-tokio --bin cancel
read_exact in select!:       ["aaa\u{7}bbb", "bbb\u{7}ccc", "ccc\u{7}ddd", "ddd\u{7}eee"]
buffer + read_buf:           ["aaaaaaa", "bbbbbbb", "ccccccc", "ddddddd", "eeeeeee"]
```

![select! cancels a half-finished read_exact](../diagrams/ch17-cancel.svg)

`read_exact` read the first 4 bytes of a frame into its own state, then the tick fired, `select!` dropped the `read_exact` future, and those 4 bytes went with it. The next `read_exact` started in the middle of a frame. Every frame after that is garbage, and one is lost entirely. Nothing failed; the stream is just misaligned forever.

The fix keeps the bytes outside the cancellable future:

```rust,ignore
{{#include ../../code/ch17-tokio/src/bin/cancel.rs:safe_reader}}
```

`read_buf` appends whatever it reads to `buf` before completing, so cancelling it at the `.await` loses nothing. Frames are cut from the buffer only once complete. That's exactly the shape of `rkv`'s `async_conn`.

### Let a queue grow

```rust,ignore
{{#include ../../code/ch17-tokio/src/bin/backpressure.rs:all}}
```

```console
$ cargo run -q --release -p ch17-tokio --bin backpressure
unbounded: producer finished in   0.7 ms; peak queue  1999 msgs (~1999 KiB); total  2655 ms
bounded:   producer finished in 2493.8 ms; peak queue   102 msgs (~102 KiB); total  2625 ms
```

Both versions take the same total time, because the consumer is the bottleneck either way. The difference is where the waiting happens. The unbounded producer "finished" in under a millisecond by queueing almost everything: peak memory grew with the size of the backlog, here 2 MB, and in a server under sustained overload it grows until the process is killed. The bounded producer was made to wait, and the queue never held more than about 100 messages. That's **backpressure**: slowness propagates back to the source instead of turning into memory. (The consumer's `sleep(50 µs)` actually sleeps about 1.3 ms, because Tokio's timer has millisecond resolution, so the run takes 2.6 s rather than 0.1.)

## 10. Improve It

**Classify every operation before you write it.** Non-blocking I/O and timers: `.await` directly. Short CPU work (microseconds): just do it. Blocking calls and long CPU work: `spawn_blocking`, or a dedicated thread pool (`rayon`) whose results you send back over a channel.

**Keep cancellable reads stateless.** Read into a buffer owned by the connection (`read_buf`, or `tokio_util::codec::FramedRead`) and decode from the buffer. Put `select!` branches only where stopping is harmless, between requests as `rkv` does. When you must stop mid-operation, make the operation idempotent or transactional.

**Bound concurrency and queues explicitly.** Bounded `mpsc` channels; a `Semaphore` around accepts or expensive operations; maximum frame and buffer sizes; `timeout` on every wait for a peer. Decide what happens at each limit: wait, reject, or drop.

**Use structured shutdown.** Keep spawned tasks in a `JoinSet` (or track them with `tokio_util`'s `TaskTracker`), tell them to stop with a `watch` channel or a `CancellationToken`, give them a grace period, then abort what's left. `rkv`'s `serve_async` is a complete, tested example in about 40 lines.

**Pick the runtime flavor deliberately.** `new_multi_thread` for servers using every core; `new_current_thread` for tools, tests, or programs that want `tiny`-like determinism (and can then use non-`Send` state with `LocalSet`).

## 11. Exercises

1. Change `rkv`'s server to send *every* request through `spawn_blocking`, as its first version did, and then to run every request inline. Measure 16-client throughput with `--no-sync` and with sync enabled in each version. When does it matter? (Chapter 21 measures the first case.)
2. Add a per-request timeout to `async_conn`: if the engine call takes more than 2 seconds, reply with an error. What happens to the `spawn_blocking` task that's still running?
3. Rewrite `cancel.rs`'s unsafe reader with `tokio_util::codec::{FramedRead, LengthDelimitedCodec}`. Is it cancellation-safe? How can you tell from its documentation?
4. Make `rkv` reject (rather than queue) connections beyond `max_connections`: try to acquire a permit without waiting, and if none is available, send an error frame and close. Which behavior would you want in production, and why?
5. Lower `shutdown_grace` to 10 ms and write a client that sends a request the server takes 500 ms to handle (add an artificial delay). What does the client see at shutdown? Change the order of operations in `serve_async` so in-flight requests always complete.
6. Run `blocking.rs` with `worker_threads(8)`. How many blocking tasks does it now take to stall the heartbeat? What does that imply for a server whose handlers sometimes block?
7. Add `tokio-console` support to `rkv` behind a feature flag. Run a load test and find the task with the longest polls.

## 12. Checkpoint

You should now be able to answer:

- How does Tokio's multi-threaded runtime differ from `tiny`? Why does `tokio::spawn` require `Send`, and why didn't `tiny`'s `spawn`?
- What happened to an unrelated timer when two tasks blocked both workers, and how did `spawn_blocking` fix it?
- What does "cancellation is dropping" mean? Why did `read_exact` in `select!` lose data, and why does `read_buf` into an outside buffer not?
- What is backpressure? What did the unbounded and bounded channels each do with a fast producer?
- What are the steps of `rkv`'s graceful shutdown, and where in `async_conn` can a connection stop?
- Which of `rkv`'s design choices correspond to each of this chapter's four ideas?

This completes Part V, and `rkv` now has a production-shaped server. [Chapter 18](18-durable-writes-wals-and-crash-recovery.md) turns to the other half of the system: making sure that what the server acknowledges is still there after a crash.
