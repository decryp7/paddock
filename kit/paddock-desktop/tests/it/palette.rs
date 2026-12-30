use futures::FutureExt;
use gpui::component::IconName;
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{
    AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement, Render, Styled, TestAppContext, Window, div,
    px,
};
use paddock_desktop::frame::{Frame, window_options};
use paddock_desktop::menus::{self, Command, Entry, Menu};
use paddock_desktop::sidebar::{self, Sidebar};
use paddock_desktop::{dialogs, layout, palette, windows};
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

struct Main {
    bar: Option<Entity<Sidebar>>,
    focus: FocusHandle,
}

impl Render for Main {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = self.bar.as_ref().map_or("page", |bar| bar.read(cx).chosen());
        let page = div()
            .size_full()
            .track_focus(&self.focus)
            .debug_selector(move || format!("page-{shown}"));
        let frame = Frame::new("Main").child(page);
        match &self.bar {
            Some(bar) => frame.sidebar(bar),
            None => frame,
        }
    }
}

struct App {
    cx: TestAppContext,
    page: Page,
    ran: Rc<RefCell<Vec<&'static str>>>,
}

impl App {
    fn new(cx: &TestAppContext, pages: bool, file: Option<PathBuf>) -> Self {
        let cx = start(cx, Look::new(Accent::GRAPHITE), |cx| layout::start_with(file, cx));
        cx.executor().allow_parking();
        cx.update(|cx| {
            drop(windows::show("main", window_options(), cx, move |window, cx| {
                let entries = [
                    sidebar::Entry::new("home", IconName::LayoutDashboard, "Dashboard"),
                    sidebar::Entry::new("network", IconName::Globe, "Network"),
                ];
                let bar = pages.then(|| cx.new(|cx| Sidebar::new(entries, cx)));
                let focus = cx.focus_handle();
                focus.focus(window, cx);
                cx.new(|_| Main { bar, focus })
            }));
        });
        cx.run_until_parked();
        let page = Page::new("main", cx.read(|cx| windows::get("main", cx)).unwrap(), &cx);
        page.resize(900.0, 600.0);
        cx.update(|cx| page.window().update(cx, |_, w, _| w.activate_window())).unwrap();
        let ran = Rc::<RefCell<Vec<_>>>::default();
        let command = |id: &'static str, label: &str| {
            let ran = ran.clone();
            Command::new(id, label, move |_| ran.borrow_mut().push(id))
        };
        let [all, go] = palette::commands();
        let file = [
            command("report", "Export report..."),
            command("import", "Import settings...").off(true),
        ];
        let view = [all, go, command("dark", "Dark theme").keys("Mod+D")];
        let menus = vec![
            Menu::new("file", "File", file.map(Entry::from)),
            Menu::new("view", "View", view.map(Entry::from)),
        ];
        cx.update(|cx| menus::set("Sample", menus, cx)).unwrap();
        Self { cx, page, ran }
    }

    fn ran(&self) -> Vec<&'static str> {
        self.ran.borrow_mut().drain(..).collect()
    }

    fn top(&self, name: &str) -> f32 {
        self.page.bounds(name).unwrap().top().into()
    }
}

#[gpui::test]
fn a_command_is_found_and_runs(cx: &mut TestAppContext) {
    let app = App::new(cx, false, None);
    app.page.press("secondary-shift-p");
    assert!(app.page.shows("palette-report") && app.page.shows("palette-dark"));
    assert!(!app.page.shows("palette-palette.commands"), "its own commands aren't there");
    app.page.type_text("theme");
    assert!(app.page.shows("palette-dark") && !app.page.shows("palette-report"));
    app.page.press("enter");
    assert_eq!(app.ran(), ["dark"]);
    assert!(!app.page.shows("palette"));
    // With the pointer.
    app.page.press("secondary-shift-p").click("palette-report");
    assert_eq!(app.ran(), ["report"]);
}

#[gpui::test]
fn the_arrows_choose_and_go_round(cx: &mut TestAppContext) {
    let app = App::new(cx, false, None);
    for (keys, runs) in [
        ("enter", "report"),
        ("up enter", "dark"),
        ("pagedown enter", "dark"),
        ("down down down enter", "report"),
    ] {
        // The order of the menus, whatever was used before.
        app.cx.update(|cx| layout::start_with(None, cx));
        let app = App::new(&app.cx, false, None);
        app.page.press("secondary-shift-p").press(keys);
        assert_eq!(app.ran(), [runs], "{keys}");
    }
}

#[gpui::test]
fn a_command_that_is_off_is_seen_and_does_nothing(cx: &mut TestAppContext) {
    let app = App::new(cx, false, None);
    app.page
        .press("secondary-shift-p")
        .type_text("import")
        .press("enter")
        .click("palette-import");
    assert_eq!(app.ran(), [""; 0]);
    assert!(app.page.shows("palette-import"));
}

#[gpui::test]
fn it_closes_and_the_focus_goes_back(cx: &mut TestAppContext) {
    let app = App::new(cx, false, None);
    let focused = || {
        app.cx
            .clone()
            .update(|cx| app.page.window().update(cx, |_, w, cx| w.focused(cx)).unwrap())
    };
    let before = focused();
    let ways: [fn(&Page); 3] = [
        |page| {
            page.press("escape");
        },
        |page| {
            page.click_at(gpui::point(px(20.0), px(500.0)));
        },
        |page| {
            page.press("enter");
        },
    ];
    for (n, way) in ways.into_iter().enumerate() {
        app.page.press("secondary-shift-p");
        assert!(app.page.shows("palette"));
        app.page.press("tab tab");
        assert_ne!(focused(), before, "Tab stays in it");
        // A click in it is none beside it.
        app.page.click("palette-input");
        assert!(app.page.shows("palette"));
        way(&app.page);
        assert!(!app.page.shows("palette"), "{n}");
        assert_eq!(focused(), before, "{n}");
    }
}

#[gpui::test]
fn what_matches_nothing_is_said_and_a_typo_is_guessed(cx: &mut TestAppContext) {
    let app = App::new(cx, false, None);
    app.page.press("secondary-shift-p").type_text("zzzz");
    assert!(app.page.shows("palette-says"));
    app.page.press("enter escape secondary-shift-p").type_text("exprot");
    assert!(app.page.shows("palette-says") && app.page.shows("palette-report"));
    app.page.press("enter");
    assert_eq!(app.ran(), ["report"]);
}

#[gpui::test]
fn a_page_of_the_sidebar_is_found(cx: &mut TestAppContext) {
    let app = App::new(cx, true, None);
    app.page.press("secondary-p").type_text("net");
    assert!(app.page.shows("palette-network") && !app.page.shows("palette-dark"));
    app.page.press("enter");
    assert!(app.page.shows("page-network") && !app.page.shows("palette"));
    // The sign before the text leads to the commands, and without it one is among the pages again.
    app.page.press("secondary-p").type_text(">dark");
    assert!(app.page.shows("palette-dark"));
    app.page.press("escape secondary-shift-p");
    assert!(app.page.shows("palette-dark"));
    app.page.press("backspace");
    assert!(app.page.shows("palette-home") && !app.page.shows("palette-dark"));
}

/// The last ones stand first, also after a restart.
#[gpui::test]
fn what_was_used_lately_stands_first(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let file = folder.path().join("layout.json");
    let app = App::new(cx, false, Some(file.clone()));
    app.page.press("secondary-shift-p");
    assert!(app.top("palette-report") < app.top("palette-dark"));
    app.page.click("palette-dark").press("secondary-shift-p");
    assert!(app.top("palette-dark") < app.top("palette-report"));
    app.cx.quit();
    let app = App::new(cx, false, Some(file));
    app.page.press("secondary-shift-p");
    assert!(app.top("palette-dark") < app.top("palette-report"));
}

#[gpui::test]
fn a_command_from_elsewhere_closes_it_and_runs(cx: &mut TestAppContext) {
    let app = App::new(cx, false, None);
    app.page.press("secondary-shift-p secondary-d");
    assert_eq!((app.ran(), app.page.shows("palette")), (vec!["dark"], false), "by its keys");
    app.page.press("secondary-shift-p");
    let action = app
        .cx
        .read(|cx| cx.get_menus())
        .unwrap()
        .into_iter()
        .flat_map(|m| m.items)
        .find_map(|item| match item {
            gpui::OwnedMenuItem::Action { name, action, .. } if name == "Dark theme" => Some(action),
            _ => None,
        });
    app.cx.update(|cx| cx.dispatch_action(&*action.unwrap()));
    app.cx.run_until_parked();
    assert_eq!(
        (app.ran(), app.page.shows("palette")),
        (vec!["dark"], false),
        "by the system's menu bar"
    );
}

#[gpui::test]
fn a_long_text_stays_in_the_window(cx: &mut TestAppContext) {
    let app = App::new(cx, false, None);
    app.page.press("secondary-shift-p").type_text(&"zq ".repeat(1500));
    assert!(app.page.bounds("palette-says").unwrap().size.height <= px(80.0));
    assert!(app.page.bounds("palette").unwrap().bottom() <= px(600.0));
}

/// The person answers first. The palette stands in the window that waits, and a command would run behind the question.
#[gpui::test]
fn while_a_dialog_asks_nothing_runs(cx: &mut TestAppContext) {
    let app = App::new(cx, false, None);
    let question = dialogs::Question {
        title: "A question".into(),
        message: "Yes?".into(),
        choices: vec![],
    };
    let mut asked = app.cx.update(|cx| dialogs::ask(app.page.window(), question, cx));
    app.cx.run_until_parked();
    let dialog = app.cx.read(|cx| dialogs::blocking(app.page.window().window_id(), cx)).unwrap();
    let dialog = Page::new("dialog", dialog, &app.cx);
    dialog.press("secondary-shift-p");
    assert!(!dialog.shows("palette") && !app.page.shows("palette"));
    assert!((&mut asked).now_or_never().is_none());
    dialog.press("escape");
}
