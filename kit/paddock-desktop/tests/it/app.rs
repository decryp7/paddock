use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Contrast, Density, Look, Scheme, Theme};
use gpui::{App, AppContext, Context, IntoElement, OwnedMenuItem, Render, Task, TestAppContext, Window, div};
use paddock_desktop::app::Mode;
use paddock_desktop::app::lifecycle::{self, InstanceScope, Lifecycle, PreviousRun, Start};
use paddock_desktop::app::{self, Open, Program, Spec, Started};
use paddock_desktop::dialogs;
use paddock_desktop::frame::{Frame, window_options};
use paddock_desktop::instance::{Asked, InstanceError};
use paddock_desktop::layout::{self, Sizes};
use paddock_desktop::menus::{self, Entry, Menu};
use paddock_desktop::notices::{self, FakeClock, FakeToaster, SharedOsSettings};
use paddock_desktop::system::{self, Seen};
use paddock_desktop::tray::{self, Memory, QUIT_ID, TrayView, item};
use paddock_desktop::windows::{self, By, Showing, Step};
use paddock_desktop::{safe_mode, settings};
use paddock_env::{AppDirs, AppId, MapVars, Os};
use serde_json::json;
use std::cell::{Cell, RefCell};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

pub(crate) const SPEC: Spec = Spec {
    id: "kit-test",
    name: "Kit test",
    version: "1.2.3",
    accent: Accent::GRAPHITE,
    schemes: &["kit-test"],
    updates: None,
};

/// The system that the programs of these tests ask.
pub(crate) const DARK: Seen = Seen {
    scheme: Scheme::Dark,
    contrast: Contrast::More,
};

const LIGHT: Seen = Seen {
    scheme: Scheme::Light,
    contrast: Contrast::More,
};

pub(crate) struct Framed;

impl Render for Framed {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Frame::new("Main").status("Ready", "")
    }
}

struct Content;

impl Render for Content {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
    }
}

fn show(cx: &mut App) {
    drop(windows::show("main", window_options(), cx, |_, cx| cx.new(|_| Content)));
}

fn asked(args: &[&str], folder: &Path) -> Asked {
    Asked {
        args: args.iter().map(ToString::to_string).collect(),
        folder: Some(folder.to_string_lossy().into_owned()),
    }
}

/// What the start with these arguments comes to. The folders are below `home`.
pub(crate) fn begin(args: &[&str], home: &Path) -> gpui::Result<Option<Program>> {
    Program::begin(&SPEC, dirs(home).1, &asked(args, home), Duration::ZERO, || None)
}

pub(crate) fn dirs(home: &Path) -> (AppId, AppDirs) {
    let app = AppId::new(SPEC.id, SPEC.name).unwrap();
    let vars = MapVars::new().with("KIT_TEST_HOME", home);
    let dirs = AppDirs::resolve(&app, Os::current(), &vars, None, true).unwrap();
    (app, dirs)
}

pub(crate) type Heard = Rc<RefCell<Vec<Open>>>;

/// The running program. It shows its main window whenever it is asked to open something.
fn run(cx: &TestAppContext, program: Program) -> (TestAppContext, Heard) {
    run_with(cx, program, |_| Ok(None))
}

pub(crate) fn run_with(
    cx: &TestAppContext,
    program: Program,
    begin: impl FnOnce(&mut App) -> gpui::Result<Option<Showing>> + 'static,
) -> (TestAppContext, Heard) {
    // The second start is told from another thread.
    cx.executor().allow_parking();
    let heard = Heard::default();
    let hear = heard.clone();
    let cx = start(cx, Look::new(SPEC.accent), |cx| {
        let system = system::pretended(DARK, cx);
        let open = move |open, cx: &mut App| {
            hear.borrow_mut().push(open);
            show(cx);
        };
        cx.spawn(async move |cx| drop(app::go_on(Ok(program), SPEC, system, begin, open, cx).await))
            .detach();
    });
    cx.run_until_parked();
    (cx, heard)
}

pub(crate) fn start_messages(cx: &mut App) {
    let messages = notices::Program {
        show: Box::new(|_| {}),
        actions: vec![],
        settings: SharedOsSettings::default(),
        list: None,
        file: None,
        clock: Arc::new(FakeClock::at_wall_ms(0)),
    };
    notices::start(messages, Arc::<FakeToaster>::default(), cx);
}

#[gpui::test]
fn a_second_start_hands_over_its_link(cx: &mut TestAppContext) {
    let home = paddock_testkit::tempdir();
    std::fs::write(home.path().join("notes.md"), "").unwrap();
    let (cx, heard) = run(cx, begin(&[], home.path()).unwrap().unwrap());
    let second = begin(&["kit-test://show/7", "notes.md", "missing.md"], home.path()).unwrap();
    assert!(second.is_none(), "the second one ends");
    cx.run_until_parked();
    let heard = heard.borrow();
    assert_eq!(heard.len(), 1);
    let links: Vec<_> = heard[0].what.links.iter().map(|l| l.url.as_str()).collect();
    assert_eq!(links, ["kit-test://show/7"]);
    assert_eq!(heard[0].what.paths.len(), 1, "{:?}", heard[0].what.paths);
    assert!(heard[0].what.paths[0].ends_with("notes.md"));
}

/// A file manager on Linux writes a file as an address: the desktop entry ends with `%U`.
#[gpui::test]
fn a_file_given_as_an_address_is_opened_at_the_first_start_and_later(cx: &mut TestAppContext) {
    let home = paddock_testkit::tempdir();
    let file = home.path().join("my 100% notes.md");
    std::fs::write(&file, "").unwrap();
    let address = url::Url::from_file_path(&file).unwrap().to_string();
    assert!(address.starts_with("file:///") && address.ends_with("my%20100%25%20notes.md"));
    let first = begin(&[&address], home.path()).unwrap().unwrap();
    let same = |open: &Open| {
        assert_eq!(open.what.paths.len(), 1);
        assert!(open.what.paths[0].ends_with("my 100% notes.md"));
    };
    same(&first.open);
    let (cx, heard) = run(cx, first);
    assert!(begin(&[&address, "file://elsewhere/notes.md"], home.path()).unwrap().is_none());
    cx.run_until_parked();
    let heard = heard.borrow();
    assert_eq!(heard.len(), 1);
    same(&heard[0]);
}

/// Whoever clicked a file and sees nothing of it needs to know why, and what helps.
#[gpui::test]
fn what_cannot_be_opened_is_told_once_for_all_files(cx: &mut TestAppContext) {
    let home = paddock_testkit::tempdir();
    std::fs::write(home.path().join("notes.md"), "").unwrap();
    let first = begin(&["smb://me:secret@nas/share/my%20film+1.mp4"], home.path()).unwrap().unwrap();
    let (cx, heard) = run_with(cx, first, |cx| {
        start_messages(cx);
        drop(windows::show("main", window_options(), cx, |_, cx| cx.new(|_| Framed)));
        Ok(None)
    });
    let main = page("main", &cx).unwrap();
    main.resize(900.0, 700.0);
    assert!(main.shows("“my film+1.mp4” can't be opened"));
    let later = ["notes.md", "gone.md", "file:///x/a?b", "a.md", "b.md", "c.md"];
    assert!(begin(&later, home.path()).unwrap().is_none());
    cx.run_until_parked();
    assert_eq!(heard.borrow().last().unwrap().what.paths.len(), 1, "the one that is there opens");
    assert!(main.shows("5 files can't be opened"));
    // The one before is gone.
    assert!(!main.shows("“my film+1.mp4” can't be opened"));
}

#[gpui::test]
fn what_macos_asks_a_running_program_to_open_is_opened_and_the_rest_is_told(cx: &mut TestAppContext) {
    let home = paddock_testkit::tempdir();
    let file = home.path().join("my notes.md");
    std::fs::write(&file, "").unwrap();
    let [there, gone] = [file, home.path().join("gone.md")].map(|p| url::Url::from_file_path(p).unwrap().to_string());
    let (cx, _) = run_with(cx, begin(&[], home.path()).unwrap().unwrap(), |cx| {
        start_messages(cx);
        drop(windows::show("main", window_options(), cx, |_, cx| cx.new(|_| Framed)));
        Ok(None)
    });
    let (heard, (tell, told)) = (Heard::default(), futures::channel::mpsc::unbounded());
    let hear = heard.clone();
    let open = move |open, cx: &mut App| {
        hear.borrow_mut().push(open);
        windows::to_front("main", cx);
    };
    cx.spawn(async move |cx| app::open_urls(told, SPEC, open, &cx).await).detach();
    tell.unbounded_send(vec![there, gone, "kit-test://show/7".into()]).unwrap();
    cx.run_until_parked();
    assert_eq!(cx.update(windows::steps), [Step::Asked(By::Link), Step::Ahead(By::Link)]);
    let main = page("main", &cx).unwrap();
    main.resize(900.0, 700.0);
    assert!(main.shows("“gone.md” can't be opened"));
    let heard = heard.borrow();
    assert_eq!(heard.len(), 1);
    assert_eq!((heard[0].what.paths.len(), heard[0].what.links.len()), (1, 1));
}

#[gpui::test]
fn a_main_window_that_vanished_opens_again_with_a_second_start(cx: &mut TestAppContext) {
    let home = paddock_testkit::tempdir();
    let (cx, _) = run(cx, begin(&[], home.path()).unwrap().unwrap());
    cx.update(show);
    cx.run_until_parked();
    let main = cx.read(|cx| windows::get("main", cx)).unwrap();
    Page::new("main", main, &cx).vanish();
    assert!(cx.read(|cx| windows::get("main", cx)).is_none());
    cx.update(windows::steps);
    assert!(begin(&[], home.path()).unwrap().is_none());
    cx.run_until_parked();
    assert!(cx.read(|cx| windows::get("main", cx)).is_some());
    let by = By::SecondStart;
    assert_eq!(cx.update(windows::steps), [Step::Asked(by), Step::Ahead(by)]);
}

#[gpui::test]
fn a_second_start_at_login_changes_nothing(cx: &mut TestAppContext) {
    let home = paddock_testkit::tempdir();
    let (cx, heard) = run(cx, begin(&[], home.path()).unwrap().unwrap());
    assert!(begin(&["--hidden"], home.path()).unwrap().is_none());
    cx.run_until_parked();
    assert!(heard.borrow().is_empty());
    assert!(cx.windows().is_empty());
}

/// A run that stopped because of a fault leaves this.
fn crash(home: &Path) {
    let program = begin(&[], home).unwrap().unwrap();
    let record = json!({
        "version": 1, "process": "app", "pid": 1, "time": "2026-12-30T10:00:00Z", "thread": "main", "message": "no", "location": "a.rs:1",
    });
    std::fs::write(program.dirs.data().join("crash-app.json"), record.to_string()).unwrap();
}

/// Starts as [`app::run`] does, and says when the program ended before it began.
fn start_after_a_crash(cx: &TestAppContext, program: Program) -> (TestAppContext, Rc<Cell<bool>>, Heard) {
    let cx = cx.new_app();
    cx.executor().allow_parking();
    let ended = Rc::<Cell<bool>>::default();
    let tell = ended.clone();
    let heard = Heard::default();
    let hear = heard.clone();
    let main = |cx: &mut App| {
        gpui::init(Look::new(SPEC.accent), cx)?;
        let view = |_: &mut Window, cx: &mut App| cx.new(|_| Titled);
        Ok(Some(windows::show("main", window_options(), cx, view)))
    };
    cx.update(|cx| {
        let system = system::pretended(LIGHT, cx);
        let open = move |open, _: &mut App| hear.borrow_mut().push(open);
        cx.spawn(async move |cx| {
            let started = app::go_on(Ok(program), SPEC, system, main, open, cx).await;
            tell.set(matches!(started, Started::Ended));
        })
        .detach();
    });
    cx.run_until_parked();
    (cx, ended, heard)
}

struct Titled;

impl Render for Titled {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        Frame::new("Kit test")
    }
}

pub(crate) fn page(name: &str, cx: &TestAppContext) -> Option<Page> {
    cx.run_until_parked();
    let window = cx.read(|cx| windows::get(name, cx))?;
    Some(Page::new(name, window, cx))
}

#[gpui::test]
fn after_a_crash_the_person_chooses_how_to_go_on(cx: &mut TestAppContext) {
    for (click, mode) in [("usual", Mode::Normal), ("safe", Mode::Safe)] {
        let home = paddock_testkit::tempdir();
        crash(home.path());
        let (cx, ..) = start_after_a_crash(cx, begin(&[], home.path()).unwrap().unwrap());
        assert!(page("main", &cx).is_none(), "nothing else opens before the answer");
        let shown = cx.read(|cx| *Theme::get(cx));
        assert_eq!((shown.look.scheme, shown.look.contrast), (LIGHT.scheme, LIGHT.contrast));
        page("after-crash", &cx).unwrap().click(click);
        let main = page("main", &cx).unwrap();
        assert!(page("after-crash", &cx).is_none());
        let record = cx.read(|cx| Program::get(cx).unwrap().dirs.data().join("crash-app.json"));
        assert!(!record.exists(), "the answer settles the fault, not the end of the program");
        assert_eq!(cx.read(|cx| Program::get(cx).unwrap().mode()), mode);
        assert_eq!(main.shows("Kit test (safe mode)"), mode == Mode::Safe);
        // One in safe mode leaves the place to a normal start.
        let beside = begin(&[], home.path()).unwrap();
        assert_eq!(beside.is_some(), mode == Mode::Safe);
        if let Some(beside) = beside {
            assert_eq!(beside.previous_run(), PreviousRun::Clean, "it was settled");
            run(&cx, beside).0.quit();
        }
        cx.run_until_parked();
        cx.quit();
        let next = begin(&[], home.path()).unwrap().unwrap();
        assert_eq!(next.previous_run(), PreviousRun::Clean, "{click}");
    }
}

#[gpui::test]
fn who_does_not_see_the_question_after_a_crash_hears_it(cx: &mut TestAppContext) {
    let home = paddock_testkit::tempdir();
    crash(home.path());
    let (cx, ..) = start_after_a_crash(cx, begin(&[], home.path()).unwrap().unwrap());
    let role = crate::roles(&page("after-crash", &cx).unwrap(), &cx);
    let title = format!("{} stopped because of a fault", SPEC.name);
    assert_eq!(role(&title), Some("Label".into()));
    assert_eq!(role(&gpui::text::t("crash-message")), Some("Label".into()));
}

#[gpui::test]
fn whoever_closes_the_question_after_a_crash_is_asked_again(cx: &mut TestAppContext) {
    let home = paddock_testkit::tempdir();
    crash(home.path());
    for _ in 0..2 {
        let (cx, ended, _) = start_after_a_crash(cx, begin(&[], home.path()).unwrap().unwrap());
        page("after-crash", &cx).unwrap().vanish();
        cx.run_until_parked();
        assert!(ended.get() && page("main", &cx).is_none());
    }
}

#[gpui::test]
fn what_a_later_start_hands_over_while_the_question_stands_is_opened(cx: &mut TestAppContext) {
    for click in ["usual", "safe"] {
        let home = paddock_testkit::tempdir();
        std::fs::write(home.path().join("notes.md"), "").unwrap();
        crash(home.path());
        let (cx, _, heard) = start_after_a_crash(cx, begin(&[], home.path()).unwrap().unwrap());
        assert!(begin(&["notes.md", "kit-test://show/7"], home.path()).unwrap().is_none());
        page("after-crash", &cx).unwrap().click(click);
        cx.run_until_parked();
        // With the first window, or just after it.
        let first = cx.read(|cx| Program::get(cx).unwrap().open.what.clone());
        let later = heard.borrow().iter().map(|o| o.what.clone()).collect::<Vec<_>>();
        let all: Vec<_> = std::iter::once(first).chain(later).collect();
        assert_eq!(all.iter().map(|w| w.paths.len()).sum::<usize>(), 1, "{click}");
        assert_eq!(all.iter().map(|w| w.links.len()).sum::<usize>(), 1, "{click}");
    }
}

#[gpui::test]
fn enter_goes_on_as_usual_after_a_crash(cx: &mut TestAppContext) {
    let home = paddock_testkit::tempdir();
    crash(home.path());
    let (cx, ..) = start_after_a_crash(cx, begin(&[], home.path()).unwrap().unwrap());
    page("after-crash", &cx).unwrap().press("enter");
    assert!(page("main", &cx).is_some());
    assert_eq!(cx.read(|cx| Program::get(cx).unwrap().mode()), Mode::Normal);
}

struct Faulty;

impl Render for Faulty {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        fault();
        div()
    }
}

fn fault() {
    panic!("a planted fault");
}

/// A run with a log of its own meets `fault`; there is one report of it, and the next start knows of it. The log belongs to the process, so each kind
/// of fault is a test of its own.
fn leaves_one_report(fault: impl FnOnce(&TestAppContext)) {
    let home = paddock_testkit::tempdir();
    let (app, dirs) = dirs(home.path());
    dirs.ensure().unwrap();
    let log = app::start_log(&SPEC, &app, &dirs).unwrap();
    let program = begin(&[], home.path()).unwrap().unwrap();
    // The fault leaves it half way, so nothing looks at it again: with `gpui::test` its own end would.
    let broken = std::mem::ManuallyDrop::new(TestAppContext::single());
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| fault(&broken)));
    assert!(stopped.is_err());
    drop(program);
    let written = std::fs::read_to_string(log.active_file().unwrap()).unwrap();
    assert_eq!(written.matches("a planted fault").count(), 1, "{written}");
    let next = begin(&[], home.path()).unwrap().unwrap();
    assert_eq!(
        next.asks_after_crash(),
        Some(true),
        "the fault is on record, and safe mode may help"
    );
}

#[test]
fn a_fault_in_a_window_leaves_one_report() {
    leaves_one_report(|cx| {
        cx.clone().update(|cx| {
            gpui::init(Look::new(SPEC.accent), cx).unwrap();
            drop(windows::show("main", window_options(), cx, |_, cx| cx.new(|_| Faulty)));
        });
        cx.run_until_parked();
    });
}

#[test]
fn a_fault_in_a_dialog_leaves_one_report() {
    leaves_one_report(|cx| {
        cx.clone().update(|cx| {
            gpui::init(Look::new(SPEC.accent), cx).unwrap();
            show(cx);
        });
        let main = page("main", cx).unwrap().window();
        cx.clone()
            .update(|cx| dialogs::form(main, "Faulty", "Go on", cx, |_, cx| cx.new(|_| Faulty)).detach());
        cx.run_until_parked();
    });
}

#[test]
fn a_fault_in_work_beside_the_windows_leaves_one_report() {
    leaves_one_report(|cx| {
        cx.executor().spawn(async { fault() }).detach();
        cx.run_until_parked();
    });
}

#[test]
fn a_fault_in_a_thread_leaves_one_report() {
    leaves_one_report(|_| {
        let ended = std::thread::spawn(fault).join();
        std::panic::resume_unwind(ended.unwrap_err());
    });
}

/// The computer went off, the last run never ended, or nobody sits there: that is no reason to ask.
#[gpui::test]
fn without_a_fault_on_record_and_at_login_nobody_is_asked(cx: &mut TestAppContext) {
    for (with_record, args) in [(false, &[][..]), (true, &["--hidden"][..])] {
        let home = paddock_testkit::tempdir();
        if with_record {
            crash(home.path());
        } else {
            drop(begin(&[], home.path()).unwrap());
        }
        let program = begin(args, home.path()).unwrap().unwrap();
        assert_eq!(program.previous_run(), PreviousRun::Crashed);
        let (cx, ..) = start_after_a_crash(cx, program);
        assert!(page("after-crash", &cx).is_none() && page("main", &cx).is_some(), "{args:?}");
    }
}

#[gpui::test]
fn safe_mode_is_not_offered_after_a_crash_in_it(cx: &mut TestAppContext) {
    let home = paddock_testkit::tempdir();
    crash(home.path());
    let data = begin(&[], home.path()).unwrap().unwrap().dirs.data().to_owned();
    // The record names process 1 as the one that stopped.
    let run = Start {
        data_dir: &data,
        process: "app",
        mode: Mode::Safe,
        scope: InstanceScope::Separate,
        app_version: "1.2.3",
    };
    drop(Lifecycle::begin_with(run, 1, &|_| lifecycle::Look::Gone));
    let (cx, ..) = start_after_a_crash(cx, begin(&[], home.path()).unwrap().unwrap());
    let question = page("after-crash", &cx).unwrap();
    assert!(question.shows("usual") && !question.shows("safe"));
}

#[gpui::test]
fn a_running_program_starts_again_in_safe_mode_and_back(cx: &mut TestAppContext) {
    let home = paddock_testkit::tempdir();
    let mut given: Vec<String> = Vec::new();
    let mut folders = Vec::new();
    for (mode, label) in [
        (Mode::Normal, "Restart in safe mode"),
        (Mode::Safe, "Restart as usual"),
        (Mode::Normal, "Restart in safe mode"),
    ] {
        let args: Vec<&str> = given.iter().map(String::as_str).collect();
        let (cx, _) = run(cx, begin(&args, home.path()).unwrap().unwrap());
        assert_eq!(cx.read(|cx| Program::get(cx).unwrap().mode()), mode);
        folders.push(cx.read(|cx| Program::get(cx).unwrap().state_folder().to_owned()));
        cx.update(|cx| {
            show(cx);
            let again = safe_mode::command(cx).keys("Mod+R");
            menus::set("Kit test", vec![Menu::new("app", "App", [Entry::from(again)])], cx).unwrap();
            let menus = cx.get_menus().unwrap();
            assert!(
                menus[0]
                    .items
                    .iter()
                    .any(|i| matches!(i, OwnedMenuItem::Action { name, .. } if name == label))
            );
        });
        let main = page("main", &cx).unwrap();
        cx.update(|cx| windows::to_front("main", cx));
        // A window that is not ready stays, and so does the program.
        let stays = Rc::new(Cell::new(true));
        let may = stays.clone();
        cx.update(|cx| {
            let ask = move |_: &mut Window, _: &mut App| Some(Task::ready(!may.get()));
            main.window().update(cx, |_, w, cx| windows::before_close(w, cx, ask)).unwrap();
        });
        let mut again = cx.expect_restart();
        main.press("secondary-r");
        cx.run_until_parked();
        assert_eq!(again.try_recv(), Ok(None));
        stays.set(false);
        main.press("secondary-r");
        cx.run_until_parked();
        let (program, args) = again.try_recv().unwrap().unwrap();
        assert_eq!(program, own_file(), "the same program");
        given = args.into_iter().map(|a| a.into_string().unwrap()).collect();
        cx.quit();
    }
    assert!(folders[0] == folders[2] && folders[0] != folders[1], "{folders:?}");
}

/// What a restart is told to start. On Linux it is the program's own file, as it was called at the start; elsewhere the system knows it.
fn own_file() -> Option<std::path::PathBuf> {
    cfg!(target_os = "linux").then(|| std::env::current_exe().unwrap())
}

/// An `AppImage` runs from a folder that goes when it ends.
#[gpui::test]
fn a_restart_starts_the_file_that_the_program_came_from(cx: &mut TestAppContext) {
    let home = paddock_testkit::tempdir();
    let mut program = begin(&[], home.path()).unwrap().unwrap();
    assert_eq!(program.restarts, own_file(), "this test is no AppImage");
    let image = home.path().join("Sample.AppImage");
    program.restarts = Some(image.clone());
    let (cx, _) = run(cx, program);
    let mut again = cx.expect_restart();
    cx.update(|cx| windows::end(cx, App::restart));
    cx.run_until_parked();
    assert_eq!(again.try_recv().unwrap().unwrap().0, Some(image));
}

/// What holds the end up: the program's last work, or a disk that doesn't answer. The program ends all the same, and is asked about only where
/// the person can lose something. The mark goes first when the system ends the program, because the system may not wait.
#[gpui::test]
fn a_quit_that_hangs_leaves_no_running_marker(cx: &mut TestAppContext) {
    for hangs in ["last work", "settings", "layout", "files", "messages", "running mark"] {
        for by_the_system in [false, true] {
            let case = format!("{hangs}, by the system: {by_the_system}");
            let home = paddock_testkit::tempdir();
            let program = begin(&[], home.path()).unwrap().unwrap();
            let mark = program.dirs.data().join("running.json");
            let (seen, there) = (Rc::new(Cell::new(None)), mark.clone());
            let see = seen.clone();
            let (cx, _) = run_with(cx, program, move |cx| {
                layout::start_with(None, cx);
                settings::start(Arc::new(settings::store::Settings::in_memory()), |_| {}, cx);
                start_messages(cx);
                windows::before_end("last work", cx, move |_, cx| {
                    see.set(Some(there.exists()));
                    windows::LastWork {
                        limit: Duration::from_secs(5),
                        task: match hangs {
                            "last work" => cx.background_spawn(std::future::pending()),
                            _ => Task::ready(Ok(windows::Ended::Everything)),
                        },
                        must_end: false,
                        if_stays: None,
                        if_ends: None,
                    }
                });
                windows::pretend_stuck(hangs, cx);
                show(cx);
                Ok(None)
            });
            let main = page("main", &cx).unwrap();
            assert!(mark.exists());
            // Nothing comes from another thread any more, so the waits take the test's time.
            cx.executor().forbid_parking();
            if !by_the_system {
                let ended = Rc::<Cell<bool>>::default();
                let tell = ended.clone();
                cx.clone().update(|cx| windows::end(cx, move |_| tell.set(true)));
                let mut asked = 0;
                for _ in 0..4 {
                    cx.executor().advance_clock(Duration::from_secs(10));
                    cx.run_until_parked();
                    if let Some(question) = cx.read(|cx| dialogs::blocking(main.window().window_id(), cx)) {
                        Page::new("question", question, &cx).click("quit");
                        cx.run_until_parked();
                        asked += 1;
                    }
                }
                assert_eq!(
                    asked,
                    usize::from(["settings", "layout"].contains(&hangs)),
                    "{case}: so often it asked"
                );
                assert!(ended.get(), "{case}");
            }
            let began = cx.executor().now();
            cx.quit();
            let most = Duration::from_secs(if hangs == "last work" { 5 } else { 2 });
            let took = cx.executor().now() - began;
            assert!(took <= most, "{case}: the program was held up for {took:?}");
            assert_eq!(
                seen.get(),
                Some(!by_the_system || hangs == "running mark"),
                "{case}: whether the mark is there while the program works"
            );
            assert_eq!(mark.exists(), hangs == "running mark", "{case}");
            // Whatever the program stores went through the shared time.
            let late = cx.clone().update(windows::not_stored);
            match hangs {
                "last work" => assert!(!late.iter().any(|name| name == "running mark"), "{case}: {late:?}"),
                // Where the person quits, the files are waited for before, with a question of their own.
                "files" if !by_the_system => assert!(late.is_empty(), "{case}: {late:?}"),
                // What comes after it may have got no time.
                _ => assert_eq!(late.first().map(|name| name.as_str()), Some(hangs), "{case}: {late:?}"),
            }
            let next = begin(&[], home.path()).unwrap().unwrap();
            if hangs == "running mark" {
                // Nobody can know why it stayed. The log says so, and the person isn't asked about a crash.
                assert_eq!(next.previous_run(), PreviousRun::Crashed, "{case}");
                assert_eq!(next.asks_after_crash(), None, "{case}");
                let (cx, _) = run(&cx, next);
                assert!(page("after-crash", &cx).is_none(), "{case}");
            } else {
                assert_eq!(next.previous_run(), PreviousRun::Clean, "{case}");
            }
        }
    }
}

/// Nobody can be asked, so the time until the question comes once, and not again at each step that stores.
#[gpui::test]
fn a_disk_that_does_not_answer_holds_an_end_without_a_window_up_only_once(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(SPEC.accent), |cx| {
        layout::start_with(None, cx);
        windows::pretend_stuck("layout", cx);
    });
    let ended = Rc::<Cell<bool>>::default();
    let tell = ended.clone();
    cx.clone().update(|cx| windows::end(cx, move |_| tell.set(true)));
    cx.run_until_parked();
    assert!(!ended.get(), "it waits for the layout");
    cx.executor().advance_clock(Duration::from_secs(10));
    cx.run_until_parked();
    assert!(ended.get());
}

/// What the file holds may be the reason for the trouble.
#[gpui::test]
fn a_program_in_safe_mode_leaves_the_layout_and_the_settings_alone(cx: &mut TestAppContext) {
    for (args, keeps) in [(&[][..], true), (&["--safe-mode"][..], false)] {
        let home = paddock_testkit::tempdir();
        let program = begin(args, home.path()).unwrap().unwrap();
        let config = program.dirs.config().to_owned();
        let sizes = Sizes {
            default: (600.0, 400.0),
            min: (300.0, 200.0),
        };
        let (cx, _) = run_with(cx, program, move |cx| {
            layout::start(cx);
            let settings = settings::open(cx);
            settings.register(Arc::new(settings::appearance()))?;
            settings::start(Arc::new(settings), |_| {}, cx);
            Ok(Some(layout::show_window("main", sizes, cx, |_, cx| cx.new(|_| Content))))
        });
        let look = cx.read(|cx| Theme::get(cx).look);
        assert_eq!((look.scheme, look.contrast), (DARK.scheme, DARK.contrast), "as the system says");
        let messages = cx.read(notices::file);
        assert_eq!(messages, keeps.then(|| config.join("messages.json")), "{args:?}");
        let main = cx.read(|cx| windows::get("main", cx)).unwrap();
        Page::new("main", main, &cx).resize(700.0, 500.0);
        cx.update(|cx| {
            let now = Theme::get(cx).look;
            settings::change_look(
                Look {
                    density: Density::Compact,
                    ..now
                },
                cx,
            );
            windows::quit(cx);
        });
        cx.run_until_parked();
        for file in ["workbench-layout.json", "settings.json"] {
            assert_eq!(config.join(file).exists(), keeps, "{args:?} {file}");
        }
    }
}

/// The file of the settings may be the reason for the trouble. So the program begins with its own, except for what the person switched off.
#[gpui::test]
fn what_is_switched_off_stays_off_in_safe_mode(cx: &mut TestAppContext) {
    use paddock_desktop::settings::store::{FieldKind, SectionOwner, SettingField, SettingsSection};
    let damaged = "{ no settings";
    let chosen = json!({"autoLook": false, "extra": true, "size": 9});
    let first = json!({"autoLook": true, "extra": false, "size": 5});
    let off = json!({"autoLook": false, "extra": false, "size": 5});
    for (text, wanted) in [(None, off), (Some(damaged), first)] {
        let home = paddock_testkit::tempdir();
        let program = begin(&["--safe-mode"], home.path()).unwrap().unwrap();
        let file = program.dirs.config().join("settings.json");
        let section = Arc::new(
            SettingsSection::new("sample.look", "Look", SectionOwner::App)
                .field(SettingField::new("autoLook", "Look by itself", FieldKind::Bool, true))
                .field(SettingField::new("extra", "More", FieldKind::Bool, false))
                .field(SettingField::new(
                    "size",
                    "Size",
                    FieldKind::Duration {
                        min_ms: 1,
                        max_ms: 9,
                        zero: None,
                    },
                    5,
                )),
        );
        let before = settings::store::Settings::open(&file);
        before.register(section.clone()).unwrap();
        before.set("sample.look", &chosen).unwrap();
        drop(before);
        if let Some(text) = text {
            std::fs::write(&file, text).unwrap();
        }
        let was = std::fs::read(&file).unwrap();
        let (cx, _) = run_with(cx, program, move |cx| {
            let all = settings::open(cx);
            all.register(section)?;
            settings::start(Arc::new(all), |_| {}, cx);
            Ok(None)
        });
        let now = cx.read(|cx| settings::get(cx).unwrap().values("sample.look").unwrap().to_json());
        assert_eq!(now, wanted, "{text:?}");
        assert_eq!(std::fs::read(&file).unwrap(), was, "the file stays as it is");
        cx.quit();
    }
}

#[test]
fn a_first_one_that_does_not_answer_is_never_taken_for_none() {
    let home = paddock_testkit::tempdir();
    let first = begin(&[], home.path()).unwrap().unwrap();
    std::fs::remove_file(first.dirs.data().join("instance.json")).unwrap();
    let error = begin(&[], home.path()).err().unwrap();
    assert!(matches!(error.downcast_ref(), Some(InstanceError::Silent(_))), "{error:#}");
}

#[test]
fn a_program_that_ended_leaves_the_place_free() {
    let home = paddock_testkit::tempdir();
    drop(begin(&[], home.path()).unwrap().unwrap());
    assert!(begin(&[], home.path()).unwrap().is_some());
}

#[test]
fn a_start_with_new_instance_runs_beside_the_first() {
    let home = paddock_testkit::tempdir();
    let first = begin(&[], home.path()).unwrap().unwrap();
    let _other = begin(&["--new-instance"], home.path()).unwrap().unwrap();
    let data = first.dirs.data();
    assert!(data.join("running.json").exists() && data.join("instances").read_dir().unwrap().count() == 1);
}

#[gpui::test]
fn a_program_that_ended_well_is_no_crash_and_frees_the_place(cx: &mut TestAppContext) {
    let home = paddock_testkit::tempdir();
    let (cx, _) = run(cx, begin(&[], home.path()).unwrap().unwrap());
    cx.quit();
    let next = begin(&[], home.path()).unwrap().unwrap();
    assert_eq!(next.previous_run(), PreviousRun::Clean);
}

#[gpui::test]
fn a_start_that_fails_says_why_in_a_window(cx: &mut TestAppContext) {
    let cx = start(cx, Look::new(SPEC.accent), |cx| app::failed(&SPEC, "The disk is full".into(), cx));
    cx.run_until_parked();
    let window = cx.read(|cx| windows::get("start-failed", cx)).unwrap();
    assert!(Page::new("start failed", window, &cx).shows("The disk is full"));
}

/// The program behind that window isn't set up, so nothing else may open in it.
#[gpui::test]
fn a_second_start_after_one_that_failed_opens_nothing(cx: &mut TestAppContext) {
    let home = paddock_testkit::tempdir();
    let program = begin(&[], home.path()).unwrap().unwrap();
    let (cx, heard) = run_with(cx, program, |_| Err(std::io::Error::other("The disk is full").into()));
    assert!(begin(&[], home.path()).unwrap().is_none());
    cx.run_until_parked();
    assert!(heard.borrow().is_empty());
    assert_eq!(cx.windows().len(), 1);
    let window = cx.read(|cx| windows::get("start-failed", cx)).unwrap();
    assert!(Page::new("start failed", window, &cx).shows("The disk is full"));
}

#[gpui::test]
fn only_a_program_with_an_icon_starts_hidden(cx: &mut TestAppContext) {
    let home = paddock_testkit::tempdir();
    let (cx, _) = run(cx, begin(&["--hidden"], home.path()).unwrap().unwrap());
    assert!(!cx.read(Program::starts_hidden), "nothing would show that it runs");
    let icon = Rc::<Memory>::default();
    let program = tray::Program {
        show: Box::new(show),
        quit: Box::new(windows::quit),
        act: Box::new(|_, _| {}),
        popover: None,
        seen: Box::new(|_, _| {}),
    };
    let view = TrayView::new("Idle", vec![item(QUIT_ID, "Quit")], "idle");
    cx.update(|cx| tray::start(&view, vec![], program, cx, icon.give()));
    assert!(cx.read(Program::starts_hidden));
}
