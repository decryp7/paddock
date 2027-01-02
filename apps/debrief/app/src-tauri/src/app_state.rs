//! App-wide state shared by every window (configuration folders, safe mode, which plugins are enabled, the
//! plugin processes, the store worker) and the factory that gives each new window its own store and host.

use crate::engine::{Engine, Host, StoreHost};
use crate::performance::live::Live;
use crate::profile::{load_profile, ProfileDoc};
use crate::settings::{PluginsSection, Store};
use crate::windows::{WindowFactory, WindowState};
use debrief_core::settings::Configurable;
use debrief_plugin_host::Builtins;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// One per app.
#[derive(Clone)]
pub struct AppState {
    pub(crate) profile_dir: Option<PathBuf>,
    /// The app's configuration folder (plugin and app settings).
    pub(crate) config_dir: Option<PathBuf>,
    pub(crate) safe_mode: bool,
    /// Debrief's sections in the program's settings.
    pub(crate) settings: Arc<Store>,
    /// Plugins the user turned off (read once: changes need a restart).
    disabled: Arc<Vec<String>>,
    /// The built-in plugins, each in its own process (ADR 0017), shared by every window: a running process
    /// monitor is the same in every window. None in safe mode. Installed third-party plugins are among them.
    pub(crate) plugins: Arc<Builtins>,
    /// Installed third-party plugins (ADR 0027): the install folder, the trust settings and what was loaded.
    pub(crate) installed: Arc<crate::plugin_packages::Installed>,
    /// Where every window's store is made and opened (the store worker).
    pub(crate) stores: Arc<dyn StoreHost>,
    /// The folder of scratch stores (`<data>/stores`).
    pub(crate) store_root: PathBuf,
    /// Keeps a private scratch folder alive when there is no data folder (see [`store_root`]).
    _store_scratch: Option<Arc<tempfile::TempDir>>,
    /// The parser library (ADR 0026), shared by every window.
    pub(crate) parsers: Arc<crate::parsers::ParserLibrary>,
    /// Settings ▸ Performance as the processes get it, and what their memory watchers report (ADR 0031).
    pub(crate) performance: Arc<Live>,
}

/// The folder of scratch stores: `<data>/stores`, or, without a data folder, a fresh private folder (random name, owner
/// only, created atomically) that is removed when the returned guard is dropped. Never a fixed name in the shared temp folder.
pub(crate) fn store_root(data: Option<&Path>) -> anyhow::Result<(PathBuf, Option<Arc<tempfile::TempDir>>)> {
    match data {
        Some(d) => Ok((d.join("stores"), None)),
        None => {
            let dir = debrief_ipc::scratch::private_tempdir("debrief-stores-").map_err(|e| {
                anyhow::anyhow!("cannot make a private folder for the scratch stores: {e}. Check the free disk space and the rights on the temp folder, then restart Debrief")
            })?;
            Ok((dir.path().to_path_buf(), Some(Arc::new(dir))))
        }
    }
}

/// The folder for the notes about unfinished files, which Debrief and its store worker share.
pub(crate) fn part_notes(data: Option<&Path>, store_root: &Path) -> PathBuf {
    data.unwrap_or(store_root).join(debrief_core::overwrite::PART_NOTES)
}

/// The configuration folder, which holds the folder of the profiles.
fn config_dir(profile_dir: Option<&Path>) -> Option<PathBuf> {
    profile_dir.and_then(Path::parent).map(Path::to_owned)
}

/// What the settings say about the plugins and the processes of this run.
pub struct Chosen {
    settings: Arc<Store>,
    /// Plugins that are off.
    disabled: Vec<String>,
    performance: Arc<Live>,
}

impl Chosen {
    /// Adds the sections "Performance" and "Plugins" and reads them. On the first run the values suggested for this computer hold, if
    /// `data_dir` is given: the folder that projects are kept in.
    pub fn read(
        settings: Arc<Store>,
        plugins: &Builtins,
        safe_mode: bool,
        config_dir: Option<PathBuf>,
        data_dir: Option<&Path>,
    ) -> anyhow::Result<Chosen> {
        let performance = Live::start(&settings, config_dir, data_dir)?;
        let switches = plugins.plugins().into_iter();
        let switches = switches.map(|p| (p.id().to_owned(), p.name().to_owned(), p.version().to_owned()));
        let section = Arc::new(PluginsSection::new(switches.collect(), safe_mode));
        settings.register(section.clone())?;
        let disabled = section.off(&settings.values(&section.settings_section()));
        Ok(Chosen {
            settings,
            disabled,
            performance,
        })
    }
}

impl AppState {
    /// The app's state: plugin processes (with the third-party plugins installed below `plugins_dir`, loaded unless
    /// in safe mode) and the store worker (both start on first use).
    pub fn new(
        profile_dir: Option<PathBuf>,
        data_dir: Option<PathBuf>,
        lib_dir: Option<PathBuf>,
        plugins_dir: Option<PathBuf>,
        safe_mode: bool,
        settings: Arc<Store>,
    ) -> anyhow::Result<AppState> {
        let mut plugins = if safe_mode {
            Builtins::none()
        } else {
            Builtins::load(&debrief_plugin_host::builtins::default_binary())
        };
        let installed = crate::plugin_packages::Installed::load(plugins_dir, safe_mode, &mut plugins);
        let chosen = Chosen::read(
            settings,
            &plugins,
            safe_mode,
            config_dir(profile_dir.as_deref()),
            data_dir.as_deref(),
        )?;
        let (root, scratch) = store_root(data_dir.as_deref())?;
        let stores = crate::engine::WorkerHost::new(
            chosen.disabled.clone(),
            safe_mode,
            lib_dir,
            part_notes(data_dir.as_deref(), &root),
            installed.for_store_worker(),
            chosen.performance.worker_launch(),
            Some(chosen.performance.hub.listener()),
        )?;
        chosen.performance.attach_worker(stores.worker());
        let plugins = Arc::new(plugins);
        chosen.performance.attach_plugins(plugins.clone());
        let mut state = AppState::with(profile_dir, safe_mode, plugins, Arc::new(stores), root, chosen);
        state._store_scratch = scratch;
        state.installed = Arc::new(installed);
        Ok(state)
    }

    /// The state with the given plugins and store host.
    pub fn with(
        profile_dir: Option<PathBuf>,
        safe_mode: bool,
        plugins: Arc<Builtins>,
        stores: Arc<dyn StoreHost>,
        store_root: PathBuf,
        chosen: Chosen,
    ) -> AppState {
        let config_dir = config_dir(profile_dir.as_deref());
        let parsers = crate::parsers::ParserLibrary::load(crate::parsers::parser_dir(config_dir.as_deref()).as_deref());
        AppState {
            profile_dir,
            config_dir,
            safe_mode,
            settings: chosen.settings,
            disabled: Arc::new(chosen.disabled),
            plugins,
            installed: Arc::new(crate::plugin_packages::Installed::none()),
            stores,
            store_root,
            _store_scratch: None,
            parsers: Arc::new(parsers),
            performance: chosen.performance,
        }
    }

    /// A new window: its own plugin registry (crash health is per window; the plugin processes are shared) with
    /// the saved profile (the default in safe mode, where no plugin is installed), and its store slot (the store
    /// is made on first use).
    pub fn new_window(&self, label: &str) -> anyhow::Result<WindowState> {
        let registry = crate::plugin_config::install(self.plugins.plugins(), self.safe_mode, &self.disabled)?;
        let (profile, doc) = if self.safe_mode {
            ProfileDoc::builtin()
        } else {
            load_profile(self.profile_dir.as_ref(), &registry)
        };
        let budget = self.performance.documents_budget();
        let profiling = crate::profiling::ProfilingSlot::from_registry_within(&registry, Some(budget.clone()));
        let dumps = crate::dumps::DumpsSlot::from_registry_within(&registry, Some(budget));
        let host = Host::new(registry, profile.clone())?;
        let engine = Engine::new(self.stores.clone(), self.store_root.clone(), label, profile);
        engine.set_parsers(self.parsers.setup());
        let mut state = WindowState::new(label, engine, host, doc);
        state.profiling = profiling;
        state.dumps = dumps;
        state.names = crate::names::WindowNames::open(self.config_dir.as_ref().map(|d| d.join(crate::names::BOOK_FILE)));
        Ok(state)
    }

    /// The factory for [`crate::windows::Windows`].
    pub fn factory(&self) -> WindowFactory {
        let shared = self.clone();
        Box::new(move |label| shared.new_window(label))
    }
}

#[cfg(test)]
mod store_root_tests {
    use super::*;

    #[test]
    fn the_scratch_stores_live_under_the_data_folder() {
        let data = tempfile::tempdir().unwrap();
        let (root, guard) = store_root(Some(data.path())).unwrap();
        assert_eq!(root, data.path().join("stores"));
        assert!(guard.is_none());
    }

    /// Without a data folder the stores go to a fresh private folder, never a fixed name in the shared temp folder that
    /// another local user could have planted.
    #[test]
    fn without_a_data_folder_the_scratch_stores_get_a_private_folder_that_goes_with_the_state() {
        let (a, ga) = store_root(None).unwrap();
        let (b, _gb) = store_root(None).unwrap();
        assert_ne!(a, b, "no predictable name");
        assert!(a.is_dir());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&a).unwrap().permissions().mode() & 0o777, 0o700);
        }
        drop(ga);
        assert!(!a.exists(), "removed when the state is dropped");
    }
}
