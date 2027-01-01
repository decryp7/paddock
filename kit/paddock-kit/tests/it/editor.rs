//! The editor and its one-line form.

use futures::channel::oneshot;
use gpui::button::{Button, Kind};
use gpui::component::input::EditorState;
use gpui::editor::{Asked, Came, Changed, Code, Mark, Part, PartKind, Sent, Severity, Suggestion, field};
use gpui::test_support::{Page, start};
use gpui::text::t;
use gpui::theme::{Accent, Look, Scheme, Theme, apply};
use gpui::{
    AppContext, ClipboardItem, Context, Entity, EntityInputHandler, FocusHandle, IntoElement, ParentElement, Render, Styled, Subscription,
    TestAppContext, Window, div, px,
};
use std::cell::RefCell;
use std::rc::Rc;

/// What the program hears.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Heard {
    Changed(String),
    Sent(String),
}

/// A page with one text and something behind it that takes the keyboard too.
struct Shown {
    code: Entity<Code>,
    one_line: bool,
    next: FocusHandle,
    heard: Vec<Heard>,
    _hears: [Subscription; 2],
}

impl Shown {
    fn new(one_line: bool, code: Entity<Code>, cx: &mut Context<Self>) -> Self {
        let hears = [
            cx.subscribe(&code, |page, code, _: &Changed, cx| {
                page.heard.push(Heard::Changed(code.read(cx).text(cx)))
            }),
            cx.subscribe(&code, |page, code, _: &Sent, cx| {
                page.heard.push(Heard::Sent(code.read(cx).text(cx)))
            }),
        ];
        Self {
            code,
            one_line,
            next: cx.focus_handle().tab_stop(true),
            heard: Vec::new(),
            _hears: hears,
        }
    }
}

impl Render for Shown {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let code = if self.one_line {
            field(&self.code, "Query", cx).into_any_element()
        } else {
            div().w_full().h(px(300.0)).child(self.code.clone()).into_any_element()
        };
        let next = Button::new("next", Kind::Ordinary, "Next").track_focus(&self.next);
        div()
            .size_full()
            .p(px(20.0))
            .flex()
            .flex_col()
            .gap(px(20.0))
            .child(code)
            .child(next)
    }
}

/// The page, what it holds, and the program.
struct Stage {
    page: Page,
    shown: Entity<Shown>,
    cx: TestAppContext,
}

impl Stage {
    fn new(cx: &TestAppContext, one_line: bool, code: impl FnOnce(&mut Window, &mut Context<Code>) -> Code + 'static) -> Self {
        let cx = start(cx, Look::new(Accent::GRAPHITE), |_| {});
        let shown = Rc::new(RefCell::new(None));
        let made = shown.clone();
        #[expect(clippy::disallowed_methods, reason = "a window in memory, below the crate that opens windows")]
        cx.update(|cx| {
            let open = gpui::open_window(gpui::WindowOptions::default(), cx, move |window, cx| {
                let code = cx.new(|cx| code(window, cx));
                let shown = cx.new(|cx| Shown::new(one_line, code, cx));
                *made.borrow_mut() = Some(shown.clone());
                shown
            });
            open.detach();
        });
        cx.run_until_parked();
        let shown = shown.take().unwrap();
        Self {
            page: Page::new("editor", cx.windows()[0], &cx),
            shown,
            cx,
        }
    }

    fn line(cx: &TestAppContext, text: &'static str) -> Self {
        Self::new(cx, true, move |window, cx| Code::line("query", text, window, cx))
    }

    fn lines(cx: &TestAppContext, text: impl Into<String>) -> Self {
        let text = text.into();
        Self::new(cx, false, move |window, cx| Code::lines("file", &text, window, cx))
    }

    /// One line, whose program answers what the test says.
    fn asks(cx: &TestAppContext, text: &'static str) -> (Self, Questions) {
        let questions = Questions::default();
        let asked = questions.clone();
        let stage = Self::new(cx, true, move |window, cx| {
            Code::line("query", text, window, cx).suggests(
                move |question, cx| {
                    let (answer, comes) = oneshot::channel();
                    asked.0.borrow_mut().push((question, Some(answer)));
                    // A test that drops its end is a program that goes away.
                    cx.spawn(async move |_| comes.await.unwrap_or_else(|_| Err("the program is gone".into())))
                },
                cx,
            )
        });
        stage.focus();
        (stage, questions)
    }

    fn focus(&self) {
        self.page.click(if self.shown.read_with(&self.cx, |s, _| s.one_line) {
            "query"
        } else {
            "file-text"
        });
    }

    fn code<T>(&self, act: impl FnOnce(&mut Code, &mut Window, &mut Context<Code>) -> T) -> T {
        let code = self.shown.read_with(&self.cx, |shown, _| shown.code.clone());
        let done = self
            .cx
            .clone()
            .update_window(self.page.window(), |_, window, cx| {
                code.update(cx, |code, cx| act(code, window, cx))
            })
            .unwrap();
        self.cx.run_until_parked();
        done
    }

    fn text(&self) -> String {
        self.code(|code, _, cx| code.text(cx))
    }

    /// What the program heard since the last time.
    fn heard(&self) -> Vec<Heard> {
        self.shown.update(&mut self.cx.clone(), |shown, _| std::mem::take(&mut shown.heard))
    }

    /// What GPUI Kit's own editor knows.
    fn inside<T>(&self, look: impl FnOnce(&EditorState) -> T) -> T {
        self.code(|code, _, cx| look(code.inside().read(cx)))
    }

    /// What the list offers that the person sees.
    fn list(&self) -> Option<Vec<String>> {
        let offers = self.code(|code, _, cx| code.offers(cx));
        assert_eq!(self.page.shows("query-list"), offers.is_some());
        offers.map(|(shown, _)| shown.into_iter().map(Into::into).collect())
    }

    /// Whether these words stand on the page.
    fn reads(&self, words: &str) -> bool {
        self.page.shows(words)
    }

    /// To the beginning or the end of the whole text.
    fn go(&self, to_end: bool) -> &Page {
        self.page.press(match (cfg!(target_os = "macos"), to_end) {
            (true, false) => "cmd-up",
            (true, true) => "cmd-down",
            (false, false) => "ctrl-home",
            (false, true) => "ctrl-end",
        })
    }

    fn copy(&self, text: &str) {
        self.cx.write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
    }
}

type Answer = Result<Vec<Suggestion>, String>;
type Question = (Asked, Option<oneshot::Sender<Answer>>);

/// What the program was asked, in order.
#[derive(Clone, Default)]
struct Questions(Rc<RefCell<Vec<Question>>>);

impl Questions {
    fn count(&self) -> usize {
        self.0.borrow().len()
    }

    fn asked(&self, which: usize) -> Asked {
        self.0.borrow()[which].0.clone()
    }

    /// Says whether somebody still waited.
    fn answer(&self, which: usize, answer: Answer, stage: &Stage) -> bool {
        let sender = self.0.borrow_mut()[which].1.take().unwrap();
        let waited = sender.send(answer).is_ok();
        stage.cx.run_until_parked();
        waited
    }
}

fn suggestion(label: &'static str, takes: std::ops::Range<usize>) -> Suggestion {
    Suggestion {
        label: label.into(),
        about: None,
        takes,
        text: label.into(),
    }
}

fn changed(text: &str) -> Heard {
    Heard::Changed(text.into())
}

fn sent(text: &str) -> Heard {
    Heard::Sent(text.into())
}

// One line.

#[gpui::test]
fn the_one_line_form_is_as_high_as_a_line(cx: &mut TestAppContext) {
    let stage = Stage::line(cx, "level = error");
    let (line, field) = stage
        .cx
        .read(|cx| (Theme::get(cx).text.body.line, Theme::get(cx).density.field_height));
    let text = stage.page.bounds("query-text").unwrap();
    assert_eq!(text.size.height, line);
    assert_eq!(stage.page.bounds("query").unwrap().size.height, field);
    // The text stands in it, and not beside it.
    let word = stage.inside(|state| state.range_to_bounds(&(0..5))).unwrap();
    assert!(
        word.top() >= text.top() - px(1.0) && word.bottom() <= text.bottom() + px(1.0),
        "{word:?} in {text:?}"
    );
    let left = stage.page.bounds("query").unwrap().left();
    let inside = stage.cx.read(|cx| Theme::get(cx).space.s3);
    assert_eq!(word.left(), left + inside);
}

#[gpui::test]
fn a_pasted_line_break_is_a_space_and_undo_takes_it_back(cx: &mut TestAppContext) {
    let stage = Stage::line(cx, "");
    stage.focus();
    stage.copy("level = error\r\nhost = a\n");
    stage.page.press("secondary-v");
    assert_eq!(stage.text(), "level = error host = a");
    assert_eq!(stage.heard(), [changed("level = error host = a")]);
    stage.page.press("secondary-z");
    assert_eq!(stage.text(), "");
}

/// A text without a line break goes GPUI Kit's own way.
#[gpui::test]
fn a_pasted_word_takes_the_place_of_the_chosen_one(cx: &mut TestAppContext) {
    let stage = Stage::line(cx, "level");
    stage.focus();
    stage.copy("host");
    stage.page.press("secondary-a secondary-v");
    assert_eq!(stage.text(), "host");
}

#[gpui::test]
fn a_dictated_line_break_is_a_space_and_the_cursor_stays(cx: &mut TestAppContext) {
    let stage = Stage::line(cx, "host = a");
    stage.focus();
    stage.page.press("home");
    stage.code(|code, window, cx| {
        code.inside()
            .clone()
            .update(cx, |state, cx| state.replace_text_in_range(None, "level\nand ", window, cx));
    });
    assert_eq!(stage.text(), "level and host = a");
    assert_eq!(stage.heard(), [changed("level and host = a")]);
    stage.page.type_text("x");
    assert_eq!(stage.text(), "level and xhost = a");
}

/// An input method shows what it will write before the person takes it. Until then nobody changes it.
#[gpui::test]
fn a_word_that_is_still_composed_is_left_alone(cx: &mut TestAppContext) {
    let stage = Stage::line(cx, "");
    stage.focus();
    let write = |act: fn(&mut EditorState, &mut Window, &mut Context<EditorState>)| {
        stage.code(|code, window, cx| code.inside().clone().update(cx, |state, cx| act(state, window, cx)));
    };
    write(|state, window, cx| state.replace_and_mark_text_in_range(None, "ka\nna", None, window, cx));
    assert_eq!(stage.text(), "ka\nna");
    write(|state, window, cx| state.replace_text_in_range(None, "か\nな", window, cx));
    assert_eq!(stage.text(), "か な");
}

#[gpui::test]
fn enter_sends_once_and_so_does_shift_enter(cx: &mut TestAppContext) {
    let stage = Stage::line(cx, "level = error");
    stage.focus();
    stage.page.press("enter");
    assert_eq!(stage.heard(), [sent("level = error")]);
    stage.page.press("shift-enter");
    assert_eq!(stage.heard(), [sent("level = error")]);
    assert_eq!(stage.text(), "level = error");
}

#[gpui::test]
fn enter_takes_the_suggestion_and_sends_only_afterwards(cx: &mut TestAppContext) {
    let (stage, questions) = Stage::asks(cx, "");
    for keys in ["enter", "shift-enter", "tab"] {
        stage.page.press("secondary-a backspace");
        let asked = questions.count();
        stage.page.type_text("le");
        let last = questions.count() - 1;
        assert!(last > asked, "each letter asks");
        questions.answer(last, Ok(vec![suggestion("level", 0..2), suggestion("length", 0..2)]), &stage);
        assert_eq!(stage.list(), Some(vec!["level".into(), "length".into()]));
        stage.heard();
        stage.page.press(keys);
        assert_eq!(stage.heard(), [changed("level")], "{keys}");
        assert_eq!(stage.list(), None, "{keys}");
    }
    stage.page.press("enter");
    assert_eq!(stage.heard(), [sent("level")]);
}

#[gpui::test]
fn tab_goes_to_the_next_field(cx: &mut TestAppContext) {
    let stage = Stage::line(cx, "level");
    stage.focus();
    let here = |stage: &Stage| {
        let next = stage.shown.read_with(&stage.cx, |shown, _| shown.next.clone());
        let on_next = |_: gpui::AnyView, window: &mut Window, _: &mut gpui::App| next.is_focused(window);
        stage.cx.clone().update_window(stage.page.window(), on_next).unwrap()
    };
    stage.page.press("tab");
    assert!(here(&stage));
    assert_eq!(stage.text(), "level");
    stage.page.press("shift-tab");
    assert!(!here(&stage));
    stage.page.type_text("s");
    assert!(stage.text().contains('s'));
}

/// The cursor is always in sight, also far to the right.
#[gpui::test]
fn a_very_long_line_stays_one_line(cx: &mut TestAppContext) {
    let stage = Stage::line(cx, "");
    stage.focus();
    stage.copy(&"field = 1 and ".repeat(2000));
    stage.page.press("secondary-v").type_text("end");
    let text = stage.page.bounds("query-text").unwrap();
    let all = stage.text();
    assert!(all.ends_with("and end"));
    let end = stage.inside(|state| state.range_to_bounds(&(all.len() - 1..all.len()))).unwrap();
    assert!(text.contains(&end.center()), "{end:?} in {text:?}");
    assert_eq!(stage.cx.read(|cx| Theme::get(cx).text.body.line), text.size.height);
}

// Suggestions.

#[gpui::test]
fn the_program_is_asked_with_the_text_and_the_cursor(cx: &mut TestAppContext) {
    let (stage, questions) = Stage::asks(cx, " = ä");
    stage.page.press("home").type_text("l");
    let by_typing = Asked {
        text: "l = ä".into(),
        at: 1,
        by_key: false,
    };
    assert_eq!((questions.count(), questions.asked(0)), (1, by_typing));
    questions.answer(0, Ok(vec![]), &stage);
    assert_eq!(stage.list(), None);
    assert!(!stage.page.shows(&t("editor-nothing")), "nobody asked for it");
    stage.page.press("end ctrl-space");
    let by_key = Asked {
        text: "l = ä".into(),
        at: 6,
        by_key: true,
    };
    assert_eq!((questions.count(), questions.asked(1)), (2, by_key));
}

/// The first question is answered last, and nobody sees its answer.
#[gpui::test]
fn an_old_answer_is_never_shown_for_a_newer_text(cx: &mut TestAppContext) {
    let (stage, questions) = Stage::asks(cx, "");
    stage.page.type_text("l");
    stage.page.type_text("e");
    questions.answer(0, Ok(vec![suggestion("old", 0..1)]), &stage);
    assert_eq!(stage.list(), None);
    questions.answer(1, Ok(vec![suggestion("level", 0..2)]), &stage);
    assert_eq!(stage.list(), Some(vec!["level".into()]));
    // The cursor went elsewhere, and the text is the same.
    stage.page.type_text("v");
    stage.page.press("home");
    questions.answer(2, Ok(vec![suggestion("level", 0..3)]), &stage);
    assert_eq!(stage.list(), None);
}

/// What stands below the text about it, and that it really stands there.
fn says(stage: &Stage) -> Option<String> {
    let says: Option<String> = stage.code(|code, _, cx| code.says(cx).map(Into::into));
    let shown = if stage.shown.read_with(&stage.cx, |shown, _| shown.one_line) {
        let gap = stage.page.bounds("next").unwrap().top() - stage.page.bounds("query").unwrap().bottom();
        gap > px(30.0)
    } else {
        stage.page.shows("file-note")
    };
    assert_eq!(shown, says.is_some(), "{says:?}");
    assert!(says.iter().all(|words| stage.reads(words)), "{says:?}");
    says
}

#[gpui::test]
fn a_failed_answer_is_told_and_typing_goes_on(cx: &mut TestAppContext) {
    let (stage, questions) = Stage::asks(cx, "");
    stage.page.type_text("l");
    questions.answer(0, Err("The engine doesn't answer. Start it again.".into()), &stage);
    let failed = Some("No suggestions: The engine doesn't answer. Start it again.".to_owned());
    assert_eq!(says(&stage), failed);
    stage.page.type_text("e");
    assert_eq!(stage.text(), "le");
    // It is still so until an answer comes.
    assert_eq!(says(&stage), failed);
    questions.answer(1, Ok(vec![suggestion("level", 0..2)]), &stage);
    assert_eq!(says(&stage), None);
    assert_eq!(stage.list(), Some(vec!["level".into()]));
}

#[gpui::test]
fn an_answer_that_never_comes_holds_nothing_up(cx: &mut TestAppContext) {
    let (stage, questions) = Stage::asks(cx, "");
    stage.page.press("ctrl-space");
    assert_eq!(says(&stage), Some("Looking for suggestions…".into()));
    stage.page.type_text("level = error");
    assert_eq!(says(&stage), None);
    stage.page.press("enter");
    assert_eq!(stage.heard().last(), Some(&sent("level = error")));
    // Nobody waits for the first one any more.
    assert!(!questions.answer(0, Ok(vec![]), &stage));
}

#[gpui::test]
fn who_asks_with_the_keys_is_told_that_there_is_nothing(cx: &mut TestAppContext) {
    let (stage, questions) = Stage::asks(cx, "");
    stage.page.press("ctrl-space");
    questions.answer(0, Ok(vec![]), &stage);
    assert_eq!(says(&stage), Some("No suggestions here".into()));
    stage.page.type_text("l");
    assert_eq!(says(&stage), None);
}

/// Whoever changes the text or the cursor: a list or a question for the one before is gone, and Enter writes nothing of it.
#[gpui::test]
fn nothing_old_is_shown_or_written(cx: &mut TestAppContext) {
    type Act = fn(&Stage);
    let changes: [(&str, Act, &str); 6] = [
        (
            "set",
            |stage| {
                stage.code(|code, window, cx| {
                    code.has("le", cx);
                    assert_eq!(code.set("host = web", window, cx), Came::Shown);
                });
            },
            "host = web",
        ),
        (
            "undo",
            |stage| {
                stage.page.press("secondary-z");
            },
            "",
        ),
        (
            "typing",
            |stage| {
                stage.page.type_text("x");
            },
            "lex",
        ),
        (
            "the cursor",
            |stage| {
                stage.page.press("home");
            },
            "le",
        ),
        (
            "deleting",
            |stage| {
                stage.page.press("backspace");
            },
            "l",
        ),
        (
            "another field",
            |stage| {
                stage.page.press("shift-tab");
            },
            "le",
        ),
    ];
    for list_is_open in [true, false] {
        for (what, act, left) in &changes {
            let (stage, questions) = Stage::asks(cx, "");
            // GPUI tells only the window in front that the keyboard went elsewhere.
            stage.code(|_, window, _| window.activate_window());
            stage.page.type_text("le");
            let last = questions.count() - 1;
            let old = || Ok(vec![suggestion("level", 0..2)]);
            if list_is_open {
                questions.answer(last, old(), &stage);
                assert!(stage.list().is_some());
            }
            act(&stage);
            if !list_is_open {
                questions.answer(last, old(), &stage);
            }
            assert_eq!(stage.list(), None, "{what}, list open: {list_is_open}");
            stage.page.press("enter");
            assert_eq!(stage.text(), *left, "{what}, list open: {list_is_open}");
        }
    }
}

/// The cursor is where it was, and the text is another one.
#[gpui::test]
fn a_question_ends_with_its_text(cx: &mut TestAppContext) {
    let (stage, questions) = Stage::asks(cx, "xlevel");
    stage.page.press("home ctrl-space delete");
    assert_eq!((stage.text(), says(&stage)), ("level".into(), None));
    assert!(!questions.answer(0, Ok(vec![suggestion("old", 0..1)]), &stage));
    assert_eq!(stage.list(), None);
}

/// The name of a suggestion is what the person chooses by.
#[gpui::test]
fn many_words_about_a_suggestion_leave_its_name(cx: &mut TestAppContext) {
    let (stage, questions) = Stage::asks(cx, "");
    stage.page.type_text("l");
    let long = Suggestion {
        about: Some("words about it ".repeat(10).into()),
        ..suggestion("level", 0..1)
    };
    let short = Suggestion {
        about: Some("short".into()),
        ..suggestion("length", 0..1)
    };
    questions.answer(0, Ok(vec![long, short]), &stage);
    let wide = |words: &str| stage.page.bounds(words).unwrap().size.width;
    // Each letter is as wide as the other ones.
    assert!((wide("level") / 5.0 - wide("length") / 6.0).abs() < px(0.1));
    let row = stage.page.bounds("suggestion-level").unwrap();
    let about = stage.page.bounds(&"words about it ".repeat(10)).unwrap();
    assert!(about.right() <= row.right() && about.size.width > px(200.0), "{about:?} in {row:?}");
}

/// Whatever ends the question ends the sentence about it, and so it is with the answer "nothing".
#[gpui::test]
fn what_is_said_of_a_question_goes_with_it(cx: &mut TestAppContext) {
    let (stage, questions) = Stage::asks(cx, "level");
    // GPUI tells only the window in front that the keyboard went elsewhere.
    stage.code(|_, window, _| window.activate_window());
    for answered in [false, true] {
        for leaves in ["home", "tab", "escape"] {
            stage.focus();
            stage.page.press("end ctrl-space");
            let words = if answered {
                questions.answer(questions.count() - 1, Ok(vec![]), &stage);
                t("editor-nothing")
            } else {
                t("editor-looks")
            };
            assert!(stage.reads(&words), "{leaves} {answered}");
            stage.page.press(leaves);
            // GPUI tells of the keyboard when it draws.
            stage.page.shows("query");
            assert!(!stage.reads(&words), "{leaves} {answered}");
            assert_eq!(says(&stage), None, "{leaves} {answered}");
            if !answered {
                let waited = questions.answer(questions.count() - 1, Ok(vec![suggestion("level", 0..5)]), &stage);
                assert!(!waited && stage.list().is_none(), "{leaves}");
            }
        }
    }
}

#[gpui::test]
fn a_suggestion_is_chosen_with_the_arrows_or_the_pointer(cx: &mut TestAppContext) {
    let (stage, questions) = Stage::asks(cx, "");
    let all = || Ok(["level", "length", "left"].map(|label| suggestion(label, 0..2)).to_vec());
    let opens = || {
        stage.page.press("secondary-a backspace").type_text("le");
        questions.answer(questions.count() - 1, all(), &stage);
    };
    let chosen = |keys: &str| {
        opens();
        stage.page.press(keys);
        stage.text()
    };
    assert_eq!(chosen("down enter"), "length");
    assert_eq!(chosen("down down down enter"), "level", "round at the end");
    assert_eq!(chosen("up enter"), "left");
    assert_eq!(chosen("escape enter"), "le", "the list is closed");
    opens();
    stage.page.click("suggestion-length");
    assert_eq!((stage.text(), stage.list()), ("length".into(), None));
    // The keyboard stayed in the text, and undo brings back what was typed.
    stage.page.press("secondary-z");
    assert_eq!(stage.text(), "le");
    // A press elsewhere closes it.
    opens();
    assert!(stage.list().is_some());
    stage.page.click("next");
    assert_eq!(stage.list(), None);
}

/// It stands under the cursor, inside the window.
#[gpui::test]
fn a_cut_list_says_how_many_there_are(cx: &mut TestAppContext) {
    let (stage, questions) = Stage::asks(cx, "");
    stage.page.type_text("l");
    let many = |n: usize| (0..n).map(|i| suggestion(format!("l{i}").leak(), 0..1)).collect::<Vec<_>>();
    questions.answer(0, Ok(many(5_000)), &stage);
    let (shown, all) = stage.code(|code, _, cx| code.offers(cx)).unwrap();
    assert_eq!((shown.len(), all), (200, 5_000));
    assert!(stage.reads("The first 200 of 5,000. Type on to see fewer."));
    let (list, line) = (stage.page.bounds("query-list").unwrap(), stage.page.bounds("query-text").unwrap());
    assert!(
        list.top() > line.bottom() && list.top() < line.bottom() + px(12.0),
        "{list:?} {line:?}"
    );
    // The last row comes into sight.
    stage.page.press("up");
    let last = stage.page.bounds("suggestion-l199").unwrap();
    assert!(list.contains(&last.center()), "{last:?} in {list:?}");
    stage.page.type_text("e");
    questions.answer(1, Ok(many(200)), &stage);
    assert!(stage.list().is_some() && !stage.reads("The first 200 of 200. Type on to see fewer."));
}

/// A range that isn't one of the text would cut a letter in two.
#[gpui::test]
fn a_suggestion_outside_the_text_is_left_out(cx: &mut TestAppContext) {
    let (stage, questions) = Stage::asks(cx, "");
    stage.page.type_text("ä");
    questions.answer(
        0,
        Ok(vec![suggestion("cut", 1..2), suggestion("far", 0..9), suggestion("ähnlich", 0..2)]),
        &stage,
    );
    assert_eq!(stage.list(), Some(vec!["ähnlich".into()]));
}

// Several lines.

#[gpui::test]
fn several_lines_have_numbers_and_enter_makes_a_new_one(cx: &mut TestAppContext) {
    let stage = Stage::lines(cx, "a = 1\nb = 2");
    assert!(stage.inside(|state| state.line_number_width()) > px(0.0));
    stage.focus();
    stage.page.press("secondary-a").type_text("x");
    stage.page.press("enter");
    assert_eq!(stage.heard(), [changed("x"), changed("x\n")]);
    stage.page.press("secondary-enter");
    assert_eq!(stage.heard(), [sent("x\n")]);
}

#[gpui::test]
fn a_mark_says_where_and_what(cx: &mut TestAppContext) {
    let stage = Stage::lines(cx, "a = 1\nb = 2\nc = ");
    let wrong = |at, severity, text: &'static str| Mark {
        at,
        severity,
        text: text.into(),
    };
    let marks = vec![
        wrong(0..1, Severity::Warning, "Nobody reads this key."),
        wrong(12..15, Severity::Error, "The value is missing."),
        wrong(90..95, Severity::Error, "Outside."),
    ];
    assert!(stage.code(|code, _, cx| code.mark("a = 1\nb = 2\nc = ", marks.clone(), cx)));
    assert_eq!(
        stage.code(|code, _, _| code.says_wrong()),
        Some("Line 3: The value is missing. (and 1 more)".into())
    );
    assert!(stage.page.shows("file-wrong"));
    assert_eq!(stage.inside(|state| state.diagnostics().unwrap().len()), 2);
    // The person types: what was wrong in the earlier text is not said of this one.
    stage.focus();
    stage.page.press("secondary-a").type_text("d");
    assert!(!stage.page.shows("file-wrong"));
    assert_eq!(stage.inside(|state| state.diagnostics().unwrap().len()), 0);
    assert!(!stage.code(|code, _, cx| code.mark("a = 1\nb = 2\nc = ", marks, cx)));
    assert!(!stage.page.shows("file-wrong"));
}

/// GPUI Kit reads the words as Markdown. They are plain text there too. A warning stands above an error: each has its own words.
#[gpui::test]
fn the_pointer_shows_the_words_of_a_mark(cx: &mut TestAppContext) {
    let text = "paths = 1\ninterval = 30\nlevel = ";
    let stage = Stage::lines(cx, text);
    let mark = |at, severity, text: &'static str| Mark {
        at,
        severity,
        text: text.into(),
    };
    let marks = vec![
        mark(0..5, Severity::Warning, "See [this](http://a)."),
        mark(24..29, Severity::Error, "It is missing."),
    ];
    stage.code(|code, _, cx| code.mark(text, marks, cx));
    for (at, words) in [(24..29, r"It is missing\."), (0..5, r"See \[this\]\(http\:\/\/a\)\.")] {
        let word = stage.inside(|state| state.range_to_bounds(&at)).unwrap().center();
        let middle = stage.page.bounds("file-text").unwrap().center();
        // Below the text first: the words of one mark can cover the other mark.
        stage.page.point_at("file-text", 0.0, 0.0);
        stage
            .page
            .point_at("file-text", f32::from(word.x - middle.x), f32::from(word.y - middle.y));
        stage.cx.run_until_parked();
        let shown = stage.inside(|state| state.diagnostic_popover().map(|mark| mark.message.clone()));
        assert_eq!(shown.as_deref(), Some(words));
    }
}

#[gpui::test]
fn what_is_wrong_in_one_line_stands_below_it(cx: &mut TestAppContext) {
    let stage = Stage::line(cx, "level =");
    let mark = Mark {
        at: 6..7,
        severity: Severity::Error,
        text: "A value is missing.".into(),
    };
    let warning = Mark {
        severity: Severity::Warning,
        ..mark.clone()
    };
    let below = |stage: &Stage| stage.page.bounds("next").unwrap().top();
    let before = below(&stage);
    stage.code(|code, _, cx| code.mark("level =", vec![warning], cx));
    assert!(!stage.page.shows("query-wrong"), "it can be used");
    assert!(below(&stage) > before && stage.reads("A value is missing."));
    stage.code(|code, _, cx| code.mark("level =", vec![mark], cx));
    assert!(stage.page.shows("query-wrong"));
    assert!(stage.reads("A value is missing."));
    // The reason of the button stands beside it.
    stage.code(|code, _, cx| code.has("level = 1", cx));
    assert_eq!(stage.code(|code, window, cx| code.set("level = 2", window, cx)), Came::Waits);
    assert!(stage.page.shows("query-take") && stage.reads(&t("editor-other")) && stage.reads("A value is missing."));
}

/// Nobody could give suggestions, and that stands there for long. What is wrong in the text is more important.
#[gpui::test]
fn a_warning_is_told_before_missing_suggestions(cx: &mut TestAppContext) {
    let (stage, questions) = Stage::asks(cx, "");
    stage.page.type_text("l");
    questions.answer(0, Err("The engine is gone.".into()), &stage);
    let failed = "No suggestions: The engine is gone.";
    assert!(stage.reads(failed));
    let warning = Mark {
        at: 0..1,
        severity: Severity::Warning,
        text: "Nobody reads this field.".into(),
    };
    stage.code(|code, _, cx| code.mark("l", vec![warning], cx));
    assert!(stage.reads("Nobody reads this field.") && !stage.reads(failed));
}

/// Until the word is finished the marks stay, and the lines move below them.
#[gpui::test]
fn the_line_of_a_mark_stays_while_a_word_is_composed(cx: &mut TestAppContext) {
    let text = "a\nb\nc";
    let stage = Stage::lines(cx, text);
    stage.focus();
    stage.go(false);
    let mark = Mark {
        at: 4..5,
        severity: Severity::Error,
        text: "It is wrong.".into(),
    };
    stage.code(|code, _, cx| code.mark(text, vec![mark], cx));
    stage.code(|code, window, cx| {
        code.inside().clone().update(cx, |state, cx| {
            state.replace_and_mark_text_in_range(None, "かなかな", None, window, cx);
        });
        cx.notify();
    });
    assert_eq!(stage.text(), "かなかなa\nb\nc");
    assert!(stage.reads("Line 3: It is wrong."));
}

/// The one error behind more warnings than are drawn.
#[gpui::test]
fn an_error_is_never_cut_off(cx: &mut TestAppContext) {
    let text = "a\n".repeat(1_500);
    let stage = Stage::lines(cx, text.clone());
    let marks = (0..1_500).map(|line| Mark {
        at: line * 2..line * 2 + 1,
        severity: if line == 1_499 { Severity::Error } else { Severity::Warning },
        text: "It is wrong.".into(),
    });
    let marks = marks.collect();
    assert!(stage.code(|code, _, cx| code.mark(&text, marks, cx)));
    assert!(stage.reads("Line 1500: It is wrong. (and 1,499 more)"));
    assert_eq!(stage.inside(|state| state.diagnostics().unwrap().len()), 1_000);
}

#[gpui::test]
fn a_read_only_text_is_copied_and_not_changed(cx: &mut TestAppContext) {
    let stage = Stage::lines(cx, "a = 1");
    stage.code(|code, _, cx| code.read_only(true, cx));
    stage.focus();
    stage.copy("x");
    stage.page.press("secondary-a secondary-v backspace").type_text("x");
    assert_eq!((stage.text(), stage.heard()), ("a = 1".into(), vec![]));
    stage.page.press("secondary-c");
    assert_eq!(stage.cx.read_from_clipboard().and_then(|c| c.text()), Some("a = 1".into()));
    // The program can still change it.
    assert_eq!(stage.code(|code, window, cx| code.set("a = 2", window, cx)), Came::Shown);
    assert_eq!(stage.text(), "a = 2");
}

/// The last line can be reached, and only what is in sight is laid out.
#[gpui::test]
fn a_text_of_many_lines_is_drawn_only_where_it_is_seen(cx: &mut TestAppContext) {
    let stage = Stage::lines(cx, "key = 1\n".repeat(100_000));
    stage.focus();
    stage.go(true).type_text("end");
    assert!(stage.text().ends_with("\nend"));
    let seen = stage.inside(|state| state.visible_row_range()).unwrap();
    assert!(seen.contains(&100_000) && seen.len() < 100, "{seen:?}");
}

#[gpui::test]
fn an_empty_text_shows_its_example(cx: &mut TestAppContext) {
    let stage = Stage::new(cx, true, |window, cx| {
        Code::line("query", "", window, cx).example("level = error", window, cx)
    });
    assert_eq!(stage.text(), "");
    assert!(stage.page.shows("query"));
    assert_eq!(stage.inside(|state| state.diagnostics().unwrap().len()), 0);
    stage.focus();
    stage.page.press("backspace enter");
    assert_eq!(stage.heard(), [sent("")]);
}

// A text from outside.

#[gpui::test]
fn a_text_from_outside_keeps_the_cursor(cx: &mut TestAppContext) {
    let stage = Stage::lines(cx, "a = 1\nb = 2\n");
    stage.focus();
    stage.go(false).press("down end");
    assert_eq!(
        stage.code(|code, window, cx| code.set("a = 9\nb = 3\nc = 4\n", window, cx)),
        Came::Shown
    );
    assert_eq!(stage.heard(), [], "the program knows its own text");
    stage.page.type_text("0");
    assert_eq!(stage.text(), "a = 9\nb = 30\nc = 4\n");
}

/// The program has what was typed, and another text comes. The person didn't ask for it.
#[gpui::test]
fn undo_brings_back_what_a_text_from_outside_replaced(cx: &mut TestAppContext) {
    for one_line in [true, false] {
        let stage = if one_line { Stage::line(cx, "") } else { Stage::lines(cx, "") };
        stage.focus();
        stage.page.type_text("mine");
        stage.heard();
        stage.code(|code, window, cx| {
            code.has("mine", cx);
            assert_eq!(code.set("theirs", window, cx), Came::Shown);
            let mark = Mark {
                at: 0..6,
                severity: Severity::Error,
                text: "It is wrong.".into(),
            };
            assert!(code.mark("theirs", vec![mark], cx));
        });
        assert_eq!((stage.text(), stage.heard()), ("theirs".into(), vec![]));
        assert!(
            stage.code(|code, _, _| code.says_wrong()).is_some(),
            "the mark is one of the new text"
        );
        stage.page.press("secondary-z");
        assert_eq!((stage.text(), stage.heard()), ("mine".into(), vec![changed("mine")]));
        assert!(stage.code(|code, _, cx| code.is_changed(cx)));
    }
}

/// The program changes its text twice before anybody draws.
#[gpui::test]
fn two_texts_from_outside_at_once_are_both_the_programs(cx: &mut TestAppContext) {
    let stage = Stage::lines(cx, "a");
    stage.code(|code, window, cx| {
        assert_eq!(code.set("b", window, cx), Came::Shown);
        assert_eq!(code.set("c", window, cx), Came::Shown);
        let mark = Mark {
            at: 0..1,
            severity: Severity::Error,
            text: "It is wrong.".into(),
        };
        assert!(code.mark("c", vec![mark], cx));
    });
    assert_eq!(stage.heard(), []);
    assert!(stage.reads("Line 1: It is wrong."));
    // What the person does next is theirs.
    stage.focus();
    stage.page.type_text("d");
    assert_eq!(stage.heard().len(), 1);
}

/// A save takes long. The person types on, and another program writes the file too.
#[gpui::test]
fn the_end_of_a_save_hides_no_text_that_waits(cx: &mut TestAppContext) {
    let stage = Stage::lines(cx, "");
    stage.focus();
    stage.page.type_text("saved on");
    assert_eq!(stage.code(|code, window, cx| code.set("theirs", window, cx)), Came::Waits);
    stage.code(|code, _, cx| code.has("saved", cx));
    assert!(stage.reads(&t("editor-other")));
    assert_eq!(stage.code(|code, _, _| code.other().map(str::to_owned)), Some("theirs".into()));
    stage.code(|code, _, cx| code.has("saved on", cx));
    assert_eq!(says(&stage), None);
}

/// Undo ends with read-only, so the button could take the typed text for good.
#[gpui::test]
fn a_read_only_text_has_no_button_for_the_other_one(cx: &mut TestAppContext) {
    let stage = Stage::lines(cx, "");
    stage.focus();
    stage.page.type_text("mine");
    assert_eq!(stage.code(|code, window, cx| code.set("theirs", window, cx)), Came::Waits);
    assert!(stage.page.shows("file-take"));
    stage.code(|code, _, cx| code.read_only(true, cx));
    assert!(!stage.page.shows("file-take") && stage.reads(&t("editor-other")));
}

#[gpui::test]
fn a_text_from_outside_never_takes_what_the_person_typed(cx: &mut TestAppContext) {
    let stage = Stage::lines(cx, "a = 1");
    stage.focus();
    stage.page.press("secondary-a").type_text("mine");
    assert!(stage.code(|code, _, cx| code.is_changed(cx)));
    assert_eq!(stage.code(|code, window, cx| code.set("theirs", window, cx)), Came::Waits);
    assert_eq!(stage.text(), "mine");
    assert_eq!(
        says(&stage),
        Some("This text was changed elsewhere. What you typed is still here.".into())
    );
    stage.heard();
    // The person takes it, and can go back.
    stage.page.click("file-take");
    assert_eq!((stage.text(), stage.heard()), ("theirs".into(), vec![changed("theirs")]));
    assert!(!stage.code(|code, _, cx| code.is_changed(cx)));
    assert_eq!(says(&stage), None);
    stage.focus();
    stage.page.press("secondary-z");
    assert_eq!(stage.text(), "mine");
}

/// The program saves what the person typed, and they type on meanwhile.
#[gpui::test]
fn what_was_typed_after_saving_is_a_change(cx: &mut TestAppContext) {
    let stage = Stage::lines(cx, "");
    stage.focus();
    stage.page.type_text("saved");
    stage.page.type_text(" more");
    stage.code(|code, _, cx| code.has("saved", cx));
    assert!(stage.code(|code, _, cx| code.is_changed(cx)));
    assert_eq!(says(&stage), None);
    stage.code(|code, _, cx| code.has("saved more", cx));
    assert!(!stage.code(|code, _, cx| code.is_changed(cx)));
}

// Colours.

fn part(at: std::ops::Range<usize>, kind: PartKind) -> Part {
    Part { at, kind }
}

fn painted(stage: &Stage) -> Vec<Part> {
    stage.code(|code, _, cx| code.painted(cx))
}

#[gpui::test]
fn the_colours_move_with_the_text_and_belong_to_one_text(cx: &mut TestAppContext) {
    use PartKind::{Name, Value};
    let stage = Stage::line(cx, "a = 1");
    let parts = [part(0..1, Name), part(4..5, Value), part(4..50, Value)];
    assert!(stage.code(|code, _, cx| code.paint("a = 1", &parts, cx)));
    assert_eq!(painted(&stage), [part(0..1, Name), part(4..5, Value)]);
    stage.focus();
    stage.page.press("home").type_text("b ");
    assert_eq!(painted(&stage), [part(2..3, Name), part(6..7, Value)]);
    assert!(!stage.code(|code, _, cx| code.paint("a = 1", &parts, cx)));
    assert_eq!(painted(&stage), [part(2..3, Name), part(6..7, Value)]);
    // Another look finds the same parts.
    stage.cx.update(|cx| {
        apply(
            Look {
                scheme: Scheme::Light,
                ..Look::new(Accent::GRAPHITE)
            },
            cx,
        )
    });
    stage.cx.run_until_parked();
    assert_eq!(painted(&stage), [part(2..3, Name), part(6..7, Value)]);
}

#[gpui::test]
fn every_part_can_be_read(_: &mut TestAppContext) {
    // WCAG 2: 4.5 to 1 for text.
    let light = |color: gpui::Hsla| {
        let c = gpui::Rgba::from(color);
        let part = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        0.2126 * part(c.r) + 0.7152 * part(c.g) + 0.0722 * part(c.b) + 0.05
    };
    for scheme in [Scheme::Dark, Scheme::Light] {
        let t = Theme::of(Look {
            scheme,
            ..Look::new(Accent::GRAPHITE)
        });
        for (kind, back) in PartKind::ALL
            .iter()
            .flat_map(|k| [(k, t.colors.surface_code), (k, t.colors.surface_1)])
        {
            let (a, b) = (light(kind.color(&t)), light(back));
            let contrast = a.max(b) / a.min(b);
            assert!(contrast >= 4.5, "{kind:?} in {scheme:?}: {contrast}");
        }
    }
}
