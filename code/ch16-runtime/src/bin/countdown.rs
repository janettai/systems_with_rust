//! A future written by hand, so we can watch the executor poll it.
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

// ANCHOR: all
struct Countdown(u32);

impl Future for Countdown {
    type Output = &'static str;
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        println!("  poll: {} left", self.0);
        if self.0 == 0 {
            return Poll::Ready("liftoff");
        }
        self.0 -= 1;
        cx.waker().wake_by_ref(); // "poll me again": without this, nobody ever would
        Poll::Pending
    }
}

fn main() {
    let out = ch16_runtime::block_on(async {
        println!("before await");
        let r = Countdown(3).await;
        println!("after await: {r}");
        r
    });
    println!("block_on returned {out:?}; polls = {}", ch16_runtime::stats().1);
}
// ANCHOR_END: all
