//! A String owns a heap buffer; a &str borrows part of one.

// ANCHOR: all
fn main() {
    let owned = String::from("hello world");
    let world: &str = &owned[6..];

    println!("owned: ptr {:p} len {} cap {}", owned.as_ptr(), owned.len(), owned.capacity());
    println!("world: ptr {:p} len {}", world.as_ptr(), world.len());
    println!("world starts {} bytes into owned's buffer",
        world.as_ptr() as usize - owned.as_ptr() as usize);
}
// ANCHOR_END: all
