//! The same echo server on mio (kqueue on macOS, epoll on Linux).
use mio::net::{TcpListener, TcpStream};
use mio::{Events, Interest, Poll, Token};
use std::collections::HashMap;
use std::io::{self, ErrorKind, Read, Write};

const LISTENER: Token = Token(0);

// ANCHOR: all
struct Conn {
    stream: TcpStream,
    out: Vec<u8>,
    eof: bool,      // peer finished sending: flush, then close
    writable: bool, // are we currently registered for WRITABLE?
}

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let addr = args.iter().find(|a| !a.starts_with("--")).map_or("127.0.0.1:7201", |s| s.as_str()).parse().unwrap();
    let read_once = args.iter().any(|a| a == "--read-once"); // section 9's bug
    let slow = args.iter().any(|a| a == "--slow"); // section 9's other bug

    let mut poll = Poll::new()?; // kqueue() / epoll_create()
    let mut events = Events::with_capacity(1024);
    let mut listener = TcpListener::bind(addr)?; // already non-blocking
    poll.registry().register(&mut listener, LISTENER, Interest::READABLE)?;
    let mut conns: HashMap<Token, Conn> = HashMap::new();
    let mut next = 1;

    loop {
        poll.poll(&mut events, None)?; // kevent() / epoll_wait(): sleep until something is ready
        for ev in &events {
            if ev.token() == LISTENER {
                loop {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let token = Token(next);
                            next += 1;
                            poll.registry().register(&mut stream, token, Interest::READABLE)?;
                            conns.insert(token, Conn { stream, out: Vec::new(), eof: false, writable: false });
                        }
                        Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                        Err(e) => return Err(e),
                    }
                }
                continue;
            }
            let token = ev.token();
            let Some(c) = conns.get_mut(&token) else { continue };
            let mut done = false;
            if ev.is_readable() && !c.eof {
                let mut buf = [0u8; 16]; // small on purpose, to make the --read-once bug visible
                loop {
                    match c.stream.read(&mut buf) {
                        Ok(0) => { c.eof = true; break; }
                        Ok(n) => c.out.extend_from_slice(&buf[..n]),
                        Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                        Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                        Err(_) => { done = true; break; }
                    }
                    if read_once { break; } // BUG: mio is edge-triggered; we must read until WouldBlock
                }
                if slow {
                    std::thread::sleep(std::time::Duration::from_secs(1)); // BUG: blocking in the loop
                }
            }
            while !c.out.is_empty() && !done {
                match c.stream.write(&c.out) {
                    Ok(n) => { c.out.drain(..n); }
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(_) => done = true,
                }
            }
            if done || (c.eof && c.out.is_empty()) {
                conns.remove(&token); // drop deregisters and closes
            } else if c.out.is_empty() == c.writable {
                // Interest changed: ask for WRITABLE only while output is pending.
                // (Re-registering only on change saves a system call per event.)
                c.writable = !c.out.is_empty();
                let interest = if c.writable { Interest::READABLE | Interest::WRITABLE } else { Interest::READABLE };
                poll.registry().reregister(&mut c.stream, token, interest)?;
            }
        }
    }
}
// ANCHOR_END: all
