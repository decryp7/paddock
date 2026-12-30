//! Widget layouts for the Paddock apps (family ADR 0035): what a surface (a tray popup, a dashboard grid, a menu bar)
//! shows, in which order and how wide, as data the engine stores and validates and the UI only draws.
//!
//! A pure crate: no I/O, no window, no app types. Domain rules (what a widget shows, its thresholds) stay in the app.
//!
//! - [`Catalogue`]: an app's closed set of widget kinds for one [`Surface`], with limits, defaults and built-in presets,
//!   as data. [`check_catalogue`] is the app's one test of it.
//! - [`Layout`], [`Placement`], [`Preset`]: the stored layout, ids parsed once ([`PlacementId`], [`PresetId`]).
//! - [`read`] and [`Stored`]: versioned, lenient reading that never fails the settings file. A damaged or oversized
//!   layout gives the defaults and one [`Note`]; a newer version's layout is kept unchanged and not edited over; each
//!   invalid or unknown entry is dropped on its own with a count.
//! - [`Edit`] and [`apply`]: add, remove, move, resize, replace, a change of kind in place, presets, reset and one level
//!   of undo, each a pure function that returns a validated layout or a [`WidgetError`].
//! - [`info`], [`view`], [`LayoutView`]: what the chooser draws and limits itself with.
//! - [`WidgetState`], [`PlacementState`], [`SurfaceValues`]: the ready, working, empty and error envelope.

#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
#![warn(missing_docs)]

mod catalogue;
mod check;
mod edit;
mod error;
mod grid;
mod id;
mod layout;
mod place;
mod previews;
mod read;
mod state;
mod upgrade;
mod view;

pub use catalogue::{
    Breakpoint, Catalogue, Kind, KindSpec, Refresh, Surface, Widget, check_catalogue,
};
pub use edit::{Edit, apply};
pub use error::{Counted, Note, NoteCode, WidgetError};
pub use grid::{
    Block, Dir, GridError, GridGesture, Item, MAX_ROWS, Moves, Rect, Size, SizeRule, Steps,
    arrange, compact, derive, moves, moves_all, reading_order,
};
pub use id::{BadId, MAX_ID, PlacementId, PresetId};
pub use layout::{Layout, Placement, Preset, UNDO_DEPTH, assign_ids, assign_spans};
pub use place::{Cells, KindSize, Place, Span, StepsInfo};
pub use previews::{PreviewReply, PreviewRequest, Previews};
pub use read::{MAX_NAME, Read, Stored, read};
pub use state::{
    PlacementState, Progress, SurfaceNotice, SurfaceValues, Tone, WidgetAction, WidgetState,
};
pub use upgrade::spans_to_cells;
pub use view::{
    Arrangement, CatalogueInfo, KindInfo, LayoutView, Outcome, Placed, PlacementMoves, SurfaceInfo,
    ViewOf, builtin_presets, info, view,
};
