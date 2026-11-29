//! TCP delivers bytes, not messages. Feed frames through a reader that splits
//! and merges them arbitrarily, and recover the messages anyway.
use rkv::protocol::{Request, frame_into, parse_frame};
use std::io::{self, Read};

// ANCHOR: chopper
/// A reader that returns its data in awkward chunk sizes, like a real socket can.
struct Chopper {
    data: Vec<u8>,
    pos: usize,
    sizes: std::iter::Cycle<std::vec::IntoIter<usize>>,
}

impl Read for Chopper {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.sizes.next().unwrap().min(buf.len()).min(self.data.len() - self.pos);
        buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        Ok(n)
    }
}
// ANCHOR_END: chopper

fn wire() -> Vec<u8> {
    let mut wire = Vec::new();
    for req in [
        Request::Set { key: b"lang".to_vec(), value: b"rust".to_vec() },
        Request::Get { key: b"lang".to_vec() },
        Request::Del { key: b"lang".to_vec() },
    ] {
        let mut body = Vec::new();
        req.encode(&mut body);
        frame_into(&body, &mut wire);
    }
    wire
}

// ANCHOR: naive
/// WRONG: assumes each read() returns exactly one message.
fn naive(mut src: impl Read) {
    let mut buf = [0u8; 64];
    loop {
        let n = src.read(&mut buf).unwrap();
        if n == 0 {
            return;
        }
        let body = &buf[4.min(n)..n]; // "skip the 4-byte header, the rest is the message"
        println!("  naive: read {n:>2} bytes -> {:?}", Request::decode(body).map_err(|e| e.to_string()));
    }
}
// ANCHOR_END: naive

// ANCHOR: framed
/// RIGHT: accumulate bytes; hand out each frame once it is complete.
fn framed(mut src: impl Read) -> io::Result<()> {
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 64];
    loop {
        let n = src.read(&mut chunk)?;
        if n == 0 {
            return if buf.is_empty() { Ok(()) } else { Err(io::ErrorKind::UnexpectedEof.into()) };
        }
        buf.extend_from_slice(&chunk[..n]);
        print!("  framed: read {n:>2} bytes, buffered {:>2}", buf.len());
        let mut consumed = 0;
        while let Some((start, end)) = parse_frame(&buf[consumed..])? {
            let req = Request::decode(&buf[consumed + start..consumed + end])?;
            print!(" -> {req:?}");
            consumed += end;
        }
        println!();
        buf.drain(..consumed); // keep the incomplete tail for the next read
    }
}
// ANCHOR_END: framed

fn main() -> io::Result<()> {
    let wire = wire();
    println!("{} bytes on the wire for 3 requests: {:02x?}", wire.len(), &wire[..21]);
    let chop = || Chopper { data: wire.clone(), pos: 0, sizes: vec![7, 30, 3, 50].into_iter().cycle() };
    println!("naive decoder:");
    naive(chop());
    println!("framed decoder:");
    framed(chop())
}
