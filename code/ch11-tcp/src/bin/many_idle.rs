//! Open N idle connections to a server and hold them for a few seconds.
use std::net::TcpStream;
use std::time::Duration;

fn main() {
    let n: usize = std::env::args().nth(1).and_then(|s| s.parse().ok()).unwrap_or(1000);
    let addr = std::env::args().nth(2).unwrap_or("127.0.0.1:7000".into());
    let pace = std::env::args().any(|a| a == "--pace");
    let (mut conns, mut errors) = (Vec::new(), 0);
    for _ in 0..n {
        match TcpStream::connect(&addr) {
            Ok(s) => conns.push(s),
            Err(_) => errors += 1,
        }
        if pace {
            std::thread::sleep(Duration::from_micros(500)); // give the server time to accept
        }
    }
    eprintln!("holding {} idle connections ({errors} failed)", conns.len());
    std::thread::sleep(Duration::from_secs(4));
}
