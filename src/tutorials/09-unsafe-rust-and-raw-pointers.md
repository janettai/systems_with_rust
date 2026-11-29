# 9. `unsafe` Rust and Raw Pointers

## 1. Why This Exists

Every chapter so far has contained a few `unsafe` blocks, each with a `SAFETY` comment, and each one quietly asked you to trust it. They called libc, built a `File` from a raw descriptor, or forked a process. `std` itself is full of them: `Vec`, `String`, `split_at_mut`, `File`, and the allocator are all safe interfaces wrapped around `unsafe` code.

Systems programming eventually needs that layer: talking to the kernel and to C, managing memory by hand, building data structures the borrow checker can't verify. This chapter is about writing it *well*. That means knowing exactly what `unsafe` permits, what **undefined behavior** is and why it's worse than a crash, how to state the invariants an `unsafe` block relies on, how to build a safe API that no caller can misuse, and how to check all of this with **Miri**, an interpreter that catches undefined behavior as it happens.

## 2. Mental Model

`unsafe` doesn't turn off the borrow checker or the type system. It unlocks exactly five extra operations:

1. Dereference a raw pointer (`*const T`, `*mut T`).
2. Call an `unsafe fn` (including every foreign function).
3. Read or write a `static mut`.
4. Implement an `unsafe trait` (such as `Send`, `Sync`, `GlobalAlloc`).
5. Read a field of a `union`.

Each of these has preconditions the compiler can't check: that the pointer is valid, that the function's documented requirements hold, that no other thread is touching the static. Writing `unsafe { ... }` is a promise: **I have checked these preconditions myself.** The `// SAFETY:` comment is where you write down why the promise holds.

If the promise is false, the result is **undefined behavior** (UB): the program has broken a rule the compiler assumes is never broken, so the compiler's reasoning about your program no longer applies. UB isn't "it crashes". It might crash, return a wrong answer, appear to work today and break with the next compiler version, or work in debug builds and fail in release. Section 5 shows what it usually looks like: a program that runs and prints something plausible.

The goal is **soundness**: an `unsafe` implementation behind a safe API such that *no sequence of safe calls* can cause UB, however strange. A safe function must not have preconditions. If it does, it should be an `unsafe fn` that passes the obligation on to its caller.

![A sound abstraction: unsafe inside, impossible to misuse outside](../diagrams/ch09-sound.svg)

The pattern that makes soundness reviewable: keep the fields that the invariants depend on **private**, so that the only code that can break an invariant is inside one module. Then that module is all you need to read to be convinced.

## 3. The Raw Interface

The building blocks for writing `unsafe` code, all in `std`:

```rust,ignore
let p: *const T = &value;           // creating a raw pointer is safe
let p: *mut T = &mut value;         // so is this; only dereferencing is unsafe
unsafe { *p }                       // read through it
p.add(n), p.offset(n)               // pointer arithmetic, in units of T (stay in bounds!)
std::ptr::read(p), std::ptr::write(p, v)   // move a value out / in without dropping
std::ptr::copy_nonoverlapping(src, dst, n) // memcpy

std::mem::MaybeUninit<T>            // storage for a T that may not be initialized yet
    MaybeUninit::uninit()           //   create it uninitialized (safe)
    .write(value)                   //   initialize it (safe)
    .assume_init_read()             //   move the T out (unsafe: must be initialized)
    .assume_init_ref()              //   borrow the T (unsafe: same)

std::mem::transmute::<A, B>(a)      // reinterpret bits (very unsafe; rarely needed)
std::slice::from_raw_parts(p, len)  // build a slice from a pointer and a length
```

And the tool for checking it:

```console
$ rustup toolchain install nightly --component miri
$ cargo +nightly miri test          # run tests under Miri
$ cargo +nightly miri run -- args   # run a binary under Miri
```

Miri runs your program in an interpreter that tracks, for every byte of memory, whether it is allocated, initialized, and which references are allowed to access it. It's about 100 to 1,000 times slower than native code and can't run system calls beyond basic file and time operations, but within those limits it reports UB at the exact line where it happens.

## 4. Small Example

The canonical undefined behaviors, one function each. Here is the first, chapter 2's reallocation bug, which the borrow checker stopped when we used a reference. With a raw pointer, nothing stops it:

```rust,ignore
{{#include ../../code/ch09-unsafe/src/bin/ub.rs:uaf}}
```

The others in the same file:

```rust,ignore
{{#include ../../code/ch09-unsafe/src/bin/ub.rs:alias}}
```

```rust,ignore
{{#include ../../code/ch09-unsafe/src/bin/ub.rs:uninit}}
```

```rust,ignore
{{#include ../../code/ch09-unsafe/src/bin/ub.rs:invalid}}
```

```rust,ignore
{{#include ../../code/ch09-unsafe/src/bin/ub.rs:oob}}
```

## 5. Build and Run

Run each natively:

```console
$ for m in uaf alias uninit invalid oob; do target/debug/ub $m; done
2
2
false
0
```

No crashes, no errors. The use-after-free printed `2` (the vector held `1` at index 0: we read whatever occupied the freed memory by then). The aliasing case printed `2`, which looks right. The uninitialized branch silently printed nothing. The `bool` holding the byte `2` printed `false`, a value it never had. The out-of-bounds read returned `0`, the byte that happened to be next. **This is what UB looks like most of the time**: plausible output, no signal that anything is wrong.

Now run the same code under Miri:

```console
$ cargo +nightly miri run -q -p ch09-unsafe --bin ub -- uaf
error: Undefined Behavior: memory access failed: alloc798 has been freed, so this pointer is dangling
  --> ch09-unsafe/src/bin/ub.rs:10:22
   |
10 |     let x = unsafe { *first }; // reads the old, freed buffer
   |                      ^^^^^^ Undefined Behavior occurred here
   |
help: alloc798 was allocated here:
  --> ch09-unsafe/src/bin/ub.rs:7:17
   |
 7 |     let mut v = vec![1, 2, 3, 4];
   |                 ^^^^^^^^^^^^^^^^
help: alloc798 was deallocated here:
  --> ch09-unsafe/src/bin/ub.rs:9:5
```

Every case is caught, with the line where the rule was broken:

| Mode | Native result | Miri says |
|---|---|---|
| `uaf` | prints `2` | `alloc798 has been freed, so this pointer is dangling` |
| `alias` | prints `2` | `that tag does not exist in the borrow stack for this location` |
| `uninit` | prints nothing | `constructing invalid value of type u32: encountered uninitialized memory` |
| `invalid` | prints `false` | `constructing invalid value of type bool: encountered 0x02` |
| `oob` | prints `0` | `attempting to access 1 byte, but got alloc798+0x3 which is at or beyond the end of the allocation of size 3 bytes` |

## 6. What the Machine Did

Each native result has a mechanical explanation, and none of them is guaranteed:

- **`uaf`**: `push` allocated a bigger buffer, copied the four values, and freed the old one. Once freed, that memory belongs to the allocator again, which may reuse it for anything, including its own bookkeeping, so the read found a different number. On another allocator, or another run, it might find `1` and appear to work.
- **`alias`**: the CPU happily performs two increments through two pointers to the same location. The UB is in the compiler's assumptions: `&mut u32` promises *exclusive* access, so the optimizer may keep `*a` in a register and write it back later, overwriting `b`'s update. In this tiny program it didn't; in a larger one it might.
- **`uninit`**: there was no value. The compiler is allowed to assume an uninitialized `u32` is *any* value it likes, even a different one at each use, and here it removed the branch entirely.
- **`invalid`**: a `bool` must be 0 or 1. The code generated to print it tested a single bit pattern, and `2` fell through to "false". With `match b { true => .., false => .. }` the compiler is allowed to generate a jump table with two entries, and `2` jumps somewhere arbitrary.
- **`oob`**: computing `p.add(3)` (one past the end) is allowed. Reading it isn't. The byte there belonged to something else on the stack.

The `alias` case needs one more idea. Miri checks the aliasing rules with a model called **Stacked Borrows** (an alternative, Tree Borrows, is enabled with `-Zmiri-tree-borrows`). Every reference gets a tag, and each memory location keeps a stack of tags allowed to access it. Creating `b` from the raw pointer pushes `b`'s tag and *removes* `a`'s, because a new `&mut` asserts exclusivity. Using `a` afterward finds its tag gone, and Miri reports exactly that. The rule to remember: **creating a `&mut` invalidates every other reference to the same memory**, even if the old one is never used "at the same time".

### Building something real: a ring buffer

Now the useful part: building something real with `unsafe`. A fixed-capacity FIFO queue that stores items inline with no heap allocation, using `MaybeUninit` slots so that empty slots don't need a dummy value:

```rust,ignore
{{#include ../../code/ch09-unsafe/src/lib.rs:struct}}
```

![RingBuf<T, 8>: which slots are initialized?](../diagrams/ch09-ring.svg)

```rust,ignore
{{#include ../../code/ch09-unsafe/src/lib.rs:impl}}
```

Read the `unsafe` blocks against the invariants. `pop` reads slot `head` only when `len > 0`, which by invariant 2 means it's initialized, and then shrinks the range so that slot is never read again. `peek` returns a reference that borrows `self`, so the borrow checker prevents a `pop` while it's alive. `push` doesn't need `unsafe` at all: `MaybeUninit::write` is safe. `Drop` pops every remaining item, because `MaybeUninit` never drops its contents on its own. And the fields are private, so no code outside this module can break an invariant.

The tests exercise wraparound, a full buffer, and dropping:

```rust,ignore
{{#include ../../code/ch09-unsafe/src/lib.rs:tests}}
```

```console
$ cargo test -q -p ch09-unsafe
test result: ok. 3 passed; 0 failed
$ cargo +nightly miri test -q -p ch09-unsafe
test result: ok. 3 passed; 0 failed
```

Passing under Miri is a much stronger statement than passing natively. Natively, a test only shows the output was right. Under Miri, it shows that no step along the way read uninitialized memory, used freed memory, or broke the aliasing rules.

## 7. What the Compiler Proved

**Proved by the compiler:**

- **Everything outside the `unsafe` blocks** is still fully checked: types, borrows, lifetimes. `peek`'s returned reference is tied to `&self` exactly as in safe code.
- **`unsafe` operations are marked.** You can't dereference a raw pointer or call `assume_init_read` by accident; every place a promise is made is visible and searchable.
- **With the workspace lints in `code/Cargo.toml`** (`unsafe_op_in_unsafe_fn`, `clippy::undocumented_unsafe_blocks`), every `unsafe` block must also carry a `SAFETY` comment, or the build warns.

**Not proved: still your job.**

- **That the promises are true.** The compiler takes every `unsafe` block at its word.
- **That the API is sound.** A safe function that can be called in a way that causes UB compiles without complaint (section 9).
- **That `Drop` cleans up.** Forgetting to drop the contents of `MaybeUninit` slots leaks them, and nothing warns you.
- **That the program has no UB.** Tests passing natively prove little. Miri catches UB on the paths your tests execute, and nothing on the ones they don't.

## 8. Observe

**Run your tests under Miri routinely.** Any crate with `unsafe` code should have `cargo +nightly miri test` in CI. Useful flags, passed through `MIRIFLAGS`:

```console
$ MIRIFLAGS="-Zmiri-tree-borrows" cargo +nightly miri test       # the newer aliasing model
$ MIRIFLAGS="-Zmiri-backtrace=full" cargo +nightly miri run ...   # full stack on errors
$ MIRIFLAGS="-Zmiri-many-seeds=0..16" cargo +nightly miri test   # vary scheduling and allocation
```

**Know Miri's limits.** It can't run most system calls (sockets, `mmap`, `fork`), foreign functions, or inline assembly. Structure code so the `unsafe` logic can be tested without them, as `RingBuf` can. For code that must cross into C, use AddressSanitizer (`RUSTFLAGS=-Zsanitizer=address` on nightly) or macOS's Guard Malloc.

**Find every promise in a codebase.** `grep -rn "unsafe" src/` lists them. Each should be next to a `SAFETY:` comment you can check against the invariants it cites. `cargo geiger` counts `unsafe` usage across your dependencies too.

## 9. Break It

Three broken versions of the ring buffer, each with a plausible-looking `SAFETY` comment:

```rust,ignore
{{#include ../../code/ch09-unsafe/src/bin/ring_bugs.rs:double}}
```

```rust,ignore
{{#include ../../code/ch09-unsafe/src/bin/ring_bugs.rs:unsound}}
```

And a third with no `Drop` impl at all.

| Bug | Native | Miri |
|---|---|---|
| `pop` forgets `len -= 1`, two pops return the same `String` | killed, status 133 (`malloc` detects the double free and traps) | `encountered a dangling reference (use-after-free)` while dropping the second copy |
| safe `get(i)` with no bounds/init check | prints `7` (garbage) | `reading memory ... but memory is uninitialized` |
| no `Drop` impl | exits normally | `memory leaked: alloc819 (Rust heap, size: 11, align: 1)` |

The second one matters most. At the call site, `r.get(5)` is entirely safe code: no `unsafe` keyword anywhere. The bug is in `get`'s signature: it claims to be safe while having a precondition ("only pass valid indices") that safe code is free to violate. **A safe function with a precondition is an unsound API**, even if every current caller happens to respect it. The fix is either to check (return `Option<&T>`) or to mark it `unsafe fn` and document the precondition as a `# Safety` section, so callers must write `unsafe` and justify it themselves.

### Case study: memory-mapped files

A memory map asks the kernel to make a file's pages appear directly in your address space. Reading the file becomes reading a slice, with no `read` calls and no copies:

![A memory map: file pages appear in your address space](../diagrams/ch09-mmap.svg)

```rust
{{#include ../../code/ch09-unsafe/src/bin/mmap.rs:all}}
```

```console
$ cargo run -q -p ch09-unsafe --bin mmap
mapped 1048576 bytes at 0x104dbc000, sum = 1048576
$ cargo run -q -p ch09-unsafe --bin mmap -- truncate
mapped 1048576 bytes at 0x104b4c000, sum = 1048576
file truncated to 0 bytes; reading map[0]...
$ echo $?
138
```

Why is `Mmap::map` `unsafe`? It returns something that derefs to `&[u8]`, and a `&[u8]` promises that the bytes won't change and will stay readable for as long as the reference lives. The `memmap2` crate can't keep that promise, because the file belongs to the file system, not to your program: another process can write to it (so your "immutable" slice changes under you) or truncate it. Here the truncation removed the pages, and the next access, an ordinary bounds-checked slice index, killed the process with `SIGBUS` (status 128 + 10). No Rust code can prevent this, so the caller must promise that nothing else will modify the file. That's an honest `unsafe` API: the precondition is real, and it is passed to the one party who can know whether it holds.

## 10. Improve It

**Write the invariants down, on the type.** `RingBuf`'s doc comment lists the two invariants, and every `SAFETY` comment refers back to them. A reviewer can check each block in isolation: "is this read inside the live range?"

**Make the unsafe region small and private.** Keep fields that invariants depend on private, keep `unsafe` blocks to a few lines, and do the safe work (bounds checks, arithmetic) outside them. The smaller the region, the easier it is to convince yourself and others.

**Prefer the safe tool when there is one.** `MaybeUninit::write` instead of `ptr::write`; slices and `split_at_mut` instead of pointer arithmetic; `std::array::from_fn` instead of initializing an array with `MaybeUninit` by hand; `bytemuck` or `zerocopy` instead of `transmute` for reinterpreting bytes.

**Make preconditions explicit in the type system.** If a function has a precondition you can't check cheaply, make it an `unsafe fn` with a `# Safety` section, and add a safe wrapper that checks. `std` does this everywhere: `get_unchecked` beside `get`, `from_utf8_unchecked` beside `from_utf8`.

**Test under Miri, and test the edges.** Wraparound, full and empty, dropping with items inside, zero-sized types (`RingBuf<(), 4>`), types with destructors. Miri turns each of those tests into a proof that the path is free of UB.

**Prefer `pread` over `mmap` for data you don't control.** Memory maps are excellent for read-only data that only your program writes (and are how many databases read their files), but every access can fault. `rkv` reads values with `read_exact_at` (chapter 6), which turns a truncated file into an `io::Error` instead of a signal.

## 11. Exercises

1. Run the `alias` example under Miri with `-Zmiri-tree-borrows`. Is it still reported? Rewrite it so both increments go through the raw pointer `p` directly. Does Miri accept that? Why?
2. Add `fn push_overwrite(&mut self, value: T) -> Option<T>` to `RingBuf`, which overwrites (and returns) the oldest item when full. Write its `SAFETY` comment first, then the code, then a Miri test.
3. Implement `Iterator` for `&RingBuf<T, N>` (iterating oldest to newest without removing). What lifetime does `Item = &'a T` need, and why is the iterator sound?
4. Run `cargo +nightly miri test` with `RingBuf<(), 4>` and `RingBuf<Box<[u8; 1024]>, 2>` in a test. Do zero-sized types need special care in this implementation?
5. Make `get` from `ring_bugs.rs` sound in two different ways: once returning `Option<&T>`, once as an `unsafe fn` with a `# Safety` doc section. Which would you expose publicly?
6. In `mmap.rs`, instead of truncating, *write* to the file through another handle while the map is alive, then read the map again. What does the program observe? Which promise of `&[u8]` was broken?
7. Find three `unsafe` blocks in this book's earlier chapters. For each, identify the precondition, check that the `SAFETY` comment justifies it, and decide whether it could be replaced by a safe API (from `std` or `rustix`).

## 12. Checkpoint

You should now be able to answer:

- What five operations does `unsafe` unlock? What does it *not* turn off?
- What is undefined behavior, and why is "it printed the right answer" not evidence of its absence?
- What does it mean for an abstraction to be sound? Why is a safe function with a precondition unsound?
- What are `RingBuf`'s invariants, and how does each `unsafe` block rely on them?
- What does Miri check, how do you run it, and what can't it run?
- Why does creating a second `&mut` from a raw pointer invalidate the first?
- Why is `Mmap::map` `unsafe`, and what happened when the promise was broken?

Next, [chapter 10](10-ffi-calling-c-and-being-called-by-c.md) crosses the other big `unsafe` boundary: calling C libraries from Rust and exposing Rust to C.
