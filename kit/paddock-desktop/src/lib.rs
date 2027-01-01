//! What a desktop program made with `paddock-kit` needs around its content.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

// GPUI's macros write `::gpui::...`.
extern crate paddock_kit as gpui;

pub mod about;
mod above;
pub mod app;
pub mod beside;
pub mod board;
pub mod browser;
pub mod crash;
pub mod dialogs;
pub mod dock;
mod drag;
mod ending;
pub mod frame;
mod group;
pub mod health;
pub mod instance;
pub mod jobs;
pub mod keeping;
mod last_window;
pub mod layout;
pub mod logging;
pub mod login;
pub mod menus;
mod not_opened;
pub mod notices;
pub mod palette;
mod pick;
pub mod removal;
pub mod report;
pub mod safe_mode;
#[cfg(feature = "test-support")]
pub mod same_as_sample;
pub mod save;
pub mod screens;
pub mod settings;
pub mod sidebar;
pub mod state;
pub mod system;
#[cfg(feature = "test-support")]
pub mod test_support;
pub mod tray;
pub mod updates;
pub mod windows;
