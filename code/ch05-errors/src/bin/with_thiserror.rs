//! The same library error type, with the boilerplate generated.
use std::path::PathBuf;

// ANCHOR: all
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("cannot read {}", path.display())]
    Io { path: PathBuf, #[source] source: std::io::Error },
    #[error("line {line}: expected `key = value`, got {text:?}")]
    Syntax { line: usize, text: String },
    #[error("required key `{0}` is missing")]
    Missing(&'static str),
}
// ANCHOR_END: all

fn main() {
    let e = ConfigError::Io {
        path: "/etc/rkv.conf".into(),
        source: std::io::Error::from(std::io::ErrorKind::NotFound),
    };
    println!("{e}");
    println!("source: {:?}", std::error::Error::source(&e).map(|s| s.to_string()));
    println!("{}", ConfigError::Missing("listen"));
    println!("{}", ConfigError::Syntax { line: 3, text: "oops".into() });
}
