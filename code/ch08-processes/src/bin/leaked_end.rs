//! A pipe's reader sees EOF only when EVERY write end is closed, in every process.
use std::io::Write;
use std::os::fd::{FromRawFd, OwnedFd};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

// ANCHOR: all
fn demo(leaky: bool) -> std::io::Result<()> {
    let (reader, mut writer): (OwnedFd, std::fs::File) = if leaky {
        let mut fds = [0; 2];
        // SAFETY: fds has room for two descriptors. Note: no O_CLOEXEC.
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        // SAFETY: pipe() just created both; we take sole ownership of each.
        unsafe { (OwnedFd::from_raw_fd(fds[0]), std::fs::File::from_raw_fd(fds[1])) }
    } else {
        let (r, w) = std::io::pipe()?; // std's pipes are close-on-exec
        (r.into(), std::fs::File::from(OwnedFd::from(w)))
    };

    // wc inherits every descriptor that isn't close-on-exec, including, in the leaky
    // case, the write end of the very pipe it is reading from.
    let mut wc = Command::new("wc").arg("-l").stdin(Stdio::from(reader)).stdout(Stdio::piped()).spawn()?;
    writer.write_all(b"one\ntwo\nthree\n")?;
    drop(writer); // we're done writing: our write end is closed

    let label = if leaky { "leaky" } else { "fixed" };
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(2) {
        if wc.try_wait()?.is_some() {
            let out = wc.wait_with_output()?;
            println!("{label}: wc printed {} after {:.2}s", String::from_utf8_lossy(&out.stdout).trim(), t.elapsed().as_secs_f64());
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    println!("{label}: wc still waiting for EOF after 2s; killing it");
    wc.kill()?;
    wc.wait()?;
    Ok(())
}

fn main() -> std::io::Result<()> {
    demo(true)?;
    demo(false)
}
// ANCHOR_END: all
