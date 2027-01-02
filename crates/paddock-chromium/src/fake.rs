//! A fake DevTools browser for tests (Unix): never a real browser. [`FakeBrowser::install`] writes an executable script that
//! records its command line and re-runs the *test binary* with a marker environment variable; a test function of the
//! caller then calls [`serve_if_requested`], which becomes the fake (a loopback WebSocket server that answers the few
//! commands the driver sends). Unix only: the script is `sh`.
//!
//! The fake exits on `Browser.close` unless its [`Mode`] says to ignore it, so both the graceful close and the
//! kill-after-timeout paths can be tested. A test plays the user with [`FakeBrowser::act`]: closing the window (the
//! page target goes away but the process stays, as Chrome does on macOS), quitting the browser, or losing the
//! DevTools connection.
//!
//! A load of an address ending in `.zip` turns into a download, as Chrome reports one: `Page.navigate` answers `net::ERR_ABORTED`
//! with `isDownload`, and with download events enabled (`Browser.setDownloadBehavior` with `eventsEnabled`) the fake reports the
//! download begun and then cancelled, its denial ([`UserAction::SlowDownloads`] holds the denial back until
//! [`UserAction::FinishDownloads`]; [`UserAction::StartDownload`] is a download the page starts by itself). A `Browser.close` that
//! comes while a download is in progress is answered and never ends the fake, as Chrome on macOS holds its quit on a modal
//! "download in progress" alert nobody answers (CI run 11032).

use serde_json::{Value, json};
use std::io::Write;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;
use tungstenite::Message;

const ARGS_ENV: &str = "PADDOCK_FAKE_BROWSER_ARGS_FILE";
/// Set in every fake browser process: an application's `main` refuses to start when it sees it, so a fake that names
/// the wrong binary can never open the app's windows on the desktop.
pub use crate::FAKE_CHILD_ENV as CHILD_ENV;
const MODE_ENV: &str = "PADDOCK_FAKE_BROWSER_MODE";
/// The pid of the process that installed (and so launches) the fake: the fake ends as soon as its parent is another
/// process, or init.
const OWNER_ENV: &str = "PADDOCK_FAKE_BROWSER_OWNER";
const TABS_ENV: &str = "PADDOCK_FAKE_BROWSER_TABS";
const CTL_ENV: &str = "PADDOCK_FAKE_BROWSER_CTL";
const URL_ENV: &str = "PADDOCK_FAKE_BROWSER_URL";
const EVAL_ENV: &str = "PADDOCK_FAKE_BROWSER_EVAL";
const CALLS_ENV: &str = "PADDOCK_FAKE_BROWSER_CALLS";
/// The file beside the eval file that holds `Browser.getHistograms`' answer.
const HISTOGRAMS_FILE: &str = "histograms.json";
/// How often the fake looks at its control file and at its sockets.
const TICK: Duration = Duration::from_millis(10);
/// The longest the fake waits for a client's upgrade request: a hang detector, for a late client is a client.
const HANDSHAKE: Duration = paddock_env::hang_guard::HANG_GUARD;

/// What the user does to the fake browser ([`FakeBrowser::act`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UserAction {
    /// Closes the browser window: the page target is destroyed (its session detaches) and the process keeps running,
    /// as Chrome does on macOS when its last window is closed.
    CloseWindow,
    /// Quits the browser: the process exits.
    Quit,
    /// The DevTools connection drops while the process keeps running.
    DropConnection,
    /// Page loads stop finishing (a page that never fires its load event).
    StallLoads,
    /// The page's own first navigation is still running: `Page.enable` reports it (`Page.frameStartedNavigating`, as
    /// Chrome does), and a `Page.navigate` sent before [`UserAction::FinishStartPage`] is cancelled
    /// (`net::ERR_ABORTED`). Written after the launch and before the page is attached.
    SlowStartPage,
    /// The first navigation of [`UserAction::SlowStartPage`] stops loading (`Page.frameStoppedLoading`).
    FinishStartPage,
    /// `Page.getFrameTree` fails from now on, and the page's main frame is reported under its target id (as Chrome
    /// names a page target's main frame); otherwise the main frame is `F`, unlike any target id.
    NoFrameTree,
    /// The network service restarts: `SystemInfo.getProcessInfo` names another process for it from now on (the fake
    /// starts with process 100).
    RestartNetworkService,
    /// Every `Page.navigate` from now on is cancelled (`net::ERR_ABORTED`, not a download, nothing replaces it).
    AbortLoads,
    /// A browser that is up but slow to answer (a loaded machine): the answer to `Target.getTargets` is held until
    /// [`UserAction::ReleaseAnswers`].
    HoldPageList,
    /// As [`UserAction::HoldPageList`], for `Target.attachToTarget`.
    HoldAttach,
    /// As [`UserAction::HoldPageList`], for `Runtime.evaluate` (a browser too starved to run the page's script).
    HoldEvaluate,
    /// Held answers are sent, and nothing is held from now on.
    ReleaseAnswers,
    /// While an answer is held, the process ends but its DevTools connection stays open (a process it started holds the
    /// socket), so only the process says that the browser is gone.
    EndKeepingConnection,
    /// A download stays in progress after its load was answered: the browser does not carry out its denial by itself (a loaded
    /// machine delays it) until [`UserAction::FinishDownloads`] or a `Browser.cancelDownload`.
    SlowDownloads,
    /// The browser carries out the denial [`UserAction::SlowDownloads`] held back: the download in progress ends.
    FinishDownloads,
    /// The page starts a download by itself (a link or a script, no `Page.navigate`); with [`UserAction::SlowDownloads`] it stays
    /// in progress. Each one written is one more download.
    StartDownload,
    /// The page starts another download by itself whenever none is in progress, until its tab is closed.
    KeepDownloading,
    /// The browser quits when its last tab is closed over DevTools (as Chrome may outside macOS).
    QuitWithLastTab,
    /// `Browser.cancelDownload` is never answered nor carried out (a wedged browser).
    IgnoreCancels,
    /// `Browser.cancelDownload` is refused as Chrome refuses one whose download ended already, and no event says that it ended.
    RefuseCancels,
    /// A download is never reported: its events do not come.
    SilentDownloads,
    /// A load that turns into a download is preceded by another frame's download, which begins and ends.
    ChildDownloadFirst,
    /// After a load that turned into a download come more events than the client keeps.
    FloodAfterDownload,
    /// `Browser.setDownloadBehavior` fails. Written before the page is attached.
    RefuseDownloadBehavior,
}

impl UserAction {
    fn word(self) -> &'static str {
        match self {
            UserAction::CloseWindow => "close-window",
            UserAction::Quit => "quit",
            UserAction::DropConnection => "drop-connection",
            UserAction::StallLoads => "stall-loads",
            UserAction::SlowStartPage => "slow-start-page",
            UserAction::FinishStartPage => "finish-start-page",
            UserAction::NoFrameTree => "no-frame-tree",
            UserAction::RestartNetworkService => "restart-network-service",
            UserAction::AbortLoads => "abort-loads",
            UserAction::HoldPageList => "hold-page-list",
            UserAction::HoldAttach => "hold-attach",
            UserAction::HoldEvaluate => "hold-evaluate",
            UserAction::ReleaseAnswers => "release-answers",
            UserAction::EndKeepingConnection => "end-keeping-connection",
            UserAction::SlowDownloads => "slow-downloads",
            UserAction::FinishDownloads => "finish-downloads",
            UserAction::StartDownload => "start-download",
            UserAction::KeepDownloading => "keep-downloading",
            UserAction::QuitWithLastTab => "quit-with-last-tab",
            UserAction::IgnoreCancels => "ignore-cancels",
            UserAction::RefuseCancels => "refuse-cancels",
            UserAction::SilentDownloads => "silent-downloads",
            UserAction::ChildDownloadFirst => "child-download-first",
            UserAction::FloodAfterDownload => "flood-after-download",
            UserAction::RefuseDownloadBehavior => "refuse-download-behavior",
        }
    }
}

/// How the fake treats `Browser.close`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Answers and exits, like a browser that closes.
    Obey,
    /// Answers and keeps running, like a hung browser.
    IgnoreClose,
}

/// An installed fake: the executable to launch and the files it writes.
pub struct FakeBrowser {
    pub exe: PathBuf,
    /// The command line the fake was started with, one argument per line.
    pub args_file: PathBuf,
    /// The address of the page; the fake writes it on `Page.navigate` and a test may overwrite it (the user navigating).
    pub url_file: PathBuf,
    /// The user's actions, one word per line, read by the running fake.
    pub ctl_file: PathBuf,
    /// The DevTools methods the fake was sent, one per line (`Browser.close`, `Target.createTarget`, ...).
    pub calls_file: PathBuf,
    /// The value every `Runtime.evaluate` returns (JSON), except `document.readyState` ("complete"); a test writes it
    /// with [`FakeBrowser::page_shows`]. Without the file the result is `null`. A JSON object with an `"exception"` key
    /// makes the script fail with that text.
    pub eval_file: PathBuf,
}

/// The dynamic-loader variables a test binary may need (cargo and nextest put the native library folders in
/// `DYLD_FALLBACK_LIBRARY_PATH`). macOS strips every `DYLD_*` variable when it runs a system shell (SIP), so the
/// fake's script sets them again for the test binary it starts.
const DYLD_VARS: [&str; 3] = [
    "DYLD_LIBRARY_PATH",
    "DYLD_FALLBACK_LIBRARY_PATH",
    "DYLD_FRAMEWORK_PATH",
];

/// The fake as a stand-in program: it writes its command line (one argument per line) to the args file, then runs the test binary
/// in its place, filtered to the one helper test (`--exact`), with the loader variables, the fake's own settings and
/// [`CHILD_ENV`] set. The loader variables are set explicitly because the code under test may start the fake with a cleaned
/// environment.
#[allow(clippy::too_many_arguments)]
fn stand_in(
    dir: &Path,
    dyld: &[(String, String)],
    f: &FakeBrowser,
    mode: &str,
    tabs: usize,
    me: &Path,
    test_path: &str,
    owner: u32,
) -> paddock_testkit::StandIn {
    use paddock_testkit::{Actions, Exec, StandIn, template_literal};
    let lit = |p: &Path| template_literal(&p.display().to_string());
    let mut start = Exec::program(&lit(me))
        .args([
            template_literal(test_path),
            "--exact".into(),
            "--nocapture".into(),
        ])
        .without_call_arguments();
    for (k, v) in dyld {
        start = start.env(k, &template_literal(v));
    }
    let settings = [
        (CHILD_ENV, "1".to_string()),
        (ARGS_ENV, lit(&f.args_file)),
        (MODE_ENV, mode.to_string()),
        (TABS_ENV, tabs.to_string()),
        (URL_ENV, lit(&f.url_file)),
        (CTL_ENV, lit(&f.ctl_file)),
        (CALLS_ENV, lit(&f.calls_file)),
        (EVAL_ENV, lit(&f.eval_file)),
        (OWNER_ENV, owner.to_string()),
    ];
    for (k, v) in &settings {
        start = start.env(k, v);
    }
    if std::thread::current()
        .name()
        .is_some_and(|n| n.contains("::planted_"))
    {
        start = start.env("PLANT_LATE", "1");
    }
    StandIn::new(dir, "fake-browser").answers(
        Actions::new()
            .writes_with(&lit(&f.args_file), "{args_lines}")
            .execs(&start),
    )
}

impl FakeBrowser {
    /// Writes the fake into `dir`. `test_path` is the full path of the caller's test function that calls
    /// [`serve_if_requested`] (for example `browser::renderer::tests::fake_browser_process`); `tabs` is how many pages
    /// the browser has when it starts (its start page, plus any the user opened: 0 for a browser without a window).
    /// As in Chrome, every `Target.createTarget` adds a page to these.
    pub fn install(
        dir: &Path,
        test_path: &str,
        mode: Mode,
        tabs: usize,
    ) -> std::io::Result<FakeBrowser> {
        let me = std::env::current_exe()?;
        let mut f = FakeBrowser {
            exe: PathBuf::new(),
            args_file: dir.join("args.txt"),
            url_file: dir.join("url.txt"),
            ctl_file: dir.join("ctl.txt"),
            calls_file: dir.join("calls.txt"),
            eval_file: dir.join("eval.json"),
        };
        let mode = if mode == Mode::Obey { "obey" } else { "ignore" };
        let dyld: Vec<(String, String)> = DYLD_VARS
            .iter()
            .filter_map(|k| std::env::var(k).ok().map(|v| (k.to_string(), v)))
            .collect();
        f.exe = stand_in(
            dir,
            &dyld,
            &f,
            mode,
            tabs,
            &me,
            test_path,
            std::process::id(),
        )
        .install()?
        .program()
        .to_path_buf();
        Ok(f)
    }

    /// Plays the user: the running fake acts on it within a few milliseconds.
    pub fn act(&self, action: UserAction) -> std::io::Result<()> {
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.ctl_file)?;
        writeln!(f, "{}", action.word())
    }

    /// The DevTools methods the fake was sent so far, in order.
    pub fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(&self.calls_file)
            .map(|s| s.lines().map(str::to_string).collect())
            .unwrap_or_default()
    }

    /// What every page script returns from now on (see [`FakeBrowser::eval_file`]).
    pub fn page_shows(&self, value: &Value) -> std::io::Result<()> {
        std::fs::write(&self.eval_file, value.to_string())
    }

    /// What `Browser.getHistograms` answers from now on: `Some(result)`, or a protocol error for `None`.
    pub fn histograms(&self, result: Option<&Value>) -> std::io::Result<()> {
        let path = self.eval_file.with_file_name(HISTOGRAMS_FILE);
        std::fs::write(
            path,
            result.map_or_else(|| "error".to_string(), Value::to_string),
        )
    }

    /// The arguments the fake was started with (empty until it started).
    pub fn args(&self) -> Vec<String> {
        std::fs::read_to_string(&self.args_file)
            .map(|s| s.lines().map(str::to_string).collect())
            .unwrap_or_default()
    }
}

/// Whether the fake ends: its parent is not the launcher the start script named, or is init (the launcher is gone, and
/// the fake is a child of init, or of a subreaper such as Linux's `PR_SET_CHILD_SUBREAPER` holders, which is not the
/// launcher either).
fn should_exit(parent: libc::pid_t, owner: libc::pid_t) -> bool {
    parent != owner || parent <= 1
}

/// The pid of this process's parent (it changes to the reaper's when the parent dies).
fn parent_pid() -> libc::pid_t {
    // SAFETY: getppid has no arguments and cannot fail.
    unsafe { libc::getppid() }
}

/// Becomes the fake browser when this process was started by [`FakeBrowser::install`]'s script; returns at once otherwise
/// (so the caller's marker test is harmless in a normal run). Never returns when it serves.
pub fn serve_if_requested() {
    let Ok(args_file) = std::env::var(ARGS_ENV) else {
        return;
    };
    let ignore = std::env::var(MODE_ENV).as_deref() == Ok("ignore");
    let tabs: usize = std::env::var(TABS_ENV)
        .ok()
        .and_then(|t| t.parse().ok())
        .unwrap_or(1);
    let url_file = std::env::var(URL_ENV).unwrap_or_default();
    apply_control();
    // The process that launches this fake, named by its start script (not read from the parent here: the launcher may be
    // gone already). When it is gone (a killed or timed-out test run, no guardian) the fake ends.
    let owner: libc::pid_t = std::env::var(OWNER_ENV)
        .ok()
        .and_then(|p| p.parse().ok())
        .unwrap_or_else(parent_pid);
    // An idle fake still quits when told to, and when its owner is gone (it would otherwise listen for ever, ER-14).
    std::thread::spawn(move || {
        loop {
            apply_control();
            if should_exit(parent_pid(), owner) {
                std::process::exit(0);
            }
            std::thread::sleep(TICK);
        }
    });
    let dir = std::fs::read_to_string(&args_file).ok().and_then(|s| {
        s.lines()
            .find_map(|l| l.strip_prefix("--user-data-dir=").map(PathBuf::from))
    });
    let (Some(dir), Ok(listener)) = (dir, TcpListener::bind("127.0.0.1:0")) else {
        std::process::exit(2)
    };
    let Ok(addr) = listener.local_addr() else {
        std::process::exit(2)
    };
    if std::fs::write(
        dir.join("DevToolsActivePort"),
        format!("{}\n/devtools/browser/fake\n", addr.port()),
    )
    .is_err()
    {
        std::process::exit(2);
    }
    for stream in listener.incoming().flatten() {
        let url_file = url_file.clone();
        std::thread::spawn(move || connection(stream, ignore, tabs, &url_file));
    }
    std::process::exit(0);
}

/// The user's actions so far (the fake is its own process, so process-wide flags are its state).
static WINDOW_CLOSED: AtomicBool = AtomicBool::new(false);
static CONNECTION_DROPPED: AtomicBool = AtomicBool::new(false);
static LOADS_STALLED: AtomicBool = AtomicBool::new(false);
static START_PAGE_SLOW: AtomicBool = AtomicBool::new(false);
static START_PAGE_FINISHED: AtomicBool = AtomicBool::new(false);
static NO_FRAME_TREE: AtomicBool = AtomicBool::new(false);
static NETWORK_SERVICE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(100);
static LOADS_ABORTED: AtomicBool = AtomicBool::new(false);
static PAGE_LIST_HELD: AtomicBool = AtomicBool::new(false);
static ATTACH_HELD: AtomicBool = AtomicBool::new(false);
static EVALUATE_HELD: AtomicBool = AtomicBool::new(false);
static ANSWERS_RELEASED: AtomicBool = AtomicBool::new(false);
static END_KEEPING_CONNECTION: AtomicBool = AtomicBool::new(false);
static DOWNLOADS_SLOW: AtomicBool = AtomicBool::new(false);
static DOWNLOADS_FINISHED: AtomicBool = AtomicBool::new(false);
/// How many downloads the page was told to start by itself so far.
static PAGE_DOWNLOADS: AtomicUsize = AtomicUsize::new(0);
static PAGE_KEEPS_DOWNLOADING: AtomicBool = AtomicBool::new(false);
static QUITS_WITH_LAST_TAB: AtomicBool = AtomicBool::new(false);
static CANCELS_IGNORED: AtomicBool = AtomicBool::new(false);
static CANCELS_REFUSED: AtomicBool = AtomicBool::new(false);
static DOWNLOADS_SILENT: AtomicBool = AtomicBool::new(false);
static CHILD_DOWNLOAD_FIRST: AtomicBool = AtomicBool::new(false);
static FLOOD_AFTER_DOWNLOAD: AtomicBool = AtomicBool::new(false);
static DOWNLOAD_BEHAVIOR_REFUSED: AtomicBool = AtomicBool::new(false);
/// The driver asked for download events (`Browser.setDownloadBehavior` with `eventsEnabled`).
static DOWNLOAD_EVENTS: AtomicBool = AtomicBool::new(false);
/// The guids (`G1`, `G2`, ...) of the downloads in progress: begun and neither denied nor cancelled yet.
static DOWNLOADS_LIVE: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
/// How many downloads began so far.
static DOWNLOADS_BEGUN: AtomicUsize = AtomicUsize::new(0);

/// The targets (`T1`, ...) closed over DevTools (`Target.closeTarget`).
static TARGETS_CLOSED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

fn closed_targets() -> std::sync::MutexGuard<'static, Vec<String>> {
    TARGETS_CLOSED.lock().unwrap_or_else(|e| e.into_inner())
}

fn live_downloads() -> std::sync::MutexGuard<'static, Vec<String>> {
    DOWNLOADS_LIVE.lock().unwrap_or_else(|e| e.into_inner())
}
/// The number of the last page opened over DevTools (its target id is `T<n>`).
static LAST_TARGET: AtomicUsize = AtomicUsize::new(0);

/// The id of the page's main frame (see [`UserAction::NoFrameTree`]).
fn main_frame() -> String {
    if NO_FRAME_TREE.load(Ordering::SeqCst) {
        format!("T{}", LAST_TARGET.load(Ordering::SeqCst))
    } else {
        "F".into()
    }
}
/// Pages opened over DevTools (`Target.createTarget`), besides the ones the browser started with.
static CREATED: AtomicUsize = AtomicUsize::new(0);

/// Notes a method the fake was sent (best effort: a test that reads it waits for what it expects).
fn record_call(method: &str) {
    let Ok(path) = std::env::var(CALLS_ENV) else {
        return;
    };
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
    {
        let _ = writeln!(f, "{method}");
    }
}

/// How much of the control file was there when this fake started: earlier actions were for an earlier browser.
static CONTROL_START: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

/// Applies the user's actions written since this fake started. Called before every answer too, so an action written
/// before a request is always seen by it.
fn apply_control() {
    let Ok(ctl) = std::env::var(CTL_ENV) else {
        return;
    };
    let words = std::fs::read_to_string(ctl).unwrap_or_default();
    let start = *CONTROL_START.get_or_init(|| words.len());
    // Each restart written so far is one more process (the file is read again before every answer, so it is a count).
    let restarts = words
        .get(start..)
        .unwrap_or("")
        .lines()
        .filter(|w| w.trim() == "restart-network-service")
        .count();
    NETWORK_SERVICE.store(
        100 + u32::try_from(restarts).unwrap_or(u32::MAX - 100),
        Ordering::SeqCst,
    );
    let page_downloads = words
        .get(start..)
        .unwrap_or("")
        .lines()
        .filter(|w| w.trim() == "start-download")
        .count();
    PAGE_DOWNLOADS.store(page_downloads, Ordering::SeqCst);
    for w in words.get(start..).unwrap_or("").lines() {
        match w.trim() {
            "close-window" => WINDOW_CLOSED.store(true, Ordering::SeqCst),
            "drop-connection" => CONNECTION_DROPPED.store(true, Ordering::SeqCst),
            "stall-loads" => LOADS_STALLED.store(true, Ordering::SeqCst),
            "slow-start-page" => START_PAGE_SLOW.store(true, Ordering::SeqCst),
            "finish-start-page" => START_PAGE_FINISHED.store(true, Ordering::SeqCst),
            "no-frame-tree" => NO_FRAME_TREE.store(true, Ordering::SeqCst),
            "abort-loads" => LOADS_ABORTED.store(true, Ordering::SeqCst),
            "hold-page-list" => PAGE_LIST_HELD.store(true, Ordering::SeqCst),
            "hold-attach" => ATTACH_HELD.store(true, Ordering::SeqCst),
            "hold-evaluate" => EVALUATE_HELD.store(true, Ordering::SeqCst),
            "release-answers" => ANSWERS_RELEASED.store(true, Ordering::SeqCst),
            "end-keeping-connection" => END_KEEPING_CONNECTION.store(true, Ordering::SeqCst),
            "slow-downloads" => DOWNLOADS_SLOW.store(true, Ordering::SeqCst),
            "finish-downloads" => DOWNLOADS_FINISHED.store(true, Ordering::SeqCst),
            "keep-downloading" => PAGE_KEEPS_DOWNLOADING.store(true, Ordering::SeqCst),
            "quit-with-last-tab" => QUITS_WITH_LAST_TAB.store(true, Ordering::SeqCst),
            "ignore-cancels" => CANCELS_IGNORED.store(true, Ordering::SeqCst),
            "refuse-cancels" => CANCELS_REFUSED.store(true, Ordering::SeqCst),
            "silent-downloads" => DOWNLOADS_SILENT.store(true, Ordering::SeqCst),
            "child-download-first" => CHILD_DOWNLOAD_FIRST.store(true, Ordering::SeqCst),
            "flood-after-download" => FLOOD_AFTER_DOWNLOAD.store(true, Ordering::SeqCst),
            "refuse-download-behavior" => DOWNLOAD_BEHAVIOR_REFUSED.store(true, Ordering::SeqCst),
            "quit" => std::process::exit(0),
            _ => {}
        }
    }
}

/// After the handshake the connection is polled on a socket that does not block, never with a receive timeout: Winsock leaves a
/// socket "in an indeterminate state" after a receive that timed out (`SO_RCVTIMEO`, learn.microsoft.com, read 2026-11-28).
fn ready_for_polling(ws: &tungstenite::WebSocket<std::net::TcpStream>) {
    let _ = ws.get_ref().set_read_timeout(None);
    let _ = ws.get_ref().set_nonblocking(true);
}

/// Nothing to read: wait one tick, and write what a send left queued (a send on a non-blocking socket may only queue).
fn idle(ws: &mut tungstenite::WebSocket<std::net::TcpStream>) {
    std::thread::sleep(TICK);
    let _ = ws.flush();
}

/// A send went out, or is queued behind a full socket (non-blocking); only a real failure is false.
fn sent(r: tungstenite::Result<()>) -> bool {
    match r {
        Ok(()) => true,
        Err(tungstenite::Error::Io(e)) => e.kind() == std::io::ErrorKind::WouldBlock,
        Err(_) => false,
    }
}

/// Planted: the first `what` of this fake comes 21 s late.
fn late(what: &str) {
    static DONE: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    if std::env::var_os("PLANT_LATE").is_none() {
        return;
    }
    let mut done = DONE.lock().unwrap_or_else(|e| e.into_inner());
    if !done.iter().any(|d| d == what) {
        done.push(what.to_string());
        record_call(&format!("planted: {what} 21 s late"));
        std::thread::sleep(Duration::from_secs(21));
    }
}

/// The fake's side of the WebSocket upgrade (bounded by [`HANDSHAKE`]), then the connection's tick: the tick is set only
/// after the handshake. A tick during the handshake gave up on a client whose upgrade request came later than one tick (a loaded
/// runner) and dropped the connection (Spotter's copy of this fake, Windows CI runs 19116 and 19657, os error 10053;
/// Debrief's driver had the same, "Handshake not finished").
fn handshake(stream: std::net::TcpStream) -> Option<tungstenite::WebSocket<std::net::TcpStream>> {
    // Bounded far above any scheduling delay, so a client that never sends its upgrade request cannot hold the thread.
    let _ = stream.set_read_timeout(Some(HANDSHAKE));
    let ws = tungstenite::accept(stream).ok()?;
    ready_for_polling(&ws);
    Some(ws)
}

fn connection(stream: std::net::TcpStream, ignore: bool, tabs: usize, url_file: &str) {
    let Some(mut ws) = handshake(stream) else {
        return;
    };
    // What a real browser may also send: a ping, and a text the client does not understand.
    let _ = ws.send(Message::Ping(Vec::new().into()));
    let _ = ws.send(Message::text("not json"));
    let _ = ws.send(Message::text(r#"{"neither": "a reply nor an event"}"#));
    let mut told_closed = false;
    let mut told_finished = false;
    let mut page_downloads_started = 0;
    // Applies the user's actions; false when the connection is to end. The browser reports a closed window once, as
    // Chrome does: the page's session detaches and its target is destroyed.
    let mut user_acts = |ws: &mut tungstenite::WebSocket<std::net::TcpStream>| -> bool {
        apply_control();
        if CONNECTION_DROPPED.load(Ordering::SeqCst) {
            late("the end of the connection");
            let _ = ws.close(None);
            let _ = ws.flush();
            return false;
        }
        if START_PAGE_SLOW.load(Ordering::SeqCst)
            && START_PAGE_FINISHED.load(Ordering::SeqCst)
            && !told_finished
        {
            told_finished = true;
            late("the end of the first navigation");
            let ev = json!({"method": "Page.frameStoppedLoading", "sessionId": "S1", "params": {"frameId": main_frame()}});
            if !sent(ws.send(Message::text(ev.to_string()))) {
                return false;
            }
        }
        // A page that keeps downloading starts the next one when one ends, until its tab is closed.
        if PAGE_KEEPS_DOWNLOADING.load(Ordering::SeqCst)
            && closed_targets().is_empty()
            && live_downloads().is_empty()
            && !begin_download(ws, &main_frame(), true)
        {
            return false;
        }
        while page_downloads_started < PAGE_DOWNLOADS.load(Ordering::SeqCst) {
            page_downloads_started += 1;
            if !begin_download(ws, &main_frame(), DOWNLOADS_SLOW.load(Ordering::SeqCst)) {
                return false;
            }
        }
        if DOWNLOADS_FINISHED.load(Ordering::SeqCst) {
            let live = live_downloads().clone();
            if !live.iter().all(|guid| end_download(ws, guid)) {
                return false;
            }
        }
        if WINDOW_CLOSED.load(Ordering::SeqCst) && !told_closed {
            told_closed = true;
            late("the closed window");
            for ev in [
                json!({"method": "Target.detachedFromTarget", "params": {"sessionId": "S1", "targetId": "T1"}}),
                json!({"method": "Target.targetDestroyed", "params": {"targetId": "T1"}}),
            ] {
                if !sent(ws.send(Message::text(ev.to_string()))) {
                    return false;
                }
            }
        }
        true
    };
    loop {
        if !user_acts(&mut ws) {
            return;
        }
        let msg = match ws.read() {
            Ok(m) => m,
            Err(tungstenite::Error::Io(e))
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                idle(&mut ws);
                continue;
            }
            Err(_) => return,
        };
        let Message::Text(t) = msg else { continue };
        if !user_acts(&mut ws) {
            return;
        }
        let closed = WINDOW_CLOSED.load(Ordering::SeqCst);
        let Ok(req) = serde_json::from_str::<Value>(t.as_str()) else {
            continue;
        };
        let method = req["method"].as_str().unwrap_or("");
        record_call(method);
        if matches!(
            method,
            "SystemInfo.getProcessInfo"
                | "Runtime.evaluate"
                | "Debug.flood"
                | "Page.navigateToHistoryEntry"
        ) {
            late(method);
        }
        if method == "Debug.hang" {
            // Never answered (a reply nobody waits for is sent instead): the caller's time limit ends the wait.
            let _ = ws.send(Message::text(r#"{"id": 4294967295, "result": {}}"#));
            continue;
        }
        if method == "Debug.flood" {
            // More events than the client keeps.
            for i in 0..1100 {
                let ev = json!({"method": "Debug.event", "params": {"n": i}});
                if !sent(ws.send(Message::text(ev.to_string()))) {
                    return;
                }
            }
        }
        // The first navigation still running (`UserAction::SlowStartPage`): reported before the reply to `Page.enable`.
        let starting =
            START_PAGE_SLOW.load(Ordering::SeqCst) && !START_PAGE_FINISHED.load(Ordering::SeqCst);
        if method == "Page.enable" && starting {
            // A child frame's navigation first: only the main frame's (frame `F`, see `Page.getFrameTree`) is waited for.
            for (frame, loader) in [("C".to_string(), "LC"), (main_frame(), "L0")] {
                let ev = json!({"method": "Page.frameStartedNavigating", "sessionId": "S1", "params": {
                    "frameId": frame, "loaderId": loader, "url": "about:blank", "navigationType": "differentDocument"}});
                if !sent(ws.send(Message::text(ev.to_string()))) {
                    return;
                }
            }
        }
        if method == "Browser.setDownloadBehavior" {
            DOWNLOAD_EVENTS.store(
                req["params"]["eventsEnabled"].as_bool() == Some(true),
                Ordering::SeqCst,
            );
        }
        if method == "Browser.cancelDownload" && CANCELS_IGNORED.load(Ordering::SeqCst) {
            continue;
        }
        let download = method == "Page.navigate"
            && !starting
            && !LOADS_ABORTED.load(Ordering::SeqCst)
            && req["params"]["url"]
                .as_str()
                .is_some_and(|u| u.ends_with(".zip"));
        let url = || std::fs::read_to_string(url_file).unwrap_or_else(|_| "about:blank".into());
        let on_page = req.get("sessionId").is_some() || method == "Target.getTargetInfo";
        // `Browser.getHistograms` answers from `histograms.json` beside the eval file ([`FakeBrowser::histograms`]):
        // `error` is a protocol error, JSON is the result, no file is a reply without histograms.
        let histograms = (method == "Browser.getHistograms")
            .then(|| {
                std::env::var(EVAL_ENV).ok().and_then(|p| {
                    std::fs::read_to_string(Path::new(&p).with_file_name(HISTOGRAMS_FILE)).ok()
                })
            })
            .flatten();
        let mut reply = if method == "Page.getFrameTree" && NO_FRAME_TREE.load(Ordering::SeqCst) {
            json!({"id": req["id"], "error": {"code": -32000, "message": "no frame tree"}})
        } else if method == "Browser.setDownloadBehavior"
            && DOWNLOAD_BEHAVIOR_REFUSED.load(Ordering::SeqCst)
        {
            DOWNLOAD_EVENTS.store(false, Ordering::SeqCst);
            json!({"id": req["id"], "error": {"code": -32000, "message": "download behavior refused"}})
        } else if method == "Browser.cancelDownload"
            && (CANCELS_REFUSED.load(Ordering::SeqCst)
                || !live_downloads()
                    .iter()
                    .any(|g| Some(g.as_str()) == req["params"]["guid"].as_str()))
        {
            live_downloads().retain(|g| Some(g.as_str()) != req["params"]["guid"].as_str());
            json!({"id": req["id"], "error": {"code": -32602, "message": "No download item found for the given GUID"}})
        } else if histograms.as_deref() == Some("error") {
            json!({"id": req["id"], "error": {"code": -32601, "message": "'Browser.getHistograms' wasn't found"}})
        } else if let Some(h) = histograms
            .as_deref()
            .and_then(|t| serde_json::from_str::<Value>(t).ok())
        {
            json!({"id": req["id"], "result": h})
        } else if closed && on_page {
            // The window is gone: its page answers no more, as Chrome answers for a closed target.
            json!({"id": req["id"], "error": {"code": -32001, "message": "No session or target with given id found"}})
        } else {
            let result = match method {
                "Target.createTarget" => {
                    let n = tabs + CREATED.fetch_add(1, Ordering::SeqCst) + 1;
                    LAST_TARGET.store(n, Ordering::SeqCst);
                    json!({"targetId": format!("T{n}")})
                }
                "Target.attachToTarget" => json!({"sessionId": "S1"}),
                "Browser.getWindowForTarget" => json!({"windowId": 1}),
                "Target.getTargets" => {
                    // The start page(s) first, then the pages opened over DevTools; a closed window has none.
                    let open = if closed {
                        0
                    } else {
                        tabs + CREATED.load(Ordering::SeqCst)
                    };
                    let gone = closed_targets();
                    json!({"targetInfos": (0..open).map(|i| format!("T{}", i + 1)).filter(|t| !gone.contains(t)).map(|t| json!({"targetId": t, "type": "page", "url": "about:blank"})).collect::<Vec<_>>()})
                }
                "Target.closeTarget" => {
                    closed_targets().extend(req["params"]["targetId"].as_str().map(str::to_string));
                    json!({"success": true})
                }
                "Target.getTargetInfo" => json!({"targetInfo": {"url": url(), "title": "fake"}}),
                "Runtime.evaluate"
                    if req["params"]["expression"].as_str() == Some("document.readyState") =>
                {
                    json!({"result": {"value": "complete"}})
                }
                "Runtime.evaluate" => {
                    let v: Value = std::env::var(EVAL_ENV)
                        .ok()
                        .and_then(|p| std::fs::read_to_string(p).ok())
                        .and_then(|t| serde_json::from_str(&t).ok())
                        .unwrap_or(Value::Null);
                    match v.get("exception").and_then(Value::as_str) {
                        Some(e) => json!({"result": {}, "exceptionDetails": {"text": e}}),
                        None => json!({"result": {"value": v}}),
                    }
                }
                "Page.captureScreenshot" => json!({"data": "iVBORw0KGgo="}),
                "Page.getFrameTree" => json!({"frameTree": {"frame": {"id": "F"}}}),
                "Page.getNavigationHistory" => {
                    json!({"currentIndex": 1, "entries": [{"id": 1}, {"id": 2}]})
                }
                "SystemInfo.getProcessInfo" => json!({"processInfo": [
                    {"type": "browser", "id": 1},
                    {"type": "network.mojom.NetworkService", "id": NETWORK_SERVICE.load(Ordering::SeqCst)},
                ]}),
                "Page.navigate" if starting || LOADS_ABORTED.load(Ordering::SeqCst) => {
                    json!({"frameId": main_frame(), "loaderId": "L1", "errorText": "net::ERR_ABORTED", "isDownload": false})
                }
                "Page.navigate" if download => {
                    json!({"frameId": main_frame(), "loaderId": "L1", "errorText": "net::ERR_ABORTED", "isDownload": true})
                }
                "Page.navigate"
                    if req["params"]["url"]
                        .as_str()
                        .is_some_and(|u| u.contains("unreachable")) =>
                {
                    json!({"frameId": "F", "errorText": "net::ERR_NAME_NOT_RESOLVED"})
                }
                "Page.navigate" => {
                    if let Some(u) = req["params"]["url"].as_str() {
                        let _ = std::fs::write(url_file, u);
                    }
                    json!({"frameId": "F"})
                }
                _ => json!({}),
            };
            json!({"id": req["id"], "result": result})
        };
        if let Some(s) = req.get("sessionId") {
            reply["sessionId"] = s.clone();
        }
        hold_if_asked(&ws, method);
        if !sent(ws.send(Message::text(reply.to_string()))) {
            return;
        }
        if download {
            if CHILD_DOWNLOAD_FIRST.load(Ordering::SeqCst) && !begin_download(&mut ws, "C", false) {
                return;
            }
            let slow = DOWNLOADS_SLOW.load(Ordering::SeqCst);
            if !begin_download(&mut ws, &main_frame(), slow) {
                return;
            }
            if FLOOD_AFTER_DOWNLOAD.load(Ordering::SeqCst) {
                for i in 0..1100 {
                    let ev = json!({"method": "Debug.event", "params": {"n": i}});
                    if !sent(ws.send(Message::text(ev.to_string()))) {
                        return;
                    }
                }
            }
        }
        if method == "Browser.cancelDownload"
            && !end_download(&mut ws, req["params"]["guid"].as_str().unwrap_or(""))
        {
            return;
        }
        let loads = matches!(method, "Page.navigate" | "Page.navigateToHistoryEntry")
            && !download
            && !((starting || LOADS_ABORTED.load(Ordering::SeqCst)) && method == "Page.navigate");
        if loads && !closed && !LOADS_STALLED.load(Ordering::SeqCst) {
            let ev = json!({"method": "Page.loadEventFired", "sessionId": "S1", "params": {}});
            let _ = ws.send(Message::text(ev.to_string()));
        }
        if method == "Target.closeTarget"
            && QUITS_WITH_LAST_TAB.load(Ordering::SeqCst)
            && closed_targets().len() >= tabs + CREATED.load(Ordering::SeqCst)
        {
            std::process::exit(0);
        }
        if method == "Browser.close" && !live_downloads().is_empty() {
            // Chrome on macOS: the quit waits on a modal "download in progress" alert that nobody answers.
            record_call("Browser.close held by a download in progress");
            continue;
        }
        if method == "Browser.close" && !ignore {
            let _ = std::io::stdout().flush();
            std::process::exit(0);
        }
    }
}

/// Sends events; false when the connection failed.
fn report(ws: &mut tungstenite::WebSocket<std::net::TcpStream>, events: &[Value]) -> bool {
    events
        .iter()
        .all(|ev| sent(ws.send(Message::text(ev.to_string()))))
}

/// Whether the fake reports downloads: the driver asked for the events, and [`UserAction::SilentDownloads`] does not hold.
fn reports_downloads() -> bool {
    DOWNLOAD_EVENTS.load(Ordering::SeqCst) && !DOWNLOADS_SILENT.load(Ordering::SeqCst)
}

/// Starts a download of `frame` and reports it begun; the browser denies it at once unless it is `slow`
/// ([`UserAction::SlowDownloads`]). False when the connection failed.
fn begin_download(
    ws: &mut tungstenite::WebSocket<std::net::TcpStream>,
    frame: &str,
    slow: bool,
) -> bool {
    let guid = format!("G{}", DOWNLOADS_BEGUN.fetch_add(1, Ordering::SeqCst) + 1);
    live_downloads().push(guid.clone());
    let told = !reports_downloads()
        || report(
            ws,
            &[
                json!({"method": "Browser.downloadWillBegin", "params": {
                    "frameId": frame, "guid": guid, "url": "https://a.test/z.zip", "suggestedFilename": "z.zip"}}),
                json!({"method": "Browser.downloadProgress", "params": {
                    "guid": guid, "totalBytes": 10, "receivedBytes": 0, "state": "inProgress"}}),
            ],
        );
    record_call("download began");
    told && (slow || end_download(ws, &guid))
}

/// Ends the download `guid` if it is in progress (its denial, or `Browser.cancelDownload`) and reports it; false when the
/// connection failed.
fn end_download(ws: &mut tungstenite::WebSocket<std::net::TcpStream>, guid: &str) -> bool {
    let was_live = {
        let mut live = live_downloads();
        let before = live.len();
        live.retain(|g| g != guid);
        live.len() < before
    };
    if !was_live {
        return true;
    }
    record_call("download ended");
    !reports_downloads()
        || report(
            ws,
            &[json!({"method": "Browser.downloadProgress", "params": {
                "guid": guid, "totalBytes": 10, "receivedBytes": 0, "state": "canceled"}})],
        )
}

/// Holds the answer to `method` while the user asked for it ([`UserAction::HoldPageList`], [`UserAction::HoldAttach`])
/// until [`UserAction::ReleaseAnswers`]; on [`UserAction::EndKeepingConnection`] the process ends meanwhile and a `sleep`
/// it starts keeps the socket open (it stays in the browser's process group, so ending the tree ends it).
fn hold_if_asked(ws: &tungstenite::WebSocket<std::net::TcpStream>, method: &str) {
    let held = |m: &str| {
        !ANSWERS_RELEASED.load(Ordering::SeqCst)
            && ((m == "Target.getTargets" && PAGE_LIST_HELD.load(Ordering::SeqCst))
                || (m == "Target.attachToTarget" && ATTACH_HELD.load(Ordering::SeqCst))
                || (m == "Runtime.evaluate" && EVALUATE_HELD.load(Ordering::SeqCst)))
    };
    if held(method) {
        record_call(&format!("held {method}"));
    }
    while held(method) {
        if END_KEEPING_CONNECTION.load(Ordering::SeqCst) {
            if let Ok(socket) = ws.get_ref().try_clone() {
                let _ = paddock_proc::command("sleep")
                    .arg("30")
                    .stdin(std::os::fd::OwnedFd::from(socket))
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::null())
                    .spawn();
            }
            std::process::exit(3);
        }
        std::thread::sleep(TICK);
        apply_control();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Regression: a client that sends its upgrade request many ticks after connecting still gets its connection. The
    /// quiet spell makes the old failure certain (the fake gave up after one tick and closed the connection); the
    /// client's read timeout only ends the quiet spell, it is not a wait for the server.
    #[test]
    fn the_fake_waits_for_a_late_handshake_and_then_ticks() {
        use std::io::Read;
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let mut raw = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        let (server, _) = l.accept().unwrap();
        let served = std::thread::spawn(move || {
            handshake(server).map(|ws| ws.get_ref().read_timeout().ok().flatten())
        });
        raw.set_read_timeout(Some(TICK * 50)).unwrap();
        let quiet = raw.read(&mut [0u8; 1]);
        assert!(
            matches!(&quiet, Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)),
            "the fake ended the connection before the client's handshake: {quiet:?}"
        );
        raw.set_read_timeout(Some(HANDSHAKE)).unwrap(); // hang guard only
        let url = format!("ws://127.0.0.1:{port}/devtools/browser/fake");
        tungstenite::client(url.as_str(), raw).expect("the late handshake completes");
        assert_eq!(
            served.join().unwrap(),
            Some(None),
            "the connection has no receive timeout once the handshake is done (Winsock: a timed-out receive leaves the socket in an indeterminate state, SO_RCVTIMEO)"
        );
    }

    #[test]
    fn the_fake_ends_when_its_parent_is_not_its_launcher() {
        assert!(!should_exit(4242, 4242), "the launcher is alive");
        assert!(should_exit(1, 4242), "reparented to init");
        assert!(
            should_exit(777, 4242),
            "reparented to a subreaper (Linux), not the launcher"
        );
        assert!(should_exit(1, 1), "a launcher that is init is no launcher");
        assert!(should_exit(0, 0));
    }

    /// Regression (macOS CI, nextest): the test binary finds its native libraries through `DYLD_FALLBACK_LIBRARY_PATH`,
    /// which the shell running the fake dropped, so every fake browser exited at once. The fake is run for real, with a stand-in in
    /// place of the test binary that writes the environment and the arguments it was given.
    #[test]
    fn the_fake_restores_every_loader_variable_and_marks_the_child() {
        let d = tempfile::tempdir().unwrap();
        let seen = d.path().join("seen");
        let me = paddock_testkit::StandIn::new(d.path(), "test-binary")
            .answers(
                paddock_testkit::Actions::new()
                    .writes_with(
                        &paddock_testkit::template_literal(&seen.display().to_string()),
                        "{environ}\nARGS={args}",
                    )
                    .exit(0),
            )
            .install()
            .unwrap();
        let dyld = vec![
            ("DYLD_LIBRARY_PATH".to_string(), "/a".to_string()),
            (
                "DYLD_FALLBACK_LIBRARY_PATH".to_string(),
                "/b:/c".to_string(),
            ),
        ];
        let f = FakeBrowser {
            exe: PathBuf::new(),
            args_file: d.path().join("args"),
            url_file: d.path().join("url"),
            ctl_file: d.path().join("ctl"),
            calls_file: d.path().join("calls"),
            eval_file: d.path().join("eval"),
        };
        let exe = stand_in(
            d.path(),
            &dyld,
            &f,
            "obey",
            1,
            me.program(),
            "x::fake",
            4242,
        )
        .install()
        .unwrap();
        let o = paddock_testkit::TestCommand::new(exe.program())
            .args(["--headless", "a b"])
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        let text = std::fs::read_to_string(&seen).unwrap();
        for want in [
            "DYLD_LIBRARY_PATH=/a".to_string(),
            "DYLD_FALLBACK_LIBRARY_PATH=/b:/c".to_string(),
            format!("{CHILD_ENV}=1"),
            format!("{EVAL_ENV}={}", d.path().join("eval").display()),
            format!("{OWNER_ENV}=4242"),
            "ARGS=x::fake --exact --nocapture".to_string(),
        ] {
            assert!(text.lines().any(|l| l == want), "{want} missing in {text}");
        }
        assert_eq!(
            std::fs::read_to_string(&f.args_file).unwrap(),
            "--headless\na b\n",
            "the command line, one argument per line"
        );
        assert!(DYLD_VARS.contains(&"DYLD_FALLBACK_LIBRARY_PATH"));
    }
}
