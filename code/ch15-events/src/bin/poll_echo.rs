//! A single-threaded echo server built on poll(2).
use std::collections::HashMap;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::fd::{AsRawFd, RawFd};

// ANCHOR: conn
/// Everything one connection needs between events: no thread, no stack, just this.
struct Conn {
    stream: TcpStream,
    out: Vec<u8>, // bytes read but not yet written back (the peer may be slow to read)
    eof: bool,    // the peer has finished sending (half-close); flush `out`, then close
}
// ANCHOR_END: conn

// ANCHOR: loop
fn main() -> io::Result<()> {
    let addr = std::env::args().nth(1).unwrap_or("127.0.0.1:7200".into());
    let listener = TcpListener::bind(&addr)?;
    listener.set_nonblocking(true)?;
    let mut conns: HashMap<RawFd, Conn> = HashMap::new();
    eprintln!("poll_echo on {addr}, one thread");

    loop {
        // 1. Build the interest list: the listener, plus every connection.
        let mut fds = vec![libc::pollfd { fd: listener.as_raw_fd(), events: libc::POLLIN, revents: 0 }];
        for (&fd, c) in &conns {
            // Interested in reading until the peer's EOF; in writing only while output is pending.
            let events = if c.eof { 0 } else { libc::POLLIN } | if c.out.is_empty() { 0 } else { libc::POLLOUT };
            fds.push(libc::pollfd { fd, events, revents: 0 });
        }

        // 2. Sleep until at least one descriptor is ready.
        // SAFETY: `fds` is a valid array of `fds.len()` pollfd structs for the whole call.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, -1) };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == ErrorKind::Interrupted { continue; }
            return Err(e);
        }

        // 3. Handle every ready descriptor; none of these calls can block.
        for p in &fds {
            if p.revents == 0 {
                continue;
            }
            if p.fd == listener.as_raw_fd() {
                accept_all(&listener, &mut conns)?;
            } else if !service(conns.get_mut(&p.fd).unwrap(), p.revents) {
                conns.remove(&p.fd); // dropping the TcpStream closes it
            }
        }
    }
}

fn accept_all(listener: &TcpListener, conns: &mut HashMap<RawFd, Conn>) -> io::Result<()> {
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(true)?;
                conns.insert(stream.as_raw_fd(), Conn { stream, out: Vec::new(), eof: false });
            }
            Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(()), // queue drained
            Err(e) => return Err(e),
        }
    }
}
// ANCHOR_END: loop

// ANCHOR: service
/// Read what's available, write what fits. Returns false when the connection is done.
fn service(c: &mut Conn, revents: libc::c_short) -> bool {
    if !c.eof && revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
        let mut buf = [0u8; 4096];
        loop {
            match c.stream.read(&mut buf) {
                Ok(0) => { c.eof = true; break; }            // peer done sending: stop reading
                Ok(n) => c.out.extend_from_slice(&buf[..n]), // queue the echo
                Err(e) if e.kind() == ErrorKind::WouldBlock => break, // drained for now
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => return false,
            }
        }
    }
    while !c.out.is_empty() {
        match c.stream.write(&c.out) {
            Ok(n) => { c.out.drain(..n); } // a partial write keeps the rest for next time
            Err(e) if e.kind() == ErrorKind::WouldBlock => break, // peer is slow: wait for POLLOUT
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return false,
        }
    }
    !(c.eof && c.out.is_empty()) // close once the peer is done and everything is echoed
}
// ANCHOR_END: service
