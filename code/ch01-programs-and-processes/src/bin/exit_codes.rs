//! `main` can report success or failure to the parent in three ways.
use std::process::ExitCode;

// ANCHOR: all
struct ConfigError(String);

fn load(path: &str) -> Result<String, ConfigError> {
    std::fs::read_to_string(path).map_err(|e| ConfigError(format!("{path}: {e}")))
}

fn main() -> ExitCode {
    let Some(path) = std::env::args().nth(1) else {
        eprintln!("usage: exit_codes PATH");
        return ExitCode::from(2); // convention: 2 = usage error
    };
    match load(&path) {
        Ok(text) => {
            println!("{} bytes", text.len());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {}", e.0);
            ExitCode::FAILURE
        }
    }
}
// ANCHOR_END: all
