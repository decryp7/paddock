//! The list of past messages.

use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{
    AppContext, Context, Entity, IntoElement, MouseButton, MouseDownEvent, MouseUpEvent, ParentElement, PlatformInput, Render, Styled,
    TestAppContext, VisualTestContext, Window, div,
};
use jiff::tz::TimeZone;
use paddock_desktop::frame::{Frame, window_options};
use paddock_desktop::notices::{
    self, Action, FakeToaster, List, NewNotice, NoticeAction, NoticeId, NoticeScope, NoticeSeverity, OsSettings, Program, SharedOsSettings,
};
use paddock_desktop::windows;
use paddock_health::FakeClock;
use paddock_health::notify::os::Target;
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// 28 December 2026, 08:00 in UTC.
const START: i64 = 1_798_444_800_000;
const ALWAYS: Duration = Duration::from_secs(60);

/// A window with the list, while the person is there.
struct Main {
    list: Option<Entity<List>>,
    /// How often it was drawn.
    drawn: Rc<Cell<u32>>,
}

impl Render for Main {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.drawn.set(self.drawn.get() + 1);
        Frame::new("Test").child(div().size_full().children(self.list.clone()))
    }
}

struct App {
    cx: TestAppContext,
    main: Entity<Main>,
    page: Page,
    clock: Arc<FakeClock>,
    system: Arc<FakeToaster>,
    settings: SharedOsSettings,
    /// How often the program was asked for the list, and "Save again" was pressed.
    asked: Rc<Cell<u32>>,
    saved: Rc<Cell<u32>>,
}

impl App {
    fn new(cx: &TestAppContext, file: Option<PathBuf>) -> Self {
        let (clock, system) = (Arc::new(FakeClock::at_wall_ms(START)), Arc::new(FakeToaster::default()));
        let settings = SharedOsSettings::default();
        let (asked, saved) = (Rc::<Cell<u32>>::default(), Rc::<Cell<u32>>::default());
        let (ask, save) = (asked.clone(), saved.clone());
        let program = Program {
            show: Box::new(|_| {}),
            actions: vec![Action::new("save", "Save again", move |_, _| {
                save.set(save.get() + 1);
                Ok(())
            })],
            settings: settings.clone(),
            list: Some(Box::new(move |_| ask.set(ask.get() + 1))),
            file,
            clock: clock.clone(),
        };
        let toaster = system.clone();
        let main = Rc::new(Cell::new(None));
        let made = main.clone();
        let cx = start(cx, Look::new(Accent::GRAPHITE), |cx| {
            notices::start(program, toaster, cx);
            drop(windows::show("main", window_options(), cx, move |_, cx| {
                let main = cx.new(|_| Main {
                    list: None,
                    drawn: Rc::default(),
                });
                made.set(Some(main.clone()));
                main
            }));
        });
        cx.run_until_parked();
        let page = Page::new("main", cx.read(|cx| windows::get("main", cx)).unwrap(), &cx);
        page.resize(900.0, 700.0);
        cx.update(|cx| windows::to_front("main", cx));
        cx.run_until_parked();
        Self {
            main: main.take().unwrap(),
            page,
            cx,
            clock,
            system,
            settings,
            asked,
            saved,
        }
    }

    fn come(&self) {
        let list = self.cx.update(|cx| cx.new(|cx| List::new(cx).in_zone(TimeZone::UTC)));
        self.set(Some(list));
    }

    fn set(&self, list: Option<Entity<List>>) {
        self.cx.update(|cx| {
            self.main.update(cx, |main, cx| {
                main.list = list;
                cx.notify();
            });
        });
        self.cx.run_until_parked();
    }

    fn post(&self, new: NewNotice) {
        self.cx.update(|cx| notices::post(new, cx));
        self.cx.run_until_parked();
        self.clock.advance_ms(60_000);
    }

    fn opening(&self, window: &str) -> windows::Opening {
        self.cx.read(|cx| windows::opening(window, cx)).unwrap()
    }

    fn post_in(&self, window: &str, new: NewNotice) {
        self.post_to(self.opening(window), new);
    }

    fn post_to(&self, window: windows::Opening, new: NewNotice) {
        self.cx.update(|cx| notices::post_in(window, new, cx));
        self.cx.run_until_parked();
        self.clock.advance_ms(60_000);
    }

    fn say(&self, cause: &str) {
        self.post(message(cause));
    }

    /// Does it, and tells whether the window was drawn for it.
    fn draws(&self, does: impl FnOnce()) -> bool {
        let drawn = self.cx.read(|cx| self.main.read(cx).drawn.clone());
        let before = drawn.get();
        does();
        drawn.get() > before
    }

    fn unread(&self) -> usize {
        self.cx.read(notices::count_unread)
    }

    /// The numbers of the messages in the list, from the top.
    fn listed(&self) -> Vec<u64> {
        let places = (1..=120).filter_map(|id| Some((self.page.bounds(&format!("list-row-{id}"))?.top(), id)));
        let mut places: Vec<_> = places.collect();
        places.sort_by(|a, b| f32::from(a.0).total_cmp(&f32::from(b.0)));
        places.into_iter().map(|(_, id)| id).collect()
    }

    fn new_ones(&self) -> Vec<u64> {
        (1..=120).filter(|id| self.page.shows(&format!("list-new-{id}"))).collect()
    }
}

fn message(cause: &str) -> NewNotice {
    NewNotice::new(cause, "app", NoticeSeverity::Error, format!("About {cause}"), NoticeScope::App)
}

#[gpui::test(iterations = 20)]
fn the_newest_is_first_and_what_the_person_saw_is_read_when_they_come_again(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    app.come();
    assert!(app.page.shows("list-empty") && !app.page.shows("list-clear"));
    app.say("a");
    app.say("b");
    app.say("a");
    assert_eq!((app.listed(), app.new_ones()), (vec![1, 2], vec![1, 2]));
    assert!(app.page.shows("About a (×2)") && app.page.shows("28 Dec 2026, 08:02"));
    app.set(None);
    app.come();
    assert_eq!((app.listed(), app.new_ones()), (vec![1, 2], vec![]));
    // Nobody sees what comes while the person is elsewhere, also not one that was read before.
    VisualTestContext::from_window(app.page.window(), &app.cx).deactivate_window();
    app.say("b");
    app.say("c");
    app.set(None);
    app.cx.update(|cx| windows::to_front("main", cx));
    app.come();
    assert_eq!((app.listed(), app.new_ones()), (vec![5, 2, 1], vec![2, 5]));
}

#[gpui::test(iterations = 20)]
fn a_message_can_be_acted_on_and_removed_alone_or_with_all(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    app.come();
    app.post(message("save").primary(NoticeAction::new("save")));
    app.say("b");
    app.say("c");
    let mut seen = VisualTestContext::from_window(app.page.window(), &app.cx);
    seen.simulate_accessibility_activation();
    app.page.shows("list");
    let told = seen.update(|w, _| w.debug_a11y_tree_json()).unwrap();
    assert!(told.contains("New. Error: About c. 28 Dec 2026, 08:02"), "{told}");
    app.page.click("list-primary-1");
    assert_eq!((app.saved.get(), app.new_ones()), (1, vec![2, 3]));
    app.page.click("list-remove-2");
    assert_eq!(app.listed(), [3, 1]);
    assert!(!app.page.shows("notice-card-2"), "it leaves the corner too");
    // A quiet one is only here.
    assert!(app.draws(|| app.post(message("quiet").quiet())), "an open list shows it at once");
    assert_eq!(app.listed(), [4, 3, 1]);
    app.page.click("list-clear");
    assert!(app.listed().is_empty() && app.page.shows("list-empty") && !app.page.shows("notices"));
}

#[gpui::test]
fn undo_brings_back_what_remove_all_took(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    app.come();
    for cause in ["a", "b", "c"] {
        app.say(cause);
    }
    assert!(!app.page.shows("list-undo"));
    app.page.click("list-clear");
    assert!(app.listed().is_empty() && app.page.shows("3 messages removed"));
    // One comes meanwhile, one is over, and one comes again.
    app.say("d");
    app.cx.update(|cx| notices::resolve("a", cx));
    app.say("b");
    app.page.click("list-undo");
    assert_eq!(app.listed(), [5, 4, 3], "what is over stays away, and no message is there twice");
    assert!(!app.page.shows("list-undo"));
    // With the keyboard it goes back and forth.
    app.page.press("shift-tab");
    app.page.click("list-clear");
    app.page.press("enter");
    assert_eq!(app.listed(), [5, 4, 3]);
}

#[gpui::test]
fn a_second_click_on_remove_all_does_not_undo_it(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    app.come();
    app.say("a");
    let clear = app.page.bounds("list-clear").unwrap();
    app.page.click("list-clear");
    let undo = app.page.bounds("list-undo").unwrap();
    assert!(!undo.intersects(&clear), "{undo:?} {clear:?}");
    assert!(app.page.shows("1 message removed"));
}

#[gpui::test]
fn the_messages_are_there_after_a_restart_only_with_a_file(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let file = folder.path().join("messages.json");
    for (file, then) in [(Some(file), vec![2, 1]), (None, vec![])] {
        let app = App::new(cx, file.clone());
        app.post(message("a").body("It is\nso."));
        app.say("b");
        // The end of the program writes what is still waiting.
        app.cx.quit();
        app.cx.run_until_parked();
        let app = App::new(cx, file);
        assert_eq!(app.unread(), then.len());
        app.come();
        assert_eq!((app.listed(), app.new_ones().len()), (then.clone(), then.len()));
        // Whoever goes away again has read them.
        app.set(None);
        assert_eq!(app.unread(), 0);
        assert!(!app.page.shows("notices"), "what is past stays in the list");
    }
}

#[gpui::test(iterations = 20)]
fn what_was_held_back_leads_to_the_list(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    VisualTestContext::from_window(app.page.window(), &app.cx).deactivate_window();
    app.settings.set(OsSettings {
        quiet_hours: Some(crate::notices::around_now()),
        ..OsSettings::default()
    });
    for cause in ["a", "b"] {
        app.say(cause);
    }
    app.settings.set(OsSettings::default());
    let ends = || {
        app.cx.executor().advance_clock(ALWAYS);
        app.cx.run_until_parked();
    };
    assert!(app.draws(ends));
    let shown = app.system.shown();
    assert_eq!(shown[0].title, "2 notifications held during quiet hours");
    app.come();
    assert_eq!(app.listed(), [2, 1], "the count itself is no message");
    app.system.click(shown[0].tag.notice(), Target::Toast);
    app.cx.run_until_parked();
    assert_eq!(app.asked.get(), 1);
    assert!(!app.page.shows("2 notifications held during quiet hours"));
}

#[gpui::test]
fn the_keyboard_reaches_a_row_that_is_out_of_sight(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    for n in 0..30 {
        app.post(message(&format!("c{n}")).quiet());
    }
    app.come();
    let list = app.page.bounds("list").unwrap();
    let bottom = || app.page.bounds("list-row-1").unwrap().bottom();
    assert!(bottom() > list.bottom());
    // From the last button backwards.
    app.page.press("shift-tab");
    assert!(app.page.shows("focus-ring"));
    assert!(bottom() <= list.bottom() + gpui::px(1.0), "{:?} {list:?}", bottom());
}

#[gpui::test]
fn after_a_removal_the_keyboard_stands_on_the_next_message_never_on_remove_all(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    app.come();
    for cause in ["a", "b", "c", "d"] {
        app.post(message(cause).quiet());
    }
    // "Remove all" is the first, then the messages.
    app.page.press("tab").press("tab").press("tab").press("enter");
    assert_eq!(app.listed(), [4, 2, 1]);
    app.page.press("enter");
    assert_eq!(app.listed(), [4, 1]);
    // The last one has nothing below it.
    app.page.press("enter").press("enter");
    assert!(app.listed().is_empty());
}

#[gpui::test]
fn what_the_person_sees_when_the_program_ends_is_read(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    let file = Some(folder.path().join("messages.json"));
    let app = App::new(cx, file.clone());
    app.come();
    app.say("a");
    app.cx.quit();
    app.cx.run_until_parked();
    let app = App::new(cx, file);
    app.come();
    assert_eq!((app.listed(), app.new_ones()), (vec![1], vec![]));
}

#[gpui::test]
fn remove_all_leaves_what_came_after_the_list_was_drawn(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    app.come();
    app.say("a");
    let at = app.page.bounds("list-clear").unwrap().center();
    let (down, up) = (
        MouseDownEvent {
            button: MouseButton::Left,
            position: at,
            click_count: 1,
            ..MouseDownEvent::default()
        },
        MouseUpEvent {
            button: MouseButton::Left,
            position: at,
            click_count: 1,
            ..MouseUpEvent::default()
        },
    );
    VisualTestContext::from_window(app.page.window(), &app.cx).update(|window, cx| {
        // All before the next picture.
        notices::post(message("b"), cx);
        window.dispatch_event(PlatformInput::MouseDown(down), cx);
        window.dispatch_event(PlatformInput::MouseUp(up), cx);
    });
    app.cx.run_until_parked();
    assert_eq!(app.listed(), [2]);
}

#[gpui::test]
fn a_time_that_no_calendar_has_is_not_known(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    // About 19,000 years: more than a calendar has, and not more than Windows can count.
    app.clock.advance_ms(600_000_000_000_000);
    app.come();
    app.say("a");
    assert!(app.page.shows("Time not known"));
}

#[gpui::test]
fn a_screen_reader_hears_the_limit_and_that_there_is_nothing(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    app.come();
    let mut seen = VisualTestContext::from_window(app.page.window(), &app.cx);
    seen.simulate_accessibility_activation();
    app.page.shows("list-empty");
    let told = seen.update(|w, _| w.debug_a11y_tree_json()).unwrap();
    assert!(told.contains("No messages"), "{told}");
    assert!(told.contains("Up to 100 messages are kept"), "{told}");
}

#[gpui::test]
fn the_end_writes_the_messages_only_through_the_time_that_it_has(cx: &mut TestAppContext) {
    let folder = paddock_testkit::tempdir();
    for stuck in [false, true] {
        let file = folder.path().join(format!("messages-{stuck}.json"));
        let app = App::new(cx, Some(file.clone()));
        // The clock stands still, so nothing is written before the end. The list writes once more what was seen in it.
        app.cx.update(|cx| notices::post(message("a"), cx));
        app.come();
        assert!(!file.exists());
        if stuck {
            app.cx.update(|cx| windows::pretend_stuck("messages", cx));
        }
        app.cx.quit();
        assert_eq!(file.exists(), !stuck, "nobody writes past the time of the end");
    }
}

#[gpui::test]
fn a_file_that_cannot_be_used_is_kept(cx: &mut TestAppContext) {
    let newer = r#"{"version": 2, "notices": []}"#;
    for text in [newer, "{ half of a file"] {
        let folder = paddock_testkit::tempdir();
        let file = folder.path().join("messages.json");
        std::fs::write(&file, text).unwrap();
        let app = App::new(cx, Some(file.clone()));
        app.say("a");
        app.cx.quit();
        let files = std::fs::read_dir(folder.path()).unwrap();
        let left: Vec<String> = files.map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap()).collect();
        assert!(left.iter().any(|t| t == text), "{left:?}");
        // A newer version's own file is not touched; beside a damaged one the new messages are kept.
        assert_eq!(std::fs::read_to_string(&file).unwrap() == text, text == newer);
    }
}

/// A second window with a list of its own.
fn second(app: &App) -> (Page, Entity<Main>) {
    let made = Rc::new(Cell::new(None));
    let main = made.clone();
    let zone = TimeZone::UTC;
    drop(app.cx.update(|cx| {
        windows::show("second", window_options(), cx, move |_, cx| {
            let list = Some(cx.new(|cx| List::new(cx).in_zone(zone)));
            let view = cx.new(|_| Main {
                list,
                drawn: Rc::default(),
            });
            made.set(Some(view.clone()));
            view
        })
    }));
    app.cx.run_until_parked();
    let page = Page::new("second", app.cx.read(|cx| windows::get("second", cx)).unwrap(), &app.cx);
    page.resize(900.0, 700.0);
    (page, main.take().unwrap())
}

fn rows(page: &Page) -> Vec<u64> {
    (1..=20).filter(|id| page.bounds(&format!("list-row-{id}")).is_some()).collect()
}

fn cards(page: &Page) -> Vec<u64> {
    (1..=20).filter(|id| page.shows(&format!("notice-card-{id}"))).collect()
}

/// What each window says is unread in it, and what the whole program says.
fn counts(app: &App, second: &Page) -> [usize; 3] {
    let in_window = |page: &Page| {
        let mut cx = VisualTestContext::from_window(page.window(), &app.cx);
        cx.update(|window, cx| notices::count_unread_in(window, cx))
    };
    [in_window(&app.page), in_window(second), app.unread()]
}

#[gpui::test(iterations = 10)]
fn each_window_lists_its_own_messages_and_those_of_the_program(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    app.come();
    let (second, _main) = second(&app);
    app.say("all");
    app.post_in("main", message("one"));
    app.post_in("second", message("two"));
    assert_eq!((rows(&app.page), rows(&second)), (vec![1, 2], vec![1, 3]));
    assert_eq!((cards(&app.page), cards(&second)), (vec![1, 2], vec![1, 3]));
    assert_eq!(counts(&app, &second), [2, 2, 3]);
    assert!(second.shows("Up to 300 messages are kept. Those you have read go first."));
    // Closed in its window, it is read there; one for the program is read for all.
    second.click("notice-dismiss-3");
    assert_eq!(counts(&app, &second), [2, 1, 2]);
    second.click("notice-dismiss-1");
    assert_eq!(counts(&app, &second), [1, 0, 1]);
    // What one window removes of its own stays with the other, and each can take its own back.
    second.click("list-clear");
    assert_eq!((rows(&app.page), rows(&second)), (vec![2], vec![]));
    app.page.click("list-clear");
    assert_eq!(rows(&app.page), [0; 0]);
    second.click("list-undo");
    assert_eq!((rows(&app.page), rows(&second)), (vec![1], vec![1, 3]));
    app.page.click("list-undo");
    assert_eq!((rows(&app.page), rows(&second)), (vec![1, 2], vec![1, 3]));
    second.click("list-remove-3");
    assert_eq!((rows(&app.page), rows(&second)), (vec![1, 2], vec![1]));
}

#[gpui::test]
fn what_the_person_saw_in_the_list_of_a_window_is_read(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    let (second, main) = second(&app);
    app.post_in("main", message("one"));
    app.post_in("second", message("two"));
    app.cx.update(|cx| windows::to_front("second", cx));
    app.cx.run_until_parked();
    app.cx.update(|cx| {
        main.update(cx, |main, cx| {
            main.list = None;
            cx.notify();
        })
    });
    app.cx.run_until_parked();
    assert_eq!(counts(&app, &second), [1, 0, 1]);
}

type Goes = fn(&App, &Page);

/// Every way in which a window goes: the program closes it, the person does and its question lets it, or the system takes it.
#[gpui::test]
fn the_messages_of_a_window_go_with_it_and_come_back_from_what_was_saved(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    app.say("all");
    app.come();
    let ways: [(&str, Goes); 3] = [
        ("the program", |app, _| app.cx.update(|cx| windows::close("second", cx))),
        ("the person", |app, page| {
            let window = page.window();
            app.cx
                .update(|cx| {
                    window.update(cx, |_, window, cx| {
                        windows::before_close(window, cx, |_, _| Some(gpui::Task::ready(true)))
                    })
                })
                .unwrap();
            app.cx.update(|cx| windows::ask_to_close(window, cx));
        }),
        ("the system", |_, page| page.vanish()),
    ];
    for (who, goes) in ways {
        let (page, _main) = second(&app);
        let before = app.opening("second");
        app.post_in("second", message("two"));
        let here = app.cx.read(|cx| notices::saved(before, cx)).notices.len();
        assert_eq!((app.unread(), here), (2, 1), "{who}");
        let saved = app.cx.read(|cx| serde_json::to_value(notices::saved(before, cx)).unwrap());
        let (shown, withdrawn) = (app.system.shown(), app.system.withdrawn().len());
        let last = shown.last().unwrap().tag.notice();
        goes(&app, &page);
        app.cx.run_until_parked();
        assert_eq!(app.unread(), 1, "only the one of the program is left: {who}");
        // A click on it would lead nowhere.
        assert_eq!(app.system.withdrawn()[withdrawn..], [last], "{who}");
        // A later window has the name, and nothing of the earlier one.
        let (page, _main) = second(&app);
        assert!(app.opening("second") != before && rows(&page) == [1], "{who}");
        assert_eq!(app.cx.update(|cx| notices::restore(before, Some(&saved), cx)), None);
        app.cx.run_until_parked();
        assert_eq!((rows(&page), app.unread()), (vec![1], 1), "{who}");
        let after = app.opening("second");
        assert_eq!(app.cx.update(|cx| notices::restore(after, Some(&saved), cx)), None);
        app.cx.run_until_parked();
        assert_eq!((rows(&page).len(), rows(&app.page), cards(&page)), (2, vec![1], vec![1]), "{who}");
        app.cx.update(|cx| windows::close("second", cx));
        app.cx.run_until_parked();
    }
}

#[gpui::test]
fn a_message_for_a_window_that_has_gone_is_for_the_program(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    app.come();
    second(&app);
    let before = app.opening("second");
    app.cx.update(|cx| windows::close("second", cx));
    app.cx.run_until_parked();
    let (page, _main) = second(&app);
    app.post_to(before, message("late"));
    assert_eq!((rows(&app.page), rows(&page), cards(&app.page)), (vec![1], vec![1], vec![1]));
    // Whoever posted it knows its window only, and can take it back all the same.
    app.cx.update(|cx| notices::resolve_in(before, "late", cx));
    app.cx.run_until_parked();
    assert_eq!((rows(&app.page).len(), cards(&app.page).len()), (0, 0));
}

#[gpui::test]
fn undo_brings_nothing_of_what_was_open_before(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    let (page, _main) = second(&app);
    app.post_in("second", message("of project A"));
    let (new, here) = (app.system.shown().last().unwrap().tag.notice(), app.opening("second"));
    assert_eq!(app.system.withdrawn(), []);
    app.cx.update(|cx| notices::restore(here, None, cx));
    app.cx.run_until_parked();
    assert_eq!(app.system.withdrawn(), [new], "a click on it would lead nowhere");
    app.clock.advance_ms(3_600_000);
    app.post_in("second", message("of project A"));
    page.click("list-clear");
    assert!(page.shows("list-undo"));
    let here = app.opening("second");
    assert_eq!(app.cx.update(|cx| notices::restore(here, None, cx)), None);
    app.cx.run_until_parked();
    assert!(!page.shows("list-undo") && rows(&page).is_empty());
    // What it removed of the program itself comes back all the same.
    app.say("all");
    app.post_in("second", message("of project B"));
    page.click("list-clear");
    app.cx.update(|cx| notices::restore(here, None, cx));
    app.cx.run_until_parked();
    page.click("list-undo");
    assert_eq!(rows(&page), [3]);
}

#[gpui::test]
fn a_cause_that_is_over_in_one_window_stays_in_the_other(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    let (page, _main) = second(&app);
    app.post_in("main", message("errors on WEB02"));
    app.post_in("second", message("errors on WEB02"));
    app.say("errors on WEB02");
    app.come();
    let over = app.opening("second");
    app.cx.update(|cx| notices::resolve_in(over, "errors on WEB02", cx));
    app.cx.run_until_parked();
    assert_eq!((rows(&app.page), rows(&page)), (vec![1, 3], vec![3]));
    assert_eq!(app.system.withdrawn(), [NoticeId(2)]);
    // Or wherever it stands.
    app.cx.update(|cx| notices::resolve("errors on WEB02", cx));
    app.cx.run_until_parked();
    assert_eq!((rows(&app.page), rows(&page)), (vec![], vec![]));
    app.post_in("second", message("import.1"));
    app.cx.update(|cx| notices::resolve_kind("import", None, cx));
    app.cx.run_until_parked();
    assert_eq!(rows(&page), [0; 0]);
    let why = app.cx.update(|cx| notices::restore(over, Some(&serde_json::json!("x")), cx));
    assert!(why.is_some(), "what can't be read is said");
}

#[gpui::test]
fn the_time_of_a_message_waits_until_somebody_is_in_its_window(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    let (second, _main) = second(&app);
    app.cx.update(|cx| windows::to_front("main", cx));
    app.cx.run_until_parked();
    let done = |cause: &str| NewNotice::new(cause, "app", NoticeSeverity::Success, "Done", NoticeScope::App);
    app.post_in("second", done("a"));
    let wait = || {
        app.cx.executor().advance_clock(ALWAYS);
        app.cx.run_until_parked();
    };
    wait();
    assert_eq!(cards(&second), [1]);
    app.cx.update(|cx| windows::to_front("second", cx));
    app.cx.run_until_parked();
    wait();
    assert_eq!(cards(&second), [0; 0]);
}

fn from(source: &str, cause: &str) -> NewNotice {
    NewNotice::new(cause, source, NoticeSeverity::Error, format!("About {cause}"), NoticeScope::App).body(format!("Why {cause}"))
}

/// The list in groups.
fn come_by_source(app: &App) {
    let list = app.cx.update(|cx| {
        cx.new(|cx| {
            let sources = [("job", "Jobs"), ("update", "Updates")].map(|(source, words)| (source.into(), words.into()));
            List::new(cx).in_zone(TimeZone::UTC).by_source(sources)
        })
    });
    app.set(Some(list));
}

#[gpui::test(iterations = 10)]
fn messages_stand_in_groups_and_the_person_chooses_which(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    for (source, cause) in [("update", "a"), ("ai", "b"), ("job", "c"), ("job", "d")] {
        app.post(from(source, cause));
    }
    app.page.click("notice-dismiss-4");
    come_by_source(&app);
    // In the program's order, and what it didn't name comes last.
    assert_eq!(app.listed(), [4, 3, 1, 2]);
    assert!(app.page.shows("Jobs (2)") && app.page.shows("Updates (1)") && app.page.shows("ai (1)"));
    app.page.click("list-unread");
    assert_eq!(app.listed(), [3, 1, 2]);
    assert!(app.page.shows("Jobs (1)"));
    // Several sources together, each with its number; the one that the program didn't name is there too.
    app.page.click("list-source").click("list-source-job");
    assert_eq!(app.listed(), [3]);
    app.page.click("list-source-ai");
    assert_eq!(app.listed(), [3, 2]);
    assert!(app.page.shows("ai, Jobs"), "the button says what was chosen");
    app.page.click("list-source-ai").press("escape");
    assert_eq!(app.listed(), [3]);
    // "Remove" takes only what stands there, and it comes back.
    assert!(app.page.shows("Remove these"));
    app.page.click("list-clear");
    assert!(app.listed().is_empty() && app.page.shows("No message fits what you chose") && app.page.shows("1 message removed"));
    app.page
        .click("list-undo")
        .click("list-source")
        .click("list-source-all")
        .press("escape")
        .click("list-unread");
    assert_eq!(app.listed(), [4, 3, 1, 2]);
    assert!(app.page.shows("Remove all"));
    // The keyboard goes on to the next one that stands there.
    app.page.click("list-remove-1").press("enter");
    assert_eq!(app.listed(), [4, 3]);
}

#[gpui::test]
fn only_what_the_person_chose_to_see_is_read(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    app.post(from("job", "a"));
    app.post(from("update", "b"));
    come_by_source(&app);
    app.set(None);
    assert_eq!(app.unread(), 0);
    app.post(from("job", "a"));
    app.post(from("update", "b"));
    come_by_source(&app);
    app.page.click("list-source").click("list-source-job").press("escape");
    app.set(None);
    assert_eq!(app.unread(), 1);
}

#[gpui::test]
fn a_narrow_window_has_room_for_the_words_and_the_buttons_over_the_list(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    app.post(from("job", "a"));
    app.post(from("update", "b"));
    come_by_source(&app);
    app.page.resize(420.0, 560.0);
    // Two chosen names make the button as wide as it gets.
    app.page
        .click("list-source")
        .click("list-source-job")
        .click("list-source-update")
        .press("escape");
    let frame = app.page.frame();
    for name in ["list-unread", "list-source", "list-clear"] {
        let at = app.page.bounds(name).unwrap();
        assert!(at.left() >= gpui::px(0.0) && at.right() <= frame.size.width, "{name}: {at:?}");
    }
    let words = app
        .page
        .bounds("Up to 100 messages are kept. Those you have read go first.")
        .unwrap();
    assert!(
        words.size.width >= gpui::px(200.0) && words.size.height <= gpui::px(60.0),
        "{words:?}"
    );
    assert!(words.left() >= gpui::px(0.0) && words.right() <= frame.size.width, "{words:?}");
}

#[gpui::test]
fn in_a_low_window_the_sources_scroll_and_the_way_back_to_all_stays(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    app.post(from("job", "a").quiet());
    app.post(from("update", "b").quiet());
    come_by_source(&app);
    app.page.click("list-source").click("list-source-job");
    app.page.resize(420.0, 120.0);
    let [panel, all, last] = ["panel", "all", "update"].map(|name| app.page.bounds(&format!("list-source-{name}")).unwrap());
    assert!(
        panel.bottom() <= app.page.frame().size.height && all.bottom() <= panel.bottom(),
        "{panel:?} {all:?}"
    );
    assert!(
        last.bottom() > all.top(),
        "there is room for all of them, so nothing scrolls: {last:?} {all:?}"
    );
    app.page.click("list-source-all");
    assert_eq!(app.listed().len(), 2);
}

#[gpui::test]
fn the_text_of_a_message_can_be_copied(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    app.post(from("job", "a"));
    app.page.click("notice-dismiss-1");
    come_by_source(&app);
    app.page.drag("Why a", -800.0, 0.0);
    app.page.press("secondary-c");
    let copied = app.cx.read(|cx| cx.read_from_clipboard()).and_then(|item| item.text());
    assert_eq!(copied.as_deref(), Some("Why a"));
}

#[gpui::test(iterations = 10)]
fn a_message_in_the_corner_and_one_of_the_system_lead_to_the_list(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    let asked = Rc::<std::cell::RefCell<Vec<Option<windows::Opening>>>>::default();
    let ask = asked.clone();
    // The system shows it only while nobody looks.
    VisualTestContext::from_window(app.page.window(), &app.cx).deactivate_window();
    app.post(from("job", "before"));
    app.cx.update(|cx| windows::to_front("main", cx));
    app.cx.run_until_parked();
    assert!(!app.page.shows("notice-lead-1"), "only when the program has such a way");
    app.cx
        .update(|cx| notices::lead_to_list("Show in Notifications", move |window, _| ask.borrow_mut().push(window), cx));
    for cause in ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j", "k", "l", "m", "n"] {
        app.post(from("update", cause).quiet());
    }
    app.post_in("main", from("job", "here"));
    app.page.click("notice-lead-16");
    let main = app.opening("main");
    assert_eq!(*asked.borrow(), [Some(main)]);
    assert!(!app.page.shows("notice-card-16") && app.unread() == 16);
    // What was chosen before hides it no longer, it is in sight and the keyboard is on it.
    come_by_source(&app);
    assert!(app.page.shows("list-marked-16"));
    app.page.click("list-source").click("list-source-update").press("escape");
    assert!(app.system.click(NoticeId(1), Target::Toast));
    app.cx.run_until_parked();
    assert_eq!(*asked.borrow(), [Some(main), None]);
    assert!(app.page.shows("list-marked-1") && !app.page.shows("list-marked-16"));
    let (row, frame) = (app.page.bounds("list-row-1").unwrap(), app.page.frame());
    assert!(row.bottom() <= frame.bottom(), "{row:?} {frame:?}");
    app.page.press("enter");
    assert!(!app.listed().contains(&1), "the keyboard was on its button");
}

#[gpui::test]
fn a_message_of_a_window_leads_to_the_list_of_that_window(cx: &mut TestAppContext) {
    let app = App::new(cx, None);
    app.come();
    let (second, _main) = second(&app);
    app.cx.update(|cx| {
        windows::to_front("main", cx);
        let go = |window: Option<windows::Opening>, cx: &mut gpui::App| {
            let window = window.and_then(|window| windows::of_opening(window, cx)).unwrap();
            window.update(cx, |_, window, _| window.activate_window()).unwrap();
        };
        notices::lead_to_list("Show in Notifications", go, cx);
    });
    app.cx.run_until_parked();
    app.post_in("second", message("two"));
    assert!(app.system.click(NoticeId(1), Target::Toast));
    app.cx.run_until_parked();
    assert!(second.shows("list-marked-1") && !app.page.shows("list-marked-1"));
    assert_eq!(app.cx.read(|cx| cx.active_window()), Some(second.window()));
}
