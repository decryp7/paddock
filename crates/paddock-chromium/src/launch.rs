//! Starting a browser: the command line, the profile (throwaway or kept) with an accent theme, and the supervised process
//! tree with its time and memory limits. The real user agent and the automation banner are kept on purpose: no stealth.

use crate::cdp::Connection;
use crate::discover::{Browser, Flavor};
use crate::page::Page;
use crate::{Error, Result};
use paddock_env::{There, known, there};
use paddock_jobs::CancelToken;
use paddock_jobs::time::{Clock, Deadline, SystemClock};
use paddock_proc::{
    ExitInfo, Leftover, Liveness, MemoryCap, Pace, Patience, ProcessId, Sampler, StartProbe,
    StartState, StartTime, StartWatch, Supervised, Watched,
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// The page the browser opens with; always the last argument of its command line.
pub const START_PAGE: &str = "about:blank";
/// How long a browser with a throwaway profile gets to quit by itself after `Browser.close` before its tree is ended. A
/// loaded Mac took up to 11.7 s (p95 6.3 s) to exit after answering (docs/benchmarks.md, "paddock-chromium:
/// Browser.close exit time"); past the grace the tree is ended, which is safe for a throwaway profile (it is deleted).
pub const CLOSE_GRACE: Duration = Duration::from_secs(5);
/// The grace of a kept profile ([`Profile::Persistent`]): ending Chrome by force during its shutdown can lose cookies or
/// a sign-in it is still writing, so it gets longer than the slowest exit measured under load (11.7 s). Closing or
/// dropping a kept-profile [`Chromium`] can therefore block for up to 20 s: adopters close or drop it off the UI thread
/// (ER-17).
pub const CLOSE_GRACE_KEPT: Duration = Duration::from_secs(20);

/// Runs `exe --version` to its end and returns how long it took: the first execution of a browser bundle on this machine,
/// made on its own so that a start that follows is not charged for it (ADR 0071; the same function as Spotter's copy of this
/// driver, both over [`paddock_proc::warm_up`]).
///
/// On macOS the first run of a freshly installed bundle is held before its first instruction while the OS assesses it
/// (XProtect, syspolicyd): 4.2 to 42 s for Chrome for Testing 156 on an idle Mac mini, with no CPU used and no child process,
/// and more on a loaded host. A process in that state cannot be judged by its CPU or its output, so this waits for the process
/// to end with no limit of its own: the caller's bound (a test runner's slow-timeout) is the guard. Failure says the exit
/// status and the browser's output.
///
/// macOS only: it returns `Ok(Duration::ZERO)` without starting anything elsewhere, because on Windows `chrome --version`
/// starts the browser (a window) and on Linux the first run is not held.
pub fn warm_up(exe: &Browser) -> Result<Duration> {
    if !cfg!(target_os = "macos") {
        return Ok(Duration::ZERO);
    }
    paddock_proc::warm_up(&exe.path, &["--version"]).map_err(Error::Launch)
}

/// The browser's own temp folder, inside its profile and emptied at each start: Chromium on macOS takes its temp folder from
/// [`MAC_TEMP_ENV`], so it never reads the user's temp folder. Chrome reads through its temp folder when it quits, and with a
/// full user temp folder (900,000 entries) that read outlasted [`CLOSE_GRACE`] and the browser was killed (Spotter's copy,
/// CI 8334, 8341, 8346).
pub const BROWSER_TEMP: &str = "browser-temp";

/// Chromium's own temp-folder override on macOS (`base::GetTempDir` reads it before `NSTemporaryDirectory`, which ignores
/// `TMPDIR`; base/files/file_util_apple.mm, read 2026-11-20). Other systems ignore it.
pub const MAC_TEMP_ENV: &str = "MAC_CHROMIUM_TMPDIR";

/// Makes [`BROWSER_TEMP`] inside `profile`, empty, and returns it.
fn browser_temp(profile: &Path) -> std::io::Result<PathBuf> {
    let t = profile.join(BROWSER_TEMP);
    if let There::NotKnown(why) = there(std::fs::remove_dir_all(&t)) {
        return Err(why);
    }
    std::fs::create_dir_all(&t)?;
    Ok(t)
}

/// The close grace for a profile kind: [`CLOSE_GRACE`] for a throwaway one, [`CLOSE_GRACE_KEPT`] for a kept one.
pub fn close_grace_for(profile: &Profile) -> Duration {
    match profile {
        Profile::Throwaway(_) => CLOSE_GRACE,
        Profile::Persistent(_) => CLOSE_GRACE_KEPT,
    }
}
/// How long [`Chromium::start_page`] waits for the page the browser opens with.
pub const START_PAGE_WAIT: Duration = Duration::from_secs(5);
/// How often the start-up and start-page waits look again (on the browser's clock).
const POLL: Duration = Duration::from_millis(50);
/// Set to `1` (by a CI job that runs as root in a container) to start the browser without its sandbox.
pub const NO_SANDBOX_ENV: &str = "PADDOCK_BROWSER_NO_SANDBOX";
/// The browser's error output is kept in this file inside the profile, so a failed start can say why.
const STDERR_FILE: &str = "browser-stderr.log";
/// At most this many bytes from the end of the browser's error output go into a message.
const STDERR_TAIL: usize = 600;
/// The prefix of every throwaway profile folder: `chromium-<pid>-<n>`.
const PROFILE_PREFIX: &str = "chromium-";

/// Where the browser window opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Window {
    /// A normal window, where the caller placed it (on a display, never off screen) or where the browser chooses.
    OnScreen(Option<WindowBounds>),
    /// A headful window moved off screen: behaves like a normal browser nobody looks at.
    OffScreen,
    /// New headless (`--headless=new`). Tests use it: no window on the desktop (rule 7).
    Headless,
}

/// A window's frame in the screen units the browser reads (points on macOS, device-independent pixels elsewhere).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowBounds {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// The browser's profile folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Profile {
    /// A fresh folder below this one (see [`profiles_dir`]), deleted when the browser ends.
    Throwaway(PathBuf),
    /// A per-purpose folder that keeps cookies between runs (signed-in research).
    Persistent(PathBuf),
}

/// Whether the browser runs inside its own sandbox.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sandbox {
    On,
    Off,
}

impl Sandbox {
    /// Chromium refuses to start as root ("Running as root without --no-sandbox is not supported"), which is how CI
    /// containers run. The sandbox is dropped only when the process is root AND [`NO_SANDBOX_ENV`] asks for it: a user's
    /// browser keeps its sandbox, and root without the opt-in still gets Chromium's own refusal.
    pub fn decide(env_value: Option<&str>, root: bool) -> Sandbox {
        if root && env_value.is_some_and(|v| !v.is_empty() && v != "0") {
            Sandbox::Off
        } else {
            Sandbox::On
        }
    }

    /// The decision for this process.
    pub fn from_environment() -> Sandbox {
        Sandbox::decide(
            paddock_env::var(NO_SANDBOX_ENV).as_deref(),
            running_as_root(),
        )
    }
}

#[cfg(unix)]
fn running_as_root() -> bool {
    // SAFETY: geteuid has no preconditions and cannot fail.
    unsafe { libc::geteuid() == 0 }
}

#[cfg(not(unix))]
fn running_as_root() -> bool {
    false
}

/// How the start judge reads the CPU time of the tree rooted at a process; `None`: the OS did not say.
pub type CpuSampler = Arc<dyn Fn(ProcessId) -> Option<Duration> + Send + Sync>;

/// Launch parameters.
#[derive(Clone)]
pub struct LaunchOptions {
    pub profile: Profile,
    pub window: Window,
    /// Window frame colour as `0xRRGGBB` (best effort; see [`theme_preferences`]).
    pub accent: Option<u32>,
    /// The browser tree is ended after this long on [`LaunchOptions::clock`], whatever it does.
    pub max_lifetime: Duration,
    /// The browser tree is ended when its memory (PSS on Linux) exceeds this many bytes.
    pub memory_cap: Option<u64>,
    /// A limit for the browser's disk cache (a kept profile must not grow without bound).
    pub disk_cache_bytes: Option<u64>,
    /// [`QUIET_FLAGS`] and [`QUIET_DISABLED_FEATURES`]: no GPU process, no component downloads, no throttling of a window
    /// nobody sees. For a browser that reads pages; an interactive window the user browses in may turn them off.
    pub quiet: bool,
    /// More switches (before the start page).
    pub extra_args: Vec<String>,
    /// When a browser that has not opened its DevTools port is stuck rather than slow (ADR 0031): a slow or starved start
    /// is waited for, only a browser that spins, does nothing or cannot be observed is given up on. The wall-clock cap is
    /// [`LaunchOptions::max_lifetime`], which runs from the process start.
    pub patience: Patience,
    /// Reads the CPU time of the browser's tree for the start judge; `None` uses the OS ([`paddock_proc::tree_cpu_time`]).
    /// A test passes its own, since a fake browser's real CPU time says nothing.
    pub cpu_sampler: Option<CpuSampler>,
    /// The clock of the time limit (a fake clock in tests runs it out without waiting).
    pub clock: Arc<dyn Clock>,
    /// How the memory cap measures the tree; `None` uses PSS / resident size.
    pub memory_sampler: Option<Sampler>,
}

impl std::fmt::Debug for LaunchOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LaunchOptions")
            .field("profile", &self.profile)
            .field("window", &self.window)
            .field("max_lifetime", &self.max_lifetime)
            .field("memory_cap", &self.memory_cap)
            .finish_non_exhaustive()
    }
}

impl LaunchOptions {
    /// Defaults: on screen where the browser chooses, quiet flags, 30 minutes, 4 GiB, no cache limit.
    pub fn new(profile: Profile) -> LaunchOptions {
        LaunchOptions {
            profile,
            window: Window::OnScreen(None),
            accent: None,
            max_lifetime: Duration::from_secs(30 * 60),
            memory_cap: Some(4 << 30),
            disk_cache_bytes: None,
            quiet: true,
            extra_args: Vec::new(),
            patience: Patience {
                tick: POLL,
                ..Patience::default()
            },
            cpu_sampler: None,
            clock: Arc::new(SystemClock),
            memory_sampler: None,
        }
    }
}

/// Switches that keep a browser quick and predictable on a cold, loaded machine (a CI runner, a VM without a GPU). None of
/// them changes what a page can detect about automation.
pub const QUIET_FLAGS: &[&str] = &[
    "--disable-gpu",
    "--disable-component-update",
    "--disable-default-apps",
    "--disable-domain-reliability",
    "--disable-breakpad",
    "--disable-hang-monitor",
    "--disable-background-networking",
    "--metrics-recording-only",
    "--no-service-autorun",
    "--disable-background-timer-throttling",
    "--disable-renderer-backgrounding",
    "--disable-backgrounding-occluded-windows",
];

/// Browser features the quiet browser starts without (in the one `--disable-features` switch, see [`command_line`]).
pub const QUIET_DISABLED_FEATURES: &[&str] = &[
    "Translate",
    "OptimizationHints",
    "MediaRouter",
    "AutofillServerCommunication",
    "msEdgeShopping",
    "msEdgeSync",
];

/// The switch that keeps a Chromium build (Chrome for Testing among them) from applying the field-trial testing config
/// it carries (`testing/variations/fieldtrial_testing_config.json`): experimental features that branded Chrome only gets
/// from the server for some users, and Puppeteer and Playwright turn off the same way. One of them is the network-service
/// sandbox on Windows (study `NetworkServiceSandboxWindows`), which could not start on Windows CI for a browser in the
/// runner's user folder: in all 12 Chrome logs of runs 7149 and 7154 the app-container access check failed ("Sandbox
/// cannot access executable", launch error 45, Windows error 5) and Chrome started the network service again,
/// unsandboxed. The lost loads of those runs started 3 to 4 s after the second start, when the profile's own requests
/// failed too (the sign-in request with `net::ERR_FAILED` instead of `net::ERR_NAME_NOT_RESOLVED`). With this switch,
/// CI run 7170 ran the real-browser tests five times on Windows (25 browsers) with none of these: no failed sandbox
/// start, no second start, no failed sign-in request, no `net::ERR_ABORTED`. Branded Chrome and Edge never apply the
/// testing config, so the switch is for [`Flavor::Chromium`] only. Read 2026-10-30 against Chrome for Testing 156.0.8078.47.
pub const NO_TESTING_FIELD_TRIALS: &str = "--disable-field-trial-config";

const DISABLE_FEATURES: &str = "--disable-features=";

/// The whole command line `flavor` starts with: every switch, then [`START_PAGE`] last. This is the only place the
/// arguments are assembled, so no switch can end up after the start page. `--enable-automation` keeps Chrome's
/// "controlled by automated test software" banner and `navigator.webdriver = true`; nothing hides either. Every feature to
/// turn off goes into one `--disable-features` switch, the caller's own (in [`LaunchOptions::extra_args`]) merged in, so
/// none is lost to a second switch.
pub fn command_line(
    flavor: Flavor,
    data_dir: &Path,
    opts: &LaunchOptions,
    sandbox: Sandbox,
) -> Vec<String> {
    let mut a = vec![
        "--remote-debugging-port=0".to_string(),
        format!("--user-data-dir={}", data_dir.display()),
        "--enable-automation".into(),
        "--no-first-run".into(),
        "--no-default-browser-check".into(),
        "--disable-sync".into(),
        "--disable-extensions".into(),
        "--password-store=basic".into(),
        "--use-mock-keychain".into(),
    ];
    match opts.window {
        Window::OnScreen(Some(w)) => {
            a.push(format!("--window-position={},{}", w.x, w.y));
            a.push(format!(
                "--window-size={},{}",
                w.width.max(1),
                w.height.max(1)
            ));
        }
        Window::OnScreen(None) => a.push("--window-size=1100,800".into()),
        Window::OffScreen => {
            a.push("--window-size=1100,800".into());
            a.push("--window-position=-32000,-32000".into());
        }
        Window::Headless => {
            a.push("--window-size=1100,800".into());
            a.push("--headless=new".into());
        }
    }
    if opts.quiet {
        a.extend(QUIET_FLAGS.iter().map(|f| f.to_string()));
    }
    if let Some(bytes) = opts.disk_cache_bytes {
        a.push(format!("--disk-cache-size={bytes}"));
    }
    if sandbox == Sandbox::Off {
        a.push("--no-sandbox".into());
        // Containers have a small /dev/shm.
        a.push("--disable-dev-shm-usage".into());
    }
    let mut disabled: Vec<String> = Vec::new();
    let mut disable = |f: &str| {
        if !f.is_empty() && !disabled.iter().any(|d| d == f) {
            disabled.push(f.to_string());
        }
    };
    if opts.quiet {
        QUIET_DISABLED_FEATURES.iter().for_each(|f| disable(f));
    }
    for x in &opts.extra_args {
        if let Some(list) = x.strip_prefix(DISABLE_FEATURES) {
            list.split(',').map(str::trim).for_each(&mut disable);
        }
    }
    if !disabled.is_empty() {
        a.push(format!("{DISABLE_FEATURES}{}", disabled.join(",")));
    }
    if flavor == Flavor::Chromium {
        a.push(NO_TESTING_FIELD_TRIALS.into());
    }
    a.extend(
        opts.extra_args
            .iter()
            .filter(|x| x.as_str() != START_PAGE && !x.starts_with(DISABLE_FEATURES))
            .cloned(),
    );
    a.push(START_PAGE.into());
    a
}

/// Whether a window can be shown: a headful window needs an X server or a Wayland compositor on Linux. Other platforms
/// always have a window system. Pure: `env` reads one variable.
pub fn check_display(
    window: Window,
    linux: bool,
    env: impl Fn(&str) -> Option<String>,
) -> Result<()> {
    let set = |k: &str| env(k).is_some_and(|v| !v.trim().is_empty());
    let display = set("DISPLAY") || set("WAYLAND_DISPLAY");
    if !linux || window == Window::Headless || display {
        return Ok(());
    }
    Err(Error::Launch(
        "there is no display to open the browser on (neither DISPLAY nor WAYLAND_DISPLAY is set); run the app in a desktop \
         session, or on a server under a virtual display such as `xvfb-run`"
            .into(),
    ))
}

/// The last part of the browser's error output as one bounded, printable line (empty when there is none).
pub fn stderr_tail(bytes: &[u8]) -> String {
    let start = bytes.len().saturating_sub(STDERR_TAIL);
    let text = String::from_utf8_lossy(&bytes[start..]);
    let lines: Vec<String> = text
        .lines()
        .map(|l| {
            l.chars()
                .filter(|c| !c.is_control())
                .collect::<String>()
                .trim()
                .to_string()
        })
        .filter(|l| !l.is_empty())
        .collect();
    lines.join(" | ")
}

/// Browser theme preferences that colour the window frame. Chrome and Edge read the user colour from
/// `browser.theme.user_color2` (ARGB integer) with a scheme and variant; the older `user_color` is written too.
pub fn theme_preferences(accent: u32) -> Value {
    let argb = (0xFF00_0000u32 | (accent & 0x00FF_FFFF)) as i32;
    json!({"browser": {"theme": {"user_color2": argb, "user_color": argb, "color_scheme2": 0, "color_variant2": 1}}})
}

/// Merges [`theme_preferences`] into `<data_dir>/Default/Preferences`, keeping everything else in it.
pub fn write_theme(data_dir: &Path, accent: u32) -> std::io::Result<()> {
    let dir = data_dir.join("Default");
    std::fs::create_dir_all(&dir)?;
    let file = dir.join("Preferences");
    // Settings that cannot be read are never replaced: they are the user's.
    let mut root: Value = match there(std::fs::read(&file)) {
        There::Yes(bytes) => known(
            "The browser's settings are damaged and start again",
            serde_json::from_slice::<serde_json::Map<String, Value>>(&bytes),
        )
        .map_or_else(|| json!({}), Value::Object),
        There::No => json!({}),
        There::NotKnown(why) => return Err(why),
    };
    merge(&mut root, theme_preferences(accent));
    std::fs::write(file, root.to_string())
}

fn merge(into: &mut Value, from: Value) {
    match (into, from) {
        (Value::Object(a), Value::Object(b)) => {
            for (k, v) in b {
                merge(a.entry(k).or_insert(Value::Null), v);
            }
        }
        (slot, v) => *slot = v,
    }
}

/// The folder for throwaway profiles in the app's cache folder.
pub fn profiles_dir(dirs: &paddock_env::AppDirs) -> PathBuf {
    dirs.cache().join("browser-profiles")
}

/// This process by identity, read once (`None` when the OS does not say when it started).
fn me() -> Option<ProcessId> {
    static ME: std::sync::OnceLock<Option<ProcessId>> = std::sync::OnceLock::new();
    *ME.get_or_init(|| ProcessId::of(std::process::id()))
}

/// A profile folder no other launch uses, named after its owner (this process: its pid and, as `s<µs>`, its start time,
/// so a later process that got the same pid is not taken for it, rule 53) and a counter (the clock alone is not enough:
/// two launches at once got the same folder on macOS).
fn unique_dir(base: &Path) -> PathBuf {
    static LAUNCHES: AtomicU64 = AtomicU64::new(0);
    let k = LAUNCHES.fetch_add(1, Ordering::Relaxed);
    let n = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let started = me().map_or(0, |m| m.started().as_micros());
    base.join(format!(
        "{PROFILE_PREFIX}{}-s{started}-{n}-{k}",
        std::process::id()
    ))
}

/// The owner a throwaway profile's name gives: its pid and, when the name has it (`s<µs>`, not 0), its start time.
fn owner_of(name: &str) -> Option<(u32, Option<StartTime>)> {
    let mut parts = name.strip_prefix(PROFILE_PREFIX)?.split('-');
    let pid = parts.next()?.parse::<u32>().ok()?;
    let started = parts
        .next()
        .and_then(|p| p.strip_prefix('s'))
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|s| *s != 0)
        .map(StartTime::from_micros);
    Some((pid, started))
}

/// A look at the owner a profile's name gives: by identity when the name has the start time (within the clock's slack: on
/// Linux two processes can read a start time a second apart, and a live owner's folder must never be taken for a dead
/// one's), else by pid. `Unknown` when the process table cannot be read.
fn owner_presence(pid: u32, started: Option<StartTime>) -> paddock_proc::Presence {
    match started {
        Some(s) => ProcessId::new(pid, s).presence_near(),
        None => paddock_proc::presence(pid),
    }
}

/// Removes throwaway profiles in `base` whose owner is gone (a crash, a kill; the owner by pid and start time, rule 53).
/// Each launch with a throwaway profile calls it; an app may also call it at start-up. Returns how many were removed. A
/// process counts as gone only when the OS said so: when the process table cannot be read nothing is known, every owner
/// counts as alive and nothing is removed.
pub fn sweep_profiles(base: &Path) -> usize {
    sweep_profiles_by_presence(base, &owner_presence)
}

/// [`sweep_profiles`] over a look at each owner (tests give one that cannot read the process table): only a proven
/// `Gone` makes a profile removable.
fn sweep_profiles_by_presence(
    base: &Path,
    look: &dyn Fn(u32, Option<StartTime>) -> paddock_proc::Presence,
) -> usize {
    sweep_profiles_with(base, me(), &|pid, started| {
        look(pid, started).may_be_alive()
    })
}

fn sweep_profiles_with(
    base: &Path,
    me: Option<ProcessId>,
    alive: &dyn Fn(u32, Option<StartTime>) -> bool,
) -> usize {
    let kept = "The profiles that earlier browsers left could not all be read";
    let rd = match there(std::fs::read_dir(base)) {
        There::Yes(rd) => rd,
        There::No => return 0,
        There::NotKnown(why) => {
            log::warn!("{kept}: {why}");
            return 0;
        }
    };
    let my_pid = std::process::id();
    let removed = rd
        .filter_map(|e| known(kept, e))
        .filter(|e| {
            let Some((pid, started)) = owner_of(&e.file_name().to_string_lossy()) else {
                return false;
            };
            // This process's own: by identity (within the clock's slack) when both are known, else by pid.
            let mine = pid == my_pid
                && match (started, me) {
                    (Some(s), Some(m)) => s.is_near(m.started()),
                    _ => true,
                };
            if mine || alive(pid, started) {
                return false;
            }
            match there(std::fs::remove_dir_all(e.path())) {
                There::Yes(()) | There::No => true,
                There::NotKnown(why) => {
                    log::warn!("The browser profile {} stays: {why}", e.path().display());
                    false
                }
            }
        })
        .count();
    if removed > 0 {
        log::info!("Removed {removed} browser profile folder(s) left by processes that are gone");
    }
    removed
}

/// Why a launched browser can no longer be used. Each is final: the browser is ended and a new one started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Gone {
    /// The process ended (the user quit the browser, it crashed, or a limit ended it: see [`Chromium::ended_by`]).
    Exited,
    /// The DevTools connection ended while the process still runs.
    Disconnected,
    /// The page was closed (the user closed its window or tab); on macOS the browser keeps running without a window.
    PageClosed,
}

/// How a browser's helper processes started ([`Chromium::helper_starts`]), from its histograms (names as in Chrome for
/// Testing 156.0.8078.47: `ChildProcess.Launched.UtilityProcessHash`, `ChildProcess.LaunchFailed.UtilityProcessErrorCode`,
/// `Chrome.SystemNetworkContextManager.NetworkSandboxLaunchFailed.ErrorCode` and `...NetworkSandboxState`).
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HelperStarts {
    /// Helper processes that started.
    pub started: u64,
    /// Tries that failed (each is followed by another).
    pub failed: u64,
    /// Tries of the sandboxed network service that failed.
    pub network_sandbox_failed: u64,
    /// Times the browser decided to run the network service unsandboxed because an earlier sandboxed start had failed
    /// (`NetworkSandboxState` bucket 4, `kDisabledBecauseOfFailedLaunch`).
    pub network_sandbox_given_up: u64,
}

impl HelperStarts {
    /// Pure: the counts from `Browser.getHistograms` lists.
    pub fn from_histograms(launch: &[Value], sandbox: &[Value]) -> HelperStarts {
        fn named<'a>(list: &'a [Value], name: &'a str) -> impl Iterator<Item = &'a Value> {
            list.iter()
                .filter(move |h| h.get("name").and_then(Value::as_str) == Some(name))
        }
        let count = |list: &[Value], name: &str| -> u64 {
            named(list, name)
                .filter_map(|h| h.get("count").and_then(Value::as_u64))
                .sum()
        };
        let given_up = named(
            sandbox,
            "Chrome.SystemNetworkContextManager.NetworkSandboxState",
        )
        .filter_map(|h| h.get("buckets").and_then(Value::as_array))
        .flatten()
        .filter(|b| b.get("low").and_then(Value::as_i64) == Some(4))
        .filter_map(|b| b.get("count").and_then(Value::as_u64))
        .sum();
        HelperStarts {
            started: count(launch, "ChildProcess.Launched.UtilityProcessHash"),
            failed: count(launch, "ChildProcess.LaunchFailed.UtilityProcessErrorCode"),
            network_sandbox_failed: count(
                sandbox,
                "Chrome.SystemNetworkContextManager.NetworkSandboxLaunchFailed.ErrorCode",
            ),
            network_sandbox_given_up: given_up,
        }
    }
}

/// Why the supervisor ended the browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndedBy {
    /// It still runs, or it ended by itself or on request.
    Nothing,
    /// [`LaunchOptions::max_lifetime`] passed.
    TimeLimit,
    /// [`LaunchOptions::memory_cap`] was exceeded.
    MemoryCap,
}

/// A running browser. Dropping it closes it (as a user would, then ends what is left) and removes a throwaway profile.
pub struct Chromium {
    // Field order matters: the connection closes before the process is ended and the profile removed.
    conn: Arc<Connection>,
    /// Shared with the time-limit watchdog, which ends the tree through it (on Windows that closes the kill-on-close job).
    process: Arc<Mutex<Supervised>>,
    dir: PathBuf,
    throwaway: bool,
    /// Cancelled when the browser ends on purpose: stops the time-limit watchdog.
    stop: CancelToken,
    timed_out: Arc<AtomicBool>,
    exe: Browser,
    /// `LaunchOptions::clock`: the time limit, the start-page wait and the pages' waits run on it.
    clock: Arc<dyn Clock>,
    /// Whether the last `Browser.close` was answered (`None` before a close sent one); see [`Chromium::close_answered`].
    close_answered: Option<bool>,
    /// `LaunchOptions::patience` and `cpu_sampler`: the browser's answers to the first commands after the start are
    /// judged with them ([`crate::answer`]).
    patience: Patience,
    cpu_sampler: Option<CpuSampler>,
    /// `LaunchOptions::max_lifetime`, for the message when it ended the browser during the start.
    max_lifetime: Duration,
    /// Set once the first page is open: the start is over, and later commands are waited for while the browser makes
    /// progress ([`Connection::call_watched`], user decision 763).
    opened: AtomicBool,
}

impl Chromium {
    /// Starts `exe` and connects to it. The sandbox follows [`Sandbox::from_environment`].
    pub fn launch(exe: &Browser, opts: &LaunchOptions) -> Result<Chromium> {
        Self::launch_with(exe, opts, Sandbox::from_environment())
    }

    /// [`Chromium::launch`] with the sandbox decided by the caller (tests run the root branch on any OS).
    pub fn launch_with(exe: &Browser, opts: &LaunchOptions, sandbox: Sandbox) -> Result<Chromium> {
        check_display(opts.window, cfg!(target_os = "linux"), |k| {
            paddock_env::var(k)
        })?;
        let (dir, throwaway) = match &opts.profile {
            Profile::Throwaway(base) => {
                sweep_profiles(base);
                (unique_dir(base), true)
            }
            Profile::Persistent(p) => (p.clone(), false),
        };
        std::fs::create_dir_all(&dir)
            .map_err(|e| Error::Launch(format!("the profile folder could not be created: {e}")))?;
        // An old one would name the port of a browser that is gone.
        let old = dir.join("DevToolsActivePort");
        if let There::NotKnown(why) = there(std::fs::remove_file(&old)) {
            return Err(Error::Launch(format!(
                "{} is the port file of an earlier browser and could not be removed: {why}. Close that browser, or delete the file",
                old.display()
            )));
        }
        if let Some(c) = opts.accent
            && let Err(e) = write_theme(&dir, c)
        {
            log::warn!("The browser frame colour could not be written: {e}");
        }
        let temp = match browser_temp(&dir) {
            Ok(t) => t,
            Err(e) => {
                cleanup(&dir, throwaway, &Leftover::Nobody);
                return Err(Error::Launch(format!(
                    "the browser's temp folder could not be created: {e}"
                )));
            }
        };
        let stderr = known(
            "What the browser says when it fails is not kept",
            std::fs::File::create(dir.join(STDERR_FILE)),
        )
        .map_or_else(std::process::Stdio::null, std::process::Stdio::from);
        let mut cmd = paddock_proc::command(&exe.path);
        cmd.env(MAC_TEMP_ENV, &temp);
        cmd.args(command_line(exe.flavor, &dir, opts, sandbox))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(stderr);
        let cap = opts.memory_cap.map(|limit| {
            let mut cap = MemoryCap::new(limit, "the browser");
            cap.sampler = opts.memory_sampler.clone();
            cap
        });
        // A throwaway profile goes with the browser even when this process is killed (its orphan guard); a kept one stays.
        let spawned = if throwaway {
            Supervised::spawn_owning_folder(cmd, cap, &dir)
        } else {
            match cap {
                Some(cap) => Supervised::spawn_capped(cmd, cap),
                None => Supervised::spawn(cmd),
            }
        };
        let process = match spawned {
            Ok(p) => Arc::new(Mutex::new(p)),
            Err(e) => {
                // It never started, so nobody uses it.
                cleanup(&dir, throwaway, &Leftover::Nobody);
                return Err(Error::Launch(e.to_string()));
            }
        };
        let stop = CancelToken::new();
        let timed_out = Arc::new(AtomicBool::new(false));
        // The limit runs from the process start, also while it starts.
        let started = watchdog(
            process.clone(),
            opts.clock.clone(),
            opts.max_lifetime,
            stop.clone(),
            timed_out.clone(),
        )
        .map_err(|e| Error::Launch(format!("nothing could watch its time limit: {e}")))
        .and_then(|()| connect(&dir, &process, opts, &timed_out))
        .and_then(|conn| {
            // The memory watcher looks every 200 ms, so a browser that is quick to start can be connected before its first
            // look: one look now, with the same cap and sampler, so "over the cap while it starts" does not depend on timing.
            over_cap_at_start(opts, lock(&process).id()).map_or(Ok(conn), Err)
        });
        match started {
            Ok(conn) => {
                conn.set_watch(browser_watch(&process, opts));
                Ok(Chromium {
                    conn: Arc::new(conn),
                    process,
                    dir,
                    throwaway,
                    stop,
                    timed_out,
                    exe: exe.clone(),
                    clock: opts.clock.clone(),
                    close_answered: None,
                    patience: opts.patience,
                    cpu_sampler: opts.cpu_sampler.clone(),
                    max_lifetime: opts.max_lifetime,
                    opened: AtomicBool::new(false),
                })
            }
            Err(e) => {
                stop.cancel();
                end_and_clean_up(&process, &dir, throwaway);
                Err(e)
            }
        }
    }

    fn proc(&self) -> MutexGuard<'_, Supervised> {
        lock(&self.process)
    }

    /// The executable that runs.
    pub fn exe(&self) -> &Browser {
        &self.exe
    }

    /// The process id (while running).
    pub fn pid(&self) -> Option<u32> {
        self.proc().id()
    }

    /// Whether the browser runs and the connection is open.
    pub fn is_running(&mut self) -> bool {
        self.proc().is_running() && !self.conn.is_closed()
    }

    /// The profile folder.
    pub fn profile_dir(&self) -> &Path {
        &self.dir
    }

    /// Whether the time limit or the memory cap ended the browser.
    pub fn ended_by(&self) -> EndedBy {
        if self.proc().stopped_over_memory().is_some() {
            EndedBy::MemoryCap
        } else if self.timed_out.load(Ordering::Acquire) {
            EndedBy::TimeLimit
        } else {
            EndedBy::Nothing
        }
    }

    /// Why the browser and its `page` can no longer be used, if so. No round trip to the browser (see [`Page::exists`]).
    pub fn gone(&mut self, page: &Page) -> Option<Gone> {
        if !self.proc().is_running() {
            Some(Gone::Exited)
        } else if self.conn.is_closed() {
            Some(Gone::Disconnected)
        } else {
            // The page's own end, read without the connection: a connection that closes after the check above is a
            // `Disconnected` at the next look, never a page the user closed (a race: 3 of 19 runs of the suite on Linux failed this way).
            page.detached().then_some(Gone::PageClosed)
        }
    }

    /// Opens another page (tab) to drive, beside the ones the browser has. As the browser's first page, its answers are
    /// waited for while it is alive and working ([`crate::answer`]); later, while it makes progress ([`Connection::call_watched`]).
    pub fn new_page(&self) -> Result<Page> {
        let page = Page::attach(
            self.conn.clone(),
            self.clock.clone(),
            &|session, method, params| self.ask(session, method, params, "opening a page"),
        )?;
        self.opened.store(true, Ordering::Release);
        Ok(page)
    }

    /// The page the browser opened with (its [`START_PAGE`]), to drive instead of opening a second one beside it: the
    /// window then has exactly one tab, and any further page is one the user opened. Waits up to [`START_PAGE_WAIT`] for
    /// it to appear; a browser that shows none by then gets a new page.
    pub fn start_page(&self) -> Result<Page> {
        let end = Deadline::after(self.clock.clone(), START_PAGE_WAIT);
        loop {
            if let Some(target) = self.first_page_target()? {
                let page = Page::adopt(
                    self.conn.clone(),
                    target,
                    self.clock.clone(),
                    &|session, method, params| {
                        self.ask(session, method, params, "opening the start page")
                    },
                )?;
                self.opened.store(true, Ordering::Release);
                return Ok(page);
            }
            if end.passed() {
                log::warn!(
                    "The browser showed no start page within {START_PAGE_WAIT:?}; a new one is opened"
                );
                return self.new_page();
            }
            #[expect(
                clippy::let_underscore_must_use,
                reason = "only a cancel ends a wait early, and this token has none"
            )]
            let _ = self.clock.wait(POLL, &CancelToken::new());
        }
    }

    /// How the browser's helper processes started so far, as the browser counts them in its own histograms
    /// ([`HelperStarts`]). `None` when the browser does not say: it does not know `Browser.getHistograms` (an experimental
    /// DevTools method) or answers without histograms. A helper that could not start is started again, and requests in
    /// flight on the first try are lost (see [`NO_TESTING_FIELD_TRIALS`]). For tests and diagnostics.
    #[doc(hidden)]
    pub fn helper_starts(&self) -> Result<Option<HelperStarts>> {
        let Some(launch) = self.histograms("ChildProcess.Launch")? else {
            return Ok(None);
        };
        let Some(sandbox) = self.histograms("Chrome.SystemNetworkContextManager.NetworkSandbox")?
        else {
            return Ok(None);
        };
        Ok(Some(HelperStarts::from_histograms(&launch, &sandbox)))
    }

    /// The histograms whose names contain `query`; `None` when the browser does not answer with a list.
    fn histograms(&self, query: &str) -> Result<Option<Vec<Value>>> {
        match self.conn.call(
            None,
            "Browser.getHistograms",
            json!({"query": query}),
            Duration::from_secs(5),
        ) {
            Ok(r) => Ok(r.get("histograms").and_then(Value::as_array).cloned()),
            Err(Error::Protocol(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Sends `method` and waits for its answer. Until the first page is open (the start), while the browser is alive and
    /// working (ADR 0071): judged on its process, its DevTools connection and its CPU time with the launch's patience,
    /// never a fixed deadline; the time limit ([`LaunchOptions::max_lifetime`]) is the overall bound. After the start, while
    /// it makes progress ([`Connection::call_watched`]): a browser that stopped working for the stall window ends the wait,
    /// a slow one that works does not (user decision 763). `phase` names the step in the log.
    fn ask(
        &self,
        session: Option<&str>,
        method: &str,
        params: Value,
        phase: &str,
    ) -> Result<Value> {
        if self.opened.load(Ordering::Acquire) {
            return self.call_watched(session, method, params);
        }
        let pending = self.conn.send(session, method, params)?;
        let mut life = BrowserLife {
            process: &self.process,
            dir: &self.dir,
            id: self.proc().process(),
            cpu: self.cpu_sampler.as_ref(),
            timed_out: &self.timed_out,
            max_lifetime: self.max_lifetime,
        };
        crate::answer::await_answer(&pending, method, phase, &mut life, self.patience)
    }

    /// Sends `method` and waits for its answer while the browser makes progress ([`Connection::call_watched`]). A browser
    /// ended by one of its limits meanwhile is named in the log.
    fn call_watched(&self, session: Option<&str>, method: &str, params: Value) -> Result<Value> {
        let reply = self.conn.call_watched(session, method, params);
        if matches!(reply, Err(Error::Closed)) && self.timed_out.load(Ordering::Acquire) {
            log::warn!(
                "The browser was ended by its time limit ({} s) while {method} was owed",
                self.max_lifetime.as_secs()
            );
        }
        reply
    }

    fn pages(&self) -> Result<Vec<Value>> {
        let r = self.ask(None, "Target.getTargets", json!({}), "listing the pages")?;
        Ok(page_targets(&r))
    }

    fn first_page_target(&self) -> Result<Option<String>> {
        let pages = self.pages()?;
        let blank = pages
            .iter()
            .find(|i| i.get("url").and_then(Value::as_str) == Some(START_PAGE));
        Ok(blank
            .or(pages.first())
            .and_then(|i| i.get("targetId").and_then(Value::as_str))
            .map(str::to_string))
    }

    /// The number of open pages (tabs and windows); a page the user opened shows up here.
    pub fn page_count(&self) -> Result<usize> {
        Ok(self.pages()?.len())
    }

    /// Closes the browser the way a user would: sends `Browser.close` and waits for the exit, all within the one `grace`; then ends
    /// what is left of the tree and removes a throwaway profile. A browser that reported a download has its tabs closed and its
    /// downloads ended first, in at most half of the grace whatever their number, so one that does not comply still has time to quit.
    /// For a kept profile this means that after any reported download the open tabs are closed before the browser quits, so Chrome
    /// may not offer to restore them at its next start.
    ///
    /// Chrome on macOS holds a quit that finds a download in progress on a modal alert nobody answers (`NSAlert runModal`; CI run
    /// 11032 waited 300 s), and from then on answers no DevTools command, so a cancel after `Browser.close` cannot help. What is
    /// left: a browser's very first download can begin in the moment between the look and `Browser.close`; and a page that started
    /// many downloads still held the quit in 3 of 980 closes although every reported download had ended (cause open,
    /// docs/lessons.md). The tree is then ended when the grace is over.
    /// Ending a browser that is still starting by force can leave a copy of it
    /// behind on macOS (the code-sign clone), so every normal end comes through here. Returns true when it exited by itself.
    /// Idempotent.
    pub fn close_gracefully(&mut self, grace: Duration) -> bool {
        let end = Instant::now() + grace;
        self.stop.cancel();
        let mut exited = !self.proc().is_running();
        if !exited && !self.conn.is_closed() {
            let tabs = self.end_downloads(grace / 2);
            let left = || end.saturating_duration_since(Instant::now());
            let unsent = std::thread::current()
                .name()
                .is_some_and(|n| n.contains("planted_not_sent"));
            if unsent {
                eprintln!("planted: no Browser.close is sent");
            }
            if tabs != Tabs::BrowserQuit && !unsent {
                let answer = self.conn.call(
                    None,
                    "Browser.close",
                    json!({}),
                    left().min(Duration::from_secs(2)),
                );
                self.close_answered = close_answered_of(&answer, tabs);
                if let Err(e) = answer {
                    // Not an error to the caller (a closing browser may drop the connection before it answers), but the
                    // reason a close was slow or forced.
                    log::debug!("Browser.close was not answered: {e}");
                }
            }
            exited = self.wait_exit(left());
        }
        if !exited {
            log::warn!(
                "The browser did not quit within {grace:?} after Browser.close (answered within the grace: {:?}) and is ended",
                self.close_answered
            );
        }
        let not_ended = std::thread::current()
            .name()
            .is_some_and(|n| n.contains("planted_not_ended"));
        if not_ended {
            eprintln!("planted: the browser is not ended");
            return exited;
        }
        end_and_clean_up(&self.process, &self.dir, self.throwaway);
        exited
    }

    /// Waits, at most `allowed`, until the browser's process ended; whether it did.
    fn wait_exit(&self, allowed: Duration) -> bool {
        let end = Instant::now() + allowed;
        loop {
            if !self.proc().is_running() {
                return true;
            }
            if Instant::now() >= end {
                self.conn.ran_out(allowed);
                return false;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    /// Makes sure the `Browser.close` that follows finds no download in progress, within `budget`: cancels the downloads in
    /// progress, closes the tabs, so that no page starts another one, and cancels what began meanwhile. The tabs get at most half
    /// of the budget, so one that does not close leaves time for the downloads. Only for a browser that reported a download at
    /// all. What is left when the budget is over is logged and the close goes on. Returns how the tabs ended.
    fn end_downloads(&self, budget: Duration) -> Tabs {
        let begun = self.conn.downloads_begun();
        if begun == 0 {
            return Tabs::Kept;
        }
        let start = Instant::now();
        log::info!(
            "{begun} download(s) began in this browser: ending the ones in progress and closing its tabs before Browser.close, at most {budget:?}"
        );
        self.conn.cancel_downloads();
        let tabs = self.close_tabs(budget / 2);
        if tabs == Tabs::BrowserQuit {
            log::info!(
                "The browser quit with its last tab after {:?}",
                start.elapsed()
            );
            return tabs;
        }
        let live = self
            .conn
            .end_downloads(budget.saturating_sub(start.elapsed()));
        if live.is_empty() && tabs == Tabs::Closed {
            log::info!("No tab and no download is left after {:?}", start.elapsed());
        } else {
            log::warn!(
                "Before Browser.close, after {:?}: tabs {tabs:?}, {} download(s) in progress {live:?}; it may not end the browser",
                start.elapsed(),
                live.len()
            );
        }
        tabs
    }

    /// Closes every tab, the ones that open meanwhile too, in at most `budget`.
    fn close_tabs(&self, budget: Duration) -> Tabs {
        let start = Instant::now();
        let left = || budget.saturating_sub(start.elapsed());
        let mut asked = std::collections::HashSet::new();
        loop {
            let pages = match self.conn.call(None, "Target.getTargets", json!({}), left()) {
                Ok(r) => page_targets(&r),
                Err(Error::Closed) => return Tabs::BrowserQuit,
                Err(e) => {
                    log::debug!("The tabs could not be listed before the close: {e}");
                    return Tabs::Unknown;
                }
            };
            if pages.is_empty() {
                return Tabs::Closed;
            }
            if left().is_zero() {
                return Tabs::Open(pages.len());
            }
            // per-item: `Target.closeTarget` takes one tab and DevTools has no bulk form; no answer is waited for, the next list is.
            for id in pages
                .iter()
                .filter_map(|p| p.get("targetId").and_then(Value::as_str))
            {
                if asked.insert(id.to_string()) {
                    #[expect(
                        clippy::let_underscore_must_use,
                        reason = "the next list of tabs shows whether it is closed"
                    )]
                    let _ = self
                        .conn
                        .send(None, "Target.closeTarget", json!({"targetId": id}));
                }
            }
            std::thread::sleep(Duration::from_millis(25).min(left()));
        }
    }

    /// How many downloads the browser reported begun so far (tests wait for a page's own download to begin).
    #[doc(hidden)]
    pub fn downloads_begun(&self) -> u64 {
        self.conn.downloads_begun()
    }

    /// Whether the browser answered the last `Browser.close` that [`close_gracefully`](Self::close_gracefully) sent
    /// (`None` when none was sent: the browser or its connection had ended already, or it quit when its last tab was closed).
    /// `Some(false)` is "no answer within the time left of the grace": a late answer is not seen, so it does not mean the browser never
    /// took the request (a starved machine spends the grace before the answer is heard).
    pub fn close_answered(&self) -> Option<bool> {
        self.close_answered
    }

    /// The grace [`close`](Self::close) gives this browser: [`CLOSE_GRACE`], or [`CLOSE_GRACE_KEPT`] for a kept profile.
    pub fn close_grace(&self) -> Duration {
        if self.throwaway {
            CLOSE_GRACE
        } else {
            CLOSE_GRACE_KEPT
        }
    }

    /// [`close_gracefully`](Self::close_gracefully) with [`close_grace`](Self::close_grace).
    pub fn close(&mut self) -> bool {
        self.close_gracefully(self.close_grace())
    }

    /// Ends the browser tree at once.
    pub fn kill(&mut self) {
        self.stop.cancel();
        self.proc().kill().logged("the browser");
    }
}

impl Drop for Chromium {
    fn drop(&mut self) {
        self.close();
    }
}

/// What [`Chromium::close_answered`] records for the answer to `Browser.close`: `Some(true)` when it came, `Some(false)` when the call
/// ended without one (an answer that is late is none: the call has only what is left of the grace), and `None` when the browser quit on
/// its own once its tabs were closed, before it read the command. A pure function, so the mapping is tested without a clock.
fn close_answered_of<T>(answer: &Result<T>, tabs: Tabs) -> Option<bool> {
    match answer {
        Err(Error::Closed) if tabs != Tabs::Kept => None,
        answer => Some(answer.is_ok()),
    }
}

/// How the tabs of a browser about to be closed ended ([`Chromium::end_downloads`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tabs {
    /// None was closed: the browser never reported a download.
    Kept,
    /// All are closed.
    Closed,
    /// This many were still open at the last look.
    Open(usize),
    /// The browser did not list them in time: how many are open is not known.
    Unknown,
    /// The connection ended while they were being closed: the browser quit with its last tab.
    BrowserQuit,
}

/// The pages (tabs and windows) in an answer to `Target.getTargets`.
fn page_targets(reply: &Value) -> Vec<Value> {
    reply
        .get("targetInfos")
        .and_then(Value::as_array)
        .map(|t| {
            t.iter()
                .filter(|i| i.get("type").and_then(Value::as_str) == Some("page"))
                .cloned()
                .collect()
        })
        .unwrap_or_default()
}

/// The launch error when the browser `pid` uses more than the cap right after it connected.
fn over_cap_at_start(opts: &LaunchOptions, pid: Option<u32>) -> Option<Error> {
    let (limit, pid) = (opts.memory_cap?, pid?);
    let used = opts
        .memory_sampler
        .as_ref()
        .map_or_else(|| paddock_proc::tree_memory(pid), |sample| sample(pid));
    (used > limit)
        .then(|| Error::Launch("the browser used more memory than allowed while it started".into()))
}

/// The supervised browser; a panic elsewhere while it was held does not stop it from being ended.
fn lock(p: &Mutex<Supervised>) -> MutexGuard<'_, Supervised> {
    p.lock().unwrap_or_else(|e| e.into_inner())
}

/// Ends the tree when `max` passed on `clock`, even if nobody calls anything. Stops when `stop` is cancelled.
fn watchdog(
    process: Arc<Mutex<Supervised>>,
    clock: Arc<dyn Clock>,
    max: Duration,
    stop: CancelToken,
    timed_out: Arc<AtomicBool>,
) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("chromium-watchdog".into())
        .spawn(move || {
            if clock.wait(max, &stop).is_ok() && !stop.is_cancelled() {
                log::warn!("The browser reached its time limit ({max:?}) and is ended");
                timed_out.store(true, Ordering::Release);
                // Through the Supervised: the tree and, on Windows, its kill-on-close job.
                lock(&process).kill().logged("the browser");
            }
        })
        .map(drop)
}

/// Ends processes that still name the throwaway profile after the tree was ended: a helper that left the browser's process
/// group (a crash handler that daemonised) would otherwise outlive it. The folder name is unique to this launch, so only
/// this browser's processes match. Returns who is left of them.
pub(crate) fn end_leftovers(dir: &Path) -> Leftover {
    let found = paddock_proc::processes_mentioning(&dir.to_string_lossy());
    #[cfg(all(test, unix))]
    let found = found.filter(|_| !tests::BLIND.get());
    let Some(found) = found else {
        let why =
            "the process table could not be read, so whether a helper still runs is not known";
        return Leftover::NotKnown(why.into());
    };
    for &id in &found {
        log::warn!("A browser helper ({id}) outlived the browser and is ended");
        // By identity: a helper that ended since the look is not mistaken for whatever got its pid (ADR 0033).
        paddock_proc::end(id);
    }
    Leftover::of(&found)
}

/// The end of every browser that was started: ends what is left of its tree and the helpers that left it, then removes a throwaway profile.
fn end_and_clean_up(process: &Mutex<Supervised>, dir: &Path, throwaway: bool) {
    let mut left = end_browser(process);
    if throwaway {
        left = left.and(end_leftovers(dir));
    }
    cleanup(dir, throwaway, &left);
}

/// Ends the browser's tree now, and says in the log and to the caller who is left of it.
fn end_browser(process: &Mutex<Supervised>) -> Leftover {
    let left = lock(process).kill();
    #[cfg(all(test, unix))]
    let left = match tests::STAYS.get() {
        true => Leftover::NotKnown("a test says so".into()),
        false => left,
    };
    left.clone().logged("the browser");
    left
}

/// Removes a throwaway profile when nobody is `left` who may still use it. One that stays is removed by a later [`sweep_profiles`], once this
/// process is gone. That sweep doesn't ask whether the browser still runs.
fn cleanup(dir: &Path, throwaway: bool, left: &Leftover) {
    if !throwaway {
        return;
    }
    if *left == Leftover::Nobody {
        cleanup_with(dir, &|d| std::fs::remove_dir_all(d));
    } else {
        log::warn!(
            "The browser profile {} stays, because a program of the browser may still use it (removed at a later start)",
            dir.display()
        );
    }
}

/// Removes `dir`, retrying for a moment: Chrome may still be flushing after it ended. Gives up quietly (the next
/// [`sweep_profiles`] removes it).
fn cleanup_with(dir: &Path, remove: &dyn Fn(&Path) -> std::io::Result<()>) -> bool {
    let mut why = String::new();
    for _ in 0..10 {
        match remove(dir) {
            Ok(()) => return true,
            // conformance: dropped-error — it is gone, which is all that was wanted
            Err(_) if matches!(there(dir.metadata()), There::No) => return true,
            Err(e) => why = e.to_string(),
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let shown = dir.display();
    log::warn!(
        "The browser profile {shown} could not be removed (removed at the next start): {why}"
    );
    false
}

/// The running browser, as [`crate::answer`] looks at it while an answer is owed.
struct BrowserLife<'a> {
    process: &'a Mutex<Supervised>,
    dir: &'a Path,
    id: Option<ProcessId>,
    cpu: Option<&'a CpuSampler>,
    timed_out: &'a AtomicBool,
    max_lifetime: Duration,
}

impl crate::answer::Life for BrowserLife<'_> {
    fn liveness(&mut self) -> Liveness {
        process_liveness(self.process, self.dir)
    }

    fn pid(&self) -> Option<ProcessId> {
        self.id
    }

    fn cpu_time(&mut self) -> Option<Duration> {
        sample_cpu(self.id, self.cpu)
    }

    fn ended_by(&self) -> Option<String> {
        if self.timed_out.load(Ordering::Acquire) {
            Some(format!(
                "its time limit ({} s)",
                self.max_lifetime.as_secs()
            ))
        } else if lock(self.process).stopped_over_memory().is_some() {
            Some("its memory cap".into())
        } else {
            None
        }
    }
}

/// Running while the process runs; once it ended, with the end of its error output.
fn process_liveness(process: &Mutex<Supervised>, dir: &Path) -> Liveness {
    if lock(process).is_running() {
        return Liveness::Running;
    }
    let stderr_tail = known(
        "What the browser said on its error output is not known",
        std::fs::read(dir.join(STDERR_FILE)),
    )
    .map(|b| stderr_tail(&b))
    .filter(|t| !t.is_empty());
    Liveness::Exited(ExitInfo {
        status: None,
        stderr_tail,
    })
}

/// The CPU time of the tree at `id`, from the caller's sampler or the OS.
/// What every later command of the browser `process` is waited for with (user decision 763): its process tree (or the test's CPU
/// sampler) and its DevTools messages, on the browser's clock.
fn browser_watch(process: &Mutex<Supervised>, opts: &LaunchOptions) -> crate::cdp::Watch {
    watch_of(lock(process).process(), opts)
}

/// The watch of a browser whose process is `id`: its limits are the shared [`paddock_proc::STALL`] and [`paddock_proc::SPIN`].
fn watch_of(id: Option<ProcessId>, opts: &LaunchOptions) -> crate::cdp::Watch {
    let sampler = opts.cpu_sampler.clone();
    crate::cdp::Watch {
        progress: Arc::new(move || browser_progress(id, sampler.as_ref())),
        clock: opts.clock.clone(),
        ..crate::cdp::Watch::default()
    }
}

/// The browser tree's progress for a watched command ([`crate::cdp::Watch`]): its CPU time and I/O from the OS, or the
/// test's CPU sampler (CPU only). `None`: not measured this time (never idle).
fn browser_progress(
    id: Option<ProcessId>,
    cpu: Option<&CpuSampler>,
) -> Option<paddock_proc::Progress> {
    let id = id?;
    match cpu {
        Some(sample) => sample(id).map(|d| paddock_proc::Progress {
            cpu_micros: u64::try_from(d.as_micros()).unwrap_or(u64::MAX),
            io_bytes: 0,
        }),
        None => paddock_proc::tree_progress(id),
    }
}

fn sample_cpu(id: Option<ProcessId>, cpu: Option<&CpuSampler>) -> Option<Duration> {
    let id = id?;
    match cpu {
        Some(sample) => sample(id),
        None => paddock_proc::tree_cpu_time(id),
    }
}

/// What the start judge looks at: the browser process, its `DevToolsActivePort` file and the connection it names.
struct BrowserProbe<'a> {
    dir: &'a Path,
    process: &'a Mutex<Supervised>,
    id: Option<ProcessId>,
    cpu: Option<CpuSampler>,
    conn: Option<Connection>,
    /// The last refused or half-made handshake (the file can appear a moment before the endpoint takes connections).
    refused: Option<Error>,
    /// A failure that is not worth trying again.
    failed: Option<Error>,
}

impl StartProbe for BrowserProbe<'_> {
    fn pid(&self) -> Option<ProcessId> {
        self.id
    }

    fn liveness(&mut self) -> Liveness {
        process_liveness(self.process, self.dir)
    }

    fn ready(&mut self) -> bool {
        if self.conn.is_some() || self.failed.is_some() {
            return true;
        }
        // conformance: dropped-error — the browser has not written it yet or is just writing it; the start has its own limit.
        let Ok(s) = std::fs::read_to_string(self.dir.join("DevToolsActivePort")) else {
            return false;
        };
        let mut l = s.lines();
        let (Some(port), Some(path)) = (
            l.next().and_then(|p| p.trim().parse::<u16>().ok()),
            l.next(),
        ) else {
            return false;
        };
        match Connection::connect(port, path.trim()) {
            Ok(c) => self.conn = Some(c),
            Err(e @ Error::Connection(_)) => {
                self.refused = Some(e);
                return false;
            }
            Err(e) => self.failed = Some(e),
        }
        true
    }

    fn cpu_time(&mut self) -> Option<Duration> {
        sample_cpu(self.id, self.cpu.as_ref())
    }
}

/// Waits on the browser's clock.
struct ClockPace(Arc<dyn Clock>);

impl Pace for ClockPace {
    fn wait(&mut self, tick: Duration) -> bool {
        self.0.wait(tick, &CancelToken::new()).is_ok()
    }
}

/// Waits for the `DevToolsActivePort` file the browser writes into the profile and connects to its endpoint, judged on the
/// browser's run state (ADR 0031): a slow start is waited for; the wall-clock cap (`opts.max_lifetime`, the watchdog) ends
/// it when it takes the whole allowance, and then the failure says so. Runs on the browser's clock, so a test drives it
/// with a fake one.
fn connect(
    dir: &Path,
    process: &Mutex<Supervised>,
    opts: &LaunchOptions,
    timed_out: &AtomicBool,
) -> Result<Connection> {
    let id = lock(process).process();
    let probe = BrowserProbe {
        dir,
        process,
        id,
        cpu: opts.cpu_sampler.clone(),
        conn: None,
        refused: None,
        failed: None,
    };
    let mut watch = StartWatch::new(
        opts.patience,
        "the browser",
        probe,
        ClockPace(opts.clock.clone()),
    );
    // A note ("still starting") is not a reason to give up; only a stuck browser is.
    let seen = loop {
        match watch.wait() {
            Watched::State(StartState::Stalled(r)) if !r.cause.is_stuck() => {}
            seen => break seen,
        }
    };
    let probe = watch.into_probe();
    match seen {
        Watched::Cancelled => Err(Error::Closed),
        Watched::State(StartState::Ready) => match (probe.conn, probe.failed) {
            (Some(conn), _) => Ok(conn),
            (None, Some(e)) => Err(e),
            (None, None) => Err(Error::Closed),
        },
        Watched::State(StartState::Exited(info)) => {
            if timed_out.load(Ordering::Acquire) {
                return Err(Error::Launch(format!(
                    "the browser did not start within {} s (its time limit)",
                    opts.max_lifetime.as_secs()
                )));
            }
            if lock(process).stopped_over_memory().is_some() {
                return Err(Error::Launch(
                    "the browser used more memory than allowed while it started".into(),
                ));
            }
            let message = "the browser exited right after it started";
            Err(Error::Launch(match info.stderr_tail {
                Some(tail) => format!("{message} (browser output: {tail})"),
                None => message.into(),
            }))
        }
        // Stuck (`Starting` is never answered by a watch): the last refused handshake says more than the time did.
        Watched::State(StartState::Stalled(report)) => {
            Err(probe.refused.unwrap_or(Error::Launch(report.message)))
        }
        Watched::State(StartState::Starting) => Err(Error::Closed),
    }
}

#[cfg(test)]
mod pure_tests;
#[cfg(all(test, unix))]
pub(crate) mod tests;
