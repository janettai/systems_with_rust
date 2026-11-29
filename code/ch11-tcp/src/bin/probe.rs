//! Client-side experiments against a running server.
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::time::{Duration, Instant};

// ANCHOR: stall
/// Connect and send nothing: a slow (or malicious) client.
fn stall(addr: &str, secs: u64) -> io::Result<()> {
    let _s = TcpStream::connect(addr)?;
    eprintln!("staller: connected, now silent for {secs}s");
    std::thread::sleep(Duration::from_secs(secs));
    Ok(())
}

/// Connect, send "hi", wait up to 2 seconds for the echo.
fn ping(addr: &str) -> io::Result<()> {
    let t = Instant::now();
    let mut s = TcpStream::connect(addr)?;
    println!("ping: connect() returned after {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
    s.write_all(b"hi")?;
    s.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut buf = [0u8; 2];
    match s.read_exact(&mut buf) {
        Ok(()) => println!("ping: echo after {:.0} ms", t.elapsed().as_secs_f64() * 1e3),
        Err(e) => println!("ping: no echo after {:.0} ms ({:?})", t.elapsed().as_secs_f64() * 1e3, e.kind()),
    }
    Ok(())
}
// ANCHOR_END: stall

// ANCHOR: halfclose
/// Send a whole request, then shut down our sending side; read the reply until EOF.
fn half_close(addr: &str) -> io::Result<()> {
    let mut s = TcpStream::connect(addr)?;
    s.write_all(b"the whole request")?;
    s.shutdown(Shutdown::Write)?; // "I'm done sending": the server's read() returns 0
    let mut reply = String::new();
    s.read_to_string(&mut reply)?; // we can still receive until the server closes
    println!("half-close: got {reply:?}");
    Ok(())
}
// ANCHOR_END: halfclose

// ANCHOR: nagle
/// Request/response round trips where each request is written in two pieces.
fn round_trips(addr: &str, nodelay: bool) -> io::Result<()> {
    let mut s = TcpStream::connect(addr)?;
    s.set_nodelay(nodelay)?;
    let n = 50;
    let mut buf = [0u8; 12];
    let t = Instant::now();
    for _ in 0..n {
        s.write_all(b"HEAD")?; // a small header...
        s.write_all(b"bodybody")?; // ...then a small body, as a separate write
        s.read_exact(&mut buf)?; // wait for the full echo (12 bytes)
    }
    let per = t.elapsed().as_secs_f64() * 1e3 / n as f64;
    println!("nodelay={nodelay:<5} {per:>7.3} ms per round trip");
    Ok(())
}
// ANCHOR_END: nagle

/// Send 100 bytes without closing, then count how many come back within 2 seconds.
fn send100(addr: &str) -> io::Result<()> {
    let mut s = TcpStream::connect(addr)?;
    s.write_all(&[b'x'; 100])?;
    s.set_read_timeout(Some(Duration::from_secs(2)))?;
    let (mut got, mut buf) = (0, [0u8; 256]);
    while let Ok(n) = s.read(&mut buf) {
        if n == 0 { break; }
        got += n;
        if got == 100 { break; }
    }
    println!("send100: sent 100 bytes, got {got} back");
    Ok(())
}

fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let addr = args.get(1).map_or("127.0.0.1:7000", |s| s.as_str());
    match args.first().map(String::as_str) {
        Some("stall") => stall(addr, 5),
        Some("ping") => ping(addr),
        Some("half-close") => half_close(addr),
        Some("send100") => send100(addr),
        Some("nagle") => {
            round_trips(addr, false)?;
            round_trips(addr, true)
        }
        _ => {
            eprintln!("usage: probe stall|ping|half-close|nagle [ADDR]");
            Ok(())
        }
    }
}
