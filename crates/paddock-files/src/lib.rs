//! User files for the Paddock apps (plan X31): the one place that decides which paths the app may touch, shows the native
//! pickers, keeps the recent lists and hands files to the OS. Built from Debrief's `paths.rs`, `recent.rs` and `opener.rs`.
//!
//! ```text
//! use paddock_files::{Access, Files, GrantSource, PickRequest, recent};
//! use paddock_env::{AppDirs, AppId};
//!
//! let dirs = AppDirs::for_app(&AppId::new("spotter", "Spotter")?)?;
//! let files = Files::for_app(&dirs, &[recent::FILES, recent::PROJECTS]);
//! // Only a path the user chose is granted; a command then asks for it back:
//! files.grants().grant("main", std::path::Path::new("/Users/me/a.log"), Access::Read, GrantSource::CommandLine)?;
//! let granted = files.grants().check("main", "/Users/me/a.log", Access::Read, &["log"])?;
//! files.opened("files", &granted, None); // recorded only after a granted open
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```
//!
//! - [`PathGrants`]: the rule "open only paths the user chose" (security rule of the family). Grants come from the native
//!   dialogs, drag and drop, the command line and files the app produced; they are per window (a dialog or pop-out shares its
//!   host's), bounded, expire, and are checked canonically so `..` and links cannot reach another file. [`GrantedPath`] is
//!   the proof a command takes.
//! - [`path`]: the validators every path from a window goes through (`parse`, `canonical`, `output_file`, `child`,
//!   `confined`).
//! - [`PickRequest`] and the [`Picker`] port: bounded, validated dialog requests; the app gives the real one.
//! - [`Recents`]: recent lists recorded only after a granted open, kept in a versioned file, granted again on use.
//! - [`open`]: reveal in the file manager, open with the default program; command lines are pure functions per OS, nothing that
//!   runs on open is opened.
//! - [`browser`]: a web address in the person's browser, with an error when it did not open.
//! - [`Files`] joins them, and [`WindowGrants`] is what one window may read and write.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
// `CommandError` is the family's wire envelope (X28); it is returned only on the refusal path, never in a loop.
#![allow(clippy::result_large_err)]

pub mod browser;
mod files;
mod grants;
pub mod open;
pub mod path;
mod pick;
pub mod recent;
mod window;

pub use files::{AppFolder, Editor, Files};
pub use grants::{Access, GRANT_TTL, GrantSource, GrantedPath, MAX_GRANTS, PathGrants};
pub use paddock_commands::CommandError;
pub use pick::{
    MAX_EXTENSION_LEN, MAX_EXTENSIONS, MAX_FILTERS, MAX_TITLE, PickFilter, PickKind, PickRequest,
    Picker,
};
pub use recent::{ListSpec, RecentEntry, RecentList, RecentLists, Recents};
pub use window::WindowGrants;
