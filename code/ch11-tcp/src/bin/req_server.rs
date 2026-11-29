//! Replies only after reading a complete fixed-size request (like most protocols).
use std::io::{self, Read, Write};
use std::net::TcpListener;

// ANCHOR: all
fn main() -> io::Result<()> {
    let listener = TcpListener::bind(std::env::args().nth(1).unwrap_or("127.0.0.1:7002".into()))?;
    for stream in listener.incoming() {
        let mut s = stream?;
        std::thread::spawn(move || -> io::Result<()> {
            let mut req = [0u8; 12];
            loop {
                if s.read_exact(&mut req).is_err() {
                    return Ok(()); // client went away
                }
                s.write_all(&req)?; // reply only once the whole request has arrived
            }
        });
    }
    Ok(())
}
// ANCHOR_END: all
