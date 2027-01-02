use gpui::button::{Button, Kind};
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Contrast, Density, Look, Scheme, Theme};
use gpui::{AppContext, Task, TestAppContext, VisualTestContext};
use paddock_desktop::settings::Part;
use paddock_desktop::settings::store::{ApplyError, EnumOption, FieldKind, SectionOwner, SettingField, Settings, SettingsSection, section};
use paddock_desktop::system::{self, Seen};
use paddock_desktop::windows::{Ended, LastWork};
use paddock_desktop::{dialogs, settings, windows};
use serde_json::{Value, json};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

fn scan() -> SettingsSection {
    let hours = FieldKind::Duration {
        min_ms: 3_600_000,
        max_ms: 86_400_000,
        zero: None,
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
    // The same value, written another way, is written as it is stored.
    write(&page, "scan.every", "3.0");
    assert!(page.shows("unsaved-scan"));
    page.press("enter");
    assert!(!page.shows("unsaved-scan"));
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

/// The press takes the keyboard from the field, and what was typed is stored then. Nothing moves away under the pointer because of it.
#[gpui::test]
fn the_click_that_leaves_a_field_arrives(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    let page = app.scan();
    for (field, text) in [
        ("scan.every", "2"),
        ("scan.threads", "9"),
        ("scan.threads", "99"),
        ("scan.threads", "8"),
    ] {
        let (before, at) = (app.value("links"), page.bounds("scan.links"));
        write(&page, field, text);
        page.hold("scan.links", 0.0, 0.0);
        app.cx.run_until_parked();
        assert_eq!(page.bounds("scan.links"), at, "it moved: {field} {text}");
        page.release();
        assert_ne!(app.value("links"), before, "the click is lost: {field} {text}");
        assert_eq!(page.shows("scan.threads-wrong"), text == "99");
    }
}

#[gpui::test]
fn a_switch_and_a_choice_act_at_once(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    let page = app.scan();
    page.click("scan.links");
    assert_eq!(app.value("links"), json!(true));
    assert!(!page.shows("waiting"));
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
    assert!(!page.shows("pd.appearance.motion"));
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

/// Closing the window, quitting and a new start all store what was typed, and ask only about what was refused.
#[gpui::test]
fn what_was_typed_is_stored_before_the_end(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    let ended = Rc::new(Cell::new(0));
    let end = || {
        let ended = ended.clone();
        app.cx.update(|cx| windows::end(cx, move |_| ended.set(ended.get() + 1)));
        app.cx.run_until_parked();
    };
    let page = app.scan();
    write(&page, "scan.threads", "9");
    end();
    assert_eq!((ended.get(), app.value("threads")), (1, json!(9)));
    write(&page, "scan.threads", "99");
    for (answer, times) in [("cancel", 1), ("discard", 2)] {
        end();
        assert_eq!(ended.get(), 1);
        let dialog = app.cx.read(|cx| dialogs::blocking(page.window().window_id(), cx)).unwrap();
        Page::new("question", dialog, &app.cx).click(answer);
        app.cx.run_until_parked();
        assert_eq!(ended.get(), times, "{answer}");
    }
    // "Restart now" goes the same way.
    write(&page, "scan.threads", "8");
    page.press("enter")
        .click("scan.every")
        .press("secondary-a backspace")
        .type_text("4")
        .click("restart");
    app.cx.run_until_parked();
    assert_eq!((app.restarted.get(), app.value("every")), (true, json!(14_400_000)));
    write(&page, "scan.every", "5");
    assert!(!page.click_close());
    assert_eq!(app.value("every"), json!(18_000_000));
    assert!(app.cx.read(|cx| windows::get("settings", cx)).is_none());
}

#[cfg(target_os = "linux")]
#[gpui::test]
fn the_title_bars_own_button_asks_too(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    let page = app.scan();
    write(&page, "scan.threads", "99");
    // With the system's own title bar there is no such button.
    let bar = VisualTestContext::from_window(page.window(), &app.cx);
    let tiling = gpui::Tiling::default();
    bar.simulate_window_decorations_change(page.window(), gpui::Decorations::Client { tiling });
    page.click("close");
    app.cx.run_until_parked();
    let dialog = app.cx.read(|cx| dialogs::blocking(page.window().window_id(), cx)).unwrap();
    Page::new("question", dialog, &app.cx).click("cancel");
    app.cx.run_until_parked();
    assert!(app.cx.read(|cx| windows::get("settings", cx)).is_some());
}

#[gpui::test]
fn a_change_of_the_density_leaves_the_theme_to_the_system(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    app.cx.update(|cx| {
        let look = Look {
            density: Density::Compact,
            ..Theme::get(cx).look
        };
        settings::change_look(look, cx);
    });
    assert_eq!(app.look(), (Scheme::Light, Density::Compact));
    assert_eq!(app.settings.values("pd.appearance").unwrap().get("theme"), Some(&json!("system")));
}

/// A person who asks the system for more contrast has it in every program, and can still choose for this one.
#[gpui::test]
fn the_contrast_follows_the_system_unless_it_is_chosen(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    let contrast = || app.cx.read(|cx| Theme::get(cx).look.contrast);
    assert_eq!(contrast(), Contrast::Standard);
    let more = Seen {
        scheme: Scheme::Dark,
        contrast: Contrast::More,
    };
    app.cx.update(|cx| system::pretend(more, cx));
    app.cx
        .update(|cx| drop(settings::change("pd.appearance", json!({ "density": "compact" }), cx)));
    app.cx.run_until_parked();
    assert_eq!((app.look().0, contrast()), (Scheme::Dark, Contrast::More));
    for (chosen, want) in [("standard", Contrast::Standard), ("more", Contrast::More)] {
        app.cx
            .update(|cx| drop(settings::change("pd.appearance", json!({ "contrast": chosen }), cx)));
        app.cx.run_until_parked();
        assert_eq!(contrast(), want, "{chosen}");
    }
}

/// The person comes back from the system's settings. Windows tells a program only of light and dark.
#[gpui::test]
fn a_window_that_gets_the_focus_has_the_look_of_now(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    let page = app.shown();
    VisualTestContext::from_window(page.window(), &app.cx).deactivate_window();
    let more = Seen {
        scheme: Scheme::Dark,
        contrast: Contrast::More,
    };
    app.cx.update(|cx| system::pretend(more, cx));
    app.cx.update(|cx| page.window().update(cx, |_, w, _| w.activate_window())).unwrap();
    app.cx.run_until_parked();
    assert_eq!(
        (app.look().0, app.cx.read(|cx| Theme::get(cx).look.contrast)),
        (Scheme::Dark, Contrast::More)
    );
}

/// Whoever observes may itself make a change.
#[gpui::test]
fn who_observes_hears_a_change_once_it_is_made(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    let heard = Rc::<std::cell::RefCell<Vec<Value>>>::default();
    let (told, given) = (heard.clone(), app.settings.clone());
    app.cx.update(|cx| {
        settings::observe(cx, move |_| {
            told.borrow_mut()
                .push(given.values("scan").unwrap().get("threads").cloned().unwrap())
        })
        .detach();
        drop(settings::change("scan", json!({ "threads": 9 }), cx));
    });
    app.cx.run_until_parked();
    assert_eq!(*heard.borrow(), [json!(9)]);
}

#[gpui::test]
fn the_list_of_sections_scrolls_and_the_focus_goes_along(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    for i in 0..30 {
        let field = SettingField::new("on", "On", FieldKind::Bool, true);
        let section = SettingsSection::new(format!("more-{i}"), format!("More {i}"), SectionOwner::App).field(field);
        app.settings.register(Arc::new(section)).unwrap();
    }
    let page = app.shown();
    page.resize(860.0, 640.0).click("scan");
    assert!(!page.shows("more-29"));
    page.press(&"down ".repeat(30));
    assert!(page.shows("more-29.on"));
    assert!(page.bounds("more-29").unwrap().bottom() <= page.bounds("advanced").unwrap().top());
    // The focus is there too, so Enter chooses the same one.
    page.press("enter");
    assert!(page.shows("more-29.on"));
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
    assert!(page.shows("failed") && !page.shows("Follow links saved."));
    page.click("dismiss");
    assert!(!page.shows("failed"));
    // What was typed holds, but is in no file: the window says so once before it goes.
    write(&page, "scan.threads", "9");
    assert!(!page.click_close());
    assert!(page.shows("failed"));
    assert!(page.click_close());
}

#[gpui::test]
fn a_failed_save_is_said_until_one_works(cx: &mut TestAppContext) {
    let folder = paddock_testkit::scratch::canonical_tempdir();
    let file = folder.path().join("settings.json");
    let app = App::new(cx, Settings::open(&file));
    let page = app.scan();
    std::fs::create_dir(&file).unwrap();
    write(&page, "scan.threads", "9");
    page.press("enter");
    assert_eq!(app.value("threads"), json!(9));
    // The value holds, so the field is right.
    assert!(page.shows("failed") && !page.shows("scan.threads-wrong"));
    std::fs::remove_dir(&file).unwrap();
    page.click("scan.links");
    assert_eq!(app.value("links"), json!(true));
    assert!(!page.shows("failed") && page.shows("Follow links saved."));
}

/// The answer to a value comes later than the next key.
#[gpui::test]
fn what_is_typed_while_a_value_is_stored_stays(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    let page = app.scan();
    let at_once = |keys: &'static str| {
        for key in keys.split(' ') {
            let key = gpui::Keystroke::parse(key).unwrap();
            app.cx
                .update(|cx| page.window().update(cx, |_, w, cx| w.dispatch_keystroke(key, cx)))
                .unwrap();
        }
        app.cx.run_until_parked();
    };
    write(&page, "scan.threads", "9");
    at_once("9 enter 9");
    assert_eq!(app.value("threads"), json!(4));
    assert!(page.shows("unsaved-scan") && !page.shows("scan.threads-wrong"));
    write(&page, "scan.threads", "1");
    at_once("enter 2");
    assert_eq!(app.value("threads"), json!(1));
    page.press("enter");
    assert_eq!(app.value("threads"), json!(12));
}

#[gpui::test]
fn a_change_just_before_the_end_is_stored(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    // So many that the last one is there only when somebody waits for it.
    for threads in std::iter::repeat_n(8, 99).chain([9]) {
        app.cx
            .update(|cx| drop(settings::change("scan", json!({ "threads": threads }), cx)));
    }
    app.cx.quit();
    assert_eq!(app.settings.values("scan").unwrap().get("threads"), Some(&json!(9)));
    // GPUI ends the test only when nothing waits any more.
    app.cx.run_until_parked();
}

/// macOS ends a program from its Dock menu and at logging out without `windows::quit`.
#[gpui::test]
fn what_was_typed_is_stored_when_the_system_ends_the_program(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    write(&app.scan(), "scan.threads", "9");
    app.cx.quit();
    assert_eq!(app.settings.values("scan").unwrap().get("threads"), Some(&json!(9)));
    app.cx.run_until_parked();
}

/// A new start would read the old file.
#[gpui::test(iterations = 20)]
fn the_end_waits_for_a_change_that_nobody_waits_for(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    let (settings, seen) = (app.settings.clone(), Rc::new(Cell::new(None)));
    let see = seen.clone();
    app.cx.update(|cx| {
        drop(settings::change("scan", json!({ "threads": 9 }), cx));
        windows::end(cx, move |_| {
            see.set(settings.values("scan").unwrap().get("threads").and_then(Value::as_i64));
        });
    });
    app.cx.run_until_parked();
    assert_eq!(seen.get(), Some(9));
}

/// Both sections are higher than the window, so neither place goes back to the top by itself.
#[gpui::test]
fn a_section_begins_at_its_top(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    let page = app.scan();
    page.resize(860.0, 300.0);
    let top = page.bounds("scan.every").unwrap().top();
    page.scroll("scan.every", 0.0, -60.0).click("pd.appearance").click("scan");
    assert_eq!(page.bounds("scan.every").unwrap().top(), top);
}

/// The frame looks like the field, also beside the text.
#[gpui::test]
fn the_whole_field_takes_a_click(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    let page = app.scan();
    let field = page.bounds("scan.every").unwrap();
    page.click_at(field.origin + gpui::point(gpui::px(5.0), gpui::px(4.0)));
    page.press("secondary-a backspace").type_text("2").press("enter");
    assert_eq!(app.value("every"), json!(7_200_000));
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

/// A list that the program edits itself, in the window with the settings.
struct Items {
    clicks: usize,
    /// Whether the window may close.
    may: Rc<Cell<bool>>,
}

impl gpui::Render for Items {
    fn render(&mut self, _: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
        let label = format!("Items {}", self.clicks);
        Button::new("add-item", Kind::Ordinary, label).on_click(cx.listener(|items, _, _, cx| {
            items.clicks += 1;
            cx.notify();
        }))
    }
}

impl Part for Items {
    fn finish(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) -> Option<Task<bool>> {
        (self.clicks > 0).then(|| Task::ready(self.may.get()))
    }
}

/// The settings with a section that has only a part of the program's own, and one that has a part below its fields.
fn with_parts(cx: &TestAppContext) -> (App, Rc<Cell<usize>>, Rc<Cell<bool>>) {
    let app = App::in_memory(cx);
    let (opened, may) = (Rc::new(Cell::new(0)), Rc::new(Cell::new(true)));
    let own = SettingsSection::new("bar", "Menu bar", SectionOwner::App);
    app.settings.register(Arc::new(own)).unwrap();
    for section in ["bar", "scan"] {
        let (opened, may) = (opened.clone(), may.clone());
        app.cx.update(|cx| {
            settings::add_part(section, "Items: order, unit", cx, move |_, cx| {
                opened.set(opened.get() + 1);
                let may = may.clone();
                cx.new(|_| Items { clicks: 0, may })
            });
        });
    }
    (app, opened, may)
}

#[gpui::test]
fn a_part_of_the_program_stands_in_its_section(cx: &mut TestAppContext) {
    let (app, opened, _) = with_parts(cx);
    let page = app.shown();
    assert!(!page.shows("add-item"));
    assert_eq!(opened.get(), 0, "nobody has seen it yet");
    page.click("bar").click("add-item").click("add-item");
    assert!(page.shows("Items 2"));
    // Below the settings of a section that has both.
    page.click("scan");
    assert!(page.shows("Items 0"));
    assert!(page.bounds("add-item").unwrap().top() > page.bounds("scan.links").unwrap().bottom());
    // It stays as it was.
    page.click("bar");
    assert!(page.shows("Items 2"));
    assert_eq!(opened.get(), 2);
}

#[gpui::test]
fn the_search_finds_a_part_by_its_words(cx: &mut TestAppContext) {
    let (app, _, _) = with_parts(cx);
    let page = app.shown();
    page.click("search").type_text("menu bar unit");
    assert!(page.shows("Items 0") && !page.shows("scan.links") && !page.shows("no-match"));
    page.press("secondary-a backspace").type_text("nothing alike");
    assert!(!page.shows("Items 0") && page.shows("no-match"));
}

/// The value goes into the file, and the part still says no.
#[gpui::test]
fn a_typed_value_and_a_part_are_both_asked_when_the_window_closes(cx: &mut TestAppContext) {
    let (app, _, may) = with_parts(cx);
    let page = app.scan();
    page.click("add-item");
    may.set(false);
    write(&page, "scan.every", "2");
    page.click_close();
    app.cx.run_until_parked();
    assert_eq!(app.value("every"), json!(7_200_000));
    assert!(app.cx.read(|cx| windows::get("settings", cx)).is_some());
}

#[gpui::test]
fn a_part_can_keep_the_window_open(cx: &mut TestAppContext) {
    let (app, _, may) = with_parts(cx);
    let page = app.shown();
    page.click("bar").click("add-item");
    may.set(false);
    page.click_close();
    app.cx.run_until_parked();
    assert!(app.cx.read(|cx| windows::get("settings", cx)).is_some());
    may.set(true);
    page.click_close();
    app.cx.run_until_parked();
    assert!(app.cx.read(|cx| windows::get("settings", cx)).is_none());
}

/// The program is to end, and its last work takes a second. `restarted` says that it has ended.
fn quit_with_a_second_of_work(app: &App) {
    let second = Duration::from_secs(1);
    let ended = app.restarted.clone();
    app.cx.update(|cx| {
        windows::before_end("the agent", cx, move |_, cx| LastWork {
            limit: second * 5,
            task: {
                let timer = cx.background_executor().timer(second);
                cx.background_spawn(async move {
                    timer.await;
                    Ok(Ended::Everything)
                })
            },
            must_end: false,
            if_stays: None,
            if_ends: None,
        });
        windows::end(cx, move |_| ended.set(true));
    });
    app.cx.run_until_parked();
}

/// The person changes a setting in the seconds in which the program ends what it has started.
#[gpui::test]
fn a_value_typed_during_the_last_work_is_stored(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    let page = app.scan();
    quit_with_a_second_of_work(&app);
    write(&page, "scan.threads", "99");
    // The person is in this field still.
    write(&page, "scan.every", "2");
    assert_eq!((app.value("every"), app.restarted.get()), (json!(3_600_000), false));
    app.cx.executor().advance_clock(Duration::from_secs(1));
    // A wrong value isn't stored, and nobody is asked about it any more.
    assert_eq!((app.value("every"), app.value("threads")), (json!(7_200_000), json!(4)));
    assert!(app.restarted.get());
}

/// A page of the program's own with a field.
struct Notes {
    typed: bool,
    stored: Rc<Cell<usize>>,
}

impl gpui::Render for Notes {
    fn render(&mut self, _: &mut gpui::Window, cx: &mut gpui::Context<Self>) -> impl gpui::IntoElement {
        Button::new("type-note", Kind::Ordinary, "Type").on_click(cx.listener(|notes, _, _, _| notes.typed = true))
    }
}

impl Part for Notes {
    fn take_over(&mut self, _: &mut gpui::Window, _: &mut gpui::Context<Self>) {
        if std::mem::take(&mut self.typed) {
            self.stored.set(self.stored.get() + 1);
        }
    }
}

#[gpui::test]
fn a_part_stores_what_was_typed_during_the_last_work(cx: &mut TestAppContext) {
    let app = App::in_memory(cx);
    let stored = Rc::<Cell<usize>>::default();
    let tell = stored.clone();
    let own = SettingsSection::new("notes", "Notes", SectionOwner::App);
    app.settings.register(Arc::new(own)).unwrap();
    app.cx.update(|cx| {
        settings::add_part("notes", "Notes", cx, move |_, cx| {
            let stored = tell.clone();
            cx.new(|_| Notes { typed: false, stored })
        });
    });
    let page = app.shown();
    page.click("notes");
    quit_with_a_second_of_work(&app);
    page.click("type-note");
    assert_eq!((stored.get(), app.restarted.get()), (0, false));
    app.cx.executor().advance_clock(Duration::from_secs(1));
    app.cx.run_until_parked();
    assert_eq!((stored.get(), app.restarted.get()), (1, true));
}
