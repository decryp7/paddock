//! The stage of a program's window tests.

use gpui::button::{Button, Kind};
use gpui::test_support::Page;
use gpui::theme::{Accent, Look};
use gpui::{AppContext, Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, Task, TestAppContext, Window, div};
use paddock_desktop::beside::{arrives, beside};
use paddock_desktop::test_support::Stage;
use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How often the page below asks.
const EACH: Duration = Duration::from_secs(3);

/// The other program: it has a value, and counts how often it was asked.
#[derive(Clone, Default)]
struct Other {
    value: Arc<AtomicUsize>,
    asked: Arc<AtomicUsize>,
    /// What the page showed at each click.
    seen: Arc<Mutex<Vec<usize>>>,
    /// Who holds it keeps the answers back.
    busy: Arc<Mutex<()>>,
}

impl Other {
    fn adds(&self, n: usize) -> usize {
        // It stores first and answers then, and the answer waits while somebody holds it.
        let now = self.value.fetch_add(n, Ordering::SeqCst) + n;
        self.asked.fetch_add(1, Ordering::SeqCst);
        drop(self.busy.lock().unwrap());
        now
    }
    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

/// A page that asks again every three seconds, counted from the last answer, and has a button that adds one.
struct Looks {
    other: Other,
    shows: usize,
    waits: Task<()>,
}

impl Looks {
    fn new(other: Other, cx: &mut Context<Self>) -> Self {
        let waits = Self::asks(&other, 0, cx);
        Self { other, shows: 0, waits }
    }

    fn asks(other: &Other, adds: usize, cx: &mut Context<Self>) -> Task<()> {
        let asked = other.clone();
        let answer = beside(cx, "looks", move || asked.adds(adds));
        cx.spawn(async move |this, cx| {
            let value = answer.await.unwrap();
            let shows = |this: &mut Self, cx: &mut Context<Self>| {
                this.shows = value;
                cx.notify();
            };
            if this.update(cx, shows).is_err() {
                return;
            }
            cx.background_executor().timer(EACH).await;
            let again = |this: &mut Self, cx: &mut Context<Self>| this.waits = Self::asks(&this.other, 0, cx);
            // The window is gone at the end of a test.
            drop(this.update(cx, again));
        })
    }
}

impl Render for Looks {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shows = format!("shows-{}", self.shows);
        let adds = cx.listener(|this: &mut Self, _, _, cx| {
            this.other.seen.lock().unwrap().push(this.shows);
            this.waits = Self::asks(&this.other, 1, cx);
        });
        div()
            .size_full()
            .child(Button::new("add", Kind::Ordinary, "Add one").on_click(adds))
            .child(div().debug_selector(move || shows.clone()).child("the value"))
    }
}

fn stage(cx: &TestAppContext) -> (Stage, Page, Other) {
    let stage = Stage::new(cx, Look::new(Accent::GRAPHITE), || "where it stands".into());
    let other = Other::default();
    let asks = other.clone();
    let (page, _) = stage.alone("looks", move |_, cx| Looks::new(asks, cx));
    (stage, page, other)
}

#[gpui::test]
fn a_change_is_seen_on_the_page_only_by_waiting_for_it(cx: &mut TestAppContext) {
    let (stage, page, other) = stage(cx);
    page.click("add");
    stage.until("the other program has it", || other.value.load(Ordering::SeqCst) == 1);
    assert!(page.shows("shows-0"), "the page can't know it yet");
    stage.until("the page knows it", || page.shows("shows-1"));
    stage.ends();
}

/// The second click waits for the answer to the first, and both count.
#[gpui::test]
fn two_clicks_land_one_after_the_other(cx: &mut TestAppContext) {
    let (stage, page, other) = stage(cx);
    page.click("add").click("add");
    stage.rests();
    assert!(page.shows("shows-2"));
    assert_eq!(
        *other.seen.lock().unwrap(),
        [0, 1],
        "the page knew the first answer at the second click"
    );
    assert_eq!(other.asked(), 3, "one look of its own and two clicks");
    stage.ends();
}

/// The clock moves only when the answer is in: a pause that begins with the answer is over then, and the page asks again.
#[gpui::test]
fn time_passes_only_when_nothing_is_on_its_way(cx: &mut TestAppContext) {
    let (stage, page, other) = stage(cx);
    page.click("add");
    stage.later(EACH);
    stage.rests();
    assert_eq!(other.asked(), 3, "it asked once more after the click");
    stage.ends();
}

#[gpui::test]
fn time_passes_again_and_again_until_it_holds(cx: &mut TestAppContext) {
    let (stage, page, other) = stage(cx);
    stage.rests();
    let before = other.asked();
    stage.until_later(EACH, "it is asked three times more", || other.asked() == before + 3);
    // What holds already costs no time.
    stage.until_later(EACH, "the value is there", || page.shows("shows-0"));
    assert_eq!(other.asked(), before + 3);
    stage.ends();
}

#[gpui::test]
fn a_click_lands_while_the_test_holds_an_answer_back(cx: &mut TestAppContext) {
    let (stage, page, other) = stage(cx);
    stage.rests();
    let held = other.busy.lock().unwrap();
    page.click("add");
    stage.meanwhile(|| page.click("add"));
    stage.until("both are there", || other.value.load(Ordering::SeqCst) == 2);
    assert!(page.shows("shows-0"));
    drop(held);
    stage.ends();
}

/// What comes by itself while the button is down waits until the press is over, so nothing moves away under it.
#[gpui::test]
fn a_push_between_press_and_release_comes_after_the_release(cx: &mut TestAppContext) {
    let (stage, page, other) = stage(cx);
    page.hold("add", 0.0, 0.0);
    let came = Rc::new(Cell::new(false));
    let notes = came.clone();
    stage.cx.update(|cx| {
        cx.spawn(async move |cx| {
            arrives(cx).await;
            notes.set(true);
        })
        .detach();
    });
    stage.cx.run_until_parked();
    page.release();
    assert!(!came.get());
    stage.rests();
    assert!(came.get() && page.shows("shows-1"));
    assert_eq!(other.asked(), 2, "one look of its own and one click");
    stage.ends();
}

/// A change that is refused is said only when its answer is in. Without the gate this would be a matter of luck.
#[gpui::test]
fn what_must_not_happen_is_looked_for_at_rest(cx: &mut TestAppContext) {
    let (stage, page, _) = stage(cx);
    page.click("add");
    stage.cx.run_until_parked();
    assert!(!page.shows("shows-1"), "without a rest this looks as if nothing came");
    stage.rests();
    assert!(page.shows("shows-1"));
    stage.ends();
}

/// A wait that gives up, or a step that is refused, says where the program stood.
#[gpui::test]
fn a_step_inside_a_wait_is_refused(cx: &mut TestAppContext) {
    let (stage, page, _) = stage(cx);
    type Act<'a> = Box<dyn Fn() + 'a>;
    let acts: [(&str, Act); 3] = [
        (
            "a click",
            Box::new(|| {
                page.click("add");
            }),
        ),
        ("the clock", Box::new(|| stage.later(EACH))),
        ("letting in", Box::new(|| stage.rests())),
    ];
    for (name, act) in acts {
        let waits = || {
            stage.until("it never holds", || {
                act();
                true
            })
        };
        let why = catch_unwind(AssertUnwindSafe(waits)).unwrap_err();
        let why = why.downcast::<String>().unwrap();
        assert!(why.contains("inside a wait"), "{name}: {why}");
    }
    stage.ends();
}

/// The last press of a test may still be under way when the test is over.
#[gpui::test]
fn a_test_ends_after_the_work_that_it_began(cx: &mut TestAppContext) {
    let stage = Stage::new(cx, Look::new(Accent::GRAPHITE), String::new);
    let (lets_go, holds) = std::sync::mpsc::channel::<()>();
    let went_on = Rc::new(Cell::new(false));
    let notes = went_on.clone();
    stage.cx.update(|cx| {
        // It lets go only when the program ends, as an open dialog does.
        let lets_go = RefCell::new(Some(lets_go));
        cx.on_app_quit(move |_| {
            drop(lets_go.take());
            std::future::ready(())
        })
        .detach();
        let asked = beside(cx, "holds", move || holds.recv().is_err());
        cx.spawn(async move |cx| {
            let ended = asked.await.unwrap();
            cx.update(|_| notes.set(ended));
        })
        .detach();
    });
    stage.ends();
    assert!(went_on.get());
}
