//! A click belongs to the thing that was pressed, for everything that can be clicked.

use gpui::button::{Button, Kind};
use gpui::component::Disableable;
use gpui::menu::{self, At, Entry};
use gpui::press::{Clicks, twins};
use gpui::table::{Branch, Column, Event, Rows, Table};
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::toggle::{Checkbox, Switch};
use gpui::{
    App, AppContext, Context, Entity, InteractiveElement, IntoElement, Modifiers, MouseButton, MouseDownEvent, ParentElement, Render,
    SharedString, Styled, TestAppContext, VisualTestContext, Window, WindowHandle, div, point, px,
};
use std::cell::RefCell;
use std::rc::Rc;

type Did = Rc<RefCell<Vec<String>>>;

/// How the thing under the pointer stands.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Now {
    is_there: bool,
    is_off: bool,
    /// Something stands above it, so it is further down.
    is_low: bool,
    /// It does something else.
    is_other: bool,
}

const FIRST: Now = Now {
    is_there: true,
    is_off: false,
    is_low: false,
    is_other: false,
};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Thing {
    Button,
    Tab,
    Switch,
    Box,
    Area,
    Fold,
    More,
    Entry,
}

const ALL: [Thing; 8] = [
    Thing::Button,
    Thing::Tab,
    Thing::Switch,
    Thing::Box,
    Thing::Area,
    Thing::Fold,
    Thing::More,
    Thing::Entry,
];

/// Rows that change their places. Each is known by its name.
struct Names {
    names: Vec<&'static str>,
    can_fold: bool,
    is_open: bool,
    did: Did,
}

impl Rows for Names {
    type Key = &'static str;
    const MENU: bool = true;

    fn count(&self) -> u64 {
        self.names.len() as u64
    }
    fn key(&self, place: u64) -> Option<&'static str> {
        self.names.get(place as usize).copied()
    }
    fn place(&self, key: &&'static str) -> Option<u64> {
        self.names.iter().position(|name| name == key).map(|place| place as u64)
    }
    fn text(&self, place: u64, _: &'static str, _: &App) -> SharedString {
        self.names[place as usize].into()
    }
    fn branch(&self, _: u64) -> Option<Branch> {
        Some(Branch {
            open: self.can_fold.then_some(self.is_open),
            ..Branch::default()
        })
    }
    fn toggle(&mut self, place: u64, _: &mut App) {
        self.did.borrow_mut().push(self.names[place as usize].into());
    }
    fn menu(&self, key: &&'static str, _: &App) -> Vec<Entry> {
        self.did.borrow_mut().push((*key).into());
        Vec::new()
    }
}

struct Things {
    thing: Thing,
    now: Now,
    did: Did,
    rows: Entity<Table<Names>>,
    menu: menu::Open,
}

impl Things {
    fn becomes(&mut self, now: Now, window: &mut Window, cx: &mut Context<Self>) {
        self.now = now;
        self.rows.update(cx, |table, cx| {
            table.change(cx, |rows| {
                let own = if now.is_other { "other" } else { "own" };
                rows.names = match (now.is_there, now.is_low) {
                    (false, _) => vec!["next", "last"],
                    (true, true) => vec!["next", "last", own],
                    (true, false) => vec![own, "next", "last"],
                };
                rows.can_fold = !now.is_off;
            });
        });
        self.menu = None;
        if self.thing == Thing::Entry && now.is_there {
            let (did, words) = (self.did.clone(), self.words());
            let entries = vec![Entry::new(words, move |_, _| did.borrow_mut().push(words.into()))];
            menu::open(
                entries,
                At::Point(point(px(20.0), px(20.0))),
                None,
                |t: &mut Self| &mut t.menu,
                self,
                window,
                cx,
            );
        }
        cx.notify();
    }

    fn words(&self) -> &'static str {
        if self.now.is_other { "other" } else { "own" }
    }
}

impl Render for Things {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let words = self.words();
        let did = |words: &'static str| {
            let did = self.did.clone();
            move || did.borrow_mut().push(words.into())
        };
        let (does, turned, next) = (did(words), did(words), did("next"));
        let is_off = self.now.is_off;
        let thing = match self.thing {
            Thing::Button => Button::new("thing", Kind::Ordinary, words)
                .off(is_off)
                .on_click(move |_, _, _| does())
                .into_any_element(),
            Thing::Tab => Button::new("thing", Kind::Ordinary, words)
                .chosen(false)
                .off(is_off)
                .on_click(move |_, _, _| does())
                .into_any_element(),
            Thing::Switch => Switch::new("thing")
                .label(words)
                .disabled(is_off)
                .on_change(move |_, _, _| turned())
                .into_any_element(),
            Thing::Box => Checkbox::new("thing")
                .label(words)
                .disabled(is_off)
                .on_change(move |_, _, _| turned())
                .into_any_element(),
            Thing::Area => {
                let area = div().id("thing").debug_selector(|| "thing".into()).size(px(40.0));
                if is_off { area } else { area.clicks(words, move |_, _, _| does()) }.into_any_element()
            }
            Thing::Fold | Thing::More => div().size_full().child(self.rows.clone()).into_any_element(),
            Thing::Entry => div().children(menu::shown(&self.menu)).into_any_element(),
        };
        let is_list = matches!(self.thing, Thing::Fold | Thing::More | Thing::Entry);
        // It comes to where the thing stood.
        let above = (self.now.is_low && !is_list).then(|| {
            let next = div().id("next").h(px(60.0)).w(px(300.0)).clicks("next", move |_, _, _| next());
            next.child("next")
        });
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_start()
            .child(gpui::focus::base(window, cx))
            .children(above)
            .children((self.now.is_there || is_list).then_some(thing))
    }
}

struct Shown {
    window: WindowHandle<Things>,
    page: Page,
    did: Did,
    name: &'static str,
    cx: TestAppContext,
}

impl Shown {
    fn new(thing: Thing, cx: &TestAppContext) -> Self {
        let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
        let did = Did::default();
        let given = did.clone();
        let window = crate::open(&cx, move |cx| {
            let names = Names {
                names: Vec::new(),
                can_fold: true,
                is_open: false,
                did: given.clone(),
            };
            let columns = vec![Column::new("name", "Name").always()];
            Things {
                thing,
                now: FIRST,
                did: given,
                rows: cx.new(|cx| Table::new(names, columns, cx)),
                menu: None,
            }
        });
        let page = Page::new("things", window.into(), &cx);
        page.resize(600.0, 400.0);
        let name = match thing {
            Thing::Fold => "fold-0",
            Thing::More => "more-0",
            Thing::Entry => "own",
            _ => "thing",
        };
        let shown = Self {
            window,
            page,
            did,
            name,
            cx,
        };
        shown.becomes(FIRST);
        shown
    }

    fn becomes(&self, now: Now) {
        let becomes = |things: &mut Things, window: &mut Window, cx: &mut Context<Things>| things.becomes(now, window, cx);
        self.cx.update(|cx| self.window.update(cx, becomes)).unwrap();
        self.cx.run_until_parked();
        self.page.frame();
    }

    /// Presses the thing, moves the pointer so far to the right, lets it become these, and lets go. What was done then?
    fn press(&self, moves: f32, then: &[Now]) -> Vec<String> {
        self.did.borrow_mut().clear();
        self.page.hold(self.name, moves, 0.0);
        for now in then {
            self.becomes(*now);
        }
        self.page.release();
        self.did.borrow().clone()
    }
}

/// What the person sees while the button is down, how far the pointer goes, and whether that is a click.
#[gpui::test]
fn a_click_belongs_to_what_was_pressed(cx: &mut TestAppContext) {
    let low = Now { is_low: true, ..FIRST };
    let gone = Now { is_there: false, ..FIRST };
    let off = Now { is_off: true, ..FIRST };
    let other = Now { is_other: true, ..FIRST };
    let cases: [(&str, f32, &[Now], bool); 11] = [
        ("nothing changes", 0.0, &[], true),
        ("the hand shakes", 3.0, &[], true),
        ("the pointer leaves it", 400.0, &[], false),
        ("it is drawn anew", 0.0, &[FIRST], true),
        ("it moves away", 0.0, &[low], true),
        ("it moves away and the hand shakes", 3.0, &[low], true),
        ("it moves away and the pointer goes elsewhere", 400.0, &[low], false),
        ("it goes", 0.0, &[gone], false),
        ("it is switched off", 0.0, &[off], false),
        ("it does something else", 0.0, &[other], false),
        ("it does something else, further down", 0.0, &[Now { is_low: true, ..other }], false),
    ];
    let mut faults = Vec::new();
    let mut looked = 0;
    for thing in ALL {
        let shown = Shown::new(thing, cx);
        for (what, moves, then, counts) in &cases {
            // A menu that is open neither moves nor changes: another one is another thing, whatever it says.
            let counts = *counts && (thing != Thing::Entry || then.is_empty());
            // The menu of a row is never off.
            if thing == Thing::More && then.iter().any(|now| now.is_off) {
                continue;
            }
            shown.becomes(FIRST);
            let did = shown.press(*moves, then);
            looked += 1;
            let expected: &[&str] = if counts { &["own"] } else { &[] };
            if did != expected {
                faults.push(format!("{thing:?}, {what}: {did:?}, not {expected:?}"));
            }
        }
    }
    assert_eq!(looked, 87);
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// It is not the one that was pressed any more, even where nothing tells the two apart.
#[gpui::test]
fn what_went_and_came_back_was_not_pressed(cx: &mut TestAppContext) {
    let gone = Now { is_there: false, ..FIRST };
    for thing in ALL {
        let shown = Shown::new(thing, cx);
        assert_eq!(shown.press(0.0, &[gone, FIRST]), Vec::<String>::new(), "{thing:?}");
        assert_eq!(shown.press(0.0, &[]), ["own"], "{thing:?}");
    }
}

/// The keys do the same as the mouse, and once.
#[gpui::test]
fn enter_and_the_space_bar_click_once(cx: &mut TestAppContext) {
    let mut faults = Vec::new();
    for thing in [Thing::Button, Thing::Tab, Thing::Switch, Thing::Box] {
        let shown = Shown::new(thing, cx);
        shown
            .cx
            .update(|cx| shown.window.update(cx, |_, window, cx| window.focus_next(cx)))
            .unwrap();
        for key in ["space", "enter"] {
            shown.did.borrow_mut().clear();
            shown.page.press(key);
            if *shown.did.borrow() != ["own"] {
                faults.push(format!("{thing:?}, {key}: {:?}", shown.did.borrow()));
            }
        }
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// What was done by a click and a second one at the same place, as quick as in a double click. In between it became this.
fn done_by_two(shown: &Shown, then: Now) -> Vec<String> {
    let at = shown.page.bounds(shown.name).unwrap().center();
    shown.did.borrow_mut().clear();
    shown.page.click_at(at);
    shown.becomes(then);
    shown.page.click_again_at(at);
    shown.did.borrow().clone()
}

/// The second click counts for the thing that the first one hit, wherever a step or a page is changed quickly. What has come under the
/// pointer since is not pressed, and a click a moment later presses it.
#[gpui::test]
fn the_second_click_counts_only_for_what_the_first_one_hit(cx: &mut TestAppContext) {
    let low = Now { is_low: true, ..FIRST };
    let mut faults = Vec::new();
    // An entry closes its menu.
    for thing in ALL.into_iter().filter(|thing| *thing != Thing::Entry) {
        let shown = Shown::new(thing, cx);
        for (then, expected) in [(FIRST, vec!["own", "own"]), (low, vec!["own"])] {
            shown.becomes(FIRST);
            let did = done_by_two(&shown, then);
            if did != expected {
                faults.push(format!("{thing:?}, {then:?}: {did:?}, not {expected:?}"));
            }
        }
        shown.becomes(FIRST);
        let at = shown.page.bounds(shown.name).unwrap().center();
        shown.becomes(low);
        shown.did.borrow_mut().clear();
        shown.page.click_at(at);
        assert_eq!(*shown.did.borrow(), ["next"], "{thing:?}: a click of its own");
        // Now the other one was hit, and no longer the thing.
        shown.becomes(FIRST);
        shown.page.click_again_at(at);
        assert_eq!(*shown.did.borrow(), ["next"], "{thing:?}: what an earlier click hit");
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// The first click chooses a row, and the second opens that one. Rows may change places in between: then the one chosen stays so.
#[gpui::test]
fn a_double_click_opens_the_row_that_the_first_click_chose(cx: &mut TestAppContext) {
    let low = Now { is_low: true, ..FIRST };
    for (then, expected) in [(FIRST, vec!["own"]), (low, vec![])] {
        let shown = Shown::new(Thing::More, cx);
        let opened = Did::default();
        let rows = shown.window.read_with(&shown.cx, |things, _| things.rows.clone()).unwrap();
        let hears = opened.clone();
        let heard = shown.cx.update(|cx| {
            cx.subscribe(&rows, move |_, event, _| {
                if let Event::Opened(key) = event {
                    hears.borrow_mut().push((*key).into());
                }
            })
        });
        let row = shown.page.bounds("row-0").unwrap().center();
        shown.page.click_at(row);
        shown.becomes(then);
        shown.page.click_again_at(row);
        assert_eq!(*opened.borrow(), expected);
        let chosen = rows.read_with(&shown.cx, |rows, _| rows.selected().copied());
        assert_eq!(chosen, Some("own"));
        shown.page.click_at(row);
        let now = shown.cx.read(|cx| rows.read(cx).rows().names[0]);
        assert_eq!(
            rows.read_with(&shown.cx, |rows, _| rows.selected().copied()),
            Some(now),
            "a click of its own"
        );
        drop(heard);
    }
}

/// Things with the same name.
struct Twins {
    did: Did,
    menu: menu::Open,
}

impl Render for Twins {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let areas = ["first", "second", "third"].map(|which| {
            let did = self.did.clone();
            let area = div().id("twin").debug_selector(move || which.into()).size(px(40.0));
            area.clicks("the same", move |_, _, _| did.borrow_mut().push(which.into()))
        });
        div().size_full().children(areas).children(menu::shown(&self.menu))
    }
}

/// Two folders, or two layouts, may have one name. Whatever stands under the pointer does its own work, never that of the other one.
#[gpui::test]
fn of_two_with_one_name_the_pressed_one_is_clicked(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let did = Did::default();
    let given = did.clone();
    let window = crate::open(&cx, move |_| Twins { did: given, menu: None });
    let page = Page::new("twins", window.into(), &cx);
    page.resize(600.0, 400.0);
    page.click("second").click("third").click("first");
    assert_eq!(did.take(), ["second", "third", "first"]);
    // A test of a window can ask for them.
    let same = cx.update(twins);
    assert!(same.len() == 1 && same[0].ends_with("twin.pressed"), "{same:?}");
    for ticked in 0..3 {
        for place in 0..3_usize {
            let given = did.clone();
            let opens = move |twins: &mut Twins, window: &mut Window, cx: &mut Context<Twins>| {
                let entry = |i: usize| {
                    let did = given.clone();
                    Entry::new("src", move |_, _| did.borrow_mut().push(i.to_string())).checked(i == ticked)
                };
                let at = At::Point(point(px(200.0), px(20.0)));
                menu::open([0, 1, 2].map(entry), at, None, |t: &mut Twins| &mut t.menu, twins, window, cx);
            };
            window.update(&mut cx.clone(), opens).unwrap();
            cx.run_until_parked();
            // The name leads to one of the three, so the place is reckoned from the menu's own.
            let menu = page.bounds("menu-0").unwrap();
            let row = menu.size.height / 3.0;
            page.click_at(point(menu.center().x, menu.top() + row * (place as f32 + 0.5)));
            assert_eq!(did.take(), [place.to_string()], "the one with the tick is {ticked}");
            // The areas behind it are drawn as well.
            assert_eq!(cx.update(twins).len(), 1);
        }
    }
}
