# 2. Memory: Stack, Heap, and Layout

## 1. Why This Exists

Chapter 1 drew the process as three parts and left the address space as a box labeled "memory". Every systems question that follows depends on what is inside that box. When we read from a file, which bytes receive the data? When we pass a buffer to the kernel, where is it, and for how long is it valid? When a server handles ten thousand connections, how much memory does each one cost?

Rust makes some of these questions easy to answer and others easy to forget. This chapter opens the box: where values live, how big they are, why they're laid out the way they are, and what really happens when a `Vec` grows. By the end you should be able to look at a type and say how many bytes it occupies and where those bytes are.

## 2. Mental Model

A process sees one large, private range of addresses. Most of that range is unmapped: touching it is an error. The parts that *are* mapped have different jobs and different rules.

![The process address space, high to low](../diagrams/ch02-address-space.svg)

- **Code and read-only data** are loaded from the executable. Machine code, string literals, and immutable `static`s live here. They can't be written; a write would crash.
- **Mutable statics** (a `static` holding an atomic or a `Mutex`, or `static mut`) live in a writable segment, also loaded from the executable.
- **The heap** is memory the program requests at runtime from an **allocator** (normally the C library's `malloc`). It can be any size and can outlive the function that requested it. `Box`, `Vec`, and `String` keep their contents here.
- **The stack** holds one **frame** per active function call: its local variables, saved registers, and the address to return to. It grows downward as calls nest and shrinks as they return. Each thread has its own stack of fixed maximum size; the main thread's is typically 8 MiB, and threads spawned with `std::thread` get 2 MiB by default.

The stack is fast because allocating on it is a single subtraction: the CPU's **stack pointer** moves down by the size of the frame. Freeing is the matching addition when the function returns. Nothing is erased; the old bytes are simply below the stack pointer, waiting to be overwritten.

![Each call pushes a frame; the stack grows down](../diagrams/ch02-stack-frames.svg)

The heap is flexible because it isn't tied to a call. Asking for heap memory is a function call into the allocator, which must find a free block of the right size, record that it's in use, and later take it back. That costs more than moving a pointer. Usually it's still cheap, but not free.

Rust's rule for choosing is mostly made for you: **every value has a size known at compile time and lives wherever its owner puts it**, normally the stack. Types that need a variable or large amount of storage (`Vec`, `String`, `Box`) are small fixed-size headers that live on the stack and *point to* heap memory they own.

## 3. The Raw Interface

The memory questions in this chapter are answered by a handful of functions in `std::mem` and methods on the standard containers:

```rust,ignore
std::mem::size_of::<T>() -> usize    // bytes one T occupies
std::mem::align_of::<T>() -> usize   // T's address must be a multiple of this
std::mem::size_of_val(&value)        // size of a value, including unsized ones like [T]

Vec::len(&self) / Vec::capacity(&self) / Vec::as_ptr(&self)
String::len(&self) / String::capacity(&self) / String::as_ptr(&self)
format!("{:p}", &x)                  // print an address
```

Underneath, heap allocation is the C library's interface:

```c
void *malloc(size_t size);
void  free(void *ptr);
void *realloc(void *ptr, size_t new_size);
```

Rust doesn't call these directly from your code. `Box`, `Vec`, and `String` go through Rust's **global allocator**, which by default is the system `malloc`. Chapter 21 replaces it. The allocator in turn gets large blocks from the kernel with `mmap` (or `brk` on Linux) and carves them up, so most allocations never make a system call at all.

**Alignment** is the less familiar half. A `u32` must start at an address divisible by 4, a `u64` at one divisible by 8. CPUs load aligned values in one operation; on some architectures a misaligned load is slow, and on others it's a crash. The compiler arranges every value so its alignment holds, and that requirement shapes how structs are laid out.

## 4. Small Example

Where does each kind of value live? Print some addresses:

```rust
{{#include ../../code/ch02-memory/src/bin/addresses.rs:all}}
```

How big is each type? Ask the compiler:

```rust
{{#include ../../code/ch02-memory/src/bin/layout.rs:structs}}
```

```rust,ignore
{{#include ../../code/ch02-memory/src/bin/layout.rs:main}}
```

(`show!` is a small macro in the same file that prints `size_of` and `align_of` for each type.)

## 5. Build and Run

```console
$ cargo run -q --release -p ch02-memory --bin addresses
code    fn main         0x1000ec9a4
rodata  "hello"         0x100124770
static  COUNTER         0x100124778
heap    Box<u64>        0x100735470
stack   on_stack        0x16fd124b8
  local in frame 1: 0x16fd12474
  local in frame 2: 0x16fd12434
  local in frame 3: 0x16fd123f4
```

The exact numbers change between runs: the OS randomizes where each region is placed (**address space layout randomization**, ASLR) so that attackers can't predict them. The *relationships* don't change: code, constant data, and statics are close together; the heap is above them; the stack is far away at high addresses; and each nested call's local is lower than its caller's. In the release build each `deeper` frame is exactly `0x40` = 64 bytes below the previous one.

```console
$ cargo run -q -p ch02-memory --bin layout
u8                     size  1  align 1
u16                    size  2  align 2
u32                    size  4  align 4
u64                    size  8  align 8
u128                   size 16  align 16
usize                  size  8  align 8
char                   size  4  align 4
bool                   size  1  align 1
()                     size  0  align 1

InC                    size 12  align 4
InRust                 size  8  align 4

&u8                    size  8  align 8
Box<u64>               size  8  align 8
Option<Box<u64>>       size  8  align 8
Option<u32>            size  8  align 4
Option<&u8>            size  8  align 8

&str                   size 16  align 8
&[u8]                  size 16  align 8
String                 size 24  align 8
Vec<u8>                size 24  align 8
Box<[u8]>              size 16  align 8
Box<dyn Debug>         size 16  align 8

InRust field offsets: b=0 c=4 a=6
```

These numbers are for a 64-bit target, where pointers and `usize` are 8 bytes. Every line of this output is worth explaining, and the next section does.

## 6. What the Machine Did

### Where things landed

The first diagram in this chapter is drawn from the `addresses` run above. Matching it against the process's real memory map (section 8) shows:

- `main` and the string literal `"hello"` are in the executable's code segment (`__TEXT` on macOS, `.text` and `.rodata` on Linux). So is `COUNTER`: an immutable `static` of a plain integer never changes, so the compiler can put it in read-only memory.
- The `Box<u64>` points into a region the allocator got from the kernel.
- `on_stack` and the locals in `deeper` are in the main thread's stack region. Each call to `deeper` moved the stack pointer down by 64 bytes: room for the return address, a saved register or two, and `local`.

### Padding and field order

Struct layout follows from alignment. In `InC`, `#[repr(C)]` asks for C's rules: fields in declaration order, each at the next offset that satisfies its alignment.

![Same fields, different layouts](../diagrams/ch02-padding.svg)

`a` takes byte 0. `b` is a `u32`, so it can't start until offset 4: bytes 1–3 are **padding**, wasted space that exists only to align `b`. `c` fits at 8–9. Then the whole struct is rounded up to a multiple of its largest alignment (4), so that in an array of `InC` every element's `b` stays aligned: two more padding bytes, 12 in total, 5 of them wasted.

`InRust` has the same fields but uses Rust's default representation, which makes **no promises about field order**. The compiler reorders fields to reduce padding: `b` at 0, `c` at 4, `a` at 6, one padding byte, 8 in total. That's why the default layout is unspecified: so the compiler is free to do this. You need `#[repr(C)]` exactly when something outside Rust (C code, a file format, a network protocol, the kernel) depends on the order.

### Niches: `Option` for free

`Option<Box<u64>>` is the same size as `Box<u64>`. A `Box` is never null, so the compiler represents `None` as the null pointer and needs no separate tag. The same holds for references, `NonZeroU32`, `char` (which has invalid bit patterns), and many enums. These spare bit patterns are called **niches**.

`Option<u32>` has no niche: every one of the 2³² bit patterns is a valid `u32`. So it needs a tag to say "is there a value?", and with alignment that tag costs 4 bytes: 8 in total.

### Fat pointers

`&u8` is one pointer, 8 bytes. `&str` and `&[u8]` are 16: a pointer *and* a length, because a slice's size isn't part of its type. `Box<dyn Debug>` is also 16: a pointer to the data and a pointer to a **vtable**, a table of function pointers for that concrete type's `Debug` implementation. Pointers that carry extra information like this are called **fat pointers**.

### Owned buffers: header on the stack, bytes on the heap

`String` and `Vec<u8>` are 24 bytes no matter how much they hold. They're three-word headers (pointer, capacity, length) and the contents live in a heap buffer they own:

![Owned data: a small header on the stack, the bytes on the heap](../diagrams/ch02-vec-string.svg)

```rust
{{#include ../../code/ch02-memory/src/bin/strings.rs:all}}
```

```console
$ cargo run -q -p ch02-memory --bin strings
owned: ptr 0x104391470 len 11 cap 11
world: ptr 0x104391476 len 5
world starts 6 bytes into owned's buffer
```

`world` copies nothing. It's a 16-byte (pointer, length) pair aimed at byte 6 of `owned`'s buffer. This is the `(buffer, offset, length)` shape that every I/O operation in this book will use, and chapter 4 is built around it.

It also explains what `let b = a;` costs for a `Vec`: 24 bytes of header are copied and `a` is no longer usable. The heap buffer doesn't move. Chapter 3 is about why `a` must become unusable.

### How a `Vec` grows

```rust
{{#include ../../code/ch02-memory/src/bin/vec_growth.rs:all}}
```

```console
$ cargo run -q -p ch02-memory --bin vec_growth
len   0  cap   0  ptr 0x8
len   1  cap   4  ptr 0x1053412f0  <- new buffer
len   5  cap   8  ptr 0x105341310  <- new buffer
len   9  cap  16  ptr 0x105341350  <- new buffer
len  17  cap  32  ptr 0x105341f50  <- new buffer
len  33  cap  64  ptr 0x105342050  <- new buffer
len  65  cap 128  ptr 0x105342250  <- new buffer
with_capacity(100): cap 100
```

Three things to notice:

- **An empty `Vec` allocates nothing.** Its pointer is `0x8`: not a real allocation but a dangling, correctly aligned non-null value (8 is `u64`'s alignment). `Vec::new()` is free.
- **Capacity doubles** (in the current implementation, starting at 4 for small element types). Pushing 100 items took 7 allocations, not 100. Each push is still cheap *on average*: the copying done at each doubling adds up to less than one copy per element.
- **The buffer moves.** Each doubling allocates a new block, copies the old contents, and frees the old block:

![push on a full Vec: allocate, copy, free](../diagrams/ch02-realloc.svg)

## 7. What the Compiler Proved

That last diagram is the most important picture in this chapter, because it shows a bug Rust makes impossible:

```rust,compile_fail
fn main() {
    let mut v = vec![1, 2, 3, 4];
    let first = &v[0];
    v.push(5);
    println!("{first}");
}
```

```console
error[E0502]: cannot borrow `v` as mutable because it is also borrowed as immutable
 --> borrow.rs:4:5
  |
3 |     let first = &v[0];
  |                  - immutable borrow occurs here
4 |     v.push(5);
  |     ^^^^^^^^^ mutable borrow occurs here
5 |     println!("{first}");
  |                ----- immutable borrow later used here
```

In C++, the equivalent compiles and *usually works*, because most pushes don't reallocate. Then one day the vector is full, the buffer moves, and `first` reads freed memory. The compiler doesn't know when reallocation happens. It rules out the whole category: while anything borrows from `v`, nothing may mutate `v`.

**Proved by the compiler:**

- **Every value is correctly aligned**, and every field read uses the right offset, whatever order the compiler chose.
- **No reference outlives the memory it points to.** A `&str` into a `String` can't survive the `String` being dropped or reallocated.
- **Sizes are known.** Every local has a fixed size, so every stack frame's size is known at compile time.

**Not proved: still your job.**

- **That you won't run out of stack.** The compiler knows each frame's size but not how deep your recursion goes, or how large an array you put in a local (section 9).
- **The layout of default-`repr` types.** It may change between compiler versions. Depend on it only through `#[repr(C)]` (or `repr(transparent)`, `repr(u8)`, and friends).
- **That memory use is reasonable.** A `Vec` that grew to a million items keeps that capacity after you `clear()` it. Nothing warns you.

## 8. Observe

**See the real memory map.** Run `addresses` with `--pause` and inspect it from another terminal while it sleeps:

```console
$ cargo run -q --release -p ch02-memory --bin addresses -- --pause
…
pid 23517: sleeping so you can inspect me
```

On macOS, `vmmap` lists every region:

```console
$ vmmap 23517 | grep -E 'addresses$|^Stack'
__TEXT        1000ec000-100134000  [ 288K …] r-x/r-x …  …/target/release/addresses
__DATA_CONST  100134000-100138000  [  16K …] r--/rw- …  …/target/release/addresses
__DATA        100138000-10013c000  [  16K …] rw-/rw- …  …/target/release/addresses
Stack         16f51c000-16fd14000  [8160K …] rw-/rwx …  thread 0
```

`fn main` at `0x1000ec9a4` and `"hello"` at `0x100124770` both fall inside `__TEXT` (marked `r-x`: readable, executable, not writable). The locals at `0x16fd12…` fall inside `Stack`, an 8160 KiB region: the 8 MiB stack, minus a guard page. `Box<u64>` falls in one of the `MALLOC_TINY` regions further down the listing.

On Linux, the same information is a file:

```console
$ cat /proc/<pid>/maps
5581c8a00000-5581c8a3c000 r-xp … /…/target/release/addresses     # code
5581c8a3c000-5581c8a40000 r--p … /…/target/release/addresses     # read-only data
5581c9e21000-5581c9e42000 rw-p … [heap]
7ffd3a1e2000-7ffd3a203000 rw-p … [stack]
```

(Representative; your addresses will differ.)

**See your stack limit.** `ulimit -s` prints the main thread's maximum stack size in KiB, usually `8176` or `8192`.

## 9. Break It

### Recurse until the stack runs out

```rust
{{#include ../../code/ch02-memory/src/bin/overflow.rs:all}}
```

```console
$ cargo run -q -p ch02-memory --bin overflow
depth 0
…
depth 7000
thread 'main' has overflowed its stack
fatal runtime error: stack overflow, aborting
```

About 7,000 frames of a little over 1 KiB each fill the 8 MiB stack. The next frame touches the **guard page**, a region deliberately left inaccessible below the stack, and the CPU raises a fault. This is the Rust runtime's setup from chapter 1 paying off: its handler recognizes a fault in the guard page and prints a clear message instead of a bare "segmentation fault", then aborts. Status 134, no destructors run.

### Put a big value on the stack

```rust
{{#include ../../code/ch02-memory/src/bin/big_array.rs:all}}
```

```console
$ cargo run -q -p ch02-memory --bin big_array -- heap
sum 16777216
$ cargo run -q -p ch02-memory --bin big_array -- stack
thread 'main' has overflowed its stack
fatal runtime error: stack overflow, aborting
```

The same 16 MiB of data crashes as a local array and works as a `Vec`. In `on_heap`, the frame holds only the 24-byte `Vec` header. In `on_stack`, the frame needs 16 MiB, twice what the stack can hold.

A detail that surprises people: a function's frame is sized for *all* its locals at once, even ones in branches that never run. In an early version of this program both arrays were in `main`, behind an `if`, and `heap` mode crashed too in a debug build. The frame for `main` was sized for the array that was never created. Keeping each in its own `#[inline(never)]` function keeps the frames separate.

### Watch the buffer move

Re-run `vec_growth` and note that `ptr` changes at every doubling. Any raw pointer saved before a push (section 7 showed why a *reference* can't be) would be left pointing at freed memory. Chapter 9 makes this mistake on purpose with `unsafe` and catches it with Miri.

## 10. Improve It

**Reserve capacity when you know the size.** `Vec::with_capacity(n)` (and `String::with_capacity`) allocates once:

```rust,ignore
let mut out = Vec::with_capacity(items.len());
for item in &items {
    out.push(transform(item));
}
```

Even better, `items.iter().map(transform).collect::<Vec<_>>()` usually sizes the buffer for you. The `vec_growth` run shows the payoff: 7 allocations and 6 copies down to 1 allocation.

**Box large values.** Anything bigger than a few KiB belongs on the heap: `vec![0u8; n]`, `Box<[u8]>`, or `Box::new(big_struct)`. (Beware: `Box::new([0u8; N])` may build the array on the stack first and then copy it. `vec![0u8; N].into_boxed_slice()` doesn't.)

**Give memory back when it matters.** `v.clear()` keeps the capacity; `v.shrink_to_fit()` returns it. A long-running server that briefly buffered a huge request should shrink or drop that buffer.

**Use `#[repr(C)]` when layout is a contract**, and order fields from largest to smallest alignment so it doesn't waste space. When layout isn't a contract, let the compiler choose.

**Measure instead of guessing.** A test like `assert_eq!(size_of::<Message>(), 16);` turns an accidental size increase into a failing build. `rkv` does exactly this for the entry its index stores once per key (the `loc_is_16_bytes` test in `code/rkv/src/engine.rs`).

## 11. Exercises

1. Add a `static mut` and an `AtomicU64` static to `addresses.rs`. Where do they land, according to `vmmap` or `/proc/<pid>/maps`? Why can't they live with `COUNTER`?
2. Predict the size and alignment of `(u8, u64, u8)`, `[u16; 3]`, `Option<char>`, `Option<Option<bool>>`, `Result<u32, ()>`, and `enum E { A(u64), B(u8) }`. Then check with `size_of`.
3. Write a `#[repr(C)]` struct with fields `u8, u64, u8, u32` and compute its size by hand. Reorder the fields to minimize it, and confirm.
4. Run `addresses` five times. Which parts of the addresses change, and which stay the same? Why does ASLR keep the low 12 bits of most addresses the same?
5. Spawn a thread with `std::thread::spawn` and run `overflow`'s recursion inside it. How deep does it get compared with the main thread? Then use `std::thread::Builder::stack_size` to give it 64 MiB.
6. Modify `vec_growth` to use `Vec<u8>` and `Vec<[u8; 2048]>`. What is the first non-zero capacity in each case?
7. Use `size_of_val` to print the size of `*"hello"` (a `str`), of `[1u32, 2, 3]`, and of `*Box::new([0u8; 100]) as [u8]`. Why can't `size_of::<str>()` compile?

## 12. Checkpoint

You should now be able to answer:

- Name the regions of a process's address space and one kind of Rust value that lives in each.
- Why is stack allocation cheaper than heap allocation, and what does each one cost?
- What determines a type's size and alignment? Why is `InC` 12 bytes and `InRust` 8?
- What is a niche, and why is `Option<Box<T>>` the same size as `Box<T>` but `Option<u32>` isn't?
- What are the three fields of a `Vec`, and what happens to each when you push onto a full one?
- Which memory bug does the borrow checker rule out in section 7, and which memory problems (section 9) is it unable to prevent?

Next, [chapter 3](03-ownership-as-resource-management.md) asks who is responsible for freeing each of these buffers, and extends the answer from memory to every resource a process holds.
