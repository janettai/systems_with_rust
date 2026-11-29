//! Undefined behaviour, one case per mode. Run each under Miri:
//!     cargo +nightly miri run -p ch09-unsafe --bin ub -- <mode>
#![allow(clippy::all, clippy::undocumented_unsafe_blocks, invalid_value)] // deliberately broken code

fn use_after_free() {
    // ANCHOR: uaf
    let mut v = vec![1, 2, 3, 4];
    let first: *const i32 = &v[0]; // a raw pointer: the borrow checker stops tracking it
    v.push(5); // capacity was 4: the buffer moves (chapter 2)
    let x = unsafe { *first }; // reads the old, freed buffer
    println!("{x}");
    // ANCHOR_END: uaf
}

fn aliasing() {
    // ANCHOR: alias
    let mut n = 0u32;
    let p: *mut u32 = &mut n;
    let a: &mut u32 = unsafe { &mut *p };
    let b: &mut u32 = unsafe { &mut *p }; // a second &mut to the same place
    *b += 1;
    *a += 1; // `a` was invalidated when `b` was created and used
    println!("{n}");
    // ANCHOR_END: alias
}

fn uninit() {
    // ANCHOR: uninit
    let x: u32 = unsafe { std::mem::MaybeUninit::uninit().assume_init() };
    if x > 10 { println!("big") } // branching on uninitialized memory
    // ANCHOR_END: uninit
}

fn invalid_value() {
    // ANCHOR: invalid
    let byte: u8 = 2;
    let b: bool = unsafe { std::mem::transmute(byte) }; // a bool must be 0 or 1
    println!("{b}");
    // ANCHOR_END: invalid
}

fn out_of_bounds() {
    // ANCHOR: oob
    let a = [1u8, 2, 3];
    let p = a.as_ptr();
    let x = unsafe { *p.add(3) }; // one past the end: valid to compute, not to read
    println!("{x}");
    // ANCHOR_END: oob
}

fn main() {
    match std::env::args().nth(1).as_deref() {
        Some("uaf") => use_after_free(),
        Some("alias") => aliasing(),
        Some("uninit") => uninit(),
        Some("invalid") => invalid_value(),
        Some("oob") => out_of_bounds(),
        _ => eprintln!("modes: uaf alias uninit invalid oob"),
    }
}
