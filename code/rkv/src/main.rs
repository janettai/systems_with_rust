//! `rkv` command-line interface.

use std::io::{self, IsTerminal, Write};
use std::path::Path;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rkv::client::Client;
use rkv::engine::Options;
use rkv::server::{self, AsyncConfig, Metrics};
use rkv::store::{Kind, Store};
use tracing::info;

const USAGE: &str = "\
usage:
  rkv serve   [--dir DIR] [--addr ADDR] [--engine bitcask|sorted] [--metrics-addr ADDR]
              [--max-connections N] [--idle-timeout SECS] [--shutdown-grace SECS]
              [--no-sync] [--no-group-commit] [--blocking]
  rkv get     KEY              [--addr ADDR]
  rkv set     KEY VALUE        [--addr ADDR]
  rkv del     KEY              [--addr ADDR]
  rkv scan    [START [END]]    [--addr ADDR] [--limit N]
  rkv compact [--dir DIR]      (offline: server must be stopped)
  rkv stats   [--dir DIR]      (offline)

Every flag can also be set with an environment variable: --idle-timeout 30 is
RKV_IDLE_TIMEOUT=30; flags win. Log verbosity: RUST_LOG=debug (default info).";

// ANCHOR: config
#[derive(Debug)]
struct Args {
    positional: Vec<String>,
    dir: String,
    addr: String,
    engine: Option<Kind>,
    metrics_addr: Option<String>,
    max_connections: usize,
    idle_timeout: u64,
    shutdown_grace: u64,
    limit: u32,
    blocking: bool,
    sync: bool,
    group_commit: bool,
}

/// Flags first, then `RKV_*` environment variables, then defaults. Every value is
/// validated here, at startup, so a typo fails loudly instead of at 3 a.m.
fn parse(argv: impl Iterator<Item = String>, env: impl Fn(&str) -> Option<String>) -> Result<Args, String> {
    let mut flags = std::collections::HashMap::new();
    let mut positional = vec![];
    let mut it = argv.peekable();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-h" | "--help" => return Err(String::new()),
            "--blocking" | "--no-sync" | "--no-group-commit" => drop(flags.insert(arg, String::new())),
            s if s.starts_with("--") => {
                let value = it.next().ok_or(format!("{s} needs a value"))?;
                flags.insert(arg, value);
            }
            _ => positional.push(arg),
        }
    }
    // --idle-timeout -> RKV_IDLE_TIMEOUT
    let get = |name: &str| {
        let var = format!("RKV_{}", name.trim_start_matches("--").replace('-', "_").to_uppercase());
        flags.get(name).cloned().or_else(|| env(&var))
    };
    let num = |name: &str, default: u64| -> Result<u64, String> {
        get(name).map_or(Ok(default), |v| v.parse().map_err(|e| format!("{name}: {e}")))
    };
    let known = [
        "--dir", "--addr", "--engine", "--metrics-addr", "--max-connections", "--idle-timeout",
        "--shutdown-grace", "--limit", "--blocking", "--no-sync", "--no-group-commit",
    ];
    if let Some(bad) = flags.keys().find(|f| !known.contains(&f.as_str())) {
        return Err(format!("unknown flag {bad}"));
    }
    let engine = match get("--engine") {
        None => None,
        Some(e) => Some(Kind::parse(&e).ok_or(format!("--engine: expected bitcask or sorted, got {e:?}"))?),
    };
    let max_connections = num("--max-connections", 1024)? as usize;
    if max_connections == 0 {
        return Err("--max-connections must be at least 1".into());
    }
    Ok(Args {
        positional,
        dir: get("--dir").unwrap_or("rkv-data".into()),
        addr: get("--addr").unwrap_or("127.0.0.1:7878".into()),
        engine,
        metrics_addr: get("--metrics-addr"),
        max_connections,
        idle_timeout: num("--idle-timeout", 60)?,
        shutdown_grace: num("--shutdown-grace", 5)?,
        limit: num("--limit", 1000)? as u32,
        blocking: get("--blocking").is_some(),
        sync: get("--no-sync").is_none(),
        group_commit: get("--no-group-commit").is_none(),
    })
}
// ANCHOR_END: config

fn main() -> ExitCode {
    let args = match parse(std::env::args().skip(1), |k| std::env::var(k).ok()) {
        Ok(a) => a,
        Err(msg) => {
            if !msg.is_empty() {
                eprintln!("error: {msg}");
            }
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    // ANCHOR: tracing_init
    // Human-readable logs on stderr; RUST_LOG picks the level (e.g. `rkv=debug`).
    // Colors only for a terminal: `docker logs` and journald get plain text.
    tracing_subscriber::fmt()
        .with_writer(io::stderr)
        .with_ansi(io::stderr().is_terminal())
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    // ANCHOR_END: tracing_init
    match run(args) {
        Ok(code) => code,
        Err(e) => {
            tracing::error!(error = %e, "fatal");
            ExitCode::FAILURE
        }
    }
}

fn run(args: Args) -> io::Result<ExitCode> {
    let pos: Vec<&str> = args.positional.iter().map(String::as_str).collect();
    let opts = Options { sync: args.sync, ..Options::default() };
    let dir = Path::new(&args.dir);
    match pos.as_slice() {
        ["serve"] => serve(&args, opts),
        ["get", key] => match Client::connect(&args.addr)?.get(key.as_bytes())? {
            Some(v) => {
                io::stdout().write_all(&v)?;
                println!();
                Ok(ExitCode::SUCCESS)
            }
            None => {
                eprintln!("(not found)");
                Ok(ExitCode::from(1))
            }
        },
        ["set", key, value] => {
            Client::connect(&args.addr)?.set(key.as_bytes(), value.as_bytes())?;
            Ok(ExitCode::SUCCESS)
        }
        ["del", key] => {
            let found = Client::connect(&args.addr)?.del(key.as_bytes())?;
            Ok(if found { ExitCode::SUCCESS } else { ExitCode::from(1) })
        }
        ["scan", rest @ ..] if rest.len() <= 2 => {
            let start = rest.first().copied().unwrap_or("");
            let end = rest.get(1).copied().unwrap_or("");
            let mut out = io::stdout().lock();
            for (k, v) in Client::connect(&args.addr)?.scan(start.as_bytes(), end.as_bytes(), args.limit)? {
                out.write_all(&k)?;
                out.write_all(b"\t")?;
                out.write_all(&v)?;
                out.write_all(b"\n")?;
            }
            Ok(ExitCode::SUCCESS)
        }
        ["compact"] => {
            let mut store = Store::open(dir, args.engine, opts)?;
            let before = store.describe();
            store.compact()?;
            println!("before: {before}\nafter:  {}", store.describe());
            Ok(ExitCode::SUCCESS)
        }
        ["stats"] => {
            println!("{}", Store::open(dir, args.engine, opts)?.describe());
            Ok(ExitCode::SUCCESS)
        }
        _ => {
            eprintln!("{USAGE}");
            Ok(ExitCode::from(2))
        }
    }
}

// ANCHOR: serve
fn serve(args: &Args, opts: Options) -> io::Result<ExitCode> {
    let mut store = Store::open(Path::new(&args.dir), args.engine, opts)?;
    store.set_group_commit(args.group_commit);
    info!(dir = %args.dir, store = %store.describe(), sync = args.sync,
          group_commit = store.group_commit(), "opened");
    let engine = Arc::new(Mutex::new(store));

    if args.blocking {
        let listener = std::net::TcpListener::bind(&args.addr)?;
        announce(listener.local_addr()?)?;
        server::serve_blocking(listener, engine)?;
        return Ok(ExitCode::SUCCESS);
    }

    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build()?;
    rt.block_on(async {
        let metrics = Arc::new(Metrics::default());
        if let Some(addr) = &args.metrics_addr {
            let listener = tokio::net::TcpListener::bind(addr).await?;
            info!(addr = %listener.local_addr()?, "metrics endpoint");
            tokio::spawn(server::serve_metrics(listener, engine.clone(), metrics.clone()));
        }
        let config = AsyncConfig {
            max_connections: args.max_connections,
            metrics,
            idle_timeout: Duration::from_secs(args.idle_timeout),
            shutdown_grace: Duration::from_secs(args.shutdown_grace),
        };
        let listener = tokio::net::TcpListener::bind(&args.addr).await?;
        announce(listener.local_addr()?)?;
        let metrics = server::serve_async(listener, engine, config, shutdown_signal()).await?;
        info!(?metrics, "shut down cleanly");
        Ok(ExitCode::SUCCESS)
    })
}
// ANCHOR_END: serve

/// Tests and scripts read this line to learn the bound port (useful with `--addr 127.0.0.1:0`).
fn announce(addr: std::net::SocketAddr) -> io::Result<()> {
    info!(%addr, "listening");
    let mut out = io::stdout().lock();
    writeln!(out, "listening on {addr}")?;
    out.flush()
}

async fn shutdown_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate()).expect("install SIGTERM handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {}
        _ = term.recv() => {}
    }
    info!("shutdown requested");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(argv: &[&str], env: &[(&str, &str)]) -> Result<Args, String> {
        let env: Vec<(String, String)> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        parse(argv.iter().map(|s| s.to_string()), move |k| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()))
    }

    #[test]
    fn flags_beat_environment_beats_defaults() {
        let a = args(&["serve", "--idle-timeout", "7"], &[("RKV_IDLE_TIMEOUT", "9"), ("RKV_ENGINE", "sorted")]).unwrap();
        assert_eq!(a.idle_timeout, 7);
        assert_eq!(a.engine, Some(Kind::Sorted));
        assert_eq!(a.shutdown_grace, 5);
        assert!(a.sync && a.group_commit);
    }

    #[test]
    fn bad_values_fail_at_startup() {
        assert!(args(&["serve", "--engine", "btree"], &[]).unwrap_err().contains("--engine"));
        assert!(args(&["serve", "--idle-timeout", "soon"], &[]).unwrap_err().contains("--idle-timeout"));
        assert!(args(&["serve", "--max-connections", "0"], &[]).is_err());
        assert!(args(&["serve", "--verbose", "1"], &[]).unwrap_err().contains("unknown flag"));
        assert!(args(&[], &[("RKV_MAX_CONNECTIONS", "lots")]).is_err());
    }
}
