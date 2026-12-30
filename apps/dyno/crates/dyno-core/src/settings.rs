//! The user's settings: versioned, every key optional (defaults fill the gaps), damaged files fall back to defaults.

use crate::alerts::AlertSettings;
use crate::history::Retention;
use crate::widgets::{DashboardCatalogue, MenuBarCatalogue, PopoverCatalogue};
use paddock_widgets::Stored;
use serde::{Deserialize, Serialize};

/// The settings schema version.
pub const SCHEMA_VERSION: u32 = 1;
/// The largest settings file Dyno reads.
pub const MAX_SETTINGS_BYTES: usize = 256 * 1024;

/// Sampling intervals.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Sampling {
    /// System sensors (500–10 000 ms).
    pub interval_ms: u32,
    /// The process table (1 000–30 000 ms, ≥ `interval_ms`).
    pub process_interval_ms: u32,
    /// How often the helper reads every account's processes (2 000–60 000 ms); absent is Auto: 5 s, and never faster than the
    /// process table. Appended for the helper wiring (WP-PROC, rule 51): one optional key, merged over the defaults.
    pub helper_sweep_ms: Option<u32>,
}

/// The helper's process sweep period when the setting is Auto.
pub const AUTO_HELPER_SWEEP_MS: u32 = 5_000;
/// The helper's process sweep period limits.
pub const HELPER_SWEEP_RANGE_MS: std::ops::RangeInclusive<u32> = 2_000..=60_000;

impl Sampling {
    /// The period between the helper's process sweeps: the setting clamped into its range, or Auto (5 s, or the process
    /// table's interval when that is slower: a sweep nobody would see is not worth its cost).
    pub fn helper_sweep(self) -> std::time::Duration {
        let ms = match self.helper_sweep_ms {
            Some(ms) => ms.clamp(*HELPER_SWEEP_RANGE_MS.start(), *HELPER_SWEEP_RANGE_MS.end()),
            None => AUTO_HELPER_SWEEP_MS.max(self.process_interval_ms),
        };
        std::time::Duration::from_millis(u64::from(ms))
    }
}

impl Default for Sampling {
    fn default() -> Self {
        Sampling {
            interval_ms: 1_000,
            process_interval_ms: 2_000,
            helper_sweep_ms: None,
        }
    }
}

/// The optional local web page / API.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WebApi {
    /// Off by default.
    pub enabled: bool,
    /// Port (1024–65 535).
    pub port: u16,
    /// Listen on the LAN (opt-in; requires TLS and the access key).
    pub lan: bool,
}

impl Default for WebApi {
    fn default() -> Self {
        WebApi {
            enabled: false,
            port: 47_800,
            lan: false,
        }
    }
}

/// All settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Schema version.
    pub version: u32,
    /// Start Dyno at login, in the tray. Off until the person turns it on or the takeover from the older Dyno finds it on there: two
    /// Dynos that start at login would both measure.
    pub launch_at_login: bool,
    /// Sampling.
    pub sampling: Sampling,
    /// History retention.
    pub retention: Retention,
    /// Alerts.
    pub alerts: AlertSettings,
    /// Local web API.
    pub web_api: WebApi,
    /// The dashboard's widgets and presets on the grid (ADR 0044), under its own key `dashboardGrid`. Edited only through
    /// `EditWidgetLayout` (a saved `Settings` never replaces it). Absent in a file written by Dyno 1.0: [`Settings::normalised`]
    /// then builds it from `dashboard_v1`.
    #[serde(rename = "dashboardGrid", default = "absent_dashboard", with = "crate::widgets::stored_wire")]
    pub dashboard: Stored<DashboardCatalogue>,
    /// Dyno 1.0's dashboard (span placements) exactly as read, still under the old key `dashboard`, so Dyno 1.0 started
    /// after 1.1 shows the person's own layout. Written back unchanged until the first dashboard edit in 1.1 drops it
    /// (the key is then `null`). Never edited.
    #[serde(rename = "dashboard", default)]
    pub dashboard_v1: Option<crate::widgets::JsonOnLink<serde_json::Value>>,
    /// The menu-bar / tray items. Edited only through `EditWidgetLayout`.
    #[serde(with = "crate::widgets::stored_wire")]
    pub menu_bar: Stored<MenuBarCatalogue>,
    /// The tray popup's widgets. Edited only through `EditWidgetLayout`.
    #[serde(with = "crate::widgets::stored_wire")]
    pub popover: Stored<PopoverCatalogue>,
    /// Alarm behaviour (quiet hours, chatter detection, retention).
    pub alarms: crate::alarms::AlarmConfig,
    /// Keep the last ten minutes at one-second resolution for captures (backs off when Dyno's CPU budget is at risk).
    pub flight_recorder: bool,
    /// "Look up this IP": the https template the browser is sent to (Dyno never fetches).
    pub ip_lookup: crate::ip_lookup::IpLookupSettings,
    /// Alarms for new exposed listeners and new remote hosts (both off by default).
    pub network_alerts: crate::network_alerts::NetworkAlerts,
    /// The user's own alert rules (none by default).
    pub custom_alerts: Vec<crate::alarms::custom::CustomAlertRule>,
    /// Desktop notifications for new alarms (quiet hours and muted rules still apply).
    pub notifications: bool,
    /// Pinned performance counters and saved counter sets.
    pub counters: crate::counters::CounterSettings,
    /// "Is this normal?" baselines: learning period and alarms.
    pub baselines: crate::baseline::BaselineSettings,
    /// Alarms for hardware findings (throttling episodes, disks and batteries near the end of their life).
    pub hardware_alarms: HardwareAlarms,
    /// New and unusual programs: learn a baseline and list what is new (observe-only).
    pub unusual: crate::unusual::UnusualSettings,
    /// The disk map's limits.
    pub disk: crate::disk::settings::DiskSettings,
    /// Long operations run as jobs: how many at once.
    pub jobs: crate::jobs::JobSettings,
    /// Maintenance windows: when Dyno's heavier background work may run (off: any time).
    pub maintenance: crate::extras::maintenance::MaintenanceSettings,
    /// Power: keep awake (ADR 0032).
    pub power: crate::power::settings::PowerSettings,
    /// Counts the changes made through `SaveSettings` and the alert-rule requests (Dyno ADR 0034). The agent owns it: a save is refused as
    /// stale when it names an older one (`base_revision`), so a window's copy never overwrites what another window or request changed.
    pub revision: u64,
}

/// Which hardware findings may raise an alarm (the pages always show them).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct HardwareAlarms {
    /// A throttling episode that lasts (heat, power limit or battery saver).
    pub throttling: bool,
    /// A disk or battery with less than a year left, at medium confidence or better.
    pub lifespan: bool,
}

impl Default for HardwareAlarms {
    fn default() -> Self {
        HardwareAlarms {
            throttling: true,
            lifespan: true,
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            version: SCHEMA_VERSION,
            launch_at_login: false,
            sampling: Sampling::default(),
            retention: Retention::default(),
            alerts: AlertSettings::default(),
            web_api: WebApi::default(),
            dashboard: Default::default(),
            dashboard_v1: None,
            menu_bar: Default::default(),
            popover: Default::default(),
            alarms: Default::default(),
            flight_recorder: true,
            ip_lookup: Default::default(),
            network_alerts: Default::default(),
            custom_alerts: Vec::new(),
            notifications: true,
            counters: Default::default(),
            baselines: Default::default(),
            hardware_alarms: Default::default(),
            unusual: Default::default(),
            disk: Default::default(),
            jobs: Default::default(),
            maintenance: Default::default(),
            power: Default::default(),
            revision: 0,
        }
    }
}

impl Settings {
    /// The settings with every value in its allowed range (what the agent stores and uses).
    pub fn normalised(mut self) -> Settings {
        self.version = SCHEMA_VERSION;
        // No `dashboardGrid` key (revision 0 is the marker of an absent one): the grid is the 1.0 dashboard, upgraded.
        // A key that is there wins, whatever the old key says (an edit in Dyno 1.0 writes only the old key).
        if self.dashboard.revision() == 0 {
            self.dashboard = match &self.dashboard_v1 {
                Some(crate::widgets::JsonOnLink(old)) => serde_json::from_value(old.clone()).unwrap_or_default(),
                None => Stored::default(),
            };
        }
        self.sampling.interval_ms = self.sampling.interval_ms.clamp(500, 10_000);
        self.sampling.process_interval_ms = self
            .sampling
            .process_interval_ms
            .clamp(1_000, 30_000)
            .max(self.sampling.interval_ms);
        self.sampling.helper_sweep_ms = self
            .sampling
            .helper_sweep_ms
            .map(|ms| ms.clamp(*HELPER_SWEEP_RANGE_MS.start(), *HELPER_SWEEP_RANGE_MS.end()));
        self.retention = self.retention.clamped();
        self.power = self.power.normalised();
        self.alerts = self.alerts.clamped();
        self.baselines = self.baselines.clamped();
        self.web_api.port = self.web_api.port.max(1024);
        self.alarms = self.alarms.clamped();
        self.ip_lookup = self.ip_lookup.normalised();
        self.custom_alerts = crate::alarms::custom::normalise_rules(self.custom_alerts);
        self.counters = self.counters.normalised();
        self.unusual = self.unusual.clamped();
        self.disk = self.disk.clamped();
        self.jobs = self.jobs.clamped();
        // A damaged value falls back to its default rather than blocking the whole file.
        self.maintenance.windows.truncate(crate::extras::maintenance::MAX_WINDOWS);
        if self.maintenance.validate().is_err() {
            self.maintenance = Default::default();
        }
        self
    }

    /// What the user must fix before these settings are saved (the lenient [`Settings::normalised`] would silently reset
    /// it): a maintenance window that does not make sense.
    pub fn check_extras(&self) -> Result<(), String> {
        self.maintenance.validate()?;
        self.power.timed.validate()?;
        Ok(())
    }
}

/// The marker of a `dashboardGrid` key that is not in the file (see [`Settings::normalised`]).
fn absent_dashboard() -> Stored<DashboardCatalogue> {
    Stored::at(paddock_widgets::Layout::defaults::<DashboardCatalogue>(), 0).unwrap_or_default()
}

/// Reads a settings file: unknown keys are ignored, missing ones defaulted, a damaged or newer file falls back to the
/// defaults with a warning (the agent keeps the damaged file aside).
pub fn parse(text: &str) -> (Settings, Option<String>) {
    if text.len() > MAX_SETTINGS_BYTES {
        return (
            Settings::default(),
            Some("The settings file is too large; using the defaults.".into()),
        );
    }
    match serde_json::from_str::<Settings>(text) {
        Ok(s) if s.version > SCHEMA_VERSION => (
            Settings::default(),
            Some(format!(
                "The settings were saved by a newer Dyno (version {}); using the defaults.",
                s.version
            )),
        ),
        Ok(s) => (s.normalised(), None),
        Err(e) => (
            Settings::default(),
            Some(format!("The settings file is damaged ({e}); using the defaults.")),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn start_at_login_is_off_until_somebody_turns_it_on() {
        assert!(!Settings::default().launch_at_login);
        assert!(!parse("{}").0.launch_at_login, "a file without the key means the default");
        assert!(parse(r#"{"launchAtLogin":true}"#).0.launch_at_login);
    }

    #[test]
    fn missing_keys_take_defaults() {
        let (s, w) = parse(r#"{"launchAtLogin":true,"sampling":{"intervalMs":2000},"futureKey":1}"#);
        assert!(w.is_none());
        assert!(s.launch_at_login);
        assert_eq!(s.sampling.interval_ms, 2_000);
        assert_eq!(s.sampling.process_interval_ms, 2_000);
        assert_eq!(s.retention, Retention::default());
        assert_eq!(parse("{}").0, Settings::default());
    }

    #[test]
    fn damage_and_newer_versions_fall_back() {
        let (s, w) = parse("{not json");
        assert_eq!(s, Settings::default());
        assert!(w.unwrap().contains("damaged"));
        let (_, w) = parse(r#"{"version":99}"#);
        assert!(w.unwrap().contains("newer"));
        let (_, w) = parse(&" ".repeat(MAX_SETTINGS_BYTES + 1));
        assert!(w.unwrap().contains("too large"));
    }

    #[test]
    fn values_are_clamped() {
        let mut s = Settings::default();
        s.sampling = Sampling {
            interval_ms: 1,
            process_interval_ms: 999_999,
            helper_sweep_ms: Some(1),
        };
        s.web_api.port = 80;
        let n = s.normalised();
        assert_eq!((n.sampling.interval_ms, n.sampling.process_interval_ms), (500, 30_000));
        assert_eq!(n.sampling.helper_sweep_ms, Some(2_000));
        assert_eq!(n.web_api.port, 1024);
        let j = serde_json::to_value(Settings::default()).unwrap();
        assert_eq!(j["webApi"]["port"], 47_800);
    }

    #[test]
    fn the_three_layouts_are_optional_and_default() {
        let (s, w) = parse(r#"{"launchAtLogin":true}"#);
        assert!(w.is_none());
        assert_eq!(s.dashboard, Stored::default());
        assert_eq!(s.menu_bar, Stored::default());
        assert_eq!(s.popover, Stored::default());
        assert!(s.dashboard.notes().is_empty() && s.menu_bar.notes().is_empty() && s.popover.notes().is_empty());
        let j = serde_json::to_value(Settings::default()).unwrap();
        assert!(j["dashboardGrid"]["presets"].is_array());
        assert!(j["dashboard"].is_null(), "no 1.0 value to keep");
        assert_eq!(j["menuBar"]["placements"][0]["widget"]["number"]["metric"], "cpuTotal");
        assert_eq!(j["popover"]["placements"][0]["widget"], "activeAlarms");
    }

    #[test]
    fn the_old_tray_keys_and_the_old_dashboard_shape_are_not_read() {
        // Dyno 1.0 is unreleased: `tray` and `trayItems` are dropped outright; an old-shape dashboard gives the defaults with
        // a note and is kept (written back unchanged) until the person edits the dashboard.
        let old = r#"{"tray":{"metrics":["cpu"],"style":"bars"},"trayItems":{"version":1,"items":[]},
            "dashboard":{"version":1,"widgets":[{"id":"cpu","kind":"graph","metric":"cpuTotal"}],"presets":[]}}"#;
        let (s, w) = parse(old);
        assert!(w.is_none());
        assert_eq!(s.menu_bar, Stored::default());
        assert_eq!(s.dashboard.layout(), Stored::<DashboardCatalogue>::default().layout());
        assert_eq!(s.dashboard.notes().len(), 1);
        let back = serde_json::to_value(&s).unwrap();
        assert!(back.get("tray").is_none() && back.get("trayItems").is_none());
        assert_eq!(back["dashboard"]["widgets"][0]["id"], "cpu");
    }

    fn v1_dashboard() -> serde_json::Value {
        serde_json::json!({"version": 1, "placements": [
            {"id": "graph", "span": 6, "widget": {"kind": "graph", "metric": "memory"}},
            {"id": "ring", "span": 3, "widget": {"kind": "ring", "metric": "battery"}},
            {"id": "events", "span": 3, "widget": {"kind": "events", "metric": "cpuTotal"}},
        ], "presets": []})
    }

    #[test]
    fn a_dyno_1_0_dashboard_is_upgraded_under_the_new_key_and_kept_under_the_old_one() {
        let text = serde_json::json!({ "dashboard": v1_dashboard() }).to_string();
        let (mut s, w) = parse(&text);
        assert!(w.is_none());
        assert_eq!(s.dashboard.take_upgraded(), Some(1));
        let rects: Vec<_> = s
            .dashboard
            .layout()
            .placements
            .iter()
            .map(|p| (p.id.to_string(), p.place.rect))
            .collect();
        // Row 1: graph 6 + ring 3; Recent events (3 columns in 1.0) needs at least 4 now, so it starts row 2.
        assert_eq!(rects[0].1, paddock_widgets::Rect::new(0, 0, 6, 4));
        assert_eq!(rects[1].1, paddock_widgets::Rect::new(6, 0, 3, 4));
        assert_eq!(rects[2].1, paddock_widgets::Rect::new(0, 4, 4, 7));
        let out = serde_json::to_value(&s).unwrap();
        assert_eq!(
            out["dashboard"],
            v1_dashboard(),
            "Dyno 1.0 started later still finds its own layout"
        );
        assert_eq!(out["dashboardGrid"]["version"], 2);
        assert_eq!(out["dashboardGrid"]["placements"][0]["w"], 6);
    }

    #[test]
    fn a_dashboard_grid_key_wins_over_the_old_key() {
        // An edit in Dyno 1.0 writes only the old key; 1.1 ignores it while the new key exists.
        let grid = serde_json::to_value(Settings::default()).unwrap()["dashboardGrid"].clone();
        let text = serde_json::json!({ "dashboard": v1_dashboard(), "dashboardGrid": grid }).to_string();
        let (mut s, _) = parse(&text);
        assert_eq!(s.dashboard.take_upgraded(), None);
        assert_eq!(s.dashboard.layout(), Stored::<DashboardCatalogue>::default().layout());
    }

    #[test]
    fn settings_survive_postcard_with_their_layouts() {
        let mut s = Settings::default();
        s.popover
            .edit(paddock_widgets::Edit::Remove {
                id: paddock_widgets::PlacementId::new("cpu-memory").unwrap(),
            })
            .unwrap();
        let back: Settings = postcard::from_bytes(&postcard::to_stdvec(&s).unwrap()).unwrap();
        assert_eq!(back.popover.layout().placements, s.popover.layout().placements);
        assert_eq!(back.dashboard.layout().placements, s.dashboard.layout().placements);
        assert_eq!(back.menu_bar.layout().placements, s.menu_bar.layout().placements);
    }

    #[test]
    fn disk_settings_are_optional_clamped_and_camel_case() {
        let (s, w) = parse(r#"{"theme":"dark"}"#);
        assert!(w.is_none());
        assert_eq!(s.disk, crate::disk::settings::DiskSettings::default());
        let (s, _) = parse(r#"{"disk":{"scanFolders":1,"notableFileMib":2}}"#);
        assert_eq!((s.disk.scan_folders, s.disk.notable_file_mib), (10_000, 2));
        let j = serde_json::to_value(Settings::default()).unwrap();
        // The schema of the two parallelism and cost sections (rule 51): these keys, these defaults, these shapes.
        assert_eq!(
            j["disk"],
            serde_json::json!({
                "scanFolders": 2_000_000,
                "notableFileMib": 10,
                "readThreads": "auto",
                "finderFiles": 500_000,
                "finderDepth": 48,
                "finderHashGib": 64,
                "savedMaps": {"enabled": true, "maxMb": 1024, "refreshOnOpen": "off"},
                "spaceRefreshSecs": 0
            })
        );
        assert_eq!(j["jobs"], serde_json::json!({"workers": "auto"}));
        let (s, _) = parse(
            r#"{"disk":{"readThreads":{"fixed":99},"finderFiles":1,"finderDepth":0,"finderHashGib":0},"jobs":{"workers":{"fixed":0}}}"#,
        );
        assert_eq!(
            (
                s.disk.read_threads,
                s.disk.finder_files,
                s.disk.finder_depth,
                s.disk.finder_hash_gib,
                s.jobs.workers
            ),
            (crate::threads::Threads::Fixed(16), 1_000, 1, 1, crate::threads::Threads::Fixed(1)),
            "the engine validates what the UI sends"
        );
        // A damaged value falls back to the defaults with a warning rather than failing the whole file.
        let (s, w) = parse(r#"{"disk":{"readThreads":"many"}}"#);
        assert!(w.is_some() || s.disk.read_threads == crate::threads::Threads::Auto);
    }

    #[test]
    fn unusual_settings_are_optional_and_clamped() {
        let (s, w) = parse(r#"{"launchAtLogin":true}"#);
        assert!(w.is_none());
        assert_eq!(s.unusual, crate::unusual::UnusualSettings::default());
        let (s, _) = parse(r#"{"unusual":{"learningDays":500}}"#);
        assert_eq!(s.unusual.learning_days, 60);
        assert!(s.unusual.enabled);
        let j = serde_json::to_value(Settings::default()).unwrap();
        assert_eq!(j["unusual"]["learningDays"], 7);
    }

    #[test]
    fn extras_settings_are_optional_validated_and_reset_when_damaged() {
        let (s, w) = parse(r#"{"launchAtLogin":true}"#);
        assert!(w.is_none());
        assert!(!s.maintenance.enabled);
        // A saved file from before 1.1.0 may still carry the removed `backup` key: it is ignored.
        let (s, w) = parse(r#"{"backup":{"staleAfterHours":0,"overrides":[{"tool":"restic","dirs":[]}]}}"#);
        assert!(w.is_none() && s.maintenance == Default::default());
        let (s, _) = parse(r#"{"maintenance":{"enabled":true,"windows":[]}}"#);
        assert_eq!(s.maintenance, Default::default());
        let mut s = Settings::default();
        assert!(s.check_extras().is_ok());
        s.maintenance.enabled = true;
        assert!(s.check_extras().unwrap_err().contains("Add a window"));
        s.maintenance.enabled = false;
    }

    #[test]
    fn the_helper_sweep_period_is_auto_by_default_and_clamped_when_set() {
        use std::time::Duration;
        let d = Sampling::default();
        assert_eq!((d.helper_sweep_ms, d.helper_sweep()), (None, Duration::from_secs(5)));
        let slow_table = Sampling {
            process_interval_ms: 30_000,
            ..d
        };
        assert_eq!(
            slow_table.helper_sweep(),
            Duration::from_secs(30),
            "Auto is never faster than the process table"
        );
        let set = |ms| {
            Sampling {
                helper_sweep_ms: Some(ms),
                ..d
            }
            .helper_sweep()
        };
        assert_eq!(
            (set(10_000), set(1), set(10_000_000)),
            (Duration::from_secs(10), Duration::from_secs(2), Duration::from_secs(60))
        );
        // A settings file written before the key existed reads as Auto.
        let old: Sampling = serde_json::from_str(r#"{"intervalMs":1000,"processIntervalMs":2000}"#).unwrap();
        assert_eq!(old.helper_sweep_ms, None);
    }
}
