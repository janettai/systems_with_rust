//! Four ways for a process to end, and what each one skips.
use std::io::{BufWriter, Write};

// ANCHOR: guard
struct Guard(&'static str);

impl Drop for Guard {
    fn drop(&mut self) {
        eprintln!("  drop: {}", self.0);
    }
}
// ANCHOR_END: guard

// ANCHOR: main
fn main() {
    let how = std::env::args().nth(1).unwrap_or_default();
    let _outer = Guard("guard in main");
    let mut out = BufWriter::new(std::io::stdout());
    writeln!(out, "  buffered line").unwrap();

    match how.as_str() {
        "return" => {}                         // normal return from main
        "exit" => std::process::exit(3),       // ends the process right here
        "panic" => panic!("something broke"),  // unwinds the stack, then exits 101
        "abort" => std::process::abort(),      // SIGABRT, no cleanup at all
        _ => {
            eprintln!("usage: endings return|exit|panic|abort");
            return;
        }
    }
    eprintln!("  end of main");
}
// ANCHOR_END: main
