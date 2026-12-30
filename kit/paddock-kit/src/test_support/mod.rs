//! Tests of windows in memory: nothing reaches the screen.

mod page;

pub use page::Page;

use crate::theme::Look;
use crate::{App, TestAppContext};

/// Starts a program of its own in memory: the look, then `start`. A second one in the same test shares nothing with the first.
pub fn start(cx: &TestAppContext, look: Look, start: impl FnOnce(&mut App)) -> TestAppContext {
    let cx = cx.new_app();
    cx.update(|cx| {
        crate::init(look, cx);
        start(cx);
    });
    cx.run_until_parked();
    cx
}
