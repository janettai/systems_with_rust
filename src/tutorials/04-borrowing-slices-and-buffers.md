# 4. Borrowing, Slices, and Buffers

## 1. Why This Exists

Chapter 3 gave every resource one owner. But most code that touches a buffer or a descriptor doesn't own it: a parser reads bytes it didn't allocate, a logger writes to a file it didn't open, a function inspects a socket and hands it back. If the only way to use a value were to own it, every one of these would need a copy or a transfer and back.

Borrowing is the other half of ownership: **use a value without taking responsibility for it**, for a limited, compiler-checked period. For systems programming the most important borrowed type is the **slice**, a view into part of a buffer. Every I/O call in the rest of this book reads into or writes from a slice. This chapter builds the habits that make that fast (no copies), and safe (no view outlives its buffer, no one writes while another reads).

## 2. Mental Model

A borrow is a reference with two rules attached:

- **Many readers or one writer.** At any point, a value may have any number of shared borrows (`&T`) *or* exactly one mutable borrow (`&mut T`), never both.
- **A borrow can't outlive its owner.** The value must stay alive, and in place, for as long as any borrow of it is in use.

A borrow's **lifetime** is the region of code where it is in use: from where it is created to its last use, not to the end of the enclosing block. The rules are about whether these regions overlap:

![Borrows live from creation to last use, and must not conflict](../diagrams/ch04-borrow-timeline.svg)

`whole` and `first_word` overlap each other, and that's fine: they only read. `tail` writes, so its region must overlap nothing, and it doesn't, because the shared borrows were last used on line 4. Use `first_word` again on line 7 and its region stretches across `tail`'s, which the compiler rejects.

A **slice**, `&[T]` or `&mut [T]`, is a borrow of a contiguous run of elements: a pointer to the first one and a length. Chapter 2 measured it: 16 bytes, a fat pointer. It is the `(buffer, offset, length)` triple from the OCaml book and from C's `read(fd, buf + off, len)`, packaged as one value with the bounds checked:

![Slices are views: (pointer, length) into one buffer](../diagrams/ch04-slices.svg)

Making a slice copies nothing. `&buf[10..13]` computes a pointer and a length, checks that `10 ≤ 13 ≤ buf.len()`, and that's all.

## 3. The Raw Interface

The kernel's I/O calls are defined in terms of exactly this triple:

```c
ssize_t read(int fd, void *buf, size_t count);         // fill up to count bytes at buf
ssize_t write(int fd, const void *buf, size_t count);  // send up to count bytes from buf
```

`std`'s I/O traits use slices instead:

```rust,ignore
pub trait Read {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize>;
}
pub trait Write {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize>;
    fn flush(&mut self) -> io::Result<()>;
}
```

The types carry the contract: `read` needs a **mutable** slice (the kernel will write into it), `write` needs only a **shared** one (the kernel just reads from it). Both return how many bytes were transferred, which may be fewer than the slice length. That's a short read or write, and chapter 7 is about handling it.

The slice operations this chapter relies on:

```rust,ignore
&buf[a..b]  &buf[..n]  &mut buf[n..]           // sub-slices (bounds-checked; panic if out of range)
buf.split_at_mut(mid) -> (&mut [T], &mut [T])  // two disjoint mutable halves
buf.copy_within(src_range, dest)               // memmove inside one buffer
dst.copy_from_slice(src)                       // memcpy between two (lengths must match)
buf.iter().position(|&b| b == b'\n')           // search without allocating
std::str::from_utf8(bytes) -> Result<&str, _>  // check, then view the same bytes as text
```

## 4. Small Example

The two rules on one buffer:

```rust
{{#include ../../code/ch04-borrowing/src/bin/aliasing.rs:all}}
```

```console
$ cargo run -q -p ch04-borrowing --bin aliasing
12 / hello
hello WORLD!
WORLD WORLD!
```

`split_at_mut` is how you get two mutable borrows of one buffer: it proves they don't overlap by splitting at an index. You couldn't write `let left = &mut buf[..6]; let right = &mut buf[6..];` yourself; the compiler doesn't reason about index ranges, so it sees two mutable borrows of `buf`. `split_at_mut` is a small piece of `unsafe` code inside `std` that makes the promise for you.

## 5. Build and Run

A parser that returns views into its input instead of copies:

```rust,ignore
{{#include ../../code/ch04-borrowing/src/bin/parse_borrowed.rs:parse}}
```

To see the difference, this chapter's crate installs a global allocator that counts every allocation. Chapter 21 explains how; here it's just a measuring tool:

```rust,ignore
{{#include ../../code/ch04-borrowing/src/bin/parse_borrowed.rs:main}}
```

```console
$ cargo run -q -p ch04-borrowing --bin parse_borrowed
borrowed (&str views)             9 allocations     65408 bytes
owned (String copies)          2009 allocations    125892 bytes
borrowed[42] = ("x-header-42", "value number 42"), key starts 1198 bytes into input
```

Both functions produce the same 1,000 pairs. The borrowing version allocates only the `Vec` that holds them (9 allocations as it doubles to fit 1,000 entries). The owning version adds two `String`s per header: 2,000 extra allocations and twice the memory. And `borrowed[42]`'s key isn't a copy of `"x-header-42"`. It *is* the bytes at offset 1198 of `input`.

## 6. What the Machine Did

The signature `fn parse_headers(input: &str) -> Vec<(&str, &str)>` hides a lifetime. Written out in full:

```rust,ignore
fn parse_headers<'a>(input: &'a str) -> Vec<(&'a str, &'a str)>
```

It says: the returned `&str`s borrow from `input`, so they may be used only while `input` is alive and unchanged. The compiler infers this (the **lifetime elision** rules: one input reference, so outputs borrow from it), and then enforces it at every call site.

At runtime there is no trace of the lifetime. Each `(&str, &str)` is four words: two pointers into `input` and two lengths. `split_once`, `trim`, and `lines` compute new pointers and lengths by scanning bytes; none of them allocates.

The same idea, applied to I/O, gives a reader that processes a stream of any length through one fixed buffer:

```rust,ignore
{{#include ../../code/ch04-borrowing/src/bin/line_reader.rs:reader}}
```

```console
$ printf 'SET apple red\nGET apple\nDEL banana\nPING' | cargo run -q -p ch04-borrowing --bin line_reader
  1: SET apple red
  2: GET apple
  3: DEL banana
  4: PING
```

With a 16-byte buffer, almost every line straddles two reads. Here is what the buffer holds after each read:

![One 16-byte buffer, lines that straddle reads](../diagrams/ch04-line-reader.svg)

Three slices do all the work:

- `&mut buf[filled..]` is passed to `read`: "put new bytes here, after what I already have". This is the offset in `(buffer, offset, length)`.
- `&buf[start..start + pos]` is handed to `on_line`: a borrowed view of one complete line, valid only during the callback.
- `buf.copy_within(start..filled, 0)` slides the incomplete tail to the front. It's the only copy in the loop, and it moves at most one partial line.

This is the skeleton of every protocol parser in this book. Chapter 12 builds `rkv`'s frame decoder in exactly this shape.

## 7. What the Compiler Proved

Two mistakes, both caught before the program runs. A view that outlives its buffer:

```rust,compile_fail
fn first_line(buf: &[u8]) -> &[u8] {
    buf.split(|&b| b == b'\n').next().unwrap_or(&[])
}

fn main() {
    let line;
    {
        let data = b"GET apple\nSET b 2\n".to_vec();
        line = first_line(&data);
    }
    println!("{line:?}");
}
```

```console
error[E0597]: `data` does not live long enough
  --> dangle.rs:8:27
   |
 7 |         let data = b"GET apple\nSET b 2\n".to_vec();
   |             ---- binding `data` declared here
 8 |         line = first_line(&data);
   |                           ^^^^^ borrowed value does not live long enough
 9 |     }
   |     - `data` dropped here while still borrowed
10 |     println!("{line:?}");
   |                ---- borrow later used here
```

And a write while a view is alive:

```rust,compile_fail
fn main() {
    let mut buf = *b"hello world!";
    let word = &buf[..5];
    buf[0] = b'J';
    println!("{word:?}");
}
```

```console
error[E0506]: cannot assign to `buf[_]` because it is borrowed
 --> alias.rs:4:5
  |
3 |     let word = &buf[..5];
  |                 --- `buf[_]` is borrowed here
4 |     buf[0] = b'J';
  |     ^^^^^^^^^^^^^ `buf[_]` is assigned to here but it was already borrowed
5 |     println!("{word:?}");
  |                ---- borrow later used here
```

In the line reader, the same rule is what keeps the callback honest: `on_line` receives `&buf[...]`, and it can't stash that slice anywhere that outlives the call, because the next `read` will overwrite those bytes. If you try, the compiler tells you the borrow doesn't live long enough. If you need to keep a line, you must copy it (`line.to_vec()`), and that copy is then visible in the code.

**Proved by the compiler:**

- **No dangling views.** A slice or `&str` can't outlive the buffer it points into.
- **No reads of half-written data.** While anyone holds a `&mut`, nobody else can read, so no one sees a buffer mid-update. (Chapter 13 shows this same rule is what makes data races impossible across threads.)
- **No reallocation under a view.** Chapter 2's `Vec::push` example is this rule again.
- **Every slice access is in bounds**, checked at runtime where the compiler can't prove it statically. Out of bounds is a panic, never a silent read of neighboring memory.

**Not proved: still your job.**

- **That you didn't copy unnecessarily.** `to_string()`, `to_vec()`, `clone()`, and `format!` all compile happily. The counting allocator (section 8) is how you find them.
- **That bytes are the text you expect.** `&[u8]` makes no promises about encoding. Converting to `&str` checks UTF-8 at runtime, and section 9 shows the choices when it fails.
- **That a buffer is big enough.** The line reader returns an error for a line longer than its buffer; deciding the limit (and what to do at it) is a design decision, not a type error.

## 8. Observe

**Count allocations.** This is the whole counting allocator from this chapter's crate:

```rust,ignore
{{#include ../../code/ch04-borrowing/src/lib.rs:counting}}
```

It wraps the system allocator and adds one to a counter per allocation. Install it with `#[global_allocator]` in any binary and wrap the code you care about in `measure(...)`. Two habits it builds: notice when an allocation count scales with the *input* (one per line, one per header) rather than staying constant, and notice which `.to_string()` caused it.

**Check that a slice is a view.** Compare pointers: `slice.as_ptr() as usize - buf.as_ptr() as usize` gives the slice's offset into the buffer, as `parse_borrowed` printed for header 42. If a "view" has a pointer outside the buffer's range, something copied.

**Watch the reads.** On Linux, `printf '...' | strace -e trace=read target/debug/line_reader` shows each `read(0, ..., 16)` call. Note the third argument shrinking to 14 and then 10: that's `buf[filled..].len()`, the space left after the kept partial line.

## 9. Break It

### Text that isn't UTF-8

```rust
{{#include ../../code/ch04-borrowing/src/bin/text_types.rs:all}}
```

```console
$ cargo run -q -p ch04-borrowing --bin text_types
Ok("café")
Err("incomplete utf-8 byte sequence from index 3")
lossy: borrowed "café"
lossy: owned    "caf�" (had to copy and repair)
path display: caf�
to_str:       None
as bytes:     [99, 97, 102, 233]
```

The same four letters in two encodings. `from_utf8` on valid input returns a `&str` that *is* the input bytes; on invalid input it refuses. `from_utf8_lossy` returns a `Cow`: **borrowed** when the bytes were already valid (no copy), **owned** when it had to allocate a repaired copy with `�` in place of the bad bytes. A file name can contain any bytes except `/` and NUL, so `Path` is built on `OsStr`, not `str`: displaying it may need repair, `to_str` may fail, and the original bytes are always recoverable.

| Type | Holds | Guarantees |
|---|---|---|
| `&[u8]` | any bytes | none |
| `&str` | bytes | valid UTF-8 |
| `&OsStr` | bytes (on Unix) | whatever the OS accepts in names, arguments, environment |
| `&Path` | an `OsStr` | the same, with path operations (`join`, `extension`, …) |

Each has an owned counterpart: `Vec<u8>`, `String`, `OsString`, `PathBuf`.

### A line longer than the buffer

```console
$ printf 'SET apple red\nGET apple\nDEL banana\na line that is too long for sixteen\n' \
    | cargo run -q -p ch04-borrowing --bin line_reader
  1: SET apple red
  2: GET apple
  3: DEL banana
Error: Custom { kind: InvalidData, error: "line longer than buffer" }
```

With a fixed buffer there must be a limit, and the reader enforces it rather than growing without bound. This is the same decision a network server makes about maximum request size, and chapter 12 makes it for `rkv`: an attacker who can send an unbounded "line" can otherwise make you allocate unbounded memory.

### Keep a borrowed line

Change the callback in `line_reader`'s `main` to push each `line` into a `Vec<&[u8]>` declared outside the loop. Read the compiler's error and explain it in terms of the line-reader diagram: what happens to the bytes a stored slice points at, on the next read?

## 10. Improve It

**Accept the most general borrowed type.** Take `&[u8]` instead of `&Vec<u8>`, `&str` instead of `&String`, `&Path` instead of `&PathBuf`. Callers with any owner (a `Vec`, an array, a `Box<[u8]>`, a sub-slice) can all pass one. For I/O, take `impl Read` or `&mut impl Write` rather than a specific file type.

**Return borrows when the input outlives the output.** A parser that returns views (as `parse_headers` does) costs one allocation instead of thousands. When the caller needs to keep results beyond the input's life, let *them* copy: `.map(|(k, v)| (k.to_owned(), v.to_owned()))`.

**Use `Cow` when you usually don't need to copy.** `from_utf8_lossy` shows the pattern: borrow on the common path, allocate only when the data needs changing. Functions that normalize input (unescaping, trimming, case-folding) are good candidates.

**Reuse buffers.** The line reader allocates nothing per line, because one buffer serves the whole stream. The same goes for output: keep a `Vec<u8>` and `clear()` it each iteration instead of building a new one. `clear` keeps the capacity.

**Make the copies visible.** When a copy *is* needed, write it explicitly (`to_vec()`, `to_owned()`) at the point where data moves from a short-lived buffer into long-lived storage. Then a reader can find every copy in the program by searching for those calls.

## 11. Exercises

1. Write `fn split_first_word(s: &str) -> (&str, &str)` that returns the first whitespace-separated word and the rest, with no allocation. Write out its full signature with explicit lifetimes.
2. Try to write `fn longest(a: &str, b: &str) -> &str` without lifetime annotations. Read the error, add the annotation it asks for, and explain what it promises the caller.
3. Change `line_reader`'s buffer to 4 bytes and to 4096 bytes. Which inputs now fail? With the 4096-byte buffer, how many `read` calls does `strace` show for this chapter's sample input?
4. Modify `parse_headers` to skip lines that start with `#`, without allocating. Confirm with `measure` that its allocation count didn't change.
5. Use `split_at_mut` to write `fn swap_halves(buf: &mut [u8])` for even-length buffers. Then write it again with `buf.rotate_left`. Which is clearer?
6. Write a function that takes `&[u8]` and returns `Cow<str>`: borrowed if the input is valid UTF-8 and contains no `\r`, owned (with `\r\n` replaced by `\n`) otherwise. Count allocations for both cases.
7. Create a file whose name is the byte `0xff` (`touch "$(printf '\xff')"`) and list the current directory with `std::fs::read_dir`. Print each name with `display()`, with `to_str()`, and with `as_bytes()`.

## 12. Checkpoint

You should now be able to answer:

- What are the two borrowing rules? What is a borrow's lifetime: where does it start and end?
- What exactly is a slice at runtime, and what does making one cost?
- Why does `Read::read` take `&mut [u8]` and `Write::write` take `&[u8]`?
- In the line reader, which slice is the "offset", which slice is handed out, and what is the one copy?
- What does the compiler guarantee about a `&str` returned from a parser? What does it not guarantee about the bytes?
- What's the difference between `[u8]`, `str`, `OsStr`, and `Path`, and why are file names `OsStr`?
- How do you find unnecessary copies in a program?

Next, [chapter 5](05-errors-at-the-system-boundary.md) looks at what comes back when the kernel says no: `errno`, `io::Error`, interrupted and partial operations, and how to design error types for systems code.
