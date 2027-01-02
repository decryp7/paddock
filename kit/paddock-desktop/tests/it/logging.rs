//! What the person chose about the log. Only one log can run in a process, so each test here has its own.

use crate::app::{Framed, SPEC, begin, dirs, page, run_with, start_messages};
use futures::FutureExt;
use gpui::test_support::start;
use gpui::theme::Look;
use gpui::{AppContext, TestAppContext};
use paddock_desktop::app::start_log;
use paddock_desktop::frame::window_options;
use paddock_desktop::{logging, settings, windows};
use paddock_log::{FakeClock, LogConfig, Logging};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

#[gpui::test]
fn how_much_is_written_changes_at_once_and_stays(cx: &mut TestAppContext) {
    let home = paddock_testkit::tempdir();
    let (app, dirs) = dirs(home.path());
    dirs.ensure().unwrap();
    let log = start_log(&SPEC, &app, &dirs).unwrap();
    let mut program = begin(&[], home.path()).unwrap().unwrap();
    program.log = Some(log.clone());
    let cx = start(cx, Look::new(SPEC.accent), move |cx| {
        cx.set_global(program);
        let all = settings::open(cx);
        all.register(logging::section(Some("So does the agent."), cx)).unwrap();
        settings::start(Arc::new(all), |_| {}, cx);
    });
    cx.run_until_parked();
    let about = cx.read(|cx| settings::get(cx).unwrap().sections()[0].description.clone());
    assert!(about.ends_with("File contents are never logged. So does the agent."), "{about}");
    // The words of the levels are those of the file.
    let level = || json!(log.level());
    assert_eq!(level(), json!("info"));
    let change = cx.update(|cx| settings::change(logging::SECTION, json!({"level": "debug", "keepFiles": 3}), cx));
    cx.run_until_parked();
    change.now_or_never().unwrap().unwrap();
    assert_eq!(level(), json!("debug"));
    // What the next start reads.
    let kept = paddock_diag::logging::stored(&dirs.config().join("settings.json"));
    assert_eq!((json!(kept.level), kept.keep_files), (json!("debug"), 3));
}

#[test]
fn a_start_takes_what_was_chosen() {
    let home = paddock_testkit::tempdir();
    let (app, dirs) = dirs(home.path());
    dirs.ensure().unwrap();
    let all = settings::store::Settings::open(dirs.config().join("settings.json"));
    all.register(Arc::new(paddock_diag::logging::schema())).unwrap();
    all.set(logging::SECTION, &json!({"level": "warn"})).unwrap();
    drop(all);
    let log = start_log(&SPEC, &app, &dirs).unwrap();
    assert_eq!(json!(log.level()), json!("warn"));
}

#[gpui::test]
fn a_log_that_cannot_be_written_is_told_until_it_can(cx: &mut TestAppContext) {
    let home = paddock_testkit::tempdir();
    let (app, dirs) = dirs(home.path());
    dirs.ensure().unwrap();
    // A file stands where the folder should be.
    let folder = home.path().join("in-the-way");
    std::fs::write(&folder, "").unwrap();
    let clock = Arc::new(FakeClock::at_wall_ms(0));
    let config = LogConfig::new(&app, "app", SPEC.version)
        .with_log_dir(&folder)
        .with_clock(clock.clone());
    let log = Logging::new(config).install().unwrap();
    log::info!("This line is lost.");
    let mut program = begin(&[], home.path()).unwrap().unwrap();
    program.log = Some(log);
    let (cx, _) = run_with(cx, program, |cx| {
        start_messages(cx);
        drop(windows::show("main", window_options(), cx, |_, cx| cx.new(|_| Framed)));
        Ok(None)
    });
    let main = page("main", &cx).unwrap();
    main.resize(900.0, 700.0);
    let title = "The log can't be written";
    assert!(main.shows(title));
    std::fs::remove_file(&folder).unwrap();
    clock.advance(Duration::from_secs(60));
    log::info!("This line is there.");
    cx.executor().advance_clock(Duration::from_secs(61));
    cx.run_until_parked();
    assert!(!main.shows(title));
}
