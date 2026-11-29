//! Watch a Vec's three fields as it grows.

// ANCHOR: all
fn main() {
    let mut v: Vec<u64> = Vec::new();
    let mut last_ptr = v.as_ptr();
    println!("len {:>3}  cap {:>3}  ptr {:p}", v.len(), v.capacity(), v.as_ptr());
    for i in 0..100 {
        v.push(i);
        if v.as_ptr() != last_ptr {
            println!("len {:>3}  cap {:>3}  ptr {:p}  <- new buffer", v.len(), v.capacity(), v.as_ptr());
            last_ptr = v.as_ptr();
        }
    }
    let w: Vec<u64> = Vec::with_capacity(100);
    println!("with_capacity(100): cap {}", w.capacity());
}
// ANCHOR_END: all
