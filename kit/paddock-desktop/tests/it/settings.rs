use gpui::TestAppContext;
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Density, Look, Scheme, Theme};
use paddock_desktop::settings::store::{ApplyError, EnumOption, FieldKind, SectionOwner, SettingField, Settings, SettingsSection, section};
use paddock_desktop::{dialogs, settings, windows};
use serde_json::{Value, json};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

fn scan() -> SettingsSection {
    let hours = FieldKind::Duration {
        min_ms: 3_600_000,
        max_ms: 86_400_000,
    };
    let threads = FieldKind::Int {
        min: 1,
        max: 16,
        step: 1,
        unit: Some("threads".into()),
    };
    let order = FieldKind::Enum {
        options: vec![EnumOption::new("new", "Newest first"), EnumOption::new("old", "Oldest first")],
    };
    SettingsSection::new("scan", "Scan", SectionOwner::App)
        .describe("How folders are read.")
        .field(SettingField::new("every", "Scan again after", hours, 3_600_000))
        .field(SettingField::new("threads", "Threads", threads, 4).needs_restart())
        .field(SettingField::new("order", "Order", order, "new"))
        .field(SettingField::new("folder", "Folder", FieldKind::Path { dir: true }, ""))
        .field(SettingField::new(
            "skip",
            "Folders to skip",
            FieldKind::StringList { max_items: 3 },
            json!([]),
        ))
        .field(SettingField::new("links", "Follow links", FieldKind::Bool, false))
        .field(SettingField::new("trace", "Write a trace", FieldKind::Bool, false).as_advanced())
}

fn expert() -> SettingsSection {
    let field = SettingField::new("cache", "Keep a cache", FieldKind::Bool, true).as_advanced();
    SettingsSection::new("expert", "For experts", SectionOwner::App).field(field)
}

struct App {
    cx: TestAppContext,
    settings: Arc<Settings>,
    restarted: Rc<Cell<bool>>,
}

impl App {
    fn new(cx: &TestAppContext, settings: Settings) -> Self {
        let settings = Arc::new(settings);
        settings.register(Arc::new(settings::appearance())).unwrap();
        // An order that can't be used just now.
        let apply = |v: &paddock_desktop::settings::store::ValidValues| match v.text("order") {
            Some("old") => Err(ApplyError::from("the index is missing")),
            _ => Ok(()),
        };
        settings.register(section(scan(), apply)).unwrap();
        settings.register(Arc::new(expert())).unwrap();
        let restarted = Rc::new(Cell::new(false));
        let (given, told) = (settings.clone(), restarted.clone());
        let cx = start(cx, Look::new(Accent::GRAPHITE), move |cx| {
            settings::start(given, move |_| told.set(true), cx)
        });
        Self { cx, settings, restarted }
    }

    fn in_memory(cx: &TestAppContext) -> Self {
        Self::new(cx, Settings::in_memory())
    }

    /// The window with the settings, at the section "Scan".
    fn scan(&self) -> Page {
        let page = self.shown();
        page.click("scan");
        page
    }

    fn shown(&self) -> Page {
        self.cx.update(|cx| drop(settings::show(cx)));
        self.cx.run_until_parked();
        let window = self.cx.read(|cx| windows::get("settings", cx)).unwrap();
        self.cx.update(|cx| window.update(cx, |_, w, _| w.activate_window())).unwrap();
        let page = Page::new("settings", window, &self.cx);
        // High enough for every setting.
        page.resize(860.0, 1200.0);
        page
    }

    fn value(&self, key: &str) -> Value {
        self.cx.run_until_parked();
        self.settings.values("scan").unwrap().get(key).cloned().unwrap()
    }

    fn look(&self) -> (Scheme, Density) {
        self.cx.run_until_parked();
        self.cx.read(|cx| (Theme::get(cx).look.scheme, Theme::get(cx).look.density))
    }
}

/// Puts a text in the place of what stands in a field.
fn write(page: &Page, field: &str, text: &str) {
    page.click(field).press("secondary-a backspace").type_text(text);
}

#[gpui::test(iterations = 20)]
fn a_typed_value_is_stored_on_enter_and_on_leaving(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    let page = app.scan();
    write(&page, "scan.every", "2");
    assert_eq!(app.value("every"), json!(3_600_000));
    page.press("enter");
    assert_eq!(app.value("every"), json!(7_200_000));
    assert!(page.shows("Scan again after saved."));
    write(&page, "scan.every", "3");
    page.click("scan.threads");
    assert_eq!(app.value("every"), json!(10_800_000));
    // One line for each: Enter begins the next one.
    write(&page, "scan.skip", "one");
    page.press("enter").type_text("two").click("scan.threads");
    assert_eq!(app.value("skip"), json!(["one", "two"]));
}

#[gpui::test]
fn a_refused_value_stays_with_its_reason_until_it_is_right(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    let page = app.scan();
    write(&page, "scan.threads", "99");
    page.press("enter");
    assert_eq!(app.value("threads"), json!(4));
    assert!(page.shows("scan.threads-wrong") && page.shows("unsaved-scan"));
    write(&page, "scan.threads", "9");
    assert!(!page.shows("scan.threads-wrong"));
    page.press("enter");
    assert_eq!(app.value("threads"), json!(9));
    assert!(!page.shows("unsaved-scan"));
}

#[gpui::test]
fn a_switch_and_a_choice_act_at_once(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    let page = app.scan();
    page.click("scan.links");
    assert_eq!(app.value("links"), json!(true));
    page.click("reset-scan.links");
    assert_eq!(app.value("links"), json!(false));
    assert!(!page.shows("reset-scan.links"));
    // The program refuses this one, and the field shows what holds.
    page.click("scan.order").click("entry-old");
    assert_eq!(app.value("order"), json!("new"));
    assert!(page.shows("scan.order-wrong") && page.shows("chosen-new"));
}

#[gpui::test]
fn the_windows_follow_the_appearance(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    // The system is light in memory.
    assert_eq!(app.look(), (Scheme::Light, Density::Standard));
    let page = app.shown();
    page.click("pd.appearance.theme").click("entry-dark");
    page.click("pd.appearance.density").click("entry-compact");
    assert_eq!(app.look(), (Scheme::Dark, Density::Compact));
    assert!(!page.shows("pd.appearance.contrast"));
    page.click("reset-pd.appearance.theme");
    assert_eq!(app.look(), (Scheme::Light, Density::Compact));
}

/// From a command, or from another thread.
#[gpui::test]
fn a_change_from_elsewhere_shows_and_spares_what_is_typed(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    let page = app.scan();
    write(&page, "scan.every", "5");
    app.settings.set("scan", &json!({ "every": 7_200_000, "threads": 7 })).unwrap();
    assert!(page.shows("reset-scan.threads"));
    page.press("enter");
    assert_eq!((app.value("every"), app.value("threads")), (json!(18_000_000), json!(7)));
    // What the field shows now is what holds: leaving it changes nothing.
    page.click("scan.threads").click("scan.every");
    assert_eq!(app.value("threads"), json!(7));
}

#[gpui::test]
fn changes_happen_in_the_order_they_were_made(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    app.cx.update(|cx| {
        for threads in 1..=9 {
            drop(settings::change("scan", json!({ "threads": threads }), cx));
        }
    });
    assert_eq!(app.value("threads"), json!(9));
}

#[gpui::test]
fn a_setting_that_needs_a_restart_says_so_until_it_is_back(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    let page = app.scan();
    write(&page, "scan.threads", "8");
    assert!(!page.shows("waiting"));
    page.press("enter");
    assert!(page.shows("waiting"));
    page.click("restart");
    assert!(app.restarted.get());
    page.click("reset-scan.threads");
    assert!(!page.shows("waiting"));
}

#[gpui::test]
fn a_search_finds_advanced_settings_too(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    let page = app.shown();
    page.click("search").type_text("trcae");
    assert!(page.shows("scan.trace") && !page.shows("scan.links") && !page.shows("no-match"));
    page.type_text("zzz");
    assert!(page.shows("no-match"));
    page.press("escape");
    assert!(page.shows("pd.appearance.theme") && !page.shows("no-match"));
    // They have no place in the list before the person wants them.
    assert!(!page.shows("expert"));
    page.click("advanced").click("expert");
    assert!(page.shows("expert.cache"));
    page.click("advanced");
    assert!(page.shows("pd.appearance.theme"));
    page.click("scan").press("up");
    assert!(page.shows("pd.appearance.theme"));
}

#[gpui::test]
fn the_window_asks_before_it_loses_a_value(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    assert!(app.scan().click_close());
    let page = app.scan();
    write(&page, "scan.threads", "99");
    for (answer, stays) in [("cancel", true), ("discard", false)] {
        // Through the command, as the window's button does.
        app.cx.update(|cx| windows::ask_to_close(page.window(), cx));
        app.cx.run_until_parked();
        assert!(!page.click_close());
        let dialog = app.cx.read(|cx| dialogs::blocking(page.window().window_id(), cx)).unwrap();
        Page::new("question", dialog, &app.cx).click(answer);
        app.cx.run_until_parked();
        assert_eq!(app.cx.read(|cx| windows::get("settings", cx)).is_some(), stays, "{answer}");
    }
    assert_eq!(app.value("threads"), json!(4));
}

#[gpui::test]
fn a_folder_is_chosen_in_the_systems_window(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    let page = app.scan();
    page.click("choose-scan.folder");
    app.cx.run_until_parked();
    app.cx.simulate_path_prompt_response(|options| {
        assert!(options.directories && !options.files);
        Some(vec![PathBuf::from(if cfg!(windows) { "C:\\data" } else { "/data" })])
    });
    assert_eq!(app.value("folder"), json!(if cfg!(windows) { "C:\\data" } else { "/data" }));
}

/// The value holds in this run, but not in the next one.
#[gpui::test]
fn a_change_that_is_not_stored_says_so(cx: &mut TestAppContext) {
    let folder = paddock_testkit::scratch::canonical_tempdir();
    // A folder stands where the file belongs.
    std::fs::create_dir(folder.path().join("settings.json")).unwrap();
    let app = App::new(cx, Settings::open(folder.path().join("settings.json")));
    let page = app.scan();
    assert!(page.shows("problem") && !page.shows("failed"));
    page.click("scan.links");
    assert_eq!(app.value("links"), json!(true));
    assert!(page.shows("failed"));
    page.click("dismiss");
    assert!(!page.shows("failed"));
}

#[gpui::test]
fn a_change_is_in_the_file(cx: &mut TestAppContext) {
    let folder = paddock_testkit::scratch::canonical_tempdir();
    let file = folder.path().join("settings.json");
    let app = App::new(cx, Settings::open(&file));
    app.scan().click("scan.links");
    app.cx.run_until_parked();
    let again = App::new(cx, Settings::open(&file));
    assert_eq!(again.value("links"), json!(true));
}

#[cfg(feature = "leak-detection")]
#[gpui::test]
fn no_settings_window_is_left_after_20(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    gpui::test_support::leaks::assert_nothing_stays(&app.cx, 20, || {
        let page = app.scan();
        page.click("scan.order").press("escape");
        page.vanish();
    });
}
