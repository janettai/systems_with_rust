# 5. Errors at the System Boundary

## 1. Why This Exists

Inside a program, failure is usually a bug. At the system boundary, failure is normal. Files are missing, permissions are wrong, disks fill up, peers hang up, signals arrive mid-call, and the kernel accepts half of what you asked it to write. A systems program spends a surprising share of its code deciding what to do when the world says no.

Rust gives you good tools for this (`Result`, `?`, `io::Error`), and it also makes it easy to use them badly: `unwrap()` everywhere, errors turned into strings, context thrown away, or a "successful" write that sent a fraction of the data. This chapter follows a failure from the kernel up through libc and `std` to your `main`, then looks at the two failures that aren't really errors (interrupted calls and short writes), and ends with how to design error types that keep the information you will need when something breaks in production.

## 2. Mental Model

Every system call can fail, and the kernel reports failure as a small integer: an **error number**, or `errno`. Its meaning is fixed by POSIX (`ENOENT`: no such file; `EACCES`: permission denied; `EINTR`: interrupted; `EAGAIN`: try again), though the numeric values differ between operating systems.

The failure travels upward, and each layer translates it without losing it:

![How a failed open() travels up to your code](../diagrams/ch05-errno-path.svg)

Failures at the boundary fall into three groups, and good code treats each one differently:

1. **Real errors**: the operation can't succeed as asked (`NotFound`, `PermissionDenied`, `ConnectionRefused`). Report them, with enough context to fix the cause.
2. **"Try again" signals**: the operation didn't happen *this time*, but nothing is wrong (`Interrupted`, `WouldBlock`). Retry, or come back later. Usually a library does this for you.
3. **Partial success**: the operation happened, but not completely. A `write` that returns 65,536 when you passed 1 MiB is not an error at all: it's a success that you must continue.

## 3. The Raw Interface

The C convention: a system call wrapper returns `-1` (or `NULL`) on failure and stores the reason in `errno`, a thread-local integer:

```c
int fd = open("/no/such/file", O_RDONLY);
if (fd == -1) {
    int err = errno;               // read it immediately; the next call may overwrite it
    fprintf(stderr, "%s\n", strerror(err));
}
```

Rust's `std::io::Error` packages the same information:

```rust,ignore
io::Error::last_os_error()            // build from the current errno
io::Error::from_raw_os_error(2)       // build from a number
e.raw_os_error() -> Option<i32>       // the errno, if this came from the OS
e.kind() -> io::ErrorKind             // a portable category: NotFound, Interrupted, WouldBlock, ...
io::Error::new(kind, payload)         // your own error, with a kind
io::Error::other(payload)             // kind = Other
```

`ErrorKind` is portable: `NotFound` means the same thing on Linux and macOS even though `ECONNREFUSED` is 111 on one and 61 on the other. Match on `kind()`, and keep the raw number for logs.

For error types of your own, two `std` traits do the work:

```rust,ignore
pub trait Display { fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result; }  // the message
pub trait Error: Debug + Display {
    fn source(&self) -> Option<&(dyn Error + 'static)> { None }            // the cause, if any
}
```

And the `?` operator connects them: on `Err(e)` it converts `e` with `From::from` into the function's error type and returns early.

## 4. Small Example

Make the kernel refuse in as many ways as possible, and print what comes back:

```rust,ignore
{{#include ../../code/ch05-errors/src/bin/errno.rs:report}}
```

```rust,ignore
{{#include ../../code/ch05-errors/src/bin/errno.rs:main}}
```

## 5. Build and Run

```console
$ cargo run -q -p ch05-errors --bin errno
open missing file            errno  2  NotFound           No such file or directory (os error 2)
open root-only file          errno 13  PermissionDenied   Permission denied (os error 13)
create dir that exists       errno 17  AlreadyExists      File exists (os error 17)
read a directory             errno 21  IsADirectory       Is a directory (os error 21)
write a read-only file       errno  9  Uncategorized      Bad file descriptor (os error 9)
connect to closed port       errno 61  ConnectionRefused  Connection refused (os error 61)
create in read-only fs       errno  1  PermissionDenied   Operation not permitted (os error 1)
not an OS error              errno  -  Other              invalid digit found in string
```

(macOS output. On Linux, `ECONNREFUSED` is 111, and the last OS row needs a different read-only path.)

Some rows deserve a second look:

- **Writing to a file opened read-only** fails with `EBADF`, "bad file descriptor", even though the descriptor is perfectly valid. The kernel's view is that this descriptor isn't open *for writing*. The `ErrorKind` is `Uncategorized`: not every errno has a portable kind, and that's when you fall back to `raw_os_error()`.
- **Creating a file under `/System`** fails with `EPERM`, not `EROFS`. macOS protects that volume with a policy check, not a read-only mount. The same intent ("can't write here") can surface as different errors on different systems.
- **The last row isn't from the OS at all.** `io::Error::other` wraps any error; `raw_os_error()` is `None`.

## 6. What the Machine Did

Take the first row. `File::open` called libc's `open`, which executed the system call. The kernel walked the path, found no `/no` directory, and returned `-2` (that is, `-ENOENT`) in the result register. On Linux this is the raw kernel convention: negative numbers are errors.

libc's wrapper saw a negative result, stored `2` in `errno`, and returned `-1`, the C convention. `std` saw `-1` and immediately called `io::Error::last_os_error()`, which read `errno` and built an `io::Error` holding the number 2. Nothing was turned into a string: the message "No such file or directory" is generated only when the error is displayed, by calling `strerror`. The `kind()` is computed from the number on demand.

The immediacy matters. `errno` is overwritten by the next failing call on the same thread, and even some successful ones. `std` reads it right after the call so you never have to think about it. In `unsafe` code that calls libc yourself, read `last_os_error()` before doing *anything* else (chapter 1's `raw_write` does this).

Two kinds of failure are different in nature:

### Interrupted: EINTR

![A signal interrupts a blocking read](../diagrams/ch05-eintr.svg)

```rust,ignore
{{#include ../../code/ch05-errors/src/bin/eintr.rs:all}}
```

```console
$ cargo run -q -p ch05-errors --bin eintr
read() after 1s: kind=Interrupted errno=Some(4) (Interrupted system call (os error 4))
std's read() does not retry; read_exact/read_to_end/write_all do.
```

The thread was asleep inside `read`, waiting for data that would never come. The alarm fired, the kernel interrupted the call to run the signal handler, and because the handler was installed without `SA_RESTART`, the kernel didn't resume the call afterward: `read` returned `-1` with `EINTR`. Nothing failed; the call simply didn't finish. The right response is almost always to call it again.

### Partial: short writes and WouldBlock

```rust,ignore
{{#include ../../code/ch05-errors/src/bin/short_write.rs:all}}
```

```console
$ cargo run -q -p ch05-errors --bin short_write
asked to write 1048576 bytes, kernel accepted 65536
second write: kind=WouldBlock errno=Some(35) (Resource temporarily unavailable (os error 35))
```

A pipe holds a limited amount of data in the kernel, 64 KiB here. The first `write` copied as much as fit and returned **65536**: a success, reporting a partial transfer. The pipe was then full. A blocking descriptor would have put the thread to sleep until a reader made room; this one is non-blocking, so the second call returned immediately with `EAGAIN` (shown as `WouldBlock`, errno 35 on macOS, 11 on Linux). That isn't a failure either: it means "nothing can happen right now; come back when the descriptor is ready". Chapter 15 builds an event loop around exactly this signal.

## 7. What the Compiler Proved

**Proved by the compiler:**

- **You can't ignore that an operation can fail.** A `Result` must be used: `File::open(path)` alone gets a `#[must_use]` warning, and you can't reach the `File` without handling the `Err` case somehow, even if that's `?` or `unwrap()`.
- **`?` converts correctly.** If an `io::Error` can't become your function's error type, `?` doesn't compile until you provide a `From` impl or a `map_err`.
- **An error's cause chain is well-typed.** `source()` returns a `&dyn Error`, so code that walks the chain (`anyhow`'s `chain()`, a logger) works with any error type.

**Not proved: still your job.**

- **That you handled the `Ok` value correctly.** `Ok(n)` from `write` might be less than the whole buffer. The type is `usize`, and the compiler can't know you meant "all of it". The `clippy::unused_io_amount` lint catches the most obvious cases.
- **That you retried what should be retried.** `Interrupted` and `WouldBlock` arrive as `Err` like any other failure.
- **That the error has enough context.** `No such file or directory (os error 2)` doesn't say *which* file. `io::Error` doesn't record the path; you have to add it.
- **That `unwrap()` is justified.** It compiles everywhere. Whether a panic is the right response is a design decision (section 10).

## 8. Observe

**See the raw return values.** On Linux, `strace` prints each call's result and the symbolic errno:

```console
$ strace -e trace=openat,connect target/debug/errno 2>&1 >/dev/null | grep -E 'ENOENT|EACCES|ECONNREFUSED'
openat(AT_FDCWD, "/no/such/file", O_RDONLY|O_CLOEXEC) = -1 ENOENT (No such file or directory)
openat(AT_FDCWD, "/etc/sudoers", O_RDONLY|O_CLOEXEC) = -1 EACCES (Permission denied)
connect(3, {sa_family=AF_INET, sin_port=htons(1), …}, 16) = -1 ECONNREFUSED (Connection refused)
```

(Representative.) That's the "-1, errno" convention exactly as `std` sees it.

**Look up an errno.** `errno -l` (from `moreutils` on Linux) lists every number with its name; `man 2 open` lists every error `open` can return and what causes each. Reading the ERRORS section of a system call's manual page is the fastest way to know which failures to expect.

**Print the whole chain.** An error's `Display` shows one layer. To see all of them, walk `source()`, or use `anyhow`'s `{:#}` format or `chain()` (section 10 does this).

## 9. Break It

### Ignore the count

A writer that, like a pipe or socket under load, accepts only part of each request. This one is a test double, which is also how you test retry logic without needing a real overloaded pipe:

```rust,ignore
{{#include ../../code/ch05-errors/src/bin/write_all.rs:flaky}}
```

Call `write` once and trust it, versus loop until done:

```rust,ignore
{{#include ../../code/ch05-errors/src/bin/write_all.rs:main}}
```

```console
$ cargo run -q -p ch05-errors --bin write_all
single write():  1000 of 10000 bytes written
my_write_all():  10000 of 10000 bytes in 14 calls
```

![write_all over a writer that takes 1000 bytes at a time](../diagrams/ch05-short-write.svg)

The single call "succeeded" and silently dropped 90% of the data. With a real blocking file or socket, short writes are rare enough that this bug can survive testing for months, then corrupt data the first time a signal arrives mid-write or the descriptor is switched to non-blocking.

### Stringify the error

A common shortcut is `map_err(|e| e.to_string())`. It compiles, and it destroys the `kind()` and `raw_os_error()`. A caller who wanted to treat `NotFound` as "use defaults" now has to search the message for "No such file", which differs between platforms and locales. Keep the `io::Error` (or wrap it as a `source`) instead.

### Lose the path

Run `config_errors` (section 10) with its `with_context` call removed and its `ConfigError::Io` variant replaced by a bare `io::Error`. The message becomes `No such file or directory (os error 2)`, with no hint of which file the program wanted. Every operations engineer has seen this message and cursed it.

## 10. Improve It

**Use the looping helpers.** `std` already has the loop from section 9: `write_all` handles short writes and retries `Interrupted`; `read_exact` and `read_to_end` do the same on the read side. Here is what `write_all` does, written out:

```rust,ignore
{{#include ../../code/ch05-errors/src/bin/write_all.rs:write_all}}
```

Two cases besides the loop: `Ok(0)` means the writer will never accept more, so the helper reports `WriteZero` rather than spinning forever, and `Interrupted` retries with the same slice. Plain `read` and `write` are for when you *want* partial results, as chapter 4's line reader did. Then you handle `Interrupted` yourself.

**Design library errors as enums with sources.** A library should let callers decide what to do, which means distinct variants for distinct situations, and the underlying `io::Error` kept as the `source`:

```rust,ignore
{{#include ../../code/ch05-errors/src/bin/config_errors.rs:lib}}
```

Each variant carries what the library knows (the path, the line number, the missing key) and nothing that would force a policy on the caller. The `thiserror` crate generates the same `Display`, `Error`, and `source` code from attributes:

```rust,ignore
{{#include ../../code/ch05-errors/src/bin/with_thiserror.rs:all}}
```

**In applications, add context and report the chain.** An application usually doesn't branch on error variants: it reports and exits. `anyhow::Error` holds any error, and `.context(...)` wraps it in a layer of explanation:

```rust,ignore
{{#include ../../code/ch05-errors/src/bin/config_errors.rs:app}}
```

```console
$ cargo run -q -p ch05-errors --bin config_errors -- /etc/rkv.conf
error: loading rkv config from /etc/rkv.conf
  caused by: cannot read /etc/rkv.conf
  caused by: No such file or directory (os error 2)
$ cargo run -q -p ch05-errors --bin config_errors -- bad.conf
error: loading rkv config from bad.conf
  caused by: line 2: expected `key = value`, got "this line is wrong"
$ cargo run -q -p ch05-errors --bin config_errors -- missing.conf
error: loading rkv config from missing.conf
  caused by: required key `data_dir` is missing
```

![Errors wrap errors: each layer adds what it knows](../diagrams/ch05-error-chain.svg)

Each layer contributes what only it knows: the application knows *why* it was reading, the library knows *which file* and *what part* went wrong, and the OS knows *what the kernel said*. The rule of thumb: **libraries define error types; applications add context.** `rkv` follows it: the engine and protocol modules return their own error enums, and the binary uses `anyhow`.

**Decide deliberately between errors and panics.**

| Situation | Use |
|---|---|
| The environment refused (missing file, refused connection, full disk, bad input) | `Result`: the caller can do something about it |
| A bug: an invariant your own code should guarantee was broken | `panic!`, `assert!`, `unreachable!` |
| Tests, examples, and prototypes | `unwrap()` / `expect("reason")` is fine |
| A value that *can't* fail here, for a reason the compiler can't see | `expect("why it can't fail")`, so the reason is recorded |

A panic in a library is a decision made for every caller, so reserve it for bugs. And remember chapter 1: a panic unwinds and runs destructors, but `panic = "abort"` doesn't, and a panic inside a `Drop` while already unwinding aborts the process.

## 11. Exercises

1. Run `errno` on Linux (in a container or VM) and compare every column with the macOS output above. Which numbers change? Which kinds?
2. Change `eintr.rs` to install the handler with `SA_RESTART`. What happens to the `read`? Why does the program now hang, and how would you stop it?
3. Replace `reader.read(&mut buf)` in `eintr.rs` with `reader.read_exact(&mut buf)`. What happens when the alarm fires, and why?
4. In `short_write.rs`, remove the `O_NONBLOCK` line and spawn a thread that reads from the pipe slowly (sleep 10 ms per 4 KiB). How many bytes does each `write` call return now?
5. Add a `ConfigError::Permission { path }` variant to `config_errors.rs` that is returned when the read fails with `PermissionDenied`, and test it with a file you `chmod 000`.
6. Write a function `read_or_default(path) -> io::Result<String>` that returns an empty string when the file doesn't exist and propagates every other error. Use `kind()`, not string matching.
7. Find three `unwrap()` calls in this book's companion code. For each one, decide whether it should stay, become `expect("...")`, or become a `?`.

## 12. Checkpoint

You should now be able to answer:

- How does a failed system call reach your code? What happens at the kernel, libc, and `std` layers, and why must `errno` be read immediately?
- What is the difference between `kind()` and `raw_os_error()`, and when do you need each?
- Why are `Interrupted` and `WouldBlock` not really errors? What should code do with each?
- What is a short write? Why does `Ok(n)` from `write` not mean "done"?
- Why is `map_err(|e| e.to_string())` a bad habit?
- How should a library's error type differ from an application's? What does each layer of the error chain contribute?
- When is a panic the right response to a failure?

This is the end of Part I. You now have the vocabulary the rest of the book uses: processes and the system-call boundary, memory and layout, ownership as resource management, borrowed buffers, and failures that come back from the kernel. [Chapter 6](06-file-descriptors-and-files.md) puts all of it to work on the most basic resource of all: the file descriptor.
