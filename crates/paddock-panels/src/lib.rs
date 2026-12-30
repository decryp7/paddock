//! Pop-out panel windows for the Paddock apps: a panel of a window's dock moved into an OS window of its own, and the
//! drag ghost that shows where a dragged tab will open.
//!
//! ADR 0013 (workbench), plan X50 W3. Taken from Debrief's `panel_windows.rs` and `drag_ghost/`, without Debrief's window
//! manager, view ids, workspace or events.
//!
//! - [`panel`]: panel ids (`<view>` or `<view>#<key>`, the workbench core's rules), parsed once at the edge.
//! - [`place`]: where a pop-out opens, on any display, clamped to that display's work area (pure, mixed scales).
//! - [`registry`]: which pop-outs exist (at most 12 per host) and where each view's pop-out was last seen (a small
//!   versioned file).
//! - [`ghost`]: the drag ghost's session state machine, geometry and request parsing.
//! - [`wire`]: the typed requests, answers and events.
//!
//! Labels are the shell's (`paddock_commands::labels`): a pop-out is `p-<host>-<n>`, class `POPOUT`, and works for its
//! host (it never outlives it).
//!
//! ```text
//! use paddock_panels::panel::Panel;
//!
//! let panel = Panel::parse("pn.code#src/main.rs").unwrap();
//! assert_eq!((panel.view(), panel.key()), ("pn.code", Some("src/main.rs")));
//! ```

#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod ghost;
pub mod panel;
pub mod place;
pub mod registry;
pub mod wire;

pub use panel::{MAX_KEY, Panel, PanelProblem};
pub use registry::{MAX_POPOUTS, Memory, PopOut, PopOuts};
pub use wire::{
    GhostRequest, PanelError, PanelErrorCode, PanelsEvent, PopOutBounds, PopOutInfo, PopOutRequest,
};
