//! The state of the Paddock workbench (ADR 0013 §3; plan W2a, W7).
//!
//! [`layout`]: the dock's saved arrangements (per window and perspective, named layouts) as one versioned, bounded state
//! file of `paddock-env` in the app's config folder. The window owns the content and parses it at its edge. Reading and
//! writing are file I/O, so call them from a thread that nobody waits for (rule 10), and log [`LayoutStore::problem`] once
//! after opening.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod layout;

pub use layout::{LayoutError, LayoutStore, Layouts};
