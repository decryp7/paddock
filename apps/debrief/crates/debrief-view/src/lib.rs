//! Debrief's window on the GPUI kit.

// GPUI's macros write `::gpui::...` and find only a crate of that name.
extern crate paddock_kit as gpui;

pub use paddock_desktop as desktop;
pub use paddock_kit as kit;

pub mod timeline;
