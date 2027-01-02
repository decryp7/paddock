//! The sample as a person uses it, with its windows in memory. That these tests and the derived view compile shows that a program needs
//! neither GPUI nor GPUI Kit in its Cargo.toml.
#![allow(clippy::unwrap_used, clippy::expect_used, reason = "a test ends at its first fault")]

extern crate paddock_kit as gpui;

mod bundle;
mod keyboard;

use gpui::number::Region;
use gpui::test_support::Page as Window;
use gpui::theme::{Density, Scheme, Theme};
use gpui::{App, AppContext, IntoElement, ParentElement, RenderOnce, TestAppContext, WindowOptions, div};
use paddock_desktop::app::{Open, OpenRequest};
#[cfg(not(target_os = "macos"))]
use paddock_desktop::instance::Asked;
use paddock_desktop::notices::FakeToaster;
use paddock_desktop::tray::{Event, Memory, Place, Rect};
use paddock_desktop::{dialogs, layout, login, windows};
use paddock_sample::workbench::Workbench;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// A view made by GPUI's macro.
#[derive(IntoElement)]
struct Derived;

impl RenderOnce for Derived {
    fn render(self, _: &mut gpui::Window, _: &mut App) -> impl IntoElement {
        div().child("derived")
    }
}

fn started(cx: &mut TestAppContext) -> Window {
    started_with(cx).0
}

fn started_with(cx: &mut TestAppContext) -> (Window, Rc<Memory>) {
    let icon = Rc::<Memory>::default();
    cx.update(|cx| drop(paddock_sample::start(cx, icon.give(), |_| Arc::<FakeToaster>::default(), login::Memory::default()).unwrap()));
    (named("main", cx), icon)
}

fn named(name: &str, cx: &TestAppContext) -> Window {
    cx.run_until_parked();
    let window = cx.read(|cx| windows::get(name, cx));
    Window::new(name, window.expect("the window is open"), cx)
}

/// The person wants the panels as they were at first, and says yes.
fn resets(page: &Window, cx: &TestAppContext) {
    page.click("reset-panels");
    cx.run_until_parked();
    let question = cx.read(|cx| dialogs::blocking(page.window().window_id(), cx));
    Window::new("question", question.expect("it asks"), cx).click("reset");
    cx.run_until_parked();
}

#[gpui::test(iterations = 20)]
fn the_sample_changes_its_look(cx: &mut TestAppContext) {
    let main = started(cx);
    let look = || cx.read(|cx| (Theme::get(cx).look.scheme, Theme::get(cx).look.density));
    // The system is light in memory.
    assert_eq!(look(), (Scheme::Light, Density::Standard));
    main.click("dark").click("compact");
    cx.run_until_parked();
    assert_eq!(look(), (Scheme::Dark, Density::Compact));
    main.click("light");
    cx.run_until_parked();
    assert_eq!(look(), (Scheme::Light, Density::Compact));
}

#[gpui::test(iterations = 20)]
fn the_keys_change_the_look_and_close_the_window(cx: &mut TestAppContext) {
    let main = started(cx);
    let scheme = || {
        cx.run_until_parked();
        cx.read(|cx| Theme::get(cx).look.scheme)
    };
    cx.update(|cx| main.window().update(cx, |_, w, _| w.activate_window())).unwrap();
    main.press("secondary-shift-d");
    assert_eq!(scheme(), Scheme::Dark);
    main.press("secondary-shift-d");
    assert_eq!(scheme(), Scheme::Light);
    main.press("secondary-w");
    assert_eq!(cx.windows().len(), 0);
}

#[gpui::test(iterations = 20)]
fn the_sample_asks_what_it_means_that_its_last_window_closes(cx: &mut TestAppContext) {
    let main = started(cx);
    main.click("dialogs").click("asks-when-closed");
    cx.update(|cx| windows::ask_to_close(main.window(), cx));
    cx.run_until_parked();
    let question = cx
        .read(|cx| dialogs::blocking(main.window().window_id(), cx))
        .expect("the question is open");
    Window::new("dialog", question, cx).click("tray");
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 0, "the window closed, and the icon is left");
}

#[gpui::test(iterations = 20)]
fn a_message_of_the_sample_leads_to_its_place_in_the_list(cx: &mut TestAppContext) {
    let main = started(cx);
    cx.update(|cx| ["update", "save"].map(|name| paddock_sample::notices::post(name, cx)));
    cx.run_until_parked();
    main.click("notice-lead-2");
    cx.run_until_parked();
    assert!(main.shows("list-marked-2") && main.shows("Files (1)") && main.shows("Updates (1)"));
}

#[gpui::test]
fn the_settings_open_from_the_keyboard(cx: &mut TestAppContext) {
    let main = started(cx);
    cx.update(|cx| main.window().update(cx, |_, w, _| w.activate_window())).unwrap();
    main.press("secondary-,");
    let settings = named("settings", cx);
    settings.click("storage");
    assert!(settings.shows("storage.folder"));
}

#[gpui::test(iterations = 20)]
fn the_sample_asks_and_says_what_came_of_it(cx: &mut TestAppContext) {
    let main = started(cx);
    let dialog = |button: &str| {
        main.click("dialogs").click(button);
        cx.run_until_parked();
        let dialog = cx
            .read(|cx| dialogs::blocking(main.window().window_id(), cx))
            .expect("a dialog is open");
        Window::new("dialog", dialog, cx)
    };
    dialog("rename").type_text("letters.md").press("enter");
    assert!(main.shows("Renamed notes.md to letters.md"));
    let sends = dialog("send-file");
    sends.click_off("send");
    assert!(!sends.shows("sent-nothing"), "the button is off without a name");
    sends.type_text("studio").press("enter");
    assert!(sends.shows("sent-nothing"));
    sends.click("close");
    assert!(main.shows("The window to send a file was closed"));
    dialog("delete-file").press("escape");
    assert!(main.shows("Nothing was deleted"));
    dialog("delete-file").click("delete");
    assert!(main.shows("Deleted notes.md"));
}

#[gpui::test]
fn the_page_with_the_tables_works(cx: &mut TestAppContext) {
    let main = started(cx);
    main.resize(1000.0, 800.0);
    // Two open folders with their files, and one that is closed.
    main.click("tables").click("fold-3");
    assert!(main.shows("fold-5"));
    // The log is sorted by its number already, so a click turns it.
    main.click("title-number");
    assert!(main.shows("more-0"));
}

#[gpui::test]
fn a_line_is_added_to_the_file_when_nothing_is_wrong_in_it(cx: &mut TestAppContext) {
    let main = started(cx);
    main.resize(1000.0, 800.0);
    main.click("editor").click("new-setting").type_text("color = red");
    main.click_off("add-setting");
    assert!(main.shows("new-setting-wrong"));
    main.press("secondary-a").type_text("level = warn").press("enter");
    cx.run_until_parked();
    assert!(!main.shows("new-setting-wrong"));
    // The line is empty again.
    main.click_off("add-setting");
}

#[gpui::test]
fn the_panels_of_the_workbench_move(cx: &mut TestAppContext) {
    let main = started(cx);
    main.click("workbench").click("hidden-sample.hints");
    assert!(main.shows("flyout"));
    main.click("pop-out-sample.hints");
    cx.run_until_parked();
    assert_eq!(cx.windows().len(), 2);
    resets(&main, cx);
    assert_eq!(cx.windows().len(), 1);
    assert!(main.shows("hidden-sample.hints"));
    // The commands of the Window menu stand in the palette too. They lead to the page with the panels from every other one.
    cx.update(|cx| main.window().update(cx, |_, w, _| w.activate_window())).unwrap();
    main.click("notices");
    assert!(!main.shows("hidden-sample.hints"));
    main.press("secondary-shift-p").type_text("Hints").press("enter");
    assert!(main.shows("flyout") && main.has_keyboard());
    // One with a window of its own is seen there, and the main window stays as it is.
    main.click("pop-out-sample.hints");
    cx.run_until_parked();
    main.click("notices");
    main.press("secondary-shift-p").type_text("Hints").press("enter");
    cx.run_until_parked();
    assert!(!main.shows("panel-sample.notes"), "nobody asked for another page");
    assert_eq!(cx.windows().len(), 2);
}

/// What somebody typed is in the file before a crash.
#[gpui::test]
fn what_is_typed_in_the_notes_is_stored_soon(cx: &mut TestAppContext) {
    started(cx).vanish();
    let folder = paddock_testkit::tempdir();
    let file = folder.path().join("layout.json");
    cx.executor().allow_parking();
    cx.update(|cx| layout::start_with(Some(file.clone()), cx));
    drop(cx.update(|cx| {
        windows::show("notes", WindowOptions::default(), cx, |window, cx| {
            cx.new(|cx| Workbench::new(window, cx))
        })
    }));
    named("notes", cx).click("panel-sample.notes").type_text("Tested ");
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    assert!(std::fs::read_to_string(&file).unwrap().contains("Tested "));
}

/// The sample shows it: a panel that closes asks nothing and loses nothing.
#[gpui::test]
fn what_is_typed_in_the_notes_is_there_after_closing_them(cx: &mut TestAppContext) {
    started(cx).vanish();
    let folder = paddock_testkit::tempdir();
    let file = folder.path().join("layout.json");
    cx.executor().allow_parking();
    cx.update(|cx| layout::start_with(Some(file.clone()), cx));
    drop(cx.update(|cx| {
        windows::show("notes", WindowOptions::default(), cx, |window, cx| {
            cx.new(|cx| Workbench::new(window, cx))
        })
    }));
    let page = named("notes", cx);
    page.click("panel-sample.notes").type_text("Tested ");
    page.click("menu-sample.notes").press("up enter");
    cx.run_until_parked();
    assert!(!page.shows("panel-sample.notes"));
    resets(&page, cx);
    assert!(page.shows("panel-sample.notes"));
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    let all: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    let dock = all.pointer("/values/panels:main/dock").unwrap().to_string();
    assert!(dock.contains("Tested "), "{dock}");
}

#[gpui::test(iterations = 20)]
fn the_popover_brings_the_main_window_back(cx: &mut TestAppContext) {
    let (main, icon) = started_with(cx);
    let display = cx.read(|cx| cx.primary_display()).unwrap().id();
    let rect = Rect {
        x: 500.0,
        y: 0.0,
        w: 30.0,
        h: 24.0,
    };
    icon.place.set(Some(Place { rect, display }));
    main.vanish();
    assert_eq!(cx.windows().len(), 0);
    icon.send(Event::Click);
    named("tray", cx).click("show");
    named("main", cx);
    assert_eq!(cx.windows().len(), 1);
}

#[gpui::test]
fn the_drawn_icons_change_each_second(cx: &mut TestAppContext) {
    let (main, icon) = started_with(cx);
    main.click("icons").click("icons-4");
    cx.run_until_parked();
    let texts = || icon.items.borrow().iter().map(|i| i.tooltip.clone()).collect::<Vec<_>>();
    let before = texts();
    assert_eq!(before.len(), 4);
    cx.executor().advance_clock(std::time::Duration::from_secs(1));
    cx.run_until_parked();
    assert_eq!(texts().len(), 4);
    assert!(texts().iter().zip(&before).all(|(now, then)| now != then));
    main.click("icons-0");
    cx.run_until_parked();
    assert!(texts().is_empty());
}

#[gpui::test]
fn a_derived_view_is_an_element(cx: &mut TestAppContext) {
    started(cx);
    let _: gpui::AnyElement = Derived.into_any_element();
    // The system's region was taken, whatever it is.
    assert!(!cx.read(|cx| Region::get(cx).name().is_empty()));
}

#[gpui::test]
fn what_a_second_start_asks_for_shows_in_the_main_window(cx: &mut TestAppContext) {
    let main = started(cx);
    let asked = Open {
        what: OpenRequest {
            paths: vec!["notes.md".into()],
            links: Vec::new(),
        },
        ..Open::default()
    };
    cx.update(|cx| paddock_sample::open(&asked, cx));
    cx.run_until_parked();
    assert!(main.shows("Asked to open 1 files and 0 links"));
    cx.update(|cx| paddock_sample::open(&Open::default(), cx));
    cx.run_until_parked();
    assert!(main.shows("Asked to open 1 files and 0 links"), "nothing to open changes nothing");
}

#[gpui::test(iterations = 20)]
fn the_place_with_the_messages_shows_each_kind(cx: &mut TestAppContext) {
    let main = started(cx);
    main.click("notices").click("post-update").click("post-save");
    assert!(main.shows("Version 1.4 is ready") && main.shows("summary.json was not saved"));
    main.click("notice-primary-2");
    assert!(main.shows("The disk is still not connected."));
    main.click("notice-secondary-2");
    assert!(!main.shows("summary.json was not saved"));
}

#[gpui::test(iterations = 20)]
fn the_place_with_the_charts_shows_each_kind(cx: &mut TestAppContext) {
    let main = started(cx);
    main.click("charts");
    for said in ["All programs", "Expected", "No readings yet", "chart-why"] {
        assert!(main.shows(said), "{said}");
    }
}

#[gpui::test(iterations = 20)]
fn the_past_messages_have_a_place_also_when_the_window_was_closed(cx: &mut TestAppContext) {
    let main = started(cx);
    cx.update(|cx| {
        windows::to_front("main", cx);
        paddock_sample::notices::post("copied", cx);
    });
    main.click("past");
    assert!(main.shows("list-row-1") && main.shows("list-new-1"));
    // Coming back makes the list anew, and what was seen is read.
    main.click("notices").click("past");
    assert!(main.shows("list-row-1") && !main.shows("list-new-1"));
    main.click_close();
    cx.update(paddock_sample::notices::show_past);
    assert!(named("main", cx).shows("list-row-1"));
    cx.update(paddock_sample::notices::show_past);
    cx.run_until_parked();
    assert!(named("main", cx).shows("list-row-1"));
}

#[gpui::test]
fn the_place_with_the_jobs_copies_and_stops(cx: &mut TestAppContext) {
    let main = started(cx);
    main.click("health-place").click("copy");
    main.click("job-cancel-1");
    cx.executor().advance_clock(std::time::Duration::from_secs(1));
    assert!(main.shows("It stopped at: Finding files. The files that were copied stay."));
    main.click("stop-store");
    assert!(main.shows("health-repair-store") && main.shows("Log store: Stopped"));
}

/// Whoever checks the finished package starts the program itself with this flag, also while a copy of it runs: here this test holds its place.
/// Not on macOS: a program that didn't know the flag would open its window on the screen of whoever runs the tests. The check of a finished
/// package runs there too.
#[cfg(not(target_os = "macos"))]
#[test]
fn the_built_program_tests_itself_and_leaves_nothing() {
    use paddock_env::{AppDirs, AppId, MapVars, Os};
    let mut program = paddock_testkit::TestCommand::new(env!("CARGO_BIN_EXE_paddock-sample"));
    let folder = program.private_dir().to_owned();
    let home = folder.join("sample");
    program.env("PADDOCK_SAMPLE_HOME", &home).arg(paddock_proc::self_test::FLAG);
    // The name of a file as an old disk has it: Latin-1, and no text here.
    #[cfg(unix)]
    program.arg(<std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(b"caf\xe9.txt"));
    let runs = |home: &std::path::Path| {
        let id = AppId::new(paddock_sample::SPEC.id, paddock_sample::SPEC.name).unwrap();
        let vars = MapVars::new().with("PADDOCK_SAMPLE_HOME", home);
        let dirs = AppDirs::resolve(&id, Os::current(), &vars, None, true).unwrap();
        paddock_desktop::app::Program::begin(&paddock_sample::SPEC, dirs, &Asked::default(), Duration::ZERO, || None).unwrap()
    };
    let mut check = || {
        let before = everything(&folder);
        let done = program.output().unwrap();
        let said = String::from_utf8(done.stdout).unwrap();
        assert!(done.status.success() && said.contains("ok executable"), "{said}");
        assert_eq!(everything(&folder), before);
    };
    check();
    let running = runs(&home);
    assert!(running.is_some());
    check();
}

/// What the folder holds, at each depth.
#[cfg(not(target_os = "macos"))]
fn everything(folder: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut all = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap() {
        let entry = entry.unwrap();
        if entry.file_type().unwrap().is_dir() {
            all.extend(everything(&entry.path()));
        }
        all.push(entry.path());
    }
    all.sort();
    all
}

/// A start without a desktop, on one that isn't there, and on one without a keyboard and a mouse. None may leave the mark of a crash.
#[cfg(target_os = "linux")]
#[test]
fn no_seat_is_said_in_words() {
    use paddock_env::{AppDirs, AppId, MapVars, Os};
    let start = |name: &str, value: &str, folder: &std::path::Path| {
        let mut program = paddock_testkit::TestCommand::new(env!("CARGO_BIN_EXE_paddock-sample"));
        let home = program.private_dir().join("sample");
        program.env("PADDOCK_SAMPLE_HOME", &home).env("XDG_RUNTIME_DIR", folder);
        // An earlier run stopped because of a fault. The next start at the screen has to ask how to go on.
        let id = AppId::new(paddock_sample::SPEC.id, paddock_sample::SPEC.name).unwrap();
        let vars = MapVars::new().with("PADDOCK_SAMPLE_HOME", &home);
        let dirs = AppDirs::resolve(&id, Os::current(), &vars, None, true).unwrap();
        dirs.ensure().unwrap();
        let record = dirs.data().join("crash-app.json");
        std::fs::write(&record, "{}").unwrap();
        program.env_remove("WAYLAND_DISPLAY").env_remove("DISPLAY").env(name, value);
        let done = program.output().unwrap();
        let said = String::from_utf8(done.stderr).unwrap();
        assert_eq!(done.status.code(), Some(1), "{said}");
        assert!(!said.contains("panicked"), "{said}");
        let left = everything(&home);
        assert!(!left.iter().any(|f| f.ends_with("running.json")), "{left:?}");
        assert!(record.exists(), "{left:?}");
        said
    };
    let folder = paddock_testkit::tempdir();
    let said = start("DISPLAY", "", folder.path());
    assert!(said.contains("There is no desktop to open a window on"), "{said}");
    for name in ["WAYLAND_DISPLAY", "DISPLAY"] {
        let said = start(name, ":987", folder.path());
        assert!(said.contains("The desktop can't be reached"), "{name}: {said}");
    }
    let desktop = std::os::unix::net::UnixListener::bind(folder.path().join("empty")).unwrap();
    let answers = std::thread::spawn(move || offers_nothing(&desktop));
    let said = start("WAYLAND_DISPLAY", "empty", folder.path());
    assert!(said.contains("This desktop has no keyboard and no mouse"), "{said}");
    answers.join().unwrap();
}

/// A Wayland desktop that has nothing to offer. A program asks for the list (12 bytes, with the number it gives the list) and whether the
/// list is complete (12 bytes, with the number of the answer).
#[cfg(target_os = "linux")]
fn offers_nothing(desktop: &std::os::unix::net::UnixListener) {
    use std::io::{Read, Write};
    let (mut program, _) = desktop.accept().unwrap();
    let mut asked = [0; 24];
    program.read_exact(&mut asked).unwrap();
    let answer = u32::from_ne_bytes(asked[20..].try_into().unwrap());
    // Of the answer: its first event, 12 bytes long, with a number that means nothing here.
    let done: Vec<u8> = [answer, 12 << 16, 0].iter().flat_map(|word| word.to_ne_bytes()).collect();
    program.write_all(&done).unwrap();
}
