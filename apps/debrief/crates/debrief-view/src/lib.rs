//! Debrief's window on the GPUI kit.

// GPUI's macros write `::gpui::...` and find only a crate of that name.
extern crate paddock_kit as gpui;

pub use paddock_desktop as desktop;
pub use paddock_kit as kit;

pub mod analysis;
pub mod commands;
pub mod history;
pub mod home;
pub mod list;
pub mod markers;
pub mod menus;
pub mod number;
pub mod order;
pub mod plan;
#[cfg(feature = "test-support")]
pub mod prepared_rows;
pub mod query;
pub mod timeline;
