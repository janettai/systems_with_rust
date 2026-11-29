//! A library error type by hand, and an application that adds context.
use std::fmt;
use std::path::{Path, PathBuf};

// ANCHOR: lib
/// Errors from loading a `key = value` config file.
#[derive(Debug)]
pub enum ConfigError {
    Io { path: PathBuf, source: std::io::Error },
    Syntax { line: usize, text: String },
    Missing(&'static str),
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ConfigError::Io { path, .. } => write!(f, "cannot read {}", path.display()),
            ConfigError::Syntax { line, text } => write!(f, "line {line}: expected `key = value`, got {text:?}"),
            ConfigError::Missing(key) => write!(f, "required key `{key}` is missing"),
        }
    }
}

impl std::error::Error for ConfigError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            ConfigError::Io { source, .. } => Some(source), // the underlying OS error
            _ => None,
        }
    }
}

pub struct Config {
    pub listen: String,
    pub data_dir: String,
}

pub fn load(path: &Path) -> Result<Config, ConfigError> {
    let text = std::fs::read_to_string(path)
        .map_err(|source| ConfigError::Io { path: path.to_owned(), source })?;
    let (mut listen, mut data_dir) = (None, None);
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (k, v) = line
            .split_once('=')
            .ok_or_else(|| ConfigError::Syntax { line: i + 1, text: line.to_owned() })?;
        match k.trim() {
            "listen" => listen = Some(v.trim().to_owned()),
            "data_dir" => data_dir = Some(v.trim().to_owned()),
            _ => {} // unknown keys are ignored
        }
    }
    Ok(Config {
        listen: listen.ok_or(ConfigError::Missing("listen"))?,
        data_dir: data_dir.ok_or(ConfigError::Missing("data_dir"))?,
    })
}
// ANCHOR_END: lib

// ANCHOR: app
use anyhow::Context;

fn run() -> anyhow::Result<()> {
    let path = std::env::args().nth(1).context("usage: config_errors PATH")?;
    let cfg = load(Path::new(&path)).with_context(|| format!("loading rkv config from {path}"))?;
    println!("listen on {}, data in {}", cfg.listen, cfg.data_dir);
    Ok(())
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            for cause in e.chain().skip(1) {
                eprintln!("  caused by: {cause}");
            }
            std::process::ExitCode::FAILURE
        }
    }
}
// ANCHOR_END: app
