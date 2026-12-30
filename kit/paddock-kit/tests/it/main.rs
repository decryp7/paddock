//! The kit's tests, with windows in memory.
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "a test ends at its first fault")]

// In a test function of this package write the short name, not `gpui::test_support::start`: `#[gpui::test]` turns `gpui::` into
// `gpui_kit::` here, because the package depends on gpui-kit. Elsewhere it doesn't.
extern crate paddock_kit as gpui;

mod bans;
mod chart;
mod contrast;
mod folder;
mod glob;
mod page;
mod parts;
mod table;
mod theme;
