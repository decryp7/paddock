use gpui::field::{self, Choice, Chosen, Field};
use gpui::menu::{self, At, Entry, Event};
use gpui::press::Clicks;
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{
    AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels, Point,
    Render, Styled, TestAppContext, Window, WindowHandle, div, point, px,
};
use std::cell::RefCell;
use std::rc::Rc;

type Did = Rc<RefCell<Vec<String>>>;

/// A page that opens a menu at the pointer, and has a button below it.
struct Main {
    menu: menu::Open,
    focus: FocusHandle,
    other: FocusHandle,
    did: Did,
    many: bool,
}

impl Main {
    fn open(&mut self, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let did = |what: &str| {
            let (did, what, focus) = (self.did.clone(), what.to_owned(), self.focus.clone());
            move |window: &mut Window, _: &mut gpui::App| {
                assert!(focus.is_focused(window), "the keyboard is back before the work");
                did.borrow_mut().push(what.clone());
            }
        };
        let deepest = Entry::submenu("Deeper", [Entry::new("Deep", did("deep"))]);
        let mut entries = vec![
            Entry::caption("File"),
            Entry::new("Open", did("open")).keys("Ctrl+O"),
            Entry::new("Off", did("off")).off(true),
            Entry::line(),
            Entry::submenu("More", [Entry::new("Copy", did("copy")), deepest]),
            Entry::submenu("Nothing in it", []),
            Entry::new("Order", did("order")).checked(true),
        ];
        if self.many {
            entries.extend((0..60).map(|i| Entry::new(format!("Number {i}"), did("number"))));
        }
        menu::open(entries, At::Point(at), None, |main: &mut Self| &mut main.menu, self, window, cx);
    }
}

impl Render for Main {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let did = self.did.clone();
        let below = self.did.clone();
        div()
            .size_full()
            .track_focus(&self.focus)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|main, e: &gpui::MouseDownEvent, window, cx| main.open(e.position, window, cx)),
            )
            .on_key_down(move |e: &KeyDownEvent, _, _| did.borrow_mut().push(format!("page heard {}", e.keystroke.key)))
            .child(
                div()
                    .id("below")
                    .debug_selector(|| "below".into())
                    .track_focus(&self.other)
                    .size(px(100.0))
                    .clicks("below", move |_, _, _| below.borrow_mut().push("below".into())),
            )
            .children(menu::shown(&self.menu))
    }
}

struct Shown {
    page: Page,
    window: WindowHandle<Main>,
    did: Did,
    cx: TestAppContext,
}

impl Shown {
    fn new(cx: &TestAppContext) -> Self {
        let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
        let did = Did::default();
        let given = did.clone();
        let window = crate::open(&cx, |cx| Main {
            menu: None,
            focus: cx.focus_handle(),
            other: cx.focus_handle(),
            did: given,
            many: false,
        });
        let page = Page::new("main", window.into(), &cx);
        page.resize(800.0, 600.0);
        window
            .update(&mut cx.clone(), |main, window, cx| {
                window.activate_window();
                main.focus.focus(window, cx);
            })
            .unwrap();
        cx.run_until_parked();
        Self { page, window, did, cx }
    }

    fn open(&self, x: f32, y: f32) -> &Page {
        self.window
            .update(&mut self.cx.clone(), |main, window, cx| main.open(point(px(x), px(y)), window, cx))
            .unwrap();
        self.cx.run_until_parked();
        &self.page
    }

    fn did(&self) -> Vec<String> {
        self.did.borrow_mut().drain(..).collect()
    }
}

#[gpui::test]
fn the_keys_go_through_a_menu_and_its_submenus(cx: &mut TestAppContext) {
    let s = Shown::new(cx);
    // Down begins with the first that can be chosen, and leaves out what can't be.
    s.open(200.0, 200.0).press("down enter");
    assert_eq!(s.did(), ["open"]);
    assert!(!s.page.shows("menu-0"));
    s.open(200.0, 200.0).press("down down right enter");
    assert_eq!(s.did(), ["copy"]);
    s.open(200.0, 200.0).press("down down right down right space");
    assert_eq!(s.did(), ["deep"]);
    // Up begins at the end, and goes around.
    s.open(200.0, 200.0).press("up enter");
    assert_eq!(s.did(), ["order"]);
    s.open(200.0, 200.0).press("end down enter");
    assert_eq!(s.did(), ["open"]);
    // Left and Esc go back by one menu.
    s.open(200.0, 200.0).press("down down right down right");
    assert!(s.page.shows("menu-2"));
    s.page.press("left");
    assert!(s.page.shows("menu-1") && !s.page.shows("menu-2"));
    s.page.press("escape");
    assert!(s.page.shows("menu-0") && !s.page.shows("menu-1"));
    s.page.press("escape");
    assert!(!s.page.shows("menu-0"));
    assert!(s.did().is_empty(), "the page below heard no key");
    s.page.press("escape");
    assert_eq!(s.did(), ["page heard escape"]);
}

#[gpui::test]
fn a_letter_goes_to_the_next_entry_that_begins_with_it(cx: &mut TestAppContext) {
    let s = Shown::new(cx);
    // "Off" can't be chosen, so the second one is "Order".
    s.open(200.0, 200.0).press("o o enter");
    assert_eq!(s.did(), ["order"]);
    s.open(200.0, 200.0).press("shift-o x enter");
    assert_eq!(s.did(), ["open"]);
}

#[gpui::test]
fn the_pointer_opens_submenus_and_chooses(cx: &mut TestAppContext) {
    let s = Shown::new(cx);
    s.open(200.0, 200.0).point_at("More", 0.0, 0.0);
    assert!(s.page.shows("menu-1"));
    s.page.point_at("Copy", 0.0, 0.0);
    assert!(s.page.shows("menu-1"));
    s.page.point_at("Order", 0.0, 0.0);
    assert!(!s.page.shows("menu-1"));
    s.page.click_off("Off");
    assert!(s.page.shows("menu-0"), "one that is off does nothing");
    s.page.click("More").click("Copy");
    assert_eq!(s.did(), ["copy"]);
}

#[gpui::test]
fn a_press_outside_closes_it_and_does_nothing_else(cx: &mut TestAppContext) {
    let s = Shown::new(cx);
    s.open(300.0, 300.0).click("below");
    assert!(!s.page.shows("menu-0") && s.did().is_empty());
    s.page.click("below");
    assert_eq!(s.did(), ["below"]);
}

#[gpui::test]
fn it_closes_when_the_keyboard_or_the_window_goes(cx: &mut TestAppContext) {
    let s = Shown::new(cx);
    s.open(300.0, 300.0);
    s.window
        .update(&mut s.cx.clone(), |main, window, cx| main.other.clone().focus(window, cx))
        .unwrap();
    s.cx.run_until_parked();
    assert!(!s.page.shows("menu-0"));
    let other = |s: &Shown| {
        s.window
            .update(&mut s.cx.clone(), |main, window, _| main.other.is_focused(window))
            .unwrap()
    };
    assert!(other(&s), "whoever took the keyboard keeps it");
    s.open(300.0, 300.0).resize(700.0, 500.0);
    assert!(!s.page.shows("menu-0"));
    assert!(other(&s), "it is back where it was");
    s.open(300.0, 300.0);
    let mut visual = gpui::VisualTestContext::from_window(s.window.into(), &s.cx);
    visual.deactivate_window();
    s.cx.run_until_parked();
    assert!(!s.page.shows("menu-0"));
}

#[gpui::test]
fn a_long_menu_scrolls_to_the_chosen_entry(cx: &mut TestAppContext) {
    let s = Shown::new(cx);
    s.window.update(&mut s.cx.clone(), |main, _, _| main.many = true).unwrap();
    s.open(200.0, 200.0);
    let menu = s.page.bounds("menu-0").unwrap();
    assert_eq!((menu.top(), menu.bottom()), (px(8.0), px(592.0)));
    s.page.press("end");
    let last = s.page.bounds("Number 59").unwrap();
    assert!(last.bottom() <= menu.bottom(), "{last:?} in {menu:?}");
    // The submenu stands beside its entry, also when that was scrolled.
    s.page.press("home down right");
    let (entry, sub) = (s.page.bounds("More").unwrap(), s.page.bounds("menu-1").unwrap());
    assert_eq!(sub.top(), entry.top() - px(5.0));
    // Its entry goes away under it.
    s.page.point_at("More", 0.0, 0.0);
    assert!(s.page.shows("menu-1"));
    s.page.scroll_here(0.0, -40.0, gpui::Modifiers::default());
    assert!(s.page.shows("menu-0") && !s.page.shows("menu-1"));
    s.page.press("escape");
}

#[gpui::test]
fn the_arrows_that_lead_out_of_it_are_told(cx: &mut TestAppContext) {
    let s = Shown::new(cx);
    s.open(200.0, 200.0);
    let told = Rc::<RefCell<Vec<Event>>>::default();
    let menu = s.window.read_with(&s.cx, |main, _| menu::shown(&main.menu)).unwrap().unwrap();
    let heard = told.clone();
    let _keep =
        s.cx.update(|cx| cx.subscribe(&menu, move |_, event, _| heard.borrow_mut().push(*event)));
    s.page.press("left down right down down right escape escape");
    let (back, on) = (Event::Beside { back: true }, Event::Beside { back: false });
    assert_eq!(*told.borrow(), [back, on, on, Event::Closed]);
    drop(menu);
}

struct Form(Entity<Choice>);

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().w(px(300.0)).p_4().child(Field::choice("unit", "Unit", &self.0, cx))
    }
}

#[gpui::test]
fn a_field_with_a_few_entries_opens_a_menu_of_its_width(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let entry = |value: &str, label: &'static str| field::Entry {
        value: value.into(),
        label: label.into(),
    };
    let entries = vec![entry("c", "Celsius"), entry("f", "Fahrenheit"), entry("k", "Kelvin")];
    let window = crate::open(&cx, |cx| Form(cx.new(|cx| Choice::new(entries, "f", cx))));
    let page = Page::new("form", window.into(), &cx);
    let chosen = Rc::<RefCell<Vec<Chosen>>>::default();
    let heard = chosen.clone();
    let choice = window.read_with(&cx, |form, _| form.0.clone()).unwrap();
    let _keep = cx.update(|cx| cx.subscribe(&choice, move |_, event: &Chosen, _| heard.borrow_mut().push(event.clone())));
    drop(choice);
    assert!(page.shows("chosen-f"));
    page.click("unit");
    let (field, menu) = (page.bounds("unit").unwrap(), page.bounds("menu-0").unwrap());
    assert_eq!(
        (menu.left(), menu.size.width, menu.top()),
        (field.left(), field.size.width, field.bottom() + px(4.0))
    );
    page.click("entry-k");
    assert!(page.shows("chosen-k") && !page.shows("menu-0"));
    // The keyboard is in the field again, and the menu begins at the chosen entry.
    page.press("down up enter");
    assert!(page.shows("chosen-f"));
    page.press("enter escape");
    assert_eq!(*chosen.borrow(), [Chosen("k".into()), Chosen("f".into())]);
    // A value that none of them has.
    window
        .update(&mut cx.clone(), |form, _, cx| form.0.update(cx, |c, cx| c.set("gone", cx)))
        .unwrap();
    assert!(!page.shows("chosen-f"));
    page.press("enter down enter");
    assert!(page.shows("chosen-c"));
}

/// The running programs, for example: others are there after a while, and the one that the person chose stays chosen.
#[gpui::test]
fn a_field_that_is_offered_other_entries_keeps_the_chosen_one(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let entries = |all: &[&str]| {
        let entry = |value: &&str| field::Entry {
            value: (*value).into(),
            label: (*value).to_owned().into(),
        };
        all.iter().map(entry).collect::<Vec<_>>()
    };
    let first = entries(&["a", "b"]);
    let window = crate::open(&cx, |cx| Form(cx.new(|cx| Choice::new(first, "b", cx))));
    let page = Page::new("form", window.into(), &cx);
    let offers = |all: &[&str]| {
        let all = entries(all);
        window
            .update(&mut cx.clone(), |form, _, cx| {
                form.0.update(cx, |c, cx| {
                    c.offer(all, cx);
                    c.chosen().map(str::to_owned)
                })
            })
            .unwrap()
    };
    assert_eq!(offers(&["c", "b", "a"]).as_deref(), Some("b"));
    assert!(page.shows("chosen-b"));
    assert_eq!(offers(&["c", "a"]), None);
    assert!(!page.shows("chosen-c") && !page.shows("chosen-a"), "none is chosen in its place");
}
