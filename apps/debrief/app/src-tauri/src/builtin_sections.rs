//! The settings sections the app provides itself (Diagnostics, Workspace, Plugins), served by
//! [`crate::settings`] beside the plugins' sections.

use crate::activity::{ActivitySettings, Detail};
use crate::diagnostics::{DiagnosticsSettings, SnapshotLimits};
use crate::settings::DEFAULT_LIVE_TAIL_DEBOUNCE;
use debrief_core::settings::{Configurable, EnumOption, FieldKind, SectionOwner, SettingField, SettingsSection, ValidValues};
use std::sync::Mutex;

pub const DIAGNOSTICS_SECTION: &str = "diagnostics";
pub const WORKSPACE_SECTION: &str = "workspace";
pub const PLUGINS_SECTION: &str = "plugins";
pub const PERFORMANCE_SECTION: &str = "performance";
pub(crate) const LIVE_TAIL_DEBOUNCE: &str = "liveTailDebounce";

pub(crate) fn int(min: i64, max: i64, unit: Option<&str>) -> FieldKind {
    FieldKind::Int {
        min,
        max,
        step: 1,
        unit: unit.map(String::from),
    }
}

/// What the activity log records, and error snapshots ([`DiagnosticsSettings`]).
pub struct DiagnosticsSection;

impl Configurable for DiagnosticsSection {
    fn settings_section(&self) -> SettingsSection {
        let d = DiagnosticsSettings::default();
        SettingsSection::new(DIAGNOSTICS_SECTION, "Diagnostics", SectionOwner::App)
            .describe("What Debrief records of your operations, and the screenshots taken when something fails. Nothing is sent anywhere.")
            .field(
                SettingField::new(
                    "activityDetail",
                    "Activity log detail",
                    FieldKind::Enum {
                        options: vec![EnumOption::new("normal", "Normal"), EnumOption::new("detailed", "Detailed")],
                    },
                    "normal",
                )
                .describe(
                    "What the activity log records about your operations. Normal keeps only a fingerprint of query \
                     text and the file name of paths; Detailed records full query text and file paths. File contents, \
                     log lines and AI text are never recorded.",
                ),
            )
            .field(
                SettingField::new(
                    "activityQueriesAtDebug",
                    "Log read-only requests at Debug",
                    FieldKind::Bool,
                    d.activity.queries_at_debug,
                )
                .describe("Frequent read-only requests (pages, timeline, charts) are logged only at the Debug level.")
                .as_advanced(),
            )
            .field(
                SettingField::new("snapshotsEnabled", "Error snapshots", FieldKind::Bool, d.snapshots.enabled)
                    .describe("Save a screenshot of Debrief locally when an error is shown, to attach to a bug report."),
            )
            .field(
                SettingField::new("snapshotsMaxCount", "Snapshots kept", int(1, 500, None), d.snapshots.max_count)
                    .describe("The newest snapshots are kept; older ones are deleted."),
            )
            .field(
                SettingField::new(
                    "snapshotsMaxTotalMb",
                    "Snapshot storage",
                    int(10, 2000, Some("MB")),
                    d.snapshots.max_total_mb,
                )
                .describe("Total disk space snapshots may use.")
                .as_advanced(),
            )
            .field(
                SettingField::new(
                    "snapshotsMaxAgeDays",
                    "Delete snapshots older than",
                    int(0, 3650, Some("days")),
                    d.snapshots.max_age_days,
                )
                .describe("0 keeps snapshots regardless of age.")
                .as_advanced(),
            )
    }

    fn apply_settings(&self, values: &ValidValues) -> anyhow::Result<()> {
        crate::activity::set_config(diagnostics_from(values)?.activity);
        Ok(())
    }
}

/// What these values of the section say.
pub(crate) fn diagnostics_from(values: &ValidValues) -> anyhow::Result<DiagnosticsSettings> {
    let missing = |key: &str| anyhow::anyhow!("missing setting {key}");
    let on = |key: &str| values.bool(key).ok_or_else(|| missing(key));
    let n = |key: &str| -> anyhow::Result<u32> { Ok(u32::try_from(values.int(key).ok_or_else(|| missing(key))?)?) };
    Ok(DiagnosticsSettings {
        snapshots: SnapshotLimits {
            enabled: on("snapshotsEnabled")?,
            max_count: n("snapshotsMaxCount")?,
            max_total_mb: n("snapshotsMaxTotalMb")?,
            max_age_days: n("snapshotsMaxAgeDays")?,
        },
        activity: ActivitySettings {
            detail: match values.text("activityDetail") {
                Some("detailed") => Detail::Detailed,
                _ => Detail::Normal,
            },
            queries_at_debug: on("activityQueriesAtDebug")?,
        },
    })
}

/// The live tail debounce. It is read when live tail is turned on ([`crate::settings::live_tail_debounce`]).
pub struct WorkspaceSection;

impl Configurable for WorkspaceSection {
    fn settings_section(&self) -> SettingsSection {
        SettingsSection::new(WORKSPACE_SECTION, "Live tail", SectionOwner::App)
            .describe("How Debrief follows files that change while they are open.")
            .field(
                SettingField::new(
                    LIVE_TAIL_DEBOUNCE,
                    "Live tail delay",
                    FieldKind::Duration {
                        min_ms: 100,
                        max_ms: 10_000,
                    },
                    DEFAULT_LIVE_TAIL_DEBOUNCE.as_millis() as u64,
                )
                .describe("Changes arriving within this time are re-imported together. Takes effect the next time live tail is turned on."),
            )
    }

    fn apply_settings(&self, _values: &ValidValues) -> anyhow::Result<()> {
        Ok(())
    }
}

/// A plugin that can be switched off: its id, name and version.
pub type Switch = (String, String, String);

/// Which plugins run, from the next start.
pub struct PluginsSection {
    pub plugins: Vec<Switch>,
    pub safe_mode: bool,
    /// Those that are off, once the stored values were applied.
    off: Mutex<Option<Vec<String>>>,
}

impl PluginsSection {
    pub fn new(plugins: Vec<Switch>, safe_mode: bool) -> PluginsSection {
        PluginsSection {
            plugins,
            safe_mode,
            off: Mutex::default(),
        }
    }

    /// The ids of the plugins that these values switch off.
    pub fn off(&self, values: &ValidValues) -> Vec<String> {
        let ids = self.plugins.iter().map(|(id, _, _)| id);
        ids.filter(|id| values.bool(id) == Some(false)).cloned().collect()
    }
}

impl Configurable for PluginsSection {
    fn settings_section(&self) -> SettingsSection {
        let section = SettingsSection::new(PLUGINS_SECTION, "Plugins", SectionOwner::App);
        if self.safe_mode {
            return section.describe("Debrief is running in safe mode: plugins are not loaded and their settings are not shown.");
        }
        let section =
            section.describe("Turn engine plugins (file formats, exporters, tools) on or off. Changes take effect after a restart.");
        self.plugins.iter().fold(section, |section, (id, name, version)| {
            section.field(
                SettingField::new(id.clone(), name.clone(), FieldKind::Bool, true)
                    .describe(format!("{id} {version}"))
                    .needs_restart(),
            )
        })
    }

    /// Records each plugin that was switched on or off.
    fn apply_settings(&self, values: &ValidValues) -> anyhow::Result<()> {
        let off = self.off(values);
        let mut last = crate::sync::lock(&self.off);
        if let Some(before) = last.as_ref() {
            for (id, _, _) in &self.plugins {
                let enabled = !off.contains(id);
                if enabled != before.contains(id) {
                    continue;
                }
                log::info!(Plugin = id.as_str(), Enabled = enabled; "Plugin setting changed");
                let event = if enabled { "plugin.enabled" } else { "plugin.disabled" };
                crate::activity::domain_event(event, None, &[("Plugin", id)]);
            }
        }
        *last = Some(off);
        Ok(())
    }
}
