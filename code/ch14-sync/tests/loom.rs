//! Run with: RUSTFLAGS="--cfg loom" cargo test --release -p ch14-sync --test loom
#![cfg(loom)]

use ch14_sync::Spsc;
use loom::sync::Arc;
use loom::thread;

// ANCHOR: loom
fn transfer(make: fn() -> Spsc<String, 2>) {
    loom::model(move || {
        let q = Arc::new(make());
        let producer = {
            let q = Arc::clone(&q);
            thread::spawn(move || {
                for i in 0..3 {
                    let mut item = format!("item {i}");
                    while let Err(back) = q.push(item) {
                        item = back;
                        thread::yield_now(); // full: let the consumer run
                    }
                }
            })
        };
        let mut got = Vec::new();
        while got.len() < 3 {
            match q.pop() {
                Some(v) => got.push(v),
                None => thread::yield_now(),
            }
        }
        producer.join().unwrap();
        assert_eq!(got, ["item 0", "item 1", "item 2"]);
    });
}

#[test]
fn release_acquire_is_correct() {
    transfer(Spsc::new);
}

#[test]
#[should_panic]
fn relaxed_is_caught() {
    transfer(Spsc::new_buggy);
}
// ANCHOR_END: loom
