//! Whether the desktop shows Dyno's tray icons, and what the person reads when it doesn't.
//!
//! On Linux an icon shows only when the panel or an extension has registered as a host with `org.kde.StatusNotifierWatcher`. Stock GNOME has
//! none until the AppIndicator extension is on, and the icons are then invisible without any error. The kit's tray looks for the host.

/// The first sentence of the note: what is wrong.
pub const NO_HOST_SUMMARY: &str = "Your desktop isn't showing tray icons.";
/// The second sentence: what to do about it.
pub const NO_HOST_ADVICE: &str =
    "On GNOME, turn on the AppIndicator extension (gnome-shell-extension-appindicator), then Dyno's icons appear.";

/// Whether the icons are shown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayAvailability {
    /// The desktop shows the icons.
    Shown,
    /// It does not. `hint` is the whole note for the person: what is wrong and what to do.
    NoHost {
        /// The note: [`NO_HOST_SUMMARY`] then [`NO_HOST_ADVICE`].
        hint: String,
    },
}

impl TrayAvailability {
    /// The no-host state with the standard note.
    pub fn no_host() -> Self {
        TrayAvailability::NoHost {
            hint: format!("{NO_HOST_SUMMARY} {NO_HOST_ADVICE}"),
        }
    }

    /// Whether the icons are shown.
    pub fn is_shown(&self) -> bool {
        matches!(self, TrayAvailability::Shown)
    }
}
