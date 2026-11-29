//! Input from the network is input from an adversary.
use ch04_borrowing::{Counting, measure};
use rkv::protocol::{Response, parse_frame};

#[global_allocator]
static ALLOC: Counting = Counting;

// ANCHOR: naive
type Entries = Vec<(Vec<u8>, Vec<u8>)>;

/// A decoder that trusts the count field.
fn decode_entries_naive(body: &[u8]) -> Result<Entries, &'static str> {
    let count = u32::from_be_bytes(body[1..5].try_into().unwrap()) as usize;
    let entries: Entries = Vec::with_capacity(count); // allocate for `count` entries up front
    // ... parsing would start here, and fail at once: the body is only 5 bytes ...
    if body.len() < 5 + count * 8 { Err("truncated") } else { Ok(entries) }
}
// ANCHOR_END: naive

// ANCHOR: main
fn main() {
    // 1. A frame header claiming a 4 GiB body.
    println!("parse_frame(ff ff ff ff ...) = {:?}", parse_frame(&[0xff, 0xff, 0xff, 0xff, 1, 2, 3]));

    // 2. An ENTRIES response claiming 100 million entries, followed by nothing.
    let mut evil = vec![3u8]; // tag 3 = ENTRIES
    evil.extend_from_slice(&100_000_000u32.to_be_bytes());
    let r = measure("rkv's Response::decode", || Response::decode(&evil));
    println!("  -> {r:?}");

    if std::env::args().nth(1).as_deref() == Some("naive") {
        let r = measure("naive decoder", || decode_entries_naive(&evil));
        println!("  -> {r:?}");
        evil[1..5].copy_from_slice(&u32::MAX.to_be_bytes()); // now claim 4 billion entries
        let r = measure("naive decoder, u32::MAX", || decode_entries_naive(&evil));
        println!("  -> {r:?}");
    }
}
// ANCHOR_END: main
