//! The safe wrappers in use: no `unsafe` in this file.
use ch10_ffi::{for_each, for_each_catching, greet, mean};
use std::ops::ControlFlow;

// ANCHOR: all
fn main() {
    println!("mean = {:?}", mean(&[2.0, 4.0, 9.0]));
    println!("mean of nothing = {:?}", mean(&[]));
    println!("{}", greet("systems programmer").unwrap());
    println!("{:?}", greet("evil\0name"));

    let mut total = 0;
    let visited = for_each(|key, value| {
        println!("  {key} = {value}");
        total += value;
        if total > 9 { ControlFlow::Break(()) } else { ControlFlow::Continue(()) }
    });
    println!("visited {visited}, total {total}");

    match std::env::args().nth(1).as_deref() {
        Some("panic") => {
            for_each(|key, _| panic!("callback failed on {key}"));
        }
        Some("catch") => {
            let r = std::panic::catch_unwind(|| for_each_catching(|key, _| panic!("callback failed on {key}")));
            println!("caught on the Rust side: {}", r.is_err());
        }
        _ => {}
    }
}
// ANCHOR_END: all
