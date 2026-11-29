//! Many readers or one writer.

// ANCHOR: all
fn main() {
    let mut buf = *b"hello world!";

    // Any number of shared borrows at once:
    let whole: &[u8] = &buf;
    let first_word: &[u8] = &buf[..5];
    println!("{} / {}", whole.len(), String::from_utf8_lossy(first_word));

    // One mutable borrow, and nothing else while it lives:
    let tail: &mut [u8] = &mut buf[6..];
    tail.make_ascii_uppercase();
    println!("{}", String::from_utf8_lossy(&buf));

    // Two *disjoint* mutable views of one buffer:
    let (left, right) = buf.split_at_mut(6);
    left[..5].copy_from_slice(&right[..5]);
    println!("{}", String::from_utf8_lossy(&buf));
}
// ANCHOR_END: all
