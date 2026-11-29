//! `tiny`: a single-threaded async runtime in about 300 lines.
//!
//! - an **executor** that owns tasks and polls the ones that have been woken;
//! - a **reactor** that waits on sockets (via mio) and timers, and wakes the tasks
//!   waiting for them;
//! - async `TcpListener`, `TcpStream`, and `sleep` built on the two.

use std::cell::RefCell;
use std::collections::{BinaryHeap, HashMap, VecDeque};
use std::cmp::Reverse;
use std::future::{Future, poll_fn};
use std::io::{self, ErrorKind, Read, Write};
use std::net::SocketAddr;
use std::pin::Pin;
use std::rc::Rc;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Wake, Waker};
use std::time::{Duration, Instant};

use mio::{Events, Interest, Token};

// ======================= executor =======================

// ANCHOR: executor
type BoxFuture = Pin<Box<dyn Future<Output = ()>>>;

struct Executor {
    tasks: HashMap<usize, BoxFuture>,       // every task not yet finished
    ready: Arc<Mutex<VecDeque<usize>>>,     // ids of tasks that have been woken
    next_id: usize,
    polls: u64,                             // statistics, for chapter 16's experiments
}

thread_local! {
    static EXEC: RefCell<Executor> = RefCell::new(Executor {
        tasks: HashMap::new(),
        ready: Arc::new(Mutex::new(VecDeque::new())),
        next_id: 0,
        polls: 0,
    });
}

/// What a Waker does in this runtime: put the task's id back on the ready queue.
struct TaskWaker {
    id: usize,
    ready: Arc<Mutex<VecDeque<usize>>>,
}

impl Wake for TaskWaker {
    fn wake(self: Arc<Self>) {
        self.ready.lock().unwrap().push_back(self.id);
    }
}

/// Start a task. It runs when the executor next polls it.
pub fn spawn(fut: impl Future<Output = ()> + 'static) {
    EXEC.with_borrow_mut(|ex| {
        let id = ex.next_id;
        ex.next_id += 1;
        ex.tasks.insert(id, Box::pin(fut));
        ex.ready.lock().unwrap().push_back(id); // a new task is ready to run
    });
}

/// Run `main` (and everything it spawns) until `main` finishes.
pub fn block_on<T: 'static>(main: impl Future<Output = T> + 'static) -> T {
    let result = Rc::new(RefCell::new(None));
    let slot = Rc::clone(&result);
    spawn(async move { *slot.borrow_mut() = Some(main.await) });

    loop {
        if let Some(out) = result.borrow_mut().take() {
            return out;
        }
        let ready: Vec<usize> = EXEC.with_borrow(|ex| ex.ready.lock().unwrap().drain(..).collect());
        if ready.is_empty() {
            // Nothing can run. Sleep in the reactor until a socket or timer wakes someone.
            if !reactor_wait() {
                panic!("tiny: deadlock: tasks are waiting, but nothing is registered to wake them");
            }
            continue;
        }
        for id in ready {
            // Take the task out while polling it, so it can call spawn() without a double borrow.
            let Some(mut fut) = EXEC.with_borrow_mut(|ex| ex.tasks.remove(&id)) else { continue };
            let queue = EXEC.with_borrow(|ex| Arc::clone(&ex.ready));
            let waker = Waker::from(Arc::new(TaskWaker { id, ready: queue }));
            let mut cx = Context::from_waker(&waker);
            EXEC.with_borrow_mut(|ex| ex.polls += 1);
            if fut.as_mut().poll(&mut cx).is_pending() {
                EXEC.with_borrow_mut(|ex| ex.tasks.insert(id, fut)); // not done: keep it
            } // Ready: the future is dropped here, and the task is gone
        }
    }
}

/// (tasks alive, total polls) since the program started.
pub fn stats() -> (usize, u64) {
    EXEC.with_borrow(|ex| (ex.tasks.len(), ex.polls))
}
// ANCHOR_END: executor

// ======================= reactor =======================

// ANCHOR: reactor
#[derive(Default)]
struct Waiters {
    read: Option<Waker>,
    write: Option<Waker>,
}

struct Reactor {
    poll: mio::Poll,
    events: Events,
    io: HashMap<Token, Waiters>, // who is waiting on which socket, for what
    timers: BinaryHeap<Reverse<(Instant, u64)>>,
    timer_wakers: HashMap<u64, Waker>,
    next: usize,
}

thread_local! {
    static REACTOR: RefCell<Reactor> = RefCell::new(Reactor {
        poll: mio::Poll::new().expect("create kqueue/epoll"),
        events: Events::with_capacity(1024),
        io: HashMap::new(),
        timers: BinaryHeap::new(),
        timer_wakers: HashMap::new(),
        next: 0,
    });
}

#[derive(Clone, Copy)]
enum Dir {
    Read,
    Write,
}

/// Remember that the current task wants to be woken when `token` is ready in `dir`.
fn want(token: Token, dir: Dir, waker: &Waker) {
    REACTOR.with_borrow_mut(|r| {
        let w = r.io.entry(token).or_default();
        let slot = match dir {
            Dir::Read => &mut w.read,
            Dir::Write => &mut w.write,
        };
        *slot = Some(waker.clone());
    });
}

/// Block until some registered socket or timer is ready, and wake its tasks.
/// Returns false if nothing at all is registered (so nothing could ever wake us).
fn reactor_wait() -> bool {
    REACTOR.with_borrow_mut(|r| {
        let waiting_io = r.io.values().any(|w| w.read.is_some() || w.write.is_some());
        if !waiting_io && r.timers.is_empty() {
            return false;
        }
        let timeout = r.timers.peek().map(|Reverse((t, _))| t.saturating_duration_since(Instant::now()));
        let Reactor { poll, events, .. } = &mut *r;
        if let Err(e) = poll.poll(events, timeout)
            && e.kind() != ErrorKind::Interrupted
        {
            panic!("reactor: {e}");
        }
        let fired: Vec<(Token, bool, bool)> =
            r.events.iter().map(|e| (e.token(), e.is_readable() || e.is_read_closed() || e.is_error(),
                                     e.is_writable() || e.is_write_closed() || e.is_error())).collect();
        for (token, readable, writable) in fired {
            if let Some(w) = r.io.get_mut(&token) {
                if readable && let Some(k) = w.read.take() {
                    k.wake();
                }
                if writable && let Some(k) = w.write.take() {
                    k.wake();
                }
            }
        }
        let now = Instant::now();
        while let Some(&Reverse((deadline, id))) = r.timers.peek() {
            if deadline > now { break; }
            r.timers.pop();
            if let Some(k) = r.timer_wakers.remove(&id) { k.wake(); }
        }
        true
    })
}
// ANCHOR_END: reactor

// ======================= async I/O types =======================

// ANCHOR: net
/// A registered mio source: registered once (edge-triggered), deregistered on drop.
struct Registered<S: mio::event::Source> {
    io: S,
    token: Token,
}

impl<S: mio::event::Source> Registered<S> {
    fn new(mut io: S) -> io::Result<Self> {
        let token = REACTOR.with_borrow_mut(|r| {
            r.next += 1;
            Token(r.next)
        });
        REACTOR.with_borrow(|r| r.poll.registry().register(&mut io, token, Interest::READABLE | Interest::WRITABLE))?;
        Ok(Registered { io, token })
    }

    /// The pattern every async I/O operation follows: try it; if it would block,
    /// leave our waker with the reactor and report Pending.
    fn poll_op<T>(&mut self, cx: &mut Context<'_>, dir: Dir, mut op: impl FnMut(&mut S) -> io::Result<T>) -> Poll<io::Result<T>> {
        loop {
            match op(&mut self.io) {
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    want(self.token, dir, cx.waker());
                    return Poll::Pending;
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                other => return Poll::Ready(other),
            }
        }
    }
}

impl<S: mio::event::Source> Drop for Registered<S> {
    fn drop(&mut self) {
        REACTOR.with_borrow_mut(|r| {
            let _ = r.poll.registry().deregister(&mut self.io);
            r.io.remove(&self.token);
        });
    }
}

pub struct TcpListener(Registered<mio::net::TcpListener>);
pub struct TcpStream(Registered<mio::net::TcpStream>);

impl TcpListener {
    pub fn bind(addr: SocketAddr) -> io::Result<Self> {
        Ok(TcpListener(Registered::new(mio::net::TcpListener::bind(addr)?)?))
    }
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.0.io.local_addr()
    }
    pub async fn accept(&mut self) -> io::Result<(TcpStream, SocketAddr)> {
        let (s, addr) = poll_fn(|cx| self.0.poll_op(cx, Dir::Read, |l| l.accept())).await?;
        Ok((TcpStream(Registered::new(s)?), addr))
    }
}

impl TcpStream {
    pub async fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        poll_fn(|cx| self.0.poll_op(cx, Dir::Read, |s| s.read(buf))).await
    }
    pub async fn write_all(&mut self, mut buf: &[u8]) -> io::Result<()> {
        while !buf.is_empty() {
            let n = poll_fn(|cx| self.0.poll_op(cx, Dir::Write, |s| s.write(buf))).await?;
            if n == 0 {
                return Err(ErrorKind::WriteZero.into());
            }
            buf = &buf[n..];
        }
        Ok(())
    }
}
// ANCHOR_END: net

// ANCHOR: sleep
/// A future that completes after `d`: the reactor's timer heap wakes it.
pub fn sleep(d: Duration) -> impl Future<Output = ()> {
    let deadline = Instant::now() + d;
    let mut id = None;
    poll_fn(move |cx| {
        if Instant::now() >= deadline {
            return Poll::Ready(());
        }
        REACTOR.with_borrow_mut(|r| {
            let id = *id.get_or_insert_with(|| {
                r.next += 1;
                r.timers.push(Reverse((deadline, r.next as u64)));
                r.next as u64
            });
            r.timer_wakers.insert(id, cx.waker().clone());
        });
        Poll::Pending
    })
}
// ANCHOR_END: sleep
