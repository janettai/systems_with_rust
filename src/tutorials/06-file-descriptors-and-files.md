# 6. File Descriptors and Files

## 1. Why This Exists

Part I treated a file descriptor as "a small integer naming an open file". That's enough to own one correctly, but not enough to predict what it does. Why does one handle's read move another handle's position? Why do two loggers writing the same file lose lines? Why does deleting a 50 GB log file free no disk space? Why does the same `open` call behave differently with one extra flag?

The answers live in kernel data structures you never see directly. This chapter draws them, then uses them to explain `open`'s flags, file offsets, positioned I/O, metadata, and the difference between a file and its name. Every later chapter that touches a pipe, socket, or log file relies on this picture.

## 2. Mental Model

A descriptor is the first of **three levels** of indirection:

![Three levels: descriptor, open file description, inode](../diagrams/ch06-three-tables.svg)

1. **The descriptor table** belongs to one process. Each slot holds a pointer to an open file description. The number you get back from `open` is just the slot's index.
2. **The open file description** is created by each successful `open`. It holds the things that belong to *this opening* of the file: the current **offset**, the access mode (read, write, or both), and status flags like `O_APPEND` and `O_NONBLOCK`. Several descriptors can point to the same one: `dup` creates a second descriptor for an existing description, and `fork` (chapter 8) copies the whole descriptor table, so parent and child share every description.
3. **The inode** (or *vnode*) is the file itself: its size, owner, permissions, timestamps, link count, and where its data lives on disk. Every open of the same file points to the same inode.

Most surprising behaviors follow from asking which level a property lives at. The offset is in the middle level, so two `open`s of a file move independently, while a descriptor and its `dup` move together. Permissions are on the inode, so they're checked once, at `open`; changing them afterward doesn't affect descriptors already open.

A file's **name** isn't part of the file at all. A directory is a table of `(name, inode number)` entries, and each entry is a **link** to an inode. A file can have several names (hard links) or none: it keeps existing while any descriptor still refers to it.

## 3. The Raw Interface

```c
int     open(const char *path, int flags, mode_t mode);  // create a description + descriptor
ssize_t read(int fd, void *buf, size_t n);                // at the description's offset, then advance it
ssize_t write(int fd, const void *buf, size_t n);         // likewise (or at the end, with O_APPEND)
off_t   lseek(int fd, off_t offset, int whence);          // move the offset
ssize_t pread(int fd, void *buf, size_t n, off_t off);    // read at `off`; offset untouched
ssize_t pwrite(int fd, const void *buf, size_t n, off_t off);
int     fstat(int fd, struct stat *st);                   // the inode's metadata
int     dup(int fd);                                      // a new descriptor, same description
int     link(const char *old, const char *new);           // add a name
int     unlink(const char *path);                         // remove a name
```

`open`'s `flags` combine an access mode with options:

| Flag | Meaning | `OpenOptions` |
|---|---|---|
| `O_RDONLY` / `O_WRONLY` / `O_RDWR` | access mode | `.read(true)`, `.write(true)`, both |
| `O_CREAT` | create if missing (needs a `mode`) | `.create(true)` |
| `O_EXCL` (with `O_CREAT`) | fail if it already exists | `.create_new(true)` |
| `O_TRUNC` | cut to length 0 | `.truncate(true)` |
| `O_APPEND` | every write goes to the current end | `.append(true)` |
| `O_CLOEXEC` | close automatically on `exec` (chapter 8) | always set by `std` |
| `O_NONBLOCK` | never sleep; return `EAGAIN` instead (chapter 15) | `custom_flags(libc::O_NONBLOCK)` |

In Rust, the same operations come in three layers, with different trade-offs:

- **`std::fs`**: `File`, `OpenOptions`, `metadata`, `read_dir`. Portable, safe, and enough for most code. Unix-specific extras are in `std::os::unix::fs` (`FileExt` for `pread`/`pwrite`, `MetadataExt` for inode numbers, `PermissionsExt` for mode bits).
- **`rustix`**: thin, safe, typed wrappers around nearly every system call, returning `OwnedFd` and `rustix::io::Errno`. Use it when `std` doesn't expose the call you need.
- **`libc`**: the raw C functions. Every call is `unsafe`, every error is `-1` and `errno`.

## 4. Small Example

`OpenOptions` is a builder for `open`'s flags. Each line of this program exercises one:

```rust
{{#include ../../code/ch06-files/src/bin/open_flags.rs:all}}
```

## 5. Build and Run

```console
$ cargo run -q -p ch06-files --bin open_flags
create_new twice: Err(AlreadyExists)
after overwrite:  "FIRST version\n"
after append:     "FIRST version\nappended\n"
after truncate:   "fresh\n"
read-only write:  Err(Some(9))
```

- `create_new` is `O_CREAT | O_EXCL`. The check and the creation are **one atomic step** in the kernel, so two processes racing to create the same file can't both succeed. That makes it usable as a lock file, or as a safe way to create a file that must not already exist.
- Opening for writing *without* `truncate` and writing 5 bytes replaces exactly 5 bytes at offset 0 and leaves the rest. Files aren't rewritten as a whole; writes land at an offset.
- `append` moved the write to the end, wherever that was.
- `truncate` cut the file to zero length the moment it was opened, before anything was written.
- The read-only handle refuses writes with `EBADF` (errno 9), as chapter 5 showed: the access mode is fixed when the description is created.

Notice what's missing from the table: **`O_CLOEXEC` is always on.** `std` sets it on every descriptor it creates, so descriptors don't leak into programs you `exec`. Chapter 8 shows what happens without it.

## 6. What the Machine Did

### Offsets live in the description

```rust
{{#include ../../code/ch06-files/src/bin/offsets.rs:all}}
```

```console
$ cargo run -q -p ch06-files --bin offsets
separate opens: a=AAAAA b=AAAAA a=BBBBB
dup'd handles:  c=AAAAA d=BBBBB c=CCCCC
```

`a` and `b` came from two `open` calls: two descriptions, two offsets. Each read starts where *its* handle left off. `d` came from `c.try_clone()`, which is `dup`: one description, one offset shared by both descriptors. Reading through `d` moved `c`'s position. The three-levels diagram is this program's state at the end: `a` at offset 10, `b` at 5, and `c` and `d` sharing 15.

`try_clone` is named after its Rust behavior (you get a second owning handle) but its semantics are `dup`'s. That's what you want for a socket handed to two threads (one reads, one writes) and a surprise if you expected two independent cursors into a file.

### Appending is a kernel operation

```rust
{{#include ../../code/ch06-files/src/bin/append_race.rs:all}}
```

```console
$ cargo run -q -p ch06-files --bin append_race
without O_APPEND:
writer-2 line A
writer-2 line B

with O_APPEND:
writer-1 line A
writer-2 line A
writer-1 line B
writer-2 line B
```

![Two writers: private offsets overwrite, O_APPEND interleaves](../diagrams/ch06-append.svg)

Without `O_APPEND`, each handle has a private offset starting at 0. Writer 1 wrote its line at 0 and advanced to 16; writer 2 wrote at *its* 0, on top of writer 1's line. Two writers, four writes, half the data gone, and no error anywhere.

With `O_APPEND`, the kernel performs "move to the current end, then write" as one step for every `write`, so concurrent appenders never land on each other. This is how every log file should be opened, and the same is true across processes, not just within one. (Each `write` call is placed atomically; a line split across two `write` calls can still be interleaved with another writer's. Write each record with a single call.)

### Positioned I/O doesn't touch the offset

```rust
{{#include ../../code/ch06-files/src/bin/positioned.rs:all}}
```

```console
$ cargo run -q -p ch06-files --bin positioned
record 2 = 200
offset after pread/pwrite: 0
record 3 = 300, offset now 32
```

`write_all_at` and `read_exact_at` are `pwrite` and `pread`: they take the position as an argument and leave the description's offset alone. That makes them safe to use from several threads on one shared `File`, with no seek races. `seek` followed by `read` is two system calls, and anyone sharing the description can move the offset in between. `rkv`'s storage engine reads every value with `read_exact_at` for exactly this reason.

### Names, links, and inodes

```rust
{{#include ../../code/ch06-files/src/bin/metadata.rs:all}}
```

```console
$ cargo run -q -p ch06-files --bin metadata
a.txt                  ino 37107919   links 1  size  13  mode 644
b.txt (hard link)      ino 37107919   links 2  size  13  mode 644
open handle            ino 37107919   links 0  size  13  mode 644
still readable: "hello, inode\n"
directory now: 0
```

![A name is a link to an inode; the data lives until nothing refers to it](../diagrams/ch06-names-inodes.svg)

- **Mode 644**, not 666. `fs::write` asks for `0o666` (read-write for everyone), and the kernel clears the bits set in the process's **umask** (typically `022`, "no write for group or others"). The umask is per-process state, inherited from the parent like the descriptor table.
- **The hard link is the same file**: same inode number, and the link count went to 2. Neither name is the "real" one.
- **After both names are removed**, the directory is empty and the link count is 0, yet the file is still readable through the open handle. The kernel frees an inode's data only when the link count is zero *and* no descriptor refers to it. The `open` handle is dropped at the end of `main`, and only then is the space reclaimed.

That last point explains a classic production incident: a disk fills up, someone deletes the huge log file, and `df` shows no change, because the server still has the file open and is still writing to it. `lsof +L1` lists open files with zero links; restarting (or signaling) the process frees the space.

## 7. What the Compiler Proved

**Proved by the compiler:**

- **Every `File` is open.** You can't construct one except from a successful `open` (or the `unsafe` `from_raw_fd`), and it closes exactly once.
- **`read_exact_at` and friends get a valid buffer.** The `(pointer, length)` pair passed to `pread` comes from a slice the compiler checked.
- **Sharing a `File` across threads is allowed only where it's sound.** `&File` implements `Read`, `Write` and `Seek`, and `File` is `Sync`. The kernel serializes each call. The compiler permits it because no Rust-level memory is shared mutably.

**Not proved: still your job.**

- **That the offset is where you think.** Two `File`s from `try_clone` share it; two from `open` don't. The types are identical.
- **That writes don't overwrite each other.** Forgetting `append(true)` compiles, runs without error, and loses data.
- **That the file is the one you named.** Between `metadata(path)` and `open(path)`, another process can rename, delete, or replace the file. This is a **TOCTOU** race (time of check to time of use). Check through the open handle (`file.metadata()`), not the path, and use `create_new` rather than "check if exists, then create".
- **That the data reached the disk.** `write` returning `Ok` means the kernel has the bytes in memory. Chapter 18 is about what it takes to make them durable.

## 8. Observe

**See a process's descriptors and what they point to.** `lsof -p <pid>` lists each descriptor with its access mode, offset, and the file's path and inode:

```console
$ lsof -p <pid>
COMMAND  PID  USER  FD   TYPE DEVICE SIZE/OFF     NODE NAME
…
offsets  412  you   3r   REG  1,15        10  37107919 /…/ch06-offsets.txt
offsets  412  you   4r   REG  1,15         5  37107919 /…/ch06-offsets.txt
offsets  412  you   5r   REG  1,15        15  37107919 /…/ch06-offsets.txt
offsets  412  you   6r   REG  1,15        15  37107919 /…/ch06-offsets.txt
```

(Representative: add a sleep at the end of `offsets` to try it.) `3r` means descriptor 3, open for reading. `SIZE/OFF` shows each one's offset, and descriptors 5 and 6 always agree.

On Linux, `/proc/<pid>/fd/` has a symlink per descriptor, and `/proc/<pid>/fdinfo/<n>` shows the offset (`pos:`) and flags (`flags:`, in octal) of each description.

**See an inode.** `stat file.txt` prints the inode number, link count, size, mode, and three timestamps; `ls -li` adds inode numbers to a listing. Make a hard link with `ln a b` and watch the link count change.

**Count system calls.** On Linux, `strace -e trace=openat,read,pread64,lseek target/debug/positioned` shows the `pwrite64`/`pread64` calls carrying their offsets, and the single `lseek` that `seek` performs.

## 9. Break It

### Lose log lines

`append_race` is already broken in its first half: run it and count the lines. Then imagine the two writers as two processes (a web server and a cron job, both opening `app.log` without `O_APPEND`). The bug is invisible until someone needs the missing lines.

### Race a check

```rust,ignore
// Don't do this
if !path.exists() {
    let f = File::create(&path)?;  // another process may have created it in between
    // ...
}
```

Between `exists()` and `create()`, another process can create the file, or an attacker can put a symlink there pointing at a file you didn't intend to overwrite. `OpenOptions::new().write(true).create_new(true).open(&path)` does the check and the creation as one kernel operation, and returns `AlreadyExists` if you lost the race.

### Fill the disk with a deleted file

Write a program that opens a file, deletes it, then writes 1 GiB to it in a loop and sleeps. Watch `df -h` while it runs: the space is used, and no `ls` can find the file. Then kill the process and watch the space come back. Find the file with `lsof +L1` while it's running.

## 10. Improve It

**Open log files with `append(true)`**, and write each record with one `write_all` of a complete line. Many processes can then safely share one log.

**Use positioned I/O for random access.** For files of fixed-size records, or any file read from several threads, `read_exact_at`/`write_all_at` remove seek races and halve the system calls. Keep `seek` for genuinely sequential access.

**Check through handles, not paths.** Open first, then ask the open file (`file.metadata()`) for its size and type. The descriptor refers to one inode for its whole life; the path can be re-pointed at any time.

**Reach for `rustix` when `std` runs out.** `std` covers common operations portably. For anything else (`fadvise`, `fallocate`, `openat` relative to a directory descriptor, `statx`, flags `OpenOptions` doesn't model) `rustix` keeps the safety of `OwnedFd` and typed errors without dropping to `libc`:

```rust,ignore
{{#include ../../code/ch06-files/src/bin/three_ways.rs:rustix}}
```

Compare the same operation with raw `libc`, where every step is `unsafe` and `errno` must be saved before `close` can overwrite it:

```rust,ignore
{{#include ../../code/ch06-files/src/bin/three_ways.rs:libc}}
```

All three versions (the `std` one is four lines) produce identical results:

```console
$ cargo run -q -p ch06-files --bin three_ways
std     213 bytes, first line "##"
rustix  213 bytes, first line "##"
libc    213 bytes, first line "##"
missing: Err(NotFound)
```

## 11. Exercises

1. Extend `offsets.rs` with a third pair: open the file once, then call `File::open` on `/dev/fd/3` (macOS) or `/proc/self/fd/3` (Linux). Does the new handle share the offset? Why might the two systems differ?
2. In `append_race.rs`, make writer 2's lines shorter than writer 1's. What does the file contain now without `O_APPEND`? Explain byte by byte.
3. Change the umask for one run (`umask 077; cargo run ...`) and run `metadata` again. What mode does `a.txt` get? Then set the mode explicitly with `OpenOptionsExt::mode(0o600)` and run with the default umask.
4. Use `create_new` to implement a lock file: a program that refuses to start if `/tmp/myapp.lock` exists and removes it on exit (including on panic, using a `Drop` guard). What happens if the process is killed with `kill -9`? How do real programs deal with that?
5. Write a program that prints a file's last 10 lines by seeking backward from the end in 4 KiB chunks, without reading the whole file.
6. Write records with `write_all_at` from four threads sharing one `&File`, each thread writing every fourth record. Verify the file. Then try the same with `seek` + `write_all` on a shared `&File` and explain the result.
7. Use `rustix::fs::statat` or `std::fs::symlink_metadata` to tell a symlink apart from the file it points to. What does `metadata` return for a symlink pointing to a missing file?

## 12. Checkpoint

You should now be able to answer:

- What are the three levels behind a descriptor, and which one holds the offset? The access mode? The permissions?
- Why do two `open`s of the same file have independent offsets, while a `dup` (or `try_clone`) shares one?
- What does `O_APPEND` guarantee, and why does it matter for log files?
- What's the difference between `seek` + `read` and `read_exact_at`? When does it matter?
- What is a file's name, and when does the kernel actually free a file's data?
- Why is "check whether the file exists, then create it" wrong, and what replaces it?
- When would you use `std`, `rustix`, or `libc` for a file operation?

Next, [chapter 7](07-building-cat-buffering-and-syscall-cost.md) uses these descriptors in earnest: building `cat`, measuring what each system call costs, and learning why buffer size matters more than almost anything else in I/O code.
