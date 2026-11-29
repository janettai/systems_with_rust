//! A large value: on the stack it crashes, on the heap it is fine.

// ANCHOR: all
const N: usize = 16 * 1024 * 1024; // 16 MiB

#[inline(never)]
fn on_stack() -> u64 {
    let big = [1u8; N]; // lives in this function's stack frame
    big.iter().map(|&b| b as u64).sum()
}

#[inline(never)]
fn on_heap() -> u64 {
    let big = vec![1u8; N]; // the Vec's 24 bytes are on the stack; the 16 MiB are not
    big.iter().map(|&b| b as u64).sum()
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("stack") => println!("sum {}", on_stack()),
        _ => println!("sum {}", on_heap()),
    }
}
// ANCHOR_END: all
