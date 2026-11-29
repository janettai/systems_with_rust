# Systems Programming and Engineering from First Principles in Rust

This is a 22-chapter laboratory course about the boundary between a Rust program and its operating system, and about the engineering it takes to build software on that boundary that holds up in production. We begin with processes, memory, and bytes, then build files, pipes, sockets, protocols, concurrency, and durable storage into `rkv`: a small, async, crash-safe key-value server that is tested, profiled, and observable.

This is not a general Rust course or a reference for the Unix API. Each chapter follows the same rhythm:

```text
problem -> machine model -> raw interface -> tiny implementation
        -> observe -> break -> improve -> abstraction
```

The recurring questions are: Which bytes exist? Who owns this resource? What can block? What did the compiler prove, and what is still my job? What survives a crash?

## Prerequisites

You should know basic Rust: ownership and borrowing, structs and enums, traits and generics, `Result` and `?`, modules, and Cargo. Most of *The Rust Programming Language* is enough; Appendix A summarizes the subset this book relies on. No systems background is assumed.

The measurements in this book were made on macOS (an Apple M5 laptop), and each chapter notes where Linux behaves differently; the container, `systemd` and `io_uring` experiments ran on Linux in a VM. Everything builds and runs on both. You need a recent stable Rust toolchain (the exact version is pinned in `code/rust-toolchain.toml`). Useful observation tools include `strace` on Linux (`dtruss` on macOS), `lsof`, `ss`, `nc`, `hyperfine`, and `perf` or Instruments.

## Companion code

Every listing in the book compiles. The listings live in the Cargo workspace under `code/`, with one crate per chapter plus `code/rkv`, the capstone that grows across the book:

```console
$ cd code
$ cargo test --workspace
```

## Read as an mdBook

```console
$ cargo install mdbook
$ mdbook serve --open
```

Or build static HTML into `book/` with `mdbook build`. `SUMMARY.md` defines chapter order.

## Destination

```text
                 framed binary protocol over TCP
 clients ───────────────────────────────────────────┐
                                                    v
                                     ┌────────────────────────────┐
                                     │  rkv server (async, Tokio) │
                                     │  graceful shutdown, limits │
                                     │  group commit              │
                                     └─────────────┬──────────────┘
                     tracing + metrics             │
                   <───────────────────────────────┤
                                                   v
                         one storage engine, chosen at startup:
                ┌──────────────────────────┐  ┌──────────────────────────┐
                │ Bitcask                  │  │ sorted (LSM)             │
                │  append-only log         │  │  WAL + memtable          │
                │  + in-memory index       │  │  + sorted segments       │
                └──────────────────────────┘  └──────────────────────────┘
                     both: checksums, crash recovery, compaction
```

`rkv` accepts `GET`, `SET`, `DELETE`, and `SCAN`, serves many clients concurrently, survives `kill -9` and torn writes, applies backpressure, shuts down cleanly, and reports what it is doing. It stays small enough that every descriptor, copy, lock, and fsync can be located in the code.

## The path

Chapters 1–5 establish the machine model and the Rust tools for describing it: memory layout, ownership as resource management, borrowed buffers, and errors at the system boundary. Chapters 6–8 cover files, buffered I/O, processes, pipes, and signals. Chapters 9–10 cross into `unsafe` code and C. Chapters 11–12 turn TCP byte streams into a typed protocol. Chapters 13–17 go from threads and atomics through a hand-built event loop and async runtime to Tokio. Chapters 18–19 add durability and a log-structured storage engine. Chapters 20–22 test, profile, and ship the finished system. The appendices refresh the Rust the book uses, replicate `rkv` across machines, measure `io_uring`, and suggest what to read next.

Do the experiments. A stalled client, a forgotten pipe end, a one-byte buffer, a cancelled future, or a truncated log record teaches more than another page of API definitions.
