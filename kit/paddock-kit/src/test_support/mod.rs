//! Tests of windows in memory: nothing reaches the screen.

#[cfg(feature = "leak-detection")]
pub mod leaks;
mod page;
pub mod pictures;

pub use image;

pub use page::Page;

use crate::number::Region;
use crate::theme::Look;
use crate::{App, TestAppContext};

/// Starts a program of its own in memory: the look, the region en-GB on every machine, then `start`. A second one in the same test shares nothing with the first.
pub fn start(cx: &TestAppContext, look: Look, start: impl FnOnce(&mut App)) -> TestAppContext {
    let cx = cx.new_app();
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
