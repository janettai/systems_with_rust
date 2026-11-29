//! Leaks are memory-safe. They are still bugs.
use std::cell::RefCell;
use std::fs::File;
use std::rc::Rc;
use ch03_ownership::open_fds;

struct Node {
    name: &'static str,
    next: RefCell<Option<Rc<Node>>>,
}
impl Drop for Node {
    fn drop(&mut self) {
        println!("  drop node {}", self.name);
    }
}

// ANCHOR: all
fn main() -> std::io::Result<()> {
    println!("open fds at start: {:?}", open_fds());

    let f = File::open("/etc/hosts")?;
    std::mem::forget(f); // never dropped: the descriptor stays open forever
    println!("after forget:      {:?}", open_fds());

    let s: &'static mut String = Box::leak(Box::new(String::from("immortal")));
    s.push('!');
    println!("leaked string:     {s}");

    // A reference-counting cycle: a -> b -> a. Neither count reaches zero.
    let a = Rc::new(Node { name: "a", next: RefCell::new(None) });
    let b = Rc::new(Node { name: "b", next: RefCell::new(Some(a.clone())) });
    *a.next.borrow_mut() = Some(b.clone());
    println!("cycle built; strong counts a={} b={}", Rc::strong_count(&a), Rc::strong_count(&b));
    Ok(())
} // a and b go out of scope, but no "drop node" is printed
// ANCHOR_END: all
