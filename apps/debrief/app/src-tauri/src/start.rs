//! Makes the app's services and joins them: one place for the running program and for the tests.

use crate::after_first_paint::AfterFirstPaint;
use crate::app::{App, Page, Services};
use crate::app_context::AppContext;
use crate::desk::{Desk, Opening};
use crate::instance::LaunchArgs;
use crate::lifecycle::{InstanceScope, Lifecycle};
use crate::startup_timings::{Mark, StartupTimings};
use crate::windows::{Windows, MAIN};
use crate::AppState;
use std::path::PathBuf;
use std::sync::Arc;

/// What differs between the running program and a test.
pub struct Parts {
    pub context: AppContext,
    pub state: AppState,
    pub windows: Windows,
    pub lifecycle: Arc<Lifecycle>,
    pub clock: Arc<dyn crate::jobs::Clock>,
    pub timings: StartupTimings,
    pub ai: Arc<crate::ai::core::AiCore>,
    pub updates: Option<crate::updater::Source>,
    /// How long changed messages wait before they are written.
    pub save_delay: std::time::Duration,
}

/// The app with every service, not yet joined ([`join`]).
pub fn app(parts: Parts, page: Box<dyn Page>, desk: Box<dyn Desk>) -> App {
    let (ready, made) = std::sync::mpsc::channel();
    let app = App::new(page, desk, move |late| {
        let Parts {
            context,
            state,
            windows,
            lifecycle,
            clock,
            timings,
            ai,
            updates,
            save_delay,
        } = parts;
        let windows = Arc::new(windows);
        windows.kept_by(&lifecycle);
        let notes = crate::app_state::part_notes(context.data.as_deref(), &state.store_root);
        let part_notes = paddock_env::PartNotes::watch(notes, tell_when_there(late.clone(), made));
        let settings = crate::settings::build(&state, windows.clone(), lifecycle.safe_mode);
        Services {
            part_notes,
            timings,
            after_paint: Default::default(),
            background: Default::default(),
            prefs: Default::default(),
            notifier: Default::default(),
            jobs: crate::jobs::Jobs::new(clock.clone()),
            centre: crate::notification_centre::NotificationCentre::new(
                context.data.as_ref().map(|d| d.join(crate::notification_centre::FILE_NAME)),
                clock,
                save_delay,
            ),
            health: crate::health::commands::made(late.clone()),
            settings,
            symbols: Arc::new(crate::symbols::Symbols::new(context.data.as_ref().map(|d| d.join("symbols")))),
            ai: crate::ai::AiState(ai),
            video: crate::video::made(context.data.clone().ok_or(crate::app_dirs::NoFolder)),
            updates: Arc::new(crate::updater::made(updates, context.config.clone(), late.clone())),
            browser: crate::browser::BrowserState(Default::default()),
            renderers: Default::default(),
            approvals: Default::default(),
            grants: Default::default(),
            recents: crate::recent::Recents::load(context.config.as_deref()),
            single_instance: crate::instance::SingleInstance(context.single_instance),
            scopes: Default::default(),
            reports: Default::default(),
            collections: Default::default(),
            storage: Default::default(),
            context,
            state,
            windows,
            lifecycle,
        }
    });
    // conformance: dropped-error — nobody waits for the app when nothing was left behind
    let _ = ready.send(());
    app
}

/// Joins the services: who retries which job, who hears of what, which feature forgets a closed window.
pub fn join(app: &App) {
    crate::jobs::wire(app, app.state());
    crate::health::commands::wire_repairs(app, app.state());
    crate::window_scoped::install(app);
}

/// What comes before anything of Debrief is made. `Some`: this run ends here, with that exit code.
pub fn ends_before_it_starts() -> Option<i32> {
    if started_as_fake_browser(|k| std::env::var_os(k)) {
        eprintln!(
            "Debrief refuses to start as a test's fake browser ({} is set)",
            chromium_driver::FAKE_CHILD_ENV
        );
        return Some(2);
    }
    // The start-up timings count from here (rule 16).
    crate::startup_timings::process_started();
    // Debug builds only: test-run overrides (data folder, paths to open); a bad value stops here.
    if let Err(e) = crate::dev_overrides::init() {
        eprintln!("Debrief cannot start: {e}");
        return Some(2);
    }
    // `--export-diagnostics [<path.zip>] [--force]`: the problem report without the UI, then exit.
    crate::activity::report::cli::run_if_requested()
}

/// What the clean-up of unfinished files found, for the log, and for a person what Debrief has not reached for 30 days. The app is not
/// made yet when the clean-up begins; `made` says when it is.
fn tell_when_there(
    late: crate::app::LateApp,
    made: std::sync::mpsc::Receiver<()>,
) -> impl FnOnce(std::io::Result<paddock_env::LeftParts>) + Send + 'static {
    use crate::notification_centre::centre::{NewNotice, NoticeScope, NoticeSeverity, NoticeSource};
    move |left| {
        let away = left.as_ref().map_or(Vec::new(), |left| left.out_of_reach.clone());
        paddock_env::log_left_parts(left);
        let Some(first) = away.first() else { return };
        // conformance: dropped-error — the app was not made then, and the next line finds none
        let _ = made.recv();
        let Some(app) = late.app() else { return };
        let more = match away.len() {
            1 => String::new(),
            n => format!(" The log names {} more.", n - 1),
        };
        let notice = NewNotice::new(
            "part-files",
            NoticeSource::Workspace,
            NoticeSeverity::Warning,
            "The rest of an unfinished file can't be reached",
            NoticeScope::App,
        )
        .body(format!("{}{more}", first.advice()));
        crate::notification_centre::post(&app, None, notice, None);
    }
}

/// Whether this process was started as a test's fake browser (`chromium_driver::fake`): such a process must never
/// build the app or open a window on the user's desktop (Paddock rule 7), whatever binary the fake names.
fn started_as_fake_browser(var: impl Fn(&str) -> Option<std::ffi::OsString>) -> bool {
    var(chromium_driver::FAKE_CHILD_ENV).is_some()
}

/// How this run was asked to start.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Launch {
    pub paths: Vec<PathBuf>,
    pub safe_mode: bool,
    /// It joins the running instance, if there is one, instead of starting beside it.
    pub single: bool,
}

impl Launch {
    /// From the command line (`[--safe-mode] [--new-instance] [--new-window] <paths...>`), whether `DEBRIEF_SAFE_MODE`
    /// is set, and a test run's own paths, which come after the command line's.
    pub fn of(args: LaunchArgs, safe_mode_env: bool, more_paths: &[PathBuf]) -> Launch {
        let single = crate::instance::wants_single_instance(&args, safe_mode_env);
        let mut paths = args.paths;
        paths.extend(more_paths.iter().cloned());
        Launch {
            paths,
            safe_mode: args.safe_mode || safe_mode_env,
            single,
        }
    }
}

/// Starts Debrief: its services in their order and the first window, which opens `paths`. `context` says where its folders are and
/// how it was asked to start ([`AppContext::at`]).
pub fn start(
    paths: &[PathBuf],
    context: AppContext,
    updates: Option<crate::updater::Source>,
    page: Box<dyn Page>,
    desk: Box<dyn Desk>,
) -> anyhow::Result<App> {
    let timings = StartupTimings::default();
    // From the process start to here: argument parsing and whatever shows Debrief.
    timings.step("before setup");
    let diag = crate::diagnostics::load(context.config.as_deref());
    // `tracing` with CLEF to daily files; `log` records pass the activity logger (breadcrumbs, error
    // dedup) on their way to it: see `logging`.
    crate::logging::init(context.log.as_deref(), &diag.log);
    crate::activity::set_config(diag.activity);
    // Child processes' stderr and start/exit lines (for problem reports): `<logs>/children/<name>.log`.
    if let Some(dir) = &context.log {
        debrief_ipc::child_log::set_dir(crate::activity::report::children_dir(dir));
        // Old logs are removed in the background (a folder scan the first window does not need).
        let (dir, days) = (dir.clone(), diag.log.max_age_days);
        std::thread::spawn(move || crate::diagnostics::prune_old_logs(&dir, days, std::time::SystemTime::now()));
    }
    crate::lifecycle::install_panic_logging();
    timings.step("logging");
    let lifecycle = Arc::new(Lifecycle::begin_in(
        context.data.clone(),
        context.safe_mode,
        InstanceScope::of(context.single_instance),
    ));
    let previous_crash = lifecycle.previous_crash;
    let opens = crate::instance::existing(paths);
    lifecycle.expects(&opens);
    let waiting = lifecycle.waiting().len();
    timings.step("lifecycle");
    log::info!(Version = env!("CARGO_PKG_VERSION"), SafeMode = context.safe_mode, PreviousCrash = previous_crash, SingleInstance = context.single_instance; "Application starting — Debrief {}", env!("CARGO_PKG_VERSION"));

    // The store worker's libduckdb ships in the resource folder `lib/`.
    let state = AppState::new(
        context.config.as_ref().map(|d| d.join("profiles")),
        context.data.clone(),
        context.resources.as_ref().map(|d| d.join("lib")),
        context.data.as_ref().map(|d| d.join("plugins")),
        context.safe_mode,
    )?;
    timings.step("app state");
    if let Some(problem) = state.plugins.problem() {
        log::error!("Plugins are unavailable: {problem}");
    }
    // Plugin processes start in the background at once: the stored settings (applied in the background too) talk to
    // them, and the first import does not wait for one.
    state.plugins.warm_up();
    // Scratch stores no window or session will use again (left by a crash) are removed in the background. Nobody waits for it: what
    // it has not removed when Debrief quits, the next start removes.
    crate::storage::clean_stores_at_start(context.config.clone(), &state.store_root, &lifecycle);
    timings.step("plugins warm-up and sweep");
    let windows = Windows::new(state.factory());
    // The startup window opens the paths given on the command line.
    windows.get_or_create(MAIN)?.queue(opens);
    let ai = crate::ai::core_of(&context);
    let stores = state.stores.clone();
    let app = app(
        Parts {
            context,
            state,
            windows,
            lifecycle,
            clock: Arc::new(crate::jobs::SystemClock),
            timings,
            ai,
            updates,
            save_delay: crate::notification_centre::SAVE_DELAY,
        },
        page,
        desk,
    );
    let step = |name: &'static str| app.state::<StartupTimings>().step(name);
    // The store worker starts in the background once the main window painted (its start would compete with the
    // window's), so the first query does not wait for it.
    let after_paint = app.state::<AfterFirstPaint>();
    after_paint.later("store-worker", move || stores.warm_up());
    crate::after_first_paint::arm_fallback(&app);
    join(&app);
    step("services");
    crate::performance::attach_notifications(&app);
    crate::health::commands::init(&app);
    step("health");

    // ---- settings ----
    crate::settings::init(&app);
    crate::symbols::init(&app);
    crate::plugin_packages::init(&app);
    crate::window_prefs::register(&app)?;
    crate::updater::init(&app);
    step("settings");
    crate::ai::init(&app);
    step("ai");
    crate::share::init_bundles_root(&app);
    crate::browser::init(&app);
    step("browser");
    crate::config_store::tell_troubles(&app);
    crate::snapshots::prune_on_startup(&app);
    step("snapshots");

    // ---- background work, tray and the first window ----
    let handle = app.clone();
    app.state::<crate::background::BackgroundTasks>().subscribe(move |tasks| {
        let _ = handle.emit(crate::background::TASKS_EVENT, tasks);
    });
    // The tray icon is not needed for the first window: it is created after the first paint, unless Debrief starts in
    // the tray (then it is the only way back to the window).
    let start_minimized = app.state::<crate::window_prefs::SharedPrefs>().get().start_minimized;
    if start_minimized {
        app.desk().make_tray();
    } else {
        let handle = app.clone();
        after_paint.later("tray", move || handle.desk().make_tray());
    }
    step("tray");
    let in_tray = starts_hidden(start_minimized, app.desk().has_tray());
    // Hidden, it is made all the same: the files of the command line and the last session wait in it.
    app.desk()
        .open(MAIN, if in_tray { Opening::Hidden } else { Opening::Shown })
        .map_err(|e| anyhow::anyhow!("could not open the main window: {e}"))?;
    crate::startup_timings::mark(&app, Mark::WindowCreated);
    step("window");
    session_notices(&app, previous_crash, waiting, app.state::<AppContext>().safe_mode);
    if previous_crash {
        crate::notify::notify(
            &app,
            crate::notify::NotificationKind::CrashDetected,
            !in_tray,
            "Debrief did not close properly",
            "Open Debrief to restore your last session.",
        );
    }
    step("notices");
    crate::startup_timings::mark(&app, Mark::SetupDone);
    Ok(app)
}

/// Whether the first window stays hidden. Without a tray icon it is shown, because there would be no way back to it.
fn starts_hidden(start_minimized: bool, tray_available: bool) -> bool {
    start_minimized && tray_available
}

/// A recovered crash, sessions that wait to be restored and safe mode are app messages in the notification centre (the lifecycle
/// banner offers the restore itself).
pub(crate) fn session_notices(app: &App, previous_crash: bool, waiting: usize, safe_mode: bool) {
    use crate::notification_centre::centre::{NewNotice, NoticeScope, NoticeSeverity, NoticeSource};
    if previous_crash {
        let n = NewNotice::new(
            format!("session:crash:{}", crate::activity::session_id()),
            NoticeSource::Session,
            NoticeSeverity::Warning,
            "Debrief did not close properly",
            NoticeScope::App,
        )
        .body("Your last session can be restored; jobs that were running are listed as interrupted, with Retry.");
        crate::notification_centre::post(app, None, n, None);
    } else if waiting > 0 {
        let n = NewNotice::new(
            format!("session:waiting:{}", crate::activity::session_id()),
            NoticeSource::Session,
            NoticeSeverity::Warning,
            "Work from an earlier session was not restored",
            NoticeScope::App,
        )
        .body("Debrief kept it. Restore it, or dismiss it if you do not need it any more.");
        crate::notification_centre::post(app, None, n, None);
    }
    if safe_mode {
        let n = NewNotice::new(
            format!("session:safe:{}", crate::activity::session_id()),
            NoticeSource::Session,
            NoticeSeverity::Info,
            "Debrief runs in safe mode",
            NoticeScope::App,
        )
        .body("Plugins and the AI are off for this run. Restart Debrief normally to turn them on again.");
        crate::notification_centre::post(app, None, n, None);
    }
}

/// The program is asked to end with `code`: windows that close now keep their sessions, and an exit that stalls is ended.
pub fn stops(app: &App, code: i32) {
    log::info!(Code = code; "Exit requested");
    app.state::<Windows>().set_exiting();
    crate::lifecycle::arm_exit_watchdog(app, code);
}

/// The last thing the program does. It may hand over to the update installer, which ends the process on Windows.
pub fn stopped(app: &App) {
    log::info!("Exit: tearing down");
    crate::lifecycle::exit_teardown(app);
    log::info!("Application is shutting down");
    crate::updater::on_exit(app);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_window::Screen;

    #[test]
    fn a_hidden_start_without_a_tray_shows_the_window() {
        for (start_minimized, tray, hidden) in [
            (true, true, true),
            (true, false, false),
            (false, true, false),
            (false, false, false),
        ] {
            assert_eq!(
                starts_hidden(start_minimized, tray),
                hidden,
                "minimized {start_minimized}, tray {tray}"
            );
        }
    }

    /// Regression: a fake browser that named the app binary instead of the lib test binary started the whole app (a
    /// window on the user's desktop and every plugin process). The start now stops before anything is built.
    #[test]
    fn the_app_refuses_to_start_as_a_fake_browser() {
        let set = |k: &str| (k == chromium_driver::FAKE_CHILD_ENV).then(|| "1".into());
        assert!(started_as_fake_browser(set));
        assert!(!started_as_fake_browser(|_| None));
    }

    #[test]
    fn a_safe_mode_run_stands_beside_the_running_one() {
        let args = |line: &str| crate::instance::parse_args(line.split_whitespace().map(String::from), None);
        let of = |line, env| {
            let l = Launch::of(args(line), env, &["/more.log".into()]);
            (l.paths.len(), l.safe_mode, l.single)
        };
        assert_eq!(of("/a.log", false), (2, false, true));
        assert_eq!(of("--safe-mode /a.log", false), (2, true, false));
        assert_eq!(of("", true), (1, true, false));
        assert_eq!(of("--new-instance", false), (1, false, false));
    }

    /// A start in folders of its own under `dir`, in safe mode: no plugin, no AI, and nothing of the machine is asked.
    fn started(dir: &std::path::Path, paths: Vec<PathBuf>, single: bool) -> (App, Screen) {
        let launch = Launch {
            paths,
            safe_mode: true,
            single,
        };
        let context = AppContext::at(Some(dir), None, &launch).unwrap();
        let screen = Screen::default();
        let app = start(&launch.paths, context, None, Box::new(screen.clone()), Box::new(screen.clone()));
        (app.unwrap(), screen)
    }

    fn titles(app: &App) -> Vec<String> {
        let centre = app.state::<crate::notification_centre::NotificationCentre>();
        centre.snapshot(MAIN).notices.into_iter().map(|n| n.title).collect()
    }

    fn project(store: &std::path::Path) -> debrief_core::project::ProjectFile {
        debrief_core::project::ProjectFile {
            version: 1,
            name: "saved".into(),
            profile: "name = 'x'".into(),
            store: Some(store.to_string_lossy().into_owned()),
            ..Default::default()
        }
    }

    /// A note as a killed Debrief leaves it, and the file it names.
    fn left_behind(root: &std::path::Path, part: &std::path::Path) -> PathBuf {
        let notes = crate::app_dirs::under(root, crate::app_dirs::AppDir::Data).join(debrief_core::overwrite::PART_NOTES);
        std::fs::create_dir_all(&notes).unwrap();
        let note = notes.join("left.note");
        std::fs::write(&note, part.to_str().unwrap()).unwrap();
        note
    }

    #[test]
    fn a_start_removes_the_unfinished_file_of_an_earlier_one() {
        paddock_testkit::only_on_ci!("starts the app, which cleans up its folders");
        let dir = crate::test_support::TempDir::new("start-part");
        let part = dir.0.join("events.csv.1.part");
        std::fs::write(&part, "half of").unwrap();
        let note = left_behind(&dir.0, &part);
        let (app, _) = started(&dir.0, Vec::new(), false);
        paddock_testkit::wait_until("the unfinished file and its note to go", || {
            crate::test_support::is_gone(&part) && crate::test_support::is_gone(&note)
        });
        stopped(&app);
    }

    #[test]
    fn a_start_removes_the_unfinished_file_of_an_earlier_one_as_it_was() {
        paddock_testkit::only_on_ci!("starts the app, which cleans up its folders");
        let dir = crate::test_support::TempDir::new("start-part");
        let part = dir.0.join("events.csv.1.part");
        std::fs::write(&part, "half of").unwrap();
        let note = left_behind(&dir.0, &part);
        let (app, _) = started(&dir.0, Vec::new(), false);
        paddock_testkit::wait_until("the unfinished file and its note to go", || {
            !part.try_exists().unwrap() && !note.try_exists().unwrap()
        });
        stopped(&app);
    }

    #[test]
    fn a_start_names_an_unfinished_file_that_nobody_reached_for_a_month() {
        paddock_testkit::only_on_ci!("starts the app, which cleans up its folders");
        let dir = crate::test_support::TempDir::new("start-away");
        let note = left_behind(&dir.0, &dir.0.join("drive").join("events.csv.1.part"));
        let old = std::time::SystemTime::now() - std::time::Duration::new(31 * 24 * 3600, 0);
        std::fs::File::options().write(true).open(&note).unwrap().set_modified(old).unwrap();
        let (app, _) = started(&dir.0, Vec::new(), false);
        paddock_testkit::wait_until("the message", || {
            titles(&app).contains(&"The rest of an unfinished file can't be reached".to_string())
        });
        assert!(note.try_exists().unwrap());
        stopped(&app);
    }

    #[test]
    fn a_start_opens_the_window_with_its_files_and_an_end_clears_the_marker() {
        paddock_testkit::only_on_ci!("starts the app, which cleans up its folders");
        let dir = crate::test_support::TempDir::new("start");
        let log_file = dir.0.join("a.log");
        std::fs::write(&log_file, "x").unwrap();
        let (app, _) = started(&dir.0, vec![log_file.clone(), dir.0.join("not-there.log")], false);
        let data = app.state::<AppContext>().data.clone().unwrap();
        assert!(app.desk().look(MAIN).is_some_and(|l| l.visible));
        assert!(!app.desk().has_tray(), "the tray waits for the first paint");
        let queued = app.state::<Windows>().get(MAIN).unwrap().take_pending();
        assert_eq!(queued, crate::instance::existing(&[log_file]), "only what is there");
        assert_eq!(titles(&app), ["Debrief runs in safe mode"]);
        let report = app.state::<StartupTimings>().report();
        for mark in [Mark::WindowCreated, Mark::SetupDone] {
            assert!(report.marks.iter().any(|m| m.mark == mark), "{report:?}");
        }
        let marker = data
            .join("instances")
            .join(std::process::id().to_string())
            .join(crate::lifecycle::MARKER);
        assert!(marker.exists(), "this run is known while it lasts");
        crate::window_manager::painted(&app, MAIN);
        assert!(paddock_testkit::poll_for(paddock_testkit::HANG_GUARD, || app.desk().has_tray().then_some(())).is_some());
        stopped(&app);
        assert!(!marker.exists(), "a run that ended well leaves no marker");
    }

    /// The window is made and only not shown: what waits in it is there when the tray or a second launch shows it.
    #[test]
    fn a_start_in_the_tray_keeps_the_window_with_its_files() {
        paddock_testkit::only_on_ci!("starts the app, which cleans up its folders");
        let dir = crate::test_support::TempDir::new("start-hidden");
        let log_file = dir.0.join("a.log");
        std::fs::write(&log_file, "x").unwrap();
        let config = crate::app_dirs::under(&dir.0, crate::app_dirs::AppDir::Config);
        std::fs::create_dir_all(&config).unwrap();
        let stored = serde_json::json!({ "version": 1, "sections": { crate::window_prefs::WINDOW_SECTION: { "startMinimized": true } } });
        std::fs::write(config.join("settings.json"), stored.to_string()).unwrap();
        let (app, _) = started(&dir.0, vec![log_file.clone()], false);
        assert!(app.desk().has_tray(), "the way back to the window");
        assert_eq!(app.desk().look(MAIN), Some(crate::desk::Look::default()), "there, not seen");
        crate::instance::open_files(&app, Vec::new(), false);
        assert_eq!(app.desk().windows(), [MAIN], "a second launch shows it and opens no other");
        assert!(app.desk().look(MAIN).is_some_and(|l| l.visible));
        let queued = app.state::<Windows>().get(MAIN).unwrap().take_pending();
        assert_eq!(queued, crate::instance::existing(&[log_file]));
        stopped(&app);
    }

    /// The person loses no work: the session of the run that crashed is offered with its store, and only what nobody needs goes.
    #[test]
    fn a_start_after_a_crash_offers_the_session_and_keeps_its_store() {
        paddock_testkit::only_on_ci!("starts the app, which cleans up its folders");
        let dir = crate::test_support::TempDir::new("start-crash");
        let data = crate::app_dirs::under(&dir.0, crate::app_dirs::AppDir::Data);
        let [store, left] = ["main-4294967294-1", "w-6-4294967294-1"].map(|name| data.join("stores").join(name));
        for folder in [&store, &left] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("data.duckdb"), "events").unwrap();
        }
        crate::lifecycle::SessionStore::new(data.clone())
            .save(MAIN, &project(&store))
            .unwrap();
        std::fs::write(
            data.join(crate::lifecycle::MARKER),
            r#"{"version":1,"pid":4000000000,"startedAt":1}"#,
        )
        .unwrap();
        let (app, _) = started(&dir.0, Vec::new(), true);
        assert!(
            titles(&app).contains(&"Debrief did not close properly".to_string()),
            "{:?}",
            titles(&app)
        );
        let offered = app.state::<Lifecycle>().session_path(MAIN).expect("a session to restore");
        let offered = debrief_core::project::ProjectFile::load(&offered).unwrap();
        assert_eq!(offered.store.as_deref().map(std::path::Path::new), Some(store.as_path()));
        paddock_testkit::wait_until("the store that nobody needs to go", || crate::test_support::is_gone(&left));
        assert!(store.join("data.duckdb").try_exists().unwrap());
        stopped(&app);
    }

    /// The system ends Debrief (a log-off, a restart): its windows close after [`stops`], and each keeps its session.
    #[test]
    fn windows_that_close_after_the_system_asked_to_end_keep_their_sessions() {
        paddock_testkit::only_on_ci!("starts the app, which cleans up its folders");
        let dir = crate::test_support::TempDir::new("start-stops");
        let (app, _) = started(&dir.0, Vec::new(), true);
        let data = app.state::<AppContext>().data.clone().unwrap();
        let saved = crate::lifecycle::SessionStore::new(data).save(MAIN, &project(&dir.0)).unwrap();
        stops(&app, 0);
        crate::window_manager::destroyed(&app, MAIN);
        stopped(&app);
        assert!(saved.try_exists().unwrap());
    }

    /// The sessions name these stores. One window closes before the end, the other is still there.
    #[test]
    fn an_end_closes_the_stores_of_the_windows_and_keeps_their_folders() {
        let app = crate::test_support::test_app(None);
        let windows = ["main", "w-2"].map(|label| app.state::<Windows>().get_or_create(label).unwrap());
        let folders = windows.each_ref().map(|w| w.engine.store().unwrap().store_dir());
        stops(&app, 0);
        crate::window_manager::destroyed(&app, "w-2");
        stopped(&app);
        for (window, folder) in windows.iter().zip(folders) {
            assert!(window.engine.opened().is_none(), "{} is closed", window.label());
            assert!(folder.try_exists().unwrap(), "{} is kept", folder.display());
        }
    }

    /// The started app is joined: what a job does reaches the windows.
    #[test]
    fn a_window_hears_of_the_jobs_of_a_started_app() {
        paddock_testkit::only_on_ci!("starts the app, which cleans up its folders");
        let dir = crate::test_support::TempDir::new("start-joined");
        let (app, screen) = started(&dir.0, Vec::new(), false);
        let (heard, jobs) = std::sync::mpsc::channel();
        screen.listen(Some(MAIN), crate::jobs::JOBS_EVENT, move |_| {
            let _ = heard.send(());
        });
        let spec = crate::jobs::JobSpec::new(crate::jobs::JobKind::Export, "Export").window(MAIN);
        crate::jobs::spawn(&app, spec, crate::jobs::Controls::cancel(|| ()), |_: &crate::jobs::JobCtx| {
            Ok::<_, String>(crate::jobs::Done::new(()))
        })
        .unwrap();
        paddock_testkit::recv("the window to hear of the job", &jobs);
        stopped(&app);
    }

    /// The writer would wait an hour here, so only the end of the program can have written the message.
    #[test]
    fn an_end_writes_the_newest_messages() {
        let dir = crate::test_support::TempDir::new("start-messages");
        let app = crate::test_support::test_app_with(None, |parts| {
            parts.context.data = Some(dir.0.clone());
            parts.save_delay = std::time::Duration::from_secs(3600);
        });
        session_notices(&app, true, 1, false);
        let file = dir.0.join(crate::notification_centre::FILE_NAME);
        assert!(!file.try_exists().unwrap());
        stopped(&app);
        // The end waits two seconds for it, a slow disk may take longer.
        paddock_testkit::wait_until("the message to be written", || {
            std::fs::read_to_string(&file).is_ok_and(|text| text.contains("Debrief did not close properly"))
        });
    }
}
