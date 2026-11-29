//! A thread panics while holding a lock.
use std::sync::{Arc, Mutex};
use std::thread;

// ANCHOR: all
fn main() {
    let accounts = Arc::new(Mutex::new(vec![100i64, 100]));
    let a = Arc::clone(&accounts);
    let r = thread::spawn(move || {
        let mut v = a.lock().unwrap();
        v[0] -= 50; // half of a transfer...
        panic!("crashed mid-transfer"); // ...the other half never happens
    })
    .join();
    println!("worker panicked: {}", r.is_err());

    match accounts.lock() {
        Ok(v) => println!("lock ok: {v:?}"),
        Err(poisoned) => {
            println!("lock is poisoned: the data may be inconsistent");
            let v = poisoned.into_inner(); // you can still get at it, deliberately
            println!("contents: {v:?} (total {}, should be 200)", v.iter().sum::<i64>());
        }
    }
}
// ANCHOR_END: all
