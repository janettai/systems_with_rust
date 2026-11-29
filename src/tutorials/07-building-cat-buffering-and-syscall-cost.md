# 7. Building `cat`: Buffering and Syscall Cost

## 1. Why This Exists

`cat` is the smallest useful systems program: read bytes from somewhere, write them somewhere else, stop at the end. Every server, proxy, and database contains this loop. A request body is read from a socket, a value is written to a file, a file is streamed to a client.

The loop is easy to write correctly and surprisingly easy to write slowly. The difference between a fast and a slow version is almost never the language or the algorithm. It's **how many times the program crosses into the kernel**. This chapter builds `cat`, measures it across four orders of magnitude, and turns the measurements into rules you will use in every later chapter.

## 2. Mental Model

Each pass through a copy loop makes two system calls: `read` copies bytes from the kernel into your buffer, and `write` copies them from your buffer back into the kernel.

![One trip around the cat loop: two system calls, two copies](../diagrams/ch07-copy-path.svg)

Every system call has a **fixed cost**: switching into the kernel, checking arguments, finding the object behind the descriptor, and switching back. On this machine it's about half a microsecond. Then there's a **per-byte cost**: actually copying the data, which is very fast.

So the time to copy *N* bytes with a buffer of *B* bytes is roughly:

```text
time ≈ (N / B) × 2 × fixed_cost  +  N × per_byte_cost
         number of calls           bytes copied
```

With a small *B*, the first term dominates and the program spends its life entering and leaving the kernel. With a large *B*, the first term vanishes and you're limited by memory bandwidth. Choosing *B* is choosing which side of that curve you're on.

**Buffering** is the general technique of batching many small operations into a few large ones. A `BufReader` asks the kernel for 8 KiB at a time and hands it out in small pieces; a `BufWriter` collects small writes and passes them to the kernel 8 KiB at a time. Same bytes, far fewer trips.

## 3. The Raw Interface

The kernel side is the two calls from chapter 6:

```c
ssize_t read(int fd, void *buf, size_t count);   // 0 = end of file; may return less than count
ssize_t write(int fd, const void *buf, size_t count);  // may write less than count
```

Linux also has calls that copy between two descriptors without passing the data through user space at all: `sendfile` (file to socket), `splice` (via a pipe), and `copy_file_range` (file to file). macOS has `fcopyfile` and copy-on-write clones.

The Rust side:

```rust,ignore
Read::read(&mut self, buf: &mut [u8]) -> io::Result<usize>
Write::write_all(&mut self, buf: &[u8]) -> io::Result<()>   // loops on short writes (chapter 5)
io::copy(&mut reader, &mut writer) -> io::Result<u64>        // the whole loop, with specializations
BufReader::with_capacity(n, reader) / BufWriter::with_capacity(n, writer)  // default n = 8 KiB
io::stdout().lock()                                          // StdoutLock: take std's lock once
```

`io::copy` uses an 8 KiB buffer and, on Linux, switches to `copy_file_range`, `sendfile`, or `splice` automatically when both sides are file descriptors that support them.

## 4. Small Example

The heart of `cat`:

```rust
{{#include ../../code/ch07-cat/src/bin/rcat.rs:copy}}
```

Three details make it correct:

- **`Ok(0)` means end of file.** Nothing else does. A `read` that returns fewer bytes than the buffer holds is not EOF; it just means that's what was available.
- **Write `&buf[..n]`, not `&buf`.** Only the first `n` bytes were filled by this read. The rest is whatever the previous read left behind (section 9).
- **`write_all`, not `write`**, because `write` may accept less than you give it (chapter 5).

And a `main` that behaves like the real `cat`: any number of files, `-` for standard input, a buffer size you choose, keep going past a missing file, exit quietly when the reader goes away:

```rust,ignore
{{#include ../../code/ch07-cat/src/bin/rcat.rs:main}}
```

`rcat` writes to a `File` built on descriptor 1, not to `io::stdout()`, so that each `write_all` really is one `write` system call with nothing in between. `ManuallyDrop` stops that `File` from closing descriptor 1 when it goes away, since we don't own it.

## 5. Build and Run

```console
$ cargo build -q --release -p ch07-cat
$ echo hello | target/release/rcat
hello
$ target/release/rcat /etc/hosts /nope /etc/shells | wc -l
rcat: /nope: No such file or directory (os error 2)
      21
$ echo "${PIPESTATUS[0]}"
1
```

The missing file is reported on standard error (so it doesn't mix with the data), the other two files are still copied, and the exit status says something went wrong. That's the same contract as the real `cat`.

Now measure. Create a 256 MiB file, run it through `rcat` with different buffer sizes, and discard the output. `hyperfine` runs each command several times and reports the mean:

```console
$ head -c 268435456 /dev/urandom > big.bin
$ hyperfine -N --output=null 'target/release/rcat -b 4096 big.bin' 'target/release/rcat -b 65536 big.bin' …
```

![rcat throughput by buffer size](../diagrams/ch07-throughput.svg)

| buffer | system calls | wall time | of which kernel | time per call |
|---|---:|---:|---:|---:|
| 1 B (4 MiB file) | 8,388,608 | 3,985 ms | 3,308 ms | 475 ns |
| 16 B (4 MiB file) | 524,288 | 248 ms | 204 ms | 473 ns |
| 64 B | 8,388,608 | 4,058 ms | 3,360 ms | 484 ns |
| 512 B | 1,048,576 | 525 ms | 436 ms | 501 ns |
| 4 KiB | 131,072 | 78 ms | 66 ms | 597 ns |
| 16 KiB | 32,768 | 34 ms | 30 ms | 1,040 ns |
| 64 KiB | 8,192 | 18.5 ms | 16.5 ms | 2,256 ns |
| 256 KiB | 2,048 | 15.2 ms | 13.9 ms | 7,427 ns |
| 1 MiB | 512 | 14.9 ms | 13.7 ms | 29,154 ns |

(Apple M5, macOS, the file already in the page cache, output to `/dev/null`. The 1- and 16-byte runs used a 4 MiB file so they would finish in reasonable time.)

## 6. What the Machine Did

The table shows the formula from section 2 at work.

**Below about 4 KiB, time is set by the number of calls.** The "time per call" column is flat at about 475 ns, so total time is just calls × 475 ns. 8.4 million calls cost 4 seconds whether each moved 1 byte (from the small file) or 64 bytes (from the big one). Halving the buffer doubles the time. And nearly all of it is kernel time: the program spends 83% of its life entering and leaving the kernel.

**Above about 64 KiB, time is set by the bytes.** The number of calls keeps falling, but total time stops falling at about 15 ms. That's the cost of copying 256 MiB twice (into the buffer, out of it): about 17 GiB/s, roughly what this machine's memory system can do. The time per call grows because each call now moves a large chunk; the fixed cost is lost in the noise.

**In between is the knee.** Going from 4 KiB to 64 KiB is a 4× speedup; going from 64 KiB to 1 MiB adds only 20% more. That's why 64 KiB to 128 KiB is a common default for bulk copies: it's past the knee, and still small enough to fit comfortably in the CPU's caches. (`rcat` with 256 KiB or 1 MiB beats the system `cat` here; at 64 KiB it's about the same.)

The kernel time doesn't vanish even with huge buffers, because copying the bytes is itself done in the kernel: `read` copies from the page cache into your buffer, `write` copies to `/dev/null` (which discards them instantly). The "copy in" half is unavoidable as long as the data passes through user space. That's what `sendfile` and `copy_file_range` remove.

## 7. What the Compiler Proved

**Proved by the compiler:**

- **`read` can only write into memory you lent it**, and only up to `buf.len()`. A buffer overflow in the copy loop is impossible.
- **The data you write is initialized.** `&buf[..n]` is a slice of a `Vec<u8>` that was zero-filled when it was created. You can't accidentally send uninitialized memory (and leak whatever it contained) to a file or socket.
- **The `StdoutLock` you hold isn't shared.** While one part of the program holds the lock, no other thread can interleave writes into the middle of its output.

**Not proved: still your job.**

- **That you wrote `&buf[..n]` and not `&buf`.** Both are `&[u8]`. Section 9 shows the result.
- **That the buffer is a sensible size.** A 1-byte buffer and a 1 MiB buffer type-check identically; one is 1,000 times slower.
- **That buffered data is ever flushed.** A `BufWriter` dropped normally flushes, but ignores any error. A `BufWriter` skipped by `process::exit` never flushes (chapter 1).
- **That small writes are batched.** `println!` in a loop compiles to one system call per line, even when stdout is redirected to a file (section 9).

## 8. Observe

**Count system calls directly.** On Linux, `strace -c` prints a summary table of every system call and how long it took:

```console
$ strace -c target/release/rcat -b 4096 big.bin > /dev/null
% time     seconds  usecs/call     calls    errors syscall
------ ----------- ----------- --------- --------- ----------------
 52.11    0.041871           0     65537           read
 47.80    0.038411           0     65536           write
…
```

(Representative.) 65,537 reads: 65,536 that returned 4096 bytes each, plus the final one that returned 0.

**Count writes without `strace`.** On any platform, wrap a writer in a counter. Each call to `File::write` is one `write` system call, so counting calls to the wrapper counts system calls:

```rust,ignore
{{#include ../../code/ch07-cat/src/lib.rs:counting}}
```

**Separate user time from kernel time.** `hyperfine` reports both, and so does `/usr/bin/time -l` (macOS) or `/usr/bin/time -v` (Linux). When kernel ("system") time dominates, the fix is fewer system calls. When user time dominates, the fix is in your code.

**Benchmark honestly.** These numbers are for a file already in the page cache (it was just created). Reading from a cold disk would add device time and flatten the differences at large sizes. Writing to `/dev/null` makes `write` nearly free; writing to a real file or a pipe makes it more expensive. Always say what you measured.

## 9. Break It

### One byte at a time

`target/release/rcat -b 1` copies at 1 MiB/s, more than 16,000 times slower than `-b 1048576`. Every byte costs two trips into the kernel. This is what code that calls `read` or `write` on a raw `File` with tiny pieces does, and it's the most common performance bug in I/O code.

### Write the whole buffer

Change `dst.write_all(&buf[..n])` to `dst.write_all(buf)` and copy a 6-byte file:

```console
$ echo hello > small.txt
$ target/release/rcat small.txt | wc -c
   65536
```

64 KiB came out for 6 bytes in: "hello\n" followed by 65,530 zero bytes from the untouched rest of the buffer. With a reused buffer it would be worse: the tail would hold data from the *previous* file, which may be data the reader was never supposed to see.

### Many tiny writes

```rust,ignore
{{#include ../../code/ch07-cat/src/bin/small_writes.rs:all}}
```

```console
$ cargo run -q --release -p ch07-cat --bin small_writes
direct to File:   311105 write calls   435.1 ms
via BufWriter:       343 write calls     2.8 ms
file size: 2800000 bytes
```

![Many small writes vs one buffered write](../diagrams/ch07-bufwriter.svg)

One `writeln!` makes about three `write` calls (the number, the literal text, the newline): 311,105 system calls for 100,000 lines. The `BufWriter` turns that into 343 calls, about one per 8 KiB, and the program gets 155 times faster without changing a single line of the formatting code.

### `println!` in a loop

Rust's `stdout` is **line-buffered even when it isn't a terminal**. (C's `stdout` switches to full buffering when redirected; Rust's doesn't.) So `println!` in a loop is one system call per line, wherever the output goes:

```rust,ignore
{{#include ../../code/ch07-cat/src/bin/stdout_lines.rs:all}}
```

```console
$ hyperfine -N --output=out.txt 'target/release/stdout_lines println' 'target/release/stdout_lines bufwriter'
  println    1.308 s
  bufwriter  0.018 s    (73.9x faster)
```

A million lines written to a file: 1.3 seconds with `println!`, 18 milliseconds with a locked, buffered stdout.

### Lose the tail

```rust,ignore
{{#include ../../code/ch07-cat/src/bin/lost_tail.rs:all}}
```

```console
$ cargo run -q -p ch07-cat --bin lost_tail -- exit; wc -l < $TMPDIR/ch07-lost.txt
     754
$ cargo run -q -p ch07-cat --bin lost_tail -- flush
lines on disk: 1000
```

With `exit`, 754 of 1,000 lines made it: the ones in buffers that filled up and were written along the way. The final partial buffer was still in memory when the process ended. Chapter 1's rule again, now with a number on it.

## 10. Improve It

**Buffer every small read and write.** Wrap a `File` or `TcpStream` in `BufReader`/`BufWriter` whenever your code does many small operations (reading lines, writing formatted records). Use `with_capacity` to go beyond the 8 KiB default when you know the data is bulky.

**Use big buffers for bulk copies.** For moving large amounts of data with your own loop, 64–256 KiB is past the knee on most machines. Allocate the buffer once and reuse it for every file, as `rcat` does.

**Let `io::copy` do it.** For a plain copy, `io::copy(&mut src, &mut dst)` is the loop in section 4, plus zero-copy system calls on Linux when both ends are descriptors. Don't write the loop yourself unless you need to see or change the bytes.

**Lock stdout once.** For output in a loop, take `let mut out = BufWriter::new(io::stdout().lock());` before the loop and write to `out`. That's one lock acquisition and one system call per 8 KiB, instead of one of each per line.

**Flush deliberately.** Call `flush()` (and handle the `Result`) at the points where output must be visible: before prompting a user, before exiting, at the end of each response in a network protocol. Don't rely on `drop` when the error matters.

**Measure before and after.** `hyperfine` for wall-clock time, a counting wrapper or `strace -c` for system calls, user/system time to see which side to fix. Every performance claim in this book comes with a measurement, and yours should too.

## 11. Exercises

1. Add a `-u` flag to `rcat` that reads from a `BufReader` with a 1-byte `read` buffer but a default 8 KiB internal buffer. How does it compare to `-b 1`? To `-b 8192`? Why?
2. Run the buffer-size benchmark with output to a real file instead of `/dev/null`, and again to a pipe (`| cat > /dev/null`). Which sizes change the most?
3. Replace `copy_through` with `io::copy` and benchmark it. On Linux, run it under `strace` with a file as the output: which system call does it use?
4. Implement `rcat -n` (number each line) using a `BufReader` for input and a `BufWriter` for output. Count its system calls with `CountWrites` and compare with a version that uses `println!`.
5. Find the knee on your machine: benchmark sizes from 1 KiB to 1 MiB in powers of two and plot time against size. Where does doubling the buffer stop helping by more than 10%?
6. Write a program that reads a file one line at a time with `BufRead::read_line` into a reused `String`, and another that uses `lines()`. Count allocations with chapter 4's counting allocator. Which allocates once per line?
7. Make `rcat` handle `EISDIR` (a directory given as an argument) with the same message format as the system `cat`. What does your `cat` print?

## 12. Checkpoint

You should now be able to answer:

- What are the two components of the cost of copying data through a buffer? Which one dominates for small buffers, and which for large?
- About how long does one system call take on your machine, and how did you find out?
- Why must the copy loop write `&buf[..n]`? What is the only signal for end of file?
- What does `BufWriter` do, and why did it make `small_writes` 155 times faster?
- Why is `println!` in a loop slow even when stdout is a file, and what's the fix?
- When can buffered data be lost, and how do you make sure it isn't?
- What does `io::copy` do that your own loop doesn't?

Next, [chapter 8](08-processes-pipes-and-signals.md) connects programs like `rcat` together: creating processes, wiring them up with pipes, and handling the signals that tell them when to stop.
