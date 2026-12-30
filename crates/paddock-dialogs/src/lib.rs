//! Dialogs as OS windows for the Paddock apps: the dialog contract schema and `allows(dialog, command)`, pure placement on the parent's monitor, window creation by kind, fit/grow and bounds.
//!
//! ADR 0009, ADR 0012 §3; plan S5. Taken from Debrief's `dialog_contracts.rs`, `dialog_placement.rs` and
//! `dialog_windows.rs` (Debrief ADRs 0050 and 0054), without Debrief's dialog ids, labels, events or error type.
//!
//! - [`table`]: the contracts as static tables ([`dialogs!`], ADR 0026 §3): every dialog declares a [`Shape`] (kind and
//!   modality as one typed value), a width step, instancing, required choice and the commands its window may call, named
//!   by the `dialog_callable` markers of the command tables, so a wrong command does not compile.
//! - [`contract`]: the run-time contracts built from the tables ([`Contracts::from_tables`]), the kind table
//!   ([`Kind::policy`]), and [`Grant`], the [`paddock_commands::DialogGrant`] the command guard asks for every call
//!   from a dialog window.
//! - [`placement`]: where a dialog opens, as pure geometry in physical px: on the parent's monitor (never the primary
//!   display as such), a remembered offset from the parent only when the whole dialog stays on that monitor's work
//!   area, shrunk to fit, mixed DPI and negative coordinates included.
//! - [`window`]: the wire types (`DialogRequest`, `DialogStart`, `Measure`, ...), request validation, geometry by kind,
//!   the window configuration (no title-bar buttons; owned or independent per OS; created unseen), the show mechanism
//!   per OS ([`show_mechanism`]) and the fit rules (`plan_fit`: the cap, the minimum content, a viewer only grows).
//! - [`registry`]: [`Dialogs`], the open dialog windows by label (`d-<host>-<n>`), with the close-request rules
//!   (forwarded as Close/Cancel, a required choice kept unless its page does not answer).
//!
//! ```text
//! use paddock_commands::DialogGrant;
//! use std::sync::Arc;
//!
//! mod app {
//!     paddock_commands::command_table! { pub static COMMANDS; Query [MAIN | DIALOG] => app::app_status, }
//! }
//! paddock_dialogs::dialogs! {
//!     static DIALOGS;
//!     "about" => Viewer { commands: &[app::dialog_callable::app_status] },
//! }
//! let dialogs = paddock_dialogs::Dialogs::from_tables(&[&DIALOGS]).unwrap();
//! let about = dialogs.contracts().get("about").unwrap();
//! let label = dialogs.reserve(paddock_dialogs::OpenDialog::new("main", "main", "about", about)).unwrap();
//! assert_eq!(label, "d-main-1");
//! let grant = dialogs.grant_of(&label).unwrap();
//! assert!(grant.allows("app_status") && grant.allows("dialog_close") && !grant.allows("app_quit"));
//! ```

#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod contract;
pub mod edge;
pub mod placement;
pub mod registry;
pub mod size;
pub mod table;
pub mod window;

pub use contract::{
    BASE_COMMANDS, Contract, ContractError, Contracts, Grant, Kind, KindPolicy, Modality,
    Remembers, Shrink, Size, SizeMode,
};
pub use paddock_commands::DialogCallable;
pub use placement::{Bounds, Monitor, Placement, Rect, Remembered, ScreenPosition};
pub use registry::{CloseDecision, Dialogs, OpenDialog, SHOW_DEADLINE, Scheduler, ThreadScheduler};
pub use table::{DialogTable, Entry, Shape, Width};
pub use window::{
    DialogError, DialogErrorCode, DialogInfo, DialogRequest, DialogStart, Measure, Parenting,
    ShowMechanism, Theme, WindowConfig, show_mechanism,
};
