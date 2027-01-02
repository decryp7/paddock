use gpui::component::IconName;
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look, Theme};
use gpui::{
    AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement, ParentElement, Render, Styled, TestAppContext, WeakEntity,
    Window, div, px,
};
use paddock_desktop::frame::{Frame, window_options};
use paddock_desktop::sidebar::{Entry, Mark, Sidebar};
use paddock_desktop::{layout, windows};
use std::path::PathBuf;

struct Main {
    bar: Entity<Sidebar>,
    focus: FocusHandle,
}

impl Render for Main {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shown = format!("page-{}", self.bar.read(cx).chosen());
        let field = div().size_full().track_focus(&self.focus).debug_selector(move || shown.clone());
        Frame::new("Main").sidebar(&self.bar).status("Ready", "").child(field)
    }
}

struct App {
    cx: TestAppContext,
    page: Page,
    bar: WeakEntity<Sidebar>,
}

fn entries() -> Vec<Entry> {
    vec![
        Entry::new("home", IconName::LayoutDashboard, "Dashboard").heading("Now"),
        Entry::new("network", IconName::Globe, "Network"),
        Entry::new("reports", IconName::BookOpen, "Reports").heading("Earlier"),
        Entry::new("extras", IconName::Settings, "Extras").at_foot(),
    ]
}

impl App {
    fn new(cx: &TestAppContext, width: f32, file: Option<PathBuf>, entries: Vec<Entry>) -> Self {
        let cx = start(cx, Look::new(Accent::GRAPHITE), |cx| layout::start_with(file, cx));
        cx.executor().allow_parking();
        let bar = cx.update(|cx| cx.new(|cx| Sidebar::new(entries, cx)));
        let (of, bar) = (bar.clone(), bar.downgrade());
        cx.update(|cx| {
            drop(windows::show("main", window_options(), cx, move |window, cx| {
                cx.new(|cx| {
                    let focus = cx.focus_handle();
                    focus.focus(window, cx);
                    Main { bar: of, focus }
                })
            }));
        });
        cx.run_until_parked();
        let page = Page::new("main window", cx.read(|cx| windows::get("main", cx)).unwrap(), &cx);
        page.resize(width, 500.0);
        Self { cx, page, bar }
    }

    fn chosen(&self) -> &'static str {
        self.cx.read(|cx| self.bar.read_with(cx, |bar, _| bar.chosen())).unwrap()
    }

    fn change(&self, f: impl FnOnce(&mut Sidebar, &mut Context<Sidebar>)) {
        self.cx.update(|cx| self.bar.update(cx, f)).unwrap();
        self.cx.run_until_parked();
    }
}

#[gpui::test]
fn a_click_and_the_keys_go_to_a_page(cx: &mut TestAppContext) {
    let app = App::new(cx, 1000.0, None, entries());
    assert!(app.page.shows("page-home"));
    app.page.click("network");
    assert!(app.page.shows("page-network"));
    app.page.press("down").press("enter");
    assert_eq!(app.chosen(), "reports");
    // Round the ends, the one at the foot too.
    for (keys, to) in [("end", "extras"), ("down", "home"), ("up", "extras"), ("home", "home")] {
        app.page.press(keys).press("enter");
        assert_eq!(app.chosen(), to, "{keys}");
    }
    app.change(|bar, cx| bar.go("nowhere", cx));
    assert_eq!(app.chosen(), "home");
}

#[gpui::test]
fn it_has_the_sizes_of_the_look(cx: &mut TestAppContext) {
    let app = App::new(cx, 1000.0, None, entries());
    let sizes = app.cx.read(|cx| Theme::get(cx).layout);
    let of = |name| app.page.bounds(name).unwrap();
    assert_eq!(of("page-home").left(), sizes.sidebar_width);
    assert_eq!(app.page.whole("network").size.height, px(32.0));
    app.page.click("sidebar");
    assert_eq!(of("page-home").left(), sizes.sidebar_collapsed);
}

#[gpui::test]
fn a_mark_is_seen_with_words_and_with_icons(cx: &mut TestAppContext) {
    let app = App::new(cx, 1000.0, None, entries());
    let mark = Mark {
        text: "3".into(),
        says: "3 connections are new".into(),
    };
    let set = |mark| app.change(|bar, cx| bar.mark("network", mark, cx));
    set(Some(mark));
    for width in [1000.0, 600.0] {
        app.page.resize(width, 500.0);
        let (mark, row) = (app.page.bounds("mark-network").unwrap(), app.page.bounds("network").unwrap());
        assert!(row.contains(&mark.center()), "{width}");
    }
    set(None);
    assert!(!app.page.shows("mark-network"));
}

#[gpui::test]
fn whoever_folds_it_finds_it_folded_at_the_next_start(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let file = folder.path().join("layout.json");
    let page_at = |app: &App| app.page.bounds("page-home").unwrap().left();
    for before in [px(216.0), px(56.0), px(216.0)] {
        let app = App::new(cx, 1000.0, Some(file.clone()), entries());
        assert_eq!(page_at(&app), before);
        app.page.click("sidebar");
        assert_ne!(page_at(&app), before);
        app.cx.quit();
    }
}

#[gpui::test]
fn in_a_narrow_window_it_opens_over_the_page(cx: &mut TestAppContext) {
    for (width, beside) in [(600.0, true), (380.0, false)] {
        let app = App::new(cx, width, None, entries());
        assert_eq!(app.page.shows("network"), beside, "{width}");
        let page = app.page.bounds("page-home").unwrap();
        app.page.click("sidebar");
        assert!(app.page.shows("sidebar-over"));
        assert_eq!(app.page.bounds("page-home").unwrap(), page, "the page stays where it is");
        app.page.click("network");
        assert!(!app.page.shows("sidebar-over") && app.page.shows("page-network"));
        // Without a choice: Escape, the button again, and a click beside it. The focus goes back.
        let ways: [fn(&Page); 3] = [
            |page| {
                page.press("escape");
            },
            |page| {
                page.click("sidebar");
            },
            |page| {
                let free = page.bounds("sidebar-scrim").unwrap();
                page.click_at(gpui::point(free.right() - px(10.0), free.center().y));
            },
        ];
        for (n, way) in ways.into_iter().enumerate() {
            let focused = || {
                app.cx
                    .clone()
                    .update(|cx| app.page.window().update(cx, |_, w, cx| w.focused(cx)).unwrap())
            };
            let before = focused();
            app.page.click("sidebar");
            assert!(app.page.shows("sidebar-over"), "{n}");
            // Tab stays in it: once round, and one further.
            let inside = focused();
            for _ in 0..entries().len() {
                app.page.press("tab");
                assert_ne!(focused(), before, "{n}");
            }
            assert_eq!(focused(), inside, "{n}");
            way(&app.page);
            assert_eq!(focused(), before, "{n}");
            assert!(!app.page.shows("sidebar-over"), "{n}");
            assert_eq!(app.chosen(), "network");
        }
    }
}

#[gpui::test]
fn many_pages_scroll_and_the_foot_stays(cx: &mut TestAppContext) {
    const IDS: [&str; 22] = [
        "a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n", "o", "p", "q", "r", "s", "t", "u", "v",
    ];
    let mut many: Vec<_> = IDS.iter().map(|id| Entry::new(id, IconName::Info, *id)).collect();
    many.push(Entry::new("foot", IconName::Settings, "Settings").at_foot());
    let app = App::new(cx, 1000.0, None, many);
    let foot = app.page.bounds("foot").unwrap();
    app.page.click("a").press("up").press("up");
    let last = app.page.bounds("v").unwrap();
    assert!(last.bottom() <= foot.top(), "{last:?} {foot:?}");
    assert_eq!(app.page.bounds("foot").unwrap(), foot);
}
