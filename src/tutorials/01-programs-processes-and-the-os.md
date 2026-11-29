# 1. Programs, Processes, and the OS

## 1. Why This Exists

Every systems program eventually asks the operating system for something: bytes from a file, a connection from the network, memory, the time, permission to exist at all. Rust's standard library makes those requests look like ordinary function calls, which is convenient and also hides the most important boundary in this book.

This chapter makes that boundary visible. We start with the smallest Rust program that does anything observable and ask what actually happens: what the file on disk is, what the kernel builds when you run it, what `println!` turns into, and what is left behind when the program ends. Every later chapter adds detail to the picture drawn here.

## 2. Mental Model

A **program** is a file: machine code, constant data, and instructions for loading them. A **process** is a running instance of a program: an address space, a set of open resources, and some bookkeeping the kernel keeps on its behalf. One program can be running as many processes at once; each gets its own copy of everything in the picture below.

![What a running process is made of](../diagrams/ch01-process-anatomy.svg)

Three parts matter from the first line of code:

- **The virtual address space.** The process believes it has a large, private range of memory. Machine code and statics are loaded at one end; the heap grows as you allocate; the stack holds function frames and, at startup, the command-line arguments and environment. Chapter 2 opens this up.
- **The file descriptor table.** A small array of numbered slots, each pointing at an open kernel object: a file, a pipe, a socket, a terminal. By convention, slot 0 is standard input, 1 is standard output, 2 is standard error. "Writing to stdout" means "asking the kernel to write to whatever slot 1 points at". Chapter 6 opens this up.
- **Kernel bookkeeping.** A process ID, the parent's ID, the user it runs as, its current directory, its environment, what to do on each signal, and eventually its exit status.

Your code can't touch any of the kernel's structures directly. The CPU runs your process in an unprivileged mode; the only way to get something done is a **system call**: a deliberate trap into the kernel, which checks the request, performs it in privileged mode, and returns a result.

![One println!, five layers](../diagrams/ch01-layers.svg)

Rust code rarely makes system calls itself. `std` calls into the platform's C library (glibc or musl on Linux, `libSystem` on macOS), and libc executes the trap instruction. Keep this stack in mind: when something is slow, surprising, or broken, the question is always *which layer did it*.

## 3. The Raw Interface

The kernel's process interface is small. The handful of calls this chapter relies on, written in C notation because that is how the kernel documents them:

```c
pid_t   getpid(void);                            // my process ID
pid_t   getppid(void);                           // my parent's process ID
ssize_t write(int fd, const void *buf, size_t n); // copy n bytes to fd
void    _exit(int status);                        // end this process now
```

`write` returns how many bytes the kernel accepted, or `-1` with the reason stored in the thread-local variable `errno`. `_exit` never returns. A process's arguments and environment aren't fetched with a call at all: the kernel copies them onto the new process's stack before its first instruction runs.

Rust exposes each of these through `std`, with the raw details wrapped:

| Kernel concept | Rust `std` |
|---|---|
| `getpid()` | `std::process::id()` |
| `getppid()` | `std::os::unix::process::parent_id()` |
| argv | `std::env::args()` / `args_os()` |
| environment | `std::env::vars()` / `var_os()` |
| `write(1, …)` | `std::io::stdout()`, `println!` |
| `write(2, …)` | `std::io::stderr()`, `eprintln!` |
| exit status | return from `main`, `std::process::ExitCode`, `std::process::exit` |

## 4. Small Example

The smallest program that crosses the boundary:

```rust
{{#include ../../code/ch01-programs-and-processes/src/bin/hello.rs:all}}
```

And one that prints what the kernel handed it at startup:

```rust
{{#include ../../code/ch01-programs-and-processes/src/bin/inspect.rs:all}}
```

`args_os` and `vars_os` return `OsString`, not `String`: Unix arguments are arbitrary bytes, and nothing guarantees they are valid UTF-8. We will come back to that in section 7.

## 5. Build and Run

All of this chapter's programs live in one crate in the companion workspace. From `code/`:

```console
$ cargo run -q -p ch01-programs-and-processes --bin hello
hello from process 21351

$ cargo run -q -p ch01-programs-and-processes --bin inspect -- one "two words"
pid       21365
ppid      21251
exe       "/…/code/target/debug/inspect"
cwd       "/…/code"
argv[0]   "target/debug/inspect"
argv[1]   "one"
argv[2]   "two words"
env vars  71
HOME      "/Users/nana"
```

Your numbers will differ. Note three things:

- `"two words"` arrived as one argument. The *shell* split the command line and removed the quotes; the kernel just copied an array of strings.
- `argv[0]` is whatever the parent chose to pass, here the path `cargo` used. It's a convention, not a guarantee; `current_exe()` asks the OS instead.
- The parent of `inspect` is `cargo`, not your shell. Run the binary directly (`target/debug/inspect`) and `ppid` becomes the shell's PID.

## 6. What the Machine Did

![A process's life, seen from three places](../diagrams/ch01-lifecycle.svg)

When you pressed Enter, your shell did two things. It called `fork`, which creates a new process that is a copy of the shell. Then the copy called `execve("./hello", argv, envp)`, which tells the kernel to throw away the copy's memory and load a different program into it. Chapter 8 takes this pair apart; for now, notice that "run a program" is two system calls, and the process exists *before* your program does.

The kernel then read the executable's header (ELF on Linux, Mach-O on macOS), mapped its code and data into the fresh address space, built a stack containing `argv` and the environment, and jumped to the program's entry point. That entry point isn't your `main`:

1. **The dynamic loader** (`ld.so` on Linux, `dyld` on macOS) runs first if the binary links shared libraries. A default Rust binary links only libc dynamically; all of `std` and your code are compiled into the executable itself.
2. **The C runtime's start code** sets up libc.
3. **The Rust runtime's setup** runs before `main`. On Unix it makes sure file descriptors 0, 1, and 2 are open (pointing them at `/dev/null` if not), sets `SIGPIPE` to be ignored, and installs a handler that turns a stack overflow into a clear error message instead of a bare segfault.
4. **Your `main`** runs.
5. **Cleanup**: after `main` returns, the runtime flushes `std`'s stdout buffer, then calls `exit` with the status.

Inside `main`, `println!` formatted the text into a buffer owned by `std`'s global stdout handle. Stdout is line-buffered, so the newline at the end triggered a flush: one `write(1, ptr, 25)` system call. The kernel looked up slot 1 in the descriptor table, found the terminal, and copied 25 bytes out of your process's memory.

When the process exited, the kernel released its memory and closed its descriptors, but kept a small record holding the exit status. Until the parent collects it with `waitpid`, the dead process is a **zombie**. Your shell collects it immediately, which is how `$?` knows the status.

Steps 3 and 5 are Rust's. In section 9, each of them explains a behavior that would otherwise look like a bug.

## 7. What the Compiler Proved

Even a ten-line program shows the split this book keeps returning to: some facts the type system checks for you, others stay your job.

**Proved by the compiler:**

- **`main` reports a status the OS understands.** `main` may return `()`, `ExitCode`, or `Result<T, E>` where `E: Debug`, through the `Termination` trait. You can't return something the runtime doesn't know how to turn into an exit status.
- **Text and OS strings are different types.** `String` is guaranteed UTF-8; `OsString` is whatever bytes the OS uses. The conversion between them is explicit: `env::args()` panics on an argument that isn't UTF-8, and `args_os()` never does. The compiler can't know what the kernel will hand you, so it makes you choose.
- **`unsafe` marks where the guarantees stop.** Calling `libc::write` directly requires an `unsafe` block (see section 10). Everything outside such blocks is checked.

**Not proved: still your job.**

- **That output was written.** `println!` *panics* if the write fails. It doesn't return an error you're forced to handle.
- **That cleanup runs.** Destructors run when values go out of scope, but several ways of ending a process never reach that point (section 9). Leaking is memory-safe in Rust; it just isn't tidy.
- **That the contract of an `unsafe` call holds.** Inside the block, *you* promise that the pointer and length are valid. The compiler takes your word for it.

## 8. Observe

**Watch the system calls.** On Linux, `strace` shows each call as it happens:

```console
$ cargo build -q --release -p ch01-programs-and-processes
$ strace -f ./target/release/hello
execve("./target/release/hello", ["./target/release/hello"], 0x7ffd… /* 31 vars */) = 0
…                                               # loader maps libc, sets up the process
poll([{fd=0, events=0}, {fd=1, events=0}, {fd=2, events=0}], 3, 0) = 0 (Timeout)
rt_sigaction(SIGPIPE, {sa_handler=SIG_IGN, …}, …) = 0
sigaltstack(…)                                  # stack-overflow guard
…
write(1, "hello from process 4242\n", 24) = 24
…
exit_group(0)                                   = ?
```

The output above is abridged and the details vary by system, but every piece of section 6 is there: the `execve`, the Rust runtime checking fds 0–2 and ignoring `SIGPIPE`, exactly one `write` for the `println!`, and the exit. Try `strace -c` for a summary table instead.

> **macOS notes.** `dtruss` is the macOS equivalent, but System Integrity Protection blocks it by default. The book's tracing exercises assume Linux; a small VM or container (OrbStack, Docker, Lima) is the easiest way to follow along. Everything else in this chapter works natively.

**Look at the file.** A program is just a file; inspect it:

```console
$ ls -l target/release/hello
-rwxr-xr-x  1 you  staff  435952 …  target/release/hello
$ file target/release/hello
target/release/hello: Mach-O 64-bit executable arm64      # ELF 64-bit LSB pie executable on Linux
$ otool -L target/release/hello                           # ldd on Linux
	/usr/lib/libSystem.B.dylib (…)
```

About 430 KB for a hello world, because `std` is statically linked in. The only dynamic dependency is the C library.

**See exit statuses.** The shell stores the last status in `$?` (`$status` in fish):

```console
$ target/debug/exit_codes; echo $?
usage: exit_codes PATH
2
```

## 9. Break It

### Four ways to end

```rust
{{#include ../../code/ch01-programs-and-processes/src/bin/endings.rs:guard}}
```

```rust
{{#include ../../code/ch01-programs-and-processes/src/bin/endings.rs:main}}
```

Run each mode and record what is printed and the exit status:

```console
$ for m in return exit panic abort; do echo "== $m"; target/debug/endings $m; echo "  status=$?"; done
== return
  end of main
  buffered line
  drop: guard in main
  status=0
== exit
  status=3
== panic
thread 'main' panicked at …/endings.rs:24:20:
something broke
  buffered line
  drop: guard in main
  status=101
== abort
  status=134
```

| Ending | Destructors run? | Your `BufWriter` flushed? | `std`'s stdout flushed? | Status |
|---|---|---|---|---|
| return from `main` | yes, in reverse declaration order | yes, when dropped | yes | 0 |
| `process::exit(3)` | **no** | **no: the line is lost** | yes | 3 |
| `panic!` (default) | yes, during unwinding | yes, when dropped | yes | 101 |
| `process::abort()` | **no** | **no** | **no** | 134 (128 + `SIGABRT`) |

Three details to notice:

- **On normal return, drops run in reverse order.** `out` was declared after `_outer`, so it drops first, and its buffered line appears *before* the guard's message.
- **`process::exit` is the trap.** It ends the process from wherever it's called. `std`'s own stdout buffer is flushed by the runtime, but your `BufWriter` is a value on the stack and is never dropped. Data you thought you wrote is gone, and nothing reports an error.
- **A panic isn't a crash.** By default it unwinds the stack, running every destructor on the way, then exits with 101. Building with `panic = "abort"` in the Cargo profile turns every panic into the last row instead.

### A broken pipe

```rust
{{#include ../../code/ch01-programs-and-processes/src/bin/forever.rs:all}}
```

```console
$ target/debug/forever | head -3
line 0
line 1
line 2
thread 'main' panicked at …/library/std/src/io/stdio.rs:…:
failed printing to stdout: Broken pipe (os error 32)
```

`head` exits after three lines, closing the read end of the pipe. A C program would be killed silently by `SIGPIPE` at the next write. Rust's runtime ignores `SIGPIPE` (section 6, step 3), so the write instead fails with `EPIPE`, and `println!` turns that failure into a panic.

### A closed stdout

```console
$ target/debug/hello >&-; echo $?
0
```

Closing descriptor 1 should make output fail. Instead the program succeeds and prints nothing, because the runtime found slot 1 empty at startup and pointed it at `/dev/null`. It does this so the next file you open can't accidentally become "stdout" and receive your log lines.

## 10. Improve It

**Treat a closed pipe as a normal ending.** For a command-line tool, the reader going away usually means "done", not "error". Write through a handle that returns errors instead of panicking:

```rust
{{#include ../../code/ch01-programs-and-processes/src/bin/forever_fixed.rs:all}}
```

```console
$ target/debug/forever_fixed | head -3; echo "${PIPESTATUS[@]}"
line 0
line 1
line 2
0 0
```

Locking stdout once also avoids re-acquiring `std`'s internal lock on every line, which is a preview of chapter 7's buffering story.

**Report failure through the return value, not `exit`.** Returning an `ExitCode` (or a `Result`) from `main` lets every destructor run before the process ends:

```rust
{{#include ../../code/ch01-programs-and-processes/src/bin/exit_codes.rs:all}}
```

A common convention: 0 for success, 1 for a general failure, 2 for incorrect usage. Use `process::exit` only when you know nothing on the stack still needs cleaning up.

**Peek below `std`.** To see that `println!` really is a `write` call, make it yourself through libc:

```rust
{{#include ../../code/ch01-programs-and-processes/src/bin/raw_write.rs:all}}
```

This is the bottom of the stack in the second diagram, minus the trap instruction itself. The `unsafe` block and its `SAFETY` comment state the contract the compiler can't check: the pointer and length must describe memory that is valid to read for the duration of the call. Chapter 9 is about writing those contracts well.

## 11. Exercises

1. Run `inspect` with an argument that isn't valid UTF-8: `target/debug/inspect "$(printf '\xff')"`. Then change it to use `env::args()` instead of `args_os()` and run it again. Explain the difference.
2. Run `inspect` three ways (via `cargo run`, directly from your shell, and from a shell script) and explain each `ppid`.
3. Add a second `Guard` inside a nested block in `endings.rs` and predict the drop order for each mode before running it.
4. Add `[profile.dev] panic = "abort"` to the workspace `Cargo.toml` and rerun `endings panic`. Which row of the table does it move to, and why does the exit status change?
5. Make `hello` sleep for 30 seconds after printing (`std::thread::sleep`). While it sleeps, inspect it from another terminal with `ps -o pid,ppid,stat,command -p <pid>` and `lsof -p <pid>`. Find descriptors 0, 1, and 2 in the `lsof` output.
6. On Linux, compare `strace -c` for `hello` and for a C hello world (`printf("hello\n")`). Which system calls does the Rust binary make that the C one doesn't, and which step of section 6 explains each?
7. Write a program whose `main` returns `Result<(), String>` and returns `Err("boom".into())`. What does it print, and what is the exit status?

## 12. Checkpoint

You should now be able to answer:

- What is the difference between a program and a process?
- What three things does every process have from its first instruction, and where did its arguments come from?
- Which layers sit between `println!` and the terminal, and which one makes the system call?
- What does Rust's runtime do before `main`, and which of those steps explain the broken-pipe panic and the silent closed-stdout run?
- Which ways of ending a process skip destructors? What happens to data in a `BufWriter` in each case?
- Which facts about this chapter's programs did the compiler prove, and which ones were still your responsibility?

Next, [chapter 2](02-memory-stack-heap-and-layout.md) opens the address space and looks at exactly where Rust puts your values.
