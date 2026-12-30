use gpui::test_support::{Page, start};
use gpui::theme::{Accent, Contrast, Density, Look, Scheme, Theme};
use gpui::{App, AppContext, Context, IntoElement, Render, TestAppContext, Window, div};
use paddock_desktop::app::lifecycle::PreviousRun;
use paddock_desktop::app::{self, Open, Program, Spec};
use paddock_desktop::frame::window_options;
use paddock_desktop::instance::{Asked, InstanceError};
use paddock_desktop::layout::{self, Sizes};
use paddock_desktop::settings;
use paddock_desktop::system::{self, Seen};
use paddock_desktop::tray::{self, Memory, QUIT_ID, TrayView, item};
use paddock_desktop::windows::{self, Showing};
use paddock_env::{AppDirs, AppId, MapVars, Os};
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

const SPEC: Spec = Spec {
    id: "kit-test",
    name: "Kit test",
    version: "1.2.3",
    accent: Accent::GRAPHITE,
    schemes: &["kit-test"],
};

/// The system that the programs of these tests ask.
const DARK: Seen = Seen {
    scheme: Scheme::Dark,
    contrast: Contrast::More,
};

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
fn begin(args: &[&str], home: &Path) -> gpui::Result<Option<Program>> {
    let vars = MapVars::new().with("KIT_TEST_HOME", home);
    let dirs = AppDirs::resolve(&AppId::new(SPEC.id, SPEC.name)?, Os::current(), &vars, None, true)?;
    Program::begin(&SPEC, dirs, &asked(args, home), Duration::ZERO)
}

type Heard = Rc<RefCell<Vec<Open>>>;

/// The running program. It shows its main window whenever it is asked to open something.
fn run(cx: &TestAppContext, program: Program) -> (TestAppContext, Heard) {
    run_with(cx, program, |_| Ok(None))
}

fn run_with(
    cx: &TestAppContext,
    program: Program,
    begin: impl FnOnce(&mut App) -> gpui::Result<Option<Showing>>,
) -> (TestAppContext, Heard) {
    // The second start is told from another thread.
    cx.executor().allow_parking();
    let heard = Heard::default();
    let hear = heard.clone();
    let cx = start(cx, Look::new(SPEC.accent), |cx| {
        let system = system::pretended(DARK, cx);
        let started = program.go_on(
            SPEC,
            system,
            begin,
            move |open, cx| {
                hear.borrow_mut().push(open);
                show(cx);
            },
            cx,
        );
        if let Err(e) = started {
            app::failed(&SPEC, e.to_string().into(), cx);
        }
    });
    (cx, heard)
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

#[gpui::test]
fn a_main_window_that_vanished_opens_again_with_a_second_start(cx: &mut TestAppContext) {
    let home = paddock_testkit::tempdir();
    let (cx, _) = run(cx, begin(&[], home.path()).unwrap().unwrap());
    cx.update(show);
    cx.run_until_parked();
    let main = cx.read(|cx| windows::get("main", cx)).unwrap();
    Page::new("main", main, &cx).vanish();
    assert!(cx.read(|cx| windows::get("main", cx)).is_none());
    assert!(begin(&[], home.path()).unwrap().is_none());
    cx.run_until_parked();
    assert!(cx.read(|cx| windows::get("main", cx)).is_some());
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
    let other = begin(&["--new-instance"], home.path()).unwrap().unwrap();
    assert_ne!(first.life.dir(), other.life.dir());
}

#[gpui::test]
fn a_program_that_ended_well_is_no_crash_and_frees_the_place(cx: &mut TestAppContext) {
    let home = paddock_testkit::tempdir();
    let (cx, _) = run(cx, begin(&[], home.path()).unwrap().unwrap());
    cx.quit();
    let next = begin(&[], home.path()).unwrap().unwrap();
    assert_eq!(next.life.previous_run(), PreviousRun::Clean);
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
    };
    let view = TrayView::new("Idle", vec![item(QUIT_ID, "Quit")], "idle");
    cx.update(|cx| tray::start(&view, program, cx, icon.give()));
    assert!(cx.read(Program::starts_hidden));
}
