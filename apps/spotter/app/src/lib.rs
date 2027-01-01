//! The part of Spotter's app that is not its window (ADR 0003): it opens the engine and keeps it running, and decides what the tray, its
//! menu, the notifications and the long operations do. The engine owns the state of the watches; nothing here holds a copy of it.
//!
//! There is no program: the web window is gone (roadmap 1706), and Spotter's GPUI version starts from [`lifecycle::start`].
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod applog;
pub mod commands;
pub mod credentials;
pub mod dto;
pub mod jobs;
pub mod lifecycle;
pub mod notifier;
pub mod old_app_folders;
pub mod state;
pub mod toast;
pub mod tray;
pub mod updater;
