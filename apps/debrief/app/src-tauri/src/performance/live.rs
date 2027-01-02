//! The running values of Settings ▸ Performance: read (or, on the first run, suggested and stored) when Debrief starts,
//! handed to the store worker's supervisor, the plugin processes and the AI launcher, and updated when the section
//! changes. Each process reads them at its next start (ADR 0031 §7).

use super::section::PerformanceSection;
use super::suggest::{probe, suggest};
use super::tuning;
use super::watch::MemoryHub;
use super::PerformanceSettings;
use crate::settings::{Store, PERFORMANCE_SECTION};
use crate::sync::lock;
use debrief_plugin_host::{Builtins, PluginLimits};
use debrief_store_client::{StoreWorker, WorkerLaunch};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

/// The bytes the open captures and documents may use: the setting, or (0) a quarter of this computer's memory.
fn documents_limit(s: &PerformanceSettings) -> u64 {
    match s.documents_memory_mb {
        0 => match sysinfo::System::new() {
            Ok(mut sys) => {
                sys.refresh_memory();
                debrief_budget::auto_limit(sys.total_memory())
            }
            Err(why) => {
                log::warn!("memory size unavailable (sysinfo): {why}; the documents limit is the smallest Auto limit");
                debrief_budget::auto_limit(0)
            }
        },
        mb => u64::from(mb) << 20,
    }
}

/// Managed through [`crate::app_state::AppState`].
pub struct Live {
    dir: Option<PathBuf>,
    cores: u32,
    settings: RwLock<PerformanceSettings>,
    pub hub: Arc<MemoryHub>,
    /// The memory the open captures and documents of every window share (`documents_memory_mb`).
    budget: Arc<debrief_budget::MemoryBudget>,
    worker: Mutex<Option<StoreWorker>>,
    plugins: Mutex<Option<Arc<Builtins>>>,
}

impl Live {
    /// The stored settings; `dir` holds the caps of single plugins. On the first run they are the values suggested for this computer, where
    /// `data_dir` is the folder that projects are kept in. They are stored, so that the settings show them.
    pub fn start(store: &Store, dir: Option<PathBuf>, data_dir: Option<&Path>) -> anyhow::Result<Arc<Live>> {
        let first_run = store.is_first(PERFORMANCE_SECTION);
        let settings = PerformanceSettings {
            plugin_memory: super::load_caps(dir.as_deref()),
            ..PerformanceSettings::default()
        };
        let live = Live::with(dir, settings, super::section::cores());
        store.register(Arc::new(PerformanceSection::new(live.clone())))?;
        if let (true, Some(data)) = (first_run, data_dir) {
            let env = probe(data);
            let suggested = suggest(&env, &live.settings());
            log::info!(TotalMb = env.total_memory_mb, Cores = env.cores, StoreCapMb = suggested.store_cap_mb; "First run: performance settings suggested for this computer");
            if let Err(e) = store.set(PERFORMANCE_SECTION, &suggested.to_values()) {
                log::warn!("The suggested performance settings could not be saved: {e}");
            }
        }
        Ok(live)
    }

    /// Fixed settings and cores (tests).
    pub fn with(dir: Option<PathBuf>, settings: PerformanceSettings, cores: u32) -> Arc<Live> {
        let budget = debrief_budget::MemoryBudget::new(documents_limit(&settings));
        Arc::new(Live {
            dir,
            cores,
            settings: RwLock::new(settings),
            hub: MemoryHub::new(),
            budget,
            worker: Mutex::new(None),
            plugins: Mutex::new(None),
        })
    }

    pub fn cores(&self) -> u32 {
        self.cores
    }

    /// The budget for open captures and documents, shared by every window.
    pub fn documents_budget(&self) -> Arc<debrief_budget::MemoryBudget> {
        self.budget.clone()
    }

    pub fn settings(&self) -> PerformanceSettings {
        self.settings.read().unwrap_or_else(|p| p.into_inner()).clone()
    }

    /// What the store worker starts with.
    pub fn worker_launch(&self) -> WorkerLaunch {
        tuning::worker_launch(&self.settings(), self.cores)
    }

    /// The limits of Debrief's plugin processes, with the hub's listener.
    pub fn plugin_limits(&self) -> PluginLimits {
        tuning::plugin_limits(&self.settings(), Some(self.hub.listener()))
    }

    /// The store worker to update after a change.
    pub fn attach_worker(&self, worker: StoreWorker) {
        *lock(&self.worker) = Some(worker);
    }

    /// Debrief's plugin processes: they get the limits now, and the hub their names.
    pub fn attach_plugins(&self, plugins: Arc<Builtins>) {
        plugins.set_limits(&self.plugin_limits());
        let names: HashMap<String, String> = plugins
            .processes()
            .iter()
            .map(|p| (p.id().to_string(), p.manifest().name.to_string()))
            .collect();
        self.hub.set_names(names);
        *lock(&self.plugins) = Some(plugins);
    }

    pub fn plugins(&self) -> Option<Arc<Builtins>> {
        lock(&self.plugins).clone()
    }

    pub fn worker(&self) -> Option<StoreWorker> {
        lock(&self.worker).clone()
    }

    /// New settings: every process gets them at its next start.
    pub fn apply(&self, s: &PerformanceSettings) {
        *self.settings.write().unwrap_or_else(|p| p.into_inner()) = s.clone();
        self.budget.set_limit(documents_limit(s));
        if let Some(w) = lock(&self.worker).as_ref() {
            w.set_launch(self.worker_launch());
        }
        if let Some(p) = lock(&self.plugins).as_ref() {
            p.set_limits(&self.plugin_limits());
        }
    }

    /// Sets (or with `None` removes) the memory cap of plugin `id`, saved and applied from its next start. Refused for
    /// a plugin Debrief does not have or a size outside the bounds every plugin gets.
    pub fn set_plugin_cap(&self, id: &str, mb: Option<u32>) -> Result<(), String> {
        let known = lock(&self.plugins).as_ref().is_some_and(|p| p.process(id).is_some());
        if !known {
            return Err(format!("there is no plugin \"{}\"", id.chars().take(80).collect::<String>()));
        }
        let (min, max) = (super::section::MIN_PLUGIN_MB, super::section::MAX_PLUGIN_MB);
        let mut s = self.settings();
        match mb {
            Some(m) if !(min..=max).contains(&m) => return Err(format!("a plugin's memory cap is {min} to {max} MB")),
            Some(m) => {
                if !s.plugin_memory.contains_key(id) && s.plugin_memory.len() >= super::MAX_PLUGIN_CAPS {
                    return Err("too many plugin caps; remove one first".into());
                }
                s.plugin_memory.insert(id.to_string(), m);
            }
            None => {
                s.plugin_memory.remove(id);
            }
        }
        if let Some(d) = &self.dir {
            super::save_caps(d, &s.plugin_memory).map_err(|e| format!("the cap could not be saved: {e:#}"))?;
        }
        self.apply(&s);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::performance::tests::temp;
    use debrief_plugin_api::manifest::Manifest;

    fn builtins(ids: &[&str]) -> Arc<Builtins> {
        let manifests: Vec<Manifest> = ids
            .iter()
            .map(|id| {
                serde_json::from_value(serde_json::json!({
                    "id": id, "name": format!("Name of {id}"), "version": "1.0.0", "protocol": debrief_plugin_api::PROTOCOL,
                    "permissions": [], "importers": [], "configParsers": [], "markerKinds": [], "annotators": [],
                    "transforms": [], "tools": [], "profileImporters": [], "documentImporters": []
                }))
                .unwrap()
            })
            .collect();
        Arc::new(Builtins::from_manifests(Path::new("/no/program"), manifests))
    }

    #[test]
    fn a_later_run_keeps_what_the_first_one_suggested_and_the_person_chose() {
        let d = temp("live-first");
        let store = || crate::test_support::settings_in(Some(&d));
        let kept = store();
        let first = Live::start(&kept, Some(d.clone()), Some(&d)).unwrap();
        kept.set(PERFORMANCE_SECTION, &serde_json::json!({ "queryThreads": 7 })).unwrap();
        let again = Live::start(&store(), Some(d.clone()), Some(&d)).unwrap();
        assert_eq!(again.settings(), first.settings());
        assert_eq!(again.settings().query_threads, 7);
        let without = Live::start(&crate::test_support::settings_in(None), None, Some(&d)).unwrap();
        assert_eq!(
            without.settings(),
            PerformanceSettings::default(),
            "nothing is kept, as in safe mode: the defaults"
        );
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn another_setting_that_is_stored_does_not_keep_the_suggestions_away() {
        let d = temp("live-other-first");
        let store = || crate::test_support::settings_in(Some(&d));
        store()
            .set(crate::window_prefs::WINDOW_SECTION, &serde_json::json!({ "startMinimized": true }))
            .unwrap();
        let kept = store();
        assert!(kept.is_first(PERFORMANCE_SECTION) && !kept.is_first(crate::window_prefs::WINDOW_SECTION));
        drop(Live::start(&kept, Some(d.clone()), Some(&d)).unwrap());
        assert!(!store().is_first(PERFORMANCE_SECTION), "they are stored");
        paddock_env::remove_tree(&d).unwrap();
    }

    /// MEM-2: the memory for open captures and documents follows the setting, live; 0 is a quarter of the computer's memory.
    #[test]
    fn the_memory_for_open_documents_follows_the_setting_and_auto_is_a_quarter_of_the_memory() {
        let mut s = PerformanceSettings {
            documents_memory_mb: 256,
            ..PerformanceSettings::default()
        };
        let live = Live::with(None, s.clone(), 4);
        assert_eq!(live.documents_budget().limit(), 256 << 20);
        s.documents_memory_mb = 0;
        live.apply(&s);
        let auto = live.documents_budget().limit();
        assert!((debrief_budget::AUTO_MIN..=debrief_budget::AUTO_MAX).contains(&auto), "{auto}");
        s.documents_memory_mb = 2048;
        live.apply(&s);
        assert_eq!(live.documents_budget().limit(), 2048 << 20);
        assert_eq!(PerformanceSettings::default().documents_memory_mb, 0, "the default is Auto");
    }

    #[test]
    fn a_change_reaches_the_plugins_and_names_reach_the_hub() {
        let live = Live::with(None, PerformanceSettings::default(), 8);
        let plugins = builtins(&["p.one", "p.two"]);
        live.attach_plugins(plugins.clone());
        assert_eq!(plugins.process("p.one").unwrap().memory_cap(), 1 << 30);
        live.apply(&PerformanceSettings {
            plugin_memory_mb: 768,
            plugin_cpu_percent: 30,
            ..PerformanceSettings::default()
        });
        let p = plugins.process("p.two").unwrap();
        assert_eq!((p.memory_cap(), p.sandbox().cpu_rate_percent), (768 << 20, Some(30)));
        assert_eq!(live.worker_launch().memory_cap, Some(2 << 30));
        live.hub.hear(
            "plugin \"p.one\"",
            debrief_ipc::memory_watch::MemoryEvent::Ended(debrief_ipc::memory_watch::MemoryUse {
                used: 1,
                peak: 1,
                limit: 2,
            }),
        );
        assert_eq!(live.hub.seen().len(), 1);
    }

    #[test]
    fn plugin_caps_are_validated_saved_and_applied() {
        let d = temp("live-caps");
        let live = Live::with(Some(d.clone()), PerformanceSettings::default(), 8);
        assert!(live.set_plugin_cap("p.one", Some(512)).is_err(), "no plugins attached yet");
        let plugins = builtins(&["p.one"]);
        live.attach_plugins(plugins.clone());
        assert!(live.set_plugin_cap("p.unknown", Some(512)).unwrap_err().contains("no plugin"));
        assert!(live.set_plugin_cap("p.one", Some(10)).unwrap_err().contains("64 to 4096"));
        live.set_plugin_cap("p.one", Some(512)).unwrap();
        assert_eq!(plugins.process("p.one").unwrap().memory_cap(), 512 << 20);
        assert_eq!(super::super::load_caps(Some(&d))["p.one"], 512);
        live.set_plugin_cap("p.one", None).unwrap();
        assert_eq!(plugins.process("p.one").unwrap().memory_cap(), 1 << 30);
        assert!(super::super::load_caps(Some(&d)).is_empty());
        let _ = std::fs::remove_dir_all(&d);
    }
}
