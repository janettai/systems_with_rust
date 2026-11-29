//! `rcat [-b BYTES] [FILE...]`: concatenate files to stdout with an explicit buffer size.
use std::fs::File;
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::process::ExitCode;

// ANCHOR: copy
/// Copy everything from `src` to `dst` through `buf`. Returns bytes copied.
fn copy_through(src: &mut impl Read, dst: &mut impl Write, buf: &mut [u8]) -> io::Result<u64> {
    let mut total = 0;
    loop {
        let n = match src.read(buf) {
            Ok(0) => return Ok(total), // end of file
            Ok(n) => n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        dst.write_all(&buf[..n])?; // write exactly what we read: &buf[..n], not &buf
        total += n as u64;
    }
}
// ANCHOR_END: copy

// ANCHOR: main
fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut size = 64 * 1024;
    if args.first().map(String::as_str) == Some("-b") {
        size = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(size);
        args.drain(..2.min(args.len()));
    }
    if args.is_empty() {
        args.push("-".into());
    }

    // Unbuffered stdout: a File on descriptor 1, so each write_all is a write(2).
    // SAFETY: fd 1 stays open for the whole program; ManuallyDrop keeps us from closing it.
    let mut out = std::mem::ManuallyDrop::new(unsafe { File::from_raw_fd(io::stdout().as_raw_fd()) });
    let mut buf = vec![0u8; size];
    let mut status = ExitCode::SUCCESS;

    for path in &args {
        let result = if path == "-" {
            copy_through(&mut io::stdin().lock(), &mut *out, &mut buf)
        } else {
            File::open(path).and_then(|mut f| copy_through(&mut f, &mut *out, &mut buf))
        };
        match result {
            Ok(_) => {}
            Err(e) if e.kind() == ErrorKind::BrokenPipe => return ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("rcat: {path}: {e}"); // report, then keep going with the next file
                status = ExitCode::FAILURE;
            }
        }
    }
    status
}
// ANCHOR_END: main
