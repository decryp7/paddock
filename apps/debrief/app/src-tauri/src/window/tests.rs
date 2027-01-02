//! Main windows in memory, over an app like the real one.

use super::*;
use crate::app::{Page as _, To};
use crate::desk::{Opening, System};
use crate::startup_timings::{Mark, StartupTimings};
use crate::test_support::test_app_on;
use crate::window_prefs::{OpenFilesIn, SharedPrefs};
use crate::windows::{Windows, MAIN};
use gpui::test_support::Page;
use gpui::theme::{Accent, Contrast, Look as Colours, Scheme};
use gpui::TestAppContext;
use paddock_desktop::app::{self, Mode, Open, OpenRequest, Program};
use paddock_desktop::instance::Asked;
use paddock_desktop::layout;
use paddock_desktop::notices::{self, FakeClock, FakeToaster, SharedOsSettings};
use paddock_desktop::system::{pretended, Seen};
use paddock_desktop::tray::Memory;
use paddock_desktop::windows::{Ended, Follows, LastWork, Out, Worked};
use paddock_env::{AppDirs, AppId, MapVars, Os};
use std::cell::Cell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

/// The program with what `orders` ordered before the window's thread came to it.
fn started(cx: &TestAppContext, orders: impl FnOnce(&Debrief)) -> (Debrief, TestAppContext) {
    let (desk, ordered) = desk::new();
    let app = test_app_on(desk);
    orders(&app);
    let of = app.clone();
    let cx = gpui::test_support::start(cx, Colours::new(Accent::GRAPHITE), move |cx| {
        layout::start_with(None, cx);
        pages::start(cx);
        status::start(&of, cx);
        start_messages(cx);
        drop(desk::start(of, ordered, cx));
    });
    (app, cx)
}

fn start_messages(cx: &mut App) {
    let messages = notices::Program {
        show: Box::new(|_| {}),
        actions: status::actions(cx),
        settings: SharedOsSettings::default(),
        list: None,
        file: None,
        clock: Arc::new(FakeClock::at_wall_ms(0)),
    };
    notices::start(messages, Arc::new(FakeToaster::default()), cx);
}

fn shown(app: &Debrief) {
    app.desk().open(MAIN, Opening::Shown).unwrap();
}

/// The drawn window that is remembered under `place`.
fn drawn(place: &str, cx: &TestAppContext) -> Option<Page> {
    let window = cx.read(|cx| windows::get(place, cx))?;
    Some(Page::new(place, window, cx))
}

fn work(app: &Debrief, label: &str) -> bool {
    app.state::<Windows>().get(label).is_some()
}

#[gpui::test]
fn the_first_window_is_there_with_its_pages_and_each_says_that_it_comes_later(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    assert!(drawn("main", &cx).unwrap().shows("Comes later"));
    assert_eq!(app.desk().look(MAIN).map(|look| look.visible), Some(true));
}

/// Begins a job in this window that says how far it is and ends when the test says how.
fn job_in(label: &str, app: &Debrief) -> (crate::jobs::JobId, std::sync::mpsc::Sender<Result<(), String>>) {
    use crate::jobs::{Controls, Done, JobKind, JobSpec, Jobs, PhaseScale};
    let (end, ends) = std::sync::mpsc::channel::<Result<(), String>>();
    let (said, heard) = std::sync::mpsc::channel();
    let stop = end.clone();
    let controls = Controls::cancel(move || drop(stop.send(Ok(()))));
    let spec = JobSpec::new(JobKind::Export, "Write the report").window(label);
    let work = move |job: &crate::jobs::JobCtx| {
        job.phase("Writing", PhaseScale::Count, 1, 4);
        said.send(()).unwrap();
        let ended = ends.recv().unwrap();
        ended.map(|()| Done::new(()).cancelled_if(job.is_cancelled()))
    };
    let job = app.state::<Jobs>().submit(spec, controls, work).unwrap();
    heard.recv().unwrap();
    // A job that is over at once isn't shown at all.
    app.clock().advance(crate::jobs::queue::VISIBLE_AFTER_MS);
    (job.id, end)
}

#[gpui::test]
fn a_job_stands_in_the_status_bar_of_its_window_and_is_stopped_there(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    window_manager::open_new(&app, Vec::new()).unwrap();
    cx.run_until_parked();
    let (main, other) = (drawn("main", &cx).unwrap(), drawn("main-2", &cx).unwrap());
    let changed = || {
        cx.update(status::jobs_changed);
        cx.run_until_parked();
    };
    let (id, _end) = job_in(MAIN, &app);
    changed();
    assert!(main.shows("Write the report: Writing, 25 %"));
    assert!(other.shows("No jobs"), "it is the other window's work");
    main.click("jobs-status");
    main.click(&format!("job-cancel-{}", id.0));
    paddock_testkit::wait_until("the end of the job", || {
        app.state::<crate::jobs::Jobs>().state_of(id) == Some(crate::jobs::JobState::Cancelled)
    });
    changed();
    assert!(main.shows("No jobs"));
}

#[gpui::test]
fn a_job_stands_in_the_status_bar_of_its_window_and_is_stopped_there__whose(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    window_manager::open_new(&app, Vec::new()).unwrap();
    cx.run_until_parked();
    let (main, other) = (drawn("main", &cx).unwrap(), drawn("main-2", &cx).unwrap());
    let changed = || {
        cx.update(status::jobs_changed);
        cx.run_until_parked();
    };
    let (id, _end) = job_in(MAIN, &app);
    changed();
    assert!(main.shows("Write the report: Writing, 25 %"));
    assert!(other.shows("No jobs"), "it is the other window's work");
    main.click("jobs-status");
    main.click(&format!("job-cancel-{}", id.0));
    paddock_testkit::wait_until("the end of the job", || {
        app.state::<crate::jobs::Jobs>().state_of(id) == Some(crate::jobs::JobState::Cancelled)
    });
    changed();
    assert!(main.shows("No jobs"));
}

#[gpui::test]
fn a_job_that_failed_says_why_and_the_kit_posts_no_second_message(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    let page = drawn("main", &cx).unwrap();
    let (id, end) = job_in(MAIN, &app);
    cx.update(status::jobs_changed);
    end.send(Err("The disk is full.".into())).unwrap();
    paddock_testkit::wait_until("the end of the job", || {
        app.state::<crate::jobs::Jobs>().state_of(id) == Some(crate::jobs::JobState::Failed)
    });
    cx.update(status::jobs_changed);
    cx.run_until_parked();
    assert!(!page.shows("notices"), "Debrief's own list has the message, with \"Retry\"");
    page.click("jobs-status");
    assert!(page.shows("The disk is full. It stopped at: Writing, 1 of 4."));
    assert!(!page.shows(&format!("job-again-{}", id.0)), "it doesn't know what it was asked for");
}

#[gpui::test]
fn a_job_that_failed_says_why_and_the_kit_posts_no_second_message__debriefposts(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    let page = drawn("main", &cx).unwrap();
    let (id, end) = job_in(MAIN, &app);
    cx.update(status::jobs_changed);
    end.send(Err("The disk is full.".into())).unwrap();
    paddock_testkit::wait_until("the end of the job", || {
        app.state::<crate::jobs::Jobs>().state_of(id) == Some(crate::jobs::JobState::Failed)
    });
    cx.update(status::jobs_changed);
    cx.run_until_parked();
    assert!(!page.shows("notices"), "Debrief's own list has the message, with \"Retry\"");
    page.click("jobs-status");
    assert!(page.shows("The disk is full. It stopped at: Writing, 1 of 4."));
    assert!(!page.shows(&format!("job-again-{}", id.0)), "it doesn't know what it was asked for");
}

#[gpui::test]
fn a_service_that_fails_stands_in_the_status_bar_until_it_works_again(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    let page = drawn("main", &cx).unwrap();
    let services = app.state::<Arc<crate::health::hub::Health>>();
    let changed = || {
        cx.update(status::services_changed);
        cx.run_until_parked();
    };
    assert!(!page.shows("health-status"));
    services.browser_missing("no browser was found");
    changed();
    assert!(page.shows("health-status"));
    page.click("health-status");
    assert!(page.shows("The research browser is not available."));
    services.browser_available();
    changed();
    assert!(!page.shows("health-status"));
}

#[gpui::test]
fn a_service_that_fails_stands_in_the_status_bar_until_it_works_again__services(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    let page = drawn("main", &cx).unwrap();
    let services = app.state::<Arc<crate::health::hub::Health>>();
    let changed = || {
        cx.update(status::services_changed);
        cx.run_until_parked();
    };
    assert!(!page.shows("health-status"));
    services.browser_missing("no browser was found");
    changed();
    assert!(page.shows("health-status"));
    page.click("health-status");
    assert!(page.shows("The research browser is not available."));
    services.browser_available();
    changed();
    assert!(!page.shows("health-status"));
}

#[gpui::test]
fn a_start_in_the_tray_draws_nothing_until_the_window_is_asked_for(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, |app| app.desk().open(MAIN, Opening::Hidden).unwrap());
    assert!(drawn("main", &cx).is_none());
    app.desk().reveal(MAIN).unwrap();
    cx.run_until_parked();
    assert!(drawn("main", &cx).is_some());
    assert!(app.desk().look(MAIN).unwrap().visible);
}

#[gpui::test]
fn a_hidden_window_goes_from_the_screen_and_its_work_comes_back_with_it(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    window_manager::open_new(&app, Vec::new()).unwrap();
    cx.run_until_parked();
    let before = app.state::<Windows>().get("w-2").unwrap();
    app.desk().hide("w-2").unwrap();
    cx.run_until_parked();
    assert!(drawn("main-2", &cx).is_none());
    assert_eq!(app.desk().look("w-2"), Some(Look::default()));
    app.desk().reveal("w-2").unwrap();
    cx.run_until_parked();
    assert!(drawn("main-2", &cx).is_some());
    assert!(Arc::ptr_eq(&before, &app.state::<Windows>().get("w-2").unwrap()));
}

#[gpui::test]
fn the_work_of_a_closed_window_goes_and_that_of_the_last_one_stays(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    window_manager::open_new(&app, Vec::new()).unwrap();
    cx.run_until_parked();
    drawn("main-2", &cx).unwrap().vanish();
    assert_eq!(app.desk().windows(), [MAIN]);
    assert!(!work(&app, "w-2"));
    drawn("main", &cx).unwrap().vanish();
    assert_eq!(app.desk().look(MAIN), Some(Look::default()), "hidden, not gone");
    assert!(work(&app, MAIN));
}

/// Two windows that close together must not each count the other as still there.
#[gpui::test]
fn of_two_windows_that_close_in_one_step_one_keeps_its_work(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    window_manager::open_new(&app, Vec::new()).unwrap();
    cx.run_until_parked();
    cx.update(|cx| ["main", "main-2"].map(|place| windows::close(place, cx)));
    cx.run_until_parked();
    assert_eq!(
        [MAIN, "w-2"].map(|label| work(&app, label)).iter().filter(|stays| **stays).count(),
        1
    );
}

#[gpui::test]
fn a_window_takes_the_lowest_free_place_and_never_an_old_name(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    let open = || {
        let label = window_manager::open_new(&app, Vec::new()).unwrap();
        cx.run_until_parked();
        label
    };
    assert_eq!([open(), open()], ["w-2", "w-3"]);
    drawn("main-2", &cx).unwrap().vanish();
    assert_eq!(open(), "w-4");
    assert!(drawn("main-2", &cx).is_some() && drawn("main-3", &cx).is_some() && drawn("main-4", &cx).is_none());
}

#[gpui::test]
fn a_new_title_stands_in_its_window_and_is_still_there_after_hiding(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    app.state::<Windows>().get(MAIN).unwrap().set_title("Incident 12");
    app.desk().set_title(MAIN, "Incident 12").unwrap();
    cx.run_until_parked();
    let title = || cx.read(|cx| desk::main(MAIN, cx).unwrap().read(cx).title.clone());
    assert_eq!(title(), "Incident 12");
    app.desk().hide(MAIN).unwrap();
    cx.run_until_parked();
    app.desk().reveal(MAIN).unwrap();
    cx.run_until_parked();
    assert_eq!(title(), "Incident 12");
}

/// Runs a line of a menu and waits for what it does.
fn choose(id: &str, label: &str, cx: &TestAppContext) {
    cx.update(|cx| menus::run(id, label, cx));
    cx.run_until_parked();
}

fn is_open(page: &str, label: &str, cx: &TestAppContext) -> bool {
    cx.read(|cx| desk::main(label, cx).unwrap().read(cx).open_pages(cx).contains(page))
}

/// Nothing that a person knows from the old menus may be missing, and no keys may mean two things.
#[gpui::test]
fn the_kit_takes_the_menus_of_each_system_and_every_command_is_in_them(cx: &mut TestAppContext) {
    let (_app, cx) = started(cx, shown);
    for mac in [false, true] {
        let (menus, there) = cx.read(|cx| menus::all(mac, cx));
        cx.update(|cx| paddock_desktop::menus::set("Debrief", menus, cx)).unwrap();
        let missing: Vec<&str> = debrief_view::commands::all()
            .map(|c| c.id)
            .filter(|id| !there.contains(*id))
            .collect();
        // The kit has the palette's own line.
        assert_eq!(missing, ["palette.open"], "on macOS: {mac}");
    }
}

#[gpui::test]
fn a_page_opens_from_view_and_from_the_command_that_shows_it_in_the_window_in_front(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    window_manager::open_new(&app, Vec::new()).unwrap();
    cx.run_until_parked();
    app.desk().reveal(MAIN).unwrap();
    cx.run_until_parked();
    for (id, page) in [("view:markers", "markers"), ("jobs.show", "jobs")] {
        assert!(!is_open(page, MAIN, &cx));
        choose(id, page, &cx);
        assert!(is_open(page, MAIN, &cx) && !is_open(page, "w-2", &cx), "{id}");
    }
    choose("view.resetLayout", "Reset layout", &cx);
    assert!(!is_open("markers", MAIN, &cx));
}

/// macOS keeps the menus when no window is drawn.
#[gpui::test]
fn a_page_that_is_chosen_while_the_window_is_hidden_brings_the_window_back(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    app.desk().hide(MAIN).unwrap();
    cx.run_until_parked();
    choose("view:markers", "Markers", &cx);
    assert!(drawn("main", &cx).is_some());
    assert!(is_open("markers", MAIN, &cx));
}

#[gpui::test]
fn the_window_menu_leads_to_each_window_and_opens_another(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    choose("window.new", "New window", &cx);
    let front = || cx.read(|cx| desk::front(cx).to_string());
    assert_eq!(app.desk().windows().len(), 2);
    choose("win:main", "Debrief", &cx);
    assert_eq!(front(), MAIN);
    choose("window.next", "Switch to next window", &cx);
    assert_eq!(front(), "w-2");
}

#[gpui::test]
fn a_command_that_is_not_built_says_so_by_its_name(cx: &mut TestAppContext) {
    let (_app, cx) = started(cx, shown);
    choose("video.open", "Open video…", &cx);
    assert!(drawn("main", &cx).unwrap().shows("“Open video” isn't there yet."));
}

/// The icon's menu of a program whose services wished for one, and the way for their messages.
fn with_icon(cx: &TestAppContext) -> (Rc<Memory>, bus::Bus) {
    let (wishes, wished) = system::new();
    let (bus, heard) = bus::new();
    let icon = Rc::new(Memory::default());
    let make: tray::Make = Box::new(icon.give());
    cx.update(|cx| {
        system::start(wished, make, cx);
        bus::start(heard, cx);
    });
    assert!(!wishes.has_tray());
    wishes.make_tray();
    assert!(wishes.has_tray(), "the start asks at once");
    cx.run_until_parked();
    (icon, bus)
}

fn title(label: &str, text: &str, app: &Debrief) {
    app.state::<Windows>().get(label).unwrap().set_title(text);
}

/// "window:w-2" means a window of Debrief's. The kit knows that one by the name of its place.
#[gpui::test]
fn the_icons_menu_leads_to_the_window_that_it_names(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    let (icon, bus) = with_icon(&cx);
    window_manager::open_new(&app, Vec::new()).unwrap();
    cx.run_until_parked();
    title(MAIN, "First", &app);
    title("w-2", "Second", &app);
    bus.hears(To::Everyone, window_manager::WINDOWS_EVENT, serde_json::Value::Null);
    cx.run_until_parked();
    let front = || cx.read(|cx| desk::front(cx).to_string());
    for (text, label) in [("Show \u{201c}First\u{201d}", MAIN), ("Show \u{201c}Second\u{201d}", "w-2")] {
        icon.choose(text);
        cx.run_until_parked();
        assert_eq!(front(), label);
    }
    icon.choose("New window");
    cx.run_until_parked();
    assert_eq!(app.desk().windows().len(), 3);
}

#[gpui::test]
fn files_of_a_later_start_wait_in_the_empty_window_and_come_once(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    let file = crate::test_support::samples().join("csv");
    let asked = || Open {
        what: OpenRequest {
            paths: vec![file.clone()],
            links: Vec::new(),
        },
        ..Open::default()
    };
    cx.update(|cx| program::open(asked(), cx));
    cx.run_until_parked();
    let state = app.state::<Windows>().get(MAIN).unwrap();
    assert_eq!(state.take_pending(), crate::instance::existing(std::slice::from_ref(&file)));
    assert!(state.take_pending().is_empty());
    assert_eq!(app.desk().windows(), [MAIN]);
    let other = Open {
        new_window: true,
        ..asked()
    };
    cx.update(|cx| program::open(other, cx));
    cx.run_until_parked();
    assert_eq!(app.desk().windows().len(), 2);
}

/// What the start with these arguments comes to. The folders are below `home`.
fn begun(args: &[&str], home: &Path) -> Program {
    let id = AppId::new(program::SPEC.id, program::SPEC.name).unwrap();
    let vars = MapVars::new().with("DEBRIEF_HOME", home);
    let asked = Asked {
        args: args.iter().map(ToString::to_string).collect(),
        folder: None,
    };
    let dirs = AppDirs::resolve(&id, Os::current(), &vars, None, true).unwrap();
    Program::begin(&program::SPEC, dirs, &asked, std::time::Duration::ZERO, || None)
        .unwrap()
        .expect("nobody else has the place")
}

const SEEN: Seen = Seen {
    scheme: Scheme::Dark,
    contrast: Contrast::Standard,
};

/// Debrief as the kit runs it, with everything but the system real.
fn run(cx: &TestAppContext, program: Program, icon: &Rc<Memory>) -> TestAppContext {
    crate::activity::install_test_logger();
    // The first window lies in memory, and its services have threads of their own.
    cx.executor().allow_parking();
    let make: tray::Make = Box::new(icon.give());
    let cx = gpui::test_support::start(cx, Colours::new(Accent::BLUE), move |cx| {
        let system = pretended(SEEN, cx);
        let start = |cx: &mut App| program::start(Arc::new(FakeToaster::default()), make, cx);
        cx.spawn(async move |cx| drop(app::go_on(Ok(program), program::SPEC, system, start, program::open, cx).await))
            .detach();
    });
    cx.run_until_parked();
    cx
}

/// The window has drawn its first picture. In memory no system asks for the next frame, so nothing tells the window by itself.
fn first_picture(place: &str, cx: &TestAppContext) {
    let window = drawn(place, cx).unwrap().window();
    let told = cx.update(|cx| window.update(cx, |_, window, cx| window.simulate_next_frame(cx)));
    assert!(told.unwrap() > 0, "the window {place} says when it has drawn its first picture");
}

/// Ends it as a person does, and waits until its work has ended.
fn quit(cx: &TestAppContext, marker: &Path) {
    cx.update(windows::quit);
    paddock_testkit::wait_until("the last work", || {
        cx.run_until_parked();
        !marker.try_exists().unwrap()
    });
}

/// `--export-diagnostics` reads the folders without a start.
#[test]
fn the_report_from_the_command_line_reads_the_folders_that_debrief_uses() {
    let home = crate::test_support::TempDir::new("program-folders");
    let program = begun(&[], &home.0);
    let (used, read) = (
        program::context(&program, false),
        crate::activity::report::cli::folders(&program.dirs),
    );
    assert_eq!([used.data, used.config, used.log], [read.data, read.config, read.log].map(Some));
}

/// The whole start, with everything but the system real.
#[gpui::test]
fn debrief_starts_with_its_window_and_its_icon_and_an_end_writes_that_it_ended_well(cx: &mut TestAppContext) {
    paddock_testkit::only_on_ci!("starts the app, which cleans up its folders");
    crate::activity::install_test_logger();
    let home = crate::test_support::TempDir::new("program");
    let program = begun(&[], &home.0);
    let marker = program.dirs.data().join(crate::lifecycle::MARKER);
    let icon = Rc::new(Memory::default());
    let cx = run(cx, program, &icon);
    assert!(marker.try_exists().unwrap());
    // Without it the icon would wait for the fallback.
    first_picture("main", &cx);
    paddock_testkit::wait_until("the icon after the first picture", || {
        cx.run_until_parked();
        icon.view.borrow().is_some()
    });
    let report = cx.read(|cx| desk::app(cx).state::<StartupTimings>().report());
    let reached: Vec<_> = report.marks.iter().map(|at| at.mark).collect();
    let begun = [Mark::ProcessStart, Mark::SetupDone, Mark::WindowCreated, Mark::FirstPaint];
    assert_eq!(reached, begun, "the other points wait for the events");
    let changed = cx.update(|cx| {
        let values = serde_json::json!({ "openFilesIn": "currentWindow" });
        paddock_desktop::settings::change(crate::window_prefs::WINDOW_SECTION, values, cx)
    });
    drop(changed);
    paddock_testkit::wait_until("what was set in the kit's window reaches Debrief", || {
        cx.run_until_parked();
        cx.read(|cx| desk::app(cx).state::<SharedPrefs>().get().open_files_in) == OpenFilesIn::CurrentWindow
    });
    quit(&cx, &marker);
}

#[gpui::test]
fn after_a_fault_the_answer_safe_mode_starts_debrief_without_plugins(cx: &mut TestAppContext) {
    paddock_testkit::only_on_ci!("starts the app, which cleans up its folders");
    for (answer, mode) in [("usual", Mode::Normal), ("safe", Mode::Safe)] {
        let home = crate::test_support::TempDir::new("program-fault");
        let record = serde_json::json!({
            "version": 1, "process": "app", "pid": 1, "time": "2027-01-02T10:00:00Z", "thread": "main", "message": "no", "location": "a.rs:1",
        });
        let broken = begun(&[], &home.0);
        std::fs::write(broken.dirs.data().join("crash-app.json"), record.to_string()).unwrap();
        drop(broken);
        let cx = run(&cx.new_app(), begun(&[], &home.0), &Rc::default());
        assert!(drawn("main", &cx).is_none(), "nothing else opens before the answer");
        drawn("after-crash", &cx).unwrap().click(answer);
        paddock_testkit::wait_until("the window after the answer", || {
            cx.run_until_parked();
            drawn("main", &cx).is_some()
        });
        assert_eq!(cx.read(|cx| Program::get(cx).unwrap().mode()), mode);
        let (safe, plugins) = cx.read(|cx| {
            let state = desk::app(cx).state::<crate::AppState>();
            // Where the plugins' program was not built, looking for it has left a problem.
            (
                state.safe_mode,
                state.plugins.problem().is_some() || !state.plugins.plugins().is_empty(),
            )
        });
        assert_eq!((safe, plugins), (mode == Mode::Safe, mode == Mode::Normal));
        cx.update(windows::quit);
        cx.run_until_parked();
    }
}

#[gpui::test]
fn a_start_at_login_shows_the_icon_and_no_window(cx: &mut TestAppContext) {
    paddock_testkit::only_on_ci!("starts the app, which cleans up its folders");
    let home = crate::test_support::TempDir::new("program-login");
    let program = begun(&["--hidden"], &home.0);
    let marker = program.dirs.data().join(crate::lifecycle::MARKER);
    let icon = Rc::new(Memory::default());
    let cx = run(cx, program, &icon);
    assert!(drawn("main", &cx).is_none());
    assert!(icon.view.borrow().is_some());
    quit(&cx, &marker);
}

/// The end of a test: what the windows still say when they go is heard while the app is there.
fn quits(cx: &TestAppContext) {
    cx.quit();
    cx.run_until_parked();
}

/// Debrief with two windows whose work is saved, and a message that waits to be written. Then the program goes as `leaves` says. Whatever the way:
/// its last work is done, so the next start says nothing, and no window counts as closed by the person. `leaves` gets what it may tell that the
/// program goes, else the program asks the system for a new start. Both come only after that work.
fn ends_well(cx: &TestAppContext, args: &[&str], leaves: fn(&TestAppContext, Rc<Cell<bool>>)) {
    paddock_testkit::only_on_ci!("starts the app, which cleans up its folders");
    let home = crate::test_support::TempDir::new("program-way-out");
    let program = begun(args, &home.0);
    let data = program.dirs.data().to_path_buf();
    let cx = run(cx, program, &Rc::default());
    let app = cx.read(|cx| desk::app(cx).clone());
    window_manager::open_new(&app, Vec::new()).unwrap();
    cx.run_until_parked();
    // A run in safe mode has a folder of its own, which goes at its end.
    let own = match args {
        [] => data.clone(),
        _ => std::fs::read_dir(data.join("instances")).unwrap().next().unwrap().unwrap().path(),
    };
    let marker = own.join(crate::lifecycle::MARKER);
    assert!(marker.try_exists().unwrap());
    let project = debrief_core::project::ProjectFile {
        version: 1,
        name: "saved".into(),
        ..Default::default()
    };
    let saved = [MAIN, "w-2"].map(|label| crate::lifecycle::SessionStore::new(own.clone()).save(label, &project).unwrap());
    crate::start::session_notices(&app, true, 0, false);
    let (mut again, goes) = (cx.expect_restart(), Rc::<Cell<bool>>::default());
    leaves(&cx, goes.clone());
    paddock_testkit::wait_until("the program to go or to start again", || {
        cx.run_until_parked();
        goes.get() || matches!(again.try_recv(), Ok(Some(_)))
    });
    assert!(!marker.try_exists().unwrap(), "the next Debrief finds the mark of this one");
    // GPUI takes every window away, in whatever order.
    quits(&cx);
    if args.is_empty() {
        assert!(
            data.join(crate::notification_centre::FILE_NAME).try_exists().unwrap(),
            "the newest message"
        );
        assert!(saved.iter().all(|work| work.try_exists().unwrap()), "{saved:?}");
    } else {
        assert!(!own.try_exists().unwrap(), "what safe mode left goes with it");
    }
}

#[gpui::test]
fn quitting_does_the_last_work(cx: &mut TestAppContext) {
    ends_well(cx, &[], |cx, goes| cx.update(|cx| windows::end(cx, move |_| goes.set(true))));
}

/// A setting that needs it, and then the button "Restart" in the settings.
#[gpui::test]
fn the_restart_for_a_setting_does_the_last_work_before_it_starts_again(cx: &mut TestAppContext) {
    ends_well(cx, &[], |cx, _| {
        let section = crate::settings::PERFORMANCE_SECTION;
        let changed = cx.update(|cx| {
            let values = paddock_desktop::settings::get(cx).unwrap().values(section).unwrap().to_json();
            let threads = values["queryThreads"].as_u64().unwrap();
            let values = serde_json::json!({ "queryThreads": if threads == 2 { 3 } else { 2 } });
            drop(paddock_desktop::settings::show(cx));
            paddock_desktop::settings::change(section, values, cx)
        });
        paddock_testkit::wait_until("the button", || {
            cx.run_until_parked();
            drawn("settings", cx).is_some_and(|page| page.shows("waiting"))
        });
        drop(changed);
        drawn("settings", cx).unwrap().click("restart");
    });
}

#[gpui::test]
fn the_way_into_safe_mode_does_the_last_work_before_it_starts_again(cx: &mut TestAppContext) {
    ends_well(cx, &[], |cx, _| cx.update(paddock_desktop::safe_mode::change));
}

#[gpui::test]
fn the_way_out_of_safe_mode_does_the_last_work_before_it_starts_again(cx: &mut TestAppContext) {
    ends_well(cx, &["--safe-mode"], |cx, _| cx.update(paddock_desktop::safe_mode::change));
}

/// Nobody waits there longer than the system allows, and the work goes on meanwhile.
#[gpui::test]
fn the_systems_end_does_the_last_work(cx: &mut TestAppContext) {
    ends_well(cx, &[], |cx, goes| {
        let folder = cx.read(|cx| Program::get(cx).unwrap().dirs.data().to_path_buf());
        cx.quit();
        paddock_testkit::wait_until("the last work", || !folder.join(crate::lifecycle::MARKER).try_exists().unwrap());
        goes.set(true);
    });
}

/// Debrief with a window in which files are open already, and two files for it.
fn with_files(cx: &TestAppContext, home: &Path) -> (Debrief, TestAppContext, Vec<std::path::PathBuf>) {
    let cx = run(cx, begun(&[], home), &Rc::default());
    let app = cx.read(|cx| desk::app(cx).clone());
    app.state::<Windows>().get(MAIN).unwrap().queue(vec!["/open/already".into()]);
    let files = ["csv", "no-such-file"].map(|name| crate::test_support::samples().join(name));
    (app, cx, files.to_vec())
}

fn waiting_in(label: &str, app: &Debrief) -> Vec<String> {
    app.state::<Windows>().get(label).unwrap().take_pending()
}

#[gpui::test]
fn dropped_files_go_to_the_window_and_what_can_not_be_read_is_told(cx: &mut TestAppContext) {
    paddock_testkit::only_on_ci!("starts the app, which cleans up its folders");
    let home = crate::test_support::TempDir::new("program-drop");
    let (app, cx, files) = with_files(cx, &home.0);
    let page = drawn("main", &cx).unwrap();
    let mut visual = gpui::VisualTestContext::from_window(page.window(), &cx);
    let position = gpui::point(gpui::px(400.0), gpui::px(300.0));
    visual.simulate_event(gpui::FileDropEvent::Entered {
        position,
        paths: gpui::ExternalPaths(files.iter().cloned().collect()),
    });
    visual.simulate_event(gpui::FileDropEvent::Submit { position });
    paddock_testkit::wait_until("the messages", || {
        cx.run_until_parked();
        page.shows("One of the dropped files can't be read, so it was not opened.")
            && page.shows("2 files wait here: Debrief can't open them yet.")
    });
    let there = crate::instance::existing(&files[..1]).remove(0);
    assert_eq!(waiting_in(MAIN, &app), ["/open/already", &there]);
    assert!(crate::paths::WindowGrants::of(&app, MAIN).read_dir(&there).is_ok());
    quits(&cx);
}

fn asks_each_time(app: &Debrief, cx: &TestAppContext) {
    let stored = cx.update(|cx| {
        let values = serde_json::json!({ "openFilesIn": "ask" });
        paddock_desktop::settings::change(crate::window_prefs::WINDOW_SECTION, values, cx)
    });
    paddock_testkit::wait_until("the setting", || {
        cx.run_until_parked();
        app.state::<SharedPrefs>().get().open_files_in == OpenFilesIn::Ask
    });
    drop(stored);
}

/// The question that is open over the window `main`.
fn asked_in_main(cx: &TestAppContext) -> Page {
    let window = drawn("main", cx).unwrap().window().window_id();
    let question = paddock_testkit::wait_for("the question", || {
        cx.run_until_parked();
        cx.read(|cx| paddock_desktop::dialogs::blocking(window, cx))
    });
    Page::new("question", question, cx)
}

/// An answer is only for the files that the person saw in the question.
#[gpui::test]
fn files_that_come_while_a_question_is_open_get_one_of_their_own(cx: &mut TestAppContext) {
    paddock_testkit::only_on_ci!("starts the app, which cleans up its folders");
    let home = crate::test_support::TempDir::new("program-ask-twice");
    let (app, cx, _) = with_files(cx, &home.0);
    asks_each_time(&app, &cx);
    for name in ["csv", "log4net"] {
        let what = OpenRequest {
            paths: vec![crate::test_support::samples().join(name)],
            links: Vec::new(),
        };
        cx.update(|cx| program::open(Open { what, ..Open::default() }, cx));
        cx.run_until_parked();
    }
    let first = asked_in_main(&cx);
    assert!(first.shows("Where should Debrief open this file? csv"));
    first.click("cancel");
    paddock_testkit::wait_until("the second question", || {
        cx.run_until_parked();
        asked_in_main(&cx).shows("Where should Debrief open this file? log4net")
    });
    asked_in_main(&cx).click("here");
    cx.run_until_parked();
    let there = crate::instance::existing(&[crate::test_support::samples().join("log4net")]).remove(0);
    assert_eq!(waiting_in(MAIN, &app), ["/open/already", &there]);
    quits(&cx);
}

/// Nobody was told of them: no window was there yet.
#[gpui::test]
fn files_of_the_command_line_are_told_in_the_first_window(cx: &mut TestAppContext) {
    paddock_testkit::only_on_ci!("starts the app, which cleans up its folders");
    let home = crate::test_support::TempDir::new("program-with-file");
    let file = crate::test_support::samples().join("csv");
    let cx = run(cx, begun(&[file.to_str().unwrap()], &home.0), &Rc::default());
    first_picture("main", &cx);
    paddock_testkit::wait_until("the message", || {
        cx.run_until_parked();
        drawn("main", &cx).is_some_and(|page| page.shows("A file waits here: Debrief can't open it yet."))
    });
    quits(&cx);
}

#[gpui::test]
fn with_ask_each_time_the_window_asks_and_the_files_go_where_the_person_says(cx: &mut TestAppContext) {
    paddock_testkit::only_on_ci!("starts the app, which cleans up its folders");
    let home = crate::test_support::TempDir::new("program-ask");
    let (app, cx, files) = with_files(cx, &home.0);
    asks_each_time(&app, &cx);
    let there = crate::instance::existing(&files[..1]).remove(0);
    for (answer, label, wanted) in [
        ("here", MAIN, vec!["/open/already".to_string(), there.clone()]),
        ("new", "w-2", vec![there.clone()]),
    ] {
        let asked = Open {
            what: OpenRequest {
                paths: files[..1].to_vec(),
                links: Vec::new(),
            },
            ..Open::default()
        };
        app.desk().reveal(MAIN).unwrap();
        cx.run_until_parked();
        cx.update(|cx| program::open(asked, cx));
        asked_in_main(&cx).click(answer);
        cx.run_until_parked();
        if answer == "new" {
            // Its place on the screen, where a label names its work.
            let place = "main-2";
            first_picture(place, &cx);
            paddock_testkit::wait_until("the new window tells of its file", || {
                cx.run_until_parked();
                drawn(place, &cx).is_some_and(|page| page.shows("A file waits here: Debrief can't open it yet."))
            });
        }
        assert_eq!(waiting_in(label, &app), wanted, "{answer}");
        app.state::<Windows>().get(MAIN).unwrap().queue(vec!["/open/already".into()]);
    }
    quits(&cx);
}

/// Debrief's last work before an update, and what it says has ended.
fn last_work_before_an_update(cx: &TestAppContext) -> (LastWork, Ended) {
    // The answer comes from a thread of Debrief's own.
    cx.executor().allow_parking();
    let mut work = cx.update(|cx| program::last_work(Follows::AnUpdate, cx));
    let said = Rc::new(Cell::new(None));
    let (task, says) = (
        std::mem::replace(&mut work.task, gpui::Task::ready(Ok(Ended::SomethingRunsOn))),
        said.clone(),
    );
    cx.update(|cx| cx.spawn(async move |_| says.set(Some(task.await.unwrap()))).detach());
    let ended = paddock_testkit::wait_for("what has ended", || {
        cx.run_until_parked();
        said.get()
    });
    (work, ended)
}

/// What it says has ended, and `meanwhile` while that holds. Then the program stays after all.
fn before_an_update(cx: &TestAppContext, meanwhile: impl FnOnce()) -> Ended {
    let (work, ended) = last_work_before_an_update(cx);
    meanwhile();
    cx.update(|cx| work.if_stays.unwrap()(Worked::Done(ended), cx));
    ended
}

const RECORDING_ENDED: &str = "Process monitor has ended for an update that wasn't installed. Start it again if you need it.";

/// The process monitor records, as its plugin tells it.
fn records(app: &Debrief) {
    use crate::background::{BackgroundTasks, TaskKind, TaskSpec};
    let task = TaskSpec {
        id: "monitor".into(),
        label: "Process monitor".into(),
        kind: TaskKind::ProcessMonitor,
        window: None,
    };
    app.state::<BackgroundTasks>().register(task, None).unwrap();
}

/// Its plugin has ended, and nothing starts it again. Without a word the person would believe that it still records.
#[gpui::test]
fn a_recording_that_ended_for_an_update_that_was_not_installed_is_told(cx: &mut TestAppContext) {
    let (app, cx) = started(cx, shown);
    records(&app);
    assert_eq!(before_an_update(&cx, || ()), Ended::Everything);
    cx.run_until_parked();
    assert!(drawn("main", &cx).unwrap().shows(RECORDING_ENDED));
}

/// From then on Debrief's files are replaced.
#[gpui::test]
fn once_the_program_goes_for_an_update_nothing_starts_any_more(cx: &mut TestAppContext) {
    let (_app, cx) = started(cx, |_| {});
    let (work, ended) = last_work_before_an_update(&cx);
    assert_eq!(ended, Ended::Everything);
    let LastWork { if_stays, if_ends, .. } = work;
    drop(if_stays);
    drop(cx.update(|cx| if_ends.unwrap()(Out::RestartToUpdate, cx)));
    assert!(debrief_ipc::gate::now().was_shut());
}

/// An import goes on in the worker, and a plugin's work in its process, while nobody asks them anything. Jobs knows of both.
#[gpui::test]
fn an_update_is_refused_while_a_job_is_not_done_and_no_other_begins(cx: &mut TestAppContext) {
    use crate::jobs::{Controls, Done, JobKind, JobSpec, Jobs};
    let (app, cx) = started(cx, shown);
    let _log = crate::activity::test_capture();
    records(&app);
    let jobs = app.state::<Jobs>().clone();
    let job = |title| {
        let (release, released) = std::sync::mpsc::channel::<()>();
        let spec = JobSpec::new(JobKind::Import, title);
        let handle = jobs
            .submit(spec, Controls::default(), move |_| {
                let _ = released.recv();
                Ok::<_, crate::CmdError>(Done::new(()))
            })
            .unwrap();
        (handle, release)
    };
    let (first, release) = job("an import");
    assert_eq!(before_an_update(&cx, || ()), Ended::SomethingRunsOn);
    cx.run_until_parked();
    let page = drawn("main", &cx).unwrap();
    assert!(
        page.shows("The update wasn't installed, because this is still under way: an import. Wait for it or cancel it, then try again.")
    );
    assert!(!page.shows(RECORDING_ENDED), "nobody has ended");
    let logged: Vec<_> = crate::activity::captured().into_iter().map(|line| line.message).collect();
    assert!(logged
        .iter()
        .any(|line| line.starts_with("No update is installed now, because work is under way (job ")));
    assert!(
        !logged.iter().any(|line| line.contains("an import")),
        "a title can be a question: {logged:?}"
    );
    release.send(()).unwrap();
    first.wait().unwrap().unwrap();
    let mut second = None;
    let none_runs = || assert!(jobs.running_visible().is_empty(), "it waits");
    let ended = before_an_update(&cx, || {
        second = Some(job("another import"));
        none_runs();
    });
    assert_eq!(ended, Ended::Everything);
    let (second, release) = second.unwrap();
    release.send(()).unwrap();
    second.wait().unwrap().unwrap();
}

/// A question that the worker still answers refuses the update and goes on. Then the worker ends, and who stays gets a new one.
#[cfg(debug_assertions)] // the hold is not compiled into a release build
#[gpui::test]
fn build_an_update_waits_until_the_store_worker_has_ended(cx: &mut TestAppContext) {
    use debrief_core::ports::{Analysis as _, Query as _};
    let Some(exe) = crate::health::commands::tests::built_store_worker() else {
        return;
    };
    paddock_proc::warm_up(&exe, &["--self-test"]).unwrap_or_else(|e| panic!("{e}"));
    let folder = paddock_testkit::tempdir();
    let mut config = debrief_store_client::WorkerConfig::for_tests(exe);
    config.env.push(("DEBRIEF_HOLD".into(), folder.path().display().to_string()));
    let worker = debrief_store_client::StoreWorker::new(config).unwrap();
    let store = worker
        .open_store(&folder.path().join("store"), debrief_core::Profile::default_profile(), true, None)
        .unwrap();
    let (_app, cx) = started(cx, |_| {});
    let hold = folder.path().join("query");
    // It computes until the file is gone. With an empty file it would stand still for ever.
    std::fs::write(&hold, "computes").unwrap();
    let asks = store.clone();
    let question = std::thread::spawn(move || {
        let anything = debrief_core::api::QueryRequest {
            query: debrief_core::query::Query::default(),
        };
        debrief_core::ql::QueryControl::new().scope(|| asks.overview(&anything).map(drop))
    });
    paddock_testkit::wait_until("the worker answers", || folder.path().join("query-held").exists());
    let before = paddock_proc::ProcessId::of(worker.status().pid.unwrap()).unwrap();
    assert_eq!(before_an_update(&cx, || ()), Ended::SomethingRunsOn);
    std::fs::remove_file(&hold).unwrap();
    question.join().unwrap().unwrap();
    let ended = before_an_update(&cx, || {
        assert!(before.has_ended());
        assert!(worker.warm_up().is_err(), "nobody starts now");
        // A page that asks now hears so, and nobody is told that the log store is broken.
        let health = crate::health::hub::Health::new(Box::new(|_, _| {}));
        crate::health::hub::use_in_this_thread(health.clone());
        let said = crate::engine::store_error(store.summary().unwrap_err());
        assert_eq!(said.code, crate::ErrorCode::Busy, "{said:?}");
        assert!(!health.state(crate::health::hub::STORE).unwrap().is_problem());
        // "Try again" in the status bar says so too, and not that the store is broken.
        let refused = crate::health::commands::restart_store_worker(&worker).unwrap_err();
        assert_eq!(refused.message, "The log store can't start at this moment.");
    });
    assert_eq!(ended, Ended::Everything);
    assert_eq!(store.summary().unwrap().total, 0);
    worker.shutdown();
}

/// A question that the worker still answers refuses the update and goes on. Then the worker ends, and who stays gets a new one.
#[cfg(debug_assertions)] // the hold is not compiled into a release build
#[gpui::test]
fn build_an_update_waits_until_the_store_worker_has_ended__retry(cx: &mut TestAppContext) {
    use debrief_core::ports::{Analysis as _, Query as _};
    let Some(exe) = crate::health::commands::tests::built_store_worker() else {
        return;
    };
    paddock_proc::warm_up(&exe, &["--self-test"]).unwrap_or_else(|e| panic!("{e}"));
    let folder = paddock_testkit::tempdir();
    let mut config = debrief_store_client::WorkerConfig::for_tests(exe);
    config.env.push(("DEBRIEF_HOLD".into(), folder.path().display().to_string()));
    let worker = debrief_store_client::StoreWorker::new(config).unwrap();
    let store = worker
        .open_store(&folder.path().join("store"), debrief_core::Profile::default_profile(), true, None)
        .unwrap();
    let (_app, cx) = started(cx, |_| {});
    let hold = folder.path().join("query");
    // It computes until the file is gone. With an empty file it would stand still for ever.
    std::fs::write(&hold, "computes").unwrap();
    let asks = store.clone();
    let question = std::thread::spawn(move || {
        let anything = debrief_core::api::QueryRequest {
            query: debrief_core::query::Query::default(),
        };
        debrief_core::ql::QueryControl::new().scope(|| asks.overview(&anything).map(drop))
    });
    paddock_testkit::wait_until("the worker answers", || folder.path().join("query-held").exists());
    let before = paddock_proc::ProcessId::of(worker.status().pid.unwrap()).unwrap();
    assert_eq!(before_an_update(&cx, || ()), Ended::SomethingRunsOn);
    std::fs::remove_file(&hold).unwrap();
    question.join().unwrap().unwrap();
    let ended = before_an_update(&cx, || {
        assert!(before.has_ended());
        assert!(worker.warm_up().is_err(), "nobody starts now");
        // A page that asks now hears so, and nobody is told that the log store is broken.
        let health = crate::health::hub::Health::new(Box::new(|_, _| {}));
        crate::health::hub::use_in_this_thread(health.clone());
        let said = crate::engine::store_error(store.summary().unwrap_err());
        assert_eq!(said.code, crate::ErrorCode::Busy, "{said:?}");
        assert!(!health.state(crate::health::hub::STORE).unwrap().is_problem());
        // "Try again" in the status bar says so too, and not that the store is broken.
        let refused = crate::health::commands::restart_store_worker(&worker).unwrap_err();
        assert_eq!(refused.message, "The log store can't start at this moment.");
    });
    assert_eq!(ended, Ended::Everything);
    assert_eq!(store.summary().unwrap().total, 0);
    worker.shutdown();
}
