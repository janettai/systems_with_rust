//! `cargo bench -p ch21-perf`: the protocol codec and two CRC-32 implementations.
use divan::{Bencher, black_box};
use rkv::protocol::Request;

// ANCHOR: alloc_profiler
// Count allocations per iteration, alongside time.
#[global_allocator]
static ALLOC: divan::AllocProfiler = divan::AllocProfiler::system();
// ANCHOR_END: alloc_profiler

fn main() {
    divan::main();
}

// ANCHOR: benches
#[divan::bench(args = [16, 1024, 65536])]
fn decode_set(bencher: Bencher, value_len: usize) {
    let mut body = Vec::new();
    Request::Set { key: b"user:00001234".to_vec(), value: vec![7; value_len] }.encode(&mut body);
    bencher.bench(|| Request::decode(black_box(&body)).unwrap());
}

#[divan::bench(args = [16, 1024, 65536])]
fn crc32_bitwise(bencher: Bencher, len: usize) {
    let data = vec![7u8; len];
    bencher.bench(|| bitwise(black_box(&data)));
}

#[divan::bench(args = [16, 1024, 65536])]
fn crc32_fast(bencher: Bencher, len: usize) {
    let data = vec![7u8; len];
    bencher.bench(|| crc32fast::hash(black_box(&data)));
}
// ANCHOR_END: benches

/// Chapter 20's simulator CRC: one bit at a time.
fn bitwise(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}
