//! Parse headers into views of the input instead of copies.
use ch04_borrowing::{Counting, measure};

#[global_allocator]
static ALLOC: Counting = Counting;

// ANCHOR: parse
/// Each `&str` in the result points into `input`; nothing is copied.
fn parse_headers(input: &str) -> Vec<(&str, &str)> {
    input
        .lines()
        .filter_map(|line| line.split_once(':'))
        .map(|(k, v)| (k.trim(), v.trim()))
        .collect()
}

/// The same result, but every key and value is copied into a new String.
fn parse_headers_owned(input: &str) -> Vec<(String, String)> {
    input
        .lines()
        .filter_map(|line| line.split_once(':'))
        .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        .collect()
}
// ANCHOR_END: parse

// ANCHOR: main
fn main() {
    let mut input = String::new();
    for i in 0..1000 {
        input.push_str(&format!("x-header-{i}: value number {i}\n"));
    }

    let borrowed = measure("borrowed (&str views)", || parse_headers(&input));
    let owned = measure("owned (String copies)", || parse_headers_owned(&input));
    assert_eq!(borrowed.len(), owned.len());

    let (k, v) = borrowed[42];
    let offset = k.as_ptr() as usize - input.as_ptr() as usize;
    println!("borrowed[42] = ({k:?}, {v:?}), key starts {offset} bytes into input");
}
// ANCHOR_END: main
