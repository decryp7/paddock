use futures::FutureExt;
use futures::channel::oneshot;
use gpui::button::{Button, Kind};
use gpui::component::input::{Input, InputState};
use gpui::test_support::{Page, only_looks, start};
use gpui::theme::{Accent, Look};
use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement, Render, Styled, TestAppContext, Window,
    WindowOptions, div, px,
};

use std::sync::mpsc::{Sender, channel};

struct Form {
    name: Entity<InputState>,
    saved: usize,
    held: bool,
    twice: bool,
    /// The button is off, and this hears of each picture of it.
    off: Option<Sender<()>>,
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(hears) = &self.off {
            hears.send(()).unwrap();
        }
        div()
            .size_full()
            .child(Input::new(&self.name))
            .child(
                Button::new("save", Kind::Main, "Save it")
                    .off(self.off.is_some())
                    .on_click(cx.listener(|form, _, _, cx| {
                        form.saved += 1;
                        cx.notify();
                    })),
            )
            .child(
                div()
                    .debug_selector(|| "handle".into())
                    .size(px(20.0))
                    .on_mouse_down(MouseButton::Left, cx.listener(|form, _, _, _| form.held = true))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(|form, _, _, _| form.held = false)),
            )
            .children(
                self.twice
                    .then(|| ["one", "two"].map(|id| Button::new(id, Kind::Ordinary, "Same")))
                    .into_iter()
                    .flatten(),
            )
            .children((self.saved > 0).then(|| div().debug_selector(|| "saved".into()).size(px(10.0))))
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "the page object is tested below the crate that opens windows"
)]
fn form(cx: &TestAppContext) -> (Page, Entity<Form>, TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let opening = cx.update(|cx| {
        gpui::open_window(WindowOptions::default(), cx, |window, cx| {
            let name = cx.new(|cx| InputState::new(window, cx));
            name.update(cx, |name, cx| name.focus(window, cx));
            cx.new(|_| Form {
                name,
                saved: 0,
                held: false,
                twice: false,
                off: None,
            })
        })
    });
    cx.run_until_parked();
    let (window, view) = opening.now_or_never().expect("it is open").unwrap();
    (Page::new("form", window, &cx), view, cx)
}

#[gpui::test]
fn a_page_is_used_as_a_person_does(cx: &mut TestAppContext) {
    let (page, view, cx) = form(cx);
    assert!(!page.shows("saved"));
    page.type_text("Ada").click("save").click("Save it");
    assert!(page.shows("saved"));
    assert_eq!(
        cx.read(|cx| (view.read(cx).saved, view.read(cx).name.read(cx).value().to_string())),
        (2, "Ada".into())
    );
    page.hold("handle", 200.0, 200.0);
    assert!(cx.read(|cx| view.read(cx).held));
    page.release();
    assert!(!cx.read(|cx| view.read(cx).held));
}

#[gpui::test]
#[should_panic(expected = "the form has no \"send\". It shows, of GPUI Kit's parts")]
fn a_missing_element_says_what_is_there(cx: &mut TestAppContext) {
    form(cx).0.click("send");
}

#[gpui::test]
#[should_panic(expected = "the form has \"Same\" more than once; use the id of one")]
fn a_label_that_two_elements_have_is_refused(cx: &mut TestAppContext) {
    let (page, view, cx) = form(cx);
    cx.update(|cx| view.update(cx, |form, _| form.twice = true));
    page.click("one").click("Same");
}

/// Parts that a person can't see whole or can't tell apart, and beside each a like one that is right.
struct Narrow {
    example: Entity<InputState>,
}

impl Render for Narrow {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let at = |x: f32, y: f32| div().absolute().left(px(x)).top(px(y));
        let button = |id: &'static str| Button::new(id, Kind::Ordinary, "A button");
        let field = |width: f32| div().w(px(width)).child(Input::new(&self.example));
        div()
            .size_full()
            .relative()
            .child(at(0.0, 0.0).child(button("whole")))
            .child(at(370.0, 0.0).child(button("outside")))
            .child(
                at(0.0, 50.0)
                    .w(px(40.0))
                    .overflow_hidden()
                    .child(div().w(px(100.0)).flex_none().child(button("cut"))),
            )
            .child(at(0.0, 100.0).child(button("below")))
            .child(at(20.0, 110.0).child(button("above")))
            .child(at(0.0, 150.0).child(field(300.0)))
            .child(at(0.0, 200.0).child(field(60.0)))
            .child(at(0.0, 250.0).id("notices").child(at(0.0, 0.0).child(button("notice"))))
            .child(at(0.0, 250.0).child(button("covered")))
            // The lower half is scrolled out of sight, under what stands below.
            .child(at(0.0, 300.0).h(px(14.0)).w(px(200.0)).overflow_hidden().child(button("scrolled")))
            .child(at(0.0, 316.0).child(button("status")))
    }
}

#[gpui::test]
#[expect(
    clippy::disallowed_methods,
    reason = "the page object is tested below the crate that opens windows"
)]
fn what_is_cut_off_or_covered_is_named(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
    let opening = cx.update(|cx| {
        gpui::open_window(WindowOptions::default(), cx, |window, cx| {
            let example = cx.new(|cx| InputState::new(window, cx).placeholder("Name of the workspace"));
            cx.new(|_| Narrow { example })
        })
    });
    cx.run_until_parked();
    let page = Page::new("narrow", opening.now_or_never().expect("it is open").unwrap().0, &cx);
    page.resize(400.0, 400.0);
    let found = page.cut_off();
    let named = |what: &str| found.iter().filter(|fault| fault.contains(what)).count();
    let expected = ["outside leaves the window", "cut is cut off", "has no room for \"Name of", "above"];
    assert_eq!(expected.map(named), [1; 4], "{found:#?}");
    let wrong = ["whole", "notice", "covered", "scrolled"];
    assert_eq!(wrong.map(named), [0; 4], "{found:#?}");
}

/// As with an answer that is still on its way from another thread: it comes after the window has been drawn a few times with the button off.
#[gpui::test]
fn a_click_waits_until_the_button_is_on(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (page, view, cx) = form(cx);
    let (hears, drawn) = channel();
    let (answers, answer) = oneshot::channel();
    cx.update(|cx| {
        view.update(cx, |form, cx| {
            form.off = Some(hears);
            cx.notify();
            cx.spawn(async move |form, cx| {
                answer.await.unwrap();
                form.update(cx, |form, cx| {
                    form.off = None;
                    cx.notify();
                })
                .unwrap();
            })
            .detach();
        });
    });
    page.click_off("save");
    let saved = || cx.read(|cx| view.read(cx).saved);
    assert_eq!((saved(), page.is_on("save")), (0, false));
    let already = drawn.try_iter().count();
    assert!(already > 0);
    let thread = std::thread::spawn(move || {
        // One look at the button draws it at most three times.
        drawn.iter().take(4).count();
        std::thread::sleep(std::time::Duration::from_millis(500));
        answers.send(()).unwrap();
        // The window may be drawn once more before the answer has arrived.
        drawn
    });
    page.click("save");
    assert_eq!((saved(), page.is_on("save")), (1, true));
    drop(thread.join().unwrap());
}

#[gpui::test]
fn a_click_waits_until_the_button_is_on_as_it_was(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let (page, view, cx) = form(cx);
    let (hears, drawn) = channel();
    let (answers, answer) = oneshot::channel();
    cx.update(|cx| {
        view.update(cx, |form, cx| {
            form.off = Some(hears);
            cx.notify();
            cx.spawn(async move |form, cx| {
                answer.await.unwrap();
                form.update(cx, |form, cx| {
                    form.off = None;
                    cx.notify();
                })
                .unwrap();
            })
            .detach();
        });
    });
    page.click_off("save");
    let saved = || cx.read(|cx| view.read(cx).saved);
    assert_eq!((saved(), page.is_on("save")), (0, false));
    let already = drawn.try_iter().count();
    assert!(already > 0);
    let thread = std::thread::spawn(move || {
        // One look at the button draws it at most three times.
        drawn.iter().take(4).count();
        drop(drawn);
        std::thread::sleep(std::time::Duration::from_millis(500));
        answers.send(()).unwrap();
    });
    page.click("save");
    assert_eq!((saved(), page.is_on("save")), (1, true));
    thread.join().unwrap();
}

#[gpui::test]
#[should_panic(expected = "\"save\" in the form is not off")]
fn a_button_that_is_on_is_not_clicked_as_one_that_is_off(cx: &mut TestAppContext) {
    form(cx).0.click_off("save");
}

#[gpui::test]
fn nobody_clicks_or_types_while_a_test_only_looks(cx: &mut TestAppContext) {
    let (page, form, cx) = form(cx);
    let acts: [(&str, &dyn Fn()); 3] = [
        ("a click", &|| _ = page.click("save")),
        ("a key", &|| _ = page.press("tab")),
        ("a text", &|| _ = page.type_text("a")),
    ];
    for (what, act) in acts {
        let refused = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| only_looks(act)));
        let why = *refused.expect_err(what).downcast::<String>().unwrap();
        assert!(why.contains("act once before it"), "{what}: {why}");
    }
    assert!(only_looks(|| page.is_on("save") && !page.shows("saved")));
    page.click("save");
    assert_eq!(cx.read(|cx| form.read(cx).saved), 1);
}
