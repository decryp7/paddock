//! Answers of other threads, and the gate that a test has for them.

use gpui::button::{Button, Kind};
use gpui::test_support::{Page, news, start};
use gpui::theme::{Accent, Look};
use gpui::{AppContext, Context, InteractiveElement, IntoElement, ParentElement, Render, Styled, TestAppContext, Window, div};
use paddock_desktop::beside::{NoAnswer, asks_person, beside};
use paddock_desktop::frame::window_options;
use paddock_desktop::windows;
use paddock_testkit::wait::{recv, wait_until};
use std::cell::RefCell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};

/// What the other program says when it is asked. It is called on the thread that asks.
type Says = Box<dyn FnOnce() -> String + Send>;

/// Each click asks once, and the newest answer stands on the page.
struct Asks {
    /// What the next clicks ask, the last one first.
    next: Vec<Says>,
    said: String,
    clicks: usize,
}

impl Asks {
    fn asks(&mut self, cx: &mut Context<Self>) {
        self.clicks += 1;
        let says = self.next.pop().expect("one answer for each click");
        let answer = beside(cx, "asks", says);
        cx.spawn(async move |this, cx| {
            let said = answer.await.unwrap();
            let shows = |this: &mut Self, cx: &mut Context<Self>| {
                this.said = said;
                cx.notify();
            };
            // The window of a test that is over.
            drop(this.update(cx, shows));
        })
        .detach();
    }
}

impl Render for Asks {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (said, clicks) = (format!("said-{}", self.said), format!("clicks-{}", self.clicks));
        div()
            .size_full()
            .child(Button::new("ask", Kind::Ordinary, "Ask").on_click(cx.listener(|this, _, _, cx| this.asks(cx))))
            .child(div().debug_selector(move || said.clone()).child("the answer"))
            .child(div().debug_selector(move || clicks.clone()).child("the clicks"))
    }
}

struct Shown {
    page: Page,
    cx: TestAppContext,
}

fn shown(cx: &TestAppContext, has_gate: bool, mut asked: Vec<Says>) -> Shown {
    asked.reverse();
    let cx = start(cx, Look::new(Accent::GRAPHITE), |cx| {
        if has_gate {
            cx.set_global(news::Gate::default());
        }
    });
    cx.executor().allow_parking();
    let asks = Asks {
        next: asked,
        said: "nothing".into(),
        clicks: 0,
    };
    cx.update(|cx| drop(windows::show("main", window_options(), cx, |_, cx| cx.new(|_| asks))));
    cx.run_until_parked();
    let page = Page::new("main", cx.read(|cx| windows::get("main", cx)).unwrap(), &cx);
    Shown { page, cx }
}

fn says(what: &'static str) -> Says {
    Box::new(move || what.into())
}

/// An answer that comes only when the sender is used or dropped, and word of its thread being there.
fn held(what: &'static str) -> (Says, Receiver<()>, Sender<()>) {
    let ((begun, is_begun), (go, goes)) = (channel(), channel());
    let says = move || {
        begun.send(()).unwrap();
        // conformance: dropped-error — dropped is let go, too
        let _ = goes.recv();
        what.into()
    };
    (Box::new(says), is_begun, go)
}

fn message(panics: impl FnOnce()) -> String {
    let why = catch_unwind(AssertUnwindSafe(panics)).unwrap_err();
    why.downcast_ref::<String>()
        .cloned()
        .unwrap_or_else(|| (*why.downcast::<&str>().unwrap()).to_owned())
}

/// The other program has the change before it answers. Here it even tells at once that it has it; the page still shows the old state.
#[gpui::test]
fn a_test_that_forgets_to_wait_always_sees_the_old_state(cx: &mut TestAppContext) {
    let (stores, is_stored) = channel();
    let says: Says = Box::new(move || {
        stores.send(()).unwrap();
        "new".into()
    });
    let s = shown(cx, true, vec![says]);
    s.page.click("ask");
    recv("the other program has it", &is_stored);
    // The answer is at the gate. Without one the next look would sometimes see it.
    let gate = s.cx.read(|cx| cx.global::<news::Gate>().clone());
    wait_until("its thread has ended, and the page still shows the old state", || {
        gate.runs().is_empty() && s.page.shows("said-nothing")
    });
    wait_until("the page knows it", || news::looks(&s.cx, || s.page.shows("said-new")));
}

/// Without a gate everything goes as in the program.
#[gpui::test]
fn a_test_without_a_gate_goes_on_as_before(cx: &mut TestAppContext) {
    let s = shown(cx, false, vec![says("new")]);
    s.page.click("ask");
    wait_until("it is there", || news::looks(&s.cx, || s.page.shows("said-new")));
}

/// An answer can come to the gate in the middle of a look, after the look at the other program. Then it waits for the next one.
#[gpui::test]
fn a_look_lets_in_only_what_stood_there_before(cx: &mut TestAppContext) {
    let (first, begun, go) = held("first");
    let s = shown(cx, true, vec![first]);
    s.page.click("ask");
    recv("the thread is there", &begun);
    let gate = s.cx.read(|cx| cx.global::<news::Gate>().clone());
    let comes_meanwhile = || {
        go.send(()).unwrap();
        wait_until("its thread has ended", || gate.runs().is_empty());
        s.cx.run_until_parked();
        false
    };
    news::looks(&s.cx, comes_meanwhile);
    assert!(s.page.shows("said-nothing"), "it came after the look began");
    news::looks(&s.cx, || false);
    assert!(s.page.shows("said-first"));
}

#[gpui::test]
fn whoever_acts_waits_until_nothing_is_on_its_way(cx: &mut TestAppContext) {
    let (first, begun, go) = held("first");
    let s = shown(cx, true, vec![first, says("second")]);
    s.page.click("ask");
    recv("the thread is there", &begun);
    let lets_go = std::thread::spawn(move || go.send(()));
    news::rests(&s.cx);
    assert!(s.page.shows("said-first"));
    lets_go.join().unwrap().unwrap();
}

#[gpui::test]
fn meanwhile_nothing_is_waited_for(cx: &mut TestAppContext) {
    let (first, _begun, go) = held("first");
    let s = shown(cx, true, vec![first, says("second")]);
    s.page.click("ask");
    news::meanwhile(&go, || s.page.click("ask"));
    assert!(s.page.shows("clicks-2") && !s.page.shows("said-first"));
    drop(go);
    news::rests(&s.cx);
    assert!(!s.page.shows("said-nothing"));
}

/// Nobody knows when a person answers, so their question holds nothing up. From their answer on it is on its way again.
#[gpui::test]
fn a_question_that_a_person_has_is_not_on_its_way(cx: &mut TestAppContext) {
    let (chooses, choice) = channel();
    let (asked, is_asked) = channel();
    let says: Says = Box::new(move || {
        asks_person(|| {
            asked.send(()).unwrap();
            choice.recv().unwrap()
        })
    });
    let s = shown(cx, true, vec![says]);
    s.page.click("ask");
    recv("the person is asked", &is_asked);
    let gate = s.cx.read(|cx| cx.global::<news::Gate>().clone());
    assert!(gate.on_its_way().is_empty() && gate.runs().len() == 1);
    // This would wait for ever.
    news::rests(&s.cx);
    assert!(s.page.shows("said-nothing"));
    news::person_answers(&s.cx, |_| chooses.send("chosen".to_owned()).unwrap());
    news::rests(&s.cx);
    assert!(s.page.shows("said-chosen"));
}

/// The line that began it stands in the message of a wait that gives up.
#[gpui::test]
fn what_is_on_its_way_is_known_by_the_line_that_began_it(cx: &mut TestAppContext) {
    let (first, begun, go) = held("first");
    let s = shown(cx, true, vec![first]);
    s.page.click("ask");
    recv("the thread is there", &begun);
    let gate = s.cx.read(|cx| cx.global::<news::Gate>().clone());
    for lines in [gate.on_its_way(), gate.runs()] {
        assert!(lines.len() == 1 && lines[0].contains("beside.rs:"), "{lines:?}");
    }
    drop(go);
    news::rests(&s.cx);
    wait_until("its thread has ended", || gate.runs().is_empty());
}

/// Whoever drops the task waits for nothing, and the thread is still counted until it ends.
#[gpui::test]
fn an_answer_that_nobody_wants_is_not_on_its_way(cx: &mut TestAppContext) {
    let (first, begun, go) = held("first");
    let s = shown(cx, true, Vec::new());
    drop(s.cx.read(|cx| beside(cx, "asks", first)));
    // GPUI lets go of a dropped task in its next step.
    s.cx.run_until_parked();
    recv("the thread is there", &begun);
    let gate = s.cx.read(|cx| cx.global::<news::Gate>().clone());
    assert!(gate.on_its_way().is_empty() && gate.runs().len() == 1);
    drop(go);
    wait_until("its thread has ended", || gate.runs().is_empty());
}

#[gpui::test]
fn work_that_ends_without_an_answer_says_so(cx: &mut TestAppContext) {
    let s = shown(cx, true, Vec::new());
    let came = Rc::new(RefCell::new(None));
    let keeps = came.clone();
    s.cx.update(|cx| {
        let answer = beside(cx, "breaks", || -> String { panic!("made up") });
        cx.spawn(async move |_| drop(keeps.replace(Some(answer.await)))).detach();
    });
    news::rests(&s.cx);
    assert_eq!(came.take(), Some(Err(NoAnswer::Ended)));
}

#[gpui::test]
fn letting_everything_in_is_refused_inside_a_look(cx: &mut TestAppContext) {
    let s = shown(cx, true, Vec::new());
    let why = message(|| {
        news::looks(&s.cx, || {
            news::rests(&s.cx);
            true
        });
    });
    assert!(why.contains("inside a wait"), "{why}");
}
