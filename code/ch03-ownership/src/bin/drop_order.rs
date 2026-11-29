//! In which order are things dropped?
#![allow(clippy::useless_vec)] // we want a Vec's drop order specifically

struct Noisy(&'static str);
impl Drop for Noisy {
    fn drop(&mut self) {
        println!("  drop {}", self.0);
    }
}

// ANCHOR: all
struct Conn {
    _socket: Noisy,
    _buffer: Noisy,
}

fn make(name: &'static str) -> Noisy {
    Noisy(name)
}

fn main() {
    println!("locals:");
    {
        let _first = Noisy("first");
        let _second = Noisy("second");
        let _conn = Conn { _socket: Noisy("conn.socket"), _buffer: Noisy("conn.buffer") };
    }

    println!("vec elements:");
    {
        let _v = vec![Noisy("v[0]"), Noisy("v[1]"), Noisy("v[2]")];
    }

    println!("shadowing does not drop:");
    {
        let x = Noisy("x #1");
        let _ = &x;
        let x = Noisy("x #2"); // a new variable; the first `x` is hidden, not dropped
        let _ = &x;
        println!("  (end of block)");
    }

    println!("temporaries and `_`:");
    {
        make("temporary"); // never bound: dropped at the end of the statement
        let _ = make("let _"); // `_` doesn't bind either: dropped immediately
        let _kept = make("_kept"); // a named binding lives to the end of scope
        println!("  (end of block)");
    }
}
// ANCHOR_END: all
