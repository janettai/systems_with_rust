# 3. Ownership as Resource Management

## 1. Why This Exists

A process holds more than memory. It holds open files, sockets, pipes, locks, memory maps, child processes, temporary directories. Each one was acquired with a system call and must be released with another, exactly once. Release it zero times and you leak: a server that forgets to close one socket per request runs out of descriptors after a few thousand requests. Release it twice, or use it after releasing it, and something worse happens, as section 9 shows: your data can end up in the wrong file.

C leaves all of this to discipline. Garbage-collected languages handle memory automatically but still leave files and sockets to discipline (`finally`, `with`, `defer`). Rust's ownership system was designed around memory, but its real reach is wider: **every resource can have exactly one owner, and the owner releases it when it goes away**. This chapter shows that idea at work on file descriptors, the resource the rest of the book depends on.

## 2. Mental Model

Three rules, stated for any resource, not just memory:

1. **Every value has exactly one owner**, a variable, a struct field, a collection slot.
2. **When the owner goes out of scope, the value is dropped**: its `Drop` implementation runs, and then its fields are dropped in turn.
3. **Ownership can move.** Assigning, passing to a function, or returning moves the value to a new owner, and the old one can no longer be used.

The pattern is older than Rust. C++ calls it RAII (Resource Acquisition Is Initialization): acquire in a constructor, release in a destructor. Rust's addition is rule 3, checked by the compiler. Because a moved-from variable is dead, there is never a second owner who might release the resource again.

![A move copies the bits and hands over the duty to close](../diagrams/ch03-move.svg)

A move is cheap: the bits of the value are copied (4 bytes for a descriptor, 24 for a `Vec` header) and nothing else happens. No system call, no allocation. What moves is the *responsibility*.

Ownership composes. A struct owns its fields, a `Vec` owns its elements, a `Box` owns its contents. So every resource in a running program sits in a tree whose roots are local variables and statics. Dropping a root releases everything beneath it.

![Dropping the root drops the whole tree, each part once](../diagrams/ch03-ownership-tree.svg)

## 3. The Raw Interface

The kernel side is two calls:

```c
int open(const char *path, int flags, mode_t mode);   // returns the lowest free descriptor, or -1
int close(int fd);                                     // frees the slot; returns 0 or -1
```

Two details from `open`'s specification drive this chapter. First, it returns **the lowest-numbered free slot**, so a number freed by `close` is the first one handed out again. Second, the descriptor is just an `int`. Nothing in the type records whether it is still open, who is responsible for closing it, or which file it refers to *now*.

The Rust side is one trait:

```rust,ignore
pub trait Drop {
    fn drop(&mut self);
}
```

`drop` runs automatically when the value's owner goes out of scope. You can't call it directly (`std::mem::drop(x)` just moves `x` into a function that immediately ends). It can't return an error, and it runs at most once per value.

`std` builds typed descriptors on top of these:

| Type | Meaning | Closes on drop? |
|---|---|---|
| `RawFd` (`i32`) | a number; no promises at all | no |
| `BorrowedFd<'a>` | an open descriptor, guaranteed open for lifetime `'a`; someone else owns it | no |
| `OwnedFd` | an open descriptor you are responsible for | **yes** |
| `File`, `TcpStream`, `UnixStream`, `ChildStdin`, … | an `OwnedFd` with operations specific to one kind of object | **yes** |

The traits `AsFd` (lend a `BorrowedFd`), `From<OwnedFd>` / `Into<OwnedFd>` (transfer ownership), and `AsRawFd` / `IntoRawFd` / `FromRawFd` (escape hatches, the last one `unsafe`) connect them.

## 4. Small Example

Build the owner yourself before using `std`'s. A descriptor wrapper that closes on drop:

```rust
{{#include ../../code/ch03-ownership/src/bin/fd_wrapper.rs:fd}}
```

And a program that moves it around:

```rust,ignore
{{#include ../../code/ch03-ownership/src/bin/fd_wrapper.rs:main}}
```

The `unsafe` blocks are calls into libc. The safe API around them (`open`, `write`, `Drop`) is what the rest of the program sees, and it's impossible to misuse from safe code: you can't get an `Fd` without opening a file, and you can't close it except by dropping it (or calling `close`, section 10, which consumes it).

## 5. Build and Run

```console
$ cargo run -q -p ch03-ownership --bin fd_wrapper
opened fd 3
moved to b
  consume() now owns fd 3
  closing fd 3
back in main
opened fd 3 (the number was reused)
closed c explicitly
```

Trace it: descriptor 3 is opened in `main`, moved to `b`, moved again into `consume`, and closed when `consume` returns, before "back in main". `a` and `b` are never dropped; they were moved from. Then `open` hands out 3 again, because it's the lowest free slot.

## 6. What the Machine Did

At the machine level, `let b = a;` copied 4 bytes from one stack slot to another. That's all. There's no runtime flag that says "a was moved"; the compiler tracked it and simply generated no drop call for `a` at the end of `main`. Ownership costs nothing at runtime.

At each scope's end, the compiler inserts calls to `drop` for every variable that still owns its value, in **reverse order of declaration**. Then each value's fields are dropped in **declaration order**. The rules are easiest to see with a type that announces its drops:

```rust,ignore
{{#include ../../code/ch03-ownership/src/bin/drop_order.rs:all}}
```

```console
$ cargo run -q -p ch03-ownership --bin drop_order
locals:
  drop conn.socket
  drop conn.buffer
  drop second
  drop first
vec elements:
  drop v[0]
  drop v[1]
  drop v[2]
shadowing does not drop:
  (end of block)
  drop x #2
  drop x #1
temporaries and `_`:
  drop temporary
  drop let _
  (end of block)
  drop _kept
```

- **Locals drop in reverse order**, so a value declared later (which may depend on an earlier one) goes first. `conn` was declared last and dropped first.
- **Fields drop in declaration order**: `socket`, then `buffer`. If one field must outlive another (say, a buffer that must be flushed *through* a file), declare them in the order you want them dropped.
- **`Vec` elements drop in index order**.
- **Shadowing doesn't drop.** The first `x` is hidden by the second, but it still owns its value until the end of the block.
- **`let _ = expr` doesn't bind.** The value is dropped at the end of the statement, just like a temporary. `let _guard = lock()` and `let _ = lock()` mean very different things: the second releases the lock immediately. This is one of the most common real bugs in Rust code that uses guards.

## 7. What the Compiler Proved

Try to use a value after moving it:

```rust,compile_fail
struct Fd(i32);
impl Drop for Fd { fn drop(&mut self) {} }

fn main() {
    let a = Fd(3);
    let b = a;
    println!("{}", a.0);
    drop(b);
}
```

```console
error[E0382]: borrow of moved value: `a`
 --> moved.rs:6:20
  |
4 |     let a = Fd(3);
  |         - move occurs because `a` has type `Fd`, which does not implement the `Copy` trait
5 |     let b = a;
  |             - value moved here
6 |     println!("{}", a.0);
  |                    ^^^ value borrowed here after move
```

And try to make a resource owner `Copy`, so that `let b = a` would duplicate it:

```rust,compile_fail
#[derive(Clone, Copy)]
struct Fd(i32);
impl Drop for Fd { fn drop(&mut self) {} }
```

```console
error[E0184]: the trait `Copy` cannot be implemented for this type; the type has a destructor
```

A type with a destructor can't be implicitly copied, because two copies would both run the destructor.

**Proved by the compiler:**

- **No use after move.** Once ownership leaves a variable, the variable is dead.
- **No double release.** A value is dropped at most once: moved-from variables aren't dropped, and `Copy` types can't have destructors.
- **No release while borrowed.** You can't drop or move a value while a reference to it is alive (chapter 4 develops this). A `BorrowedFd<'a>` can't outlive the `File` it came from.
- **Release happens on every path out of a scope**: normal exit, early `return`, `?`, `break`, and panic unwinding.

**Not proved: still your job.**

- **That `drop` runs at all.** Leaking is safe in Rust. `mem::forget`, `Box::leak`, reference-counting cycles, and `process::exit` (chapter 1) all skip destructors, and safe code can do every one of them. Section 9 shows each.
- **That release succeeded.** `drop` can't return an error, so `File`'s `Drop` ignores errors from `close`. Section 10 shows how to handle them.
- **That the raw descriptor in your `unsafe` code is the one you think.** `Fd(3)` in the compile-fail examples is just an integer. Constructing an owner from a raw number is exactly what `FromRawFd::from_raw_fd` marks `unsafe`.

## 8. Observe

**List your open descriptors.** On macOS, `/dev/fd` lists the calling process's descriptors; on Linux, `/proc/self/fd` does. This chapter's crate has a small helper:

```rust,ignore
pub fn open_fds() -> Vec<i32>  // e.g. [0, 1, 2, 3]
```

Calling it before and after a scope is the simplest leak test there is. `rkv` turns it into a real test for its server (`code/rkv/tests/fd_leak.rs`): after a thousand connections open and close, the descriptor count must be back where it started.

**Watch the system calls.** On Linux, `strace -e trace=openat,close,write target/debug/fd_wrapper` shows exactly one `close(3)` per `openat` returning 3, at exactly the point where each owner's scope ends.

**Use `lsof`.** `lsof -p <pid>` shows each descriptor with the file it refers to. Run it against a process that has called `mem::forget` on a `File`, and the leaked file is still listed.

## 9. Break It

### Descriptors as bare integers

Here is the program Rust's ownership is protecting you from, written with raw libc calls:

```rust,ignore
{{#include ../../code/ch03-ownership/src/bin/c_style.rs:all}}
```

```console
$ cargo run -q -p ch03-ownership --bin c_style
log.txt    opened as fd 3
secret.txt opened as fd 3
write to stale fd 3 returned 11

log.txt:
log line 1

secret.txt:
password=hunter2
log line 2
```

![Bare integers: a stale descriptor finds a new file](../diagrams/ch03-fd-reuse.svg)

No error, no crash. The write "succeeded" (11 bytes), and your log line is now in the secrets file. Because `open` reuses the lowest free number, a stale descriptor almost always points at *something*, whichever file was opened next. In a multithreaded server, that might be another user's socket. Real bugs of exactly this shape have leaked data between connections in production systems.

The `Fd` wrapper makes this impossible in safe code: the only way to stop owning a descriptor is to drop it, and once it's dropped there is no variable left to write through.

### Leak on purpose

```rust,ignore
{{#include ../../code/ch03-ownership/src/bin/leak.rs:all}}
```

```console
$ cargo run -q -p ch03-ownership --bin leak
open fds at start: [0, 1, 2]
after forget:      [0, 1, 2, 3]
leaked string:     immortal!
cycle built; strong counts a=2 b=2
```

- `mem::forget` takes ownership and never drops. The descriptor stays open until the process exits.
- `Box::leak` turns a heap allocation into a `&'static mut` reference. That's useful for configuration that lives for the whole program, and a leak anywhere else.
- Two `Rc`s pointing at each other keep each other's count above zero. When `a` and `b` go out of scope the counts drop to 1, not 0, and neither "drop node" message is ever printed.

None of these is undefined behavior: no memory is used after being freed and nothing is freed twice. Rust's safety guarantee is about *that*, not about cleanup happening. A program can be memory-safe and still exhaust its descriptor limit.

## 10. Improve It

**Use `std`'s owners.** In real code you will rarely write `Fd` yourself. `File`, `TcpStream`, and `OwnedFd` already close on drop, and functions that only need to *use* a descriptor should take a borrowed one:

```rust
{{#include ../../code/ch03-ownership/src/bin/owned_fd.rs:all}}
```

```console
$ cargo run -q -p ch03-ownership --bin owned_fd
  fd 3 -> 16 bytes
  now an OwnedFd: 3
  a File again:   3
```

`describe` takes a `BorrowedFd<'_>`, so it can read the descriptor but can't close it or keep it beyond the call. `File → OwnedFd → File` conversions move ownership without any system call: the number stays 3 throughout.

**Close explicitly when the error matters.** `drop` can't report failure, and `close` *can* fail. On some file systems a delayed write error first shows up at `close`. For a file whose contents matter, give the owner a consuming `close` method:

```rust,ignore
{{#include ../../code/ch03-ownership/src/bin/fd_wrapper.rs:close}}
```

Taking `self` by value means the caller gives up ownership, so the value can't be used afterward and `drop` won't run again. For `File`, the equivalent is to call `file.sync_all()?` before letting it drop: that reports the write errors you care about, and chapter 18 explains why it's also the only way to know the data reached the disk.

**Order fields deliberately.** A struct holding a `BufWriter<File>` and something that must be flushed through it should declare them so the drop order is the one you need. When the order would be unclear to a reader, write an explicit `Drop` impl, or a `shutdown(self)` method, and make it obvious.

**Name your guards.** Write `let _guard = mutex.lock()`, never `let _ = mutex.lock()`. The underscore-prefixed name keeps the guard alive to the end of the scope.

**Break cycles with `Weak`.** When two `Rc`-owned objects must refer to each other, make one direction a `Weak` reference, which doesn't keep its target alive. Parent → child is strong; child → parent is weak.

## 11. Exercises

1. Remove the `println!` from `Fd::drop` and run `fd_wrapper` under `strace -e trace=openat,close` (Linux). Match each `close` to the line of source where the owner's scope ends.
2. Add a third field to `Conn` in `drop_order.rs` and give `Conn` its own `Drop` impl that prints "drop conn". Predict where that line appears relative to the field drops, then check.
3. Change `consume(b)` in `fd_wrapper.rs` to `consume_ref(&b)` with a new function that takes `&Fd`. Where is the descriptor closed now?
4. Write a function that opens 10,000 files in a loop without keeping them and call `mem::forget` on each. What error do you get, and at which iteration? Compare it with `ulimit -n`.
5. Fix the `Rc` cycle in `leak.rs` with `Weak` so that both "drop node" lines are printed.
6. `File::from_raw_fd` is `unsafe`. Write a short program that shows why: build two `File`s from the same raw descriptor using `from_raw_fd` and let both drop. What does `strace` (or the `Fd` wrapper's println) show? What could go wrong between the two closes in a multithreaded program?
7. Find three types in `std` (other than files and sockets) that release something on drop. What does each one release?

## 12. Checkpoint

You should now be able to answer:

- What are the three ownership rules, and how do they apply to a file descriptor?
- What does a move cost at runtime? What does it change?
- In what order are locals, struct fields, and `Vec` elements dropped? What is the difference between `let _ = x` and `let _x = x`?
- Why did the C-style program write a log line into the secrets file, and why is that impossible with an owning wrapper?
- What is the difference between `RawFd`, `BorrowedFd`, and `OwnedFd`?
- Why are leaks memory-safe, and name three ways to leak in safe Rust?
- Why can't `drop` report errors, and what should you do when a release error matters?

Next, [chapter 4](04-borrowing-slices-and-buffers.md) covers the other half of ownership: lending a value without giving it away, and the `(buffer, offset, length)` slice that every I/O call in this book is built on.
