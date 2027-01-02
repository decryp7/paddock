//! What Debrief keeps to explain a fault: the error screenshots and what the activity log records. The log's own limits are the section
//! "Logging" of the settings. Persisted as `diagnostics.json` in the config folder;
//! a missing or corrupt file, or out-of-range values, fall back to defaults.

use crate::config_store::ConfigStore;
use crate::{err, AppState, CmdResult};
use serde::{Deserialize, Serialize};
use std::path::Path;

const FILE: &str = "diagnostics.json";
const VERSION: u32 = 1;
/// Base name of Debrief's log files in the app log folder (daily `debrief.YYYY-MM-DD.log`).
pub const LOG_NAME: &str = "debrief";

/// Error screenshots: the newest `max_count` are kept, within `max_total_mb`
/// and `max_age_days` (0 = no age limit).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DiagnosticsSettings {
    pub version: u32,
    pub snapshots: SnapshotLimits,
    /// What the activity log records (see `crate::activity`).
    pub activity: crate::activity::ActivitySettings,
}

impl Default for DiagnosticsSettings {
    fn default() -> Self {
        DiagnosticsSettings {
            version: VERSION,
            snapshots: SnapshotLimits::default(),
            activity: crate::activity::ActivitySettings::default(),
        }
    }
}

impl DiagnosticsSettings {
    /// Brings every value into its allowed range.
    pub fn clamped(mut self) -> Self {
        self.version = VERSION;
        self.snapshots.max_count = self.snapshots.max_count.clamp(1, 500);
        self.snapshots.max_total_mb = self.snapshots.max_total_mb.clamp(10, 2000);
        self.snapshots.max_age_days = self.snapshots.max_age_days.min(3650);
        self
    }
}

pub fn load(dir: Option<&Path>) -> DiagnosticsSettings {
    ConfigStore::new(dir.map(Path::to_path_buf))
        .load::<DiagnosticsSettings>(FILE, VERSION)
        .clamped()
}

pub fn save(dir: &Path, s: &DiagnosticsSettings) -> anyhow::Result<()> {
    Ok(ConfigStore::new(Some(dir.to_path_buf())).save(FILE, VERSION, s)?)
}

pub async fn diagnostics_settings(state: &AppState) -> CmdResult<DiagnosticsSettings> {
    Ok(load(state.config_dir.as_deref()))
}

pub async fn set_diagnostics_settings(state: &AppState, settings: DiagnosticsSettings) -> CmdResult<DiagnosticsSettings> {
    let dir = state.config_dir.as_ref().ok_or("no configuration folder")?;
    let settings = settings.clamped();
    save(dir, &settings).map_err(err)?;
    crate::activity::set_config(settings.activity);
    log::info!(Detail = format!("{:?}", settings.activity.detail).as_str(); "Diagnostics settings saved");
    Ok(settings)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(tag: &str) -> std::path::PathBuf {
        let d = crate::test_support::scratch_dir(&format!("diag-{tag}"));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn defaults_round_trip_and_tolerate_bad_files() {
        let d = dir("load");
        assert_eq!(load(Some(&d)), DiagnosticsSettings::default());
        assert_eq!(load(None), DiagnosticsSettings::default());
        std::fs::write(d.join(FILE), "{ not json").unwrap();
        assert_eq!(load(Some(&d)), DiagnosticsSettings::default());
        // Partial files keep the other defaults.
        std::fs::write(d.join(FILE), r#"{"snapshots":{"maxCount":7}}"#).unwrap();
        let s = load(Some(&d));
        assert_eq!((s.snapshots.max_count, s.snapshots.max_total_mb), (7, 100));
        let mut s = DiagnosticsSettings::default();
        s.snapshots.enabled = false;
        save(&d, &s).unwrap();
        assert!(!load(Some(&d)).snapshots.enabled);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn values_are_clamped() {
        let d = dir("clamp");
        std::fs::write(
            d.join(FILE),
            r#"{"version":1,"snapshots":{"maxCount":0,"maxTotalMb":999999,"maxAgeDays":99999}}"#,
        )
        .unwrap();
        let s = load(Some(&d));
        assert_eq!(s.version, VERSION);
        assert_eq!(
            (s.snapshots.max_count, s.snapshots.max_total_mb, s.snapshots.max_age_days),
            (1, 2000, 3650)
        );
        let _ = std::fs::remove_dir_all(&d);
    }
}
