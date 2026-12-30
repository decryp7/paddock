//! Windows for the Paddock apps: top-level windows in the shell's label scheme, remembered bounds on the right monitor,
//! single instance and deep links, the bounded quit, native feel, the tray icon and the tray popover window.
//!
//! ADR 0006, ADR 0012 §3; plan S12. Taken from Debrief's `window_manager.rs`, `windows.rs`, `instance.rs`,
//! `lifecycle.rs` (the exit watchdog), `native_feel.rs` and `tray.rs`, Pitwall's `window.rs` and `tray.rs`, and Dyno's
//! `popover.rs`, without any app's names, settings or menu items.
//!
//! - [`close`]: what closing a window and an exit request do (quit, keep running in the tray, ask), as pure decisions.
//! - [`launch`]: the command line (flags, paths, deep links of the app's schemes), single instance, and the plan for
//!   files and links from outside.
//! - [`bounds`]: remembered bounds, restored on the monitor they overlap most, scaled and kept inside its work area.
//! - [`places`]: the file that keeps them, what a window's place is now, and where a new window goes.
//! - [`exit`]: bounded teardown steps and the exit watchdog: a stuck shutdown never hangs Quit.
//! - [`feel`]: the webview settings of an app window (no page zoom, no browser keys in release builds).
//! - [`tray`]: the tray menu model and what a click does; [`popover`]: the tray popover's geometry, labels and
//!   material.
//! - [`wire`]: a window as the app lists it, and why a window request failed.
//!
//! Labels are the shell's (`paddock_commands::labels`): `main` and `w-<n>` are top-level windows, `d-`/`p-` labels
//! belong to a host window, and `tray`/`tray-<item>` are tray popovers (window class `Tray`, which calls only the
//! commands that name `TRAY`). The app applies the decisions to its windows.
//!
//! ```text
//! use paddock_window::close::{decide_close, CloseDecision, OnClose};
//! use paddock_window::launch::{parse_args, plan, OpenFilesIn, OpenPlan, OpenRequest, Target};
//!
//! // Closing the last window of a tray app keeps it running there; without a tray it quits.
//! assert_eq!(decide_close(OnClose::Tray, 0, true, false), CloseDecision::Background);
//! assert_eq!(decide_close(OnClose::Tray, 0, false, false), CloseDecision::Quit);
//!
//! // A second launch with a deep link: the link goes to the window in front.
//! let args = parse_args(["pitwall://models".to_string()], None, &["pitwall"]);
//! let request = OpenRequest { paths: vec![], links: args.links };
//! let target = Some(Target { label: "main".into(), pristine: false });
//! assert!(matches!(plan(request, false, OpenFilesIn::Ask, target, false), OpenPlan::OpenIn(l, _) if l == "main"));
//! ```

#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod bounds;
pub mod close;
pub mod exit;
pub mod feel;
pub mod launch;
pub mod places;
pub mod popover;
pub mod tray;
pub mod wire;

pub use close::{Background, CloseChoice, CloseDecision, OnClose, OpenChoice};
pub use feel::WebviewFeel;
pub use launch::{DeepLink, LaunchArgs, OpenFilesIn, OpenRequest};
pub use places::{Places, Sizes};
pub use wire::{OpenAsk, WindowError, WindowErrorCode, WindowInfo};
