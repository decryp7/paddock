use super::*;
use crate::test_support::settings_in;
use debrief_core::guard::QUARANTINE_AFTER;
use debrief_core::settings::{EnumOption, FieldKind, SectionOwner, SettingField};
use debrief_core::{Plugin, PluginRegistry, Workspace};
use serde_json::json;
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::MutexGuard;

const WINDOWS: &str = "net.decryptology.windows";
const WEB: &str = "net.decryptology.web";

struct Temp(crate::test_support::TempDir);

impl Temp {
    fn new(tag: &str) -> Temp {
        Temp(crate::test_support::TempDir::new(&format!("settings-{tag}")))
    }

    fn with(tag: &str, sections: Value) -> Temp {
        let t = Temp::new(tag);
        let text = json!({ "version": 1, "sections": sections }).to_string();
        std::fs::write(t.path().join(paddock_settings::FILE_NAME), text).unwrap();
        t
    }

    fn path(&self) -> &Path {
        &self.0 .0
    }

    fn sections(&self) -> Value {
        let text = std::fs::read_to_string(self.path().join(paddock_settings::FILE_NAME)).unwrap();
        serde_json::from_str::<Value>(&text).unwrap()["sections"].clone()
    }
}

type Apply = fn(&ValidValues) -> anyhow::Result<()>;

/// A plugin, and its settings if it has any.
struct Stand {
    id: &'static str,
    settings: Option<(fn() -> SettingsSection, Apply)>,
}

struct StandSettings(fn() -> SettingsSection, Apply);

impl Configurable for StandSettings {
    fn settings_section(&self) -> SettingsSection {
        (self.0)()
    }

    fn apply_settings(&self, values: &ValidValues) -> anyhow::Result<()> {
        (self.1)(values)
    }
}

impl Plugin for Stand {
    fn id(&self) -> &str {
        self.id
    }

    fn name(&self) -> &str {
        self.id
    }

    fn version(&self) -> &str {
        "1"
    }

    fn register(&self, _: &mut PluginRegistry) -> anyhow::Result<()> {
        Ok(())
    }

    fn configurable(&self) -> Option<Arc<dyn Configurable>> {
        let (section, apply) = self.settings?;
        Some(Arc::new(StandSettings(section, apply)))
    }
}

/// Its settings take every number up to 20, and it panics on 13.
fn fragile(id: &'static str) -> Stand {
    let section = || SettingsSection::new("x", "Fragile", SectionOwner::Core).field(SettingField::new("n", "N", int(0, 20, None), 1));
    let apply: Apply = |values| match values.int("n") {
        Some(13) => panic!("unlucky"),
        _ => Ok(()),
    };
    Stand {
        id,
        settings: Some((section, apply)),
    }
}

/// What the stand-in for the Windows plugin was given last.
static RELOG_MS: AtomicU64 = AtomicU64::new(0);
static RELOG_CALLS: AtomicUsize = AtomicUsize::new(0);

fn windows() -> Stand {
    let section = || {
        let kind = FieldKind::Duration {
            min_ms: 5_000,
            max_ms: 3_600_000,
        };
        SettingsSection::new("windows", "Windows diagnostics", SectionOwner::Core).field(SettingField::new(
            "relogTimeout",
            "relog timeout",
            kind,
            120_000,
        ))
    };
    let apply: Apply = |values| {
        let given = values.duration("relogTimeout").unwrap();
        RELOG_MS.store(given.as_millis() as u64, Ordering::SeqCst);
        RELOG_CALLS.fetch_add(1, Ordering::SeqCst);
        Ok(())
    };
    Stand {
        id: WINDOWS,
        settings: Some((section, apply)),
    }
}

/// Tests that use the process-wide values of the Windows stand-in run one at a time.
fn serial() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    crate::sync::lock(&LOCK)
}

/// Debrief's settings with the sections of these plugins; the workspace has their registry.
fn with_plugins(config: Option<&Path>, plugins: &[Stand], disabled: &[&str]) -> (Store, Arc<Workspace>) {
    let mut registry = PluginRegistry::empty();
    registry.disable(disabled.iter().map(|id| id.to_string()));
    for plugin in plugins {
        registry.install(plugin).unwrap();
    }
    let workspace = Arc::new(Workspace::with_registry(debrief_core::Profile::default_profile(), registry).unwrap());
    let store = settings_in(config);
    let asked = workspace.clone();
    let now: Now = Arc::new(move |id| asked.plugin_settings().into_iter().find(|p| p.plugin.id == id));
    store.register_plugins(workspace.plugin_settings(), &now);
    (store, workspace)
}

fn view(store: &Store, id: &str) -> Option<paddock_settings::SectionView> {
    store.all().overview().sections.into_iter().find(|s| s.section.id == id)
}

#[test]
fn a_section_reaches_the_shared_settings_with_every_kind_of_field() {
    let kinds = [
        (FieldKind::Bool, json!(true)),
        (int(0, 9, Some("days")), json!(3)),
        (
            FieldKind::Float {
                min: 0.0,
                max: 1.0,
                step: 0.5,
                unit: None,
            },
            json!(0.5),
        ),
        (
            FieldKind::Text {
                max_len: 9,
                pattern: Some("[a-z]+".into()),
            },
            json!("abc"),
        ),
        (
            FieldKind::Enum {
                options: vec![EnumOption::new("a", "A")],
            },
            json!("a"),
        ),
        (FieldKind::Path { dir: true }, json!("")),
        (FieldKind::Duration { min_ms: 1, max_ms: 9 }, json!(5)),
        (
            FieldKind::Size {
                min_bytes: 1,
                max_bytes: 9,
            },
            json!(5),
        ),
        (FieldKind::StringList { max_items: 2 }, json!(["x"])),
    ];
    let mut section = SettingsSection::new("s", "Title", SectionOwner::Core).describe("What it is for");
    for (i, (kind, default)) in kinds.into_iter().enumerate() {
        let field = SettingField::new(format!("f{i}"), format!("Field {i}"), kind, default);
        section = section.field(field.describe("Help").needs_restart().as_advanced());
    }
    let shared = shared(&section).unwrap();
    shared.check().unwrap();
    assert_eq!((shared.id.as_str(), shared.title.as_str()), ("s", "Title"));
    assert_eq!(shared.description, "What it is for");
    assert_eq!(shared.fields.len(), 9);
    for (theirs, ours) in shared.fields.iter().zip(&section.fields) {
        assert_eq!(theirs.key, ours.key);
        assert_eq!(theirs.default, ours.default);
        assert!(theirs.restart_required && theirs.advanced && theirs.description == "Help");
    }
}

#[test]
fn a_change_is_checked_and_holds_and_is_kept_with_what_others_stored() {
    let t = Temp::with("set", json!({ "uninstalled.plugin": { "x": 1 } }));
    let store = settings_in(Some(t.path()));
    let debounce = |store: &Store| store.values(&WorkspaceSection.settings_section()).duration(LIVE_TAIL_DEBOUNCE);
    assert_eq!(debounce(&store), Some(DEFAULT_LIVE_TAIL_DEBOUNCE));
    let refused = store.set(WORKSPACE_SECTION, &json!({ "liveTailDebounce": 5 })).unwrap();
    assert!(!refused.applied);
    assert_eq!(refused.errors[0].key, "liveTailDebounce");
    assert_eq!(debounce(&store), Some(DEFAULT_LIVE_TAIL_DEBOUNCE));
    assert!(store.set(WORKSPACE_SECTION, &json!({ "liveTailDebounce": 2000 })).unwrap().applied);
    assert_eq!(debounce(&store), Some(Duration::from_secs(2)));
    assert_eq!(t.sections()["workspace"], json!({ "liveTailDebounce": 2000 }));
    assert_eq!(t.sections()["uninstalled.plugin"], json!({ "x": 1 }));
    assert_eq!(
        debounce(&settings_in(Some(t.path()))),
        Some(Duration::from_secs(2)),
        "the next start"
    );
    assert!(store.set("nope", &json!({})).unwrap_err().contains("nope"));
}

#[test]
fn a_damaged_settings_file_is_kept_aside_and_the_user_is_told() {
    let t = Temp::new("damaged");
    std::fs::write(t.path().join(paddock_settings::FILE_NAME), "{ nope").unwrap();
    let _store = settings_in(Some(t.path()));
    let told = crate::config_store::take_troubles(t.path());
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].path.ends_with(paddock_settings::FILE_NAME));
    let kept = std::fs::read_dir(t.path()).unwrap().count();
    assert_eq!(kept, 1, "the damaged file under another name");
}

#[test]
fn the_diagnostics_settings_are_the_sections_defaults_and_take_its_limits() {
    let section = DiagnosticsSection.settings_section();
    assert_eq!(
        diagnostics_from(&section.defaults()).unwrap(),
        crate::diagnostics::DiagnosticsSettings::default()
    );
    let values = json!({ "snapshotsMaxCount": 20, "snapshotsEnabled": false, "activityDetail": "detailed" });
    let store = settings_in(None);
    assert!(store.set(DIAGNOSTICS_SECTION, &values).unwrap().applied);
    let now = diagnostics_from(&store.values(&section)).unwrap();
    assert_eq!((now.snapshots.max_count, now.snapshots.enabled), (20, false));
    assert_eq!(now.activity.detail, crate::activity::Detail::Detailed);
    let wrong = store.set(
        DIAGNOSTICS_SECTION,
        &json!({ "snapshotsMaxCount": 0, "activityDetail": "everything" }),
    );
    let keys: Vec<String> = wrong.unwrap().errors.into_iter().map(|e| e.key).collect();
    assert_eq!(keys, ["activityDetail", "snapshotsMaxCount"]);
}

#[test]
fn stored_values_reach_a_plugin_later_and_a_change_goes_before_them() {
    let _serial = serial();
    let t = Temp::with(
        "plugins",
        json!({ WINDOWS: { "relogTimeout": 60_000 }, "t.fragile": { "n": "bad" } }),
    );
    RELOG_CALLS.store(0, Ordering::SeqCst);
    let (store, _) = with_plugins(Some(t.path()), &[windows(), fragile("t.fragile")], &[]);
    assert_eq!(
        RELOG_CALLS.load(Ordering::SeqCst),
        0,
        "nothing talks to a plugin while Debrief starts"
    );
    assert_eq!(view(&store, WINDOWS).unwrap().values["relogTimeout"], 60_000);
    assert_eq!(
        view(&store, "t.fragile").unwrap().values["n"],
        1,
        "a wrong stored value is its default"
    );
    store.apply_waiting();
    assert_eq!((RELOG_MS.load(Ordering::SeqCst), RELOG_CALLS.load(Ordering::SeqCst)), (60_000, 1));

    let (store, _) = with_plugins(Some(t.path()), &[windows()], &[]);
    assert!(store.set(WINDOWS, &json!({ "relogTimeout": 300_000 })).unwrap().applied);
    store.apply_waiting();
    assert_eq!(
        RELOG_MS.load(Ordering::SeqCst),
        300_000,
        "the older value does not come after the change"
    );
    assert_eq!(t.sections()[WINDOWS], json!({ "relogTimeout": 300_000 }));
}

#[test]
fn a_plugin_that_crashes_is_contained_and_its_settings_wait_until_it_is_allowed_again() {
    let _serial = serial();
    let t = Temp::with("crash", json!({ "t.fragile": { "n": 13 } }));
    let (store, workspace) = with_plugins(Some(t.path()), &[fragile("t.fragile")], &[]);
    store.apply_waiting();
    let set = |n: i64| store.set("t.fragile", &json!({ "n": n }));
    assert!(set(2).unwrap().applied, "one crash at the start stops nothing");
    for _ in 0..QUARANTINE_AFTER {
        let refused = set(13).unwrap_err();
        if workspace.plugins()[0].status == PluginStatus::Quarantined {
            break;
        }
        assert!(refused.contains("unlucky"), "{refused}");
    }
    assert_eq!(workspace.plugins()[0].status, PluginStatus::Quarantined);
    assert!(set(3).unwrap_err().contains("repeated crashes"));
    assert_eq!(t.sections()["t.fragile"], json!({ "n": 2 }), "nothing that crashed is stored");
    workspace.reset_plugin("t.fragile");
    assert!(set(3).unwrap().applied);
}

#[test]
fn a_plugin_that_is_off_shows_its_settings_and_refuses_a_change() {
    let _serial = serial();
    let t = Temp::with("disabled", json!({ WINDOWS: { "relogTimeout": 60_000 } }));
    RELOG_CALLS.store(0, Ordering::SeqCst);
    let (store, _) = with_plugins(Some(t.path()), &[windows()], &[WINDOWS]);
    store.apply_waiting();
    let shown = view(&store, WINDOWS).unwrap();
    assert!(shown.section.description.starts_with("This plugin is disabled."), "{shown:?}");
    assert_eq!(shown.values["relogTimeout"], 60_000);
    let refused = store.set(WINDOWS, &json!({ "relogTimeout": 70_000 })).unwrap_err();
    assert!(refused.contains("disabled"), "{refused}");
    assert_eq!(t.sections()[WINDOWS], json!({ "relogTimeout": 60_000 }));
    assert_eq!(RELOG_CALLS.load(Ordering::SeqCst), 0);
}

#[test]
fn a_plugin_with_the_name_of_a_section_of_debrief_is_left_out() {
    let (store, _) = with_plugins(None, &[fragile(WORKSPACE_SECTION)], &[]);
    assert_eq!(view(&store, WORKSPACE_SECTION).unwrap().section.title, "Live tail");
    let sections = store.all().sections();
    assert_eq!(sections.iter().filter(|s| s.id == WORKSPACE_SECTION).count(), 1);
}

#[test]
fn a_part_of_debrief_adds_its_section_once_and_with_a_right_schema() {
    struct Part(&'static str, Arc<AtomicUsize>);
    impl Configurable for Part {
        fn settings_section(&self) -> SettingsSection {
            SettingsSection::new(self.0, "Part", SectionOwner::App).field(SettingField::new("on", "On", FieldKind::Bool, false))
        }
        fn apply_settings(&self, values: &ValidValues) -> anyhow::Result<()> {
            self.1
                .fetch_add(if values.bool("on") == Some(true) { 1 } else { 100 }, Ordering::SeqCst);
            Ok(())
        }
    }
    let t = Temp::with("part", json!({ "part": { "on": true } }));
    let store = settings_in(Some(t.path()));
    let applied = Arc::new(AtomicUsize::new(0));
    store.register(Arc::new(Part("part", applied.clone()))).unwrap();
    assert_eq!(applied.load(Ordering::SeqCst), 1, "its stored value, once");
    let again = store.register(Arc::new(Part("part", applied.clone()))).unwrap_err();
    assert!(again.to_string().contains("already registered"), "{again}");
    let wrong = store.register(Arc::new(Part("bad id", applied))).unwrap_err();
    assert!(wrong.to_string().contains("invalid settings schema"), "{wrong}");
}

#[test]
fn safe_mode_says_why_no_plugin_is_shown() {
    let app = crate::test_support::test_app_safe_mode();
    init_with(&app, |apply| apply());
    let plugins = view(store(&app), PLUGINS_SECTION).unwrap();
    assert!(plugins.section.fields.is_empty());
    assert!(plugins.section.description.contains("safe mode"), "{plugins:?}");
    assert!(view(store(&app), WINDOWS).is_none());
}

#[test]
fn a_plugin_that_is_switched_off_is_off_at_the_next_start_and_a_change_is_recorded_without_its_value() {
    let _log = crate::activity::test_capture();
    let t = Temp::new("app");
    let profiles = t.path().join("profiles");
    let app = crate::test_support::test_app(Some(profiles.clone()));
    init_with(&app, |apply| apply());
    assert!(view(store(&app), WINDOWS).is_some(), "the plugins' sections are there");
    let status = |app: &App| {
        let plugins = app.state::<Arc<Windows>>().any().unwrap().host.registry.plugins();
        plugins.into_iter().find(|p| p.id == WEB).unwrap().status
    };
    let set = store(&app).set(PLUGINS_SECTION, &json!({ WEB: false })).unwrap();
    assert!(set.applied && set.restart_required);
    assert_eq!(status(&app), PluginStatus::Active, "from the next start");
    store(&app).set(WORKSPACE_SECTION, &json!({ "liveTailDebounce": 1234 })).unwrap();
    assert_eq!(live_tail_debounce(&app), Duration::from_millis(1234));

    let events = crate::tools::tests::domain_events();
    let named = |operation: &str, key: &str, value: &str| {
        let it = events.iter().filter(|e| e.props["Operation"] == operation);
        it.filter(|e| e.props.get(key).is_some_and(|v| v == value)).count()
    };
    assert_eq!(named("plugin.disabled", "Plugin", WEB), 1);
    assert_eq!(named("plugin.disabled", "Plugin", WINDOWS), 0);
    assert_eq!(named("settings.changed", "Fields", WEB), 1);
    assert_eq!(named("settings.changed", "Fields", LIVE_TAIL_DEBOUNCE), 1);
    assert!(!format!("{events:?}").contains("1234"));

    let next = crate::test_support::test_app(Some(profiles));
    assert_eq!(status(&next), PluginStatus::Disabled);
}
