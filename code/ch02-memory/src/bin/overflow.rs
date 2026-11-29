//! Recurse until the stack runs out.
#![allow(unconditional_recursion)] // on purpose

// ANCHOR: all
#[inline(never)]
fn recurse(depth: u64) -> u64 {
    let pad = [depth as u8; 1024]; // make each frame about 1 KiB
    if depth.is_multiple_of(1000) {
        eprintln!("depth {depth}");
    }
    recurse(depth + 1) + pad[(depth % 1024) as usize] as u64
}

fn main() {
    recurse(0);
}
// ANCHOR_END: all
