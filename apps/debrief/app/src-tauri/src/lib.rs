//! Debrief's application layer: what its commands do, for whoever shows Debrief. The names and payloads of what the
//! window asks and hears are in each module.
//!
//! - [`start`] makes the app and ends it; [`app::App`] is the handle that every function gets: the services, and the way
//!   out for messages. [`desk::Desk`] is the little that is asked of the windows themselves.
//! - **What a window can ask for** is an async function of its module. One that works on a window's workspace takes
//!   [`windows::CurrentWindow`]; one that needs a service takes it as `&T` or takes the app.
//! - **Per-window state**: a field of [`windows::WindowState`] (created by [`app_state::AppState::new_window`], dropped when
//!   the window is destroyed).
//! - **App-wide state**: a field of [`app::Services`].
//! - **Background work** the user can see and stop: [`background::BackgroundTasks`] when it runs until stopped; work that
//!   ends is a job ([`jobs::run`]), listed with progress, Cancel and Retry.
//! - **Settings sections**: `settings::register(...)` in [`start::start`].
//! - **Messages to one window**: [`windows::emit_to_window`]; never `emit` window-specific messages to all.

// GPUI's macros write `::gpui::...` and find only a crate of that name.
extern crate paddock_kit as gpui;

pub mod activity;
pub mod after_first_paint;
pub mod agent_commands;
pub mod ai;
pub mod app;
pub mod app_context;
pub mod app_dirs;
pub mod app_state;
pub mod background;
pub mod browser;
pub mod builtin_sections;
pub mod config_diff;
pub mod config_store;
pub mod demo;
pub mod desk;
pub mod diagnostics;
pub mod dialog_contracts;
pub mod dialog_placement;
pub mod dialog_windows;
pub mod drag_ghost;
pub mod dumps;
pub mod encodings;
pub mod engine;
pub mod engine_errors;
pub mod error;
pub mod file_commands;
pub mod health;
pub mod insights;
pub mod instance;
pub mod investigate;
pub mod jobs;
pub mod legal;
pub mod lifecycle;
pub mod live;
pub mod logging;
pub mod menu;
pub mod names;
pub mod notes;
pub mod notification_centre;
pub mod notify;
pub mod opener;
pub mod ordering;
pub mod pages;
pub mod panel_windows;
pub mod parsers;
pub mod paste;
pub mod paths;
pub mod performance;
pub mod plugin_config;
pub mod plugin_packages;
pub mod pointer;
pub mod profile;
pub mod profiling;
pub mod query_cancel;
pub mod recent;
pub mod redacted_copy;
pub mod runtime;
pub mod search_everything;
pub mod services;
pub mod settings;
pub mod share;
pub mod skew_commands;
pub mod smart_search;
pub mod snapshots;
pub mod start;
pub mod startup_timings;
pub mod startup_watchdog;
pub mod storage;
pub mod store_pane;
pub mod symbols;
pub mod sync;
pub mod system;
pub mod tools;
pub mod tray;
pub mod updater;
pub mod video;
pub mod watched;
pub mod window;
pub mod window_capture;
pub mod window_manager;
pub mod window_prefs;
pub mod window_scoped;
pub mod windows;
pub mod workspace_commands;

#[cfg(test)]
mod ask;
#[cfg(test)]
mod test_window;

pub(crate) use app_state::AppState;

pub(crate) use error::{CmdError, CmdResult, ErrorCode};

pub(crate) fn err(e: impl std::fmt::Display) -> String {
    format!("{e:#}")
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use crate::app::App;
    use crate::app_state::Chosen;
    use std::path::{Path, PathBuf};

    /// An older file that is about to be replaced. A second name keeps hold of it, so a program that writes over it, instead of putting
    /// a whole new file in its place, is seen: a crash halfway would leave neither.
    pub struct Older {
        beside: PathBuf,
        held: Vec<u8>,
    }

    impl Older {
        pub fn of(path: &std::path::Path) -> Older {
            let beside = path.with_extension("older");
            // conformance: not-a-program — a data file of a test, never run
            std::fs::hard_link(path, &beside).unwrap();
            Older {
                held: std::fs::read(path).unwrap(),
                beside,
            }
        }

        pub fn assert_whole(self) {
            assert!(
                std::fs::read(&self.beside).unwrap() == self.held,
                "the new bytes went into the older file {}",
                self.beside.display()
            );
            std::fs::remove_file(self.beside).unwrap();
        }
    }

    pub fn samples() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../samples")
    }

    /// A test's folder `debrief-app-test-<tag>-<pid>` in the OS temp folder: removed when dropped, and also when the test
    /// process is stopped before the test ends (see [`own`]).
    pub struct TempDir(pub PathBuf);
    impl TempDir {
        pub fn new(tag: &str) -> TempDir {
            let p = crate::test_support::scratch_dir(&format!("app-test-{tag}"));
            std::fs::create_dir_all(&p).unwrap();
            own(&p);
            TempDir(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
            disown(&self.0);
        }
    }

    /// Every folder the test helpers made in this process and not removed yet: [`remove_process_scratch`] removes what is
    /// left, at exit and when the process is told to stop.
    static OWNED: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

    /// The exit code of a test process stopped by SIGTERM or SIGINT (128 + SIGTERM, as the shell reports it).
    pub const STOPPED_EXIT: i32 = 143;

    /// Records `path` as this process's to remove, and arms the clean-up once per process: an `atexit` handler, and a
    /// handler for SIGTERM and SIGINT (`ctrlc`, on its own thread, so the clean-up is ordinary code, not a signal handler).
    /// nextest stops a test that ran past its time budget with SIGTERM, then SIGKILL after a grace period
    /// (<https://nexte.st/docs/features/slow-tests/>); without the handler the process died with its folders still there
    /// and CI's temp-leak check failed on top of the timeout (CI 7096). Only SIGKILL (nothing can run) or a crash of the
    /// process itself still leaves them.
    fn own(path: &std::path::Path) {
        static ARMED: std::sync::Once = std::sync::Once::new();
        ARMED.call_once(|| {
            extern "C" {
                fn atexit(cb: extern "C" fn()) -> std::os::raw::c_int;
            }
            // SAFETY: registers a plain `extern "C"` function with the C runtime; it runs once, at exit.
            let registered = unsafe { atexit(remove_process_scratch_at_exit) };
            assert_eq!(registered, 0, "atexit failed");
            // Exiting runs the `atexit` handler, which removes the folders; it runs no destructors, so the endpoint folders
            // of plugins still starting go first (docs/testing/temp-leaks.md). A test binary that set its own handler keeps it.
            let _ = ctrlc::set_handler(|| {
                debrief_ipc::endpoint::remove_live();
                std::process::exit(STOPPED_EXIT)
            });
        });
        crate::sync::lock(&OWNED).push(path.to_path_buf());
    }

    fn disown(path: &std::path::Path) {
        crate::sync::lock(&OWNED).retain(|p| p != path);
    }

    thread_local! {
        static SCRATCH: std::cell::RefCell<Vec<tempfile::TempDir>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    /// Two names of the one `folder` in `t`, as they meet in the app. On Windows without and with the `\\?\` that resolving a path
    /// puts in front; elsewhere directly and through a link.
    pub fn both_names(t: &TempDir, folder: &std::path::Path) -> [PathBuf; 2] {
        #[cfg(windows)]
        let names = {
            assert!(folder.starts_with(&t.0));
            let real = std::fs::canonicalize(folder).unwrap();
            [crate::paths::plain(real.clone()), real]
        };
        #[cfg(not(windows))]
        let names = {
            let link = t.0.join("link");
            std::os::unix::fs::symlink(folder, &link).unwrap();
            [folder.to_path_buf(), link]
        };
        assert_ne!(names[0], names[1]);
        names
    }

    /// A fresh empty folder named `debrief-<prefix>-...` in the OS temp folder, removed when the calling (test) thread
    /// ends, also after a panic: for folders a helper hands out without a guard the test could keep (a test app's
    /// scratch stores). CI fails on `debrief-*` folders left behind (docs/testing/temp-leaks.md).
    pub fn scratch_dir(prefix: &str) -> PathBuf {
        let dir = tempfile::Builder::new()
            .prefix(&format!("debrief-{prefix}-"))
            .tempdir()
            .expect("create a scratch folder");
        let path = dir.path().to_path_buf();
        own(&path);
        SCRATCH.with(|k| k.borrow_mut().push(dir));
        path
    }

    /// Folders for the whole test process: removed when it exits (an `atexit` handler), for folders that other
    /// threads keep writing into after the test that made them ended (a test app's scratch stores: the in-process
    /// store's index and compaction threads), or that code without a test thread asks for (the bundle folder).
    static PROCESS_SCRATCH: std::sync::Mutex<Vec<tempfile::TempDir>> = std::sync::Mutex::new(Vec::new());

    /// The exit handler: every folder of the test helpers still there (the process is going, so none is in use).
    extern "C" fn remove_process_scratch_at_exit() {
        // Endpoint folders of plugins still starting (a thread nobody joins holds the listener): no destructor runs for them.
        debrief_ipc::endpoint::remove_live();
        remove_process_scratch();
        let left = std::mem::take(&mut *crate::sync::lock(&OWNED));
        remove_all(left);
    }

    /// Removes every folder [`process_scratch_dir`] made. A store thread may still be writing a file into one while it
    /// goes (the removal then finds the folder not empty): asked again a few times.
    pub fn remove_process_scratch() {
        let dirs = std::mem::take(&mut *crate::sync::lock(&PROCESS_SCRATCH));
        let paths: Vec<PathBuf> = dirs.into_iter().map(tempfile::TempDir::keep).collect();
        for path in &paths {
            disown(path);
        }
        remove_all(paths);
    }

    fn remove_all(paths: Vec<PathBuf>) {
        for path in paths {
            for _ in 0..20 {
                if !path.exists() || std::fs::remove_dir_all(&path).is_ok() {
                    break;
                }
            }
        }
    }

    /// A fresh empty folder named `debrief-<prefix>-...` in the OS temp folder, removed when the test process exits.
    pub fn process_scratch_dir(prefix: &str) -> PathBuf {
        let dir = tempfile::Builder::new()
            .prefix(&format!("debrief-{prefix}-"))
            .tempdir()
            .expect("create a scratch folder");
        let path = dir.path().to_path_buf();
        own(&path);
        crate::sync::lock(&PROCESS_SCRATCH).push(dir);
        path
    }

    /// Notes for what tests write, in one folder of the process.
    pub fn part_notes() -> paddock_env::PartNotes {
        static NOTES: std::sync::OnceLock<paddock_env::PartNotes> = std::sync::OnceLock::new();
        let made = || paddock_env::PartNotes::watch(process_scratch_dir("part-notes"), |_| ());
        NOTES.get_or_init(made).clone()
    }

    #[test]
    fn process_scratch_folders_live_on_after_their_thread_until_they_are_removed() {
        let dir = std::thread::spawn(|| process_scratch_dir("probe-process")).join().unwrap();
        assert!(dir.is_dir(), "kept for later threads");
        std::fs::write(dir.join("f"), b"x").unwrap();
        remove_process_scratch();
        assert!(!dir.exists());
    }

    /// The lone process of [`a_test_process_stopped_by_sigterm_leaves_no_folders`]: makes one folder of each helper, says
    /// where, and waits to be stopped. Does nothing in a normal run.
    #[test]
    #[cfg(unix)]
    fn a_test_process_stopped_by_sigterm_leaves_no_folders_in_a_lone_process() {
        if std::env::var_os("DEBRIEF_TEMP_KILL_PROBE").is_none() {
            return;
        }
        let kept = TempDir::new("kill-probe");
        for path in [kept.0.clone(), scratch_dir("kill-probe"), process_scratch_dir("kill-probe")] {
            std::fs::write(path.join("f"), b"x").unwrap();
            println!("OWNED {}", path.display());
        }
        println!("READY");
        // Stopped here by the parent: blocks until the process goes (the sender is never used).
        let (_never, wait) = std::sync::mpsc::channel::<()>();
        let _ = wait.recv();
        drop(kept);
    }

    /// Regression (CI 7096): nextest stops a test past its time budget with SIGTERM; the folders of the stopped tests
    /// (`debrief-app-test-ai-*`, `debrief-test-stores-*`) stayed behind and failed the temp-leak check as well. Waits on
    /// the child's own "ready" line, not on time.
    #[test]
    #[cfg(unix)]
    fn a_test_process_stopped_by_sigterm_leaves_no_folders() {
        use std::io::BufRead;
        let name = "test_support::a_test_process_stopped_by_sigterm_leaves_no_folders_in_a_lone_process";
        /// Kills the probe if the test fails before it stopped it (it waits forever otherwise).
        struct Probe(std::process::Child);
        impl Drop for Probe {
            fn drop(&mut self) {
                let _ = self.0.kill();
                let _ = self.0.wait();
            }
        }
        let mut probe = Probe(
            debrief_core::process::quiet_command(std::env::current_exe().unwrap())
                .args(["--exact", name, "--test-threads=1", "--nocapture"])
                .env("DEBRIEF_TEMP_KILL_PROBE", "1")
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let child = &mut probe.0;
        let mut owned = Vec::new();
        for line in std::io::BufReader::new(child.stdout.take().unwrap()).lines() {
            let line = line.unwrap();
            // libtest's "test <name> ... " has no line end of its own: the first line may start with it.
            if let Some((_, path)) = line.split_once("OWNED ") {
                owned.push(PathBuf::from(path));
            }
            if line.ends_with("READY") {
                break;
            }
        }
        assert_eq!(owned.len(), 3, "the probe made its folders");
        assert!(owned.iter().all(|p| p.is_dir()));
        let sent = debrief_core::process::quiet_command("kill")
            .args(["-TERM", &child.id().to_string()])
            .status()
            .unwrap();
        assert!(sent.success());
        let status = child.wait().unwrap();
        assert_eq!(status.code(), Some(STOPPED_EXIT), "{status:?}");
        let left: Vec<_> = owned.iter().filter(|p| p.exists()).collect();
        assert!(left.is_empty(), "left behind: {left:?}");
    }

    /// The probe of [`a_test_process_that_ends_while_a_plugin_starts_leaves_no_endpoint_folder`]: arms the exit clean-up, makes
    /// a plugin endpoint and never drops it, as a detached thread still waiting for a plugin to connect does at exit.
    #[test]
    #[cfg(unix)]
    fn a_test_process_that_ends_while_a_plugin_starts_leaves_no_endpoint_folder_in_a_lone_process() {
        if std::env::var_os("DEBRIEF_TEMP_EXIT_PROBE").is_none() {
            return;
        }
        let _armed = TempDir::new("exit-probe");
        let endpoint = debrief_ipc::endpoint::PrivateEndpoint::create_named(debrief_ipc::endpoint::prefix::PLUGIN).unwrap();
        println!("ENDPOINT {}", endpoint.dir().unwrap().display());
        std::mem::forget(endpoint);
    }

    /// Regression (CI 7278, macOS temp-leak check: `debrief-plugin-*`): a test process that ended normally while a plugin was
    /// still starting (its listener held by a thread nobody joins) left the endpoint folder behind; the exit clean-up
    /// removed the test helpers' folders only, not the live endpoints.
    #[test]
    #[cfg(unix)]
    fn a_test_process_that_ends_while_a_plugin_starts_leaves_no_endpoint_folder() {
        let name = "test_support::a_test_process_that_ends_while_a_plugin_starts_leaves_no_endpoint_folder_in_a_lone_process";
        let out = debrief_core::process::quiet_command(std::env::current_exe().unwrap())
            .args(["--exact", name, "--test-threads=1", "--nocapture"])
            .env("DEBRIEF_TEMP_EXIT_PROBE", "1")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let text = String::from_utf8_lossy(&out.stdout);
        let dir = text
            .split_once("ENDPOINT ")
            .map(|(_, d)| PathBuf::from(d.lines().next().unwrap().trim()));
        let dir = dir.expect("the probe printed its endpoint folder");
        assert!(!dir.exists(), "left behind: {dir:?}");
    }

    /// Regression (CI 7096): five `ai::tests` ran past nextest's 90 s on a loaded Mac runner while taking 2-4 s alone. Their
    /// imports waited on the plugins under wall-clock limits (a 15 s connect window, a 4.5 s sniff deadline, the watchdog):
    /// a plugin that started or answered late was stopped, restarted late again and quarantined, and the import waited
    /// through every round. With plugins that take 16 s to start, one such test took 215 s. A test app's plugins now
    /// end their waits on a condition (connected, answered, or the process died), never on the clock.
    #[test]
    fn a_test_apps_plugins_wait_for_a_condition_not_the_clock() {
        let app = test_app(None);
        let plugins = app.state::<AppState>().plugins.clone();
        assert!(!plugins.processes().is_empty(), "the test app has its plugins");
        for p in plugins.processes() {
            assert_eq!(p.connect_window(), debrief_ipc::process::UNTIL_CONNECTED, "{}", p.id());
        }
        assert_eq!(
            main_window(&app).host.registry.health().budgets(),
            debrief_core::guard::Budgets::unlimited()
        );
        assert_eq!(
            crate::engine::local::registry_of(Some(plugins)).health().budgets(),
            debrief_core::guard::Budgets::unlimited(),
            "the store's importers too"
        );
    }

    #[test]
    fn scratch_folders_are_removed_when_the_test_thread_ends_even_after_a_panic() {
        let kept = std::thread::spawn(|| scratch_dir("probe")).join().unwrap();
        assert!(!kept.exists());
        let panicked = std::thread::spawn(|| {
            let p = scratch_dir("probe-panic");
            std::fs::write(p.join("f"), b"x").unwrap();
            std::panic::resume_unwind(Box::new(p));
        })
        .join()
        .unwrap_err()
        .downcast::<PathBuf>()
        .unwrap();
        assert!(!panicked.exists());
    }

    pub fn block<F: std::future::Future>(f: F) -> F::Output {
        crate::runtime::block_on(f)
    }

    /// `.now()`: runs a command's future to its end (commands are async; tests call them directly).
    pub trait Now: std::future::Future + Sized {
        fn now(self) -> Self::Output {
            block(self)
        }
    }

    impl<F: std::future::Future> Now for F {}

    /// `.json()`: a typed reply as the JSON the UI gets (tests index it like the UI reads it).
    pub trait Json: serde::Serialize {
        fn json(&self) -> serde_json::Value {
            serde_json::to_value(self).unwrap()
        }
    }

    impl<T: serde::Serialize> Json for T {}

    /// Imports `paths` into the window's store and waits for it (tests set up a window without the UI).
    pub fn import(win: &windows::WindowState, paths: &[PathBuf]) -> debrief_core::ports::ImportReport {
        let store = win.engine.store().unwrap();
        let report = store.open(paths).unwrap().wait().unwrap();
        win.set_loaded(true);
        report
    }

    /// The window's store summary (what the store has, without the host's parts).
    pub fn store_summary(win: &windows::WindowState) -> debrief_core::ports::SummaryReply {
        win.engine.store().unwrap().summary().unwrap()
    }

    /// Waits for the test app's job `id` to end; how it ended.
    pub fn job_end(app: &App, id: u64) -> jobs::service::JobOutcome {
        app.state::<jobs::Jobs>().wait_end(jobs::JobId(id))
    }

    /// Waits for job `id` to succeed; the line its message shows.
    pub fn job_done(app: &App, id: u64) -> String {
        let end = job_end(app, id);
        assert_eq!(end.state, jobs::JobState::Done, "{end:?}");
        end.message.unwrap_or_default()
    }

    /// Waits for job `id`, which a command started and returned (see `jobs::start_value`); the value it ends with, or
    /// the text of how it failed.
    pub fn job_value(app: &App, id: u64) -> Result<serde_json::Value, String> {
        let end = job_end(app, id);
        match (end.state, end.result) {
            (jobs::JobState::Done, Some(jobs::JobResult::Value { value })) => Ok(value),
            (jobs::JobState::Done, Some(jobs::JobResult::File { detail: Some(value), .. })) => Ok(value),
            (jobs::JobState::Done, Some(jobs::JobResult::Workspace { detail: Some(value) })) => Ok(value),
            (state, result) => Err(end
                .error
                .unwrap_or_else(|| format!("the job ended {state:?} without a value ({result:?})"))),
        }
    }

    /// A started command's result (`CmdResult<job id>`) once its job ended: the job's value, or the command's or the
    /// job's failure as an error.
    pub fn finished(app: &App, started: crate::CmdResult<u64>) -> crate::CmdResult<serde_json::Value> {
        job_value(app, started?).map_err(crate::CmdError::from)
    }

    /// The commands that start a job and return its id (the job's value is what they used to return).
    const JOB_COMMANDS: &[&str] = &[
        "open_paths",
        "open_paths_live",
        "reload_workspace",
        "open_project",
        "open_bundle",
        "paste_log",
    ];

    /// A reply from the IPC of `cmd` as the UI sees it once the job it started has ended: for the commands that start a
    /// job and return its id, the job's value (or its failure as the error); any other reply as it is.
    pub fn settle(m: &App, cmd: &str, reply: Result<serde_json::Value, serde_json::Value>) -> Result<serde_json::Value, serde_json::Value> {
        let id = match &reply {
            Ok(v) if JOB_COMMANDS.contains(&cmd) => v.as_u64().expect("a job-starting command returns the job's id"),
            _ => return reply,
        };
        let end = m.state::<jobs::Jobs>().wait_end(jobs::JobId(id));
        match (end.state, end.result) {
            (jobs::JobState::Done, Some(jobs::JobResult::Workspace { detail: Some(v) })) => Ok(v),
            (jobs::JobState::Done, Some(jobs::JobResult::Value { value })) => Ok(value),
            // A failed job has its message only (not the command error's code), as `jobValue` gives the UI.
            (state, result) => Err(serde_json::json!({
                "code": if state == jobs::JobState::Cancelled { "cancelled" } else { "failed" },
                "message": end.error.unwrap_or_else(|| format!("the job ended {state:?} ({result:?})")),
                "retryable": true,
            })),
        }
    }

    /// [`finished`], with the job's value as the type the command used to return.
    pub fn finished_as<T: serde::de::DeserializeOwned>(app: &App, started: crate::CmdResult<u64>) -> crate::CmdResult<T> {
        finished(app, started).map(|v| serde_json::from_value(v).expect("the job's value has the command's type"))
    }

    /// Runs a command that must only start a job and hands back its output. While it runs no job starts (the test app's job
    /// service holds them), so a command that waited for its job instead of returning its id would never return: the hang
    /// detector, not a time bound, ends the test. Deterministic: no wall-clock threshold, so a loaded machine cannot fail
    /// it (Paddock rule 5). The held jobs start once it returned.
    pub fn returns_fast<F: std::future::Future>(app: &App, what: &str, f: F) -> F::Output {
        let jobs = app.state::<jobs::Jobs>().clone();
        jobs.hold_starts(true);
        let out = block(async {
            tokio::time::timeout(std::time::Duration::from_secs(120), f)
                .await
                .unwrap_or_else(|_| panic!("{what} waited for its job instead of returning its id: long work belongs in a job"))
        });
        jobs.hold_starts(false);
        out
    }

    /// Runs a command that must only start a job, with the window's `kind` queue occupied by a job that cannot finish until the
    /// command has returned. A command that waited for its job instead of returning its id would never return (the hang
    /// detector, not a time bound, ends the test). Deterministic: no wall-clock threshold, so a loaded machine cannot fail it.
    pub fn returns_while_its_job_is_queued<F: std::future::Future>(
        app: &App,
        window: &str,
        kind: jobs::JobKind,
        what: &str,
        f: F,
    ) -> F::Output {
        let (release, gate) = std::sync::mpsc::channel::<()>();
        let gate = std::sync::Mutex::new(gate);
        let blocker = jobs::spawn(
            app.handle(),
            jobs::JobSpec::new(kind, "blocker").window(window),
            jobs::Controls::default(),
            move |ctx: &jobs::JobCtx| -> Result<jobs::Done<()>, String> {
                loop {
                    if ctx.is_cancelled() {
                        return Err("cancelled".into());
                    }
                    match gate.lock().unwrap().recv_timeout(std::time::Duration::from_millis(5)) {
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                        _ => return Ok(jobs::Done::new(())),
                    }
                }
            },
        )
        .expect("the blocking job is accepted");
        jobs::wait_until("the blocking job to run", || {
            app.state::<jobs::Jobs>().state_of(blocker) == Some(jobs::JobState::Running)
        });
        let out = block(async {
            tokio::time::timeout(std::time::Duration::from_secs(120), f)
                .await
                .unwrap_or_else(|_| panic!("{what} waited for its job instead of returning its id"))
        });
        let _ = release.send(());
        out
    }

    /// Fails fast, naming the command, when the bundled plugins binary is not next to the test executable. It used to be built
    /// here, in every test process: nextest runs each test in its own process, so three tests queued behind three `cargo build`s
    /// (about 179 s on a cold target). CI's `cargo nextest run --workspace` builds every binary first, and a local
    /// `cargo nextest run -p debrief-app` needs `cargo build -p debrief-plugins` once. `DEBRIEF_PLUGINS` names one built elsewhere
    /// (honoured in a debug build only).
    fn ensure_plugins_binary() {
        static CHECKED: std::sync::Once = std::sync::Once::new();
        CHECKED.call_once(|| {
            let binary = debrief_plugin_host::builtins::default_binary();
            if let Err(message) = plugins_binary_present(binary.exists(), &binary) {
                panic!("{message}");
            }
        });
    }

    /// The message to fail with when the plugins binary `binary` is missing (`present` false); `Ok` otherwise.
    pub(crate) fn plugins_binary_present(present: bool, binary: &std::path::Path) -> Result<(), String> {
        if present {
            return Ok(());
        }
        Err(format!(
            "build debrief-plugins first: cargo build -p debrief-plugins (or run `cargo nextest run --workspace`); {} is missing",
            binary.display()
        ))
    }

    /// Stops the plugin processes of the apps a test thread built when that thread ends (even when the test panics).
    /// A test app is never dropped (the job listeners hold its handle), so nothing else would stop them: they kept
    /// running until the whole test binary exited, hundreds of them at the end of a run.
    struct PluginsStopWithTheTest(std::cell::RefCell<Vec<std::sync::Arc<debrief_plugin_host::Builtins>>>);

    impl PluginsStopWithTheTest {
        fn register(plugins: &std::sync::Arc<debrief_plugin_host::Builtins>) {
            thread_local! {
                static GUARD: PluginsStopWithTheTest = const { PluginsStopWithTheTest(std::cell::RefCell::new(Vec::new())) };
            }
            let _ = GUARD.try_with(|g| g.0.borrow_mut().push(plugins.clone()));
        }
    }

    impl Drop for PluginsStopWithTheTest {
        fn drop(&mut self) {
            for p in self.0.get_mut().drain(..) {
                p.shutdown();
            }
        }
    }

    /// The time budgets of plugin calls in a test app: none. A budget is a wall-clock bound: on a loaded runner a slow
    /// but healthy plugin missed it, was stopped and restarted (late again) and finally quarantined, and the test waited
    /// through all of it (CI 7096: five `ai::tests` past 90 s). A test app's plugin calls end when the plugin answers or
    /// its process dies; the test runner's hang detector ends a real hang. The budgets themselves are tested where they
    /// are the subject (`debrief-core`'s guard, `debrief-plugin-host`'s remote tests).
    pub(crate) fn patient_budgets() -> debrief_core::guard::Budgets {
        debrief_core::guard::Budgets::unlimited()
    }

    /// Without a desk of its own, the test's screen does the orders.
    fn made_for(desk: Option<crate::desk::Desk>) -> (test_window::Screen, crate::desk::Desk) {
        match desk {
            Some(desk) => (test_window::Screen::default(), desk),
            None => test_window::Screen::with_desk(),
        }
    }

    /// The settings in this folder; without one they live in memory.
    pub(crate) fn settings_in(config: Option<&Path>) -> settings::Store {
        let all = config.map_or_else(settings::Settings::in_memory, |dir| {
            settings::Settings::open(dir.join(paddock_settings::FILE_NAME))
        });
        settings::Store::new(std::sync::Arc::new(all)).unwrap()
    }

    fn made(profile_dir: Option<PathBuf>, safe_mode: bool, desk: Option<crate::desk::Desk>, change: impl FnOnce(&mut start::Parts)) -> App {
        // No store thread outlives the test (CI 6734 and 7997): they are stopped and joined when the test thread ends.
        debrief_store_duck::stop_store_threads_when_this_thread_ends();
        activity::install_test_logger();
        let plugins = std::sync::Arc::new(if safe_mode {
            debrief_plugin_host::Builtins::none()
        } else {
            ensure_plugins_binary();
            debrief_plugin_host::Builtins::load_with(&debrief_plugin_host::builtins::default_binary(), |spec| {
                spec.connect_window = debrief_ipc::process::UNTIL_CONNECTED;
            })
        });
        // The store in process, scratch stores under the system temp folder (one folder per test app, removed when
        // the test process exits: the store's background threads may still write after the test).
        let root = process_scratch_dir("test-stores");
        PluginsStopWithTheTest::register(&plugins);
        let stores = engine::local::with_plugins(plugins.clone(), safe_mode);
        let config = profile_dir.as_deref().and_then(Path::parent);
        let chosen = Chosen::read(
            std::sync::Arc::new(settings_in(config)),
            &plugins,
            safe_mode,
            config.map(Path::to_owned),
            None,
        );
        let shared = AppState::with(profile_dir, safe_mode, plugins, stores, root, chosen.unwrap());
        let factory = shared.factory();
        let windows = windows::Windows::new(Box::new(move |label| {
            let state = factory(label)?;
            state.host.registry.set_budgets(patient_budgets());
            Ok(state)
        }));
        windows.get_or_create(windows::MAIN).unwrap();
        // Time stands still in tests unless a test moves it (`App::clock`): jobs never cross the visibility
        // and attention thresholds by accident.
        let clock = std::sync::Arc::new(jobs::ManualClock::default());
        let folder = process_scratch_dir("test-app");
        let mut parts = start::Parts {
            context: app_context::AppContext::below(&folder),
            state: shared,
            windows,
            lifecycle: std::sync::Arc::new(lifecycle::Lifecycle::begin(None, safe_mode)),
            clock: clock.clone(),
            timings: Default::default(),
            updates: None,
            save_delay: notification_centre::SAVE_DELAY,
            ai: std::sync::Arc::new(ai::core::AiCore::new(None, safe_mode, ai::core::AiDeps { pitwall: None })),
        };
        change(&mut parts);
        let (screen, desk) = made_for(desk);
        let app = start::app(parts, Box::new(screen.clone()), desk, Box::new(screen.clone()));
        app.probe(screen, clock);
        start::join(&app);
        // The repository samples count as chosen in the main window (files in a test's own folder do not).
        paths::allow_under(&app, windows::MAIN, &samples());
        app
    }

    /// The exit drain of the main thread (CI 7997) is armed in this binary: its initializer was kept by the linker, so
    /// the debrief-app test process, like the app, drains the store's statements before DuckDB's statics are destroyed.
    #[test]
    fn the_exit_drain_is_armed_in_the_app_binary() {
        assert_ne!(
            debrief_store_duck::main_thread_drain_armed(),
            Some(false),
            "the load-time initializer was dropped from the link"
        );
    }

    /// An app like the real one, without windows on its screen.
    pub fn test_app(profile_dir: Option<PathBuf>) -> App {
        made(profile_dir, false, None, |_| {})
    }

    /// Like [`test_app`], with parts of the test's own.
    pub fn test_app_with(profile_dir: Option<PathBuf>, change: impl FnOnce(&mut start::Parts)) -> App {
        made(profile_dir, false, None, change)
    }

    /// Like [`test_app`], with the orders going to the windows behind `desk`.
    pub fn test_app_on(desk: crate::desk::Desk) -> App {
        made(None, false, Some(desk), |_| {})
    }

    pub fn test_app_with_commands(profile_dir: Option<PathBuf>) -> App {
        test_app(profile_dir)
    }

    /// Like [`test_app`], in safe mode (no plugins).
    pub fn test_app_safe_mode() -> App {
        made(None, true, None, |_| {})
    }

    /// The main window's state (as a command would get it).
    pub fn main_window(app: &App) -> windows::CurrentWindow {
        windows::CurrentWindow::of(app.handle(), windows::MAIN).unwrap()
    }

    /// A window with this label, on the screen when it was not.
    pub fn window(app: &App, label: &str) -> test_window::TestWindow {
        if app.desk().look(label).is_none() {
            app.desk().open(label, crate::desk::Opening::Hidden).unwrap();
            app.screen().shows(
                label,
                crate::desk::Look {
                    visible: true,
                    ..Default::default()
                },
            );
        }
        test_window::TestWindow {
            app: app.clone(),
            label: label.to_string(),
        }
    }
}

#[cfg(test)]
mod plugin_processes_tests {
    use crate::test_support::{import, main_window, samples, test_app};

    fn children() -> usize {
        let out = debrief_core::process::quiet_command("pgrep")
            .args(["-P", &std::process::id().to_string()])
            .output()
            .expect("pgrep runs");
        String::from_utf8_lossy(&out.stdout).lines().count()
    }

    /// The scenario, run alone in its own test process (so no other test's plugins count): an app that imported a
    /// folder has plugin processes while the test runs and none once the test's thread ended.
    #[test]
    fn plugin_processes_do_not_outlive_the_test_that_started_them_in_a_lone_process() {
        if std::env::var_os("DEBRIEF_PLUGIN_LEAK_PROBE").is_none() {
            return;
        }
        assert_eq!(children(), 0, "a fresh test process has no children");
        let during = std::thread::spawn(|| {
            let app = test_app(None);
            import(&main_window(&app), &[samples().join("serilog-clef")]);
            children()
        })
        .join()
        .unwrap();
        assert!(during > 0, "the import started plugin processes");
        paddock_testkit::wait_until("the plugin processes to end", || children() == 0);
        assert_eq!(children(), 0, "plugin processes outlived the test thread that started them");
    }

    #[test]
    #[cfg(unix)]
    fn plugin_processes_do_not_outlive_the_test_that_started_them() {
        let name = "plugin_processes_tests::plugin_processes_do_not_outlive_the_test_that_started_them_in_a_lone_process";
        let out = debrief_core::process::quiet_command(std::env::current_exe().unwrap())
            .args(["--exact", name, "--test-threads=1", "--nocapture"])
            .env("DEBRIEF_PLUGIN_LEAK_PROBE", "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}

#[cfg(test)]
mod plugins_binary_tests {
    use crate::test_support::plugins_binary_present;
    use std::path::Path;

    #[test]
    fn a_missing_plugins_binary_fails_fast_naming_the_command_to_build_it() {
        let message = plugins_binary_present(false, Path::new("/t/debug/debrief-plugins")).unwrap_err();
        assert!(
            message.starts_with("build debrief-plugins first: cargo build -p debrief-plugins"),
            "{message}"
        );
        assert!(message.contains("/t/debug/debrief-plugins"), "names the missing file: {message}");
        assert!(message.contains("cargo nextest run --workspace"), "{message}");
    }

    #[test]
    fn a_present_plugins_binary_passes() {
        assert!(plugins_binary_present(true, Path::new("/t/debug/debrief-plugins")).is_ok());
    }
}
