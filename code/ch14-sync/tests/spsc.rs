//! Ordinary (non-loom) stress test.
#![cfg(not(loom))]
use ch14_sync::Spsc;
use std::sync::Arc;

#[test]
fn million_items_in_order() {
    let q = Arc::new(Spsc::<u64, 64>::new());
    let p = Arc::clone(&q);
    let producer = std::thread::spawn(move || {
        for i in 0..1_000_000 {
            while p.push(i).is_err() {
                std::hint::spin_loop();
            }
        }
    });
    let mut expect = 0;
    while expect < 1_000_000 {
        if let Some(v) = q.pop() {
            assert_eq!(v, expect);
            expect += 1;
        }
    }
    producer.join().unwrap();
}
