//! Tests of windows in memory: nothing reaches the screen.

#[cfg(feature = "leak-detection")]
pub mod leaks;
pub mod news;
mod page;
pub mod pictures;
pub mod shown;

pub use image;

pub use page::{Page, only_looks};

use crate::number::Region;
use crate::theme::Look;
use crate::{App, TestAppContext};

/// Starts a program of its own in memory: the look, the region en-GB on every machine, then `start`. A second one in the same test shares nothing with the first.
pub fn start(cx: &TestAppContext, look: Look, start: impl FnOnce(&mut App)) -> TestAppContext {
    let cx = cx.new_app();
    // Else a wait that holds the program up is over after a random number of steps, and not when its time is.
    cx.executor().set_block_on_ticks(usize::MAX..=usize::MAX);
    cx.update(|cx| {
        prepare(look, cx);
        start(cx);
    });
    cx.run_until_parked();
    cx
}

#[expect(clippy::expect_used, reason = "a test ends at its first fault")]
fn prepare(look: Look, cx: &mut App) {
    crate::init(look, cx).expect("the kit starts");
    // The system's region would make a test differ from one machine to the next.
    cx.set_global(Region::british());
}

/// Work that comes to its end only when somebody waits for it: it takes many steps.
pub async fn many_steps() {
    let mut left = 500;
    std::future::poll_fn(move |cx| {
        if left == 0 {
            return std::task::Poll::Ready(());
        }
        left -= 1;
        cx.waker().wake_by_ref();
        std::task::Poll::Pending
    })
    .await;
}
