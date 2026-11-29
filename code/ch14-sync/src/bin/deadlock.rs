//! Two locks, two threads, opposite order.
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

// ANCHOR: all
fn transfer(from: &Mutex<i64>, to: &Mutex<i64>, amount: i64) {
    let mut a = from.lock().unwrap();
    thread::sleep(Duration::from_millis(10)); // widen the window, as real work would
    let mut b = to.lock().unwrap();
    *a -= amount;
    *b += amount;
}

fn run(ordered: bool) {
    let alice = Arc::new(Mutex::new(100));
    let bob = Arc::new(Mutex::new(100));
    let (done_tx, done_rx) = mpsc::channel();
    for (i, (from, to)) in [(alice.clone(), bob.clone()), (bob.clone(), alice.clone())].into_iter().enumerate() {
        let done_tx = done_tx.clone();
        thread::spawn(move || {
            if ordered {
                // Always lock in one global order (here: by address), whatever the direction.
                let (first, second) = if Arc::as_ptr(&from) < Arc::as_ptr(&to) { (&from, &to) } else { (&to, &from) };
                let mut x = first.lock().unwrap();
                thread::sleep(Duration::from_millis(10));
                let mut y = second.lock().unwrap();
                let (f, t) = if Arc::ptr_eq(first, &from) { (&mut *x, &mut *y) } else { (&mut *y, &mut *x) };
                *f -= 10;
                *t += 10;
            } else {
                transfer(&from, &to, 10);
            }
            done_tx.send(i).unwrap();
        });
    }
    drop(done_tx);
    let finished = (0..2).filter(|_| done_rx.recv_timeout(Duration::from_secs(1)).is_ok()).count();
    if finished == 2 {
        println!("ordered={ordered}: both transfers done, total = {}", *alice.lock().unwrap() + *bob.lock().unwrap());
    } else {
        println!("ordered={ordered}: {finished} of 2 transfers finished after 1 s: DEADLOCK");
    }
}

fn main() {
    run(false);
    run(true);
}
// ANCHOR_END: all
