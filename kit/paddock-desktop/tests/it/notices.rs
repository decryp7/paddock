use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{
    AppContext, Context, IntoElement, Render, SystemNotificationResponse, TestAppContext, VisualTestContext, Window, WindowVisibility,
};
use paddock_desktop::dialogs;
use paddock_desktop::frame::{Frame, window_options};
use paddock_desktop::notices::{
    self, Action, NewNotice, NoticeAction, NoticeScope, NoticeSeverity, Program, SharedOsSettings, SystemClock, Toaster,
};
use paddock_desktop::windows::{self, By, Step};
use paddock_health::notify::centre::NoticeId;
use paddock_health::notify::os::{ClockTime, FakeToaster, LocalTime, OsLevel, OsSettings, QuietHours, Slot, SystemLocalTime, Target};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

struct Main;

impl Render for Main {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Frame::new("Main").status("Ready", "")
    }
}

fn show(name: &'static str, cx: &mut gpui::App) {
    drop(windows::show(name, window_options(), cx, |_, cx| cx.new(|_| Main)));
}

struct App {
    cx: TestAppContext,
    system: Arc<FakeToaster>,
    settings: SharedOsSettings,
    /// What the button "Open report" was asked for, and why it can't.
    opened: Rc<RefCell<Vec<String>>>,
    broken: Rc<Cell<bool>>,
}

fn message(cause: &str, severity: NoticeSeverity, title: &str) -> NewNotice {
    NewNotice::new(cause, "app", severity, title, NoticeScope::App)
}

impl App {
    fn new(cx: &TestAppContext) -> Self {
        let system = Arc::new(FakeToaster::default());
        let settings = SharedOsSettings::new(OsSettings::default());
        let (opened, broken) = (Rc::<RefCell<Vec<String>>>::default(), Rc::<Cell<bool>>::default());
        let (list, fails) = (opened.clone(), broken.clone());
        let open = Action::new("openReport", "Open report", move |action, _| {
            if fails.get() {
                return Err("The report is gone.".into());
            }
            list.borrow_mut().push(action.args["report"].to_string());
            Ok(())
        });
        let program = Program {
            show: Box::new(|cx| show("main", cx)),
            actions: vec![open, Action::new("later", "Remind me later", |_, _| Ok(()))],
            settings: settings.clone(),
            list: None,
            file: None,
            clock: Arc::new(SystemClock),
        };
        let toaster = system.clone();
        let cx = start(cx, Look::new(Accent::GRAPHITE), |cx| {
            notices::start(program, toaster, cx);
            show("main", cx);
        });
        let app = Self {
            cx,
            system,
            settings,
            opened,
            broken,
        };
        app.main().resize(900.0, 700.0);
        app.cx.update(|cx| windows::to_front("main", cx));
        app
    }

    fn page(&self, name: &'static str) -> Option<Page> {
        self.cx.run_until_parked();
        let window = self.cx.read(|cx| windows::get(name, cx))?;
        Some(Page::new(name, window, &self.cx))
    }

    fn main(&self) -> Page {
        self.page("main").expect("the main window is open")
    }

    fn post(&self, new: NewNotice) {
        self.cx.update(|cx| notices::post(new, cx));
    }

    fn say(&self, cause: &str, severity: NoticeSeverity, title: &str) {
        self.post(message(cause, severity, title));
    }

    fn wait(&self, millis: u64) {
        self.cx.run_until_parked();
        self.cx.executor().advance_clock(Duration::from_millis(millis));
        self.cx.run_until_parked();
    }

    /// The person works with another program.
    fn go_away(&self) {
        let window = self.main().window();
        VisualTestContext::from_window(window, &self.cx).deactivate_window();
        self.cx.run_until_parked();
    }
}

fn question() -> dialogs::Question {
    dialogs::Question {
        title: "Go on?".into(),
        message: "It takes a while.".into(),
        choices: vec![dialogs::Choice::new("go", "Go on")],
    }
}

fn report(cause: &str) -> NewNotice {
    let open = NoticeAction::new("openReport").arg("report", 7);
    message(cause, NoticeSeverity::Error, "The report failed").primary(open)
}

#[gpui::test(iterations = 20)]
fn a_message_goes_by_itself_and_an_error_stays(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.say("copy", NoticeSeverity::Success, "Copied");
    app.say("save", NoticeSeverity::Error, "Not saved");
    app.wait(4900);
    assert!(app.main().shows("Copied") && app.main().shows("Not saved"));
    app.wait(200);
    assert!(!app.main().shows("Copied") && app.main().shows("Not saved"));
    app.wait(3_600_000);
    assert!(app.main().shows("Not saved"));
    app.main().click("notice-dismiss-2");
    assert!(!app.main().shows("Not saved") && !app.main().shows("notices"));
}

#[gpui::test(iterations = 20)]
fn a_cause_has_one_message_that_counts_and_goes_when_it_is_over(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.say("disk", NoticeSeverity::Error, "The disk is full");
    app.say("disk", NoticeSeverity::Error, "The disk is full");
    assert!(app.main().shows("The disk is full (×2)") && !app.main().shows("The disk is full"));
    app.cx.update(|cx| notices::resolve("disk", cx));
    assert!(!app.main().shows("notices"));
    // One that is said only once doesn't come back after its time.
    app.post(message("tip", NoticeSeverity::Info, "A tip").once());
    app.wait(5100);
    app.post(message("tip", NoticeSeverity::Info, "A tip").once());
    assert!(!app.main().shows("notices"));
    // The time of a covered message begins when another goes.
    app.say("copy", NoticeSeverity::Success, "Copied");
    for cause in ["a", "b", "c"] {
        app.say(cause, NoticeSeverity::Error, cause);
    }
    app.cx.update(|cx| notices::resolve("b", cx));
    assert!(app.main().shows("Copied"));
    app.wait(5100);
    assert!(!app.main().shows("Copied") && app.main().shows("a"));
}

#[gpui::test(iterations = 20)]
fn a_message_waits_while_the_pointer_or_the_focus_is_on_it(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.say("copy", NoticeSeverity::Info, "Copied");
    app.main().point_at("notice-card-1", 0.0, 0.0);
    app.wait(20_000);
    assert!(app.main().shows("Copied"));
    app.main().point_at("notice-card-1", -400.0, -400.0);
    app.wait(4900);
    assert!(app.main().shows("Copied"), "its time starts over");
    app.main().press("shift-tab");
    app.wait(20_000);
    assert!(app.main().shows("Copied") && app.main().shows("focus-ring"));
    app.main().press("space");
    assert!(!app.main().shows("Copied"));
    // The focus stays in a window that the person has left, and nobody reads there.
    app.cx.update(|cx| show("second", cx));
    app.cx.update(|cx| windows::to_front("main", cx));
    app.say("paste", NoticeSeverity::Info, "Pasted");
    app.main().press("shift-tab");
    app.wait(20_000);
    assert!(app.main().shows("Pasted"));
    app.cx.update(|cx| windows::to_front("second", cx));
    app.wait(5100);
    assert!(!app.main().shows("Pasted"));
}

#[gpui::test(iterations = 20)]
fn a_button_does_what_the_program_says_and_a_failure_stays_with_its_reason(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.broken.set(true);
    let mut new = report("report");
    new.severity = NoticeSeverity::Info;
    app.post(new);
    app.main().click("notice-primary-1");
    app.wait(3_600_000);
    assert!(app.main().shows("The report is gone.") && app.opened.borrow().is_empty());
    app.broken.set(false);
    app.main().click("notice-primary-1");
    assert_eq!(*app.opened.borrow(), ["7"]);
    assert!(!app.main().shows("notices"));
    // Nobody declared what this one does.
    app.post(message("odd", NoticeSeverity::Error, "Odd").primary(NoticeAction::new("unheardOf")));
    assert!(app.main().shows("Odd") && !app.main().shows("notice-primary-2"));
}

#[gpui::test]
fn a_long_text_is_cut_and_can_be_read_in_full(cx: &mut TestAppContext) {
    let app = App::new(cx);
    let long = "The server took the file and then said nothing for a long time. ".repeat(9);
    app.post(message("server", NoticeSeverity::Error, "No answer").body(long));
    app.post(message("short", NoticeSeverity::Error, "Short").body("One line."));
    let height = |name| app.main().whole(name).size.height;
    let cut = height("notice-body-1");
    assert!(cut > height("notice-body-2") * 2.5 && cut < height("notice-body-2") * 3.5);
    assert!(app.main().shows("notice-whole-1") && !app.main().shows("notice-whole-2"));
    app.main().click("notice-whole-1");
    assert!(height("notice-body-1") > cut * 3.0);
    app.main().click("notice-whole-1");
    assert_eq!(height("notice-body-1"), cut);
}

#[gpui::test]
fn a_narrow_window_has_one_line_for_each_message(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.main().resize(420.0, 400.0);
    let later = NoticeAction::new("later");
    app.post(report("report").body("The server gave no reason.").secondary(later));
    let card = app.main().whole("notice-card-1");
    assert!(card.size.height < gpui::px(48.0), "{card:?}");
    // What has no room stands behind "Show all".
    assert!(!app.main().shows("notice-primary-1") && !app.main().shows("notice-body-1"));
    app.main().click("notice-whole-1");
    assert!(app.main().shows("notice-body-1") && app.main().shows("notice-secondary-1"));
    app.post(report("short"));
    assert!(app.main().shows("notice-primary-2") && !app.main().shows("notice-whole-2"));
}

#[gpui::test]
fn the_messages_leave_the_edges_free_and_old_ones_are_counted(cx: &mut TestAppContext) {
    let app = App::new(cx);
    for n in 1..=5 {
        app.post(message(&format!("cause-{n}"), NoticeSeverity::Error, &format!("Error {n}")).body("Why it is so. ".repeat(70)));
        app.main().click(&format!("notice-whole-{n}")).point_at("title-bar", 0.0, 0.0);
    }
    let page = app.main();
    assert!(page.shows("notices-more") && !page.shows("Error 2") && page.shows("Error 5"));
    let all = page.whole("notices");
    // The title bar above; the status bar and the buttons of a page below.
    assert!(
        all.top() >= gpui::px(36.0) && all.bottom() <= gpui::px(700.0 - 24.0 - 56.0),
        "{all:?}"
    );
    assert_eq!(all.size.width, gpui::px(360.0));
}

#[gpui::test(iterations = 20)]
fn every_window_shows_a_message_and_a_dialog_none(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.cx.update(|cx| show("second", cx));
    app.say("copy", NoticeSeverity::Error, "Not copied");
    let second = app.page("second").unwrap();
    assert!(app.main().shows("Not copied") && second.shows("Not copied"));
    let main = app.main().window();
    app.cx.update(|cx| dialogs::ask(main, question(), cx)).detach();
    app.cx.run_until_parked();
    let dialog = app.cx.read(|cx| dialogs::blocking(main.window_id(), cx)).unwrap();
    assert!(!Page::new("dialog", dialog, &app.cx).shows("Not copied"));
    Page::new("dialog", dialog, &app.cx).press("escape");
    second.click("notice-dismiss-1");
    assert!(!app.main().shows("Not copied") && !second.shows("Not copied"));
}

#[gpui::test(iterations = 20)]
fn what_only_counts_raises_the_number_until_somebody_closes_it(cx: &mut TestAppContext) {
    let app = App::new(cx);
    let ended = || message("ended", NoticeSeverity::Warning, "WEB02 ended").counted(1, 100);
    app.post(ended());
    // It doesn't go by itself: then it would be read, and each repeat would show it again.
    app.wait(20_000);
    app.post(ended());
    assert!(app.main().shows("WEB02 ended (×2)"));
    // The system doesn't tell of a repeat to who is away.
    app.go_away();
    app.post(ended());
    assert!(app.main().shows("WEB02 ended (×3)"));
    assert!(app.system.shown().is_empty());
    // Once somebody has closed it, the next one is news again.
    app.main().click("notice-dismiss-1");
    assert!(!app.main().shows("notices"));
    app.go_away();
    app.post(ended());
    assert!(app.main().shows("WEB02 ended (×4)"));
    assert_eq!(app.system.shown().len(), 1);
}

#[gpui::test(iterations = 20)]
fn what_only_counts_raises_the_number_until_somebody_closes_it__silent(cx: &mut TestAppContext) {
    let app = App::new(cx);
    let ended = || message("ended", NoticeSeverity::Warning, "WEB02 ended").counted(1, 100);
    app.post(ended());
    // It doesn't go by itself: then it would be read, and each repeat would show it again.
    app.wait(20_000);
    app.post(ended());
    assert!(app.main().shows("WEB02 ended (×2)"));
    // The system doesn't tell of a repeat to who is away.
    app.go_away();
    app.post(ended());
    assert!(app.main().shows("WEB02 ended (×3)"));
    assert!(app.system.shown().is_empty());
    // Once somebody has closed it, the next one is news again.
    app.main().click("notice-dismiss-1");
    assert!(!app.main().shows("notices"));
    app.go_away();
    app.post(ended());
    assert!(app.main().shows("WEB02 ended (×4)"));
    assert_eq!(app.system.shown().len(), 1);
}

#[gpui::test(iterations = 20)]
fn what_only_counts_raises_the_number_until_somebody_closes_it__stays(cx: &mut TestAppContext) {
    let app = App::new(cx);
    let ended = || message("ended", NoticeSeverity::Warning, "WEB02 ended").counted(1, 100);
    app.post(ended());
    // It doesn't go by itself: then it would be read, and each repeat would show it again.
    app.wait(20_000);
    app.post(ended());
    assert!(app.main().shows("WEB02 ended (×2)"));
    // The system doesn't tell of a repeat to who is away.
    app.go_away();
    app.post(ended());
    assert!(app.main().shows("WEB02 ended (×3)"));
    assert!(app.system.shown().is_empty());
    // Once somebody has closed it, the next one is news again.
    app.main().click("notice-dismiss-1");
    assert!(!app.main().shows("notices"));
    app.go_away();
    app.post(ended());
    assert!(app.main().shows("WEB02 ended (×4)"));
    assert_eq!(app.system.shown().len(), 1);
}

#[gpui::test(iterations = 20)]
fn the_system_shows_a_message_only_to_who_does_not_look(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.post(report("one"));
    assert!(app.system.shown().is_empty());
    app.go_away();
    app.post(report("two"));
    app.post(message("quiet", NoticeSeverity::Error, "Quiet").quiet());
    app.post(message("health:index", NoticeSeverity::Error, "The index stopped"));
    let shown = app.system.shown();
    let titles: Vec<&str> = shown.iter().map(|t| t.title.shown()).collect();
    assert_eq!(titles, ["The report failed", "The index stopped"]);
    assert_eq!(
        shown[0].buttons.iter().map(|b| b.label.as_str()).collect::<Vec<_>>(),
        ["Open report"]
    );
    // A dialog is as good as the window that it stands before.
    let main = app.main().window();
    app.cx.update(|cx| dialogs::ask(main, question(), cx)).detach();
    app.cx.run_until_parked();
    let dialog = app.cx.read(|cx| dialogs::blocking(main.window_id(), cx)).unwrap();
    app.cx.update(|cx| dialog.update(cx, |_, w, _| w.activate_window())).unwrap();
    app.cx.run_until_parked();
    app.post(message("three", NoticeSeverity::Error, "Behind a dialog"));
    assert_eq!(app.system.shown().len(), 2);
    Page::new("dialog", dialog, &app.cx).press("escape");
    // The status bar tells of a service, and a quiet message is only kept.
    assert!(!app.main().shows("Quiet") && !app.main().shows("The index stopped"));
}

#[gpui::test(iterations = 20)]
fn a_click_on_a_notification_shows_its_message_or_does_what_the_button_says(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.go_away();
    app.post(message("done", NoticeSeverity::Error, "It is done"));
    app.main().vanish();
    let click = |notice, target| {
        assert!(app.system.click(NoticeId(notice), target));
        app.cx.run_until_parked();
    };
    app.cx.update(windows::steps);
    click(1, Target::Toast);
    assert!(app.main().shows("It is done"));
    let by = By::Notification;
    assert_eq!(app.cx.update(windows::steps), [Step::Asked(by), Step::Ahead(by)]);
    // Also when its time in the window was over.
    app.go_away();
    app.post(message("copy", NoticeSeverity::Warning, "Copied, with a gap"));
    app.cx.update(|cx| windows::to_front("main", cx));
    assert!(app.main().shows("Copied, with a gap"));
    app.wait(5100);
    assert!(!app.main().shows("Copied, with a gap"));
    click(2, Target::Toast);
    assert!(app.main().shows("Copied, with a gap"));
    app.go_away();
    app.post(report("report"));
    app.main().vanish();
    click(3, Target::Button(Slot::Primary));
    assert_eq!((app.opened.borrow().len(), app.page("main").is_none()), (1, true));
    // A button that fails brings the program and says why.
    app.broken.set(true);
    click(3, Target::Button(Slot::Primary));
    assert!(app.main().shows("The report is gone."));
    // A message that is gone, and a button that it doesn't have.
    app.main().vanish();
    app.cx.update(|cx| notices::resolve("report", cx));
    click(3, Target::Button(Slot::Primary));
    assert!(app.page("main").is_some() && app.opened.borrow().len() == 1);
    app.main().vanish();
    click(1, Target::Button(Slot::Tertiary));
    assert!(app.page("main").is_some());
}

/// The person works in one of the program's windows, and the message is for another one.
#[gpui::test(iterations = 20)]
fn a_message_for_a_window_is_seen_only_there(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.cx.update(|cx| show("second", cx));
    let second = app.page("second").unwrap().window();
    let [main, other] = ["main", "second"].map(|name| app.cx.read(|cx| windows::opening(name, cx)).unwrap());
    let told = |cause: &str, window: Option<&str>| {
        let before = app.system.shown().len();
        let new = message(cause, NoticeSeverity::Error, cause);
        match window {
            Some(name) => app
                .cx
                .update(|cx| notices::post_in(if name == "main" { main } else { other }, new, cx)),
            None => app.post(new),
        }
        app.cx.run_until_parked();
        app.system.shown().len() > before
    };
    app.cx.update(|cx| windows::to_front("main", cx));
    app.cx.run_until_parked();
    assert_eq!(
        [told("a", Some("main")), told("b", Some("second")), told("c", None)],
        [false, true, false]
    );
    // The window comes that the message is for.
    assert!(app.system.click(NoticeId(2), Target::Toast));
    app.cx.run_until_parked();
    assert_eq!(app.cx.read(|cx| cx.active_window()), Some(second));
    assert_eq!([told("d", Some("second")), told("e", Some("main"))], [false, true]);
    // A dialog stands for its window.
    app.cx.update(|cx| dialogs::ask(second, question(), cx)).detach();
    app.cx.run_until_parked();
    let dialog = app.cx.read(|cx| dialogs::blocking(second.window_id(), cx)).unwrap();
    app.cx.update(|cx| dialog.update(cx, |_, w, _| w.activate_window())).unwrap();
    app.cx.run_until_parked();
    assert_eq!([told("f", Some("second")), told("g", Some("main"))], [false, true]);
    Page::new("dialog", dialog, &app.cx).press("escape");
    // It has closed since: the main window comes.
    app.page("second").unwrap().vanish();
    app.go_away();
    assert!(told("h", Some("second")));
    app.main().vanish();
    assert!(app.system.click(NoticeId(8), Target::Toast));
    assert!(app.main().shows("h"));
}

/// Twelve quiet hours that neither begin nor end within an hour of now.
pub(crate) fn around_now() -> QuietHours {
    // clock: data — only which hours are quiet now, twelve hours wide; no wait
    let now = std::time::UNIX_EPOCH.elapsed().unwrap().as_millis() as i64;
    let hours = (0..24).map(|h| QuietHours {
        start: ClockTime::new(h, 0).unwrap(),
        end: ClockTime::new((h + 12) % 24, 0).unwrap(),
    });
    let mut long = hours.filter(|q| {
        [-1, 0, 1]
            .iter()
            .all(|h| q.contains(SystemLocalTime.clock_time(now + h * 3_600_000)))
    });
    long.next().unwrap()
}

#[gpui::test(iterations = 20)]
fn messages_held_in_quiet_hours_are_told_afterwards(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.go_away();
    let hours = |quiet: bool| OsSettings {
        level: OsLevel::All,
        quiet_hours: quiet.then(around_now),
        ..OsSettings::default()
    };
    app.settings.set(hours(true));
    app.post(message("a", NoticeSeverity::Warning, "First"));
    app.post(message("b", NoticeSeverity::Warning, "Second"));
    app.wait(120_000);
    assert!(app.system.shown().is_empty());
    app.settings.set(hours(false));
    app.wait(60_000);
    let titles: Vec<String> = app.system.shown().into_iter().map(|t| t.title.shown().to_owned()).collect();
    assert_eq!(titles, ["2 notifications held during quiet hours"]);
    app.wait(600_000);
    assert_eq!(app.system.shown().len(), 1);
}

#[gpui::test]
fn an_unread_error_outlives_a_hundred_other_messages_and_a_lost_one_is_counted(cx: &mut TestAppContext) {
    let app = App::new(cx);
    // Covered, and unread until the end.
    app.say("old", NoticeSeverity::Info, "Never seen");
    for n in 0..3 {
        app.say(&format!("first:{n}"), NoticeSeverity::Error, "First");
    }
    app.say("seen", NoticeSeverity::Info, "Seen to its end");
    app.wait(5100);
    app.say("closed", NoticeSeverity::Error, "Closed");
    app.main().click("notice-dismiss-6");
    for n in 0..96 {
        app.say(&format!("more:{n}"), NoticeSeverity::Error, "More");
    }
    // What was closed and what was seen went first, though both are newer.
    assert!(app.main().shows("97 more messages"));
    app.say("one", NoticeSeverity::Error, "One more");
    assert!(
        app.main().shows("97 more messages"),
        "the one that was never seen went, before any error"
    );
    app.say("two", NoticeSeverity::Error, "Two more");
    assert!(app.main().shows("97 more messages. 1 older error had no more room"));
    app.say("three", NoticeSeverity::Error, "Three more");
    assert!(app.main().shows("97 more messages. 2 older errors had no more room"));
}

#[gpui::test(iterations = 20)]
fn the_time_of_a_message_runs_only_while_it_can_be_seen(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.main().vanish();
    app.say("space", NoticeSeverity::Warning, "Little room");
    app.wait(60_000);
    app.cx.update(|cx| {
        show("main", cx);
        windows::to_front("main", cx);
    });
    assert!(app.main().shows("Little room"));
    // The person works with another program.
    app.go_away();
    app.wait(60_000);
    assert!(app.main().shows("Little room"));
    app.cx.update(|cx| windows::to_front("main", cx));
    // Minimised: the window is still the one in front.
    let main = VisualTestContext::from_window(app.main().window(), &app.cx);
    main.simulate_visibility_change(WindowVisibility::Hidden);
    app.wait(60_000);
    main.simulate_visibility_change(WindowVisibility::Visible);
    app.wait(4900);
    assert!(app.main().shows("Little room"));
    app.wait(200);
    assert!(!app.main().shows("Little room"));
}

#[gpui::test(iterations = 20)]
fn a_message_of_the_quiet_hours_waits_for_the_person(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.go_away();
    app.settings.set(OsSettings {
        level: OsLevel::All,
        quiet_hours: Some(around_now()),
        ..OsSettings::default()
    });
    app.say("a", NoticeSeverity::Warning, "First");
    app.wait(20_000);
    app.cx.update(|cx| windows::to_front("main", cx));
    app.settings.set(OsSettings::default());
    assert!(app.main().shows("First"));
    app.wait(60_000);
    // It was seen, so nothing has to be told.
    assert!(app.system.shown().is_empty());
}

/// The cross of the next one comes to where the last one was. The second click of a double click counts for it all the same.
#[gpui::test]
fn quick_clicks_on_one_spot_close_one_message_after_the_other(cx: &mut TestAppContext) {
    let app = App::new(cx);
    for cause in ["a", "b", "c"] {
        app.say(cause, NoticeSeverity::Error, cause);
    }
    let main = app.main();
    let crosses = || {
        (1..=3)
            .filter_map(|n| main.bounds(&format!("notice-dismiss-{n}")))
            .collect::<Vec<_>>()
    };
    let at = crosses()
        .into_iter()
        .max_by(|a, b| a.top().partial_cmp(&b.top()).unwrap())
        .unwrap()
        .center();
    assert_eq!(crosses().len(), 3);
    main.click_at(at);
    assert!(crosses().len() == 2 && crosses().iter().any(|cross| cross.contains(&at)));
    main.click_again_at(at).click_again_at(at);
    assert_eq!(crosses().len(), 0);
}

#[gpui::test(iterations = 20)]
fn what_somebody_reads_stays_open_and_in_its_place(cx: &mut TestAppContext) {
    let app = App::new(cx);
    let long = "The server took the file and then said nothing for a long time. ".repeat(9);
    let again = || message("server", NoticeSeverity::Error, "No answer").body(long.clone());
    app.post(again());
    app.main().click("notice-whole-1").point_at("notice-card-1", 0.0, 0.0);
    let place = || app.main().bounds("notice-card-1").unwrap();
    let before = place();
    app.post(again());
    assert_eq!((place().bottom(), place().size.width), (before.bottom(), before.size.width));
    assert!(place().size.height >= before.size.height, "the count may take a line");
    let before = place();
    for cause in ["a", "b", "c", "d"] {
        app.say(cause, NoticeSeverity::Error, cause);
        assert_eq!(place(), before);
    }
    assert!(app.main().shows("2 more messages"));
}

#[gpui::test]
fn in_a_narrow_window_a_title_is_whole_or_can_be_shown(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.main().resize(420.0, 400.0);
    for (n, (title, cut)) in [("Failed", false), ("The report of the quarter failed", true)]
        .into_iter()
        .enumerate()
    {
        let mut new = report(title);
        new.title = title.into();
        app.post(new);
        let shows = |part: &str| app.main().shows(&format!("notice-{part}-{}", n + 1));
        assert_eq!((shows("whole"), shows("primary")), (cut, !cut), "{title}");
    }
    app.main().click("notice-whole-2");
    assert!(app.main().shows("notice-primary-2"));
    // A second button has no room, so there is a way to it.
    app.post(report("two").secondary(NoticeAction::new("later")));
    assert!(app.main().shows("notice-whole-3"));
}

#[gpui::test]
fn who_does_not_see_a_message_hears_what_it_is(cx: &mut TestAppContext) {
    let app = App::new(cx);
    app.say("a", NoticeSeverity::Success, "Copied");
    app.post(message("b", NoticeSeverity::Error, "Not saved").body("The disk is full."));
    let page = app.main();
    page.shows("notices");
    let role = crate::roles(&page, &app.cx);
    assert_eq!(role("Done: Copied"), Some("Status".into()));
    assert_eq!(role("Error: Not saved. The disk is full."), Some("Alert".into()));
}

/// A program whose button "Save again" does `run`.
fn with_save_again(
    cx: &TestAppContext,
    run: impl Fn(&mut gpui::App) + 'static,
    toaster: fn(&mut gpui::App) -> Arc<dyn Toaster>,
) -> TestAppContext {
    let again = Action::new("again", "Save again", move |_, cx| {
        run(cx);
        Ok(())
    });
    let program = Program {
        show: Box::new(|cx| show("main", cx)),
        actions: vec![again],
        settings: SharedOsSettings::default(),
        list: None,
        file: None,
        clock: Arc::new(SystemClock),
    };
    start(cx, Look::new(Accent::GRAPHITE), |cx| {
        let toaster = toaster(cx);
        notices::start(program, toaster, cx);
    })
}

#[gpui::test(iterations = 20)]
fn an_action_that_posts_the_message_again_keeps_it(cx: &mut TestAppContext) {
    let failed = || message("save", NoticeSeverity::Error, "Not saved").primary(NoticeAction::new("again"));
    let native = |cx: &mut gpui::App| -> Arc<dyn Toaster> { Arc::new(notices::Native::new("a.b.c", "Name", cx)) };
    let cx = with_save_again(cx, move |cx| notices::post(failed(), cx), native);
    cx.update(|cx| show("main", cx));
    cx.run_until_parked();
    cx.update(|cx| windows::to_front("main", cx));
    cx.run_until_parked();
    let page = Page::new("main", cx.read(|cx| windows::get("main", cx)).unwrap(), &cx);
    page.shows("notices");
    cx.update(|cx| notices::post(failed(), cx));
    page.click("notice-primary-1");
    assert!(page.shows("Not saved (×2)"));
    // The person looks at this window: it was posted by a click in it.
    assert!(cx.shown_system_notifications().is_empty());
}

#[gpui::test(iterations = 20)]
fn the_system_gets_a_message_with_its_buttons_and_gives_it_back_when_it_is_over(cx: &mut TestAppContext) {
    let done = Rc::<Cell<u32>>::default();
    let count = done.clone();
    let native = |cx: &mut gpui::App| -> Arc<dyn Toaster> { Arc::new(notices::Native::new("a.b.c", "Name", cx)) };
    let cx = with_save_again(cx, move |_| count.set(count.get() + 1), native);
    let post = |cause: &str, title: &str| {
        let new = message(cause, NoticeSeverity::Error, title).primary(NoticeAction::new("again"));
        cx.update(|cx| notices::post(new, cx));
        cx.run_until_parked();
    };
    post("save", "Not saved");
    post("disk", "The disk is full");
    let shown = cx.shown_system_notifications();
    let tags: Vec<&str> = shown.iter().map(|n| n.tag.as_ref()).collect();
    assert_eq!((tags, shown[0].actions[0].label.as_ref()), (vec!["1:save", "2:disk"], "Save again"));
    let press = |tag: &'static str| {
        cx.simulate_system_notification_response(SystemNotificationResponse {
            tag: tag.into(),
            action_id: Some("primary".into()),
        });
        cx.run_until_parked();
    };
    // From an earlier run of the program: its number belongs to another message now.
    press("1:yesterday");
    assert_eq!(done.get(), 0);
    press("1:save");
    assert_eq!(done.get(), 1);
    cx.update(|cx| notices::resolve("disk", cx));
    cx.run_until_parked();
    let left = cx.delivered_system_notifications();
    assert!(left.iter().all(|n| n.tag.as_ref() != "2:disk"));
}

/// The system gives back what it was given, and that holds the window too.
#[gpui::test(iterations = 20)]
fn a_click_on_the_systems_notification_of_a_window_acts_and_leads_there(cx: &mut TestAppContext) {
    let done = Rc::<Cell<u32>>::default();
    let count = done.clone();
    let native = |cx: &mut gpui::App| -> Arc<dyn Toaster> { Arc::new(notices::Native::new("a.b.c", "Name", cx)) };
    let cx = with_save_again(cx, move |_| count.set(count.get() + 1), native);
    cx.update(|cx| {
        show("main", cx);
        show("second", cx);
    });
    cx.run_until_parked();
    cx.update(|cx| windows::to_front("main", cx));
    cx.run_until_parked();
    let second = cx.read(|cx| windows::opening("second", cx)).unwrap();
    for cause in ["save", "disk"] {
        let new = message(cause, NoticeSeverity::Error, cause).primary(NoticeAction::new("again"));
        cx.update(|cx| notices::post_in(second, new, cx));
        cx.run_until_parked();
    }
    let given: Vec<_> = cx.shown_system_notifications().iter().map(|n| n.tag.clone()).collect();
    let press = |tag: usize, button: Option<&'static str>| {
        cx.simulate_system_notification_response(SystemNotificationResponse {
            tag: given[tag].clone(),
            action_id: button.map(Into::into),
        });
        cx.run_until_parked();
    };
    press(0, Some("primary"));
    assert_eq!(done.get(), 1, "the button does its work");
    let front = || cx.read(|cx| (cx.active_window(), windows::get("second", cx)));
    assert_ne!(front().0, front().1, "precondition");
    press(1, None);
    assert!(
        front().0.is_some() && front().0 == front().1,
        "the notification leads to its window"
    );
    cx.update(|cx| notices::resolve_in(second, "disk", cx));
    cx.run_until_parked();
    let left = cx.delivered_system_notifications();
    assert!(left.iter().all(|n| n.tag != given[1]));
}

/// A message that must not be missed needs an open window, and one that comes to the front when the person isn't in it.
#[gpui::test]
fn a_program_knows_whether_its_messages_stand_in_a_window(cx: &mut TestAppContext) {
    let app = App::new(cx);
    let (can, in_front) = (|| app.cx.read(notices::in_a_window), || app.cx.read(notices::in_front));
    assert!(can());
    app.cx.update(|cx| windows::to_front("main", cx));
    app.cx.run_until_parked();
    assert!(in_front());
    // It is minimised, and comes back.
    let main = VisualTestContext::from_window(app.main().window(), &app.cx);
    for (visibility, seen) in [(WindowVisibility::Hidden, false), (WindowVisibility::Visible, true)] {
        main.simulate_visibility_change(visibility);
        app.cx.run_until_parked();
        assert_eq!((can(), in_front()), (true, seen), "{visibility:?}");
    }
    app.go_away();
    assert!(can() && !in_front());
    app.main().vanish();
    app.cx.run_until_parked();
    assert!(!can());
}
