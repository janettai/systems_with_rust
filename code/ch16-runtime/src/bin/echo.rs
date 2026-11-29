//! An echo server on `tiny`: written like chapter 11, running like chapter 15.
use ch16_runtime::{TcpListener, TcpStream, block_on, spawn};
use std::io;

// ANCHOR: all
async fn handle(mut stream: TcpStream) -> io::Result<()> {
    let mut buf = [0u8; 4096];
    loop {
        let n = stream.read(&mut buf).await?; // looks blocking; actually yields to the executor
        if n == 0 {
            return Ok(());
        }
        stream.write_all(&buf[..n]).await?;
    }
}

fn main() -> io::Result<()> {
    let addr = std::env::args().nth(1).unwrap_or("127.0.0.1:7300".into()).parse().unwrap();
    block_on(async move {
        let mut listener = TcpListener::bind(addr)?;
        eprintln!("tiny echo on {}", listener.local_addr()?);
        loop {
            let (stream, _) = listener.accept().await?;
            spawn(async move {
                if let Err(e) = handle(stream).await {
                    eprintln!("connection error: {e}");
                }
            });
        }
    })
}
// ANCHOR_END: all
