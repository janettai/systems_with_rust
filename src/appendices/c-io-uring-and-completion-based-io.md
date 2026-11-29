# C. io_uring and Completion-Based I/O

Chapters 15–17 built everything on **readiness**: ask the kernel to say when a descriptor *can* be read, then make the read yourself. Linux's `io_uring` (kernel 5.1, 2019) is a different model, **completion**. You tell the kernel *what* to read and *into which buffer*, and it tells you when it's done.

This appendix covers what that changes, measures it (on Linux, since macOS has no `io_uring`), and explains why it makes async Rust's buffer ownership harder than anything in chapter 16. The code is in `code/appc-uring`.

## Two rings

![Readiness (chapter 15) vs completion (io_uring)](../diagrams/appc-models.svg)

An `io_uring` instance is two ring buffers in memory shared between your process and the kernel:

- **The submission queue (SQ).** You write entries ("read 4096 bytes from fd 3 at offset 8192 into this address"), then tell the kernel how many with one system call, `io_uring_enter`. In polling mode (`SQPOLL`), a kernel thread watches the ring, so you don't need even that.
- **The completion queue (CQ).** The kernel writes one entry per finished operation, carrying your `user_data` tag and the result (bytes transferred, or `-errno`). You read completions straight from memory, with no system call.

Two things follow:

1. **Batching.** One `io_uring_enter` can submit hundreds of operations and wait for hundreds of completions.
2. **Uniformity.** Regular files, which `epoll` can't make non-blocking (a file is always "ready", and the read blocks anyway), get the same asynchronous interface as sockets. That's why Tokio sends file I/O to `spawn_blocking` (chapter 17), and why `io_uring` was built.

## Submitting reads

```rust,ignore
{{#include ../../code/appc-uring/src/main.rs:uring}}
```

The `unsafe` is the heart of the matter. `push` is an `unsafe fn` in the `io-uring` crate, because after it returns, **the kernel holds a raw pointer into `bufs[i]`** and will write through it at some later moment. The compiler can't see that borrow, so the code promises (chapter 9) that the buffer stays alive, unmoved and untouched until its completion is reaped.

Compare chapter 15's readiness loop. There, `read(fd, &mut buf)` borrowed the buffer for exactly the duration of one system call, a borrow the compiler checks.

## Measuring it

The experiment does 65,536 random 4 KiB reads from a 256 MiB file that's already in the page cache, so it measures system-call and dispatch overhead, not the disk. It runs `pread` in a loop, then `io_uring` at three queue depths. It ran in Linux 6.8 under Docker (colima, Apple M5 host), and each figure is the best of three runs.

**First result: Docker said no.**

```console
$ docker run --rm -v ...:/tmp/t rust:1.100-alpine /tmp/t/release/appc-uring
Error: Os { code: 1, kind: PermissionDenied, message: "Operation not permitted" }
```

Docker's default seccomp profile blocks the `io_uring` system calls, and so do many hardened environments and some cloud kernels. `io_uring` has been a rich source of kernel vulnerabilities. If you build on it, you need a fallback. The runs below use `--security-opt seccomp=unconfined`.

**Second result: it depends on the file system.**

| File system | `pread` loop | `io_uring` depth 1 | depth 32 | depth 256 |
|---|---|---|---|---|
| ext4 (Docker volume) | 492 ns | 570 ns | **414 ns** | 450 ns |
| overlayfs (container root) | 499 ns | 14,513 ns | 1,726 ns | 1,343 ns |
| tmpfs | 478 ns | 14,567 ns | 1,634 ns | 1,245 ns |
| kernel entries | 65,536 | 65,536 | 2,048 | 256 |

On ext4, batching cut kernel entries from 65,536 to 2,048 and made each read 16% faster than `pread`. That's a real gain, but a modest one, because a cached `pread` is already cheap.

On overlayfs and tmpfs, `io_uring` was up to **30 times slower**. The cause was visible in the thread list. Sampling the process's threads during the tmpfs run found a kernel worker, `iou-wrk-…`, in almost every sample. On ext4, none ever appeared.

When a file system can't promise a non-blocking read of cached data, `io_uring` doesn't risk blocking the submitting thread. It hands each read to a kernel worker thread (the *io-wq* pool), and that thread handoff costs about 14 µs. Chapter 21 measured the same effect in user space: a handoff can cost far more than the work it hands off.

The lesson repeats from chapter 21: **measure on the platform and file system you'll run on.** "io_uring is faster" is true for some workloads, on some file systems, on some kernels.

## Why completion-based I/O is hard in async Rust

Chapter 16's futures *borrow* their buffers:

```rust,ignore
let n = socket.read(&mut buf).await?;
```

Under readiness, that works, even with cancellation. The future touches `buf` only while it's being polled, and the actual `read` system call happens inside `poll`. If the future is dropped, it was never in the middle of a read, so nobody writes to `buf` afterwards.

Under completion, the read is in flight *in the kernel* between polls. If the future is dropped while the read is pending (a `select!` branch loses, a timeout fires, a connection task is aborted), the borrow on `buf` ends, but the kernel will still write into that memory when the read completes. That's a use-after-free that safe code can trigger. So completion-based runtimes can't accept `&mut [u8]`. They take the buffer **by value** and hand it back with the result:

```rust,ignore
// tokio-uring's File::read_at (simplified)
async fn read_at<T: IoBufMut>(&self, buf: T, pos: u64) -> (io::Result<usize>, T)
```

If the future is dropped mid-operation, the runtime keeps the buffer alive until the kernel's completion arrives, or submits a cancellation and waits for it. Ownership moves to whoever must outlive the operation, which is chapter 3's rule applied to the kernel.

The costs fall on the API design:

- The standard `AsyncRead` and `AsyncWrite` traits borrow, so `io_uring`-based runtimes (`tokio-uring`, `glommio`, `monoio`) have their own I/O traits, and libraries written for Tokio's traits don't plug in directly.
- Buffers get managed in pools, often registered with the kernel ahead of time ("fixed buffers"), so the kernel can skip page pinning on every operation.
- Thread-per-core designs are common, because a ring is usually owned by one thread.

## Would `rkv` benefit?

Here's an honest estimate from the measurements in this book:

| Path | Effect of `io_uring` |
|---|---|
| durable writes | about 8 ms per write under group commit, two drive flushes of about 4 ms each (chapters 21 and 22). `io_uring` can submit the write and the fsync together (`IOSQE_IO_LINK`), saving microseconds out of milliseconds. |
| cached `GET`s | about 16 µs per round trip for one client (61,867/s, chapter 21), mostly network stack, locks and handoffs. Saving a few hundred nanoseconds per `pread` is real, but second-order. |
| networking | batching `recv`/`send` across many connections cuts system calls the way pipelining does. This is where high-connection-count servers gain most. |

So for `rkv` as it stands, `io_uring` would be a large rewrite for a small gain. It pays off for servers doing many small I/Os per request on file systems that support it. Even then, measure before and after, and keep a fallback for the machines where it's blocked.

## Exercises

1. Run `appc-uring` on a Linux machine with a real NVMe drive. Drop the page cache first (`echo 3 > /proc/sys/vm/drop_caches`) and open the file with `O_DIRECT`. How do `pread` and depth-256 `io_uring` compare when every read goes to the device?
2. Add an `SQPOLL` variant (`IoUring::builder().setup_sqpoll(2000)`). How many kernel entries does it make? What does it cost in CPU while idle?
3. Write a group commit leader (chapter 21) that submits the batch's `write` and the `fsync` as two linked SQEs (`IO_LINK`) in one `io_uring_enter`. Measure the difference on ext4.
4. Show the cancellation hazard concretely: write a future that submits a read into a borrowed buffer, drop it before completion, reuse the buffer, and detect the kernel's late write. Then fix it by moving the buffer into the operation.
