//! The part of Pitcrew's app that is not its window (ADR 0001): it follows the Pitcrew service and decides what the tray, its menu and the
//! notifications show and do. It holds no runner state of its own: everything comes from the service through
//! [`service_client::ServiceClient`], pushed by [`events`].
//!
//! There is no program: the web window is gone (roadmap 1706). Pitcrew's GPUI version starts on macOS with
//! `service_install::repair_in_background` and then, on every system, with [`events::start`].
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod app_state;
pub mod applog;
pub mod channels;
pub mod commands;
pub mod credentials;
pub mod diagnostics;
pub mod dto;
pub mod events;
pub mod gitea;
pub mod handoff;
pub mod old_app_folders;
pub mod ops;
pub mod service_client;
pub mod service_install;
pub mod service_repair;
#[cfg(test)]
mod test_data;
pub mod tray;
pub mod updater;
