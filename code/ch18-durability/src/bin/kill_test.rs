//! Write to an rkv server until it is killed with SIGKILL; count lost acknowledged writes.
use rkv::client::Client;
use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

// ANCHOR: all
fn trial(sync: bool) -> std::io::Result<()> {
    let dir = std::env::current_dir()?.join(format!("target/ch18-kill-{sync}"));
    let _ = std::fs::remove_dir_all(&dir);
    let start = |dir: &std::path::Path| -> std::io::Result<(std::process::Child, String)> {
        let mut cmd = Command::new("target/release/rkv");
        cmd.args(["serve", "--addr", "127.0.0.1:0", "--dir"]).arg(dir);
        if !sync {
            cmd.arg("--no-sync");
        }
        let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        let mut line = String::new();
        BufReader::new(child.stdout.take().unwrap()).read_line(&mut line)?;
        Ok((child, line.trim().trim_start_matches("listening on ").to_string()))
    };

    let (mut server, addr) = start(&dir)?;
    let writer = std::thread::spawn(move || {
        let mut c = Client::connect(&addr).unwrap();
        let mut acked = 0u32;
        while c.set(format!("k{acked:07}").as_bytes(), &[7; 100]).is_ok() {
            acked += 1; // the server said OK: it promised this write
        }
        acked
    });
    let t = Instant::now();
    std::thread::sleep(Duration::from_millis(500));
    server.kill()?; // SIGKILL
    server.wait()?;
    let acked = writer.join().unwrap();
    let secs = t.elapsed().as_secs_f64();

    let (mut server, addr) = start(&dir)?;
    let mut c = Client::connect(&addr)?;
    let lost = (0..acked).filter(|i| c.get(format!("k{i:07}").as_bytes()).unwrap().is_none()).count();
    server.kill()?;
    server.wait()?;
    println!("sync={sync:<5}  {acked:>6} writes acknowledged in {secs:.1} s ({:>6.0}/s), {lost} lost after kill -9",
        acked as f64 / secs);
    Ok(())
}

fn main() -> std::io::Result<()> {
    trial(true)?;
    trial(false)
}
// ANCHOR_END: all
