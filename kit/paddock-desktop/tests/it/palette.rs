use futures::FutureExt;
use gpui::component::IconName;
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{
    AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement, OwnedMenuItem, ParentElement, Render, Styled,
    TestAppContext, Window, div, px,
};
use paddock_desktop::frame::{Frame, window_options};
use paddock_desktop::menus::{self, Command, Entry, Menu};
use paddock_desktop::sidebar::{self, Sidebar};
use paddock_desktop::{dialogs, layout, palette, windows};
use std::cell::{Cell, RefCell};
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

/// Such as "Select all": it acts on what the person was at before.
#[gpui::test]
fn a_command_finds_the_keyboard_back_in_its_place(cx: &mut TestAppContext) {
    let app = App::new(cx, false, None);
    let window = app.page.window();
    let focus = app
        .cx
        .update(|cx| window.update(cx, |_, window, cx| window.focused(cx)).unwrap().unwrap());
    let seen = Rc::<RefCell<Vec<bool>>>::default();
    let says = seen.clone();
    let look = Command::new("look", "Look", move |cx| {
        let back = window.update(cx, |_, window, _| focus.is_focused(window)).unwrap();
        says.borrow_mut().push(back);
    });
    let [all, _] = palette::commands();
    let menus = vec![Menu::new("view", "View", [all, look].map(Entry::from))];
    app.cx.update(|cx| menus::set("Sample", menus, cx)).unwrap();
    app.page.press("secondary-shift-p").press("enter");
    app.page.press("secondary-shift-p").click("palette-look");
    assert_eq!(*seen.borrow(), [true, true], "by the keyboard, and with the pointer");
}

#[gpui::test]
fn the_arrows_choose_and_go_round(cx: &mut TestAppContext) {
    let app = App::new(cx, false, None);
    for (keys, runs) in [
        ("enter", "report"),
        ("up enter", "dark"),
        ("pagedown enter", "dark"),
        ("pagedown pageup enter", "report"),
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
        .click_off("palette-import");
    assert_eq!(app.ran(), [""; 0]);
    assert!(app.page.shows("palette-import"));
}

/// Commands whose own place is a page: the menu bar would only get longer.
#[gpui::test]
fn a_menu_can_stand_in_the_palette_alone(cx: &mut TestAppContext) {
    let app = App::new(cx, false, None);
    let (ran, busy) = (app.ran.clone(), Rc::new(Cell::new(false)));
    let now = busy.clone();
    let check = Command::new("check", "Run again", move |_| ran.borrow_mut().push("check")).off_while(move |_| now.get());
    let menus = |entry: Command| {
        let [all, _] = palette::commands();
        let pages = Entry::Submenu("Why slow".into(), vec![entry.into()]);
        vec![
            Menu::new("view", "View", [Entry::from(all)]),
            Menu::new("pages", "Pages", [pages]).in_palette(),
        ]
    };
    app.cx.update(|cx| menus::set("Sample", menus(check), cx)).unwrap();
    app.cx.run_until_parked();
    let bar: Vec<_> = app
        .cx
        .read(|cx| cx.get_menus())
        .unwrap()
        .iter()
        .map(|m| m.name.to_string())
        .collect();
    assert!(bar.contains(&"View".into()) && !bar.contains(&"Pages".into()), "{bar:?}");
    // It is found by the name of its page.
    app.page.press("secondary-shift-p").type_text("slow").press("enter");
    assert_eq!(app.ran(), ["check"]);
    // Off is asked anew each time: when the palette opens, and once more when the command is to run.
    app.page.press("secondary-shift-p").type_text("slow");
    busy.set(true);
    app.page.press("enter");
    assert_eq!((app.ran(), app.page.shows("palette")), (vec![], false));
    app.page.press("secondary-shift-p").type_text("slow").press("enter");
    assert_eq!((app.ran(), app.page.shows("palette-check")), (vec![], true));
    // One name for two commands is refused across both parts.
    let mut both = menus(Command::new("same", "Two", |_| ()));
    both.push(Menu::new("help", "Help", [Entry::from(Command::new("same", "Two too", |_| ()))]));
    assert!(app.cx.update(|cx| menus::set("Sample", both, cx)).is_err());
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

/// The rows end with the 50th, and below them stands how many there are.
#[gpui::test]
fn a_cut_list_says_how_many_there_are(cx: &mut TestAppContext) {
    let app = App::new(cx, false, None);
    let [all, _] = palette::commands();
    let many = (0..312).map(|n| Command::new(&format!("one-{n}"), format!("Open report {n}"), |_| ()));
    let menus = vec![Menu::new("view", "View", std::iter::once(all).chain(many).map(Entry::from))];
    app.cx.update(|cx| menus::set("Sample", menus, cx)).unwrap();
    app.page.press("secondary-shift-p");
    let words = "The first 50 of 312. Type on to see fewer.";
    for typed in ["", "report"] {
        app.page.type_text(typed);
        let (words, palette) = (app.page.bounds(words).unwrap(), app.page.bounds("palette").unwrap());
        assert!(words.top() > palette.top() && words.bottom() <= palette.bottom(), "{typed}");
    }
    app.page.type_text(" 311");
    assert!(app.page.shows("palette-one-311") && !app.page.shows(words));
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

fn from_the_system_menu(app: &App, label: &str) {
    let menus = app.cx.read(|cx| cx.get_menus()).unwrap();
    let action = menus.into_iter().flat_map(|m| m.items).find_map(|item| match item {
        OwnedMenuItem::Action { name, action, .. } if name == label => Some(action),
        _ => None,
    });
    app.cx.update(|cx| cx.dispatch_action(&*action.expect("the menu has it")));
    app.cx.run_until_parked();
}

fn focused(app: &App) -> Option<FocusHandle> {
    app.cx.update(|cx| app.page.window().update(cx, |_, w, cx| w.focused(cx)).unwrap())
}

#[gpui::test]
fn escape_after_a_click_on_what_is_off(cx: &mut TestAppContext) {
    let app = App::new(cx, false, None);
    let before = focused(&app);
    app.page.press("secondary-shift-p").click_off("palette-import").type_text("dark");
    assert!(
        app.page.shows("palette-dark") && !app.page.shows("palette-import"),
        "the field hears what is typed"
    );
    app.page.press("escape");
    assert!(!app.page.shows("palette"));
    assert_eq!(focused(&app), before);
}

struct WithBar(FocusHandle);

impl Render for WithBar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let bar = div().h(px(30.0)).children(menus::bar(window, cx));
        Frame::new("Bar").child(bar).child(div().size_full().track_focus(&self.0))
    }
}

#[gpui::test]
fn the_palette_over_an_open_menu_gives_the_keyboard_back(cx: &mut TestAppContext) {
    let app = App::new(cx, false, None);
    app.cx.update(|cx| {
        drop(windows::show("bar", window_options(), cx, |window, cx| {
            let focus = cx.focus_handle();
            focus.focus(window, cx);
            cx.new(|_| WithBar(focus))
        }));
    });
    app.cx.run_until_parked();
    let page = Page::new("bar", app.cx.read(|cx| windows::get("bar", cx)).unwrap(), &app.cx);
    app.cx.update(|cx| page.window().update(cx, |_, w, _| w.activate_window())).unwrap();
    let app = App { page, ..app };
    let before = focused(&app);
    let keys = || {
        app.page.press("secondary-shift-p");
    };
    let open: [&dyn Fn(); 2] = [&keys, &|| from_the_system_menu(&app, "All commands...")];
    for open in open {
        app.page.click("File");
        assert!(app.page.shows("menu-0"));
        open();
        assert!(app.page.shows("palette") && !app.page.shows("menu-0"));
        app.page.press("escape");
        assert!(!app.page.shows("palette"));
        assert_eq!(focused(&app), before);
    }
}

fn other_button(button: gpui::MouseButton, cx: &TestAppContext) {
    let app = App::new(cx, false, None);
    app.page.press("secondary-shift-p");
    let at = app.page.bounds("palette-import").unwrap().center();
    let mut cx = gpui::VisualTestContext::from_window(app.page.window(), &app.cx);
    cx.simulate_mouse_down(at, button, gpui::Modifiers::default());
    cx.simulate_mouse_up(at, button, gpui::Modifiers::default());
    cx.run_until_parked();
    app.page.type_text("dark");
    assert!(!app.page.shows("palette-import"), "the field no longer hears");
    app.page.press("escape");
    assert!(!app.page.shows("palette"), "Esc is dead");
}

#[gpui::test]
fn a_press_of_the_right_button(cx: &mut TestAppContext) {
    other_button(gpui::MouseButton::Right, cx);
}

#[gpui::test]
fn a_press_of_the_middle_button(cx: &mut TestAppContext) {
    other_button(gpui::MouseButton::Middle, cx);
}
