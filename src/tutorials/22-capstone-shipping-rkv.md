# 22. Capstone: Shipping `rkv`

## 1. Why This Exists

Twenty-one chapters built `rkv` piece by piece:

- a protocol (chapter 12)
- a blocking server, then an async one (chapters 11 and 17)
- two crash-safe storage engines (chapters 18 and 19)
- a test suite that fuzzes, injects faults and simulates power loss (chapter 20)
- group commit (chapter 21)

It works on the machine it was written on, run by the person who wrote it.

*Shipping* means it works for someone else, on a machine you've never seen, at a time you're asleep. That person needs answers to questions the code so far ignores:

- What is it doing right now?
- How do I configure it, and what happens if I get the configuration wrong?
- How do I start it, stop it and restart it with a supervisor?
- What does it promise, and where are its limits?

This chapter answers each with something concrete:

- tracing and metrics
- validated configuration
- a choice of engine
- a 3 MB container image, a sandboxed systemd unit and a launchd agent
- a final round of load, crash and profile tests
- a written design review that states what `rkv` guarantees and what it doesn't

## 2. Mental Model

A service has a **contract with its environment**, and most production incidents are a broken clause:

| Phase | Clause |
|---|---|
| start | Read configuration, validate *all* of it, and fail at once with a clear message. Open the data, then announce readiness. |
| run | Say what you're doing (logs), let others measure you (metrics), and respect resource limits. |
| stop | On `SIGTERM`, stop accepting, finish what's in flight, and exit before the supervisor loses patience and sends `SIGKILL`. |
| state | Keep all of it in one place the operator knows about, and never reinterpret it silently. |

![rkv as shipped: every part, and the chapter that built it](../diagrams/ch22-architecture.svg)

Observability comes in three kinds, which answer different questions:

- **Logs** say *what happened*: discrete events with context, such as "opened", "connection error from 10.0.0.7" or "shutdown requested".
- **Metrics** say *how much and how often*: cheap aggregate numbers, such as requests by operation, a latency histogram and fsyncs per second. You scrape them, graph them and alert on them.
- **Traces**, or spans, say *which request was where*. They attach context, like the connection's peer address, to every event inside a unit of work.

## 3. The Raw Interface

| Need | Interface |
|---|---|
| structured logs and spans | `tracing`: `info!(key = value, "msg")`, `info_span!("conn", %peer)`, `.instrument(span)` on a future; `tracing-subscriber` formats them and filters by `RUST_LOG` |
| metrics | atomics (chapter 14) rendered in the Prometheus text format: `# TYPE name counter` then `name{label="x"} 42`, served over HTTP |
| configuration | flags, then `RKV_*` environment variables, then defaults |
| engine choice | `rkv::store::Store`, an enum over the two engines |
| static binary | the `*-linux-musl` targets: musl libc is linked in, with no dynamic loader needed |
| container | a multi-stage `Dockerfile`: build in `rust:alpine`, run `FROM scratch` |
| supervisors | systemd units (`DynamicUser=`, `StateDirectory=`, sandboxing directives); launchd property lists (`KeepAlive`, `ExitTimeOut`) |

`rkv serve` now takes:

```text
rkv serve [--dir DIR] [--addr ADDR] [--engine bitcask|sorted] [--metrics-addr ADDR]
          [--max-connections N] [--idle-timeout SECS] [--shutdown-grace SECS]
          [--no-sync] [--no-group-commit] [--blocking]
```

Every flag can also come from the environment (`--idle-timeout 30` is `RKV_IDLE_TIMEOUT=30`), which is how containers and systemd usually pass settings. Log verbosity comes from `RUST_LOG`.

## 4. Small Example

### Choosing an engine without losing data

The server talks to a `Store`, which is one of the two engines:

```rust,ignore
{{#include ../../code/rkv/src/store.rs:store}}
```

There are two choices worth explaining here.

**Why an enum, not a trait object?** There are exactly two engines, and they differ in places a trait would hide. Only Bitcask has group commit, and their statistics are different shapes. With an enum, every method is a `match`, and adding a third engine makes the compiler list every place that needs a decision.

**`open` never reformats.** The engine is detected from the files in the directory. Asking for the other engine is an error, not a fresh empty database sitting next to the old files:

```console
$ rkv serve --dir target/ch22-dbg --engine sorted
2026-11-29T07:35:14.281736Z ERROR rkv: fatal error=target/ch22-dbg holds a Bitcask database, not Sorted
```

An end-to-end test (`opening_with_the_wrong_engine_is_refused`) keeps it that way.

### Configuration that fails at startup

```rust,ignore
{{#include ../../code/rkv/src/main.rs:config}}
```

Every value is parsed and checked before anything opens: unknown flags, a misspelled engine, a timeout of "soon", zero connections. The parser takes the environment as a function, so tests can give it a fake one:

```rust,ignore
#[test]
fn bad_values_fail_at_startup() {
    assert!(args(&["serve", "--engine", "btree"], &[]).unwrap_err().contains("--engine"));
    assert!(args(&["serve", "--idle-timeout", "soon"], &[]).unwrap_err().contains("--idle-timeout"));
    assert!(args(&["serve", "--max-connections", "0"], &[]).is_err());
    assert!(args(&["serve", "--verbose", "1"], &[]).unwrap_err().contains("unknown flag"));
    assert!(args(&[], &[("RKV_MAX_CONNECTIONS", "lots")]).is_err());
}
```

A misconfigured service that refuses to start gets noticed during a deploy. One that starts with a silently ignored setting gets noticed during an incident.

## 5. Build and Run

### Metrics and logs

```rust,ignore
{{#include ../../code/rkv/src/metrics.rs:histogram}}
```

Each request records its operation, any error and its latency in `respond`:

```rust,ignore
{{#include ../../code/rkv/src/server.rs:respond}}
```

The endpoint is just enough HTTP/1.0 for Prometheus, `curl`, and Kubernetes probes. It reads the request head with a size limit and a time limit, then writes the page:

```rust,ignore
{{#include ../../code/rkv/src/server.rs:metrics_endpoint}}
```

```console
$ rkv serve --dir data --metrics-addr 127.0.0.1:9090
2026-11-29T07:26:34.094091Z  INFO rkv: opened dir=data store=bitcask Stats { keys: 0, ... } sync=true group_commit=true
2026-11-29T07:26:34.094370Z  INFO rkv: metrics endpoint addr=127.0.0.1:9090
2026-11-29T07:26:34.094409Z  INFO rkv: listening addr=127.0.0.1:7878

$ curl -s localhost:9090/metrics | grep -E '^rkv_(requests|group_commit)'
rkv_group_commit_writes_total 22528
rkv_group_commit_syncs_total 702
rkv_requests_total{op="get"} 0
rkv_requests_total{op="set"} 22464
...
```

Writes per sync is the number that matters for group commit. You get it from the scrapes rather than from the server: between two scrapes of a 64-client load, there were 9,407 writes and 293 syncs, so 32 writes per fsync, which matches chapter 21.

Logs go to stderr, as plain text whenever stderr isn't a terminal:

```rust,ignore
{{#include ../../code/rkv/src/main.rs:tracing_init}}
```

Each connection's task runs inside `info_span!("conn", %peer)`, so `RUST_LOG=debug` shows every event with its peer attached, including events emitted after an `.await` resumes the task on another worker thread:

```text
DEBUG conn{peer=127.0.0.1:59791}: rkv::server: accepted
DEBUG conn{peer=127.0.0.1:59791}: rkv::server: request op="set" us=3073
DEBUG conn{peer=127.0.0.1:59792}: rkv::server: accepted
DEBUG conn{peer=127.0.0.1:59792}: rkv::server: request op="get" us=48
```

The `SET` (3 ms: one fsync) ran on a blocking-pool thread, not in the connection task. A span is attached to a *future*, and the closure given to `spawn_blocking` isn't one, so `async_conn` carries the span across by hand:

```rust,ignore
let span = tracing::Span::current(); // keep `conn{peer}` on the blocking thread
tokio::task::spawn_blocking(move || span.in_scope(|| respond(&engine, &metrics, &body)))
```

### A 3 MB container

```dockerfile
{{#include ../../code/rkv/packaging/Dockerfile:dockerfile}}
```

```console
$ docker build -f rkv/packaging/Dockerfile -t rkv:dev .
$ docker images rkv:dev
rkv:dev 3.05MB
$ docker run -d --name rkv -p 7878:7878 -p 9090:9090 -v rkvdata:/data rkv:dev
$ rkv set greeting hello && rkv get greeting
hello
$ time docker stop rkv
0.16 s
$ docker rm rkv && docker run -d --name rkv -p 7878:7878 -v rkvdata:/data rkv:dev
$ rkv get greeting
hello
```

The image holds one file: a 2.1 MB statically linked binary (`file` reports `ELF 64-bit LSB executable, ARM aarch64, statically linked`), plus an empty data directory owned by an unprivileged user.

![From source to a running service](../diagrams/ch22-packaging.svg)

### A sandboxed systemd service

```ini
{{#include ../../code/rkv/packaging/rkv.service:unit}}
```

I checked the unit in a Debian container, first statically, then by running it:

- **Static check.** `systemd-analyze verify` passes. `systemd-analyze security` rated the first draft 5.3 ("MEDIUM"). With the directives from `ProtectKernelModules` onward, it rates 1.1 ("OK"). The remaining findings are things a network server needs: internet sockets and the host's network.
- **Running check.** Under real systemd, in a privileged container, the service started, answered `SET` and `GET`, served metrics, and kept its data in `/var/lib/private/rkv` (mode `0700`, owned by the dynamic user) across a `systemctl restart`. `systemctl stop` then logged `Deactivated successfully`.

That run matters. `SystemCallFilter=` blocks system calls with seccomp, and a filter that forbids something Tokio needs would only show up when the server starts.

On macOS, `packaging/local.rkv.plist` does the same job for launchd (`plutil -lint` passes). `KeepAlive` with `SuccessfulExit = false` restarts `rkv` after a crash but not after a clean stop.

## 6. What the Machine Did

**A static binary has no dynamic loader.** A normal Linux executable names an interpreter, `ld-linux`, which loads `libc.so` and resolves symbols at startup. A musl static binary contains its own libc, so the kernel jumps straight to its entry point. That's what makes `FROM scratch` possible: no shell, no package manager, no libc, nothing to patch except `rkv` itself.

The costs are a larger binary, since libc is inside it, and musl's allocator, which is slower than glibc's for allocation-heavy work. You can link a faster one with `#[global_allocator]` (chapter 21).

**PID 1 and signals.** In a container, `rkv` is process 1. The kernel never delivers a signal to PID 1 unless the process has installed a handler for it, so a server without a `SIGTERM` handler ignores `docker stop`, and after 10 seconds Docker sends `SIGKILL`. `rkv` installs one (chapter 17), which is why `docker stop` took 0.16 s.

**What the systemd sandbox does in the kernel.** Each directive maps onto a kernel mechanism:

- `DynamicUser` allocates a fresh UID for the service.
- `ProtectSystem=strict` remounts the whole file system read-only in the service's mount namespace, except the state directory.
- `PrivateDevices` replaces `/dev` with a minimal one.
- `SystemCallFilter=@system-service ~@privileged @resources` installs a seccomp-BPF program that kills the process on any system call outside the allowed set.
- `MemoryDenyWriteExecute` forbids memory that is both writable and executable. That's free for a Rust program, which never generates code at run time.

**What a disabled log line costs.** `debug!` expands to a static *callsite*. The first time it runs, `tracing` asks the subscriber whether that callsite is enabled, and caches the answer. After that, a disabled event costs one load and a branch: the arguments aren't evaluated or formatted.

Enabled events cost real work. They're formatted, written to stderr, and serialized on stderr's lock. Measured with 64 clients and `--no-sync`:

| Logging | `SET`s/s | `GET`s/s |
|---|---|---|
| `info` (default: no per-request events) | 97,707 | 180,465 |
| `debug` (one line per request, to `/dev/null`) | 94,177 | 164,719 |

That's 4–9% slower with the cheapest possible sink. A terminal or a file would cost more. Even at 165,000 lines per second, the logs run at roughly 16 MB/s. Per-request logs belong at `debug`. Per-request *numbers* belong in metrics, which cost a few relaxed atomic adds: throughput at `info` is the same as chapter 21's before the metrics existed.

## 7. What the Compiler Proved

**Exhaustive matches on `Store`.** Every method that dispatches to an engine is a `match` with no `_ =>` arm. Add a third engine, and the compiler lists every place that needs a decision: `get`, `compact`, `group_commit_counts`, `describe`, and the rest. With a trait object, it would only flag methods that lack a default implementation.

**Metrics are `Sync` without locks.** `Metrics` is shared by every connection task and the metrics endpoint through an `Arc`. It's `Sync` because it contains only atomics. A plain `u64` couldn't be incremented through the shared reference at all, and a `Cell<u64>` would make `Metrics` non-`Sync`, so the `spawn` calls wouldn't compile. Using `Relaxed` ordering is a deliberate choice (chapter 14): each counter is independent, and a scrape that sees `requests` one ahead of `latency_count` is still a correct snapshot of a moving system.

**Spans follow futures, not threads.** `.instrument(span)` wraps the connection future: the span is entered every time the future is polled and exited when it returns `Pending`. A thread-local "current connection" would be wrong after the first `.await` moved the task to another worker. The type system can't check that a log line has the right context, but `Instrument` makes the right design the easy one.

**`'static` again.** `tokio::spawn(server::serve_metrics(listener, engine.clone(), metrics.clone()))` compiles only because every argument is owned. The endpoint can outlive `serve`'s stack frame, so it can't borrow from it. That's chapter 17's lesson, applied once more.

**What it can't prove:** that the shutdown grace (5 s) is shorter than the supervisor's patience (`TimeoutStopSec=15`, Docker's 10 s), that the seccomp filter allows every system call the binary makes, or that the image's `USER` can write to `/data`. Each of those was checked by running the thing.

## 8. Observe

The final round, on the machine every earlier number came from:

```console
$ cargo run --release -p ch21-perf --bin load -- --clients 1,64 --secs 3
                       Bitcask                          sorted
mode       clients   writes/s    p50 µs   p99 µs     writes/s    p50 µs   p99 µs
per-write        1        273      3914     4478          272      3957     4288
per-write       64        294    127888  1917181          289    130954  1490181
group           64       8177      7930     9383          298    126091  1443711
no-sync          1      50945        19       34        48941        19       38
no-sync         64      96251       650     1399        93667       634     1338
```

(The sorted engine is chosen with `RKV_ENGINE=sorted`.) The sorted engine ignores group commit, so its "group" row is per-write. That's known issue 3 in the review below.

Reads, with 64 clients over 10,000 keys:

- Bitcask: 173,326 `GET`s/s.
- Sorted: 189,030 `GET`s/s, because all 10,000 keys still fit in its memtable, so no file read is needed.

The crash and correctness checks:

| Check | Result |
|---|---|
| `load --kill`, Bitcask, 64 clients | 8,741 acknowledged, 0 lost |
| `load --kill`, sorted, 64 clients | 258 acknowledged (one fsync each), 0 lost |
| `crash_points` (chapter 20) | 635/635 cut points exact; 0 of 5,072 bit flips served wrong data; worst silent loss 1 write |
| simulator (chapter 20) | 10,000 seeds, 83,299 power cuts, 0 failures |
| `cargo test --workspace` | all pass, including 11 end-to-end tests against the real binary |

**A profile of the shipped configuration** (`sample` under 64-client durable load): 75 threads, and nearly every sample is a thread in `__psynch_cvwait`, waiting for the group-commit leader. What little runs is the leader's `F_FULLFSYNC` (`__fcntl`) and the event loop's `kevent`.

The latency histogram from `/metrics` says the same:

```text
rkv_request_duration_seconds_bucket{le="0.0025"} 0
rkv_request_duration_seconds_bucket{le="0.005"} 1477
rkv_request_duration_seconds_bucket{le="0.01"} 14976
rkv_request_duration_seconds_bucket{le="0.05"} 22464
```

No durable write finished in under 2.5 ms, because none can beat one drive flush. Most finished within two flushes. `rkv` is bound by the drive's flush latency, not by its own code. On this hardware, the only ways to more durable writes per second are larger groups (more concurrent clients) or a drive that flushes faster.

## 9. Break It

### Colors in the logs

Remove `.with_ansi(io::stderr().is_terminal())`. `tracing-subscriber` colors its output by default, and `docker logs` and `journalctl` then show this:

```text
[2m2026-11-29T07:26:34.094091Z[0m [32m INFO[0m [2mrkv[0m[2m:[0m opened [3mdir[0m[2m=[0m/data
```

That's what the first container build actually printed. It's harmless in a terminal, but a log aggregator stores the escape codes, and searching for `dir=/data` no longer matches. Behaviour that depends on where output goes has to be tested where the output goes.

### Count the wrong thing

The first version of the shutdown log reported `open = conns.len()`, the size of the connection `JoinSet`. With no clients connected, it said `open=1`. A `JoinSet` holds *finished* tasks until someone calls `join_next`, so its length isn't the number of open connections. It now reports the `active_connections` gauge, which each connection task decrements as it exits.

It's a small lie, but an operator deciding whether a drain is stuck would believe it. Make every number you expose mean what its name says.

### Lose the span

The first version of `async_conn` didn't carry the span into `spawn_blocking`. With `RUST_LOG=debug`, every `GET` was logged as `conn{peer=…}: request`, but every durable `SET` was logged with no peer at all, because it ran on a blocking-pool thread outside any span. In a production incident, those are exactly the requests you'd want to trace: the slow ones that wait for the disk. A span follows a future, not a thread, and the closure given to `spawn_blocking` isn't a future.

### Drop the WAL check

Chapter 20 found that one flipped bit could make Bitcask silently drop every record after it. It left the same flaw in the sorted engine's WAL replay as an exercise. That's now fixed the same way. Delete the `intact_record_after` check in `SortedEngine::open`, and `bit_flip_early_in_wal_is_an_error_not_a_torn_tail` fails: the engine opens happily, with nine acknowledged writes gone.

### Outlast the supervisor

Set `--shutdown-grace 30` under the systemd unit, which has `TimeoutStopSec=15`. Under normal load, nothing visible happens. `rkv` stops at the next request boundary, and connections drain in milliseconds (`docker stop` took 0.16 s), so the grace period is only an upper bound.

It matters when a request is slow. Picture an fsync stuck on a failing disk, or a huge `SCAN`. Then the drain waits, systemd's 15 seconds run out first, and `SIGKILL` arrives mid-request. Nothing acknowledged is lost (chapter 18's guarantee), but those clients see a reset connection instead of an answer, and the clean-shutdown log line never appears.

The rule is that the grace period must be shorter than every supervisor's stop timeout. It's an invariant that spans two files, and no compiler checks it, which is why the comment in the unit spells it out. Exercise 6 makes it visible.

## 10. Improve It

The design review is the last artifact of the book's engineering. It lives next to the code (`code/rkv/DESIGN.md`) and is reproduced here. Every claim in it points to a test or a measurement from an earlier chapter.

{{#include ../../code/rkv/DESIGN.md:review}}

The known issues are the natural next projects, roughly in order of operational risk:

1. **Online compaction**, so disk use stays bounded without downtime.
2. **An `RwLock`, or a concurrent index,** so reads stop waiting behind writes.
3. **Group commit for the sorted engine.**
4. **A repair command** for logs that were damaged without fsync.
5. **Replication**, the subject of appendix B and of the next book.

## 11. Exercises

1. Implement background compaction for Bitcask: copy live records into new segments *without* holding the engine lock (records appended meanwhile go to the active segment), then take the lock briefly to swap indexes and publish the `MANIFEST`. Write a test that runs the model-based test of chapter 19 while compaction loops in another thread.
2. Port group commit to the sorted engine. Where does the batch go: before the WAL, or into the memtable? What has to happen if a flush is triggered in the middle of a batch?
3. Add a `rkv_keys` gauge and a `rkv_disk_bytes` gauge to `/metrics`. Which engine can report the first cheaply? Plot `rkv_disk_bytes` during a long overwrite-heavy load test and show why exercise 1 matters.
4. Write a Prometheus alerting rule that fires when the p99 of `rkv_request_duration_seconds` exceeds 50 ms for 5 minutes. Generate the condition with `load` and confirm the rule's query returns it.
5. Replace the `FROM scratch` image with `gcr.io/distroless/static` and compare size and contents. Which one would you rather debug at 3 a.m., and why?
6. Add an artificial 20-second delay to `SET` (behind an environment variable), run the container with `--shutdown-grace 30` under Docker's default 10 s stop timeout, start a `SET`, and `docker stop` the container. What does the client see? What do the logs end with? Fix it two ways: in `docker run` (`--stop-timeout`), and by refusing to start when the grace period exceeds a configured supervisor limit.
7. Write a `rkv repair --dir DIR` command that finds the first damaged record in the newest segment, reports what an intact record after it contains, and, only with `--truncate`, cuts the log there. What should it refuse to do without a human's confirmation?

## 12. Checkpoint

You should now be able to answer:

- What are the four phases of a service's contract with its environment, and which clause does each of these violate: a silently ignored setting, a missing `SIGTERM` handler under Docker, a grace period longer than `TimeoutStopSec`?
- What do logs, metrics and spans each answer? Why are per-request numbers metrics and not log lines? What did per-request debug logging cost?
- Why does `rkv` use an enum for its engines, and why does `Store::open` refuse instead of reformatting?
- What makes a `FROM scratch` image possible, and what does PID 1 have to do differently?
- Name four systemd sandboxing directives and the kernel mechanism behind each. Why did the unit need to be *run*, not just verified?
- What did the final profile and latency histogram show about where `rkv`'s time goes, and what would it take to go faster?
- Which of `rkv`'s guarantees are backed by which tests, and which risks remain?

---

That's the book. You started with a process asking the kernel for a page of memory. You end with a durable, concurrent, observable key-value server that has been fuzzed, crash-tested, simulated through 83,000 power cuts, profiled down to the drive's flush latency, and packaged into 3 MB.

More useful than any single piece is the method you used throughout:

- Find out what the machine really does.
- Write down what the code promises.
- Break it on purpose to see if the promise holds.
- Measure before believing.

The appendices follow: a Rust refresher, replication as a stretch goal, completion-based I/O with `io_uring`, and a reading list.
