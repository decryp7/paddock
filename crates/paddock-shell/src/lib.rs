//! What the apps share around their windows and is not a part of one of them (ADR 0012): the log's first lines, the first-run
//! checklist, and the two settings sections that join the settings to another crate.
//!
//! - [`logging`]: installs the app's log first in `run`, and names the shell's own settings file.
//! - [`setup`]: the first-run checklist, its state and its four shared steps.
//! - [`notifications`]: the "Notifications" settings section over the notifier's settings.
//! - [`updates_section`] and [`SettingsPreferences`]: the update preferences, whose one source is the settings.

#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod logging;
pub mod notifications;
mod prefs;
pub mod setup;

pub use prefs::{SettingsPreferences, section as updates_section};

/// Which app this is: its id (`pitwall`), its name for the user and its version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppIdentity {
    pub id: String,
    pub name: String,
    pub version: String,
}

impl AppIdentity {
    pub fn new(id: &str, name: &str, version: &str) -> AppIdentity {
        AppIdentity {
            id: id.to_string(),
            name: name.to_string(),
            version: version.to_string(),
        }
    }
}
