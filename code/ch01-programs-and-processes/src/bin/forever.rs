//! Print numbered lines until something stops us.
#![allow(clippy::for_unbounded_range)] // the loop ends when the write fails

// ANCHOR: all
fn main() {
    for i in 0u64.. {
        println!("line {i}");
    }
}
// ANCHOR_END: all
