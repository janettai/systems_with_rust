//! Skip `std`'s I/O layer and ask the kernel directly, via libc.

// ANCHOR: all
fn main() {
    let msg = b"hello, kernel\n";
    // SAFETY: the pointer and length describe `msg`, which is valid for reads
    // for the whole call; fd 1 is a plain integer the kernel will validate.
    let n = unsafe { libc::write(1, msg.as_ptr().cast(), msg.len()) };
    if n < 0 {
        // The kernel reported failure; errno says why.
        let err = std::io::Error::last_os_error();
        eprintln!("write failed: {err}");
        std::process::exit(1);
    }
    eprintln!("kernel accepted {n} of {} bytes", msg.len());
}
// ANCHOR_END: all
