//! Paddock's look and parts for programs made with GPUI.
//!
//! This crate gives out all of GPUI and GPUI Kit at its root, and nobody else names them. A program writes
//! `extern crate paddock_kit as gpui;`, because GPUI's macros write `::gpui::...` and find only a crate of that name.

pub use gpui_kit::*;

#[cfg(feature = "test-support")]
pub mod test_support;
pub mod theme;

/// Prepares GPUI Kit and the look. Call it once, before the first window.
pub fn init(look: theme::Look, cx: &mut App) {
    gpui_kit::init(cx);
    theme::apply(look, cx);
}
