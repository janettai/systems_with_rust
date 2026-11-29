# 15. Event-Driven I/O from Scratch

## 1. Why This Exists

Chapter 11 solved the silent-client problem by giving every connection its own thread, and measured the bill: 2,000 idle clients cost 2,001 threads, 38 MB of memory, and 4 GB of reserved address space. Most of those threads do nothing but sleep in `read`, waiting for a client that may not speak for minutes. Real servers hold tens or hundreds of thousands of mostly idle connections.

The alternative is to turn the problem around. Instead of one thread per socket asking "is *my* socket ready?", one thread asks the kernel "which of *these* sockets are ready?", handles exactly those, and asks again. That's an **event loop**, and it's the foundation under nginx, Redis, Node.js, and every Rust async runtime. This chapter builds one twice, on `poll(2)` and on `mio` (kqueue on macOS, epoll on Linux), and finds the bugs every event loop has to avoid.

## 2. Mental Model

Two changes from the threaded server:

1. **Every socket is non-blocking.** `read`, `write` and `accept` never sleep. If they can't make progress right now, they return `WouldBlock` immediately (chapter 5).
2. **One call waits on everything.** The thread registers its interest ("tell me when socket 7 is readable") and then sleeps in a single system call that returns the list of sockets that are ready.

![Two ways to wait on many sockets](../diagrams/ch15-models.svg)

The cost is that a connection no longer has a thread, and therefore no stack to remember where it was. If a request has arrived halfway, or a reply is half-written because the client reads slowly, that progress must be stored explicitly in a per-connection **state** object: the bytes received so far, the bytes still to send, whether the peer has finished. That object is typically a few hundred bytes instead of a 2 MiB stack reservation.

![The event loop](../diagrams/ch15-loop.svg)

The rule that makes it work: **nothing inside the loop may block.** One blocking call (a slow disk read, a `sleep`, a lock held by another thread, a DNS lookup) stops every connection at once.

## 3. The Raw Interface

Three generations of "which descriptors are ready?":

```c
// POSIX poll: pass the whole interest list every call; the kernel scans all of it.
int poll(struct pollfd *fds, nfds_t n, int timeout_ms);       // events: POLLIN, POLLOUT; revents back

// BSD/macOS kqueue: register once; each call returns only ready events.
int kqueue(void);
int kevent(int kq, const struct kevent *changes, int nchanges,
           struct kevent *events, int nevents, const struct timespec *timeout);

// Linux epoll: the same idea.
int epoll_create1(int flags);
int epoll_ctl(int epfd, int op, int fd, struct epoll_event *ev);   // add / modify / delete interest
int epoll_wait(int epfd, struct epoll_event *events, int max, int timeout_ms);
```

And a choice of semantics:

- **Level-triggered** (`poll`, and epoll by default): "this descriptor *is* readable", reported on every call for as long as unread data remains.
- **Edge-triggered** (kqueue with `EV_CLEAR`, epoll with `EPOLLET`): "this descriptor *became* readable", reported once per change.

In Rust, `std` offers `set_nonblocking(true)` on sockets, and the `mio` crate wraps kqueue/epoll (and Windows' IOCP) behind one API: `Poll`, `Registry`, `Token`, `Interest`, `Events`. `mio` uses **edge-triggered** semantics everywhere.

## 4. Small Example

First, what non-blocking means in practice:

```rust
{{#include ../../code/ch15-events/src/bin/nonblocking.rs:all}}
```

```console
$ cargo run -q --release -p ch15-events --bin nonblocking
read with no data: WouldBlock (returned immediately)
read after data arrived: Ok("hello")
non-blocking writes accepted 499036 bytes before WouldBlock (both kernels' buffers full)
```

A blocking `read` with no data would have slept forever; this one returned `WouldBlock` at once. And a non-blocking `write` accepted about 490 KB (the client's send buffer plus the server's receive buffer) and then refused. With a blocking socket that write would have slept until the peer read something.

## 5. Build and Run

An echo server on `poll(2)`: one thread, any number of clients. The per-connection state is all there is:

```rust,ignore
{{#include ../../code/ch15-events/src/bin/poll_echo.rs:conn}}
```

The loop builds an interest list, waits, and dispatches:

```rust,ignore
{{#include ../../code/ch15-events/src/bin/poll_echo.rs:loop}}
```

And servicing one connection reads everything available and writes as much as the peer will take:

```rust,ignore
{{#include ../../code/ch15-events/src/bin/poll_echo.rs:service}}
```

Run chapter 11's experiments against it. A silent client, then a ping; 2,000 idle connections; and a half-close via `nc`:

```console
$ target/release/poll_echo 127.0.0.1:7240 &
$ target/release/probe stall 127.0.0.1:7240 &
$ target/release/probe ping 127.0.0.1:7240
ping: connect() returned after 0 ms
ping: echo after 0 ms
$ target/release/many_idle 2000 127.0.0.1:7240 --pace &
$ ps -M -p <pid> | tail -n +2 | wc -l;  ps -o rss= -p <pid>;  lsof -p <pid> | grep -c TCP
       1
    2480
    2002
$ printf 'hi' | nc -w 1 127.0.0.1 7240
hi
```

One thread holds the listener, the staller, the pinger, and 2,000 idle connections (2,002 TCP descriptors) in 2.4 MB of memory. The silent client costs nothing: its socket simply never appears in `poll`'s ready list.

## 6. What the Machine Did

Each trip around the loop made one `poll` system call. The kernel checked each descriptor in the array, and if none was ready, put the thread to sleep on all of them at once. When the pinger's bytes arrived, the kernel woke the thread, marked that one entry's `revents` with `POLLIN`, and returned 1. `service` then read until `WouldBlock` (draining the socket), wrote the echo, and the loop went round again.

Two details in `service` carry the hard-won knowledge of event-loop programming:

- **Output is buffered per connection.** If the client reads slowly, `write` accepts part of the echo and returns `WouldBlock`. The rest stays in `out`, and the connection's interest list gains `POLLOUT`, so the loop wakes when the socket can take more. Without `out`, a slow reader would either lose data or block the whole server.
- **End of file stops reading, not writing.** `read` returning 0 means the peer has finished *sending* (a half-close, chapter 11). The first draft of this server treated it as "drop the connection", and the `nc` test, which sends `hi` and immediately half-closes, got nothing back: the echo was discarded along with the connection. The fixed version sets `eof`, stops asking for `POLLIN`, flushes `out`, and only then closes.

Now the same server on `mio`, which uses kqueue here and epoll on Linux:

```rust,ignore
{{#include ../../code/ch15-events/src/bin/mio_echo.rs:all}}
```

The structure is the same, with three differences: sockets are *registered* once instead of passed on every call; each event carries a `Token` that identifies the connection; and readiness is edge-triggered. The difference shows up as soon as connections pile up:

| Server | 0 idle connections | 2,000 idle connections |
|---|---|---|
| `poll_echo` | 0.034 ms per round trip | **0.384 ms** |
| `mio_echo` (kqueue) | 0.044 ms | 0.042 ms |

`poll` hands the kernel the full 2,002-entry array on every call, and the kernel scans all of it, even though only one socket is active. Its cost grows with the number of connections: here, 11 times slower. kqueue keeps the interest list inside the kernel and returns only ready events, so its cost depends on the number of *active* connections, not the total. That's why every high-performance server on Linux and macOS uses epoll or kqueue (or io_uring, appendix C).

## 7. What the Compiler Proved

**Proved by the compiler:**

- **Connection state is owned by the loop.** Each `Conn` lives in the `HashMap`; removing it drops the `TcpStream`, which closes the socket (and, in `mio`, deregisters it). There's no way to keep using a socket after its connection is gone.
- **One thread, no shared mutation.** The event loop doesn't need `Mutex` or atomics at all: everything is owned by one thread, so chapter 13's hazards don't arise.
- **The `poll` call gets a valid array.** The `unsafe` block's precondition (pointer and length describe valid `pollfd` structs) comes from a `Vec`.

**Not proved: still your job.**

- **That nothing blocks.** A `std::thread::sleep`, a blocking `File::read`, or a `Mutex::lock` inside the loop compiles fine and freezes every connection (section 9).
- **That edge-triggered events are drained.** Reading once per event instead of until `WouldBlock` compiles fine and strands data (section 9).
- **That the state machine is right.** EOF handling, partial writes, when to register for writability: the compiler checks types, not protocols. The EOF bug in section 6 passed every check.
- **Fairness.** A client that sends data faster than the loop can read it can monopolize the "read until `WouldBlock`" loop. Real servers cap the work per connection per round.

## 8. Observe

**Watch the waits.** On Linux, `strace -e trace=epoll_wait,read,write target/release/mio_echo` shows the loop's rhythm: one `epoll_wait` returning a handful of events, then a `read`/`write` pair per ready socket, then the next `epoll_wait`. With `poll_echo`, note the size of the array passed to each `poll` call.

**Count threads and memory.** `ps -M -p <pid>` (macOS) / `ps -T -p <pid>` (Linux) should show exactly one thread no matter how many clients are connected. Compare its RSS with chapter 11's threaded server under the same `many_idle` load.

**Measure latency under load**, not just in isolation. The `poll` versus kqueue difference was invisible with no idle connections (0.034 vs 0.044 ms) and decisive with 2,000. Benchmarks that only test the empty case miss exactly the behavior that matters in production.

## 9. Break It

### Read once per edge

`mio_echo --read-once` reads a single 16-byte chunk per readable event instead of reading until `WouldBlock`:

```console
$ target/release/mio_echo 127.0.0.1:7270 --read-once &
$ target/release/probe send100 127.0.0.1:7270
send100: sent 100 bytes, got 16 back
```

![100 bytes arrive; the handler reads 16 per event](../diagrams/ch15-edge-level.svg)

The client's 100 bytes produced one edge: "this socket became readable". The handler read 16 bytes and went back to waiting. The other 84 bytes are still in the kernel's receive buffer, but the socket didn't *become* readable again (it never stopped being readable), so no new event comes. The connection hangs until the client happens to send more. With level-triggered `poll`, the same handler would just be called again on the next round.

A subtlety: an earlier version of `mio_echo` called `reregister` after *every* event, and the bug didn't show, because re-registering re-arms the edge. Re-registering only when the interest actually changes (as the final version does) saves a system call per event, and makes the bug visible. Correct edge-triggered code must not depend on accidental re-arming: always read, write, and accept until `WouldBlock`.

### Block inside the loop

`mio_echo --slow` sleeps for one second whenever a socket is readable, standing in for any blocking call: a synchronous disk read, a lock, a slow computation. Three clients ping at once:

```console
$ target/release/mio_echo 127.0.0.1:7262 --slow &
$ target/release/probe ping … & target/release/probe ping … & target/release/probe ping …
ping: echo after 1002 ms
ping: no echo after 2001 ms (WouldBlock)
ping: no echo after 2001 ms (WouldBlock)
```

The first client waited for its own one-second stall; the other two waited behind it, and gave up. With one thread there's no "other thread" to pick up the slack. In a real server this looks like latency spikes affecting every client whenever any one request does something slow.

### Treat EOF as "close now"

Section 6's bug, reproducible by reverting the `eof` field: `printf 'hi' | nc -w 1 127.0.0.1 7240` prints nothing. The request arrived, the echo was computed, and it was dropped because the peer had (correctly) half-closed its sending side.

## 10. Improve It

**Read, write and accept until `WouldBlock`.** It's correct for both level- and edge-triggered readiness, so it's the only habit you need.

**Keep explicit, small per-connection state.** Input buffer, output buffer, protocol state (for `rkv`: "reading header", "reading body", "writing reply"), and an EOF flag. Register for writability only while output is pending; otherwise the loop wakes up constantly for sockets that are always writable.

**Move blocking work off the loop.** Disk I/O, CPU-heavy work and calls into blocking libraries go to a thread pool (chapter 13); the result comes back to the loop through a channel plus a wake-up (`mio::Waker`). Tokio's `spawn_blocking` (chapter 17), which `rkv` uses for every engine call that may `fsync`, is exactly this.

**Bound the work per event.** Read at most N bytes or N messages from one connection per round, then move on, so one fast sender can't starve the rest.

**Use the scalable API.** kqueue/epoll (via `mio`) rather than `poll` or `select` for anything beyond a few dozen connections: the measurements in section 6 show why.

**Recognize what's still painful.** Even this tiny echo server needed manual buffering, interest management, and an EOF state. For `rkv`'s protocol (header, body, engine call, reply), the state machine grows quickly, and every connection's logic is chopped into callbacks. Chapter 16 shows how Rust's `async fn` lets the compiler write these state machines for you: code that *looks* like chapter 11's blocking server and *runs* like this event loop.

## 11. Exercises

1. Run `poll_echo` and `mio_echo` with 10,000 idle connections (raise `ulimit -n` if needed). How do memory and per-request latency compare with chapter 11's threaded server?
2. Add an idle timeout to `mio_echo`: close connections with no activity for 30 seconds. Where do you store the deadline, and how does `poll.poll`'s timeout argument help?
3. Add a `max_out` limit: if a connection's output buffer exceeds 1 MiB (a client that sends but never reads), stop reading from it until the buffer drains. Test with a client that writes forever and never reads.
4. Change `poll_echo`'s handler to read at most one 4 KiB chunk per event. Does it still work? Why, when the same change broke `mio_echo`?
5. Implement the `rkv` protocol (from chapter 12) on top of `mio_echo`: replace the echo with `parse_frame` and a `HashMap` store. What does each connection's state need to hold now?
6. Fix `--slow` properly: send the slow work to a worker thread over a channel, and have the worker wake the loop with `mio::Waker` when the result is ready.
7. Run `mio_echo` under `strace -c` (Linux) or `dtruss -c` with 100 active clients. What fraction of system calls are `epoll_wait`/`kevent` versus `read`/`write`?

## 12. Checkpoint

You should now be able to answer:

- What does a non-blocking socket do when it can't make progress, and why does an event loop need every socket non-blocking?
- What must a connection's state hold when it no longer has a thread and a stack?
- Why does a server on `poll` slow down as idle connections accumulate, while one on kqueue/epoll doesn't?
- What is the difference between level-triggered and edge-triggered readiness, and what bug does edge-triggering invite?
- Why did the first version of `poll_echo` lose the echo when the client half-closed?
- Why does one blocking call in the loop affect every client?
- What makes event-driven code harder to write than chapter 11's blocking server, and what will chapter 16 do about it?

Next, [chapter 16](16-futures-building-a-tiny-async-runtime.md) builds a tiny async runtime on top of this event loop, and shows what `async`, `await`, `Future`, `Waker` and `Pin` really are.
