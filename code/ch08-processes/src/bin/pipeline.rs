//! A tiny shell: run "a args | b args | c args".
use std::process::{Child, Command, Stdio};

// ANCHOR: all
fn run_pipeline(line: &str) -> std::io::Result<Vec<(String, std::process::ExitStatus)>> {
    let stages: Vec<Vec<&str>> = line.split('|').map(|s| s.split_whitespace().collect()).collect();
    let mut children: Vec<(String, Child)> = Vec::new();
    let mut prev_stdout = None;

    for (i, words) in stages.iter().enumerate() {
        let (prog, args) = words.split_first().expect("empty stage");
        let mut cmd = Command::new(prog);
        cmd.args(args);
        if let Some(out) = prev_stdout.take() {
            cmd.stdin(Stdio::from(out)); // read end of the previous pipe
        }
        if i + 1 < stages.len() {
            cmd.stdout(Stdio::piped()); // a new pipe; we keep its read end for the next stage
        }
        let mut child = cmd.spawn()?;
        prev_stdout = child.stdout.take(); // move the read end out of `child`
        children.push((prog.to_string(), child));
        // Our copies of both pipe ends are gone by now: the write end lives only in the
        // child, the read end only in `prev_stdout`. That's what lets EOF arrive.
    }
    children.into_iter().map(|(name, mut c)| Ok((name, c.wait()?))).collect()
}

fn main() -> std::io::Result<()> {
    let line = std::env::args().nth(1).unwrap_or("ls /usr/bin | grep ^z | wc -l".into());
    for (name, status) in run_pipeline(&line)? {
        eprintln!("[{name}: {status}]");
    }
    Ok(())
}
// ANCHOR_END: all
