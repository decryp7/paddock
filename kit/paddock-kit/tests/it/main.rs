//! The kit's tests, with windows in memory.
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "a test ends at its first fault")]

// In a test function of this package write the short name, not `gpui::test_support::start`: `#[gpui::test]` turns `gpui::` into
// `gpui_kit::` here, because the package depends on gpui-kit. Elsewhere it doesn't.
extern crate paddock_kit as gpui;

mod bans;
mod chart;
mod clicks;
mod contrast;
mod editor;
mod focus;
mod folder;
mod glob;
mod menu;
mod page;
mod parts;
mod press;
mod select;
mod settling;
mod table;
mod theme;
mod when;

use gpui::{AppContext, Context, Render, TestAppContext, WindowHandle, WindowOptions};

/// Opens a window with this view.
#[expect(clippy::disallowed_methods, reason = "a window in memory, below the crate that opens windows")]
fn open<V: Render>(cx: &TestAppContext, view: impl FnOnce(&mut Context<V>) -> V + 'static) -> WindowHandle<V> {
    cx.update(|cx| cx.open_window(WindowOptions::default(), |_, cx| cx.new(view)).detach());
    cx.run_until_parked();
    cx.windows()[0].downcast().unwrap()
}
