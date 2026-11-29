//! An async fn compiles to a state machine. How big is it?
use std::mem::size_of_val;

async fn tick() {}

// ANCHOR: all
async fn small() -> u32 {
    let x = 1u32;
    tick().await;
    x + 1
}

async fn holds_buffer() -> usize {
    let buf = [0u8; 1024]; // lives across the await, so it lives inside the future
    tick().await;
    buf.len()
}

async fn buffer_not_held() -> usize {
    let n = { let buf = [0u8; 1024]; buf.len() }; // dropped before the await
    tick().await;
    n
}

async fn sequential() {
    holds_buffer().await; // one at a time: the states overlap in memory
    holds_buffer().await;
}

fn main() {
    println!("small            {:>5} bytes", size_of_val(&small()));
    println!("holds_buffer     {:>5} bytes", size_of_val(&holds_buffer()));
    println!("buffer_not_held  {:>5} bytes", size_of_val(&buffer_not_held()));
    println!("sequential       {:>5} bytes", size_of_val(&sequential()));
    println!("a thread's stack {:>5} bytes (2 MiB reserved, chapter 11)", 2 * 1024 * 1024);
}
// ANCHOR_END: all
