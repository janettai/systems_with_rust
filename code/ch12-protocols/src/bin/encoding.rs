//! Byte order and variable-length integers.

// ANCHOR: endian
fn endianness() {
    let x: u32 = 0x0102_0304;
    println!("u32 0x01020304:");
    println!("  to_be_bytes  {:02x?}  (big-endian: most significant byte first; 'network order')", x.to_be_bytes());
    println!("  to_le_bytes  {:02x?}  (little-endian: least significant first)", x.to_le_bytes());
    println!("  in memory    {:02x?}  (this CPU's native order)", x.to_ne_bytes());
    let wrong = u32::from_le_bytes(x.to_be_bytes());
    println!("  written BE, read LE: 0x{wrong:08x} = {wrong}");
}
// ANCHOR_END: endian

// ANCHOR: varint
/// LEB128: 7 bits per byte, high bit set on every byte except the last.
fn varint_encode(mut v: u64, out: &mut Vec<u8>) {
    loop {
        let byte = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

fn varint_decode(buf: &[u8]) -> Option<(u64, usize)> {
    let mut v = 0u64;
    for (i, &b) in buf.iter().enumerate().take(10) {
        v |= ((b & 0x7f) as u64) << (7 * i);
        if b & 0x80 == 0 {
            return Some((v, i + 1));
        }
    }
    None // truncated, or longer than any u64
}
// ANCHOR_END: varint

fn main() {
    endianness();
    println!("\nLEB128 varints:");
    for v in [0u64, 1, 127, 128, 300, 16_383, 16_384, 1 << 32, u64::MAX] {
        let mut out = Vec::new();
        varint_encode(v, &mut out);
        assert_eq!(varint_decode(&out), Some((v, out.len())));
        println!("  {v:>20} -> {:>2} bytes {:02x?}", out.len(), out);
    }
}
