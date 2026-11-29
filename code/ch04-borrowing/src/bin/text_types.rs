//! str, [u8], OsStr, Path: four views of bytes with different promises.
#![allow(invalid_from_utf8)] // the invalid literal is the point
use std::borrow::Cow;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

// ANCHOR: all
fn main() {
    let good: &[u8] = b"caf\xc3\xa9"; // "café" in UTF-8
    let bad: &[u8] = b"caf\xe9"; // "café" in Latin-1: not UTF-8

    println!("{:?}", std::str::from_utf8(good)); // Ok: a &str view, no copy
    println!("{:?}", std::str::from_utf8(bad).map_err(|e| e.to_string()));

    for bytes in [good, bad] {
        match String::from_utf8_lossy(bytes) {
            Cow::Borrowed(s) => println!("lossy: borrowed {s:?}"),
            Cow::Owned(s) => println!("lossy: owned    {s:?} (had to copy and repair)"),
        }
    }

    // File names are bytes, not text. Path wraps OsStr wraps bytes:
    let name = Path::new(OsStr::from_bytes(bad));
    println!("path display: {}", name.display());
    println!("to_str:       {:?}", name.to_str());
    println!("as bytes:     {:?}", name.as_os_str().as_bytes());
}
// ANCHOR_END: all
