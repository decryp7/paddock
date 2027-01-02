//! Panels that are dragged in a window of their own, on a desktop in memory.

use super::*;
use gpui::{InputEvent, MouseMoveEvent, MouseUpEvent, Point, WindowId, point};
use paddock_desktop::dock::{Desktop, OnDesktop, pretend_desktop};
use paddock_dialogs::placement::Rect;
use std::cell::RefCell;

/// The windows from the front to the back, with the place and the scale of each.
#[derive(Default)]
struct Stands {
    pointer: Point<f64>,
    is_held: bool,
    windows: Vec<(WindowId, Rect, f64)>,
    lets_through: Vec<WindowId>,
    /// Where another program has a window before all but the one that is dragged.
    other_program: Option<Rect>,
    shown: Vec<WindowId>,
    /// Which window goes along with which, or no longer.
    along: Vec<(WindowId, Option<isize>)>,
    /// `None`: a display lies everywhere.
    display: Option<Rect>,
}

#[derive(Clone, Default)]
struct Pretended(Rc<RefCell<Stands>>);

struct One(Pretended, WindowId);

const OTHER_PROGRAM: isize = -1;

fn holds(place: Rect, at: Point<f64>) -> bool {
    at.x >= place.x && at.y >= place.y && at.x < place.x + place.width && at.y < place.y + place.height
}

impl Desktop for Pretended {
    fn pointer(&self) -> Option<Point<f64>> {
        Some(self.0.borrow().pointer)
    }

    fn is_held(&self) -> bool {
        self.0.borrow().is_held
    }

    fn window(&self, window: &Window) -> Option<Rc<dyn OnDesktop>> {
        let id = window.window_handle().window_id();
        let windows = &mut self.0.borrow_mut().windows;
        if !windows.iter().any(|(one, ..)| *one == id) {
            let at = window.bounds();
            let wide = |p: gpui::Pixels| f64::from(f32::from(p));
            let place = Rect {
                x: wide(at.left()),
                y: wide(at.top()),
                width: wide(at.size.width),
                height: wide(at.size.height),
            };
            windows.insert(0, (id, place, 1.0));
        }
        Some(Rc::new(One(self.clone(), id)))
    }

    fn shows(&self, place: Rect) -> bool {
        self.0
            .borrow()
            .display
            .is_none_or(|display| holds(display, point(place.x, place.y)))
    }
}

impl One {
    fn change(&self, f: impl FnOnce(&mut (WindowId, Rect, f64))) {
        f(self.0.0.borrow_mut().windows.iter_mut().find(|(one, ..)| *one == self.1).unwrap());
    }
}

impl OnDesktop for One {
    fn number(&self) -> isize {
        self.1.as_u64() as isize
    }

    fn content(&self) -> Option<Rect> {
        Some(self.0.place(self.1))
    }

    fn scale(&self) -> f64 {
        self.0.0.borrow().windows.iter().find(|(one, ..)| *one == self.1).unwrap().2
    }

    fn move_to(&self, corner: Point<f64>) {
        self.change(|(_, place, _)| (place.x, place.y) = (corner.x, corner.y));
    }

    fn cover(&self, to: Rect) {
        self.change(|(_, place, _)| *place = to);
    }

    fn show(&self) {
        let stands = &mut self.0.0.borrow_mut();
        let at = stands.windows.iter().position(|(one, ..)| *one == self.1).unwrap();
        let one = stands.windows.remove(at);
        stands.windows.insert(0, one);
        stands.shown.push(self.1);
    }

    fn goes_along_with(&self, main: Option<isize>) {
        self.0.0.borrow_mut().along.push((self.1, main));
    }

    fn lets_pointer_through(&self) {
        self.0.0.borrow_mut().lets_through.push(self.1);
    }

    fn below(&self, at: Point<f64>) -> Option<isize> {
        let stands = self.0.0.borrow();
        if stands.other_program.is_some_and(|place| holds(place, at)) {
            return Some(OTHER_PROGRAM);
        }
        let behind = stands.windows.iter().skip_while(|(one, ..)| *one != self.1).skip(1);
        let mut hit = behind.filter(|(one, place, _)| holds(*place, at) && !stands.lets_through.contains(one));
        Some(hit.next().map_or(0, |(one, ..)| one.as_u64() as isize))
    }
}

impl Pretended {
    fn place(&self, window: WindowId) -> Rect {
        self.0.borrow().windows.iter().find(|(one, ..)| *one == window).unwrap().1
    }
}

/// A dock whose window stands there on the desktop.
struct Sky {
    b: Bench,
    desk: Pretended,
}

const MAIN: Rect = Rect {
    x: 1000.0,
    y: 500.0,
    width: 1100.0,
    height: 760.0,
};
/// Beside every window.
const FREE: (f64, f64) = (300.0, 200.0);

fn over(b: Bench) -> Sky {
    let desk = Pretended::default();
    desk.0.borrow_mut().windows.push((b.page.window().window_id(), MAIN, 1.0));
    b.cx.clone().update(|cx| pretend_desktop(Rc::new(desk.clone()), cx));
    b.cx.run_until_parked();
    Sky { b, desk }
}

impl Sky {
    /// The place in this window where the pointer is.
    fn local(&self, page: &Page) -> Point<gpui::Pixels> {
        let stands = self.desk.0.borrow();
        let (_, place, scale) = *stands.windows.iter().find(|(one, ..)| *one == page.window().window_id()).unwrap();
        let at = |to: f64, from: f64| px(((to - from) / scale) as f32);
        point(at(stands.pointer.x, place.x), at(stands.pointer.y, place.y))
    }

    /// Where the middle of an element is on the desktop.
    fn middle(&self, page: &Page, what: &str) -> (f64, f64) {
        let (at, window) = (
            page.bounds(what).unwrap_or_else(|| panic!("{what} is shown")).center(),
            page.window().window_id(),
        );
        let (place, scale) = (self.desk.place(window), self.scale(window));
        (
            place.x + f64::from(f32::from(at.x)) * scale,
            place.y + f64::from(f32::from(at.y)) * scale,
        )
    }

    fn scale(&self, window: WindowId) -> f64 {
        self.desk.0.borrow().windows.iter().find(|(one, ..)| *one == window).unwrap().2
    }

    /// Takes an element with the button and goes there. The window of the element hears it all.
    fn takes(&self, page: &Page, what: &str, to: (f64, f64)) -> &Self {
        // The window asks the desktop when it is drawn.
        let from = self.middle(page, what);
        {
            let mut stands = self.desk.0.borrow_mut();
            (stands.pointer, stands.is_held) = (point(from.0, from.1), true);
        }
        let mut cx = VisualTestContext::from_window(page.window(), &self.b.cx);
        cx.simulate_mouse_move(self.local(page), None, Modifiers::default());
        cx.update(|window, cx| window.render_frame(cx));
        cx.simulate_mouse_down(self.local(page), MouseButton::Left, Modifiers::default());
        self.goes(page, to)
    }

    fn goes(&self, page: &Page, to: (f64, f64)) -> &Self {
        self.goes_with(page, to, Modifiers::default())
    }

    fn goes_with(&self, page: &Page, to: (f64, f64), keys: Modifiers) -> &Self {
        let from = self.desk.0.borrow().pointer;
        let mut cx = VisualTestContext::from_window(page.window(), &self.b.cx);
        for part in [0.25, 0.5, 0.75, 1.0] {
            cx.update(|window, cx| window.render_frame(cx));
            self.forget_closed();
            self.desk.0.borrow_mut().pointer = point(from.x + (to.0 - from.x) * part, from.y + (to.1 - from.y) * part);
            cx.simulate_mouse_move(self.local(page), MouseButton::Left, keys);
            self.b.cx.run_until_parked();
        }
        cx.update(|window, cx| window.render_frame(cx));
        self
    }

    fn lets_go(&self, page: &Page) -> &Self {
        let mut cx = VisualTestContext::from_window(page.window(), &self.b.cx);
        self.desk.0.borrow_mut().is_held = false;
        cx.simulate_mouse_up(self.local(page), MouseButton::Left, Modifiers::default());
        self.b.cx.run_until_parked();
        self.forget_closed();
        self
    }

    /// The desktop has no window that closed.
    fn forget_closed(&self) {
        let open: Vec<_> = self.b.cx.windows().iter().map(|window| window.window_id()).collect();
        self.desk.0.borrow_mut().windows.retain(|(one, ..)| open.contains(one));
    }

    /// The window of this panel.
    fn own(&self, id: &str) -> Page {
        Page::new("own", self.b.window_of(id).expect("it has a window"), &self.b.cx)
    }

    /// The clear window with the guides, and only when it is shown.
    fn guides(&self) -> Option<Page> {
        let windows = self.b.cx.windows();
        let mut clear = windows
            .iter()
            .filter(|window| self.desk.0.borrow().lets_through.contains(&window.window_id()));
        let found = clear.next().map(|window| Page::new("guides", *window, &self.b.cx));
        assert!(clear.next().is_none(), "one at a time");
        found.inspect(|page| {
            assert!(self.desk.0.borrow().shown.contains(&page.window().window_id()));
            VisualTestContext::from_window(page.window(), &self.b.cx).update(|window, cx| window.render_frame(cx));
        })
    }

    /// Goes to this guide and lets go there. `over`: what is below the guide, in `there`.
    fn docks(&self, page: &Page, there: &Page, over: &str, guide: &str) {
        self.goes(page, self.middle(there, over));
        let guides = self.guides().expect("the guides are shown");
        let place = self.desk.place(guides.window().window_id());
        assert_eq!(place, self.desk.place(there.window().window_id()), "they lie over it");
        // It opened on the same display.
        let scale = self.scale(there.window().window_id());
        for (one, _, its) in &mut self.desk.0.borrow_mut().windows {
            if *one == guides.window().window_id() {
                *its = scale;
            }
        }
        self.goes(page, self.middle(&guides, guide)).lets_go(page);
        assert!(self.guides().is_none());
    }
}

/// So far is the pointer from the corner of a window that opened for it.
fn held_at(place: Rect, scale: f64) -> (f64, f64) {
    (place.x + 80.0 * scale, place.y + 14.0 * scale)
}

#[gpui::test]
fn panels_that_leave_their_row_get_a_window_that_follows_the_pointer(cx: &mut TestAppContext) {
    let sky = over(three(cx));
    let (b, main) = (&sky.b, &sky.b.page);
    let before = b.save();
    sky.takes(main, "title-sample.files", FREE);
    let own = sky.own("sample.log");
    let id = own.window().window_id();
    assert_eq!(THREE.map(|id| b.window_of(id)), [Some(own.window()); 3]);
    assert_eq!(held_at(sky.desk.place(id), 1.0), FREE);
    assert_eq!(sky.desk.place(id).width, 300.0, "as wide as it was");
    assert!(sky.desk.0.borrow().shown.contains(&id));
    assert_eq!(b.save(), before, "until the end the arrangement is the one from before");
    sky.goes(main, (500.0, 400.0));
    assert_eq!(held_at(sky.desk.place(id), 1.0), (500.0, 400.0));
    sky.lets_go(main);
    assert_eq!(b.window_of("sample.files"), Some(own.window()), "beside the guides they stay in it");
    assert!(own.has_keyboard());
    assert_eq!(b.cx.read(|cx| cx.active_window()), Some(own.window()));
    assert_ne!(b.save(), before);
    sky.goes(main, FREE);
    assert_eq!(held_at(sky.desk.place(id), 1.0), (500.0, 400.0), "nobody holds it any more");
}

#[gpui::test]
fn a_tab_stays_in_the_window_as_long_as_it_is_in_its_row(cx: &mut TestAppContext) {
    let sky = over(three(cx));
    let main = &sky.b.page;
    let to = sky.middle(main, "tab-sample.hints");
    sky.takes(main, "tab-sample.files", (to.0 + 10.0, to.1)).lets_go(main);
    assert_eq!(sky.b.cx.windows().len(), 1);
    let left = |id: &str| main.bounds(&format!("tab-{id}")).unwrap().left();
    assert!(left("sample.log") < left("sample.files"), "the tabs have another order");
}

#[gpui::test]
fn a_window_that_is_dragged_by_its_title_docks_at_a_guide(cx: &mut TestAppContext) {
    let sky = over(three(cx));
    let main = &sky.b.page;
    sky.takes(main, "title-sample.files", FREE).lets_go(main);
    let own = sky.own("sample.files");
    let (was, grip) = (sky.desk.place(own.window().window_id()), sky.middle(&own, "title-bar"));
    sky.takes(&own, "title-bar", (grip.0 + 40.0, grip.1 + 30.0));
    let now = sky.desk.place(own.window().window_id());
    assert_eq!((now.x, now.y), (was.x + 40.0, was.y + 30.0), "it keeps its distance to the pointer");
    assert!(sky.guides().is_none(), "nothing of the program is below");
    sky.docks(&own, main, "panel-sample.counter", "guide-right");
    assert_eq!(sky.b.cx.windows(), [main.window()]);
    assert_eq!(THREE.map(|id| sky.b.place(id)), [Place::Docked; 3]);
    let [counter, files] = ["panel-sample.counter", "panel-sample.files"].map(|one| main.bounds(one).unwrap());
    assert!(counter.right() <= files.left(), "{counter:?} {files:?}");
    assert!(main.shows("tab-sample.log") && main.shows("tab-sample.hints"));
}

/// Two groups go into the main window as they stand, and into a group as its tabs.
#[gpui::test]
fn a_window_with_two_groups_docks_as_a_whole(cx: &mut TestAppContext) {
    for (guide, beside) in [("guide-bottom", true), ("guide-join", false)] {
        let sky = over(three(cx));
        let main = &sky.b.page;
        sky.takes(main, "title-sample.files", FREE).lets_go(main);
        let own = sky.own("sample.files");
        sky.takes(&own, "tab-sample.hints", FREE);
        sky.docks(&own, &own, "panel-sample.files", "guide-left");
        assert!(own.shows("panel-sample.hints") && own.shows("panel-sample.files"));
        sky.takes(&own, "title-bar", FREE);
        sky.docks(&own, main, "panel-sample.counter", guide);
        assert_eq!(THREE.map(|id| sky.b.place(id)), [Place::Docked; 3]);
        let [files, hints] = ["panel-sample.files", "panel-sample.hints"].map(|one| main.bounds(one));
        if beside {
            let (files, hints) = (files.unwrap(), hints.unwrap());
            assert!(hints.right() <= files.left() && hints.top() == files.top(), "{files:?} {hints:?}");
        } else {
            assert!(files.is_some() != hints.is_some(), "one is in front");
            assert!(main.shows("tab-sample.counter") && main.shows("tab-sample.files") && main.shows("tab-sample.hints"));
        }
    }
}

#[gpui::test]
fn panels_go_from_one_window_of_their_own_into_another(cx: &mut TestAppContext) {
    let sky = over(three(cx));
    let main = &sky.b.page;
    sky.takes(main, "tab-sample.hints", FREE).lets_go(main);
    sky.takes(main, "title-sample.files", (700.0, 200.0)).lets_go(main);
    let (first, second) = (sky.own("sample.hints"), sky.own("sample.files"));
    sky.takes(&second, "title-bar", FREE);
    sky.docks(&second, &first, "panel-sample.hints", "guide-bottom");
    assert_eq!(THREE.map(|id| sky.b.window_of(id)), [Some(first.window()); 3]);
    assert!(first.shows("panel-sample.hints") && first.shows("panel-sample.files"));
    first.click("dock-window");
    sky.b.cx.run_until_parked();
    assert_eq!(THREE.map(|id| sky.b.place(id)), [Place::Docked; 3]);
    assert!(
        main.bounds("panel-sample.files").unwrap().left() < px(10.0),
        "at the left, where they were"
    );
}

/// Esc, and a button that went up where nobody heard it.
#[gpui::test]
fn a_drag_that_ends_otherwise_puts_everything_back(cx: &mut TestAppContext) {
    for is_lost in [false, true] {
        let sky = over(three(cx));
        let main = &sky.b.page;
        main.click("tab-sample.log");
        let end = |page: &Page| {
            if is_lost {
                sky.desk.0.borrow_mut().is_held = false;
                sky.b.cx.executor().advance_clock(Duration::from_millis(100));
                sky.b.cx.run_until_parked();
                sky.b.cx.executor().advance_clock(Duration::from_millis(100));
                sky.b.cx.run_until_parked();
            } else {
                page.press("escape");
                sky.b.cx.run_until_parked();
                sky.lets_go(page);
            }
        };
        for what in ["title-sample.log", "tab-sample.hints"] {
            if what.starts_with("tab") {
                // The button that goes down on a tab shows its panel already.
                main.click(what);
            }
            let before = sky.b.save();
            sky.takes(main, what, FREE);
            assert_eq!(sky.b.cx.windows().len(), 2);
            sky.goes(main, sky.middle(main, "panel-sample.counter"));
            assert!(sky.guides().is_some());
            end(main);
            assert_eq!(sky.b.cx.windows(), [main.window()], "{what} {is_lost}");
            assert_eq!(sky.b.save()["dock"], before["dock"], "{what} {is_lost}");
        }
        // One that had its window already goes back to where it stood.
        main.click("tab-sample.log");
        sky.takes(main, "title-sample.log", FREE).lets_go(main);
        let own = sky.own("sample.log");
        let was = sky.desk.place(own.window().window_id());
        sky.takes(&own, "title-bar", (600.0, 600.0));
        assert_ne!(sky.desk.place(own.window().window_id()), was);
        end(&own);
        assert_eq!(sky.desk.place(own.window().window_id()), was);
        // One of two groups goes back beside the other one.
        sky.takes(&own, "tab-sample.hints", FREE);
        sky.docks(&own, &own, "panel-sample.log", "guide-left");
        let before = sky.b.save();
        sky.takes(&own, "title-sample.log", (900.0, 100.0));
        assert_ne!(sky.b.window_of("sample.log"), Some(own.window()));
        end(&own);
        assert_eq!(THREE.map(|id| sky.b.window_of(id)), [Some(own.window()); 3]);
        assert_eq!(sky.b.save()["windows"][0]["dock"], before["windows"][0]["dock"]);
    }
}

#[gpui::test]
fn a_window_that_the_system_closes_ends_its_drag(cx: &mut TestAppContext) {
    let sky = over(three(cx));
    let main = &sky.b.page;
    sky.takes(main, "title-sample.files", FREE);
    sky.own("sample.files").vanish();
    sky.b.cx.run_until_parked();
    sky.b.cx.executor().advance_clock(Duration::from_millis(100));
    sky.b.cx.run_until_parked();
    assert_eq!(THREE.map(|id| sky.b.place(id)), [Place::Docked; 3]);
    sky.goes(main, (600.0, 600.0)).lets_go(main);
    assert_eq!(sky.b.cx.windows(), [main.window()]);
    sky.takes(main, "title-sample.files", FREE).lets_go(main);
    assert_eq!(sky.b.cx.windows().len(), 2, "the next drag works");
}

/// A window with only tools goes along with the main one. With a document in it, it is like every other, until the document leaves.
#[gpui::test]
fn a_window_goes_along_with_the_main_one_only_as_long_as_it_holds_only_tools(cx: &mut TestAppContext) {
    let sky = over(three(cx));
    sky.b.show(CLEAN);
    let main = &sky.b.page;
    let host = Some(main.window().window_id().as_u64() as isize);
    let news = || std::mem::take(&mut sky.desk.0.borrow_mut().along);
    sky.takes(main, "title-sample.files", FREE).lets_go(main);
    let own = sky.own("sample.files");
    let id = own.window().window_id();
    assert_eq!(news(), [(id, host)]);
    sky.takes(main, &format!("tab-{CLEAN}"), FREE);
    sky.docks(main, &own, "panel-sample.files", "guide-join");
    assert_eq!(sky.b.window_of(CLEAN), Some(own.window()));
    assert_eq!(
        news(),
        [(id, None)],
        "the document had a window of its own on the way, like every other"
    );
    sky.b.put(CLEAN, Place::Closed);
    assert_eq!(news(), [(id, host)]);
    sky.b.act(|dock, window, cx| dock.show(CLEAN, window, cx));
    assert_eq!(sky.b.window_of(CLEAN), Some(own.window()), "it opens where it closed");
    assert_eq!(news(), [(id, None)]);
}

/// The one in front closes during the drag. The others go on.
#[gpui::test]
fn a_panel_that_closes_during_a_drag_stays_closed(cx: &mut TestAppContext) {
    for is_let_go in [false, true] {
        let sky = over(three(cx));
        let main = &sky.b.page;
        sky.takes(main, "title-sample.files", FREE);
        sky.b.put("sample.files", Place::Closed);
        if is_let_go {
            sky.docks(main, main, "panel-sample.counter", "guide-right");
        } else {
            main.press("escape");
            sky.b.cx.run_until_parked();
            sky.lets_go(main);
        }
        assert_eq!(
            THREE.map(|id| sky.b.place(id)),
            [Place::Closed, Place::Docked, Place::Docked],
            "{is_let_go}"
        );
    }
}

/// A display goes during the drag, and the system puts the main window elsewhere.
#[gpui::test]
fn a_window_goes_back_only_to_a_display_that_is_there(cx: &mut TestAppContext) {
    let sky = over(three(cx));
    let main = &sky.b.page;
    sky.takes(main, "title-sample.files", FREE).lets_go(main);
    let own = sky.own("sample.files");
    let (id, host) = (own.window().window_id(), main.window().window_id());
    let was = sky.desk.place(id);
    sky.takes(&own, "title-bar", sky.middle(main, "panel-sample.counter"));
    assert!(sky.guides().is_some());
    for (one, place, _) in &mut sky.desk.0.borrow_mut().windows {
        if *one == host {
            place.y += 100.0;
        }
    }
    sky.desk.0.borrow_mut().display = Some(MAIN);
    sky.goes(&own, sky.middle(main, "panel-sample.counter"));
    let guides = sky.guides().expect("they are over it again");
    assert_eq!(sky.desk.place(guides.window().window_id()), sky.desk.place(host));
    let now = sky.desk.place(id);
    assert_ne!(now, was);
    own.press("escape");
    sky.b.cx.run_until_parked();
    sky.lets_go(&own);
    assert_eq!(sky.desk.place(id), now);
}

#[gpui::test]
fn guides_stay(cx: &mut TestAppContext) {
    let sky = over(three(cx));
    let main = &sky.b.page;
    sky.takes(main, "title-sample.files", FREE).lets_go(main);
    let own = sky.own("sample.files");
    let (id, host) = (own.window().window_id(), main.window().window_id());
    let was = sky.desk.place(id);
    sky.takes(&own, "title-bar", sky.middle(main, "panel-sample.counter"));
    assert!(sky.guides().is_some());
    for (one, place, _) in &mut sky.desk.0.borrow_mut().windows {
        if *one == host {
            place.y += 100.0;
        }
    }
    sky.desk.0.borrow_mut().display = Some(MAIN);
    sky.goes(&own, sky.middle(main, "panel-sample.counter"));
    let guides = sky.guides().expect("they are over it again");
    assert_eq!(sky.desk.place(guides.window().window_id()), sky.desk.place(host));
    let now = sky.desk.place(id);
    assert_ne!(now, was);
    own.press("escape");
    sky.b.cx.run_until_parked();
    sky.lets_go(&own);
    assert_eq!(sky.desk.place(id), now);
}

/// Nobody heard the button go up, and the person takes the next panel at once.
#[gpui::test]
fn the_next_drag_ends_the_one_before(cx: &mut TestAppContext) {
    let sky = over(three(cx));
    let main = &sky.b.page;
    let before = sky.b.save();
    sky.takes(main, "title-sample.files", sky.middle(main, "panel-sample.counter"));
    assert!(sky.guides().is_some());
    sky.takes(main, "title-sample.counter", FREE).lets_go(main);
    assert!(sky.guides().is_none());
    assert_eq!(sky.b.cx.windows(), [main.window()]);
    assert_eq!(sky.b.save()["dock"], before["dock"]);
    sky.takes(main, "title-sample.files", FREE).lets_go(main);
    assert_eq!(sky.b.cx.windows().len(), 2, "again it works");
}

/// A quick flick: the button goes up, or Esc down, before the system has the window.
#[gpui::test]
fn a_drag_can_end_before_its_window_is_there(cx: &mut TestAppContext) {
    for with_esc in [false, true] {
        let sky = over(three(cx));
        let main = &sky.b.page;
        let before = sky.b.save();
        let from = sky.middle(main, "title-sample.files");
        (sky.desk.0.borrow_mut().pointer, sky.desk.0.borrow_mut().is_held) = (point(from.0, from.1), true);
        let mut cx = VisualTestContext::from_window(main.window(), &sky.b.cx);
        cx.update(|window, cx| window.render_frame(cx));
        cx.simulate_mouse_down(sky.local(main), MouseButton::Left, Modifiers::default());
        sky.desk.0.borrow_mut().pointer = point(FREE.0, FREE.1);
        let at = sky.local(main);
        let moved = MouseMoveEvent {
            position: at,
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        };
        let up = MouseUpEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: Modifiers::default(),
            click_count: 1,
        };
        // Between these steps nothing else has its turn.
        cx.update(|window, cx| window.dispatch_event(moved.to_platform_input(), cx));
        if with_esc {
            cx.update(|window, cx| window.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx));
        }
        sky.desk.0.borrow_mut().is_held = false;
        cx.update(|window, cx| window.dispatch_event(up.to_platform_input(), cx));
        assert!(sky.desk.0.borrow().shown.is_empty(), "its window isn't shown yet");
        sky.b.cx.run_until_parked();
        if with_esc {
            assert_eq!(sky.b.cx.windows(), [main.window()]);
            assert_eq!(sky.b.save()["dock"], before["dock"]);
        } else {
            let own = sky.own("sample.files").window().window_id();
            assert_eq!(held_at(sky.desk.place(own), 1.0), FREE);
            assert!(sky.desk.0.borrow().shown.contains(&own));
        }
    }
}

#[gpui::test]
fn esc_before_its_window(cx: &mut TestAppContext) {
    for with_esc in [true] {
        let sky = over(three(cx));
        let main = &sky.b.page;
        let before = sky.b.save();
        let from = sky.middle(main, "title-sample.files");
        (sky.desk.0.borrow_mut().pointer, sky.desk.0.borrow_mut().is_held) = (point(from.0, from.1), true);
        let mut cx = VisualTestContext::from_window(main.window(), &sky.b.cx);
        cx.update(|window, cx| window.render_frame(cx));
        cx.simulate_mouse_down(sky.local(main), MouseButton::Left, Modifiers::default());
        sky.desk.0.borrow_mut().pointer = point(FREE.0, FREE.1);
        let at = sky.local(main);
        let moved = MouseMoveEvent {
            position: at,
            pressed_button: Some(MouseButton::Left),
            modifiers: Modifiers::default(),
        };
        let up = MouseUpEvent {
            button: MouseButton::Left,
            position: at,
            modifiers: Modifiers::default(),
            click_count: 1,
        };
        // Between these steps nothing else has its turn.
        cx.update(|window, cx| window.dispatch_event(moved.to_platform_input(), cx));
        if with_esc {
            cx.update(|window, cx| window.dispatch_keystroke(gpui::Keystroke::parse("escape").unwrap(), cx));
        }
        sky.desk.0.borrow_mut().is_held = false;
        cx.update(|window, cx| window.dispatch_event(up.to_platform_input(), cx));
        assert!(sky.desk.0.borrow().shown.is_empty(), "its window isn't shown yet");
        sky.b.cx.run_until_parked();
        if with_esc {
            assert_eq!(sky.b.cx.windows(), [main.window()]);
            assert_eq!(sky.b.save()["dock"], before["dock"]);
        } else {
            let own = sky.own("sample.files").window().window_id();
            assert_eq!(held_at(sky.desk.place(own), 1.0), FREE);
            assert!(sky.desk.0.borrow().shown.contains(&own));
        }
    }
}

/// No guides: below another program's window, with the key, over a group that fills the window, and in a window that waits for a dialog.
#[gpui::test]
fn where_nothing_can_dock_no_guides_are_shown(cx: &mut TestAppContext) {
    let sky = over(three(cx));
    let main = &sky.b.page;
    sky.takes(main, "title-sample.files", FREE).lets_go(main);
    let own = sky.own("sample.files");
    let target = sky.middle(main, "panel-sample.counter");
    sky.takes(&own, "title-bar", target);
    assert!(sky.guides().is_some());
    sky.desk.0.borrow_mut().other_program = Some(MAIN);
    sky.goes(&own, (target.0 + 4.0, target.1));
    assert!(sky.guides().is_none());
    sky.desk.0.borrow_mut().other_program = None;
    sky.goes(&own, target);
    let guides = sky.guides().expect("they come back");
    assert!(guides.shows("guide-join"));
    sky.goes_with(&own, target, sky.b.cx.read(Modifiers::secondary_key));
    let guides = sky.guides();
    assert!(guides.is_none_or(|guides| !guides.shows("guide-join") && !guides.shows("shade")));
    sky.goes(&own, FREE).lets_go(&own);
    sky.b.put("sample.log", Place::Docked);
    main.click("larger-sample.log");
    sky.takes(&own, "title-bar", target);
    assert!(sky.guides().is_none(), "the log fills the window");
    sky.goes(&own, FREE).lets_go(&own);
    main.click("smaller-sample.log");
    sky.b.act(|dock, _, cx| dock.ask_to_reset(cx));
    sky.takes(&own, "title-bar", target);
    assert!(sky.guides().is_none(), "the window waits for an answer");
    sky.lets_go(&own);
    assert_eq!(sky.b.window_of("sample.files"), Some(own.window()));
    sky.b.question(main.window()).expect("it still asks").press("escape");
    sky.b.cx.run_until_parked();
}

/// When as many windows are open as may be, a label goes along inside the window, as on a system that moves no windows.
#[gpui::test]
fn without_another_window_a_label_goes_along_inside(cx: &mut TestAppContext) {
    let sky = over(three(cx));
    let main = &sky.b.page;
    for n in 0..paddock_panels::MAX_POPOUTS {
        let id = format!("{COUNTER}#{n}");
        sky.b.act(|dock, window, cx| {
            dock.show(&id, window, cx);
            dock.put(&id, Place::PoppedOut, window, cx);
        });
    }
    let windows = sky.b.cx.windows().len();
    sky.takes(main, "title-sample.files", sky.middle(main, "panel-sample.counter"));
    assert_eq!(sky.b.cx.windows().len(), windows);
    assert!(main.shows("dragged") && main.shows("guide-join"));
    sky.lets_go(main);
    assert_eq!(sky.b.place("sample.files"), Place::Docked);
}

/// Another display can have another scale: a window is so much larger there, and what is below the pointer too.
#[gpui::test]
fn a_window_keeps_below_the_pointer_with_another_scale(cx: &mut TestAppContext) {
    let sky = over(three(cx));
    let main = &sky.b.page;
    sky.takes(main, "title-sample.files", FREE).lets_go(main);
    let own = sky.own("sample.files");
    let (id, host) = (own.window().window_id(), main.window().window_id());
    for (one, place, scale) in &mut sky.desk.0.borrow_mut().windows {
        if *one == id || *one == host {
            *scale = 2.0;
            (place.width, place.height) = (place.width * 2.0, place.height * 2.0);
        }
    }
    let grip = sky.middle(&own, "title-bar");
    let was = sky.desk.place(id);
    sky.takes(&own, "title-bar", (grip.0 + 100.0, grip.1));
    assert_eq!(sky.desk.place(id).x, was.x + 100.0);
    sky.docks(&own, main, "panel-sample.counter", "guide-left");
    assert_eq!(THREE.map(|id| sky.b.place(id)), [Place::Docked; 3]);
}

/// A panel that comes into the window is for a moment a tab of the middle. What the person saw there stays in front.
#[gpui::test]
fn the_tab_in_front_of_the_middle_stays_when_a_panel_comes_in(cx: &mut TestAppContext) {
    let sky = over(three(cx));
    let main = &sky.b.page;
    for id in [COUNTER, TWO] {
        sky.b.act(|dock, window, cx| dock.show(id, window, cx));
    }
    main.click("tab-sample.counter");
    let front = |main: &Page| (main.shows("panel-sample.counter"), main.shows("panel-sample.counter#two"));
    assert_eq!(front(main), (true, false));
    sky.takes(main, "title-sample.files", FREE).lets_go(main);
    let own = sky.own("sample.files");
    sky.takes(&own, "title-bar", FREE);
    sky.docks(&own, main, "panel-sample.counter", "guide-bottom");
    assert_eq!(front(main), (true, false));
    // Also with the button that puts it back.
    sky.b.put("sample.files", Place::PoppedOut);
    sky.own("sample.files").click("dock-window");
    sky.b.cx.run_until_parked();
    assert_eq!(front(main), (true, false));
}
