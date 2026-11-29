//! Sizes and alignments: what does each type occupy?
use std::fmt::Debug;
use std::mem::{align_of, size_of};

// ANCHOR: structs
#[allow(dead_code)]
#[repr(C)]
struct InC {
    a: u8,
    b: u32,
    c: u16,
}

#[allow(dead_code)]
struct InRust {
    a: u8,
    b: u32,
    c: u16,
}
// ANCHOR_END: structs

macro_rules! show {
    ($($t:ty),* $(,)?) => {
        $( println!("{:<22} size {:>2}  align {}", stringify!($t), size_of::<$t>(), align_of::<$t>()); )*
    };
}

// ANCHOR: main
fn main() {
    show!(u8, u16, u32, u64, u128, usize, char, bool, ());
    println!();
    show!(InC, InRust);
    println!();
    show!(&u8, Box<u64>, Option<Box<u64>>, Option<u32>, Option<&u8>);
    println!();
    show!(&str, &[u8], String, Vec<u8>, Box<[u8]>, Box<dyn Debug>);

    let r = InRust { a: 1, b: 2, c: 3 };
    let base = &r as *const InRust as usize;
    println!("\nInRust field offsets: b={} c={} a={}",
        &r.b as *const u32 as usize - base,
        &r.c as *const u16 as usize - base,
        &r.a as *const u8 as usize - base);
}
// ANCHOR_END: main
