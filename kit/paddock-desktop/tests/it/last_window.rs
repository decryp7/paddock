//! What happens when the last main window closes: the program ends, goes on with its icon, or asks.

use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{AppContext, Context, IntoElement, Render, Task, TestAppContext, Window};
use paddock_desktop::dialogs::{self, Choice, Question};
use paddock_desktop::frame::{Frame, window_options};
use paddock_desktop::tray::{self, Memory, Program, TrayView, item};
use paddock_desktop::windows::{self, By, Ended, LastWork, OnClose, Step};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

struct Content;

impl Render for Content {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Frame::new("Content")
    }
}

fn unsaved() -> Question {
    Question {
        title: "Close the file?".into(),
        message: "It has changes that are not saved.".into(),
        choices: vec![Choice::new("discard", "Discard changes").destroys()],
    }
}

/// A program with a setting for its last window, and a main window.
struct App {
    cx: TestAppContext,
    icon: Rc<Memory>,
    setting: Rc<Cell<OnClose>>,
    remembered: Rc<RefCell<Vec<OnClose>>>,
    /// How often its last work ran. After that nobody can refuse any more.
    ended: Rc<Cell<u32>>,
    /// The last work fails, and the program stays.
    fails: Rc<Cell<bool>>,
}

/// Whether it has an icon, and whether that can be seen.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Icon {
    Seen,
    Refused,
    None,
}

impl App {
    fn new(cx: &TestAppContext, setting: OnClose, icon: Icon) -> Self {
        let app = Self {
            cx: start(cx, Look::new(Accent::GRAPHITE), |_| {}),
            icon: Rc::default(),
            setting: Rc::new(Cell::new(setting)),
            remembered: Rc::default(),
            ended: Rc::default(),
            fails: Rc::default(),
        };
        let (prefer, remembered) = (app.setting.clone(), app.remembered.clone());
        let (ended, fails) = (app.ended.clone(), app.fails.clone());
        let memory = app.icon.clone();
        app.cx.update(|cx| {
            if icon != Icon::None {
                memory.refused.set(icon == Icon::Refused);
                let program = Program {
                    show: Box::new(|_| {}),
                    quit: Box::new(windows::quit),
                    act: Box::new(|_, _| {}),
                    popover: None,
                    seen: Box::new(|_, _| {}),
                };
                let view = TrayView::new("Idle", vec![item("pd.quit", "Quit")], "idle");
                tray::start(&view, vec![], program, cx, memory.give());
            }
            windows::before_end("the work", cx, move |_, _| {
                ended.set(ended.get() + 1);
                LastWork {
                    // clock: data — the limit runs on GPUI's clock, which only the test moves on
                    limit: Duration::from_secs(5),
                    task: Task::ready(match fails.get() {
                        true => Err(anyhow::anyhow!("it runs on")),
                        false => Ok(Ended::Everything),
                    }),
                    must_end: true,
                    if_stays: None,
                    if_ends: None,
                }
            });
            windows::on_last_close(move |_| prefer.get(), move |now, _| remembered.borrow_mut().push(now), cx);
        });
        app.open("main", true);
        app
    }

    fn open(&self, name: &'static str, main: bool) -> Page {
        self.cx.update(|cx| {
            drop(windows::show(name, window_options(), cx, move |window, cx| {
                if main {
                    windows::main(window, cx);
                }
                cx.new(|_| Content)
            }))
        });
        self.window(name).expect("it is open")
    }

    fn window(&self, name: &'static str) -> Option<Page> {
        self.cx.run_until_parked();
        let window = self.cx.read(|cx| windows::get(name, cx))?;
        Some(Page::new(name, window, &self.cx))
    }

    /// As its button does.
    fn close(&self, name: &'static str) {
        let window = self.window(name).expect("it is open").window();
        self.cx.update(|cx| windows::ask_to_close(window, cx));
        self.cx.run_until_parked();
    }

    /// From now on the main window wants to stay.
    fn refuse(&self) {
        let main = self.window("main").unwrap().window();
        let refuse = |window: &mut Window, cx: &mut gpui::App| windows::before_close(window, cx, |_, _| Some(Task::ready(false)));
        self.cx.update(|cx| main.update(cx, |_, window, cx| refuse(window, cx))).unwrap();
    }

    /// From now on the main window has something unsaved. It asks after a while, as one that looks at its files first.
    fn holds_something_unsaved(&self) {
        let main = self.window("main").unwrap().window();
        let ask = move |_: &mut Window, cx: &mut gpui::App| {
            Some(cx.spawn(async move |cx| {
                // clock: data — GPUI's clock, which only the test moves on
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let asked = cx.update(|cx| dialogs::ask(main, unsaved(), cx));
                asked.await.unwrap().is_some()
            }))
        };
        self.cx
            .update(|cx| main.update(cx, |_, window, cx| windows::before_close(window, cx, ask)))
            .unwrap();
    }

    /// Quit in the icon's menu.
    fn quits(&self) {
        self.icon.choose("Quit");
        self.cx.run_until_parked();
        self.cx.executor().advance_clock(Duration::from_secs(1));
        self.cx.run_until_parked();
    }

    fn question(&self) -> Option<Page> {
        let main = self.window("main")?.window().window_id();
        let window = self.cx.read(|cx| dialogs::blocking(main, cx))?;
        Some(Page::new("question", window, &self.cx))
    }

    /// Whether the main window is open, whether it asks, and how often the program has ended.
    fn now(&self) -> (bool, bool, u32) {
        (self.window("main").is_some(), self.question().is_some(), self.ended.get())
    }
}

/// The person has the settings open, for example. Without an icon it is the same.
#[gpui::test]
fn another_window_does_not_hold_the_end(cx: &mut TestAppContext) {
    for icon in [Icon::Seen, Icon::Refused, Icon::None] {
        let app = App::new(cx, OnClose::Quit, icon);
        app.open("settings", false);
        app.close("main");
        assert_eq!(app.ended.get(), 1, "{icon:?}");
    }
}

#[gpui::test]
fn one_of_two_main_windows_just_closes(cx: &mut TestAppContext) {
    for setting in [OnClose::Quit, OnClose::Tray, OnClose::Ask] {
        let app = App::new(cx, setting, Icon::Seen);
        app.open("second", true);
        app.close("second");
        assert!(app.window("second").is_none());
        assert_eq!(app.now(), (true, false, 0), "{setting:?}");
    }
}

/// Neither counts a window that is none of the main ones.
#[gpui::test]
fn another_window_that_closes_means_nothing(cx: &mut TestAppContext) {
    for setting in [OnClose::Quit, OnClose::Ask] {
        let app = App::new(cx, setting, Icon::Seen);
        app.open("settings", false);
        app.close("settings");
        assert!(app.window("settings").is_none());
        assert_eq!(app.now(), (true, false, 0), "{setting:?}");
    }
}

#[gpui::test]
fn the_person_is_asked_and_can_stay_go_to_the_tray_or_quit(cx: &mut TestAppContext) {
    let app = App::new(cx, OnClose::Ask, Icon::Seen);
    app.close("main");
    app.question().expect("it asks").press("escape");
    assert_eq!(app.now(), (true, false, 0));
    app.close("main");
    app.question().expect("it asks again").click("tray");
    assert_eq!(app.now(), (false, false, 0));
    assert_eq!(*app.remembered.borrow(), [OnClose::Tray]);
    app.open("main", true);
    app.close("main");
    let question = app.question().expect("the setting is still to ask");
    question.click("remember");
    question.click("quit");
    app.cx.run_until_parked();
    assert_eq!(
        (app.ended.get(), app.remembered.borrow().len()),
        (1, 1),
        "it isn't to be remembered"
    );
}

/// The question may be out of sight, or its window stands still.
#[gpui::test]
fn closing_again_while_it_asks_ends_the_program(cx: &mut TestAppContext) {
    for stays in [false, true] {
        let app = App::new(cx, OnClose::Ask, Icon::Seen);
        if stays {
            app.refuse();
        }
        app.close("main");
        assert_eq!(app.now(), (true, true, 0));
        app.close("main");
        assert_eq!(app.ended.get(), u32::from(!stays));
        assert!(app.question().is_none(), "no old question stands there");
    }
}

/// Something in the window is unsaved, and the person doesn't want to lose it: then the program stays, and so does the window.
#[gpui::test]
fn a_window_that_wants_to_stay_keeps_the_program(cx: &mut TestAppContext) {
    for (setting, answer) in [(OnClose::Quit, None), (OnClose::Ask, Some("quit")), (OnClose::Ask, Some("tray"))] {
        let app = App::new(cx, setting, Icon::Seen);
        app.refuse();
        app.close("main");
        if let Some(answer) = answer {
            app.question().expect("it asks").click(answer);
        }
        assert_eq!(app.now(), (true, false, 0), "{setting:?}, {answer:?}");
    }
}

/// Until the very last step somebody can refuse the end. So the window isn't closed first.
#[gpui::test]
fn the_window_is_there_until_nobody_can_refuse_any_more(cx: &mut TestAppContext) {
    let app = App::new(cx, OnClose::Quit, Icon::Seen);
    app.fails.set(true);
    app.close("main");
    assert_eq!(app.now(), (true, false, 1));
}

/// The setting is about main windows. Here the program runs in the tray, and the settings were opened from there.
#[gpui::test]
fn another_window_that_closes_over_the_tray_ends_nothing(cx: &mut TestAppContext) {
    let app = App::new(cx, OnClose::Tray, Icon::Seen);
    app.close("main");
    app.open("settings", false);
    app.setting.set(OnClose::Quit);
    app.close("settings");
    assert_eq!(app.now(), (false, false, 0));
}

/// Nothing would lead back to the program.
#[gpui::test]
fn without_an_icon_that_can_be_seen_it_ends(cx: &mut TestAppContext) {
    for setting in [OnClose::Ask, OnClose::Tray] {
        for icon in [Icon::Refused, Icon::None] {
            let app = App::new(cx, setting, icon);
            app.close("main");
            assert!(app.question().is_none(), "{setting:?}, {icon:?}");
            assert_eq!(app.ended.get(), 1, "{setting:?}, {icon:?}");
        }
    }
}

/// Nobody can be asked then. Only "quit" ends a program whose icon is seen.
#[gpui::test]
fn a_main_window_that_the_system_takes_away_counts_too(cx: &mut TestAppContext) {
    for (setting, ends) in [(OnClose::Quit, 1), (OnClose::Ask, 0), (OnClose::Tray, 0)] {
        let app = App::new(cx, setting, Icon::Seen);
        app.open("settings", false);
        app.window("main").unwrap().vanish();
        app.cx.run_until_parked();
        assert_eq!(app.now(), (false, false, ends), "{setting:?}");
    }
}

/// The person works in another program and chooses Quit in the icon's menu. The question comes later than the click, and has to be seen.
#[gpui::test]
fn the_question_after_quit_in_the_menu_stands_in_front(cx: &mut TestAppContext) {
    let app = App::new(cx, OnClose::Quit, Icon::Seen);
    app.holds_something_unsaved();
    let steps = || app.cx.update(windows::steps);
    steps();
    // The main window and then the question over it, each asked for and put in front.
    let both = [
        Step::Asked(By::Menu),
        Step::Asked(By::Menu),
        Step::Ahead(By::Menu),
        Step::Ahead(By::Menu),
    ];
    app.quits();
    let question = app.question().expect("it asks");
    assert_eq!(steps(), both);
    assert_eq!(app.cx.read(|cx| cx.active_window()), Some(question.window()));
    // Whoever went on to another program and chooses Quit once more sees the same question.
    app.quits();
    assert_eq!(steps(), both);
    assert_eq!(app.question().map(|q| q.window()), Some(question.window()));
    question.click("cancel");
    assert_eq!(app.now(), (true, false, 0));
    steps();
    // The end is called off. What the program asks by itself now leaves the person alone.
    let main = app.window("main").unwrap().window();
    app.cx.update(|cx| dialogs::ask(main, unsaved(), cx)).detach();
    assert!(app.question().is_some());
    assert_eq!(steps(), []);
}

/// A window that refuses without a question, as the settings with a value that is wrong: the person sees which one keeps the program.
#[gpui::test]
fn a_window_that_refuses_quit_in_the_menu_stands_in_front(cx: &mut TestAppContext) {
    let app = App::new(cx, OnClose::Quit, Icon::Seen);
    app.refuse();
    let steps = || app.cx.update(windows::steps);
    steps();
    app.quits();
    assert_eq!(app.now(), (true, false, 0));
    assert_eq!(steps(), [Step::Asked(By::Menu), Step::Ahead(By::Menu)]);
}

/// The person works in another program and chooses Quit in the icon's menu. The question comes later than the click, and has to be seen.
#[gpui::test]
fn red_quit_once_more(cx: &mut TestAppContext) {
    let app = App::new(cx, OnClose::Quit, Icon::Seen);
    app.holds_something_unsaved();
    let steps = || app.cx.update(windows::steps);
    steps();
    // The main window and then the question over it, each asked for and put in front.
    let both = [
        Step::Asked(By::Menu),
        Step::Asked(By::Menu),
        Step::Ahead(By::Menu),
        Step::Ahead(By::Menu),
    ];
    app.quits();
    let question = app.question().expect("it asks");
    assert_eq!(steps(), both);
    assert_eq!(app.cx.read(|cx| cx.active_window()), Some(question.window()));
    // Whoever went on to another program and chooses Quit once more sees the same question.
    app.quits();
    assert_eq!(steps(), both);
    assert_eq!(app.question().map(|q| q.window()), Some(question.window()));
    question.click("cancel");
    assert_eq!(app.now(), (true, false, 0));
    steps();
    // The end is called off. What the program asks by itself now leaves the person alone.
    let main = app.window("main").unwrap().window();
    app.cx.update(|cx| dialogs::ask(main, unsaved(), cx)).detach();
    assert!(app.question().is_some());
    assert_eq!(steps(), []);
}

/// The person works in another program and chooses Quit in the icon's menu. The question comes later than the click, and has to be seen.
#[gpui::test]
fn red_the_end_is_called_off(cx: &mut TestAppContext) {
    let app = App::new(cx, OnClose::Quit, Icon::Seen);
    app.holds_something_unsaved();
    let steps = || app.cx.update(windows::steps);
    steps();
    // The main window and then the question over it, each asked for and put in front.
    let both = [
        Step::Asked(By::Menu),
        Step::Asked(By::Menu),
        Step::Ahead(By::Menu),
        Step::Ahead(By::Menu),
    ];
    app.quits();
    let question = app.question().expect("it asks");
    assert_eq!(steps(), both);
    assert_eq!(app.cx.read(|cx| cx.active_window()), Some(question.window()));
    // Whoever went on to another program and chooses Quit once more sees the same question.
    app.quits();
    assert_eq!(steps(), both);
    assert_eq!(app.question().map(|q| q.window()), Some(question.window()));
    question.click("cancel");
    assert_eq!(app.now(), (true, false, 0));
    steps();
    // The end is called off. What the program asks by itself now leaves the person alone.
    let main = app.window("main").unwrap().window();
    app.cx.update(|cx| dialogs::ask(main, unsaved(), cx)).detach();
    assert!(app.question().is_some());
    assert_eq!(steps(), []);
}

/// The person works in another program and chooses Quit in the icon's menu. The question comes later than the click, and has to be seen.
#[gpui::test]
fn red_who_asked_is_forgotten(cx: &mut TestAppContext) {
    let app = App::new(cx, OnClose::Quit, Icon::Seen);
    app.holds_something_unsaved();
    let steps = || app.cx.update(windows::steps);
    steps();
    // The main window and then the question over it, each asked for and put in front.
    let both = [
        Step::Asked(By::Menu),
        Step::Asked(By::Menu),
        Step::Ahead(By::Menu),
        Step::Ahead(By::Menu),
    ];
    app.quits();
    let question = app.question().expect("it asks");
    assert_eq!(steps(), both);
    assert_eq!(app.cx.read(|cx| cx.active_window()), Some(question.window()));
    // Whoever went on to another program and chooses Quit once more sees the same question.
    app.quits();
    assert_eq!(steps(), both);
    assert_eq!(app.question().map(|q| q.window()), Some(question.window()));
    question.click("cancel");
    assert_eq!(app.now(), (true, false, 0));
    steps();
    // The end is called off. What the program asks by itself now leaves the person alone.
    let main = app.window("main").unwrap().window();
    app.cx.update(|cx| dialogs::ask(main, unsaved(), cx)).detach();
    assert!(app.question().is_some());
    assert_eq!(steps(), []);
}
