//! `echo [--threads] [ADDR]`: a blocking TCP echo server.
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};

// ANCHOR: handle
fn handle(mut stream: TcpStream) -> io::Result<()> {
    let peer = stream.peer_addr()?;
    eprintln!("[{peer}] connected");
    let mut buf = [0u8; 4096];
    loop {
        let n = stream.read(&mut buf)?; // blocks until the peer sends something (or closes)
        if n == 0 {
            eprintln!("[{peer}] closed");
            return Ok(()); // the peer shut down its sending side: EOF
        }
        stream.write_all(&buf[..n])?;
    }
}
// ANCHOR_END: handle

// ANCHOR: main
fn main() -> io::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let threads = args.iter().any(|a| a == "--threads");
    let addr = args.iter().find(|a| !a.starts_with("--")).map_or("127.0.0.1:7000", |s| s.as_str());

    let listener = TcpListener::bind(addr)?; // socket() + bind() + listen()
    eprintln!("listening on {} ({})", listener.local_addr()?, if threads { "thread per connection" } else { "one at a time" });
    for stream in listener.incoming() {
        let stream = stream?; // accept(): a new socket for this one connection
        if threads {
            std::thread::spawn(move || {
                if let Err(e) = handle(stream) {
                    eprintln!("connection error: {e}");
                }
            });
        } else if let Err(e) = handle(stream) {
            eprintln!("connection error: {e}");
        }
    }
    Ok(())
}
// ANCHOR_END: main
