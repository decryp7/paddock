use futures::FutureExt;
use gpui::button::{Button, Kind};
use gpui::component::input::{Input, InputState};
use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement, Render, Styled, Task, TestAppContext, Window,
    WindowBounds, WindowOptions, bounds, div, point, px, size,
};
use paddock_desktop::dialogs::{self, Choice, NotAsked, OwnButtons, Question};
use paddock_desktop::frame::{Frame, window_options};
use paddock_desktop::windows;
use std::cell::Cell;
use std::rc::Rc;

/// A window that counts the clicks on its content.
struct Main(Rc<Cell<usize>>);

impl Render for Main {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let clicks = self.0.clone();
        let content = div().size_full().debug_selector(|| "content".into());
        let pressed = self.0.clone();
        let act = Button::new("act", Kind::Main, "Save").on_click(move |_, _, _| pressed.set(pressed.get() + 1));
        Frame::new("Main")
            .title_end(act)
            .child(content.on_mouse_down(MouseButton::Left, move |_, _, _| clicks.set(clicks.get() + 1)))
    }
}

struct Program {
    cx: TestAppContext,
    main: Page,
    clicks: Rc<Cell<usize>>,
}

type Answer = Task<Result<Option<&'static str>, NotAsked>>;

impl Program {
    fn new(cx: &TestAppContext) -> Self {
        let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
        let (main, clicks) = Self::window("main", &cx);
        Self { cx, main, clicks }
    }

    fn window(name: &'static str, cx: &TestAppContext) -> (Page, Rc<Cell<usize>>) {
        Self::window_with(name, window_options(), cx)
    }

    fn window_with(name: &'static str, options: WindowOptions, cx: &TestAppContext) -> (Page, Rc<Cell<usize>>) {
        let clicks = Rc::new(Cell::new(0));
        let count = clicks.clone();
        cx.update(|cx| drop(windows::show(name, options, cx, |_, cx| cx.new(|_| Main(count)))));
        cx.run_until_parked();
        (Page::new(name, cx.read(|cx| windows::get(name, cx)).unwrap(), cx), clicks)
    }

    fn dialog(&self) -> Option<Page> {
        let dialog = self.cx.read(|cx| dialogs::blocking(self.main.window().window_id(), cx));
        dialog.map(|d| Page::new("dialog", d, &self.cx))
    }

    /// Asks, without waiting for the window.
    fn start_asking(&self, choices: Vec<Choice>) -> Answer {
        let question = Question {
            title: "Close the file?".into(),
            message: "The file has changes that are not saved.".into(),
            choices,
        };
        self.cx.update(|cx| dialogs::ask(self.main.window(), question, cx))
    }

    fn save_or_discard(&self) -> Answer {
        let answer = self.start_asking(vec![
            Choice::new("save", "Save file"),
            Choice::new("discard", "Discard changes").destroys(),
        ]);
        self.cx.run_until_parked();
        answer
    }

    /// The answer, which must be there.
    fn of(&self, answer: Answer) -> Option<&'static str> {
        self.cx.run_until_parked();
        answer.now_or_never().expect("nobody answered").unwrap()
    }
}

#[gpui::test(iterations = 20)]
fn a_dialog_blocks_only_its_parent(cx: &mut TestAppContext) {
    let program = Program::new(cx);
    let (other, others) = Program::window("other", &program.cx);
    let clicks = || {
        program.main.click("content");
        other.click("content");
        (program.clicks.get(), others.get())
    };
    assert_eq!(clicks(), (1, 1));
    let answer = program.save_or_discard();
    assert!(program.main.shows("shield") && !other.shows("shield"));
    assert_eq!(clicks(), (1, 2));
    program.dialog().unwrap().click("save");
    assert_eq!(program.of(answer), Some("save"));
    assert_eq!(clicks(), (2, 3));
}

#[gpui::test]
fn who_does_not_see_a_question_hears_it(cx: &mut TestAppContext) {
    let program = Program::new(cx);
    let answer = program.save_or_discard();
    let dialog = program.dialog().unwrap();
    let role = crate::roles(&dialog, &program.cx);
    assert_eq!(role("Close the file?"), Some("Label".into()));
    assert_eq!(role("The file has changes that are not saved."), Some("Label".into()));
    dialog.press("escape");
    assert_eq!(program.of(answer), None);
}

#[gpui::test(iterations = 20)]
fn a_window_that_waits_hears_no_key_and_gives_the_focus_back(cx: &mut TestAppContext) {
    let program = Program::new(cx);
    let main = &program.main;
    // The focus stays on the button that was clicked.
    main.click("act").press("enter");
    assert_eq!(program.clicks.get(), 2);
    let answer = program.save_or_discard();
    let dialog = program.dialog().unwrap().window();
    let active = || program.cx.update(|cx| cx.active_window());
    let ways: [fn(&Page); 2] = [
        |main| {
            main.press("enter");
        },
        |main| {
            main.click("content");
        },
    ];
    for way in ways {
        // The person goes to the main window all the same.
        program
            .cx
            .update(|cx| main.window().update(cx, |_, w, _| w.activate_window()))
            .unwrap();
        program.cx.run_until_parked();
        assert_eq!(active(), Some(dialog));
        way(main);
        assert_eq!((program.clicks.get(), active()), (2, Some(dialog)));
    }
    program.dialog().unwrap().press("escape");
    assert_eq!(program.of(answer), None);
    main.press("enter");
    assert_eq!(program.clicks.get(), 3);
}

#[gpui::test]
fn long_buttons_stay_in_the_dialog(cx: &mut TestAppContext) {
    let program = Program::new(cx);
    let answer = program.start_asking(vec![
        Choice::new("save", "Save all changed files"),
        Choice::new("discard", "Discard all changes").destroys(),
        Choice::new("compare", "Compare with the disk"),
    ]);
    program.cx.run_until_parked();
    let dialog = program.dialog().unwrap();
    let size = dialog.frame().size;
    for button in ["cancel", "compare", "discard", "save"] {
        let at = dialog.bounds(button).unwrap();
        assert!(
            at.left() >= px(0.0) && at.right() <= size.width && at.bottom() <= size.height,
            "{button}: {at:?} in {size:?}"
        );
    }
    dialog.press("escape");
    assert_eq!(program.of(answer), None);
}

#[gpui::test]
fn a_long_question_scrolls_and_its_buttons_stay_on_the_display(cx: &mut TestAppContext) {
    let program = Program::new(cx);
    let question = Question {
        title: "Close the file?".into(),
        message: "word ".repeat(4000).into(),
        choices: vec![Choice::new("save", "Save file")],
    };
    let answer = program.cx.update(|cx| dialogs::ask(program.main.window(), question, cx));
    program.cx.run_until_parked();
    let dialog = program.dialog().unwrap();
    let display = program.cx.read(|cx| cx.primary_display().unwrap().bounds().size);
    let height = dialog.frame().size.height;
    assert!(
        height > px(400.0) && height <= display.height * 0.75 + px(1.0),
        "{height:?} of {display:?}"
    );
    for button in ["cancel", "save"] {
        let at = dialog.bounds(button).unwrap();
        assert!(at.top() >= px(0.0) && at.bottom() <= height, "{button}: {at:?} in {height:?}");
    }
    dialog.press("enter");
    assert_eq!(program.of(answer), Some("save"));
}

#[gpui::test(iterations = 20)]
fn escape_cancel_and_close_change_nothing(cx: &mut TestAppContext) {
    let program = Program::new(cx);
    let ways: [fn(&Page); 3] = [
        |dialog| {
            dialog.press("escape");
        },
        |dialog| {
            dialog.click("cancel");
        },
        // The window's own close button: the system ends the window, and nobody asks the dialog.
        |dialog| dialog.vanish(),
    ];
    for way in ways {
        let answer = program.save_or_discard();
        way(&program.dialog().unwrap());
        assert_eq!(program.of(answer), None);
        assert!(program.dialog().is_none() && !program.main.shows("shield"));
    }
}

#[gpui::test(iterations = 20)]
fn enter_takes_the_main_button_but_never_one_that_destroys(cx: &mut TestAppContext) {
    let program = Program::new(cx);
    let answer = program.save_or_discard();
    program.dialog().unwrap().press("enter");
    assert_eq!(program.of(answer), Some("save"));

    let delete = || vec![Choice::new("delete", "Delete file").destroys()];
    let answer = program.start_asking(delete());
    program.cx.run_until_parked();
    program.dialog().unwrap().press("enter");
    assert_eq!(program.of(answer), None);
    // Only when the person goes there.
    let answer = program.start_asking(delete());
    program.cx.run_until_parked();
    program.dialog().unwrap().press("tab enter");
    assert_eq!(program.of(answer), Some("delete"));
}

#[gpui::test(iterations = 20)]
fn a_window_waits_for_one_dialog_at_a_time(cx: &mut TestAppContext) {
    let program = Program::new(cx);
    let busy = |second: Answer| assert!(matches!(second.now_or_never(), Some(Err(NotAsked::Busy))));
    // While the first one opens, and when it is open.
    let first = program.start_asking(vec![Choice::new("save", "Save file")]);
    busy(program.save_or_discard());
    busy(program.save_or_discard());
    program.dialog().unwrap().click("save");
    assert_eq!(program.of(first), Some("save"));
}

#[gpui::test(iterations = 20)]
fn a_click_in_the_parent_can_ask_and_forget(cx: &mut TestAppContext) {
    let program = Program::new(cx);
    let main = program.main.window();
    program.cx.update(|cx| {
        // As a click does it: while the parent is being updated.
        main.update(cx, |_, _, cx| {
            let question = Question {
                title: "Save?".into(),
                message: "Nobody waits for the answer.".into(),
                choices: vec![Choice::new("save", "Save file")],
            };
            drop(dialogs::ask(main, question, cx));
        })
        .unwrap();
    });
    program.cx.run_until_parked();
    program.dialog().unwrap().click("save");
    program.cx.run_until_parked();
    assert!(program.dialog().is_none() && !program.main.shows("shield"));
}

#[gpui::test(iterations = 20)]
fn a_dialog_goes_with_its_parent(cx: &mut TestAppContext) {
    let program = Program::new(cx);
    let answer = program.save_or_discard();
    program.main.vanish();
    assert_eq!((program.of(answer), program.cx.windows().len()), (None, 0));
    let late = program.save_or_discard();
    assert!(matches!(late.now_or_never(), Some(Err(NotAsked::NoParent))));
}

/// The parent closes after each number of steps while the dialog opens.
#[gpui::test(iterations = 20)]
fn a_dialog_that_opens_goes_with_its_parent(cx: &mut TestAppContext) {
    for steps in 0..10 {
        let program = Program::new(cx);
        let answer = program.start_asking(vec![Choice::new("save", "Save file")]);
        for _ in 0..steps {
            program.cx.executor().tick();
        }
        program.main.vanish();
        let left = program.cx.windows().len();
        let answer = answer
            .now_or_never()
            .unwrap_or_else(|| panic!("nobody answered after {steps} steps, {left} windows"));
        assert!(matches!(answer, Ok(None) | Err(NotAsked::NoParent)), "after {steps} steps");
        assert_eq!(program.cx.windows().len(), 0, "after {steps} steps");
    }
}

/// A form with one field.
struct Name(Entity<InputState>);

impl Render for Name {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().h(px(300.0)).child(Input::new(&self.0))
    }
}

#[gpui::test(iterations = 20)]
fn a_form_gives_what_was_typed_and_is_as_high_as_its_content(cx: &mut TestAppContext) {
    let program = Program::new(cx);
    let entered = program.cx.update(|cx| {
        dialogs::form(program.main.window(), "Rename the file", "Rename file", cx, |window, cx| {
            let field = cx.new(|cx| InputState::new(window, cx));
            field.update(cx, |field, cx| field.focus(window, cx));
            cx.new(|_| Name(field))
        })
    });
    program.cx.run_until_parked();
    let dialog = program.dialog().unwrap();
    assert!(dialog.shows("confirm"));
    let height = dialog.frame().size.height;
    assert!(height > px(380.0) && height < px(480.0), "{height:?}");
    dialog.type_text("notes.md").press("enter");
    program.cx.run_until_parked();
    let view = entered.now_or_never().expect("nobody answered").unwrap().unwrap();
    assert_eq!(program.cx.read(|cx| view.read(cx).0.read(cx).value().to_string()), "notes.md");
}

#[cfg(feature = "leak-detection")]
#[gpui::test]
fn nothing_is_left_after_20_dialogs(cx: &mut TestAppContext) {
    let program = Program::new(cx);
    gpui::test_support::leaks::assert_nothing_stays(&program.cx, 20, || {
        let answer = program.save_or_discard();
        program.dialog().unwrap().press("escape");
        assert_eq!(program.of(answer), None);
    });
}

/// A form with a field of a few entries.
struct Unit(Entity<gpui::field::Choice>);

impl Render for Unit {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().h(px(300.0)).child(gpui::field::Field::choice("unit", "Unit", &self.0, cx))
    }
}

type Entered = Task<Result<Option<Entity<Unit>>, NotAsked>>;

fn unit(program: &Program) -> (Entered, Page) {
    let entered = program.cx.update(|cx| {
        dialogs::form(program.main.window(), "Unit", "Take unit", cx, |_, cx| {
            let entry = |v: &str| gpui::field::Entry {
                value: v.into(),
                label: v.to_owned().into(),
            };
            let choice = cx.new(|cx| gpui::field::Choice::new(vec![entry("c"), entry("f")], "c", cx));
            cx.new(|_| Unit(choice))
        })
    });
    program.cx.run_until_parked();
    let dialog = program.dialog().unwrap();
    dialog.click("unit");
    assert!(dialog.shows("menu-0"));
    (entered, dialog)
}

#[gpui::test]
fn enter_in_a_menu_of_a_form_chooses(cx: &mut TestAppContext) {
    let program = Program::new(cx);
    let (_entered, dialog) = unit(&program);
    dialog.press("down enter");
    assert!(program.dialog().is_some(), "Enter in the menu confirmed the whole form");
    assert!(dialog.shows("chosen-f"));
    dialog.press("escape");
    assert!(program.dialog().is_none());
}

#[gpui::test]
fn escape_in_a_menu_of_a_form_closes_only_the_menu(cx: &mut TestAppContext) {
    let program = Program::new(cx);
    let (_entered, dialog) = unit(&program);
    dialog.press("escape");
    assert!(program.dialog().is_some(), "Esc in the menu cancelled the whole form");
    assert!(!dialog.shows("menu-0"));
    dialog.press("escape");
    assert!(program.dialog().is_none());
}

/// A view with its own buttons. "Send" is off until something is typed, and fails the first time.
struct Send {
    text: Entity<InputState>,
    failed: bool,
    dropped: Rc<Cell<usize>>,
}

impl Send {
    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.text.read(cx).value().is_empty() {
            return;
        }
        if std::mem::replace(&mut self.failed, true) {
            window.remove_window();
        }
        cx.notify();
    }
}

impl Drop for Send {
    fn drop(&mut self) {
        self.dropped.set(self.dropped.get() + 1);
    }
}

impl OwnButtons for Send {
    fn inside(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .on_action(cx.listener(|v, _: &dialogs::Confirm, window, cx| v.send(window, cx)))
            .child(Input::new(&self.text))
            .children(
                self.failed
                    .then(|| div().debug_selector(|| "why".into()).h(px(100.0)).child("Nobody answers.")),
            )
    }

    fn buttons(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let send = Button::new("send", Kind::Main, "Send").on_click(cx.listener(|v, _, window, cx| v.send(window, cx)));
        div()
            .child(Button::new("close", Kind::Quiet, "Close").on_click(|_, window, _| window.remove_window()))
            .child(send)
    }
}

type Closed = Task<Result<(), NotAsked>>;

fn send(program: &Program, focused: bool) -> (Closed, Rc<Cell<usize>>) {
    let dropped = Rc::<Cell<usize>>::default();
    let counts = dropped.clone();
    let closed = program.cx.update(|cx| {
        dialogs::own(program.main.window(), "Send the file", cx, move |window, cx| {
            let text = cx.new(|cx| InputState::new(window, cx));
            if focused {
                text.update(cx, |text, cx| text.focus(window, cx));
            }
            cx.new(|_| Send {
                text,
                failed: false,
                dropped: counts,
            })
        })
    });
    program.cx.run_until_parked();
    (closed, dropped)
}

#[gpui::test(iterations = 20)]
fn a_view_with_its_own_buttons_stays_until_it_closes_itself(cx: &mut TestAppContext) {
    let program = Program::new(cx);
    let (closed, dropped) = send(&program, true);
    let dialog = program.dialog().unwrap();
    assert!(!dialog.shows("cancel") && dialog.shows("Send the file") && program.main.shows("shield"));
    dialog.press("enter");
    assert!(!dialog.shows("why"), "nothing was typed");
    let low = dialog.frame().size.height;
    dialog.type_text("notes").press("enter");
    assert!(dialog.shows("why"));
    let high = dialog.frame().size.height;
    assert_eq!(high, low + px(100.0), "the window is as high as its content");
    dialog.click("send");
    program.cx.run_until_parked();
    assert!(program.dialog().is_none() && !program.main.shows("shield"));
    assert!(matches!(closed.now_or_never(), Some(Ok(()))));
    assert_eq!(dropped.get(), 1);
    // The parent is free again.
    program.main.click("content");
    assert_eq!(program.clicks.get(), 1);
}

#[gpui::test(iterations = 20)]
fn escape_and_close_end_a_view_with_its_own_buttons(cx: &mut TestAppContext) {
    let ways: [fn(&Page); 2] = [
        |dialog| {
            dialog.press("escape");
        },
        |dialog| dialog.vanish(),
    ];
    for (n, way) in ways.into_iter().enumerate() {
        for focused in [true, false] {
            let program = Program::new(cx);
            let (closed, dropped) = send(&program, focused);
            way(&program.dialog().unwrap());
            program.cx.run_until_parked();
            assert!(program.dialog().is_none() && !program.main.shows("shield"), "way {n}, {focused}");
            assert!(matches!(closed.now_or_never(), Some(Ok(()))));
            assert_eq!(dropped.get(), 1);
        }
    }
}

/// Enter is the button that has the focus, and only in a field it is the main one.
#[gpui::test(iterations = 20)]
fn enter_on_a_button_of_a_view_clicks_that_button(cx: &mut TestAppContext) {
    let program = Program::new(cx);
    let (_closed, _) = send(&program, true);
    let dialog = program.dialog().unwrap();
    dialog.type_text("notes").press("tab enter");
    program.cx.run_until_parked();
    assert!(program.dialog().is_none(), "Close was not clicked");
    let (_closed, _) = send(&program, true);
    let dialog = program.dialog().unwrap();
    dialog.type_text("notes").press("tab tab enter");
    assert!(dialog.shows("why"), "Send was not clicked");
    dialog.press("enter");
    program.cx.run_until_parked();
    assert!(program.dialog().is_none(), "Send was clicked once each time");
}

#[gpui::test(iterations = 20)]
fn a_view_with_its_own_buttons_goes_with_its_parent(cx: &mut TestAppContext) {
    let program = Program::new(cx);
    let (closed, dropped) = send(&program, true);
    program.main.vanish();
    program.cx.run_until_parked();
    assert!(matches!(closed.now_or_never(), Some(Ok(()))));
    assert_eq!((dropped.get(), program.cx.windows().len()), (1, 0));
}

/// What stands in it comes by itself, after the dialog was opened.
struct Comes(f32);

impl Comes {
    fn block(&self) -> impl IntoElement + use<> {
        div().debug_selector(|| "block".into()).flex_none().h(px(self.0))
    }
}

impl Render for Comes {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.block()
    }
}

impl OwnButtons for Comes {
    fn inside(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.block()
    }

    fn buttons(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Button::new("cancel", Kind::Quiet, "Close").on_click(|_, window, _| window.remove_window())
    }
}

#[gpui::test(iterations = 20)]
fn a_click_on_a_button_arrives_while_the_inside_grows_or_shrinks(cx: &mut TestAppContext) {
    for (own, then) in [(true, 90.0), (true, 5.0), (false, 90.0), (false, 5.0)] {
        let program = Program::new(cx);
        let parent = program.main.window();
        let comes = program.cx.update(|cx| {
            let comes = cx.new(|_| Comes(20.0));
            let view = comes.clone();
            if own {
                dialogs::own(parent, "Send", cx, |_, _| view).detach();
            } else {
                dialogs::form(parent, "Send", "Send file", cx, |_, _| view).detach();
            }
            comes
        });
        program.cx.run_until_parked();
        let dialog = program.dialog().unwrap();
        let before = (dialog.frame().size, dialog.bounds("cancel"));
        dialog.hold("cancel", 0.0, 0.0);
        program.cx.clone().update(|cx| {
            comes.update(cx, |comes, cx| {
                comes.0 = then;
                cx.notify();
            });
        });
        program.cx.run_until_parked();
        assert_eq!(dialog.bounds("block").map(|b| b.size.height), Some(px(then)), "it is drawn");
        assert_eq!((dialog.frame().size, dialog.bounds("cancel")), before, "own: {own}, {then}");
        dialog.release();
        program.cx.run_until_parked();
        assert!(program.dialog().is_none(), "the click is lost; own: {own}, {then}");
    }
}

/// Every dialog is as high as what is in it, and its first line and its buttons are seen at once. That holds wherever its parent stands.
#[gpui::test(iterations = 20)]
fn a_high_dialog_shows_its_beginning_and_its_buttons_as_it_opens(cx: &mut TestAppContext) {
    // GPUI's display in memory is 1920 x 1080. A smaller one is in the unit test of the place.
    for own in [true, false] {
        let program = Program::new(cx);
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds(
                point(px(400.0), px(560.0)),
                size(px(1000.0), px(500.0)),
            ))),
            ..window_options()
        };
        let (low, _) = Program::window_with("low", options, &program.cx);
        let parent = low.window();
        program.cx.update(|cx| {
            let view = cx.new(|_| Comes(600.0));
            if own {
                dialogs::own(parent, "Send", cx, |_, _| view).detach();
            } else {
                dialogs::form(parent, "Send", "Send file", cx, |_, _| view).detach();
            }
        });
        program.cx.run_until_parked();
        let of = || program.cx.read(|cx| dialogs::blocking(parent.window_id(), cx));
        let dialog = Page::new("dialog", of().unwrap(), &program.cx);
        let (frame, case) = (dialog.frame(), format!("own: {own}"));
        assert!(frame.bottom() <= px(1080.0), "{case}: {frame:?}");
        let (block, close) = (dialog.bounds("block").unwrap(), dialog.bounds("cancel").unwrap());
        assert!(close.bottom() <= frame.size.height, "{case}: {close:?} in {frame:?}");
        assert!(block.top() < px(100.0) && block.bottom() < close.top(), "{case}: {block:?}");
        dialog.click("cancel");
        program.cx.run_until_parked();
        assert!(of().is_none(), "{case}");
    }
}
