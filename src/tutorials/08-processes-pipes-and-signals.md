# 8. Processes, Pipes, and Signals

## 1. Why This Exists

So far every program in this book has been a single process talking to the kernel. Real systems are many processes: a shell running a pipeline, a supervisor restarting workers, a server launching helpers, a test harness starting the program under test. They need to create each other, pass data between each other, find out how each other ended, and be told when to stop.

Those needs map onto three kernel mechanisms: **process creation** (`fork` and `exec`), **pipes**, and **signals**. Each has one rule that, if you miss it, produces a program that hangs forever or leaves orphans behind, with no error message at all. This chapter finds those rules by breaking them, including one that bit this book's own test suite.

## 2. Mental Model

**A new process starts as a copy.** `fork` duplicates the calling process: a new process ID, a copy of the memory (made lazily, page by page, only when one side writes), and a copy of the descriptor table pointing at the *same* open file descriptions (chapter 6). Then the child usually calls `exec`, which replaces its program with a different one while keeping the same process ID and, crucially, the same open descriptors, except those marked **close-on-exec**.

![fork copies a process; exec replaces its program; descriptors survive both](../diagrams/ch08-fork-exec.svg)

**A pipe is a kernel buffer with two ends.** Bytes written to the write end come out of the read end, in order. When the buffer is full, writers wait; when it's empty, readers wait. A reader sees **end of file only when every write end is closed, in every process that holds one**. That single rule is responsible for most pipeline bugs.

**A signal is a notification delivered to one process.** The kernel interrupts the process to deliver it, and the process either runs a handler it installed, or the signal's **default action** happens (for most signals: the process is terminated). Signals go to the process they're sent to, not to its children.

**Every process has a parent**, and the parent is responsible for collecting the child's exit status with `wait`. Until it does, the dead child remains as a **zombie**. If the parent dies first, the child is **re-parented** to PID 1 (`launchd` on macOS, `init`/`systemd` on Linux), which collects it eventually.

## 3. The Raw Interface

```c
pid_t fork(void);                                       // 0 in the child, child's pid in the parent
int   execvp(const char *file, char *const argv[]);     // replace this process's program; returns only on error
pid_t waitpid(pid_t pid, int *status, int options);     // collect a child's exit status
int   pipe(int fds[2]);                                 // fds[0] = read end, fds[1] = write end
int   dup2(int old, int new);                           // make `new` refer to old's description (used to set up 0, 1, 2)
int   kill(pid_t pid, int sig);                         // send a signal (pid < 0: a whole process group)
int   sigaction(int sig, const struct sigaction *act, struct sigaction *old);  // install a handler
```

The signals you will meet most:

| Signal | Default | Sent when |
|---|---|---|
| `SIGINT` (2) | terminate | you press Ctrl-C |
| `SIGTERM` (15) | terminate | someone asks politely: `kill`, systemd, Docker, Kubernetes |
| `SIGKILL` (9) | terminate | someone insists; **can't be caught or ignored** |
| `SIGPIPE` (13) | terminate | you write to a pipe with no readers (Rust ignores it; chapter 1) |
| `SIGCHLD` (20 / 17) | ignore | a child stopped or exited |
| `SIGHUP` (1) | terminate | the terminal closed; by convention, "reload your config" for daemons |

`std` wraps the common case: `std::process::Command` builds a child (on most platforms with `posix_spawn`, a combined fork-and-exec), `Child` owns it, `ExitStatus` describes how it ended, and `std::io::pipe()` creates a close-on-exec pipe. For signals, `std` has nothing beyond `Child::kill`; the `signal-hook` crate provides safe handler registration.

## 4. Small Example

```rust
{{#include ../../code/ch08-processes/src/bin/spawn.rs:all}}
```

## 5. Build and Run

```console
$ cargo run -q -p ch08-processes --bin spawn
uname -> "Darwin arm64", status exit status: 0
ls /no/such -> success=false code=Some(1)
no-such-program -> Err(NotFound)
spawned sleep as pid 31629
after kill -> code=None signal=Some(9)
```

Three different outcomes, three different shapes:

- **The program ran and failed.** `ls` exited with code 1. `status()` returned `Ok`: from the parent's point of view, nothing went wrong. Checking `success()` is your job.
- **The program couldn't be started.** There's no `no-such-program`, so `exec` failed and `status()` returned `Err(NotFound)`.
- **The program was killed.** A process ended by a signal has **no exit code**: `code()` is `None` and `signal()` (from `ExitStatusExt`) is `Some(9)`. Shells report this as status 128 + signal number, which is why chapter 1's `abort` showed 134 (128 + 6).

## 6. What the Machine Did

### fork, exec, wait by hand

`Command` hides three system calls. Here they are without it:

```rust
{{#include ../../code/ch08-processes/src/bin/fork_raw.rs:all}}
```

```console
$ cargo run -q -p ch08-processes --bin fork_raw
parent pid 31630
hello from child, pid 31631
before wait:
  PID  PPID STAT COMMAND
31631 31630 Z    <defunct>
waitpid: exited=true code=0
after wait:
  PID STAT
```

`fork` returned twice: once in the parent (with the child's PID) and once in the child (with 0). The child replaced itself with `echo`, which printed and exited. For the next 300 ms the parent didn't call `waitpid`, and `ps` shows the child in state `Z`, `<defunct>`: a zombie. It's using no memory or CPU, only a process-table entry holding its exit status. After `waitpid` collected the status, the entry is gone.

A server that spawns children and never waits for them accumulates zombies until the process table fills up. `Child::wait`, `status()` and `output()` all wait for you; a `Child` that is dropped without being waited for is *not* waited for automatically.

Notice the `SAFETY` comment on `fork`. In a multithreaded program, `fork` copies only the calling thread. If another thread held a lock at that moment (inside `malloc`, say), the child gets the lock in its locked state and no thread to release it. Between `fork` and `exec`, the child may safely call only **async-signal-safe** functions (no allocation, no locks, no `println!`). This is why `Command` uses `posix_spawn` when it can, and why you should almost never call `fork` from Rust.

### A pipeline

![ls /usr/bin | grep ^z | wc -l: three processes, two pipes](../diagrams/ch08-pipeline.svg)

```rust,ignore
{{#include ../../code/ch08-processes/src/bin/pipeline.rs:all}}
```

```console
$ cargo run -q -p ch08-processes --bin pipeline
      19
[ls: exit status: 0]
[grep: exit status: 0]
[wc: exit status: 0]
```

For each stage, `Stdio::piped()` asked `Command` to create a pipe and connect its write end to the child's descriptor 1. `child.stdout.take()` moved the read end out of the `Child` into our hands, and `Stdio::from(out)` passed it to the next child as descriptor 0. Then the important part, which ownership did for us: **the parent kept no copies.** The write end exists only in the producing child; the read end was moved into the consuming child and dropped from our side when `spawn` returned. So when `ls` exits, the last write end of pipe 1 closes, `grep` sees EOF, finishes, closes pipe 2's write end, and `wc` sees EOF and prints its count.

## 7. What the Compiler Proved

**Proved by the compiler:**

- **Pipe ends have one owner each.** `child.stdout` is an `Option<ChildStdout>`; taking it moves it. You can't accidentally keep a copy of a read end you handed to the next stage, because you no longer have it.
- **Descriptors you create through `std` are close-on-exec.** `File`, `TcpStream`, `std::io::pipe()` and the pipes `Command` creates all set `O_CLOEXEC`. They can't leak into children by accident.
- **A `Child`'s handles can't outlive their usefulness unsafely.** Dropping `ChildStdin` closes the write end; `wait` closes it for you first, so a child waiting for EOF on its stdin isn't deadlocked by its parent.

**Not proved: still your job.**

- **That every child is waited for.** Dropping a `Child` doesn't wait. Zombies are a resource leak the compiler can't see.
- **That descriptors created *outside* `std` are close-on-exec.** A raw `libc::pipe`, or a descriptor from a C library, is inherited by every child you spawn (section 9).
- **That a signal is handled safely.** A handler interrupts your program between any two instructions. Whatever it touches must be safe to touch at any moment. `signal-hook` restricts what you can do; raw `sigaction` doesn't.
- **That children are told when you stop.** Signals aren't inherited or forwarded (section 9).

## 8. Observe

**See the process tree.** `ps -o pid,ppid,stat,command` shows each process's parent and state (`S` sleeping, `R` running, `Z` zombie, `T` stopped). `pstree` (Linux, or `brew install pstree`) draws the tree. Run `pipeline` with a slow stage (`"yes | head -c 100000000 | wc -c"`) and look at it from another terminal.

**See who holds a pipe.** `lsof -p <pid>` lists `PIPE` entries with an identifier; the same identifier in two processes is the same pipe. On Linux, `ls -l /proc/<pid>/fd` shows `pipe:[123456]`. This is how you find the process holding the write end that keeps your reader from seeing EOF.

**Watch the system calls.** On Linux, `strace -f -e trace=process,pipe2,dup2,close target/debug/pipeline` follows children (`-f`) and shows the `pipe2(..., O_CLOEXEC)`, the `clone`/`vfork` for each child, the `dup2` that installs each pipe end as descriptor 0 or 1, and the `wait4` that collects each status.

**Send signals by hand.** `kill -TERM <pid>`, `kill -INT <pid>` (same as Ctrl-C), `kill -KILL <pid>`. `kill -l` lists every signal with its number.

## 9. Break It

### A write end that won't close

```rust,ignore
{{#include ../../code/ch08-processes/src/bin/leaked_end.rs:all}}
```

```console
$ cargo run -q -p ch08-processes --bin leaked_end
leaky: wc still waiting for EOF after 2s; killing it
fixed: wc printed 3 after 0.01s
```

![Who still holds the write end?](../diagrams/ch08-leaked-end.svg)

In the leaky version, the pipe comes from raw `libc::pipe`, without `O_CLOEXEC`. When `Command` spawns `wc`, `wc` inherits *every* descriptor not marked close-on-exec, including the write end of the very pipe it is reading. The parent writes three lines and drops its write end, but `wc` still holds one. A pipe's reader sees EOF only when all write ends are closed, so `wc` waits forever for itself. (The first version of this example didn't have the 2-second timeout. It hung the build.)

In real programs the extra holder is usually a different process: a helper you spawned, which inherited the write end and keeps running long after you're done. The reader hangs until that unrelated process exits. The fix is the same either way: create descriptors close-on-exec (`std::io::pipe()`, or `O_CLOEXEC`/`pipe2` in raw code), and close the ends you don't need right after spawning.

### Kill a worker mid-job

```rust,ignore
{{#include ../../code/ch08-processes/src/bin/worker.rs:all}}
```

Send it `SIGKILL` while it runs. `SIGKILL` can't be caught, so the handler never runs: the process is terminated wherever it happens to be, partway through a job, with the log still in the `BufWriter`:

```console
$ target/debug/worker & sleep 0.55; kill -KILL $!; wait $!; echo "status=$?"
worker pid 32092
status=137
$ wc -c < $TMPDIR/ch08-worker.log
       0
```

About five jobs' worth of log lines, and the file is empty: everything was still in the buffer. Remove the two `register` calls and an ordinary `SIGTERM` does the same, with status 143 (128 + 15).

### Orphan the children

```rust,ignore
{{#include ../../code/ch08-processes/src/bin/supervisor.rs:all}}
```

In naive mode, the supervisor doesn't handle `SIGTERM`:

```console
$ target/debug/supervisor & sleep 0.5; kill -TERM $!; sleep 0.2
supervisor 32099 started children [32114, 32128]
$ ps -o pid,ppid,stat,command -p 32114,32128
  PID  PPID STAT COMMAND
32114     1 SN   sleep 30
32128     1 SN   sleep 30
```

![Signals go to one process, not to its children](../diagrams/ch08-orphans.svg)

The supervisor is gone, and its children are still running, now with parent PID 1. Nobody will stop them. In a container, that might be the process that should have shut down; on a developer machine, it's the server still holding port 7878 after you "stopped" it.

This is exactly what happened while building this book's `rkv` prototype. A test ran the server with `cargo run -- serve` and sent `kill -TERM` to the PID it got back. That PID was `cargo`'s, not the server's. `cargo` died, the server didn't, and the next test couldn't bind its port. The fix was to signal the server binary directly.

## 10. Improve It

**Use `Command`, and wait for every child.** `status()` and `output()` wait for you. For long-running children, keep the `Child` and call `wait()` (or `try_wait()` in a loop) before you exit.

**Create every descriptor close-on-exec.** `std` already does. In `unsafe` code, use `pipe2(fds, O_CLOEXEC)`, `open(..., O_CLOEXEC)`, and `accept4(..., SOCK_CLOEXEC)`. When you *want* a child to inherit something specific, pass it explicitly through `Stdio`, or clear the flag on that one descriptor just before spawning.

**Handle `SIGTERM` and `SIGINT` with a flag.** The handler sets an `AtomicBool`; the main loop checks it at safe points (between requests, between jobs), finishes the current unit of work, flushes, and exits normally:

```console
$ target/debug/worker & sleep 0.55; kill -TERM $!; wait $!; echo "status=$?"
worker pid 32074
stop requested: finished 4 jobs cleanly, log flushed
status=0
$ tail -2 $TMPDIR/ch08-worker.log
job 3 start
job 3 end
```

![SIGTERM arrives during job 3](../diagrams/ch08-shutdown.svg)

Every job that started also ended, and the log is intact. `rkv`'s server does the same with Tokio's signal support (chapter 17): stop accepting connections, let in-flight requests finish, then exit.

**Forward signals to your children.** A process that starts children owns their lifecycle. On `SIGTERM`, send `SIGTERM` to each child, wait for each one, then exit:

```console
$ target/debug/supervisor forward & sleep 0.5; kill -TERM $!; wait $!
supervisor 32135 started children [32150, 32164]
child 32150 -> signal: 15 (SIGTERM)
child 32164 -> signal: 15 (SIGTERM)
supervisor exiting cleanly
```

When the children are a whole tree you don't control, put them in their own **process group** (`CommandExt::process_group(0)`) and signal the group with `kill(-pgid, SIGTERM)`. This is what your shell does when you press Ctrl-C: the terminal sends `SIGINT` to the whole foreground process group, not just one process.

**Keep signal handlers trivial.** Set a flag, write a byte to a pipe (the **self-pipe trick**, useful when the main loop is waiting in `poll`), and nothing else. No allocation, no locks, no `println!`. `signal-hook` gives you exactly these safe operations: `flag::register`, plus iterators and pipes for more complex cases.

## 11. Exercises

1. Extend `pipeline` to support `> file` at the end of the line, by opening the file and passing it as the last stage's `stdout`.
2. Make `pipeline` print each stage's PID before waiting, and run `"sleep 5 | sleep 5 | sleep 5"`. Look at the processes with `ps` while it runs. What is each one's parent?
3. In `fork_raw`, call `println!` in the child before `exec` without a newline at the end, and look at the output. Then explain why output can appear twice when a program forks with unflushed `stdout` buffers.
4. Remove the `waitpid` from `fork_raw` and make the parent sleep for 10 seconds instead. Watch the zombie with `ps`. What happens to it when the parent exits?
5. Write a program that spawns `sleep 30` with `process_group(0)` and then exits without waiting. Find the child's process group with `ps -o pid,pgid,command` and kill the whole group with one `kill` command.
6. Add `SIGHUP` handling to `worker` that reopens its log file (the classic log-rotation protocol). Test it with `mv` on the log file followed by `kill -HUP`.
7. Write a "timeout" program: `timeout SECONDS COMMAND ARGS...` that runs the command, sends it `SIGTERM` if it's still running after the time limit, `SIGKILL` two seconds after that, and exits with the child's status.

## 12. Checkpoint

You should now be able to answer:

- What does `fork` copy, and what does `exec` replace? What survives both?
- Why does `Command` prefer `posix_spawn`, and why is `fork` dangerous in a multithreaded program?
- What is a zombie, who cleans it up, and what happens to a child whose parent dies?
- When does the reader of a pipe see EOF? Why did the leaky example hang forever?
- What is close-on-exec, and which descriptors have it by default in Rust?
- Why must a signal handler do almost nothing, and what's the standard pattern for graceful shutdown?
- Why didn't `kill -TERM` on `cargo run` stop the server, and how do you make sure a parent's children stop with it?

This completes Part II. [Chapter 9](09-unsafe-rust-and-raw-pointers.md) goes below `std` entirely: `unsafe` code, raw pointers, and how to write the safety contracts we have been relying on in every `SAFETY` comment so far.
