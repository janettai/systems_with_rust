//! A non-blocking socket never sleeps: it says "would block" instead.
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};

// ANCHOR: all
fn main() -> std::io::Result<()> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let mut client = TcpStream::connect(listener.local_addr()?)?;
    let (mut server_side, _) = listener.accept()?;

    server_side.set_nonblocking(true)?;
    let mut buf = [0u8; 64];
    match server_side.read(&mut buf) {
        Err(e) if e.kind() == ErrorKind::WouldBlock => println!("read with no data: WouldBlock (returned immediately)"),
        other => println!("unexpected: {other:?}"),
    }

    client.write_all(b"hello")?;
    std::thread::sleep(std::time::Duration::from_millis(10));
    println!("read after data arrived: {:?}", server_side.read(&mut buf).map(|n| String::from_utf8_lossy(&buf[..n]).into_owned()));

    // Fill the send buffer: a non-blocking write accepts what fits, then refuses.
    client.set_nonblocking(true)?;
    let chunk = vec![0u8; 1 << 20];
    let mut total = 0;
    loop {
        match client.write(&chunk) {
            Ok(n) => total += n,
            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
            Err(e) => return Err(e),
        }
    }
    println!("non-blocking writes accepted {total} bytes before WouldBlock (both kernels' buffers full)");
    Ok(())
}
// ANCHOR_END: all
