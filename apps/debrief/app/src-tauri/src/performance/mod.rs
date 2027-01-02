//! Settings ▸ Performance (ADR 0031): how much memory and CPU Debrief's processes may use (the store worker, plugins,
//! the AI worker), DuckDB's knobs, the warning before a cap stops a process and suggested values for this computer.
//!
//! - here: the values ([`PerformanceSettings`]): those of the section "Performance", and the caps of single plugins, which
//!   `performance.json` holds (missing, older, newer or damaged: none);
//! - [`section`]: the schema (the one validator), the relations between fields, the presets;
//! - [`tuning`]: the pure derivation of the processes' knobs from the settings (budgets in, knobs out);
//! - [`suggest`]: the pure suggestion from the environment, and the environment probe;
//! - [`watch`]: the memory watcher's events turned into notification-centre messages, and the peaks;
//! - [`live`]: the running values handed to the store worker, the plugin processes and the AI launcher;
//! - [`commands`]: Suggest settings, presets, plugin caps, memory use, retry.

use crate::app::App;
pub mod commands;
pub mod live;
pub mod section;
pub mod suggest;
pub mod tuning;
pub mod watch;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

pub(crate) const FILE: &str = "performance.json";
/// The format of `performance.json` (1 held only Low memory mode, which is now a preset; it is not migrated).
const VERSION: u32 = 2;
/// Most per-plugin caps kept.
pub const MAX_PLUGIN_CAPS: usize = 256;
/// Longest plugin id a per-plugin cap is kept for.
const MAX_PLUGIN_ID: usize = 200;

/// How much Debrief's processes may use. Sizes are MB; 0 means "automatic" where the field says so.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PerformanceSettings {
    /// The store worker's hard memory cap: the watcher stops it above.
    pub store_cap_mb: u32,
    /// What an import may use in the store worker (sizes the parse threads and the index writer).
    pub import_budget_mb: u32,
    /// What queries may use in the store worker (sizes DuckDB's memory limit).
    pub query_budget_mb: u32,
    /// The cap of a plugin that declares no need of its own.
    pub plugin_memory_mb: u32,
    /// What the open captures and documents of all windows may keep in memory together (the app's, not a worker's);
    /// 0: automatic, a quarter of this computer's memory (512 MB to 8 GB). The least recently used captures that have a
    /// file are released and read again when used.
    pub documents_memory_mb: u32,
    /// The store worker gives freed memory back to the system at once (the old Low memory mode's allocator).
    pub return_memory_at_once: bool,
    /// Parse threads of an import; 0: automatic.
    pub parse_threads: u32,
    /// DuckDB query threads.
    pub query_threads: u32,
    /// Full-text index writer threads; 0: automatic (the usable cores, as many as fit their heaps in the import memory).
    pub index_writer_threads: u32,
    /// The heap of each full-text index writer thread.
    pub index_heap_per_thread_mb: u32,
    /// The plugins' CPU share, percent.
    pub plugin_cpu_percent: u32,
    /// Cores no thread pool of Debrief's uses.
    pub leave_cores_free: u32,
    /// DuckDB's memory limit; 0: from the query budget.
    pub duck_memory_limit_mb: u32,
    /// Where DuckDB spills; empty: each store's own `tmp` folder.
    pub spill_folder: String,
    /// The most DuckDB may spill; 0: DuckDB's default (90% of the free disk space).
    pub max_spill_mb: u32,
    /// Freed memory DuckDB's allocator may keep cached.
    pub allocator_flush_mb: u32,
    /// DuckDB's allocator background threads.
    pub allocator_background_threads: bool,
    /// Caps the user set for single plugins in the Plugins panel, by plugin id (not a field of the section).
    pub plugin_memory: PluginCaps,
}

impl Default for PerformanceSettings {
    /// The tested budgets of ADR 0014 (768 MB importing, 300 MB querying, a 2 GiB cap) and today's knobs.
    fn default() -> Self {
        PerformanceSettings {
            store_cap_mb: 2048,
            import_budget_mb: 768,
            query_budget_mb: 300,
            plugin_memory_mb: 1024,
            documents_memory_mb: 0,
            return_memory_at_once: false,
            parse_threads: 0,
            query_threads: 4,
            index_writer_threads: 0,
            index_heap_per_thread_mb: section::DEFAULT_INDEX_HEAP_PER_THREAD_MB,
            plugin_cpu_percent: 100,
            leave_cores_free: 1,
            duck_memory_limit_mb: 0,
            spill_folder: String::new(),
            max_spill_mb: 0,
            allocator_flush_mb: 32,
            allocator_background_threads: true,
            plugin_memory: BTreeMap::new(),
        }
    }
}

impl PerformanceSettings {
    /// The section's values (every field but the per-plugin caps).
    pub fn to_values(&self) -> Value {
        let mut v = serde_json::to_value(self).unwrap_or(Value::Null);
        if let Some(o) = v.as_object_mut() {
            o.remove("pluginMemory");
        }
        v
    }

    /// These settings with the section's `values` over them (keys the section does not know are ignored).
    pub fn with_values(&self, values: &Value) -> PerformanceSettings {
        let mut merged = self.to_values();
        if let (Some(m), Some(o)) = (merged.as_object_mut(), values.as_object()) {
            for (k, v) in o {
                if m.contains_key(k) {
                    m.insert(k.clone(), v.clone());
                }
            }
        }
        let mut s: PerformanceSettings = serde_json::from_value(merged).unwrap_or_default();
        s.plugin_memory = self.plugin_memory.clone();
        s
    }
}

/// Memory warnings and stops go to the notification centre from now on (called once it is managed).
pub fn attach_notifications(app: &App) {
    let state = app.state::<crate::app_state::AppState>();
    let handle = app.clone();
    state.performance.hub.attach(Box::new(move |notice| {
        crate::notification_centre::post(&handle, None, notice, None);
    }));
}

/// The caps of single plugins, by plugin id.
pub type PluginCaps = BTreeMap<String, u32>;

/// What `performance.json` holds.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct CapsFile {
    plugin_memory: PluginCaps,
}

/// The caps in `dir`, bounded: a file changed by hand cannot ask for what the Plugins page would refuse.
pub fn load_caps(dir: Option<&Path>) -> PluginCaps {
    let file: CapsFile = crate::config_store::ConfigStore::new(dir.map(Path::to_path_buf)).load(FILE, VERSION);
    let caps = file.plugin_memory.into_iter();
    caps.filter(|(id, _)| !id.is_empty() && id.len() <= MAX_PLUGIN_ID)
        .take(MAX_PLUGIN_CAPS)
        .map(|(id, mb)| (id, mb.clamp(section::MIN_PLUGIN_MB, section::MAX_PLUGIN_MB)))
        .collect()
}

pub fn save_caps(dir: &Path, caps: &PluginCaps) -> anyhow::Result<()> {
    let file = CapsFile {
        plugin_memory: caps.clone(),
    };
    Ok(crate::config_store::ConfigStore::new(Some(dir.to_path_buf())).save(FILE, VERSION, &file)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    pub(crate) fn temp(tag: &str) -> std::path::PathBuf {
        let d = crate::test_support::scratch_dir(&format!("performance-{tag}"));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn the_defaults_are_the_tested_budgets() {
        let d = PerformanceSettings::default();
        assert_eq!((d.store_cap_mb, d.import_budget_mb, d.query_budget_mb), (2048, 768, 300));
        assert!(!d.return_memory_at_once && d.allocator_background_threads);
    }

    #[test]
    fn a_missing_damaged_older_or_newer_file_gives_no_plugin_caps() {
        let d = temp("damaged");
        assert!(load_caps(None).is_empty() && load_caps(Some(&d)).is_empty());
        std::fs::write(d.join(FILE), "{ not json").unwrap();
        assert!(load_caps(Some(&d)).is_empty());
        assert!(!d.join(FILE).exists(), "kept aside");
        // Format 1 held only Low memory mode: not migrated (no compatibility before v1).
        std::fs::write(d.join(FILE), r#"{"version":1,"lowMemory":true}"#).unwrap();
        assert!(load_caps(Some(&d)).is_empty());
        std::fs::write(d.join(FILE), r#"{"version":9,"pluginMemory":{"p":300}}"#).unwrap();
        assert!(load_caps(Some(&d)).is_empty(), "a newer file is not trusted");
        assert!(save_caps(&d, &PluginCaps::new()).is_err() && d.join(FILE).exists(), "nor replaced");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn plugin_caps_changed_by_hand_are_bounded() {
        let d = temp("bounded");
        let mut caps = serde_json::Map::new();
        for i in 0..300 {
            caps.insert(format!("p{i:03}"), json!(1));
        }
        caps.insert(String::new(), json!(512));
        std::fs::write(d.join(FILE), json!({"version": 2, "pluginMemory": caps}).to_string()).unwrap();
        let caps = load_caps(Some(&d));
        assert_eq!(caps.len(), MAX_PLUGIN_CAPS);
        assert!(caps.values().all(|mb| *mb == section::MIN_PLUGIN_MB));
        assert!(!caps.contains_key(""));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn values_go_over_the_settings_and_keep_the_plugin_caps() {
        let mut s = PerformanceSettings::default();
        s.plugin_memory.insert("p".into(), 300);
        assert!(s.to_values().get("pluginMemory").is_none());
        let changed = s.with_values(&json!({"storeCapMb": 4096, "unknown": 1}));
        assert_eq!(changed.store_cap_mb, 4096);
        assert_eq!(changed.plugin_memory["p"], 300);
        let d = temp("save");
        save_caps(&d, &changed.plugin_memory).unwrap();
        assert_eq!(load_caps(Some(&d)), changed.plugin_memory);
        let _ = std::fs::remove_dir_all(&d);
    }
}
