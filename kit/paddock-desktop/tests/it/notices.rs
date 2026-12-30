use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Look};
use gpui::{AppContext, Context, IntoElement, Render, TestAppContext, VisualTestContext, Window};
use paddock_desktop::dialogs;
use paddock_desktop::frame::{Frame, window_options};
use paddock_desktop::notices::{self, Action, NewNotice, NoticeAction, NoticeScope, NoticeSeverity, Program, SharedOsSettings};
use paddock_desktop::windows;
use paddock_health::notify::centre::NoticeId;
use paddock_health::notify::os::{
    Click, ClockTime, FakeToaster, LocalTime, OsLevel, OsSettings, QuietHours, Slot, SystemLocalTime, Target,
};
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
    let height = |name| app.main().bounds(name).unwrap().size.height;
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
    let card = app.main().bounds("notice-card-1").unwrap();
    assert!(card.size.height < gpui::px(48.0) && card.right() <= gpui::px(420.0), "{card:?}");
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
        app.main().click(&format!("notice-whole-{n}"));
    }
    let page = app.main();
    assert!(page.shows("notices-more") && !page.shows("Error 2") && page.shows("Error 5"));
    let all = page.bounds("notices").unwrap();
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
    let question = dialogs::Question {
        title: "Go on?".into(),
        message: "It takes a while.".into(),
        choices: vec![dialogs::Choice::new("go", "Go on")],
    };
    let main = app.main().window();
    app.cx.update(|cx| dialogs::ask(main, question, cx)).detach();
    app.cx.run_until_parked();
    let dialog = app.cx.read(|cx| dialogs::blocking(main.window_id(), cx)).unwrap();
    assert!(!Page::new("dialog", dialog, &app.cx).shows("Not copied"));
    Page::new("dialog", dialog, &app.cx).press("escape");
    second.click("notice-dismiss-1");
    assert!(!app.main().shows("Not copied") && !second.shows("Not copied"));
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
    let titles: Vec<&str> = shown.iter().map(|t| t.title.as_str()).collect();
    assert_eq!(titles, ["The report failed", "The index stopped"]);
    assert_eq!(
        shown[0].buttons.iter().map(|b| b.label.as_str()).collect::<Vec<_>>(),
        ["Open report"]
    );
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
        assert!(app.system.click(Click {
            notice: NoticeId(notice),
            target
        }));
        app.cx.run_until_parked();
    };
    click(1, Target::Toast);
    assert!(app.main().shows("It is done"));
    app.post(report("report"));
    app.main().vanish();
    click(2, Target::Button(Slot::Primary));
    assert_eq!((app.opened.borrow().len(), app.page("main").is_none()), (1, true));
    // A button that fails brings the program and says why.
    app.broken.set(true);
    click(2, Target::Button(Slot::Primary));
    assert!(app.main().shows("The report is gone."));
    // A message that is gone, and a button that it doesn't have.
    app.main().vanish();
    click(99, Target::Button(Slot::Primary));
    assert!(app.page("main").is_some() && app.opened.borrow().len() == 1);
    app.main().vanish();
    click(1, Target::Button(Slot::Tertiary));
    assert!(app.page("main").is_some());
}

/// Twelve quiet hours that neither begin nor end within an hour of now.
fn around_now() -> QuietHours {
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
    let titles: Vec<String> = app.system.shown().into_iter().map(|t| t.title).collect();
    assert_eq!(titles, ["2 notifications held during quiet hours"]);
    app.wait(600_000);
    assert_eq!(app.system.shown().len(), 1);
}
