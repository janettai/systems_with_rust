//! Where does each kind of value live? Print addresses and see.

// ANCHOR: all
static COUNTER: u64 = 42;

#[inline(never)]
fn deeper(depth: u32) {
    let local = depth;
    println!("  local in frame {depth}: {:p}", &local);
    if depth < 3 {
        deeper(depth + 1);
    }
}

fn main() {
    let on_stack = 7u64;
    let on_heap = Box::new(7u64);
    let literal: &str = "hello";

    println!("code    fn main         {:p}", main as fn());
    println!("rodata  \"hello\"         {:p}", literal.as_ptr());
    println!("static  COUNTER         {:p}", &COUNTER);
    println!("heap    Box<u64>        {:p}", on_heap);
    println!("stack   on_stack        {:p}", &on_stack);
    deeper(1);

    if std::env::args().any(|a| a == "--pause") {
        eprintln!("pid {}: sleeping so you can inspect me", std::process::id());
        std::thread::sleep(std::time::Duration::from_secs(60));
    }
}
// ANCHOR_END: all
