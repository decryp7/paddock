//! Pop-out panel windows for the Paddock apps: a panel of a window's dock moved into an OS window of its own, the drag
//! ghost that shows where a dragged tab will open, and the UI-state forwarding between a host window and its pop-outs and
//! dialogs.
//!
//! ADR 0013 (workbench), plan X50 W3. Taken from Debrief's `panel_windows.rs`, `drag_ghost/` and the transport half of
//! `app/src/app/popout`, without Debrief's window manager, view ids, workspace or events.
//!
//! - [`panel`]: panel ids (`<view>` or `<view>#<key>`, the workbench core's rules), parsed once at the edge.
//! - [`place`]: where a pop-out opens, on any display, clamped to that display's work area (pure, mixed scales).
//! - [`registry`]: which pop-outs exist (at most 12 per host) and where each view's pop-out was last seen (a small
//!   versioned file).
//! - [`sync`]: who receives forwarded UI state (only the windows of the sender's host; dialogs get display state only),
//!   the size limit and the rate limit.
//! - [`ghost`]: the drag ghost's session state machine, geometry, request parsing and static page.
//! - [`wire`]: the wire types and the events (`paddock://panels`, `paddock://ui-sync`).
//!
//! Labels are the shell's (`paddock_commands::labels`): a pop-out is `p-<host>-<n>`, class `POPOUT`, and works for its
//! host (it never outlives it).
//!
//! ```text
//! use paddock_panels::panel::Panel;
//! use paddock_panels::sync::recipients;
//! use paddock_panels::wire::SyncScope;
//!
//! let panel = Panel::parse("pn.code#src/main.rs").unwrap();
//! assert_eq!((panel.view(), panel.key()), ("pn.code", Some("src/main.rs")));
//!
//! // A pop-out's state goes to its host and the host's other pop-outs; another host's windows never hear it.
//! let windows = ["main", "p-main-1", "p-main-2", "w-2", "p-w-2-3"];
//! assert_eq!(recipients("p-main-1", SyncScope::Full, windows), ["main", "p-main-2"]);
//! ```

#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod ghost;
pub mod panel;
pub mod place;
pub mod registry;
pub mod sync;
pub mod wire;

pub use panel::{MAX_KEY, Panel, PanelProblem};
pub use registry::{MAX_POPOUTS, Memory, PopOut, PopOuts};
pub use wire::{
    GhostRequest, PANELS_EVENT, PanelError, PanelErrorCode, PanelsEvent, PopOutBounds, PopOutInfo,
    PopOutRequest, SyncPublish, SyncScope, UI_SYNC_EVENT,
};
