//! Debrief's settings: its own sections, its plugins' sections, and how their values take effect.
//!
//! What a setting is, its file and every change are `paddock-settings`' matter, and the kit shows them. Debrief describes its sections with the
//! types that its plugins use too ([`debrief_core::settings`]). [`Joined`] is the one way from there into the settings, so every change is
//! recorded there, whoever made it.

use crate::app::App;
use crate::window_prefs::{SharedPrefs, WindowSection};
use crate::windows::Windows;
use debrief_core::plugin::PluginStatus;
use debrief_core::settings::{sanitize, Configurable, PluginSettings, SettingsSection, ValidValues};
use serde_json::Value;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub use crate::builtin_sections::*;
pub use paddock_settings::{SetResult, Settings};

/// Id of the AI assistant's section.
pub const AI_SECTION: &str = "ai";
/// Default debounce of live tail (file change bursts are merged within it).
pub const DEFAULT_LIVE_TAIL_DEBOUNCE: Duration = Duration::from_millis(750);
/// Most changed keys named in one `settings.changed` event.
const MAX_LOGGED_KEYS: usize = 12;

/// The plugin with this id as it is now; its state changes while Debrief runs.
type Now = Arc<dyn Fn(&str) -> Option<PluginSettings> + Send + Sync>;

/// Debrief's sections in the program's settings. One per app.
pub struct Store {
    all: Arc<Settings>,
    /// What the section "Window & tray" says now.
    pub prefs: SharedPrefs,
    /// Plugins whose stored values wait for [`Store::apply_waiting`].
    waiting: Mutex<Vec<Arc<Joined>>>,
}

impl Store {
    /// Joins the sections that need nothing else of Debrief.
    pub fn new(all: Arc<Settings>) -> anyhow::Result<Store> {
        if let (Some(path), Some(problem)) = (all.path(), all.problem()) {
            crate::config_store::tell_later(path, &problem.message);
        }
        let store = Store {
            all,
            prefs: SharedPrefs::default(),
            waiting: Mutex::default(),
        };
        store.register(Arc::new(WindowSection {
            prefs: store.prefs.clone(),
        }))?;
        store.register(Arc::new(DiagnosticsSection))?;
        store.register(Arc::new(WorkspaceSection))?;
        Ok(store)
    }

    /// Adds a section of Debrief's own, and puts its stored values into effect.
    pub fn register(&self, own: Arc<dyn Configurable>) -> anyhow::Result<()> {
        let section = own.settings_section();
        self.all.register(Arc::new(Joined::new(section, Owner::Debrief(own))?))?;
        Ok(())
    }

    /// Adds the sections of these plugins. Talking to a plugin starts its process, so their values wait for [`Store::apply_waiting`].
    fn register_plugins(&self, plugins: Vec<PluginSettings>, now: &Now) {
        for plugin in plugins {
            let id = plugin.plugin.id.clone();
            let mut section = plugin.configurable.settings_section();
            if let Some(note) = plugin.note() {
                section.description = format!("{note} {}", section.description).trim_end().into();
            }
            let joined = Joined::new(section, Owner::Plugin(Box::new(plugin), now.clone())).map(Arc::new);
            let joined = joined.and_then(|joined| {
                self.all.register(joined.clone())?;
                Ok(joined)
            });
            match joined {
                Ok(joined) => crate::sync::lock(&self.waiting).push(joined),
                Err(e) => log::warn!(Plugin = id.as_str(); "The plugin's settings are not shown: {e}"),
            }
        }
    }

    /// Puts the plugins' stored values into effect, unless a change was faster.
    fn apply_waiting(&self) {
        let waiting = std::mem::take(&mut *crate::sync::lock(&self.waiting));
        for joined in waiting {
            joined.apply_stored();
        }
    }

    /// The values of `section` now; its defaults when it isn't registered.
    pub fn values(&self, section: &SettingsSection) -> ValidValues {
        let values = self.all.values(&section.id).map_or(Value::Null, |values| values.to_json());
        sanitize(section, &values).0
    }

    /// Changes values of a section; a key that is left out keeps its value. The error is for the person.
    pub fn set(&self, section: &str, values: &Value) -> Result<SetResult, String> {
        self.all.set(section, values).map_err(|e| e.to_string())
    }

    /// Whether Debrief runs here for the first time: its settings are kept in a file, and there is none yet.
    pub fn is_first_run(&self) -> bool {
        self.all.path().is_some_and(|path| match path.try_exists() {
            Ok(there) => !there,
            Err(e) => {
                log::warn!("Whether Debrief ran here before is not known: {e}");
                false
            }
        })
    }

    #[cfg(test)]
    pub fn all(&self) -> &Settings {
        &self.all
    }
}

/// Who describes a section and follows its values.
enum Owner {
    Debrief(Arc<dyn Configurable>),
    Plugin(Box<PluginSettings>, Now),
}

/// The values that were given to the owner last.
#[derive(Default)]
struct Given {
    values: Option<ValidValues>,
    /// They are stored ones that a plugin has not got yet.
    waits: bool,
}

/// A section of Debrief's or of a plugin's as `paddock-settings` takes it.
struct Joined {
    section: SettingsSection,
    shared: paddock_settings::SettingsSection,
    owner: Owner,
    given: Mutex<Given>,
}

impl Joined {
    fn new(section: SettingsSection, owner: Owner) -> anyhow::Result<Joined> {
        Ok(Joined {
            shared: shared(&section)?,
            section,
            owner,
            given: Mutex::default(),
        })
    }

    fn apply_stored(&self) {
        let mut given = crate::sync::lock(&self.given);
        if !std::mem::take(&mut given.waits) {
            return;
        }
        let Some(values) = &given.values else { return };
        if let Err(e) = self.owner.change(values) {
            log::warn!(Section = self.section.id.as_str(); "Could not apply settings: {e:#}");
        }
    }
}

impl Owner {
    /// A plugin that doesn't run refuses, and says why.
    fn change(&self, values: &ValidValues) -> anyhow::Result<()> {
        match self {
            Owner::Debrief(own) => own.apply_settings(values),
            Owner::Plugin(plugin, now) => match now(&plugin.plugin.id) {
                Some(plugin) => plugin.apply(values),
                None => plugin.apply(values),
            },
        }
    }
}

impl paddock_settings::Configurable for Joined {
    fn section(&self) -> paddock_settings::SettingsSection {
        self.shared.clone()
    }

    fn apply(&self, values: &paddock_settings::ValidValues) -> Result<(), paddock_settings::ApplyError> {
        let values = sanitize(&self.section, &values.to_json()).0;
        let mut given = crate::sync::lock(&self.given);
        let before = given.values.clone();
        let done = match (&before, &self.owner) {
            (None, Owner::Plugin(plugin, _)) => {
                given.waits = plugin.plugin.status == PluginStatus::Active;
                Ok(())
            }
            _ => self.owner.change(&values),
        };
        // The stored values count when they are refused too: the person sees them.
        if done.is_ok() || before.is_none() {
            given.values = Some(values.clone());
        }
        done.map_err(|e| format!("{e:#}"))?;
        if let Some(before) = before {
            given.waits = false;
            changed(&self.section, &before, &values);
        }
        Ok(())
    }
}

/// Records a change: the section and the names of the changed keys, never their values (a value may be a secret or a path).
fn changed(section: &SettingsSection, before: &ValidValues, now: &ValidValues) {
    let keys = section.fields.iter().map(|f| f.key.as_str());
    let keys = keys.filter(|key| before.get(key) != now.get(key));
    let keys: Vec<&str> = keys.take(MAX_LOGGED_KEYS).collect();
    crate::activity::domain_event("settings.changed", None, &[("Section", &section.id), ("Fields", &keys.join(","))]);
}

/// The one way from a section in the plugins' form to the shared one. Both write a field the same way.
fn shared(section: &SettingsSection) -> anyhow::Result<paddock_settings::SettingsSection> {
    use paddock_settings::{SectionOwner, SettingsSection as Shared};
    let mut shared = Shared::new(&section.id, &section.title, SectionOwner::App).describe(&section.description);
    shared.fields = serde_json::from_value(serde_json::to_value(&section.fields)?)?;
    Ok(shared)
}

// ---- in the app ----

/// Adds the plugins' sections. The stored values go to the plugins on a thread of their own, because that starts their processes, and the
/// first window must not wait for it (Paddock rule 10).
pub fn init(app: &App) {
    init_with(app, |apply| {
        if let Err(e) = std::thread::Builder::new().name("settings-apply".into()).spawn(apply) {
            log::warn!("Could not apply the stored settings in the background: {e}");
        }
    });
}

/// [`init`] with the stored values applied by `run` (tests run it by hand).
fn init_with(app: &App, run: impl FnOnce(Box<dyn FnOnce() + Send>)) {
    let windows = app.state::<Arc<Windows>>().clone();
    // Every window has the same plugins (one factory); any window can tell. Each has its own registry, which answers at once.
    let all = move || windows.any().map_or_else(Vec::new, |window| window.host.registry.plugin_settings());
    let plugins = all();
    let now: Now = Arc::new(move |id| all().into_iter().find(|p| p.plugin.id == id));
    store(app).register_plugins(plugins, &now);
    let app = app.clone();
    run(Box::new(move || store(&app).apply_waiting()));
}

/// The live tail debounce chosen in the settings.
pub fn live_tail_debounce(app: &App) -> Duration {
    let values = store(app).values(&WorkspaceSection.settings_section());
    values.duration(LIVE_TAIL_DEBOUNCE).unwrap_or(DEFAULT_LIVE_TAIL_DEBOUNCE)
}

/// Adds the section of a part of Debrief, and puts its stored values into effect.
pub fn register(app: &App, own: Arc<dyn Configurable>) -> anyhow::Result<()> {
    store(app).register(own)
}

/// Debrief's settings.
pub fn store(app: &App) -> &Store {
    app.state::<Arc<Store>>()
}

#[cfg(test)]
mod tests;
