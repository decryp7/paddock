//! What Debrief keeps to explain a fault: the error screenshots and what the activity log records. The values are the section
//! "Diagnostics" of the settings ([`crate::builtin_sections::DiagnosticsSection`]); the log's own limits are the section "Logging".

use crate::app::App;
use crate::settings::{self, DiagnosticsSection};
use debrief_core::settings::Configurable;

/// Base name of Debrief's log files in the app log folder (daily `debrief.YYYY-MM-DD.log`).
pub const LOG_NAME: &str = "debrief";

/// Error screenshots: the newest `max_count` are kept, within `max_total_mb`
/// and `max_age_days` (0 = no age limit).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotLimits {
    pub enabled: bool,
    pub max_count: u32,
    pub max_total_mb: u32,
    pub max_age_days: u32,
}

impl Default for SnapshotLimits {
    fn default() -> Self {
        SnapshotLimits {
            enabled: true,
            max_count: 50,
            max_total_mb: 100,
            max_age_days: 30,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DiagnosticsSettings {
    pub snapshots: SnapshotLimits,
    /// What the activity log records (see `crate::activity`).
    pub activity: crate::activity::ActivitySettings,
}

/// The settings as they are now.
pub fn of(app: &App) -> DiagnosticsSettings {
    let values = settings::store(app).values(&DiagnosticsSection.settings_section());
    settings::diagnostics_from(&values).unwrap_or_else(|e| {
        log::error!("The diagnostics settings are not known, so the usual ones hold: {e:#}");
        DiagnosticsSettings::default()
    })
}
