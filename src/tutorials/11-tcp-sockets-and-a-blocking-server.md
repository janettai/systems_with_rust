# 11. TCP Sockets and a Blocking Server

## 1. Why This Exists

Everything so far has happened inside one machine. `rkv` has to serve clients over a network, and that means TCP: a reliable, ordered byte stream between two processes that may be on different continents. To your program a TCP connection looks a lot like a pipe (chapter 8): bytes in one end, bytes out the other. But it also has properties a pipe doesn't: a handshake, independent shutdown of each direction, a peer that can disappear, and a kernel that buffers on both sides.

This chapter builds the simplest possible servers (an echo server, then a tiny key-value store), first handling one client at a time and then one thread per client. Each step is measured, and each one shows a weakness that later chapters fix: how one silent client can freeze a server, why `connect` succeeds before the server is ready, how half-closing a connection works, and what a thousand threads actually cost.

## 2. Mental Model

A **socket** is a kernel object, reached through a file descriptor like everything else. A TCP server uses two kinds:

- A **listening socket** is bound to an address and port. It never carries data. The kernel completes incoming handshakes on its behalf and puts each finished connection in an **accept queue**.
- A **connection socket** is created for each accepted connection. It carries data in both directions, and the kernel keeps a **receive buffer** and a **send buffer** for it.

![What the kernel holds for a listening server](../diagrams/ch11-queues.svg)

Three consequences follow, and each matters later:

1. **`connect` can succeed before the server calls `accept`.** The kernels do the handshake. The connection then waits in the accept queue, and only `accept` hands it to the program.
2. **`write` succeeds once the bytes are in the local send buffer**, long before the peer reads them, or even if the peer never does.
3. **`read` blocks while the receive buffer is empty**, and returns 0 only when the peer has closed its sending side.

A connection is two independent byte streams, one per direction. Each side can close its sending direction separately, which sends a **FIN**: "no more data from me". That's a **half-close**: the other direction keeps working.

![A TCP connection's life, from both ends](../diagrams/ch11-lifecycle.svg)

TCP delivers bytes, not messages. Two `write`s of 5 bytes may arrive as one 10-byte `read`, or as reads of 3 and 7. A protocol on top of TCP must say where each message ends; chapter 12 is about exactly that.

## 3. The Raw Interface

```c
int socket(int domain, int type, int protocol);              // AF_INET, SOCK_STREAM, 0: a TCP socket
int bind(int fd, const struct sockaddr *addr, socklen_t len); // claim an address and port
int listen(int fd, int backlog);                              // become a listening socket
int accept(int fd, struct sockaddr *peer, socklen_t *len);    // take one finished connection: a new fd
int connect(int fd, const struct sockaddr *addr, socklen_t len); // client: start the handshake
int shutdown(int fd, int how);                                // SHUT_WR: send FIN, keep receiving
int setsockopt(int fd, int level, int opt, const void *val, socklen_t len); // TCP_NODELAY, SO_REUSEADDR, ...
```

`read`, `write`, and `close` work on sockets as on files. `std::net` wraps it all:

| C | `std::net` |
|---|---|
| `socket` + `bind` + `listen` | `TcpListener::bind(addr)` (also sets `SO_REUSEADDR`) |
| `accept` | `listener.accept()`, or `listener.incoming()` in a loop |
| `socket` + `connect` | `TcpStream::connect(addr)` |
| `shutdown(fd, SHUT_WR)` | `stream.shutdown(Shutdown::Write)` |
| `setsockopt(TCP_NODELAY)` | `stream.set_nodelay(true)` |
| `setsockopt(SO_RCVTIMEO)` | `stream.set_read_timeout(Some(d))` |
| `dup` | `stream.try_clone()` (one handle to read, one to write) |

`TcpStream` implements `Read` and `Write`, so everything from chapters 5 and 7 (`write_all`, `BufReader`, `BufWriter`) applies unchanged.

## 4. Small Example

An echo server: send back whatever arrives.

```rust,ignore
{{#include ../../code/ch11-tcp/src/bin/echo.rs:handle}}
```

```rust,ignore
{{#include ../../code/ch11-tcp/src/bin/echo.rs:main}}
```

`handle` is chapter 7's copy loop with a socket on both ends. `main` accepts connections forever, and either handles each one to completion before accepting the next, or (with `--threads`) gives each one its own thread.

## 5. Build and Run

```console
$ cargo run -q --release -p ch11-tcp --bin echo
listening on 127.0.0.1:7000 (one at a time)
```

In another terminal, use `nc` (netcat) as a client. Type lines; each comes back:

```console
$ nc 127.0.0.1 7000
hello
hello
^C
```

The server logs `[127.0.0.1:53923] connected` and then `closed` when `nc` exits. Each client connects from a different **ephemeral port** that the client's kernel picked; the four values (client address, client port, server address, server port) identify the connection.

## 6. What the Machine Did

`TcpListener::bind` made three system calls: `socket` to create the object, `bind` to claim port 7000 on the loopback address, and `listen` to make it a listening socket with an accept queue. Whatever backlog `std` requests, the kernel caps it at `somaxconn`, which is 128 on this machine. Then `incoming()` called `accept` in a loop, sleeping until a connection was ready.

When `nc` connected, the two kernels exchanged the three handshake packets. `nc`'s `connect` returned as soon as the handshake finished, and the server's kernel placed the connection in the accept queue. `accept` then returned a **new** descriptor for it. The listening socket stayed on descriptor 3, ready for the next client; the connection got descriptor 4.

Each line you typed became one `write` from `nc`. On the server, `read` woke up with those bytes, and `write_all` put them in the connection's send buffer. Nothing in this path waits for the other side to *read*: TCP's acknowledgments and retransmissions happen inside the kernels, below the API.

### Half-close

A client that has sent its whole request can say so, and keep listening for the reply:

```rust,ignore
{{#include ../../code/ch11-tcp/src/bin/probe.rs:halfclose}}
```

```console
$ target/release/probe half-close 127.0.0.1:7000
half-close: got "the whole request"
```

`shutdown(Write)` sent a FIN. The server's `read` returned 0, its loop ended, and `handle` returned, which dropped (closed) the socket and sent a FIN back. The client's `read_to_string` collected the echo and returned at that second FIN. This is how "send the request, then read until the server hangs up" protocols (like HTTP/1.0) mark the end of a request without a length field.

## 7. What the Compiler Proved

**Proved by the compiler:**

- **Every socket is closed exactly once.** `TcpStream` and `TcpListener` own their descriptors, so a connection is closed when `handle` returns, on every path, including `?` and panics.
- **Threads get only what they own.** `std::thread::spawn(move || handle(stream))` moves the `TcpStream` into the thread. The accept loop can't accidentally keep using it, and the thread can't outlive the data it borrows, because it borrows nothing.
- **Shared state is locked.** In the key-value server (section 10), `HashMap` lives behind `Arc<Mutex<...>>`; there's no way to touch it from two threads without the lock. Chapter 13 explains how the compiler knows.

**Not proved: still your job.**

- **That one client can't stall others.** A blocking `read` on a silent client compiles fine and freezes a single-threaded server (section 9).
- **That a `read` returns a whole message.** `read(&mut buf)` returns whatever has arrived, which may be part of a message or several messages.
- **That resources are bounded.** One thread per connection compiles happily for 10 or 10,000 clients.
- **That the peer is alive.** A peer that vanishes without closing (a cable pulled, a laptop closed) looks exactly like one that is slow. Only timeouts tell them apart.

## 8. Observe

**See sockets and their state.** `lsof -iTCP -P -n` lists TCP sockets with their state; `netstat -an -p tcp` (macOS) or `ss -tanp` (Linux) does too:

```console
$ lsof -iTCP:7000 -P -n
COMMAND   PID USER   FD   TYPE   DEVICE SIZE/OFF NODE NAME
echo    41210  you    3u  IPv4 …            0t0  TCP 127.0.0.1:7000 (LISTEN)
echo    41210  you    4u  IPv4 …            0t0  TCP 127.0.0.1:7000->127.0.0.1:53923 (ESTABLISHED)
nc      41222  you    3u  IPv4 …            0t0  TCP 127.0.0.1:53923->127.0.0.1:7000 (ESTABLISHED)
```

(Representative.) Descriptor 3 is the listener, descriptor 4 the connection: the picture in section 2. After a connection closes, the side that closed first keeps it in `TIME_WAIT` for up to a minute or two, so stray late packets can't be mistaken for a new connection on the same ports.

**Watch the packets.** `sudo tcpdump -i lo0 -n port 7000` (`lo` on Linux) prints every segment: the `[S]`, `[S.]`, `[.]` handshake, data segments flagged `[P.]`, and the `[F.]` FINs of each half-close.

**Count threads and memory.** `ps -M -p <pid>` (macOS) or `ps -T -p <pid>` (Linux) lists a process's threads; `ps -o rss= -p <pid>` shows its resident memory.

## 9. Break It

### One silent client

```rust,ignore
{{#include ../../code/ch11-tcp/src/bin/probe.rs:stall}}
```

Start the single-threaded echo server, connect a staller, then ping:

```console
$ target/release/echo 127.0.0.1:7100 &
$ target/release/probe stall 127.0.0.1:7100 &
staller: connected, now silent for 5s
$ target/release/probe ping 127.0.0.1:7100
ping: connect() returned after 0 ms
ping: no echo after 2001 ms (WouldBlock)
```

![One silent client: one thread vs a thread per connection](../diagrams/ch11-stalled.svg)

The server accepted the staller and is blocked in `read`, waiting for bytes that never come. The pinger's `connect` *succeeded instantly* (the kernel did the handshake and queued it), so from the client's side the server looks healthy, but nobody will `accept` its connection until the staller leaves. One idle client froze the whole server, and a monitoring check that only tests `connect` wouldn't notice.

With `--threads`, the same experiment gives `ping: echo after 0 ms`: the staller's thread blocks, harmlessly, and the pinger gets its own thread.

### Overflow the accept queue

Open 2,000 connections as fast as possible against the threaded server:

```console
$ target/release/many_idle 2000 127.0.0.1:7104
holding 1672 idle connections (328 failed)
```

The accept loop spawns a thread per connection, which takes time. Meanwhile new connections pile up in the accept queue, whose length is capped at 128 (`sysctl kern.ipc.somaxconn` on macOS, `net.core.somaxconn` on Linux). Once it was full, macOS refused new connections outright: 328 clients got `ECONNREFUSED` or `ECONNRESET`. (Linux usually drops the handshake packet instead, so the client retries and sees a delay rather than an error.) Pacing the clients (`--pace`) lets all 2,000 through.

### A thousand threads

With all 2,000 connected and idle:

```console
$ ps -M -p <echo pid> | tail -n +2 | wc -l
    2001
$ ps -o rss= -p <echo pid>
38912
$ vmmap -summary <echo pid> | grep '^Stack '
Stack     4.0G …
```

2,001 threads for 2,000 idle clients. Resident memory is only 38 MB, about 19 KiB per thread, because each stack touches only a few pages. But each thread reserved a 2 MiB stack, so 4 GB of address space is spoken for, every one of those threads is scheduled by the kernel, and every context switch between them costs a few microseconds. At 10,000 or 100,000 connections (common for real servers, most of them idle), thread-per-connection stops working. Chapters 15–17 replace it with one thread that waits on many sockets at once.

### Small writes and Nagle's algorithm

By default TCP uses **Nagle's algorithm**: if a small segment is already in flight and not yet acknowledged, hold further small writes until the acknowledgment arrives, then send them together. Combined with the receiver's **delayed ACKs** (wait up to tens of milliseconds before acknowledging, hoping to piggyback on a reply), a request written in two small pieces can stall:

```rust,ignore
{{#include ../../code/ch11-tcp/src/bin/probe.rs:nagle}}
```

```console
$ target/release/req_server 127.0.0.1:7102 &
$ target/release/probe nagle 127.0.0.1:7102
nodelay=false   0.051 ms per round trip
nodelay=true    0.030 ms per round trip
```

On macOS's loopback interface the difference is small (40% here), because loopback acknowledges almost immediately. On Linux, and across real networks where delayed ACKs are in force, the same write-write-read pattern has a well-known worst case of about 40 ms per round trip: a thousand times slower. Don't rely on the loopback result.

## 10. Improve It

**Set `TCP_NODELAY` on request/response connections**, and write each message with one `write_all` (build it in a buffer first, or use a `BufWriter` and `flush` once per message). Then Nagle has nothing to delay. `rkv` does both.

**Put timeouts on every blocking call that waits for a peer.** `set_read_timeout` turns "silent forever" into an error after a bound you choose. A server should time out idle connections; a client should time out unanswered requests.

**Bound the number of connections.** A thread-per-connection server should refuse (or queue) clients beyond a limit it can afford, rather than spawning without bound. Chapter 17's server uses a semaphore for this.

**Use one thread per connection only where it fits**: few clients, mostly busy, simple code. It's a perfectly good design for an internal tool. Here's a first key-value server built that way, with a line-based text protocol:

```rust,ignore
{{#include ../../code/ch11-tcp/src/bin/kv_line.rs:all}}
```

```console
$ printf 'SET lang rust\nGET lang\nGET nope\nDEL lang\nDEL lang\nHELLO\n' | nc -w 1 127.0.0.1 7001
OK
rust
(nil)
1
0
ERR expected GET k | SET k v | DEL k
```

Notice the lock scope: the reply is computed inside a block, so the `MutexGuard` is dropped *before* writing to the network. Holding a lock while waiting on a slow client would make every other client wait too.

This works, but the protocol is fragile: keys and values can't contain spaces or newlines, there's no way to send binary data, and a client that sends a 4 GB line makes the server buffer 4 GB. `rkv`'s blocking server (`code/rkv/src/server.rs`, `serve_blocking`) has the same thread-per-connection shape with a binary, length-prefixed protocol instead. Chapter 12 designs that protocol.

## 11. Exercises

1. Add a read timeout of 10 seconds to the echo server's `handle`. What does the staller experiment show now? What error kind does the timeout produce?
2. Run the echo server, connect with `nc`, then kill `nc` with `kill -9`. What does the server's `read` return? Now try unplugging (or, on a VM, suspending) the client instead. How long until the server notices?
3. Restart the echo server immediately after stopping it while a client is connected. Does `bind` succeed? Why (look at what `std` sets on listening sockets, and at `TIME_WAIT`)?
4. Write a client that sends 10 MB to the echo server without reading anything back. At what point does its `write_all` block, and why? (Hint: both sides' buffers.)
5. Change `kv_line` so a client can send `QUIT` to close its connection, and the server answers `BYE` before closing. Use half-close on the client side to read the final reply.
6. Make the threaded echo server refuse connections beyond 100 concurrent clients by replying `busy\n` and closing. Count live connections with an `Arc<AtomicUsize>` and decrement it with a guard type's `Drop`.
7. On Linux, rerun the Nagle experiment over loopback and over a real network (two machines, or a container). How large is the difference?

## 12. Checkpoint

You should now be able to answer:

- What is the difference between a listening socket and a connection socket? What does each one's descriptor refer to?
- Why does `connect` succeed before the server calls `accept`, and why did that make the stalled server look healthy?
- What does `write` returning `Ok` mean for a TCP socket? What does `read` returning 0 mean?
- What is a half-close, and how does a client use it to mark the end of a request?
- What happens when the accept queue is full?
- What does a thread per connection cost, in threads, memory, and address space, at 2,000 idle clients?
- What is Nagle's algorithm, when does it hurt, and what two things should a request/response protocol do about it?

Next, [chapter 12](12-protocols-framing-and-encoding.md) turns TCP's byte stream into messages: framing, parsing, and the binary protocol `rkv` speaks.
