# 10. FFI: Calling C and Being Called by C

## 1. Why This Exists

The operating system speaks C. Every system call wrapper, every graphics and crypto library, every database client older than a few years, and most of the code that already runs your infrastructure exposes a C interface. A systems language that can't call C is a language that has to rewrite the world first.

Rust calls C with no runtime cost: no marshalling layer, no garbage collector to pause, no wrapper process. It can also *be* called from C, which is how Rust ends up inside Python extensions, Node modules, databases, and operating system kernels. But every crossing is an `unsafe` boundary where Rust's guarantees stop and C's conventions (which are mostly unwritten) take over. This chapter crosses it in both directions and shows how to build safe wrappers that keep the `unsafe` in one place.

## 2. Mental Model

An **ABI** (application binary interface) is the machine-level contract for calling a function: which registers or stack slots hold the arguments, who cleans up, how structs are laid out, what the return value looks like. Rust's own ABI is unspecified and may change between compiler versions. The **C ABI** is fixed for each platform, so it's the common language: anything that can call C can call a Rust function declared `extern "C"`, and Rust can call anything that exposes C functions.

Only C's vocabulary can cross:

![What can cross the C ABI boundary](../diagrams/ch10-boundary.svg)

A Rust `&[u8]` becomes a pointer and a length. A `&str` becomes a pointer to bytes ending in NUL. A closure becomes a function pointer plus a `void*` to its data. A `Result` becomes a return code. And the guarantees that came with the Rust types (the lifetime, the bounds, the UTF-8, the ownership) don't cross. They have to be re-established on the other side by code you write.

The structure that keeps this manageable has three layers:

1. **`sys` declarations**: an `unsafe extern "C"` block that states each C function's signature. Getting a signature wrong is undefined behavior the compiler can't detect.
2. **Safe wrappers**: ordinary Rust functions that take Rust types, check what C can't (non-null, lengths, NUL bytes), call the `sys` function inside one small `unsafe` block, and convert the result back into Rust types, including freeing memory correctly.
3. **Everything else**: safe code that never sees a raw pointer.

## 3. The Raw Interface

Declaring and calling C functions:

```rust,ignore
unsafe extern "C" {                       // edition 2024: the block itself is marked unsafe
    fn strlen(s: *const c_char) -> usize; // calling it requires an `unsafe` block
}
```

Exporting Rust functions to C:

```rust,ignore
#[unsafe(no_mangle)]                      // keep the symbol name exactly `rs_checksum`
pub unsafe extern "C" fn rs_checksum(data: *const u8, len: usize) -> u32 { ... }
```

Types that match C's:

| C | Rust |
|---|---|
| `int`, `long`, `char`, `size_t` | `c_int`, `c_long`, `c_char` (in `std::ffi`), `usize` |
| `double`, `float` | `f64`, `f32` |
| `T *`, `const T *` | `*mut T`, `*const T` |
| `const char *` (NUL-terminated) | `*const c_char`; build with `CString`, read with `CStr` |
| `void *` | `*mut c_void` |
| `struct S { ... }` | `#[repr(C)] struct S { ... }` |
| function pointer | `unsafe extern "C" fn(...) -> ...` (in an `Option` if it may be NULL) |

The tools around them:

- **The `libc` crate**: declarations for the platform's C library, already written and tested. Use it rather than writing `extern` blocks for libc functions yourself.
- **The `cc` crate**: compiles C source from `build.rs` and links the result into your crate.
- **`bindgen`**: generates `sys` declarations from a C header (needs libclang). **`cbindgen`**: generates a C header from your exported Rust functions.

## 4. Small Example

A tiny C library, with the shapes you'll meet in real ones: an array argument, a callback with a context pointer, and a string the library allocates and you must give back:

```c
{{#include ../../code/ch10-ffi/csrc/stats.h}}
```

`build.rs` compiles it with the platform's C compiler and links it into the crate:

```rust,ignore
{{#include ../../code/ch10-ffi/build.rs}}
```

The `sys` layer states each signature in Rust terms:

```rust,ignore
{{#include ../../code/ch10-ffi/src/lib.rs:sys}}
```

And the first safe wrapper:

```rust,ignore
{{#include ../../code/ch10-ffi/src/lib.rs:mean}}
```

A slice can't be null and always knows its length, so the two classic C bugs (a NULL pointer, a length that doesn't match the buffer) can't reach `stats_mean`. And the wrapper fixes an ambiguity in the C API: the C function returns `0.0` for an empty array, which is indistinguishable from a real mean of zero. The Rust version returns `None`.

## 5. Build and Run

The rest of the safe wrappers are in section 6. Here they are in use, from a file with no `unsafe` at all:

```rust
{{#include ../../code/ch10-ffi/src/bin/demo.rs:all}}
```

```console
$ cargo run -q -p ch10-ffi --bin demo
mean = Some(5.0)
mean of nothing = None
hello, systems programmer!
Err(NulError(4, [101, 118, 105, 108, 0, 110, 97, 109, 101]))
  apple = 3
  banana = 7
visited 2, total 10
```

A C string can't contain a NUL byte (it would end the string early), so `CString::new("evil\0name")` refuses, and the wrapper returns the error instead of silently passing `"evil"` to C. The closure stopped the walk after "banana" by returning `Break`, and C saw that as a return value of 1.

## 6. What the Machine Did

### Strings: copy in, copy out, free with the right allocator

```rust,ignore
{{#include ../../code/ch10-ffi/src/lib.rs:greet}}
```

![Strings across the boundary: who allocated it frees it](../diagrams/ch10-strings.svg)

Four steps, each with a reason:

1. **`CString::new`** copies the `&str` into a new Rust allocation with a NUL added at the end. Rust strings aren't NUL-terminated (they know their length), so this copy is unavoidable.
2. **`as_ptr()`** lends that buffer to C for the duration of the call. C must not keep the pointer, because `c_name` is freed when the wrapper returns.
3. **`CStr::from_ptr`** walks C's returned buffer to find its NUL and builds a borrowed view; `to_string_lossy().into_owned()` copies it into a Rust `String` (repairing any invalid UTF-8, since C strings have no encoding guarantee).
4. **`greet_free`** returns the original buffer to the C library, which frees it with C's `free`. Rust must never free it with its own allocator, and C must never `free` a pointer that came from Rust: the two may be different allocators, with different bookkeeping, and mixing them corrupts both heaps.

### Callbacks: a trampoline and a context pointer

C callback APIs can't accept a Rust closure, which has an anonymous type and may capture state. They accept a function pointer and a `void*` "context" that is passed back on each call. Rust bridges the two with a generic **trampoline**:

```rust,ignore
{{#include ../../code/ch10-ffi/src/lib.rs:callback}}
```

![Passing a Rust closure through a C callback API](../diagrams/ch10-callback.svg)

`trampoline::<F>` is a separate C-ABI function for each closure type, generated by the compiler, so each one knows the real type behind `ctx`. C calls it with the context it was given, and it turns the pointer back into `&mut F` and calls the closure. The closure is on `for_each`'s stack, so it outlives the whole call to `table_for_each`, which is what the `SAFETY` comment relies on. If a C library *stored* the callback to call later (after `for_each` returned), this would be a dangling pointer, and the wrapper would need to `Box` the closure and arrange to free it.

### A real libc API with no `std` wrapper

`std` doesn't expose `getrusage` (CPU time and peak memory for the current process). The `libc` crate declares it; the wrapper makes it safe:

```rust
{{#include ../../code/ch10-ffi/src/bin/rusage.rs:all}}
```

```console
$ cargo run -q --release -p ch10-ffi --bin rusage
sum 268435456
before: Usage { user: 24.251ms, system: 18.3ms, max_rss_bytes: 1835008 }
after:  user 53.32ms system 49.611ms max RSS 257 MiB
```

The kernel fills in the struct, so the wrapper starts with `MaybeUninit` (chapter 9) and calls `assume_init` only after the call succeeded. And it hides a portability trap: `ru_maxrss` is in **bytes** on macOS but **kilobytes** on Linux. Every caller of the raw function has to know that; callers of `usage()` don't.

## 7. What the Compiler Proved

**Proved by the compiler:**

- **Code that uses the wrappers is safe.** `demo.rs` contains no `unsafe`. It can't pass a NULL pointer, a wrong length, a string with an interior NUL, or forget to free the greeting.
- **Every crossing is marked.** Calling an `extern` function requires `unsafe`, and with this book's lints, a `SAFETY` comment.
- **Types match across the trampoline.** `trampoline::<F>` must have exactly the `VisitFn` signature to be passed where C expects one.
- **Panics can't silently unwind into C.** Unwinding through C frames is undefined behavior, so a panic that reaches an `extern "C"` function boundary **aborts the process** instead (section 9).

**Not proved: still your job.**

- **That the `extern` declarations match the C code.** Declare `stats_mean(xs: *const f32, ...)` instead of `f64` and it compiles, links, and returns garbage. Nothing checks a Rust declaration against a C header, which is the strongest argument for generating them with `bindgen`.
- **Lifetimes across the boundary.** Whether C keeps a pointer after a call returns is documented (if you're lucky) in prose, not in types.
- **Ownership across the boundary.** Which side frees each allocation, and with what function, is a convention you have to read and follow.
- **Thread safety of the C library.** Some C libraries use global state and aren't safe to call from two threads at once. The compiler can't know; your wrapper should decide whether it is `Send`/`Sync`.

## 8. Observe

**See the symbols.** `nm` lists a binary's or library's symbols. `T` means defined in this file, `U` means needed from elsewhere:

```console
$ nm target/debug/demo | grep -E 'stats_mean|table_for_each|greet'
0000000100003f14 T _greet
0000000100003f8c T _greet_free
0000000100003dd8 T _stats_mean
0000000100003e7c T _table_for_each
$ nm target/debug/libch10_ffi.a 2>/dev/null | grep rs_checksum
000000000000023c T _rs_checksum
```

(macOS adds a leading underscore to C symbols.) The C library was linked statically into the binary.

**See what links dynamically.** `otool -L` (macOS) or `ldd` (Linux) on a binary shows which shared libraries it needs at startup. Linking a system library (`-lsqlite3`) shows up here; our `cc`-compiled library doesn't, because it's inside the binary.

**Check the C side with sanitizers.** Miri can't run foreign code. AddressSanitizer can check both languages at once: build the C with `-fsanitize=address` (via `cc::Build::flag`) and Rust with `RUSTFLAGS=-Zsanitizer=address` on nightly.

## 9. Break It

### Panic in a callback

```console
$ cargo run -q -p ch10-ffi --bin demo -- panic
…
thread 'main' panicked at ch10-ffi/src/bin/demo.rs:22:31:
callback failed on apple

thread 'main' panicked at …/library/core/src/panicking.rs:225:5:
panic in a function that cannot unwind
…
thread caused non-unwinding panic. aborting.
$ echo $?
134
```

The closure panicked inside `trampoline`, an `extern "C"` function called from C. Unwinding would have to pass through `table_for_each`'s C stack frame, which has no unwinding information and might be holding locks or memory it needs to release. That's undefined behavior, so Rust refuses: the panic hits the `extern "C"` boundary and the process aborts (status 134). No destructors run (chapter 1).

### Declare the wrong signature

Change `stats_mean`'s declaration in `mod sys` to take `xs: *const f32` and pass it a `&[f32]`. It compiles and links: the linker only matches names, not types. `mean(&[2.0, 4.0, 9.0])` then returns a meaningless number, because C reads 8-byte doubles from memory holding 4-byte floats, and reads past the end of the slice. Nothing in the toolchain catches this. A wrong declaration is the most dangerous kind of FFI bug, because it looks exactly like a correct one.

### Free with the wrong allocator

Replace `sys::greet_free(raw)` with `drop(CString::from_raw(raw))`. That hands a `malloc`'d pointer to Rust's allocator. On this platform both happen to be the system allocator, so it might even appear to work, until the program installs a different global allocator (as chapter 4's counting allocator did, or as chapter 21 will), at which point it's freeing memory it never allocated.

## 10. Improve It

**Catch panics at the boundary.** If a callback can panic, catch it on the Rust side, tell C to stop normally, and re-raise once you're back in Rust:

```rust,ignore
{{#include ../../code/ch10-ffi/src/lib.rs:catch}}
```

```console
$ cargo run -q -p ch10-ffi --bin demo -- catch
…
caught on the Rust side: true
```

The C function returned normally (it was told to stop), and the panic resumed in Rust code where unwinding is allowed. The same rule applies to every Rust function exported to C: catch panics inside it and turn them into an error code.

**Generate bindings; don't hand-write them.** For any library bigger than a few functions, use `bindgen` in `build.rs` (or a `-sys` crate that already does), so declarations always match the headers. Hand-written declarations are fine for a handful of stable functions, and should be checked against the header line by line.

**Follow the `-sys` crate convention.** Put raw declarations and linking in a `foo-sys` crate and safe wrappers in `foo`. The `-sys` crate can then be shared by several wrappers, and `links = "foo"` in its manifest ensures only one copy of the native library is linked.

**Export carefully.** When Rust is called from C, every exported function should be `unsafe extern "C"` with a `# Safety` doc section stating what the caller must guarantee, take only C types, never let a panic escape, and never hand out memory the caller has to free with C's `free`. Provide your own `*_free` function instead. Then generate the header with `cbindgen` instead of writing it by hand. The exported checksum works from C as-is:

```c
{{#include ../../code/ch10-ffi/csrc/use_rust.c}}
```

```console
$ cargo build -q -p ch10-ffi
$ cc ch10-ffi/csrc/use_rust.c target/debug/libch10_ffi.a -o target/use_rust
$ target/use_rust
rs_checksum("hello") = 0x4f9f2cab
```

```rust,ignore
{{#include ../../code/ch10-ffi/src/lib.rs:export}}
```

That `.a` file contains the whole Rust standard library (about 19 MB in a debug build), so a C program can link it with no Rust toolchain at all.

**Prefer `rustix` and `std` over raw `libc` when they cover what you need.** They already contain the safe wrappers this chapter wrote by hand. Reach for `libc` (with your own wrapper) only for the calls they don't have, as `getrusage` was here.

## 11. Exercises

1. Add `int stats_minmax(const double *xs, size_t n, double *min, double *max)` to the C library (returning 0 on success, -1 for an empty array) and write a safe wrapper returning `Option<(f64, f64)>`.
2. Write a `#[repr(C)] struct Point { x: f64, y: f64 }` and a C function `double dist(Point a, Point b)` that takes structs *by value*. Call it from Rust. What happens if you remove `#[repr(C)]`?
3. Make the callback API store the callback: add `void table_set_hook(visit_fn f, void *ctx)` and `void table_fire(void)`. Write a safe wrapper that boxes the closure, and make sure it's freed exactly once. Check with chapter 4's counting allocator, or under AddressSanitizer.
4. Use `bindgen` (as a build dependency, or its command-line tool) to generate the `sys` module from `stats.h`. Compare it with the hand-written one.
5. Wrap `gethostname` from `libc` in a safe function returning `io::Result<OsString>`. What buffer size do you need, and what happens when the name is longer?
6. Export a Rust function `char *rs_greet(const char *name)` that returns a newly allocated string, plus `void rs_greet_free(char *)`. Call both from a C program. Why must the C program not call `free` on the result?
7. Mark `table_for_each`'s wrapper as `!Send` by holding a `PhantomData<*const ()>` in a handle type. When would a real C library need this?

## 12. Checkpoint

You should now be able to answer:

- What is the C ABI, and why is it the common language between Rust and everything else?
- Which kinds of values can cross the boundary, and which must be converted? What happens to a `&str`, a `&[u8]`, and a closure?
- What are the three layers of a well-structured FFI binding, and what does each one do?
- Why does a string returned by a C library have to be freed by that library?
- How does a trampoline let a Rust closure be called through a C function pointer?
- What happens when a panic reaches an `extern "C"` boundary, and how do you prevent it?
- What can't the compiler check about an `extern` declaration, and how do `bindgen` and `-sys` crates help?

This completes Part III. [Chapter 11](11-tcp-sockets-and-a-blocking-server.md) starts building `rkv` for real: sockets, the network, and a first, blocking server.
