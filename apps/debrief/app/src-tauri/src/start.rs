//! Makes the app's services and joins them: one place for the running program and for the tests.

use crate::after_first_paint::AfterFirstPaint;
use crate::app::{App, Page, Services};
use crate::app_context::AppContext;
use crate::desk::{Desk, Opening, System};
use crate::lifecycle::{InstanceScope, Lifecycle};
use crate::settings::{Settings, Store};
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
pub fn app(parts: Parts, page: Box<dyn Page>, desk: Desk, system: Box<dyn System>) -> App {
    let (ready, made) = std::sync::mpsc::channel();
    let app = App::new(page, desk, system, move |late| {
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
        Services {
            part_notes,
            timings,
            after_paint: Default::default(),
            background: Default::default(),
            prefs: state.settings.prefs.clone(),
            notifier: Default::default(),
            jobs: crate::jobs::Jobs::new(clock.clone()),
            centre: crate::notification_centre::NotificationCentre::new(
                context.data.as_ref().map(|d| d.join(crate::notification_centre::FILE_NAME)),
                clock,
                save_delay,
            ),
            health: crate::health::commands::made(late.clone()),
            settings: state.settings.clone(),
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

/// Starts Debrief: its services in their order and the first window, which opens `paths`. `context` says where its folders are and
/// how it was asked to start ([`AppContext::at`]). Debrief adds its sections to `settings`.
pub fn start(
    paths: &[PathBuf],
    context: AppContext,
    settings: Arc<Settings>,
    updates: Option<crate::updater::Source>,
    page: Box<dyn Page>,
    desk: Desk,
    system: Box<dyn System>,
) -> anyhow::Result<App> {
    let timings = StartupTimings::default();
    // From the process start to here: argument parsing and whatever shows Debrief.
    timings.step("before setup");
    let settings = Arc::new(Store::new(settings)?);
    // Child processes' stderr and start/exit lines (for problem reports): `<logs>/children/<name>.log`.
    if let Some(dir) = &context.log {
        debrief_ipc::child_log::set_dir(crate::activity::report::children_dir(dir));
    }
    let lifecycle = Arc::new(Lifecycle::begin_in(
        context.data.clone(),
        context.safe_mode,
        InstanceScope::of(context.single_instance),
    ));
    let previous_crash = lifecycle.previous_crash;
    let opens = crate::instance::existing(paths);
    let not_opened = lifecycle.listed().map_or(0, |listed| listed.len()); // why not is in the log
    timings.step("lifecycle");
    log::info!(Version = env!("CARGO_PKG_VERSION"), SafeMode = context.safe_mode, PreviousCrash = previous_crash, SingleInstance = context.single_instance; "Application starting — Debrief {}", env!("CARGO_PKG_VERSION"));

    // The store worker's libduckdb ships in the resource folder `lib/`.
    let state = AppState::new(
        context.config.as_ref().map(|d| d.join("profiles")),
        context.data.clone(),
        context.resources.as_ref().map(|d| d.join("lib")),
        context.data.as_ref().map(|d| d.join("plugins")),
        context.safe_mode,
        settings,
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
        system,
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
    crate::plugin_packages::init(&app);
    crate::symbols::init(&app);
    crate::updater::init(&app);
    step("settings");
    crate::ai::init(&app);
    step("ai");
    crate::share::init_bundles_root(&app);
    crate::browser::init(&app);
    step("browser");
    crate::settings::init(&app);
    step("plugin settings");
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
    let wants_tray = app.state::<AppContext>().hidden || app.state::<crate::window_prefs::SharedPrefs>().get().start_minimized;
    if wants_tray {
        app.system().make_tray();
    } else {
        let handle = app.clone();
        after_paint.later("tray", move || handle.system().make_tray());
    }
    step("tray");
    let in_tray = starts_hidden(wants_tray, app.system().has_tray());
    // Hidden, it is made all the same: the files of the command line and the last session wait in it. This order too only waits for the
    // window's thread. Whoever calls `start` there takes it out of the queue before going on, and gives the kit the window.
    app.desk()
        .open(MAIN, if in_tray { Opening::Hidden } else { Opening::Shown })
        .map_err(|e| anyhow::anyhow!("could not open the main window: {e}"))?;
    crate::startup_timings::mark(&app, Mark::WindowCreated);
    step("window");
    crate::lifecycle::open_last(&app, if in_tray { Opening::Hidden } else { Opening::Shown });
    step("last session");
    session_notices(&app, previous_crash, not_opened, app.state::<AppContext>().safe_mode);
    if previous_crash {
        crate::notify::notify(
            &app,
            crate::notify::NotificationKind::CrashDetected,
            !in_tray,
            CUT_OFF,
            "Your work opens again as it was saved last.",
        );
    }
    step("notices");
    crate::startup_timings::mark(&app, Mark::SetupDone);
    Ok(app)
}

/// Debrief's own mark was still there. That is no crash for certain: a computer that shuts down may not wait until Debrief is done.
pub(crate) const CUT_OFF: &str = "Debrief ended before it was done";

/// Whether the first window stays hidden: at login, or because the person wants it so. Without a tray icon it is shown, because there would be no way back to it.
fn starts_hidden(wants_tray: bool, tray_available: bool) -> bool {
    wants_tray && tray_available
}

/// A crash, sessions that were not opened and safe mode are app messages in the notification centre.
pub(crate) fn session_notices(app: &App, previous_crash: bool, not_opened: usize, safe_mode: bool) {
    use crate::notification_centre::centre::{NewNotice, NoticeScope, NoticeSeverity, NoticeSource};
    // A message of this run is another one than that of the last. Whatever starts Debrief has made its log before.
    let run = crate::logging::session_id().unwrap_or_default();
    if previous_crash {
        let n = NewNotice::new(
            format!("session:crash:{}", run),
            NoticeSource::Session,
            NoticeSeverity::Warning,
            CUT_OFF,
            NoticeScope::App,
        )
        .body("A computer that shuts down can cause this too. Debrief opens your work as it was saved last; jobs that were running are listed as interrupted, with Retry.");
        crate::notification_centre::post(app, None, n, None);
    } else if not_opened > 0 {
        let n = NewNotice::new(
            format!("session:not-opened:{}", run),
            NoticeSource::Session,
            NoticeSeverity::Warning,
            "Work from an earlier session was not opened",
            NoticeScope::App,
        )
        .body("Debrief kept it. Home lists it with the reason: open it there, or remove it if you do not need it any more.");
        crate::notification_centre::post(app, None, n, None);
    }
    if safe_mode {
        let n = NewNotice::new(
            format!("session:safe:{}", run),
            NoticeSource::Session,
            NoticeSeverity::Info,
            "Debrief runs in safe mode",
            NoticeScope::App,
        )
        .body("Plugins and the AI are off for this run. Restart Debrief normally to turn them on again.");
        crate::notification_centre::post(app, None, n, None);
    }
}

/// The program ends for certain: windows that close now keep their sessions.
pub fn stops(app: &App) {
    log::info!("Exit requested");
    app.state::<Windows>().set_exiting();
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

    /// A start in folders of its own under `dir`, in safe mode: no plugin, no AI, and nothing of the machine is asked.
    fn started(dir: &std::path::Path, paths: Vec<PathBuf>, single: bool) -> (App, Screen) {
        let context = AppContext {
            safe_mode: true,
            single_instance: single,
            ..AppContext::below(dir)
        };
        let (screen, desk) = Screen::with_desk();
        let config = crate::app_dirs::under(dir, crate::app_dirs::AppDir::Config);
        let settings = Arc::new(Settings::open(config.join(paddock_settings::FILE_NAME)));
        let app = start(
            &paths,
            context,
            settings,
            None,
            Box::new(screen.clone()),
            desk,
            Box::new(screen.clone()),
        );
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
        assert!(!app.system().has_tray(), "the tray waits for the first paint");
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
        assert!(paddock_testkit::poll_for(paddock_testkit::HANG_GUARD, || app.system().has_tray().then_some(())).is_some());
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
        assert!(app.system().has_tray(), "the way back to the window");
        assert_eq!(app.desk().look(MAIN), Some(crate::desk::Look::default()), "there, not seen");
        crate::instance::open_files(&app, Vec::new(), false);
        assert_eq!(app.desk().windows(), [MAIN], "a second launch shows it and opens no other");
        assert!(app.desk().look(MAIN).is_some_and(|l| l.visible));
        let queued = app.state::<Windows>().get(MAIN).unwrap().take_pending();
        assert_eq!(queued, crate::instance::existing(&[log_file]));
        stopped(&app);
    }

    /// The person loses no work: the session of the run that crashed keeps its store, and only what nobody needs goes. This start is in safe
    /// mode, so the session is listed and not opened.
    #[test]
    fn a_start_after_a_crash_keeps_the_session_and_its_store() {
        paddock_testkit::only_on_ci!("starts the app, which cleans up its folders");
        let dir = crate::test_support::TempDir::new("start-crash");
        let data = crate::app_dirs::under(&dir.0, crate::app_dirs::AppDir::Data);
        let [store, left] = ["main-4294967294-1", "w-6-4294967294-1"].map(|name| data.join("stores").join(name));
        for folder in [&store, &left] {
            std::fs::create_dir_all(folder).unwrap();
            std::fs::write(folder.join("data.duckdb"), "events").unwrap();
        }
        let (number, _) = crate::lifecycle::SessionStore::new(data.clone())
            .save_new(&project(&store))
            .unwrap();
        std::fs::write(
            data.join(crate::lifecycle::MARKER),
            r#"{"version":1,"pid":4000000000,"startedAt":1}"#,
        )
        .unwrap();
        let (app, _) = started(&dir.0, Vec::new(), true);
        assert!(titles(&app).contains(&CUT_OFF.to_string()), "{:?}", titles(&app));
        let listed = app.state::<Lifecycle>().listed().unwrap();
        assert_eq!(listed.iter().map(|(n, _)| *n).collect::<Vec<_>>(), [number]);
        paddock_testkit::wait_until("the store that nobody needs to go", || !left.try_exists().unwrap());
        assert!(store.join("data.duckdb").try_exists().unwrap());
        stopped(&app);
    }

    /// The system ends Debrief (a log-off, a restart): its windows close after [`stops`], and each keeps its session.
    #[test]
    fn windows_that_close_after_the_system_asked_to_end_keep_their_sessions() {
        paddock_testkit::only_on_ci!("starts the app, which cleans up its folders");
        let dir = crate::test_support::TempDir::new("start-stops");
        let (app, screen) = started(&dir.0, Vec::new(), true);
        let life = app.state::<Lifecycle>();
        life.save_session(MAIN, &project(&dir.0), crate::lifecycle::Holds::Work).unwrap();
        let saved = crate::lifecycle::keep::tests::file_of(life, MAIN).unwrap();
        stops(&app);
        screen.gone(&app, MAIN, crate::desk::Gone::Closed);
        stopped(&app);
        assert!(saved.try_exists().unwrap());
    }

    /// The sessions name these stores. One window closes before the end, the other is still there.
    #[test]
    fn an_end_closes_the_stores_of_the_windows_and_keeps_their_folders() {
        let app = crate::test_support::test_app(None);
        let windows = ["main", "w-2"].map(|label| app.state::<Windows>().get_or_create(label).unwrap());
        crate::test_support::window(&app, "w-2");
        let folders = windows.each_ref().map(|w| w.engine.store().unwrap().store_dir());
        stops(&app);
        app.screen().gone(&app, "w-2", crate::desk::Gone::Closed);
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
            std::fs::read_to_string(&file).is_ok_and(|text| text.contains(CUT_OFF))
        });
    }
}
