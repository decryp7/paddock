use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{AnyView, AppContext, Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, TestAppContext, Window, div, px};
use paddock_desktop::frame::window_options;
use paddock_desktop::tray::{
    self, Drawn, Event, MAX_ITEMS, Memory, Place, Popover, Program, Rect, SHOW_ID, TrayEntry, TrayView, check, item,
};
use paddock_desktop::windows::{self, By, Step};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

struct Content;

/// Higher than any display.
struct Tall;

impl Render for Content {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().h(px(100.0)).debug_selector(|| "content".into()).child("content")
    }
}

impl Render for Tall {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .child(div().h(px(3000.0)))
            .child(div().h(px(20.0)).debug_selector(|| "last".into()))
    }
}

fn show(name: &'static str, cx: &mut gpui::App) {
    drop(windows::show(name, window_options(), cx, |_, cx| cx.new(|_| Content)));
}

fn view(state: &str) -> TrayView {
    let menu = vec![
        item(SHOW_ID, "Show window"),
        item("sync", "Sync now"),
        TrayEntry::Separator,
        item("pd.quit", "Quit"),
    ];
    TrayView::new(state, menu, "idle")
}

struct App {
    cx: TestAppContext,
    icon: Rc<Memory>,
    acted: Rc<RefCell<Vec<String>>>,
    ended: Rc<Cell<bool>>,
    seen: Rc<RefCell<Vec<bool>>>,
}

impl App {
    fn new(cx: &TestAppContext, icon: Rc<Memory>, popover: bool) -> Self {
        Self::make(cx, icon, popover.then_some(|cx| cx.new(|_| Content).into()))
    }

    fn make(cx: &TestAppContext, icon: Rc<Memory>, content: Option<fn(&mut gpui::App) -> AnyView>) -> Self {
        Self::with(cx, icon, vec![], content)
    }

    fn with(cx: &TestAppContext, icon: Rc<Memory>, items: Vec<tray::Item>, content: Option<fn(&mut gpui::App) -> AnyView>) -> Self {
        let (acted, ended) = (Rc::<RefCell<Vec<String>>>::default(), Rc::new(Cell::new(false)));
        let seen = Rc::<RefCell<Vec<bool>>>::default();
        let (told, end, saw) = (acted.clone(), ended.clone(), seen.clone());
        let make = icon.give();
        let cx = start(cx, Look::new(Accent::GRAPHITE), |cx| {
            let program = Program {
                show: Box::new(|cx| show("main", cx)),
                quit: Box::new(move |_| end.set(true)),
                act: Box::new(move |id, _| told.borrow_mut().push(id.into())),
                popover: content.map(|content| Popover {
                    width: 300.0,
                    build: Box::new(move |_, cx| content(cx)),
                }),
                seen: Box::new(move |yes, _| saw.borrow_mut().push(yes)),
            };
            tray::start(&view("Idle"), items, program, cx, make);
            // The same on each system, and no test asks for the real desktop.
            tray::like("macos", || None, cx);
            show("main", cx);
        });
        Self {
            cx,
            icon,
            acted,
            ended,
            seen,
        }
    }

    /// With a popover, and the icon at the upper or lower edge of the display.
    fn with_popover(cx: &TestAppContext, at_the_top: bool) -> Self {
        Self::new(cx, Rc::default(), true).at_the_edge(at_the_top)
    }

    fn at_the_edge(self, at_the_top: bool) -> Self {
        let app = self;
        let display = app.cx.read(|cx| cx.primary_display()).unwrap();
        let bottom = f64::from(f32::from(display.bounds().size.height));
        app.icon.place.set(Some(Place {
            rect: Rect {
                x: 500.0,
                y: if at_the_top { 0.0 } else { bottom - 30.0 },
                w: 30.0,
                h: 30.0,
            },
            display: display.id(),
        }));
        app
    }

    fn window(&self, name: &'static str) -> Option<Page> {
        self.cx.run_until_parked();
        let window = self.cx.read(|cx| windows::get(name, cx))?;
        Some(Page::new(name, window, &self.cx))
    }

    fn close(&self, name: &'static str) {
        self.window(name).unwrap().vanish();
    }

    /// The icon goes, and gives back what it showed.
    fn goes(&self) -> Option<TrayView> {
        let view = self.icon.view.borrow_mut().take();
        self.icon.refused.set(true);
        self.send(Event::Gone);
        view
    }

    fn pass(&self, seconds: u64) {
        self.cx.executor().advance_clock(Duration::from_secs(seconds));
        self.cx.run_until_parked();
    }

    fn send(&self, event: Event) {
        self.icon.send(event);
        self.cx.run_until_parked();
    }

    fn popover(&self) -> Option<Page> {
        self.window("tray")
    }

    fn opened(&self) -> Page {
        self.send(Event::Click);
        let popover = self.popover().expect("the popover is open");
        // The system gives a new window the focus. In memory nobody does.
        let window = popover.window();
        self.cx.update(|cx| window.update(cx, |_, w, _| w.activate_window())).unwrap();
        self.cx.run_until_parked();
        popover
    }

    /// The main window gets the focus.
    fn go_elsewhere(&self) {
        self.cx.update(|cx| windows::to_front("main", cx));
        self.cx.run_until_parked();
    }

    /// Afterwards the popover's first moments are over, and so is the click that closed it.
    fn wait(&self) {
        self.cx.executor().advance_clock(Duration::from_secs(1));
        self.cx.run_until_parked();
    }
}

#[gpui::test(iterations = 20)]
fn closing_keeps_the_app_in_the_tray(cx: &mut TestAppContext) {
    let app = App::new(cx, Rc::default(), false);
    app.close("main");
    assert!(app.window("main").is_none() && !app.ended.get());
    app.icon.choose("Show window");
    assert!(app.window("main").unwrap().shows("content"));
}

#[gpui::test(iterations = 20)]
fn a_main_window_that_vanished_opens_again(cx: &mut TestAppContext) {
    let app = App::new(cx, Rc::default(), false);
    app.close("main");
    // The menu may still name a window that is gone.
    app.send(Event::Menu("pd.window:second".into()));
    assert!(app.window("main").is_some());
    app.close("main");
    app.cx.update(|cx| show("second", cx));
    app.send(Event::Menu("pd.window:second".into()));
    assert!(app.window("main").is_none());
}

#[gpui::test(iterations = 20)]
fn without_a_tray_the_app_ends(cx: &mut TestAppContext) {
    let icon = Rc::new(Memory::default());
    icon.refused.set(true);
    let app = App::new(cx, icon, false);
    app.cx.update(|cx| show("second", cx));
    app.close("second");
    assert!(!app.ended.get());
    app.close("main");
    assert!(app.ended.get());
}

#[gpui::test]
fn the_popover_doesnt_keep_an_app_without_an_icon(cx: &mut TestAppContext) {
    let app = App::with_popover(cx, true);
    app.opened();
    *app.icon.view.borrow_mut() = None;
    app.close("main");
    assert!(app.ended.get());
}

#[gpui::test(iterations = 20)]
fn an_app_without_a_window_shows_one_when_the_icon_goes(cx: &mut TestAppContext) {
    let app = App::new(cx, Rc::default(), false);
    app.send(Event::Gone);
    app.pass(10);
    assert_eq!(app.cx.windows().len(), 1);
    app.close("main");
    app.goes();
    assert!(app.window("main").is_none(), "it may come back");
    app.pass(10);
    assert!(app.window("main").is_some());
}

/// At login the program is often there before the panel.
#[gpui::test(iterations = 20)]
fn an_icon_that_comes_late_opens_no_window(cx: &mut TestAppContext) {
    let app = App::new(cx, Rc::default(), false);
    app.close("main");
    let view = app.goes();
    app.pass(3);
    *app.icon.view.borrow_mut() = view;
    app.pass(10);
    assert!(app.cx.windows().is_empty());
}

/// An icon of a program without a window that the system never showed, and nothing said so.
#[gpui::test]
fn an_icon_that_was_refused_is_given_again(cx: &mut TestAppContext) {
    let icon = Rc::new(Memory::default());
    icon.dropped.replace(vec!["cpu".into()]);
    let app = App::with(cx, icon, vec![drawn("cpu"), drawn("memory")], None);
    app.pass(2);
    // A new picture doesn't make it: there can be two of them a second.
    app.icon.dropped.take();
    app.cx.read(|cx| {
        tray::set_items(vec![drawn("cpu"), drawn("memory")], cx).unwrap();
        assert!(!tray::shows("cpu", cx) && tray::shows("memory", cx));
    });
    app.pass(4);
    assert!(app.cx.read(|cx| tray::shows("cpu", cx)));
    // Hours later the looks are far apart. A new item is looked at soon again.
    app.pass(7200);
    app.icon.dropped.replace(vec!["disk".into()]);
    app.cx.read(|cx| tray::set_items(vec![drawn("cpu"), drawn("disk")], cx)).unwrap();
    app.icon.dropped.take();
    app.pass(2);
    assert!(app.cx.read(|cx| tray::shows("disk", cx)));
}

#[gpui::test]
fn the_program_hears_whether_its_icon_is_seen(cx: &mut TestAppContext) {
    let app = App::new(cx, Rc::default(), false);
    app.pass(2);
    app.pass(60);
    assert_eq!(*app.seen.borrow(), [true]);
    let view = app.goes();
    app.pass(9);
    assert_eq!(*app.seen.borrow(), [true], "it may come back");
    app.pass(1);
    app.pass(60);
    assert_eq!(*app.seen.borrow(), [true, false]);
    *app.icon.view.borrow_mut() = view;
    app.send(Event::Back);
    assert_eq!(*app.seen.borrow(), [true, false, true]);
}

/// Started at login, and nothing would ever show that it runs.
#[gpui::test]
fn a_program_without_a_window_whose_icon_never_came_shows_one(cx: &mut TestAppContext) {
    let app = App::new(cx, Rc::default(), false);
    app.close("main");
    app.icon.refused.set(true);
    app.icon.view.take();
    app.pass(2);
    app.pass(4);
    assert!(
        app.window("main").is_none() && app.seen.borrow().is_empty(),
        "the panel may be late"
    );
    app.pass(8);
    assert!(app.window("main").is_some());
    assert_eq!(*app.seen.borrow(), [false]);
}

/// A system in memory has no front, so this shows only what the system is asked for, and for which click.
#[gpui::test]
fn a_window_that_a_person_wants_comes_to_the_front_open_or_not(cx: &mut TestAppContext) {
    type Way = (By, fn(&App));
    // It has a popover, and the system doesn't say where the icon is: a click shows the main window then.
    let app = App::new(cx, Rc::default(), true);
    let steps = || app.cx.update(windows::steps);
    assert_eq!(steps(), [], "the one that opens at the start leaves the person alone");
    let ways: [Way; 3] = [
        (By::Menu, |app| app.send(Event::Menu(SHOW_ID.into()))),
        (By::Icon, |app| app.send(Event::Click)),
        (By::Dock, |app| app.cx.update(tray::reopen)),
    ];
    for (by, way) in ways {
        for open in [true, false] {
            if !open {
                app.close("main");
            }
            way(&app);
            assert!(app.window("main").is_some());
            assert_eq!(steps(), [Step::Asked(by), Step::Ahead(by)], "{by:?}, open: {open}");
        }
    }
    // What the program does by itself afterwards is nobody's wish any more.
    app.cx.update(|cx| {
        windows::to_front("main", cx);
        show("second", cx);
    });
    app.cx.run_until_parked();
    assert_eq!(steps(), []);
}

/// The person clicks once more while the window still opens.
#[gpui::test]
fn a_window_that_still_opens_comes_to_the_front_too(cx: &mut TestAppContext) {
    let app = App::new(cx, Rc::default(), false);
    app.close("main");
    app.cx.update(|cx| {
        show("main", cx);
        assert_eq!(windows::steps(cx), []);
        windows::for_a_person(By::Menu, cx, |cx| show("main", cx));
        assert_eq!(windows::steps(cx), [Step::Asked(By::Menu)]);
    });
    app.cx.run_until_parked();
    assert_eq!(app.cx.update(windows::steps), [Step::Ahead(By::Menu)]);
}

/// The popover takes the keyboard and leaves the program behind it the active one, and a quiet window leaves everything.
#[gpui::test]
fn the_popover_and_a_quiet_window_bring_nothing(cx: &mut TestAppContext) {
    let app = App::with_popover(cx, true);
    app.opened();
    app.cx.update(|cx| {
        let quiet = gpui::WindowOptions {
            focus: false,
            ..window_options()
        };
        let build = |_: &mut Window, cx: &mut gpui::App| cx.new(|_| Content);
        windows::for_a_person(By::Menu, cx, |cx| drop(windows::show("quiet", quiet, cx, build)));
    });
    assert!(app.window("quiet").is_some());
    assert_eq!(app.cx.update(windows::steps), []);
}

/// macOS doesn't say whether the person or the notch hides the icon.
#[gpui::test]
fn a_click_in_the_dock_leads_back(cx: &mut TestAppContext) {
    let app = App::new(cx, Rc::default(), false);
    app.close("main");
    app.cx.update(tray::reopen);
    assert!(app.window("main").is_some());
}

#[gpui::test]
fn the_menu_acts_and_quits_and_the_icon_goes(cx: &mut TestAppContext) {
    let app = App::new(cx, Rc::default(), false);
    app.icon.choose("Sync now");
    app.cx.run_until_parked();
    assert_eq!(*app.acted.borrow(), ["sync"]);
    app.icon.choose("Quit");
    app.cx.run_until_parked();
    assert!(app.ended.get() && app.icon.view.borrow().is_some());
    app.cx.update(|cx| cx.shutdown());
    assert!(app.icon.view.borrow().is_none());
}

#[gpui::test]
fn a_wrong_menu_is_refused_and_the_old_one_stays(cx: &mut TestAppContext) {
    let app = App::new(cx, Rc::default(), false);
    let twice = TrayView::new("Busy", vec![item("a", "One"), item("a", "Two")], "busy");
    app.cx.read(|cx| {
        assert!(tray::set(&twice, cx).is_err());
        assert_eq!(*app.icon.view.borrow(), Some(view("Idle")));
        tray::set(&view("Busy"), cx).unwrap();
        assert_eq!(*app.icon.view.borrow(), Some(view("Busy")));
    });
}

#[gpui::test]
fn an_entry_with_a_tick_acts_and_keeps_the_tick_of_the_program(cx: &mut TestAppContext) {
    let app = App::new(cx, Rc::default(), false);
    let with = |on| TrayView::new("Idle", vec![check("awake", "Keep awake", on), item("pd.quit", "Quit")], "idle");
    app.cx.read(|cx| tray::set(&with(true), cx)).unwrap();
    // The system turned it by itself.
    *app.icon.view.borrow_mut() = Some(with(false));
    app.icon.choose("Keep awake");
    app.cx.run_until_parked();
    assert_eq!(*app.acted.borrow(), ["awake"]);
    assert_eq!(*app.icon.view.borrow(), Some(with(true)));
}

fn drawn(id: &str) -> tray::Item {
    tray::Item {
        id: id.into(),
        tooltip: id.into(),
        pictures: vec![Drawn {
            width: 2,
            height: 1,
            rgba: [0; 8].into(),
        }],
        shape_only: true,
    }
}

#[gpui::test]
fn items_take_the_place_of_the_programs_icon_until_there_is_none(cx: &mut TestAppContext) {
    let app = App::new(cx, Rc::default(), false);
    app.cx.read(|cx| {
        let two = vec![drawn("cpu"), drawn("memory")];
        tray::set_items(two.clone(), cx).unwrap();
        assert_eq!(*app.icon.items.borrow(), two);
        // The menu is one for all.
        tray::set(&view("Busy"), cx).unwrap();
        assert_eq!(*app.icon.items.borrow(), two);
        assert_eq!(*app.icon.view.borrow(), Some(view("Busy")));
        tray::set_items(vec![], cx).unwrap();
        assert!(app.icon.items.borrow().is_empty());
        assert_eq!(*app.icon.view.borrow(), Some(view("Busy")));
    });
}

#[gpui::test]
fn the_first_items_are_there_from_the_start(cx: &mut TestAppContext) {
    let app = App::with(cx, Rc::default(), vec![drawn("cpu")], None);
    assert_eq!(*app.icon.items.borrow(), [drawn("cpu")]);
    app.cx.read(|cx| assert!(tray::shows("cpu", cx) && !tray::shows("memory", cx)));
    // Wrong ones leave the program with an icon all the same.
    let app = App::with(cx, Rc::default(), vec![drawn("")], None);
    assert!(app.icon.items.borrow().is_empty() && app.icon.view.borrow().is_some());
}

#[gpui::test]
fn wrong_items_are_refused_and_the_old_ones_stay(cx: &mut TestAppContext) {
    let app = App::new(cx, Rc::default(), false);
    let (mut torn, mut bare) = (drawn("torn"), drawn("bare"));
    torn.pictures[0].height = 2;
    bare.pictures.clear();
    let many = (0..=MAX_ITEMS).map(|n| drawn(&format!("item-{n}"))).collect();
    let wrong = [
        vec![drawn("a"), drawn("a")],
        vec![drawn("")],
        vec![drawn("a b")],
        vec![torn],
        vec![bare],
        many,
    ];
    app.cx.read(|cx| {
        tray::set_items(vec![drawn("cpu")], cx).unwrap();
        for (n, items) in wrong.into_iter().enumerate() {
            assert!(tray::set_items(items, cx).is_err(), "{n}");
            assert_eq!(*app.icon.items.borrow(), [drawn("cpu")]);
        }
    });
}

#[gpui::test]
fn the_popover_goes_to_the_item_that_was_clicked(cx: &mut TestAppContext) {
    let app = App::with_popover(cx, true);
    let own = app.icon.place.get().unwrap();
    for (id, x) in [("cpu", 400.0), ("memory", 700.0)] {
        let rect = Rect { x, ..own.rect };
        app.icon.places.borrow_mut().insert(id.into(), Place { rect, ..own });
    }
    let click = |id: &str| app.send(Event::ClickOn(id.into()));
    let middle = || app.popover().map(|p| p.frame().center().x);
    click("cpu");
    assert_eq!(middle(), Some(px(415.0)));
    // To the other one in one click, whether the click took the focus from it or not.
    click("memory");
    assert_eq!(middle(), Some(px(715.0)));
    app.go_elsewhere();
    click("cpu");
    assert_eq!(middle(), Some(px(415.0)));
    click("cpu");
    assert_eq!(middle(), None);
}

#[gpui::test(iterations = 20)]
fn a_click_opens_the_popover_and_the_next_one_closes_it(cx: &mut TestAppContext) {
    let app = App::with_popover(cx, true);
    assert!(app.opened().shows("content"));
    app.send(Event::Click);
    assert!(app.popover().is_none());
    // As when the click took the focus from it.
    app.send(Event::Click);
    assert!(app.popover().is_none());
    app.wait();
    assert!(app.opened().shows("content"));
}

#[gpui::test]
fn a_popover_that_still_opens_is_closed_by_the_next_click(cx: &mut TestAppContext) {
    for steps in 0..10 {
        let app = App::with_popover(cx, true);
        app.close("main");
        app.icon.send(Event::Click);
        for _ in 0..steps {
            app.cx.executor().tick();
        }
        app.icon.send(Event::Click);
        assert!(app.popover().is_none(), "after {steps} steps");
        // The person closed it. That is no failure, and nothing takes its place.
        assert!(app.window("main").is_none(), "after {steps} steps");
    }
}

#[gpui::test(iterations = 20)]
fn the_popover_closes_when_the_person_leaves_it(cx: &mut TestAppContext) {
    let app = App::with_popover(cx, true);
    let ways: [fn(&App, Page); 5] = [
        |app, _| app.go_elsewhere(),
        |_, popover| {
            popover.press("escape");
        },
        |_, popover| {
            popover.click("free");
        },
        |app, _| app.cx.update(tray::close_popover),
        |_, popover| popover.vanish(),
    ];
    for (i, way) in ways.into_iter().enumerate() {
        way(&app, app.opened());
        assert!(app.popover().is_none(), "way {i}");
        app.wait();
    }
    // A click in it is no leaving.
    app.opened().click("content");
    assert!(app.popover().is_some());
}

#[gpui::test]
fn the_popover_stands_at_the_icon(cx: &mut TestAppContext) {
    for at_the_top in [true, false] {
        let app = App::with_popover(cx, at_the_top);
        let popover = app.opened();
        let (window, card) = (popover.frame(), popover.whole("popover"));
        let icon = app.icon.place.get().unwrap().rect;
        assert_eq!((window.size.width, card.left(), card.right()), (px(300.0), px(0.0), px(300.0)));
        assert!(card.size.height < px(200.0), "{card:?}");
        let at = |y| f64::from(f32::from(window.top() + y));
        let gap = if at_the_top {
            at(card.top()) - (icon.y + icon.h)
        } else {
            icon.y - at(card.bottom())
        };
        assert!((gap - 6.0).abs() < 0.5, "{gap}, at the top: {at_the_top}");
        assert_eq!(window.center().x, px(515.0));
    }
}

#[gpui::test]
fn high_content_scrolls_in_the_popover(cx: &mut TestAppContext) {
    for at_the_top in [true, false] {
        let app = App::make(cx, Rc::default(), Some(|cx| cx.new(|_| Tall).into())).at_the_edge(at_the_top);
        let popover = app.opened();
        let (window, card) = (popover.frame(), popover.whole("popover"));
        assert_eq!((card.top(), card.bottom()), (px(0.0), window.size.height));
        popover.scroll("popover", 0.0, -5000.0);
        assert!(popover.bounds("last").unwrap().bottom() <= card.bottom());
    }
}

#[gpui::test]
fn without_a_place_a_click_shows_the_main_window(cx: &mut TestAppContext) {
    let app = App::new(cx, Rc::default(), true);
    app.close("main");
    app.send(Event::Click);
    assert!(app.window("main").is_some() && app.popover().is_none());
}

/// Windows gives the focus back to the taskbar just after the click.
#[gpui::test(iterations = 20)]
fn the_taskbar_may_take_the_focus_of_a_new_popover(cx: &mut TestAppContext) {
    let app = App::with_popover(cx, false);
    let active = || app.cx.update(|cx| cx.active_window());
    app.cx.update(|cx| tray::like("windows", || Some("Shell_TrayWnd".into()), cx));
    let popover = app.opened().window();
    app.go_elsewhere();
    assert!(app.popover().is_some() && active() != Some(popover));
    app.wait();
    assert_eq!(active(), Some(popover));
    // Later it is the person.
    app.go_elsewhere();
    assert!(app.popover().is_none());
    app.wait();
    // And at once, when another program has it.
    app.cx.update(|cx| tray::like("windows", || Some("Notepad".into()), cx));
    app.opened();
    app.go_elsewhere();
    app.wait();
    assert!(app.popover().is_none());
}

#[cfg(feature = "leak-detection")]
#[gpui::test]
fn nothing_is_left_after_20_popovers(cx: &mut TestAppContext) {
    let app = App::with_popover(cx, true);
    gpui::test_support::leaks::assert_nothing_stays(&app.cx, 20, || {
        app.opened().press("escape");
        app.wait();
    });
}

/// A popover with a field of a few entries.
struct WithChoice(gpui::Entity<gpui::field::Choice>);

impl Render for WithChoice {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().h(px(200.0)).child(gpui::field::Field::choice("unit", "Unit", &self.0, cx))
    }
}

#[gpui::test]
fn escape_in_a_popover_closes_only_the_menu(cx: &mut TestAppContext) {
    let app = App::make(
        cx,
        Rc::default(),
        Some(|cx| {
            let entry = |v: &str| gpui::field::Entry {
                value: v.into(),
                label: v.to_owned().into(),
            };
            let choice = cx.new(|cx| gpui::field::Choice::new(vec![entry("c"), entry("f")], "c", cx));
            cx.new(|_| WithChoice(choice)).into()
        }),
    )
    .at_the_edge(true);
    let popover = app.opened();
    popover.click("unit");
    assert!(popover.shows("menu-0"));
    popover.press("escape");
    assert!(app.popover().is_some(), "Esc in the menu closed the whole popover");
    assert!(!popover.shows("menu-0"));
}
