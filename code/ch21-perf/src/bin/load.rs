//! Closed-loop load generator for rkv: N clients, each sending SETs back to back.
//!   load [--secs S] [--clients 1,4,16,64] [--mode no-sync|per-write|group|all]
//!   load --kill      acknowledged writes from 64 clients must survive kill -9
use rkv::client::Client;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

/// Start `target/release/rkv serve` on a fresh directory; return it and its address.
fn server(mode: &str, dir: &std::path::Path) -> std::io::Result<(Child, String)> {
    let _ = std::fs::remove_dir_all(dir);
    let mut cmd = Command::new("target/release/rkv");
    cmd.args(["serve", "--addr", "127.0.0.1:0", "--dir"]).arg(dir);
    match mode {
        "no-sync" => drop(cmd.arg("--no-sync")),
        "per-write" => drop(cmd.arg("--no-group-commit")),
        _ => {}
    }
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line)?;
    Ok((child, line.trim().trim_start_matches("listening on ").to_string()))
}

// ANCHOR: run
/// Every client sends SETs back to back for `secs`; returns (ops/s, p50 µs, p99 µs).
fn run(addr: &str, clients: usize, secs: f64) -> (f64, f64, f64) {
    let deadline = Instant::now() + Duration::from_secs_f64(secs);
    let threads: Vec<_> = (0..clients)
        .map(|c| {
            let addr = addr.to_string();
            std::thread::spawn(move || {
                let mut client = Client::connect(&addr).unwrap();
                let mut lat = Vec::new();
                while Instant::now() < deadline {
                    let key = format!("c{c}-{}", lat.len());
                    let t = Instant::now();
                    client.set(key.as_bytes(), &[7; 100]).unwrap();
                    lat.push(t.elapsed().as_secs_f64() * 1e6);
                }
                lat
            })
        })
        .collect();
    let mut all: Vec<f64> = threads.into_iter().flat_map(|t| t.join().unwrap()).collect();
    all.sort_by(f64::total_cmp);
    let pct = |p: f64| all[((all.len() - 1) as f64 * p) as usize];
    (all.len() as f64 / secs, pct(0.50), pct(0.99))
}
// ANCHOR_END: run

// ANCHOR: kill
/// 64 clients write until the server is killed with SIGKILL; then every write the
/// server acknowledged must be readable after a restart.
fn kill_check(dir: &std::path::Path) -> std::io::Result<()> {
    let (mut child, addr) = server("group", dir)?;
    let threads: Vec<_> = (0..64)
        .map(|c| {
            let addr = addr.clone();
            std::thread::spawn(move || {
                let mut client = Client::connect(&addr).unwrap();
                let mut acked = 0u32;
                while client.set(format!("c{c}-{acked}").as_bytes(), &[7; 100]).is_ok() {
                    acked += 1;
                }
                acked
            })
        })
        .collect();
    std::thread::sleep(Duration::from_secs(1));
    child.kill()?;
    child.wait()?;
    let acked: Vec<u32> = threads.into_iter().map(|t| t.join().unwrap()).collect();

    let mut cmd = Command::new("target/release/rkv");
    cmd.args(["serve", "--addr", "127.0.0.1:0", "--dir"]).arg(dir);
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line)?;
    let mut client = Client::connect(line.trim().trim_start_matches("listening on "))?;
    let mut lost = 0;
    for (c, &n) in acked.iter().enumerate() {
        for i in 0..n {
            if client.get(format!("c{c}-{i}").as_bytes())?.is_none() {
                lost += 1;
            }
        }
    }
    child.kill()?;
    child.wait()?;
    println!("{} writes acknowledged by 64 clients, {lost} lost after kill -9", acked.iter().sum::<u32>());
    Ok(())
}
// ANCHOR_END: kill

fn main() -> std::io::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--kill") {
        return kill_check(&std::env::current_dir()?.join("target/ch21-kill"));
    }
    let arg = |name: &str| args.iter().position(|a| a == name).map(|i| args[i + 1].clone());
    let secs: f64 = arg("--secs").map_or(2.0, |s| s.parse().unwrap());
    let clients: Vec<usize> =
        arg("--clients").unwrap_or("1,4,16,64".into()).split(',').map(|s| s.parse().unwrap()).collect();
    let mode = arg("--mode").unwrap_or("all".into());
    let modes: Vec<&str> = if mode == "all" { vec!["per-write", "group", "no-sync"] } else { vec![mode.as_str()] };
    let dir = std::env::current_dir()?.join("target/ch21-load");

    println!("{:<10} {:>7} {:>12} {:>10} {:>10}", "mode", "clients", "writes/s", "p50 µs", "p99 µs");
    for mode in modes {
        for &n in &clients {
            let (mut child, addr) = server(mode, &dir)?;
            let (rate, p50, p99) = run(&addr, n, secs);
            println!("{mode:<10} {n:>7} {rate:>12.0} {p50:>10.0} {p99:>10.0}");
            child.kill()?;
            child.wait()?;
        }
    }
    Ok(())
}
