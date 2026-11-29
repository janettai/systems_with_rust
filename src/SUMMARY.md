# Summary

[Systems Programming and Engineering from First Principles in Rust](README.md)

# Part I: The Machine and the Language Boundary

- [1. Programs, Processes, and the OS](tutorials/01-programs-processes-and-the-os.md)
- [2. Memory: Stack, Heap, and Layout](tutorials/02-memory-stack-heap-and-layout.md)
- [3. Ownership as Resource Management](tutorials/03-ownership-as-resource-management.md)
- [4. Borrowing, Slices, and Buffers](tutorials/04-borrowing-slices-and-buffers.md)
- [5. Errors at the System Boundary](tutorials/05-errors-at-the-system-boundary.md)

# Part II: Files, Processes, and IPC

- [6. File Descriptors and Files](tutorials/06-file-descriptors-and-files.md)
- [7. Building `cat`: Buffering and Syscall Cost](tutorials/07-building-cat-buffering-and-syscall-cost.md)
- [8. Processes, Pipes, and Signals](tutorials/08-processes-pipes-and-signals.md)

# Part III: `unsafe` and the Foreign Boundary

- [9. `unsafe` Rust and Raw Pointers](tutorials/09-unsafe-rust-and-raw-pointers.md)
- [10. FFI: Calling C and Being Called by C](tutorials/10-ffi-calling-c-and-being-called-by-c.md)

# Part IV: Networking and Protocols

- [11. TCP Sockets and a Blocking Server](tutorials/11-tcp-sockets-and-a-blocking-server.md)
- [12. Protocols, Framing, and Encoding](tutorials/12-protocols-framing-and-encoding.md)

# Part V: Concurrency

- [13. Threads, `Send`, and `Sync`](tutorials/13-threads-send-and-sync.md)
- [14. Locks, Atomics, and Memory Ordering](tutorials/14-locks-atomics-and-memory-ordering.md)
- [15. Event-Driven I/O from Scratch](tutorials/15-event-driven-io-from-scratch.md)
- [16. Futures: Building a Tiny Async Runtime](tutorials/16-futures-building-a-tiny-async-runtime.md)
- [17. Async in Practice with Tokio](tutorials/17-async-in-practice-with-tokio.md)

# Part VI: Storage and Durability

- [18. Durable Writes, WALs, and Crash Recovery](tutorials/18-durable-writes-wals-and-crash-recovery.md)
- [19. A Log-Structured Storage Engine](tutorials/19-a-log-structured-storage-engine.md)

# Part VII: Engineering the System

- [20. Testing Systems Code](tutorials/20-testing-systems-code.md)
- [21. Performance and Allocators](tutorials/21-performance-and-allocators.md)
- [22. Capstone: Shipping `rkv`](tutorials/22-capstone-shipping-rkv.md)

# Appendices

- [A. Rust Refresher for Systems Readers](appendices/a-rust-refresher-for-systems-readers.md)
- [B. Stretch Goal: Replicating `rkv`](appendices/b-stretch-goal-replicating-rkv.md)
- [C. io_uring and Completion-Based I/O](appendices/c-io-uring-and-completion-based-io.md)
- [D. Reading List](appendices/d-reading-list.md)
