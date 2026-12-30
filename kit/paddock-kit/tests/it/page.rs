use futures::FutureExt;
use gpui::component::button::Button;
use gpui::component::input::{Input, InputState};
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement, Render, Styled, TestAppContext, Window,
    WindowOptions, div, px,
};

struct Form {
    name: Entity<InputState>,
    saved: usize,
    held: bool,
    twice: bool,
}

impl Render for Form {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .child(Input::new(&self.name))
            .child(Button::new("save").label("Save it").on_click(cx.listener(|form, _, _, cx| {
                form.saved += 1;
                cx.notify();
            })))
            .child(
                div()
                    .debug_selector(|| "handle".into())
                    .size(px(20.0))
                    .on_mouse_down(MouseButton::Left, cx.listener(|form, _, _, _| form.held = true))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(|form, _, _, _| form.held = false)),
            )
            .children(
                self.twice
                    .then(|| [Button::new("one").label("Same"), Button::new("two").label("Same")])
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
