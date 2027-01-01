//! The part of Pitwall's app that is not its window (ADR 0012, ADR 0029): what the tray, its popup, the chat, the long operations and the
//! end of the app do over the Pitwall server. It holds no model or request state of its own: everything comes from the server through
//! [`server_client::ServerClient`] (the management API on 127.0.0.1) and its live feed. The server runs as an OS service (see
//! [`service_install`]) and goes on without the app.
//!
//! There is no program: the web window is gone (roadmap 1706), and Pitwall's GPUI version starts from [`start::App`].
#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used))]

pub mod app_commands;
pub mod app_state;
pub mod chat_host;
pub mod chat_provider;
pub mod chat_switch;
pub mod commands;
pub mod credentials;
pub mod feed;
pub mod jobs;
pub mod live;
pub mod old_app_folders;
pub mod popup;
pub mod quit;
pub mod repair_schedule;
pub mod report;
pub mod server_client;
pub mod service_install;
pub mod service_manager;
pub mod speech;
pub mod start;
pub mod start_at_login;
pub mod tray;
pub mod tray_model;
pub mod update_hooks;
pub mod updater;

use std::sync::{Arc, Mutex};

/// The app's id (its folders and its log target).
pub const APP_ID: &str = "pitwall";
/// The product name (the windows, the menus, the credential store).
pub const APP_NAME: &str = "Pitwall";
/// The app's version: the workspace's.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Where the releases are (About's "Release notes", Updates' "Open the releases page").
pub const RELEASES_PAGE: &str = "https://dev.decryptology.net/decryp7/paddock/releases?q=pitwall-v";
/// The feed the updater reads (the moving `pitwall-latest` release of the Paddock repository).
pub const UPDATE_FEED: &str = "https://dev.decryptology.net/decryp7/paddock/releases/download/pitwall-latest/latest.json";
/// How long a quit may take before a watchdog ends the process: the server's own bound for stopping serving (`stop_serving` times out at
/// 30 s in `commands::timeout_for`) plus time to close the windows.
pub const EXIT_STALL_LIMIT: std::time::Duration = std::time::Duration::from_secs(40);

/// The tray's facts, shared by the live feed (which writes them) and the tray's model (which reads them).
pub type SharedModel = Arc<Mutex<tray_model::TrayModel>>;
