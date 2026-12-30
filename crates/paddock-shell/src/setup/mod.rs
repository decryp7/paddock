//! The first-run set-up checklist (plan X19): the things an app asks once and then lets the user come back to.
//!
//! - [`Checklist`]: the steps in order, each one's own check, the user's answers (skipped, finished) in a `paddock-env`
//!   state file, and the actions run on a worker with every change handed to the app ([`Emit`]).
//! - [`SetupItem`]: one step. The shell brings four ([`items`]): the background service (`paddock-service`, plan X4),
//!   start at login (the `pd.login` setting), notification permission (the OS notifier's `Toaster::permission`, plan X8)
//!   and Pitwall pairing (`paddock-pitwall`'s `Link`, with the shared needs-AI shape). An app adds its own (Debrief's
//!   tour) by implementing the trait.
//! - Every step is skippable, the checklist can be finished, and it stays reachable later (Settings > Set-up and
//!   the Help menu). A step that has a problem always has a Repair that does not depend on the thing it repairs
//!   (rule 19). [`Checklist::state`] asks every step and may take a while, so call it off
//!   the UI thread (rule 10); [`Checklist::request`] returns at once.

pub mod checklist;
pub mod items;
pub mod model;

#[cfg(test)]
mod tests;

pub use checklist::{Checklist, Do, Emit, ListError, MAX_ID_LEN, MAX_ITEMS, Runner, SetupFile};
pub use items::{
    LinkPort, LoginItem, NotificationAccess, NotificationsItem, PitwallItem, PitwallPort,
    ServiceItem, ServicePort, ToasterAccess, ids, start_pitwall,
};
pub use model::{
    Check, ItemStatus, ItemView, SetupCommandError, SetupErrorCode, SetupItem, SetupState,
};

/// The file of the user's answers, in the app's config folder.
pub const FILE_NAME: &str = "setup.json";
