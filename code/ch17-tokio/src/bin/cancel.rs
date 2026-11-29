//! Cancellation safety: what select! does to a half-finished read.
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

// ANCHOR: sender
/// Send 5 frames of [len: u8][payload], each in two halves 15 ms apart.
async fn slow_sender(mut s: TcpStream) {
    for i in 0..5u8 {
        let payload = [b'a' + i; 7];
        let mut frame = vec![7u8];
        frame.extend_from_slice(&payload);
        s.write_all(&frame[..4]).await.unwrap();
        tokio::time::sleep(Duration::from_millis(15)).await;
        s.write_all(&frame[4..]).await.unwrap();
    }
}
// ANCHOR_END: sender

// ANCHOR: unsafe_reader
/// NOT cancellation-safe: read_exact may have consumed part of a frame when the
/// timeout branch wins and the read_exact future is dropped.
async fn reader_read_exact(mut s: TcpStream) -> Vec<String> {
    let mut out = Vec::new();
    loop {
        let mut frame = [0u8; 8];
        tokio::select! {
            r = s.read_exact(&mut frame) => match r {
                Ok(_) => out.push(String::from_utf8_lossy(&frame[1..]).into_owned()),
                Err(_) => return out,
            },
            _ = tokio::time::sleep(Duration::from_millis(10)) => {} // "do housekeeping", loop again
        }
    }
}
// ANCHOR_END: unsafe_reader

// ANCHOR: safe_reader
/// Cancellation-safe: bytes go into a buffer that outlives each select!, so a
/// cancelled read_buf loses nothing; complete frames are cut out of the buffer.
async fn reader_buffered(mut s: TcpStream) -> Vec<String> {
    let mut out = Vec::new();
    let mut buf: Vec<u8> = Vec::with_capacity(64);
    loop {
        while buf.len() >= 8 {
            out.push(String::from_utf8_lossy(&buf[1..8]).into_owned());
            buf.drain(..8);
        }
        tokio::select! {
            r = s.read_buf(&mut buf) => if r.unwrap_or(0) == 0 { return out },
            _ = tokio::time::sleep(Duration::from_millis(10)) => {}
        }
    }
}
// ANCHOR_END: safe_reader

#[tokio::main]
async fn main() {
    for safe in [false, true] {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        let sender = tokio::spawn(async move { slow_sender(TcpStream::connect(addr).await.unwrap()).await });
        let (s, _) = l.accept().await.unwrap();
        let got = if safe { reader_buffered(s).await } else { reader_read_exact(s).await };
        sender.await.unwrap();
        println!("{:<28} {got:?}", if safe { "buffer + read_buf:" } else { "read_exact in select!:" });
    }
}
