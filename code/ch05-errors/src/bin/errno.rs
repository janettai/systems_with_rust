//! Make the kernel say no in several ways, and look at what comes back.
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::net::TcpStream;

// ANCHOR: report
fn report<T>(what: &str, result: io::Result<T>) {
    match result {
        Ok(_) => println!("{what:<28} ok"),
        Err(e) => println!(
            "{what:<28} errno {:>2}  {:<18} {e}",
            e.raw_os_error().map_or("-".into(), |n| n.to_string()),
            format!("{:?}", e.kind()),
        ),
    }
}
// ANCHOR_END: report

// ANCHOR: main
fn main() {
    let tmp = std::env::temp_dir();
    report("open missing file", File::open("/no/such/file"));
    report("open root-only file", File::open("/etc/sudoers"));
    report("create dir that exists", fs::create_dir(&tmp));
    report("read a directory", File::open(&tmp).and_then(|mut f| f.read(&mut [0; 8])));
    report("write a read-only file", File::open("/etc/hosts").and_then(|mut f| f.write(b"x")));
    report("connect to closed port", TcpStream::connect("127.0.0.1:1"));
    report("create in read-only fs", File::create("/System/x"));
    report("not an OS error", "12x".parse::<u8>().map_err(io::Error::other));
}
// ANCHOR_END: main
