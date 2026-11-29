//! Running other programs with std::process::Command.
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, Stdio};

// ANCHOR: all
fn main() -> std::io::Result<()> {
    // Run to completion and capture output.
    let out = Command::new("uname").arg("-sm").output()?;
    println!("uname -> {:?}, status {}", String::from_utf8_lossy(&out.stdout).trim(), out.status);

    // A program that fails: exit code is data, not an Err.
    let status = Command::new("ls").arg("/no/such").stderr(Stdio::null()).status()?;
    println!("ls /no/such -> success={} code={:?}", status.success(), status.code());

    // A program that can't be started at all: that IS an Err.
    let err = Command::new("no-such-program").status().unwrap_err();
    println!("no-such-program -> Err({:?})", err.kind());

    // A program killed by a signal has no exit code.
    let mut child = Command::new("sleep").arg("30").spawn()?;
    println!("spawned sleep as pid {}", child.id());
    child.kill()?; // sends SIGKILL
    let status = child.wait()?;
    println!("after kill -> code={:?} signal={:?}", status.code(), status.signal());
    Ok(())
}
// ANCHOR_END: all
