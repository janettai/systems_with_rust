//! A future that returns Pending without arranging to be woken.
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

// ANCHOR: all
struct Forgetful { polled: bool }

impl Future for Forgetful {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
        if self.polled {
            return Poll::Ready(());
        }
        self.polled = true;
        Poll::Pending // BUG: we didn't store or call the waker, so nobody will poll us again
    }
}

fn main() {
    ch16_runtime::block_on(async {
        println!("awaiting a forgetful future...");
        Forgetful { polled: false }.await;
        println!("never printed");
    });
}
// ANCHOR_END: all
