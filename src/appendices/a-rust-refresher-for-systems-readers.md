# A. Rust Refresher for Systems Readers

This book assumes you can read Rust, not that you've written much of it. This appendix is the subset it uses, each piece with a small example that compiles and runs, a pointer to where it matters in the book, and the chapter of *The Rust Programming Language* ("the Book", free at doc.rust-lang.org/book) that covers it properly.

If something here is new, read the Book's chapter before the one in this book that uses it.

## Ownership, moves and `Drop`

Every value has exactly one owner. Assigning a value or passing it by value *moves* it, and the old name can no longer be used. When the owner goes out of scope, the value is dropped, and its `Drop` implementation runs. This is how `File`, `TcpStream`, `MutexGuard` and every other resource closes itself (chapter 3).

```rust
struct Fd(i32);

impl Drop for Fd {
    fn drop(&mut self) {
        println!("closing fd {}", self.0); // in real code: libc::close
    }
}

fn consume(fd: Fd) {
    println!("using fd {}", fd.0);
} // `fd` dropped here

fn main() {
    let a = Fd(3);
    consume(a); // moved: `a` can't be used after this line
    let _b = Fd(4);
    println!("end of main");
} // `_b` dropped here
```

Types that are cheap to copy bitwise (integers, `bool`, raw pointers, shared references) are `Copy`: assigning them copies instead of moving. The Book covers this in chapter 4, "Understanding Ownership".

## Borrowing and slices

`&T` is a shared borrow: many readers, no writers. `&mut T` is an exclusive borrow: one writer, no one else. A borrow can't outlive what it borrows. Slices (`&[u8]`, `&mut [u8]`, `&str`) are borrowed views into contiguous memory, a pointer plus a length. They're the currency of every buffer in this book (chapter 4).

```rust
fn checksum(data: &[u8]) -> u32 {
    data.iter().map(|&b| b as u32).sum()
}

fn zero_first(buf: &mut [u8], n: usize) {
    buf[..n].fill(0); // bounds-checked: panics if n > buf.len()
}

fn main() {
    let mut buf = vec![1u8; 8];
    zero_first(&mut buf, 3);
    let (head, tail) = buf.split_at(4); // two non-overlapping views
    println!("{} {}", checksum(head), checksum(tail));
}
```

See the Book, chapters 4.2 and 4.3.

## Lifetimes

A lifetime names how long a borrow is valid. Most are inferred. You write them when a function returns a borrow and the compiler needs to know which input it comes from. Chapter 12's zero-copy `Reader<'a>` and chapter 21's arena use this:

```rust
/// The returned slice borrows from `buf`, not from `sep`.
fn first_field<'a>(buf: &'a [u8], sep: &[u8]) -> &'a [u8] {
    buf.split(|b| sep.contains(b)).next().unwrap_or(buf)
}

fn main() {
    let line = b"GET key".to_vec();
    let verb = first_field(&line, b" ");
    println!("{}", String::from_utf8_lossy(verb));
}
```

`'static` means "valid for the whole program": either data that lives forever, or an owned value with no borrows inside. `thread::spawn` and `tokio::spawn` require `'static` because the new task can outlive the caller (chapters 13 and 17). See the Book, chapter 10.3.

## Structs, enums and `match`

Enums carry data in each variant, and `match` must handle every variant. The protocol (chapter 12) and the engine choice (chapter 22) are both enums:

```rust
enum Request {
    Get { key: Vec<u8> },
    Set { key: Vec<u8>, value: Vec<u8> },
    Del { key: Vec<u8> },
}

fn describe(req: &Request) -> String {
    match req {
        Request::Get { key } => format!("get {} bytes", key.len()),
        Request::Set { key, value } => format!("set {}+{} bytes", key.len(), value.len()),
        Request::Del { key } => format!("delete {} bytes", key.len()),
    }
}

fn main() {
    let r = Request::Set { key: b"k".to_vec(), value: b"v".to_vec() };
    println!("{}", describe(&r));
    println!("{}", describe(&Request::Get { key: vec![] }));
    println!("{}", describe(&Request::Del { key: vec![] }));
}
```

See the Book, chapters 5 and 6.

## Errors: `Result`, `?` and `From`

Fallible functions return `Result<T, E>`. `?` returns early on `Err`, converting the error with `From`. Panics (`unwrap`, indexing out of bounds, overflow in debug builds) are for bugs, not for expected failures (chapter 5):

```rust
use std::num::ParseIntError;

#[derive(Debug)]
#[allow(dead_code)] // the fields are only read by `Debug`
enum ConfigError {
    Missing(&'static str),
    BadNumber(ParseIntError),
}

impl From<ParseIntError> for ConfigError {
    fn from(e: ParseIntError) -> Self {
        ConfigError::BadNumber(e)
    }
}

fn port(value: Option<&str>) -> Result<u16, ConfigError> {
    let v = value.ok_or(ConfigError::Missing("port"))?;
    Ok(v.parse()?) // ParseIntError -> ConfigError via From
}

fn main() {
    println!("{:?}", port(Some("7878")));
    println!("{:?}", port(Some("seventy")));
    println!("{:?}", port(None));
}
```

See the Book, chapter 9.

## Traits and generics

A trait is a set of methods a type promises to provide. Generic code written against a trait is compiled separately for each concrete type (*monomorphization*), so it costs nothing at run time. A `dyn Trait` value instead dispatches through a table of function pointers. Chapter 20's `Store<D: Disk>` uses generics, so production and simulation share code without paying for it:

```rust
trait Disk {
    fn append(&mut self, bytes: &[u8]);
    fn len(&self) -> usize;
}

struct MemDisk(Vec<u8>);

impl Disk for MemDisk {
    fn append(&mut self, bytes: &[u8]) {
        self.0.extend_from_slice(bytes);
    }
    fn len(&self) -> usize {
        self.0.len()
    }
}

fn log_twice<D: Disk>(d: &mut D, rec: &[u8]) -> usize {
    d.append(rec);
    d.append(rec);
    d.len()
}

fn main() {
    let mut d = MemDisk(Vec::new());
    println!("{}", log_twice(&mut d, b"abc"));
}
```

Traits that matter in systems code: `Read`/`Write` (chapter 6), `Drop` (chapter 3), `Send`/`Sync` (chapter 13), `Future` (chapter 16), `GlobalAlloc` (chapter 21). See the Book, chapter 10.

## Closures

Closures capture variables from their surroundings. `Fn` closures borrow them, `FnMut` closures mutate them, and `FnOnce` closures consume them. `move` forces capture by value, which is what you need when the closure goes to another thread:

```rust
fn apply_n(n: usize, mut f: impl FnMut()) {
    for _ in 0..n {
        f();
    }
}

fn main() {
    let mut count = 0;
    apply_n(3, || count += 1); // FnMut: mutably borrows `count`
    let name = String::from("worker");
    let t = std::thread::spawn(move || format!("{name} done")); // `name` moved in
    println!("{count} {}", t.join().unwrap());
}
```

See the Book, chapter 13.1.

## Iterators

Iterator chains compile to the same loops you'd write by hand, and they're everywhere in this book's code:

```rust
fn main() {
    let records = [(b"a".to_vec(), 3u32), (b"b".to_vec(), 0), (b"c".to_vec(), 7)];
    let live: u32 = records.iter().filter(|(_, len)| *len > 0).map(|(_, len)| len).sum();
    let keys: Vec<String> = records.iter().map(|(k, _)| String::from_utf8_lossy(k).into_owned()).collect();
    println!("{live} {keys:?}");
}
```

See the Book, chapter 13.2.

## Smart pointers and shared state

| Type | Use it for | Chapter |
|---|---|---|
| `Box<T>` | one owner, value on the heap | 2 |
| `Rc<T>` | many owners, one thread | 3 |
| `Arc<T>` | many owners, many threads (atomic count) | 13 |
| `Cell<T>`, `RefCell<T>` | mutation through `&`, one thread | 3, 21 |
| `Mutex<T>`, `RwLock<T>` | mutation through `&`, many threads | 14 |
| `AtomicU64` etc. | lock-free counters and flags | 14 |

The everyday multi-threaded pattern is `Arc<Mutex<T>>`: shared ownership plus exclusive access:

```rust
use std::sync::{Arc, Mutex};
use std::thread;

fn main() {
    let total = Arc::new(Mutex::new(0u64));
    let handles: Vec<_> = (0..4)
        .map(|i| {
            let total = Arc::clone(&total);
            thread::spawn(move || *total.lock().unwrap() += i)
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    println!("{}", total.lock().unwrap()); // 0 + 1 + 2 + 3
}
```

See the Book, chapters 15 and 16.

## Modules, crates and Cargo workspaces

A *crate* is a compilation unit (a library or a binary). A *package* is a `Cargo.toml` with one or more crates. A *workspace* is several packages sharing one `Cargo.lock` and one `target/` directory: the book's `code/` directory is one, with a package per chapter.

The commands you'll use:

```console
$ cargo build --release -p rkv          # one package, optimized
$ cargo run --release -p ch07-cat --bin rcat -- file.txt
$ cargo test -p rkv                     # unit + integration tests
$ cargo clippy --workspace --all-targets
$ cargo +nightly miri test -p ch09-unsafe   # chapter 9
```

See the Book, chapters 7 and 14.

## `unsafe`

`unsafe` doesn't turn off the borrow checker. It unlocks five extra abilities:

- dereferencing raw pointers
- calling `unsafe` functions, including FFI
- implementing `unsafe` traits (`Send`, `GlobalAlloc`)
- accessing mutable statics
- accessing union fields

Each `unsafe` block is a promise the compiler can't check. This book writes the promise down in a `// SAFETY:` comment, and the workspace lints insist on it (chapter 9):

```rust
fn main() {
    let v = vec![10u8, 20, 30];
    let p = v.as_ptr();
    // SAFETY: `p` points into `v`, which is alive and has 3 elements; index 2 is in bounds.
    let third = unsafe { *p.add(2) };
    println!("{third}");
}
```

See the Book, chapter 20.1, then the Rustonomicon (appendix D).

## `async`/`.await`

An `async fn` returns a *future*: a value that makes progress when polled and does nothing until then. `.await` polls a future until it's ready, yielding to the runtime while it waits. Chapter 16 builds a runtime by hand so the machinery isn't magic, and chapter 17 uses Tokio. That example needs Tokio, so here's the shape only:

```rust,ignore
#[tokio::main]
async fn main() -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:7878").await?;
    loop {
        let (socket, _) = listener.accept().await?; // yields while waiting
        tokio::spawn(async move { handle(socket).await }); // a task, not a thread
    }
}
```

See the Book, chapter 17, and *Asynchronous Programming in Rust* (appendix D).

## Macros you'll see

| Macro | What it does |
|---|---|
| `println!`, `format!`, `write!` | formatting, checked at compile time |
| `vec![0u8; n]` | a vector of `n` zeros |
| `assert!`, `assert_eq!`, `debug_assert!` | checks that panic on failure (`debug_` only in debug builds) |
| `#[derive(Debug, Clone, PartialEq)]` | generate trait implementations |
| `#[test]`, `#[cfg(test)]` | unit tests, and code compiled only for tests |
| `#[cfg(target_os = "linux")]` | platform-specific code (appendix C) |
| `tokio::select!`, `tokio::pin!` | async control flow (chapter 17) |
| `proptest!`, `fuzz_target!` | property tests and fuzz targets (chapter 20) |

See the Book, chapter 20.5.
