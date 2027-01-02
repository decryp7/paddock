use super::*;
use crate::fake::{FakeBrowser, Mode, UserAction};
use crate::page::{MAX_HTML, Outcome};
use crate::ready::{Readiness, Rule};
use paddock_jobs::time::FakeClock;
use paddock_testkit::wait::wait_until;
use paddock_testkit_start::recorded::{Stamp, printed};

const FAKE: &str = "launch::tests::fake_browser_process";

thread_local! {
    /// Whether a browser that is ended on this thread has ended is not known, whatever has become of it.
    pub(super) static STAYS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// Whether the search for helpers that left the tree can read nothing on this thread.
    pub(crate) static BLIND: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Not a test: the fake browser process re-runs this binary on this function (see [`crate::fake`]).
#[test]
fn fake_browser_process() {
    crate::fake::serve_if_requested();
}

fn opts(base: &Path) -> LaunchOptions {
    let mut o = LaunchOptions::new(Profile::Throwaway(base.to_path_buf()));
    o.window = Window::Headless;
    o
}

/// Ten years: limits a test runs out on purpose only (the fake time a launch pumps through never reaches them).
const FAR: Duration = Duration::from_secs(10 * 365 * 24 * 3600);

/// A CPU reading that grows at every look: a browser that is working, whatever the fake time says.
fn busy() -> CpuSampler {
    let used = std::sync::atomic::AtomicU64::new(0);
    Arc::new(move |_| Some(Duration::from_millis(used.fetch_add(1, Ordering::Relaxed))))
}

/// Options whose limits and waits run on `clock`.
fn opts_on(f: &Fixture, clock: &FakeClock) -> LaunchOptions {
    let mut o = opts(&f.base());
    (o.clock, o.max_lifetime, o.cpu_sampler) = (Arc::new(clock.clone()), FAR, Some(busy()));
    o
}

/// Launches `exe` with `o` (whose clock is `clock`) and moves the fake time on whenever the launch waits.
fn launch_on_options(exe: &Browser, clock: &FakeClock, o: LaunchOptions) -> Result<Chromium> {
    std::thread::scope(|s| {
        let h = s.spawn(|| Chromium::launch_with(exe, &o, Sandbox::On));
        while !h.is_finished() {
            if clock.waiters() >= 2 {
                clock.advance(POLL);
            }
            std::thread::yield_now();
        }
        h.join().unwrap()
    })
}

/// Launches with a fake clock: the start-up wait polls on it, so time is moved on whenever the watchdog and the start-up
/// wait both wait (the launch then reads the port file again). The fake time this takes has nothing to do with how long
/// the real fake browser needs, so `opts_on` puts the limits out of reach.
fn launch_on(f: &Fixture, clock: &FakeClock, o: LaunchOptions) -> Result<Chromium> {
    std::thread::scope(|s| {
        let h = s.spawn(|| Chromium::launch_with(&f.exe(), &o, Sandbox::On));
        while !h.is_finished() {
            if clock.waiters() >= 2 {
                clock.advance(POLL);
            }
            std::thread::yield_now();
        }
        h.join().unwrap()
    })
}

struct Fixture {
    dir: tempfile::TempDir,
    fake: FakeBrowser,
}

impl Fixture {
    fn new(mode: Mode, tabs: usize) -> Fixture {
        // In-process launches get the real orphan guardian too, so a killed run ends its fakes by the product's own path.
        paddock_proc::guardian::enable_in_test_binary(GUARDIAN);
        let dir = tempfile::tempdir().unwrap();
        let fake = FakeBrowser::install(dir.path(), FAKE, mode, tabs).unwrap();
        Fixture { dir, fake }
    }

    fn exe(&self) -> Browser {
        Browser::chromium(&self.fake.exe)
    }

    fn base(&self) -> PathBuf {
        self.dir.path().join("profiles")
    }

    fn launch(&self) -> Chromium {
        Chromium::launch_with(&self.exe(), &opts(&self.base()), Sandbox::On)
            .expect("the fake starts")
    }
}

/// The port in the file of an earlier browser would be taken for the port of the new one.
#[test]
fn a_port_file_that_stays_stops_the_start() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("DevToolsActivePort/held")).unwrap();
    let mut o = opts(dir.path());
    o.profile = Profile::Persistent(dir.path().to_path_buf());
    let nothing = Browser::chromium(dir.path().join("no-browser"));
    let refused = match Chromium::launch_with(&nothing, &o, Sandbox::On) {
        Ok(_) => panic!("there is no browser to start"),
        Err(e) => e.to_string(),
    };
    assert!(
        refused
            .contains("DevToolsActivePort is the port file of an earlier browser and could not be"),
        "{refused}"
    );
}

// ---- launching (a fake browser; never a real one) ----

/// Not a test: the orphan guardian of [`browser_owner_process`] (this binary run again, `paddock_proc::guardian`).
#[test]
fn guardian_entry() {
    paddock_proc::guardian::serve_if_guardian();
}

const GUARDIAN: &str = "launch::tests::guardian_entry";

/// The base folder of [`browser_owner_process`]'s launch.
const OWNER_ENV: &str = "PADDOCK_CHROMIUM_TEST_OWNER_BASE";

/// Set to `1` for an owner that runs without the orphan guardian, so only the fake browser's own end on its owner's
/// death can end the browser.
const OWNER_UNGUARDED_ENV: &str = "PADDOCK_CHROMIUM_TEST_OWNER_UNGUARDED";

/// Set to `1` for an owner that runs [`guardian_entry`] as a plain test first, as the test harness does.
const OWNER_ENTRY_FIRST_ENV: &str = "PADDOCK_CHROMIUM_TEST_OWNER_ENTRY_FIRST";

/// Not a test: a process that launches the fake browser with a throwaway profile, names it, and blocks until it is killed
/// (or its standard input ends, when the test has gone).
#[test]
fn browser_owner_process() {
    let Ok(base) = std::env::var(OWNER_ENV) else {
        return;
    };
    if std::env::var(OWNER_ENTRY_FIRST_ENV).as_deref() == Ok("1") {
        guardian_entry();
    }
    if std::env::var(OWNER_UNGUARDED_ENV).as_deref() != Ok("1") {
        paddock_proc::guardian::enable_in_test_binary(GUARDIAN);
    }
    let base = PathBuf::from(base);
    let fake = FakeBrowser::install(&base, FAKE, Mode::Obey, 1).unwrap();
    let b = Chromium::launch_with(
        &Browser::chromium(&fake.exe),
        &opts(&base.join("profiles")),
        Sandbox::On,
    )
    .unwrap();
    println!("browser {} {}", b.pid().unwrap(), b.profile_dir().display());
    let _ = std::io::stdin().read_line(&mut String::new());
    std::process::exit(0);
}

/// Starts [`browser_owner_process`] (unguarded when `guarded` is false) and returns it with the pid and profile folder of
/// the browser it launched.
#[expect(
    clippy::zombie_processes,
    reason = "the caller kills and waits for the owner it gets back"
)]
fn start_owner(
    base: &Path,
    guarded: bool,
    entry_first: bool,
) -> (std::process::Child, ProcessId, PathBuf) {
    use std::io::BufRead;
    let spawned = Stamp::now();
    let mut owner = paddock_proc::command(std::env::current_exe().unwrap())
        .args([
            "launch::tests::browser_owner_process",
            "--exact",
            "--nocapture",
        ])
        .env(OWNER_ENV, base)
        .env(OWNER_UNGUARDED_ENV, if guarded { "0" } else { "1" })
        .env(OWNER_ENTRY_FIRST_ENV, if entry_first { "1" } else { "0" })
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut out = std::io::BufReader::new(owner.stdout.take().unwrap());
    let mut line = String::new();
    loop {
        line.clear();
        if out.read_line(&mut line).unwrap() == 0 {
            let _ = owner.kill();
            let _ = owner.wait();
            panic!("the owner ended before naming its browser");
        }
        if let Some((pid, dir)) = line
            .trim()
            .strip_prefix("browser ")
            .and_then(|r| r.split_once(' '))
        {
            let (pid, dir) = (
                printed(pid.parse().unwrap(), spawned).expect_running("the owner's browser"),
                PathBuf::from(dir),
            );
            return (owner, pid, dir);
        }
    }
}

/// A browser whose owner dies without any clean-up and without a guardian ends by itself (the fake watches its parent),
/// so a killed or timed-out test run leaves no `fake_browser_process` behind (ER-14).
#[test]
fn a_fake_browser_ends_when_its_owner_dies_even_without_a_guardian() {
    let d = tempfile::tempdir().unwrap();
    let (mut owner, browser, _profile) = start_owner(d.path(), false, false);
    assert!(browser.confirmed_running());
    owner.kill().unwrap();
    owner.wait().unwrap();
    let gone = paddock_testkit_start::wait_exited(browser, paddock_testkit::wait::HANG_GUARD);
    if !gone {
        // Ended by identity before the test fails, so a failure leaves no browser behind (ER-14).
        paddock_proc::kill_tree(browser);
        panic!("the fake browser outlived its owner");
    }
}

/// A fake whose launcher is already gone when the fake starts (the launch was killed or timed out at that moment) ends too:
/// its watch knows the launcher from the start script, not from whoever its parent is when it first looks. The launcher
/// here is a shell that starts the fake in the background and exits at once, five times over (the fake needs a few
/// milliseconds to start, so it is orphaned before it first looks).
#[test]
fn a_fake_browser_whose_launcher_is_already_gone_when_it_starts_ends() {
    let d = tempfile::tempdir().unwrap();
    let fake = FakeBrowser::install(d.path(), FAKE, Mode::Obey, 1).unwrap();
    started_in_the_background_end(d.path(), &fake.exe, LAUNCH_AND_LEAVE);
}

/// The launcher of [`a_fake_browser_whose_launcher_is_already_gone_when_it_starts_ends`]: starts `$0` in the background and
/// prints its pid at once.
const LAUNCH_AND_LEAVE: &str = r#""$0" --user-data-dir="$1" >/dev/null 2>&1 </dev/null & echo $!"#;

/// The race of that test made certain: the started program has ended before its pid is printed (as a fake that sees its launcher
/// gone can end before a loaded host lets the test look). A pid that names an ended process counts as ended, never as a panic.
#[test]
fn a_background_start_that_ended_before_the_test_looked_counts_as_ended() {
    let d = tempfile::tempdir().unwrap();
    started_in_the_background_end(
        d.path(),
        Path::new("true"),
        r#""$0" >/dev/null 2>&1 </dev/null & p=$!; wait $p; echo $p"#,
    );
}

/// Starts `exe` five times through `sh -c <launcher>` (which prints the background pid) and asserts every start has ended
/// within the hang guard.
fn started_in_the_background_end(dir: &Path, exe: &Path, launcher: &str) {
    let mut started = Vec::new();
    for n in 0..5 {
        let profile = dir.join(format!("profile-{n}"));
        std::fs::create_dir_all(&profile).unwrap();
        let spawned = Stamp::now();
        let out = paddock_proc::command("sh")
            .arg("-c")
            .arg(launcher)
            .arg(exe)
            .arg(&profile)
            .output()
            .unwrap();
        let pid: u32 = String::from_utf8_lossy(&out.stdout).trim().parse().unwrap();
        // Started after the stamp and before this read, or `Ended`: a start that already ended is not a panic, and a pid that
        // was handed on is not adopted (rule 53, ER-14).
        started.push(printed(pid, spawned));
    }
    let gone = paddock_testkit::wait::poll_until_within(paddock_testkit::wait::HANG_GUARD, || {
        started.iter().all(|p| {
            p.running().is_none_or(|id| {
                paddock_testkit_start::wait_exited(id, paddock_testkit::wait::HANG_GUARD)
            })
        })
    });
    if !gone {
        // Ended by identity before the test fails, so a failure leaves none behind (ER-14).
        for id in started.iter().filter_map(|p| p.running()) {
            paddock_proc::kill_tree(id);
        }
        panic!("a fake browser whose launcher was gone when it started kept running");
    }
}

/// `guardian_entry` is a test too, so it runs in the plain test process; that must not turn the process into one that
/// starts the guardian as the whole test binary (which re-ran every test and orphaned their fake browsers).
#[test]
fn running_the_guardian_entry_as_a_plain_test_does_not_start_a_guardian_of_the_whole_binary() {
    let d = tempfile::tempdir().unwrap();
    let (mut owner, browser, _profile) = start_owner(d.path(), false, true);
    let me = std::env::current_exe().unwrap().display().to_string();
    let table = paddock_proc::command("ps")
        .args(["-axo", "pid=,ppid=,command="])
        .output()
        .unwrap();
    let table = String::from_utf8_lossy(&table.stdout).into_owned();
    // The processes of the owner that run this binary with no arguments (a guardian that re-runs every test).
    let bare: Vec<u32> = table
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let (pid, ppid) = (f.next()?, f.next()?);
            let command = l.trim_start().splitn(3, char::is_whitespace).nth(2)?.trim();
            (ppid == owner.id().to_string() && command == me).then(|| pid.parse().ok())?
        })
        .collect();
    // Ended by identity before the assertion, so a failure leaves nothing behind (ER-14): only a process still below the owner,
    // never whoever got a listed pid after the `ps` snapshot (rule 53).
    let owner_id = ProcessId::of(owner.id()).expect("the owner runs until it is killed below");
    for pid in &bare {
        if let Some(id) = paddock_testkit_start::recorded::descendant_of(owner_id, *pid).running() {
            paddock_proc::kill_tree(id);
        }
    }
    paddock_proc::kill_tree(browser);
    let _ = owner.kill();
    let _ = owner.wait();
    assert!(
        bare.is_empty(),
        "the owner started this test binary with no arguments (a guardian that re-runs every test): {bare:?}"
    );
}

#[test]
fn a_browser_whose_owner_is_killed_is_ended_and_its_throwaway_profile_removed() {
    let d = tempfile::tempdir().unwrap();
    let (mut owner, browser, profile) = start_owner(d.path(), true, false);
    assert!(profile.try_exists().unwrap() && browser.confirmed_running());
    // SIGKILL through the handle of this process's own child: none of the owner's own clean-up runs.
    owner.kill().unwrap();
    owner.wait().unwrap();
    if running_as_root() {
        // Root (the Linux CI containers): the guardian is off for root binaries (ADR 0076 amendment 2026-11-09), so nothing removes the
        // throwaway profile: the owner's clean-up was skipped by the SIGKILL, and only a guardian would do it. That is what is
        // asserted. Whether the browser is still running is not: the fake ends itself within one watch tick (10 ms) of its owner's
        // death (`a_fake_browser_ends_when_its_owner_dies_even_without_a_guardian`), so a look right after `wait` races it (run 9201).
        // Ended by identity, then waited for, so the test leaves no browser behind (ER-14); the profile goes with the tempdir.
        let kept = profile.try_exists().unwrap();
        paddock_proc::kill_tree(browser);
        assert!(
            kept,
            "a root owner's profile was removed without a guardian"
        );
        let ended = paddock_testkit_start::wait_exited(browser, paddock_testkit::wait::HANG_GUARD);
        assert!(ended, "the orphaned browser did not end");
        return;
    }
    let gone = paddock_testkit_start::wait_exited(browser, paddock_testkit::wait::HANG_GUARD)
        && paddock_testkit::wait::poll_until_within(paddock_testkit::wait::HANG_GUARD, || {
            !profile.try_exists().unwrap()
        });
    if !gone {
        // Ended by identity before the test fails, so a failure leaves no browser behind (ER-14).
        paddock_proc::kill_tree(browser);
        panic!("the orphaned browser did not end, or its profile stayed");
    }
}

#[test]
fn the_launch_command_line_is_the_one_built_and_the_profile_goes_with_the_browser() {
    let f = Fixture::new(Mode::Obey, 1);
    let mut b = f.launch();
    let args = f.fake.args();
    assert!(args.iter().any(|a| a.starts_with("--user-data-dir=")));
    assert_eq!(args.last().map(String::as_str), Some(START_PAGE));
    assert!(!args.iter().any(|a| a == "--no-sandbox"));
    let (dir, pid) = (b.profile_dir().to_path_buf(), b.pid().unwrap());
    let id = paddock_proc::ProcessId::of(pid).expect("a running browser has an identity");
    assert!(dir.try_exists().unwrap() && b.is_running());
    assert_eq!(b.exe(), &f.exe());
    assert_eq!(b.ended_by(), EndedBy::Nothing);
    // conformance: hang-guard — the exit is waited for on the condition; a loaded runner needs more than the grace
    assert!(
        b.close_gracefully(paddock_testkit::HANG_GUARD),
        "it exited by itself"
    );
    assert!(!dir.try_exists().unwrap(), "the throwaway profile is gone");
    assert!(id.has_ended());
    assert!(f.fake.calls().contains(&"Browser.close".to_string()));
    // conformance: grace-free — the first close already ended the browser, so this one waits out no grace
    assert!(b.close(), "a second close finds it ended");
}

/// `helper_starts` reads the browser's histograms; a browser that answers without them, or does not know the method,
/// says nothing (`None`) instead of failing.
#[test]
fn helper_starts_come_from_the_browser_or_say_nothing() {
    let f = Fixture::new(Mode::Obey, 1);
    let mut b = f.launch();
    assert!(
        f.fake.args().contains(&NO_TESTING_FIELD_TRIALS.to_string()),
        "a Chromium build starts without its testing config"
    );
    assert_eq!(
        b.helper_starts().unwrap(),
        None,
        "a reply without histograms"
    );
    f.fake.histograms(None).unwrap();
    assert_eq!(
        b.helper_starts().unwrap(),
        None,
        "a browser without the method"
    );
    f.fake
        .histograms(Some(&json!({"histograms": [
            {"name": "ChildProcess.Launched.UtilityProcessHash", "count": 2},
            {"name": "ChildProcess.LaunchFailed.UtilityProcessErrorCode", "count": 1}
        ]})))
        .unwrap();
    assert_eq!(
        b.helper_starts().unwrap(),
        Some(HelperStarts {
            started: 2,
            failed: 1,
            ..HelperStarts::default()
        })
    );
    // conformance: hang-guard — the exit is waited for on the condition; a loaded runner needs more than the grace
    assert!(b.close_gracefully(paddock_testkit::HANG_GUARD));
    // The browser notes the close before it exits and has exited: the note is there now or never, so nothing waits for it. Whether its
    // answer was heard in the two seconds that the call allows depends on the machine (`close_answered_of` has the table of that).
    assert!(f.fake.calls().contains(&"Browser.close".to_string()));
    assert!(b.close_answered().is_some(), "a close was sent");
    assert!(
        matches!(b.helper_starts(), Err(Error::Closed)),
        "a closed browser is an error"
    );
}

/// Regression (Debrief 1.1.1, Linux as root): `--no-sandbox` was appended after the start page.
#[test]
fn without_the_sandbox_the_start_page_is_still_the_last_argument() {
    let f = Fixture::new(Mode::Obey, 1);
    let mut o = opts(&f.base());
    o.disk_cache_bytes = Some(1234);
    let mut b = Chromium::launch_with(&f.exe(), &o, Sandbox::Off).unwrap();
    let args = f.fake.args();
    assert!(
        args.contains(&"--no-sandbox".to_string())
            && args.contains(&"--disk-cache-size=1234".to_string()),
        "{args:?}"
    );
    assert_eq!(
        args.last().map(String::as_str),
        Some(START_PAGE),
        "{args:?}"
    );
    b.kill();
}

#[test]
fn a_kept_profile_is_used_with_its_theme_and_survives_the_close() {
    let f = Fixture::new(Mode::Obey, 1);
    let kept = f.dir.path().join("kept");
    let mut o = opts(&f.base());
    (o.profile, o.accent) = (Profile::Persistent(kept.clone()), Some(0x336699));
    let mut b = Chromium::launch(&f.exe(), &o).unwrap();
    assert!(
        f.fake
            .args()
            .contains(&format!("--user-data-dir={}", kept.display()))
    );
    assert!(
        paddock_testkit::path::is_file(kept.join("Default/Preferences")),
        "the frame colour is written"
    );
    // A kept profile gets the long grace: ending Chrome by force in its shutdown can lose cookies or a sign-in.
    assert_eq!(b.close_grace(), CLOSE_GRACE_KEPT);
    // conformance: hang-guard — the exit is waited for on the condition; a loaded runner needs more than the grace
    assert!(b.close_gracefully(paddock_testkit::HANG_GUARD));
    assert!(
        paddock_testkit::path::is_dir(&kept),
        "a kept profile is not removed"
    );
}

#[test]
fn a_throwaway_profile_keeps_the_short_grace_and_a_kept_one_gets_the_long_one() {
    assert_eq!(
        close_grace_for(&Profile::Throwaway("/t".into())),
        CLOSE_GRACE
    );
    assert_eq!(
        close_grace_for(&Profile::Persistent("/k".into())),
        CLOSE_GRACE_KEPT
    );
    // Above the slowest exit measured on a loaded Mac (11.7 s, docs/benchmarks.md).
    assert!(CLOSE_GRACE_KEPT > Duration::from_millis(11_700));
    let f = Fixture::new(Mode::Obey, 1);
    let mut b = f.launch();
    assert_eq!(b.close_grace(), CLOSE_GRACE);
    // conformance: hang-guard — the exit is waited for on the condition; a loaded runner needs more than the grace
    assert!(b.close_gracefully(paddock_testkit::HANG_GUARD));
}

/// Regression (CI run 11032, macOS): a browser closed a moment after a load turned into a download never exited (answered, 300
/// s, then ended). The page denies downloads, but Chrome starts a denied download and cancels it only after `Page.navigate` has
/// answered, and Chrome on macOS holds a quit with a download in progress on a modal alert nobody answers. The load therefore
/// returns only once the browser reported its download ended: the fake holds the denial back (`SlowDownloads`) until the test
/// lets it go, once the load waits for it (a load that does not wait has returned by then, with the download in progress).
#[test]
fn a_load_that_turns_into_a_download_returns_once_the_browser_ended_the_download() {
    let f = Fixture::new(Mode::Obey, 1);
    let b = f.launch();
    f.fake.act(UserAction::SlowDownloads).unwrap();
    let p = b.start_page().unwrap();
    let (e, live_at_return) = std::thread::scope(|s| {
        let load = s.spawn(|| {
            let e = p.navigate("https://a.test/z.zip", Duration::from_secs(60));
            (e, b.conn.downloads_in_progress())
        });
        wait_until("the load waits for its download, or returned", || {
            b.conn.download_waits() > 0 || load.is_finished()
        });
        f.fake.act(UserAction::FinishDownloads).unwrap();
        load.join().unwrap()
    });
    let e = e.unwrap_err().to_string();
    assert!(e.contains("file download"), "{e}");
    assert!(
        live_at_return.is_empty(),
        "the load returned while its download was still in progress: {live_at_return:?}; calls {:?}",
        f.fake.calls()
    );
}

/// A download the page started by itself (no load of the driver's waited for it) is cancelled by the close, and only after the
/// browser reported it ended is `Browser.close` sent: the fake, like Chrome on macOS, never ends on a close during a download.
#[test]
fn a_close_ends_a_download_the_page_started_first_and_the_browser_exits_by_itself() {
    let f = Fixture::new(Mode::Obey, 1);
    let mut b = f.launch();
    f.fake.act(UserAction::SlowDownloads).unwrap();
    let _p = b.start_page().unwrap();
    f.fake.act(UserAction::StartDownload).unwrap();
    wait_until("the connection hears the page's download begin", || {
        !b.conn.downloads_in_progress().is_empty()
    });
    let exited = b.close_gracefully(paddock_testkit::HANG_GUARD);
    let calls = f.fake.calls();
    assert!(
        exited,
        "Browser.close during a download in progress never ends the browser: {calls:?}"
    );
    let at = |m: &str| calls.iter().position(|c| c == m);
    let (cancel, ended, close) = (
        at("Browser.cancelDownload"),
        at("download ended"),
        at("Browser.close"),
    );
    assert!(
        cancel.is_some() && cancel < ended && ended < close,
        "the download is cancelled and ended before Browser.close: {calls:?}"
    );
}

/// Starts `n` downloads the page began by itself and waits until the connection heard of them.
fn page_downloads(f: &Fixture, b: &Chromium, n: usize) {
    // per-item: each line of the control file is one more download of the fake's page.
    for _ in 0..n {
        f.fake.act(UserAction::StartDownload).unwrap();
    }
    wait_until("the connection hears the page's downloads begin", || {
        b.conn.downloads_in_progress().len() == n
    });
}

/// Regression (review P1): a browser that answers no cancel kept a close for 2 s per download and then another grace, so a page
/// chose how long a close took. The waits that ran out together were allowed no more than the one grace, with ten downloads.
#[test]
fn a_close_stays_within_its_grace_however_many_downloads_a_wedged_browser_has() {
    let f = Fixture::new(Mode::Obey, 1);
    let mut b = f.launch();
    f.fake.act(UserAction::SlowDownloads).unwrap();
    f.fake.act(UserAction::IgnoreCancels).unwrap();
    let _p = b.start_page().unwrap();
    page_downloads(&f, &b, 10);
    // conformance: expiry-under-test — the browser must not exit in this grace; the close then ends it
    let grace = Duration::from_millis(200);
    let before = b.conn.expired_waits();
    assert!(!b.close_gracefully(grace), "it had to be ended");
    // Ten downloads that never ended were there to wait for, and the wait for the exit ran out as well: each wait counts the time
    // it was allowed, so a second budget for any of them shows here however slow the machine is.
    assert_eq!(b.conn.downloads_in_progress().len(), 10);
    let waited_out = b.conn.expired_waits() - before;
    assert!(
        waited_out <= grace,
        "the waits that ran out were allowed {waited_out:?}, over the grace of {grace:?}"
    );
}

/// The known downloads are cancelled before the tabs are closed, so a tab that takes long to close cannot keep a cancel back; and
/// the look after the tabs cancels what began meanwhile even when the time is over.
#[test]
fn a_close_cancels_the_downloads_before_the_tabs_and_again_with_no_time_left() {
    let f = Fixture::new(Mode::Obey, 1);
    let mut b = f.launch();
    f.fake.act(UserAction::SlowDownloads).unwrap();
    let _p = b.start_page().unwrap();
    page_downloads(&f, &b, 1);
    let _ = b.conn.end_downloads(Duration::ZERO);
    wait_until(
        "the cancel ends the download, sent with no time left",
        || b.conn.downloads_in_progress().is_empty(),
    );
    f.fake.act(UserAction::StartDownload).unwrap();
    wait_until("the next download begins", || b.downloads_begun() == 2);
    // conformance: hang-guard — the exit is waited for on the condition; a loaded runner needs more than the grace
    assert!(b.close_gracefully(paddock_testkit::HANG_GUARD));
    let calls = f.fake.calls();
    let last_cancel = calls.iter().rposition(|c| c == "Browser.cancelDownload");
    let tab = calls.iter().position(|c| c == "Target.closeTarget");
    assert!(last_cancel.is_some() && last_cancel < tab, "{calls:?}");
}

/// A browser that quits when its last tab is closed exited by itself, and no `Browser.close` was sent to go unanswered.
#[test]
fn a_browser_that_quits_with_its_last_tab_was_not_asked_to_close() {
    let f = Fixture::new(Mode::Obey, 1);
    let mut b = f.launch();
    f.fake.act(UserAction::SlowDownloads).unwrap();
    f.fake.act(UserAction::QuitWithLastTab).unwrap();
    let _p = b.start_page().unwrap();
    page_downloads(&f, &b, 1);
    // conformance: hang-guard — the exit is waited for on the condition; a loaded runner needs more than the grace
    assert!(b.close_gracefully(paddock_testkit::HANG_GUARD));
    assert_eq!(b.close_answered(), None, "{:?}", f.fake.calls());
}

/// A list of the tabs that did not come in time says nothing about them: never "no tab is left".
#[test]
fn tabs_that_could_not_be_listed_are_unknown_not_closed() {
    let f = Fixture::new(Mode::Obey, 1);
    let mut b = f.launch();
    let _p = b.start_page().unwrap();
    f.fake.act(UserAction::HoldPageList).unwrap();
    // conformance: expiry-under-test — the fake holds the list back, so the wait for it runs out
    assert_eq!(b.close_tabs(Duration::from_millis(50)), Tabs::Unknown);
    b.kill();
}

/// Many downloads are all cancelled, and the browser then exits by itself.
#[test]
fn a_close_cancels_every_download_in_progress() {
    let f = Fixture::new(Mode::Obey, 1);
    let mut b = f.launch();
    f.fake.act(UserAction::SlowDownloads).unwrap();
    let _p = b.start_page().unwrap();
    page_downloads(&f, &b, 10);
    // conformance: hang-guard — the exit is waited for on the condition; a loaded runner needs more than the grace
    assert!(b.close_gracefully(paddock_testkit::HANG_GUARD));
    let cancels = |c: &&String| c.as_str() == "Browser.cancelDownload";
    assert_eq!(f.fake.calls().iter().filter(cancels).count(), 10);
}

/// A cancel the browser refuses because it has no such download any more ("No download item found") ends the wait for it: no event
/// will come.
#[test]
fn a_cancel_refused_for_a_download_that_ended_counts_as_its_end() {
    let f = Fixture::new(Mode::Obey, 1);
    let mut b = f.launch();
    f.fake.act(UserAction::SlowDownloads).unwrap();
    f.fake.act(UserAction::RefuseCancels).unwrap();
    let _p = b.start_page().unwrap();
    page_downloads(&f, &b, 2);
    // conformance: hang-guard — the exit is waited for on the condition; a loaded runner needs more than the grace
    assert!(b.close_gracefully(paddock_testkit::HANG_GUARD));
    assert_eq!(b.conn.expired_waits(), Duration::ZERO, "no wait ran out");
}

/// A download that begins while the close waits for another one is cancelled too, before `Browser.close` is sent.
#[test]
fn a_download_that_begins_while_the_close_waits_is_cancelled_too() {
    let f = Fixture::new(Mode::Obey, 1);
    let mut b = f.launch();
    f.fake.act(UserAction::SlowDownloads).unwrap();
    f.fake.act(UserAction::IgnoreCancels).unwrap();
    let _p = b.start_page().unwrap();
    page_downloads(&f, &b, 1);
    let conn = b.conn.clone();
    let exited = std::thread::scope(|s| {
        let close = s.spawn(|| b.close_gracefully(paddock_testkit::HANG_GUARD));
        wait_until("the close waits for the first download", || {
            conn.download_waits() > 0
        });
        f.fake.act(UserAction::StartDownload).unwrap();
        wait_until("the second download is cancelled too", || {
            let calls = f.fake.calls();
            calls
                .iter()
                .filter(|c| *c == "Browser.cancelDownload")
                .count()
                == 2
        });
        f.fake.act(UserAction::FinishDownloads).unwrap();
        close.join().unwrap()
    });
    assert!(exited, "{:?}", f.fake.calls());
}

/// Regression (a page that started 20 downloads held real Chrome's quit even with every known one cancelled): the tabs are closed
/// before the downloads are ended, so none begins between the last look and `Browser.close`. The fake's page starts the next
/// download as soon as one ends, until its tab is closed.
#[test]
fn a_close_shuts_the_tabs_of_a_page_that_keeps_downloading_first() {
    let f = Fixture::new(Mode::Obey, 1);
    let mut b = f.launch();
    let _p = b.start_page().unwrap();
    f.fake.act(UserAction::KeepDownloading).unwrap();
    wait_until("the page's first download begins", || {
        b.downloads_begun() > 0
    });
    // conformance: hang-guard — the exit is waited for on the condition; a loaded runner needs more than the grace
    let exited = b.close_gracefully(paddock_testkit::HANG_GUARD);
    assert!(exited, "{:?}", f.fake.calls());
}

/// A load that turned into a download ends when its time is over, with the load's own error: the download may never end, or
/// never be reported.
#[test]
fn a_load_whose_download_never_ends_or_is_never_reported_ends_with_its_time() {
    for (act, left) in [
        (UserAction::SlowDownloads, 1),
        (UserAction::SilentDownloads, 0),
    ] {
        let f = Fixture::new(Mode::Obey, 1);
        let b = f.launch();
        f.fake.act(act).unwrap();
        let p = b.start_page().unwrap();
        // conformance: expiry-under-test — the download does not end or is not reported, so the load's time runs out
        let time = Duration::from_millis(200);
        let e = p.navigate("https://a.test/z.zip", time);
        let e = e.unwrap_err().to_string();
        assert!(e.contains("file download"), "{act:?}: {e}");
        // There was a download to wait for (the report may come after a load whose time is over), and nothing ended it.
        wait_until("the fake's download begins and is as reported", || {
            f.fake.calls().iter().any(|c| c == "download began")
                && b.conn.downloads_in_progress().len() == left
        });
        let waited_out = b.conn.expired_waits();
        assert!(
            waited_out <= time,
            "{act:?}: its waits were allowed {waited_out:?}, over the load's {time:?}"
        );
    }
}

/// Both waits of a load that turned into a download (for its begin, for its end) end at once when the tab is closed or the
/// connection is lost: no wait runs out, and the load says the page is gone.
#[test]
fn a_load_waiting_for_its_download_ends_when_the_page_or_the_connection_goes() {
    for withheld in [UserAction::SilentDownloads, UserAction::SlowDownloads] {
        for gone in [UserAction::CloseWindow, UserAction::DropConnection] {
            let f = Fixture::new(Mode::Obey, 1);
            let b = f.launch();
            f.fake.act(withheld).unwrap();
            let p = b.start_page().unwrap();
            let e = std::thread::scope(|s| {
                let load =
                    s.spawn(|| p.navigate("https://a.test/z.zip", paddock_testkit::HANG_GUARD));
                wait_until("the load turned into a download", || {
                    if withheld == UserAction::SlowDownloads {
                        b.conn.download_waits() > 0
                    } else {
                        f.fake.calls().iter().any(|c| c == "download began")
                    }
                });
                f.fake.act(gone).unwrap();
                load.join().unwrap()
            });
            assert!(
                matches!(e, Err(Error::Closed)),
                "{withheld:?}, {gone:?}: {e:?}"
            );
            assert_eq!(
                b.conn.expired_waits(),
                Duration::ZERO,
                "{withheld:?}, {gone:?}: a wait ran out"
            );
        }
    }
}

/// A load waits for its own download: not for one another frame began first, nor for one an earlier load left in the log.
#[test]
fn a_load_waits_for_its_own_download_not_another_frames_or_an_earlier_one() {
    for child_first in [true, false] {
        let f = Fixture::new(Mode::Obey, 1);
        let b = f.launch();
        let p = b.start_page().unwrap();
        if child_first {
            f.fake.act(UserAction::ChildDownloadFirst).unwrap();
        } else {
            let e = p.navigate("https://a.test/earlier.zip", Duration::from_secs(60));
            assert!(e.is_err());
        }
        f.fake.act(UserAction::SlowDownloads).unwrap();
        let waits = b.conn.download_waits();
        let live_at_return = std::thread::scope(|s| {
            let load = s.spawn(|| {
                let _ = p.navigate("https://a.test/z.zip", paddock_testkit::HANG_GUARD);
                b.conn.downloads_in_progress()
            });
            wait_until("the load waits for its download, or returned", || {
                b.conn.download_waits() > waits || load.is_finished()
            });
            f.fake.act(UserAction::FinishDownloads).unwrap();
            load.join().unwrap()
        });
        assert!(
            live_at_return.is_empty(),
            "child first {child_first}: returned with {live_at_return:?} in progress"
        );
    }
}

/// A load does not wait for a report that cannot come: the browser refused to report downloads, or the report may have left the
/// bounded event log.
#[test]
fn a_load_does_not_wait_for_a_download_report_that_cannot_come() {
    for acts in [
        &[UserAction::RefuseDownloadBehavior][..],
        &[UserAction::SilentDownloads, UserAction::FloodAfterDownload],
    ] {
        let f = Fixture::new(Mode::Obey, 1);
        let b = f.launch();
        for act in acts {
            f.fake.act(*act).unwrap();
        }
        let p = b.start_page().unwrap();
        let e = p.navigate("https://a.test/z.zip", paddock_testkit::HANG_GUARD);
        let e = e.unwrap_err().to_string();
        assert!(e.contains("file download"), "{acts:?}: {e}");
        assert_eq!(
            b.conn.expired_waits(),
            Duration::ZERO,
            "{acts:?}: a wait ran out"
        );
    }
}

/// A browser whose downloads all ended is closed with nothing to cancel.
#[test]
fn a_close_without_a_download_cancels_nothing() {
    let f = Fixture::new(Mode::Obey, 1);
    let mut b = f.launch();
    let p = b.start_page().unwrap();
    let e = p
        .navigate("https://a.test/z.zip", Duration::from_secs(10))
        .unwrap_err()
        .to_string();
    assert!(e.contains("file download"), "{e}");
    // The browser carried out its denial (the fake does so at once without `SlowDownloads`); the connection saw it end.
    wait_until("the denied download is reported ended", || {
        b.conn.downloads_in_progress().is_empty()
    });
    // conformance: hang-guard — the exit is waited for on the condition; a loaded runner needs more than the grace
    assert!(b.close_gracefully(paddock_testkit::HANG_GUARD));
    let calls = f.fake.calls();
    assert!(
        !calls.iter().any(|c| c == "Browser.cancelDownload"),
        "{calls:?}"
    );
}

#[test]
fn a_browser_that_ignores_close_is_ended_after_the_grace() {
    let f = Fixture::new(Mode::IgnoreClose, 1);
    let mut b = f.launch();
    let dir = b.profile_dir().to_path_buf();
    // The test asks first, with all the time it needs, so the browser has taken a close and stayed before the grace begins. Whether it
    // also reads the close of that grace depends on the machine: nothing here waits for it, because an ended browser notes nothing any
    // more (run 16059, job 104718 "crate (ubuntu-latest, 2/3)": 300 s of waiting for a note after the browser had been ended).
    b.conn
        .call(
            None,
            "Browser.close",
            json!({}),
            paddock_testkit::HANG_GUARD,
        )
        .expect("the browser answers the close that it ignores");
    assert!(f.fake.calls().contains(&"Browser.close".to_string()));
    assert_eq!(b.close_answered(), None, "close_gracefully sent none yet");
    assert!(
        // conformance: expiry-under-test — the browser must not exit in this grace; the close then ends it
        !b.close_gracefully(Duration::from_millis(200)),
        "it had to be ended"
    );
    assert!(b.close_answered().is_some(), "a close was sent");
    assert!(!b.is_running());
    assert!(!dir.try_exists().unwrap());
}

/// The starved runner of run 11309 (job 82322) made deterministic: a grace that is already used up when `Browser.close` goes out, as when
/// the thread was not scheduled for the whole grace. The close then has no time to be answered (`Some(false)`: no answer within the time
/// left, which says nothing about whether the browser took the request) and the browser is ended by force at once. The old assertion
/// `close_answered() == Some(true)` fails here every time, with the symptom of the run.
#[test]
fn a_close_with_no_time_left_is_unanswered_and_ends_the_browser() {
    let f = Fixture::new(Mode::IgnoreClose, 1);
    let mut b = f.launch();
    let dir = b.profile_dir().to_path_buf();
    // conformance: expiry-under-test — the grace is zero on purpose: the close has no time to be answered
    assert!(!b.close_gracefully(Duration::ZERO), "it had to be ended");
    assert_eq!(
        b.close_answered(),
        Some(false),
        "no time was left to hear the answer"
    );
    assert!(!b.is_running());
    assert!(!dir.try_exists().unwrap());
}

#[test]
fn the_start_page_is_driven_so_the_window_has_one_tab() {
    let f = Fixture::new(Mode::Obey, 1);
    let b = f.launch();
    let p = b.start_page().unwrap();
    assert_eq!(b.page_count().unwrap(), 1);
    assert!(!f.fake.calls().contains(&"Target.createTarget".to_string()));
    p.navigate("https://example.test/", Duration::from_secs(10))
        .unwrap();
    assert_eq!(p.info().unwrap().url, "https://example.test/");
    let second = b.new_page().unwrap();
    assert_eq!(b.page_count().unwrap(), 2);
    assert!(second.exists().unwrap());
}

/// Opens the start page on another thread while the fake holds the answer to `held` (`hold`), and checks that the open is
/// still waiting `past` after the fake received the command; then releases the answer and checks the page opens. A fixed
/// deadline shorter than `past` makes the open end before (train runs 7771, 7796 and 7810: `Timeout("a command")`).
fn start_page_answered_late(hold: UserAction, held: &str, past: Duration) {
    let f = Fixture::new(Mode::Obey, 1);
    let b = f.launch();
    f.fake.act(hold).unwrap();
    std::thread::scope(|s| {
        let (tx, rx) = std::sync::mpsc::channel();
        let b = &b;
        s.spawn(move || {
            let _ = tx.send(b.start_page());
        });
        let marker = format!("held {held}");
        wait_until("the fake to hold the answer", || {
            f.fake.calls().contains(&marker)
        });
        // The condition is "no result yet": a wait that ends early with a result is the failure under test, and the
        // bound is the old fixed deadline plus a margin (the browser is alive and its answer is merely late).
        let early = rx.recv_timeout(past);
        assert!(
            early.is_err(),
            "opening the start page ended while the browser was alive and its answer to {held} was late: {:?}",
            early.map(|r| r.map(|_| ()))
        );
        f.fake.act(UserAction::ReleaseAnswers).unwrap();
        let page = rx
            .recv_timeout(paddock_testkit::HANG_GUARD)
            .expect("the page opens once the browser answers")
            .expect("the page opens");
        assert!(!page.is_closed());
    });
}

#[test]
fn a_browser_slow_to_list_its_pages_is_waited_for_while_it_is_alive() {
    start_page_answered_late(
        UserAction::HoldPageList,
        "Target.getTargets",
        Duration::from_millis(5_500),
    );
}

#[test]
fn a_browser_slow_to_attach_its_start_page_is_waited_for_while_it_is_alive() {
    start_page_answered_late(
        UserAction::HoldAttach,
        "Target.attachToTarget",
        Duration::from_millis(10_500),
    );
}

#[test]
fn a_browser_that_ends_before_it_answers_fails_the_open_as_closed() {
    let f = Fixture::new(Mode::Obey, 1);
    let mut b = f.launch();
    f.fake.act(UserAction::HoldPageList).unwrap();
    let opened = std::thread::scope(|s| {
        let (tx, rx) = std::sync::mpsc::channel();
        let b = &b;
        s.spawn(move || {
            let _ = tx.send(b.start_page());
        });
        wait_until("the fake to hold the answer", || {
            f.fake.calls().iter().any(|c| c == "held Target.getTargets")
        });
        // The process ends; a process it started keeps the DevTools socket open, so only the process tells.
        f.fake.act(UserAction::EndKeepingConnection).unwrap();
        rx.recv_timeout(paddock_testkit::HANG_GUARD)
            .expect("the open ends once the browser has ended")
    });
    assert!(
        matches!(opened, Err(Error::Closed)),
        "{:?}",
        opened.map(|_| ())
    );
    assert!(
        !b.conn.is_closed(),
        "the connection stayed open: the process said it"
    );
    assert!(!b.proc().is_running());
    // conformance: grace-free — the process exited before this close, so it waits out no grace
    b.close();
}

#[test]
fn a_start_ended_by_the_time_limit_says_it_was_the_time_limit() {
    let f = Fixture::new(Mode::Obey, 1);
    let clock = FakeClock::new();
    // The limit is out of the launch's reach (it moves the fake time on while it waits) and run out below.
    let b = launch_on(&f, &clock, opts_on(&f, &clock)).unwrap();
    f.fake.act(UserAction::HoldPageList).unwrap();
    let opened = std::thread::scope(|s| {
        let (tx, rx) = std::sync::mpsc::channel();
        let b = &b;
        s.spawn(move || {
            let _ = tx.send(b.start_page());
        });
        wait_until("the fake to hold the answer", || {
            f.fake.calls().iter().any(|c| c == "held Target.getTargets")
        });
        // The watchdog's clock runs out while the answer is owed.
        clock.advance(FAR);
        rx.recv_timeout(paddock_testkit::HANG_GUARD)
            .expect("the open ends once the time limit ended the browser")
    });
    assert!(
        matches!(&opened, Err(Error::Launch(m))
            if m.contains(&format!("time limit ({} s)", FAR.as_secs())) && m.contains("listing the pages")),
        "{:?}",
        opened.map(|_| ())
    );
    assert_eq!(b.ended_by(), EndedBy::TimeLimit);
}

/// A CPU sampler that reads more CPU time at every look while `working` is set, the same time once it is cleared (a browser
/// that started and then does nothing).
fn working_until_cleared() -> (CpuSampler, Arc<AtomicBool>) {
    let working = Arc::new(AtomicBool::new(true));
    let (w, used) = (working.clone(), std::sync::atomic::AtomicU64::new(0));
    let sampler: CpuSampler = Arc::new(move |_| {
        if w.load(Ordering::SeqCst) {
            used.fetch_add(1, Ordering::Relaxed);
        }
        Some(Duration::from_millis(used.load(Ordering::Relaxed)))
    });
    (sampler, working)
}

/// The watch of a launched browser carries the shared limits, never nil ones (the wiring `cdp` tests cannot see).
#[test]
fn a_launched_browsers_watch_has_the_shared_stall_and_spin_limits() {
    let f = Fixture::new(Mode::Obey, 1);
    let clock = FakeClock::new();
    let w = watch_of(None, &opts_on(&f, &clock));
    assert_eq!(w.stall, paddock_proc::STALL);
    assert_eq!(w.spin, paddock_proc::SPIN);
}

/// Moves `clock` on by `step` again and again until the watched wait has ended: each move is a look's chance to judge a later
/// time, and the test never releases the answer before the call has ended, so the answer cannot race the judgement. The hang guard
/// bounds a product that never ends it.
fn advance_until_ended(clock: &FakeClock, step: Duration, ended: &dyn Fn() -> bool) {
    assert!(
        paddock_testkit::wait::retry_within(
            paddock_testkit::HANG_GUARD,
            Duration::from_millis(20),
            || {
                if ended() {
                    return true;
                }
                clock.advance(step);
                false
            }
        ),
        "the watched wait ended on its clock"
    );
}

/// Holds the page list, counts the pages on another thread while `drive` moves the clock (it is told whether the count has
/// ended), then releases the answers; returns what the count ended with.
fn page_count_held(
    f: &Fixture,
    b: &Chromium,
    drive: impl FnOnce(&dyn Fn() -> bool),
) -> Result<usize> {
    f.fake.act(UserAction::HoldPageList).unwrap();
    let ended = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|s| {
        let (tx, rx) = std::sync::mpsc::channel();
        let ended = &ended;
        s.spawn(move || {
            let r = b.page_count();
            ended.store(true, Ordering::SeqCst);
            let _ = tx.send(r);
        });
        wait_until("the fake to hold the answer", || {
            f.fake.calls().iter().any(|c| c == "held Target.getTargets")
        });
        drive(&|| ended.load(Ordering::SeqCst));
        // Released before any result is read, so a failure never leaves the scope's thread waiting (it would hang the test).
        f.fake.act(UserAction::ReleaseAnswers).unwrap();
        rx.recv_timeout(paddock_testkit::HANG_GUARD)
            .expect("the page count ends")
    })
}

/// User decision 763 (CI run 10188, Windows: `every_helper_process_starts_on_the_first_try` and `a_new_tab_loads_a_page_at_once`
/// ended with `Timeout("a command")`): a command after the start had a fixed 5 s or 10 s deadline, so a loaded machine's
/// slow answer failed a browser that was working. It is now waited for while the browser makes progress: a minute on the
/// clock without the answer still waits, and the answer that comes then is taken. Here: a held answer, once released after the clock
/// moved a minute, is taken; that a working browser is left alone up to its limits (and no longer) is the pure case of
/// `cdp::tests::the_default_watch_ends_a_silent_idle_browser_at_the_stall_and_a_spinning_one_at_the_spin`, with the limits pinned below.
#[test]
fn a_held_answer_released_after_a_minute_on_the_clock_is_taken() {
    let f = Fixture::new(Mode::Obey, 1);
    let clock = FakeClock::new();
    let b = launch_on(&f, &clock, opts_on(&f, &clock)).unwrap();
    b.start_page().unwrap();
    // A minute on the clock passes with the browser working (its CPU time moves) and the answer held: the answer that then comes is taken.
    let counted = page_count_held(&f, &b, |_| clock.advance(Duration::from_secs(60)));
    assert_eq!(counted.unwrap(), 1);
}

/// A browser that stopped working (no answer, no DevTools message, no CPU time) ends the wait after the stall window on its
/// clock, with the command named, not after a fixed deadline and not never.
#[test]
fn after_the_start_a_browser_that_stopped_working_ends_the_wait_as_stalled_on_the_clock() {
    let f = Fixture::new(Mode::Obey, 1);
    let clock = FakeClock::new();
    let mut o = opts_on(&f, &clock);
    let (sampler, working) = working_until_cleared();
    o.cpu_sampler = Some(sampler);
    let b = launch_on(&f, &clock, o).unwrap();
    b.start_page().unwrap();
    working.store(false, Ordering::SeqCst);
    // The clock moves well past the stall window until the wait ends; the answer is held until it has, so there is no race to lose.
    let counted = page_count_held(&f, &b, |ended| {
        advance_until_ended(&clock, paddock_proc::STALL + Duration::from_secs(1), ended);
    });
    assert!(
        matches!(&counted, Err(Error::Stalled { method, spinning: false, .. }) if method == "Target.getTargets"),
        "{counted:?}"
    );
}

/// A browser that only uses CPU (no answer, no message, no I/O) is a loop: the wait ends after the spin window.
#[test]
fn after_the_start_a_browser_that_only_spins_ends_the_wait_after_the_spin_window() {
    let f = Fixture::new(Mode::Obey, 1);
    let clock = FakeClock::new();
    let b = launch_on(&f, &clock, opts_on(&f, &clock)).unwrap();
    b.start_page().unwrap();
    let counted = page_count_held(&f, &b, |ended| {
        // Each look reads more CPU (the busy sampler) and nothing else moves: a spin from the first look on.
        advance_until_ended(&clock, Duration::from_secs(60), ended);
    });
    assert!(
        matches!(&counted, Err(Error::Stalled { spinning: true, .. })),
        "{counted:?}"
    );
}

#[test]
fn a_browser_without_a_start_page_gets_a_new_one_after_the_wait_on_its_clock() {
    let f = Fixture::new(Mode::Obey, 0);
    let clock = FakeClock::new();
    let b = launch_on(&f, &clock, opts_on(&f, &clock)).unwrap();
    std::thread::scope(|s| {
        let h = s.spawn(|| b.start_page());
        // The watchdog and the start-page wait both wait on the clock.
        assert!(clock.wait_for_waiters(2, paddock_testkit::HANG_GUARD));
        assert!(
            !f.fake.calls().contains(&"Target.createTarget".to_string()),
            "no new page before the wait is over"
        );
        clock.advance(START_PAGE_WAIT);
        let p = h.join().unwrap().unwrap();
        assert!(!p.is_closed());
    });
    assert!(f.fake.calls().contains(&"Target.createTarget".to_string()));
}

#[test]
fn a_start_that_does_nothing_is_stuck_on_the_clock_not_after_a_fixed_wait() {
    let d = tempfile::tempdir().unwrap();
    let silent = Browser::chromium(
        paddock_testkit::StandIn::new(d.path(), "silent")
            .sleeps(Duration::from_secs(30))
            .install()
            .unwrap()
            .program(),
    );
    let clock = FakeClock::new();
    let mut o = opts(&d.path().join("p"));
    // No CPU at all: idle for the patience's 2 s of ticks, counted on the fake clock.
    o.cpu_sampler = Some(Arc::new(|_| Some(Duration::from_millis(5))));
    o.patience = Patience {
        idle: Duration::from_secs(2),
        cpu_every: 1,
        ..o.patience
    };
    (o.clock, o.max_lifetime) = (Arc::new(clock.clone()), FAR);
    let e = launch_on_options(&silent, &clock, o).err().unwrap();
    assert!(
        matches!(&e, Error::Launch(m) if m.contains("the browser")),
        "{e}"
    );
}

#[test]
fn a_busy_start_is_waited_for_and_a_spinning_one_is_given_up_on() {
    let d = tempfile::tempdir().unwrap();
    let silent = Browser::chromium(
        paddock_testkit::StandIn::new(d.path(), "silent")
            .sleeps(Duration::from_secs(30))
            .install()
            .unwrap()
            .program(),
    );
    let clock = FakeClock::new();
    let mut o = opts(&d.path().join("p"));
    // CPU time grows: not idle; at 3 CPU seconds without a port it is spinning.
    let used = std::sync::atomic::AtomicU64::new(0);
    o.cpu_sampler = Some(Arc::new(move |_| {
        Some(Duration::from_millis(used.fetch_add(50, Ordering::Relaxed)))
    }));
    o.patience = Patience {
        spin: Duration::from_secs(3),
        cpu_every: 1,
        ..o.patience
    };
    (o.clock, o.max_lifetime) = (Arc::new(clock.clone()), FAR);
    let e = launch_on_options(&silent, &clock, o).err().unwrap();
    assert!(
        matches!(&e, Error::Launch(m) if m.contains("the browser")),
        "{e}"
    );
}

#[test]
fn a_start_that_cannot_be_observed_is_bounded_by_the_hang_guard() {
    let d = tempfile::tempdir().unwrap();
    let silent = Browser::chromium(
        paddock_testkit::StandIn::new(d.path(), "silent")
            .sleeps(Duration::from_secs(30))
            .install()
            .unwrap()
            .program(),
    );
    let clock = FakeClock::new();
    let mut o = opts(&d.path().join("p"));
    // The OS gives no CPU time (no identity, no reading): the judge could never conclude, so the guard ends it.
    o.cpu_sampler = Some(Arc::new(|_| None));
    o.patience = Patience {
        hang_guard: Duration::from_secs(2),
        cpu_every: 1,
        ..o.patience
    };
    (o.clock, o.max_lifetime) = (Arc::new(clock.clone()), FAR);
    let e = launch_on_options(&silent, &clock, o).err().unwrap();
    assert!(
        matches!(&e, Error::Launch(m) if m.contains("the browser")),
        "{e}"
    );
}

#[test]
fn a_browser_stopped_at_start_is_paused_and_waited_for_not_called_idle() {
    let d = tempfile::tempdir().unwrap();
    let pid_file = d.path().join("pid");
    let stopped = Browser::chromium(
        paddock_testkit::StandIn::new(d.path(), "stopped")
            .answers(
                paddock_testkit::Actions::new()
                    .writes_with(&pid_file.to_string_lossy(), "{pid}\n")
                    .stops_itself()
                    .sleeps(Duration::from_secs(30)),
            )
            .install()
            .unwrap()
            .program(),
    );
    let clock = FakeClock::new();
    let mut o = opts(&d.path().join("p"));
    // A constant CPU time: only the pause keeps the idle count from ending the start.
    (o.clock, o.max_lifetime, o.cpu_sampler) = (
        Arc::new(clock.clone()),
        Duration::from_secs(30),
        Some(Arc::new(|_| Some(Duration::from_millis(5))) as CpuSampler),
    );
    o.patience = Patience {
        idle: Duration::from_secs(2),
        cpu_every: 1,
        ..o.patience
    };
    let e = std::thread::scope(|s| {
        let h = s.spawn(|| Chromium::launch_with(&stopped, &o, Sandbox::On));
        assert!(clock.wait_for_waiters(2, paddock_testkit::HANG_GUARD));
        // Time does not move until the browser is really stopped (the pid file is written just before).
        wait_until("the browser to stop", || {
            paddock_testkit_start::recorded::look_pid_file(&pid_file)
                .ok()
                .and_then(paddock_testkit_start::Recorded::running)
                .is_some_and(|id| {
                    paddock_testkit_start::wait_state(id, Duration::ZERO, |s| {
                        s == paddock_proc::RunState::Stopped
                    })
                })
        });
        while !h.is_finished() {
            if clock.waiters() >= 1 {
                clock.advance(POLL);
            }
            std::thread::yield_now();
        }
        h.join().unwrap().err().unwrap()
    });
    // Only the caller's cap ended it; the idle stall (which would say "has done nothing") never fired.
    assert!(
        matches!(&e, Error::Launch(m) if m.contains("did not start within 30 s")),
        "{e}"
    );
}

#[test]
fn a_start_ended_by_the_callers_cap_says_it_was_the_time_limit() {
    let d = tempfile::tempdir().unwrap();
    let silent = Browser::chromium(
        paddock_testkit::StandIn::new(d.path(), "silent")
            .sleeps(paddock_testkit::MAX_SLEEP)
            .install()
            .unwrap()
            .program(),
    );
    let clock = FakeClock::new();
    let mut o = opts(&d.path().join("p"));
    (o.clock, o.max_lifetime, o.cpu_sampler) = (
        Arc::new(clock.clone()),
        Duration::from_secs(2),
        Some(busy()),
    );
    let e = std::thread::scope(|s| {
        let h = s.spawn(|| Chromium::launch_with(&silent, &o, Sandbox::On));
        // Both waits are registered (the watchdog's 2 s and the start loop's tick) before time moves. From then on the
        // clock is moved on whenever anything waits: once the cap has fired the watchdog is gone and only the start loop
        // waits, and it must still be given the time to look again and find the browser ended (rule 49).
        assert!(
            clock.wait_for_waiters(2, paddock_testkit::HANG_GUARD),
            "the watchdog and the start-up wait"
        );
        while !h.is_finished() {
            if clock.waiters() >= 1 {
                clock.advance(POLL);
            }
            std::thread::yield_now();
        }
        h.join().unwrap().err().unwrap()
    });
    assert!(
        matches!(&e, Error::Launch(m) if m.contains("did not start within 2 s")),
        "{e}"
    );
    assert!(!e.to_string().contains("exited"), "{e}");
    assert!(
        paddock_proc::processes_mentioning(&silent.path.to_string_lossy())
            .unwrap()
            .is_empty(),
        "the browser was ended"
    );
}

#[test]
fn waiting_for_a_page_polls_and_times_out_on_the_clock() {
    let f = Fixture::new(Mode::Obey, 1);
    let clock = FakeClock::new();
    let b = launch_on(&f, &clock, opts_on(&f, &clock)).unwrap();
    let p = b.start_page().unwrap();
    let rule = Rule::default();
    f.fake.page_shows(&json!({"state": "loading"})).unwrap();
    std::thread::scope(|s| {
        let h = s.spawn(|| p.wait_ready(None, &rule, Duration::from_secs(10)));
        assert!(
            clock.wait_for_waiters(2, paddock_testkit::HANG_GUARD),
            "a poll waits on the clock"
        );
        f.fake
            .page_shows(&json!({"state": "complete", "quiet": 900.0}))
            .unwrap();
        clock.advance(Duration::from_millis(100));
        assert_eq!(
            h.join().unwrap().unwrap(),
            Outcome::Ready,
            "ready on the next poll"
        );
    });
    f.fake.page_shows(&json!({"state": "loading"})).unwrap();
    std::thread::scope(|s| {
        let h = s.spawn(|| p.wait_ready(None, &rule, Duration::from_secs(10)));
        assert!(clock.wait_for_waiters(2, paddock_testkit::HANG_GUARD));
        clock.advance(Duration::from_secs(10));
        // The poll after the deadline sees the time is up.
        while !h.is_finished() {
            if clock.waiters() >= 2 {
                clock.advance(Duration::from_millis(100));
            }
            std::thread::yield_now();
        }
        assert_eq!(
            h.join().unwrap().unwrap(),
            Outcome::TimedOut(Readiness::Loading)
        );
    });
}

#[test]
fn the_user_closing_the_window_ends_the_page_while_the_process_runs() {
    let f = Fixture::new(Mode::Obey, 1);
    let mut b = f.launch();
    let p = b.start_page().unwrap();
    assert_eq!(b.gone(&p), None);
    f.fake.act(UserAction::CloseWindow).unwrap();
    // The fake reports the close on its next message: any call triggers it.
    let _ = b.page_count();
    wait_until("the page to be gone", || p.is_closed());
    assert_eq!(b.gone(&p), Some(Gone::PageClosed));
    assert!(matches!(p.evaluate("1"), Err(Error::Closed)));
    assert!(matches!(
        p.navigate("https://x.test/", Duration::from_secs(5)),
        Err(Error::Closed)
    ));
    assert!(matches!(p.info(), Err(Error::Closed)));
    assert!(!p.exists().unwrap());
}

/// Regression (Spotter, Windows CI runs 6473 and 6563): a `Page.navigate` sent right after the tab was created, while its
/// own first navigation (`about:blank`) still ran, came back `net::ERR_ABORTED`. The fake keeps that navigation running
/// until told otherwise and cancels any load sent meanwhile, as Chrome can; the first load now waits for it instead.
#[test]
fn the_first_load_waits_until_the_tabs_own_first_navigation_has_settled() {
    let f = Fixture::new(Mode::Obey, 1);
    let b = f.launch();
    f.fake.act(UserAction::SlowStartPage).unwrap();
    let p = b.new_page().unwrap();
    // While it runs, the load is not even sent (the driver before the fix sent it and got ERR_ABORTED back at once).
    let e = p.navigate("https://a.test/", Duration::from_millis(200));
    assert!(matches!(e, Err(Error::Timeout(_))), "{e:?}");
    assert!(!f.fake.calls().iter().any(|c| c == "Page.navigate"));
    std::thread::scope(|s| {
        let load = s.spawn(|| p.navigate("https://a.test/", Duration::from_secs(20)));
        f.fake.act(UserAction::FinishStartPage).unwrap();
        load.join().unwrap().unwrap();
    });
    assert!(f.fake.calls().iter().any(|c| c == "Page.navigate"));
    // Settled once is settled: later loads do not wait for it again.
    p.navigate("https://b.test/", Duration::from_secs(10))
        .unwrap();
}

/// Regression (review P2-16): a network service that restarted while the page sat idle, between two loads, is not
/// blamed on a later abort: the process is looked up right before each load, so the evidence for "restarted" is always
/// about the load that was cancelled.
#[test]
fn a_restart_between_loads_is_not_blamed_on_the_next_abort() {
    let f = Fixture::new(Mode::Obey, 1);
    let b = f.launch();
    let p = b.new_page().unwrap();
    p.navigate("https://a.test/", Duration::from_secs(10))
        .unwrap();
    f.fake.act(UserAction::RestartNetworkService).unwrap();
    f.fake.act(UserAction::AbortLoads).unwrap();
    let e = p
        .navigate("https://b.test/", Duration::from_secs(10))
        .unwrap_err()
        .to_string();
    assert!(e.contains("network service unchanged (process 101)"), "{e}");
}

/// The events that would show the first navigation settled can leave the bounded event log (a busy page sends more than
/// it keeps); the page then counts it as settled instead of waiting out the caller's whole timeout for an event it can no
/// longer see.
#[test]
fn a_first_navigation_whose_events_left_the_log_counts_as_settled() {
    let f = Fixture::new(Mode::Obey, 1);
    let b = f.launch();
    f.fake.act(UserAction::SlowStartPage).unwrap();
    let p = b.new_page().unwrap();
    p.call("Debug.flood", json!({})).unwrap();
    // The load is sent (the fake, still on its first navigation, cancels it), not held until the 20 s run out.
    let e = p.navigate("https://a.test/", Duration::from_secs(20));
    assert!(
        matches!(&e, Err(Error::Protocol(m)) if m.contains("net::ERR_ABORTED")),
        "{e:?}"
    );
    assert!(f.fake.calls().iter().any(|c| c == "Page.navigate"));
}

/// Without a frame tree the main frame is the target id (as in Chrome): the running navigation is still found and
/// waited for. (With a frame tree the fake's main frame `F` differs from every target id, so the other tests show the
/// frame tree's id is the one used.)
#[test]
fn without_a_frame_tree_the_target_id_names_the_main_frame() {
    let f = Fixture::new(Mode::Obey, 1);
    let b = f.launch();
    f.fake.act(UserAction::SlowStartPage).unwrap();
    f.fake.act(UserAction::NoFrameTree).unwrap();
    let p = b.new_page().unwrap();
    let e = p.navigate("https://a.test/", Duration::from_millis(200));
    assert!(matches!(e, Err(Error::Timeout(_))), "{e:?}");
    assert!(!f.fake.calls().iter().any(|c| c == "Page.navigate"));
    f.fake.act(UserAction::FinishStartPage).unwrap();
    p.navigate("https://a.test/", Duration::from_secs(20))
        .unwrap();
}

#[test]
fn closing_the_window_ends_the_wait_for_the_tabs_first_navigation() {
    let f = Fixture::new(Mode::Obey, 1);
    let b = f.launch();
    f.fake.act(UserAction::SlowStartPage).unwrap();
    let p = b.new_page().unwrap();
    std::thread::scope(|s| {
        let load = s.spawn(|| p.navigate("https://a.test/", Duration::from_secs(20)));
        f.fake.act(UserAction::CloseWindow).unwrap();
        let _ = b.page_count();
        assert!(matches!(load.join().unwrap(), Err(Error::Closed)));
    });
}

#[test]
fn a_load_in_progress_ends_at_once_when_the_window_is_closed() {
    let f = Fixture::new(Mode::Obey, 1);
    let b = f.launch();
    let p = b.start_page().unwrap();
    f.fake.act(UserAction::StallLoads).unwrap();
    let since = p.conn.mark();
    p.call("Page.navigate", json!({"url": "https://slow.test/"}))
        .unwrap();
    f.fake.act(UserAction::CloseWindow).unwrap();
    let _ = b.page_count();
    assert!(matches!(
        p.wait_load(since, Duration::from_secs(20)),
        Err(Error::Closed)
    ));
}

#[test]
fn a_page_that_never_loads_times_out_and_back_is_not_an_error() {
    let f = Fixture::new(Mode::Obey, 1);
    let b = f.launch();
    let p = b.start_page().unwrap();
    p.back(Duration::from_secs(10)).unwrap();
    f.fake.act(UserAction::StallLoads).unwrap();
    let _ = b.page_count();
    assert!(matches!(
        p.navigate("https://slow.test/", Duration::ZERO),
        Err(Error::Timeout(_))
    ));
    p.back(Duration::ZERO).unwrap();
}

#[test]
fn quitting_and_a_lost_connection_are_told_apart() {
    let f = Fixture::new(Mode::Obey, 1);
    let mut b = f.launch();
    let p = b.start_page().unwrap();
    f.fake.act(UserAction::DropConnection).unwrap();
    let _ = b.page_count();
    wait_until("the connection to drop", || b.conn.is_closed());
    assert_eq!(b.gone(&p), Some(Gone::Disconnected));
    assert!(matches!(b.page_count(), Err(Error::Closed)));
    f.fake.act(UserAction::Quit).unwrap();
    wait_until("the process to exit", || !b.proc().is_running());
    assert_eq!(b.gone(&p), Some(Gone::Exited));
    // conformance: grace-free — the process exited before this close, so it waits out no grace
    assert!(b.close(), "it had ended already");
}

#[test]
fn the_time_limit_runs_on_the_injected_clock() {
    let f = Fixture::new(Mode::IgnoreClose, 1);
    let clock = FakeClock::new();
    let mut b = launch_on(&f, &clock, opts_on(&f, &clock)).unwrap();
    assert!(
        clock.wait_for_waiters(1, paddock_testkit::HANG_GUARD),
        "the watchdog waits on the clock"
    );
    assert_eq!(b.ended_by(), EndedBy::Nothing);
    clock.advance(FAR);
    wait_until("the browser to be ended", || !b.proc().is_running());
    assert_eq!(b.ended_by(), EndedBy::TimeLimit);
    b.kill();
}

#[test]
fn the_memory_cap_ends_the_tree() {
    let f = Fixture::new(Mode::IgnoreClose, 1);
    let grow = Arc::new(AtomicBool::new(false));
    let g = grow.clone();
    let mut o = opts(&f.base());
    o.memory_cap = Some(1 << 20);
    o.memory_sampler = Some(Arc::new(
        move |_| if g.load(Ordering::SeqCst) { 1 << 30 } else { 0 },
    ));
    let mut b = Chromium::launch_with(&f.exe(), &o, Sandbox::On).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(b.ended_by(), EndedBy::Nothing);
    grow.store(true, Ordering::SeqCst);
    wait_until("the cap to end the browser", || {
        b.ended_by() == EndedBy::MemoryCap
    });
    wait_until("the process to end", || !b.proc().is_running());
    b.kill();
}

#[test]
fn a_browser_over_the_cap_while_it_starts_fails_to_launch_and_says_why() {
    // A browser that never gets as far as its port file, so the cap (not the start) decides, whatever the machine's speed.
    let d = tempfile::tempdir().unwrap();
    let starting = Browser::chromium(
        paddock_testkit::StandIn::new(d.path(), "starting")
            .sleeps(Duration::from_secs(30))
            .install()
            .unwrap()
            .program(),
    );
    let mut o = opts(&d.path().join("p"));
    o.memory_cap = Some(1);
    o.memory_sampler = Some(Arc::new(|_| u64::MAX));
    let e = Chromium::launch_with(&starting, &o, Sandbox::On)
        .err()
        .unwrap()
        .to_string();
    assert!(e.contains("more memory than allowed"), "{e}");
}

#[test]
fn a_quick_browser_over_the_cap_is_caught_when_it_connects() {
    // The fake may connect before the watcher's first look; the launch looks once more then, so the outcome is the same.
    let f = Fixture::new(Mode::IgnoreClose, 1);
    let mut o = opts(&f.base());
    o.memory_cap = Some(1);
    o.memory_sampler = Some(Arc::new(|_| u64::MAX));
    let e = Chromium::launch_with(&f.exe(), &o, Sandbox::On)
        .err()
        .unwrap()
        .to_string();
    assert!(e.contains("more memory than allowed"), "{e}");
}

#[test]
fn a_port_that_refuses_is_tried_again_until_the_start_is_judged_stuck() {
    let d = tempfile::tempdir().unwrap();
    // A port file that names a closed port (1), then the browser waits.
    let refusing = Browser::chromium(
        paddock_testkit::StandIn::new(d.path(), "refusing")
            .answers(
                paddock_testkit::Actions::new()
                    .writes_with(
                        "{flag:--user-data-dir=}/DevToolsActivePort",
                        "1\n/devtools/browser/x\n",
                    )
                    .sleeps(Duration::from_secs(30)),
            )
            .install()
            .unwrap()
            .program(),
    );
    let clock = FakeClock::new();
    let mut o = opts(&d.path().join("p"));
    (o.clock, o.max_lifetime) = (Arc::new(clock.clone()), Duration::from_secs(3600));
    // No CPU: idle after 2 s of ticks, which ends the retries of the refused port.
    o.cpu_sampler = Some(Arc::new(|_| Some(Duration::from_millis(5))));
    o.patience = Patience {
        idle: Duration::from_secs(2),
        cpu_every: 1,
        ..o.patience
    };
    std::thread::scope(|s| {
        let h = s.spawn(|| Chromium::launch_with(&refusing, &o, Sandbox::On));
        let written = || {
            std::fs::read_dir(d.path().join("p"))
                .map(|rd| {
                    rd.flatten().any(|e| {
                        std::fs::read_to_string(e.path().join("DevToolsActivePort"))
                            .is_ok_and(|t| t.ends_with("/devtools/browser/x\n"))
                    })
                })
                .unwrap_or(false)
        };
        wait_until("the whole port file", written);
        // Polls after the file is there: each is refused and tried again while time is left.
        for _ in 0..3 {
            assert!(
                clock.wait_for_waiters(2, paddock_testkit::HANG_GUARD),
                "the watchdog and the start-up wait"
            );
            clock.advance(POLL);
        }
        while !h.is_finished() {
            if clock.waiters() >= 2 {
                clock.advance(POLL);
            }
            std::thread::yield_now();
        }
        let e = h.join().unwrap().err().unwrap();
        assert!(matches!(e, Error::Connection(_)), "{e}");
    });
}

#[test]
fn a_launch_without_a_memory_cap_uses_a_plain_child() {
    let f = Fixture::new(Mode::Obey, 1);
    let mut o = opts(&f.base());
    o.memory_cap = None;
    let mut b = Chromium::launch_with(&f.exe(), &o, Sandbox::On).unwrap();
    // conformance: hang-guard — the exit is waited for on the condition; a loaded runner needs more than the grace
    assert!(b.close_gracefully(paddock_testkit::HANG_GUARD));
}

#[test]
fn a_failed_start_reports_the_browsers_error_output_and_leaves_no_profile() {
    let base = tempfile::tempdir().unwrap();
    let exe = paddock_testkit::StandIn::new(base.path(), "fake-chrome")
        .stderr("Running as root without --no-sandbox is not supported")
        .exit(1)
        .install()
        .unwrap();
    let exe = exe.program();
    let profiles = base.path().join("profiles");
    let e = Chromium::launch(&Browser::chromium(exe), &opts(&profiles))
        .err()
        .unwrap()
        .to_string();
    assert!(
        e.contains("exited right after it started") && e.contains("without --no-sandbox"),
        "{e}"
    );
    assert_eq!(std::fs::read_dir(&profiles).unwrap().count(), 0);
    let quiet = paddock_testkit::StandIn::new(base.path(), "quiet")
        .install()
        .unwrap();
    let e = Chromium::launch(&Browser::chromium(quiet.program()), &opts(&profiles))
        .err()
        .unwrap()
        .to_string();
    assert!(e.ends_with("exited right after it started"), "{e}");
}

#[test]
fn missing_executable_or_profile_folder_is_a_launch_error() {
    let base = tempfile::tempdir().unwrap();
    let e = Chromium::launch(
        &Browser::chromium("/nonexistent/chrome"),
        &opts(base.path()),
    )
    .err()
    .unwrap();
    assert!(matches!(e, Error::Launch(_)));
    assert_eq!(std::fs::read_dir(base.path()).unwrap().count(), 0);
    let file = base.path().join("file");
    std::fs::write(&file, b"x").unwrap();
    let e = Chromium::launch(&Browser::chromium("/nonexistent/chrome"), &opts(&file))
        .err()
        .unwrap();
    assert!(e.to_string().contains("profile folder"), "{e}");
}

// ---- pages ----

/// Regression (CI run 8060, Spotter's copy of this wait): a look at the page that the browser answered later than the fixed
/// 10 s command deadline ended the wait with `Timeout("a command")`, inside a longer page budget. The page's own time now
/// bounds every look: with the fake holding `Runtime.evaluate`, a 300 ms wait ends at once with a timeout naming the look.
#[test]
fn a_look_the_browser_does_not_answer_ends_with_the_pages_time_and_says_so() {
    let f = Fixture::new(Mode::Obey, 1);
    let b = f.launch();
    let p = b.start_page().unwrap();
    f.fake.act(UserAction::HoldEvaluate).unwrap();
    let ended = std::thread::scope(|s| {
        let (tx, rx) = std::sync::mpsc::channel();
        let p = &p;
        s.spawn(move || {
            let _ = tx.send(p.wait_ready(None, &Rule::default(), Duration::from_millis(300)));
        });
        // The old fixed deadline is 10 s; the page's time is 0.3 s.
        let r = rx.recv_timeout(Duration::from_secs(5)); // conformance: expiry-under-test — the caller's 0.3 s must end the look long before the old fixed 10 s
        f.fake.act(UserAction::ReleaseAnswers).unwrap();
        if r.is_err() {
            let _ = rx.recv_timeout(paddock_testkit::HANG_GUARD);
        }
        r
    });
    assert!(
        matches!(&ended, Ok(Err(Error::Timeout(m))) if *m == crate::page::READINESS_UNANSWERED),
        "{:?}",
        ended.map(|r| r.map(|_| ()))
    );
}

#[test]
fn a_page_is_read_snapshot_by_snapshot() {
    let f = Fixture::new(Mode::Obey, 1);
    let b = f.launch();
    let p = b.start_page().unwrap();
    p.track_dom_changes().unwrap();
    p.block_heavy(true).unwrap();
    p.block_heavy(false).unwrap();
    assert_eq!(p.screenshot_png().unwrap(), "iVBORw0KGgo=");
    assert!(p.load_finished().unwrap());
    assert_eq!(p.evaluate("x").unwrap(), Value::Null);
    f.fake.page_shows(&json!("plain text")).unwrap();
    assert_eq!(p.text_excerpt().unwrap(), "plain text");
    f.fake
        .page_shows(&json!({"state": "complete", "present": true, "quiet": 900.0, "pw": false, "url": "https://a.test/",
            "title": "A", "text": "content", "html": "<html></html>"}))
        .unwrap();
    let s = p.snapshot(Some("#main")).unwrap();
    assert_eq!(
        (
            s.url.as_str(),
            s.title.as_str(),
            s.quiet_ms,
            s.element_present
        ),
        ("https://a.test/", "A", 900, Some(true))
    );
    assert!(s.load_finished && !s.has_password_field);
    assert_eq!(
        p.wait_ready(Some("#main"), &Rule::default(), Duration::from_secs(10))
            .unwrap(),
        Outcome::Ready
    );
    assert_eq!(p.challenge().unwrap(), None);
    assert_eq!(
        p.capture().unwrap(),
        ("<html></html>".to_string(), "https://a.test/".to_string())
    );
    f.fake
        .page_shows(&json!({"state": "complete", "quiet": 10.0, "text": "Verify you are human"}))
        .unwrap();
    assert_eq!(
        p.wait_ready(None, &Rule::default(), Duration::from_secs(10))
            .unwrap(),
        Outcome::Challenge(crate::Challenge::HumanCheck)
    );
    f.fake.page_shows(&json!({"state": "loading"})).unwrap();
    assert_eq!(
        p.wait_ready(None, &Rule::default(), Duration::ZERO)
            .unwrap(),
        Outcome::TimedOut(Readiness::Loading)
    );
    f.fake
        .page_shows(&json!({"exception": "ReferenceError: x"}))
        .unwrap();
    assert!(matches!(p.evaluate("x"), Err(Error::Protocol(m)) if m.contains("ReferenceError")));
    // The cap is proved with a few bytes: `MAX_HTML` itself is 16 MiB, whose transfer through the fake browser in a debug
    // build outlasted the call timeout on a loaded CI runner (macOS run 6726).
    f.fake.page_shows(&json!({"html": "x".repeat(9)})).unwrap();
    assert!(
        p.capture_within(8)
            .unwrap_err()
            .to_string()
            .contains("larger")
    );
    assert_eq!(p.capture_within(9).unwrap().0, "x".repeat(9));
}

#[test]
fn a_helper_that_left_the_process_group_is_ended_with_the_browser() {
    let d = tempfile::tempdir().unwrap();
    let dir = d.path().join("chromium-helper-test");
    std::fs::create_dir_all(&dir).unwrap();
    // A "helper" outside the browser's tree whose command line names the profile (one process, no children).
    let log = dir.join("helper.log");
    std::fs::write(&log, b"").unwrap();
    let mut cmd = paddock_proc::command("tail");
    cmd.arg("-f").arg(&log);
    let mut helper = cmd.spawn().unwrap();
    wait_until("the helper to show up", || {
        !paddock_proc::processes_mentioning(&dir.to_string_lossy())
            .unwrap()
            .is_empty()
    });
    assert_eq!(end_leftovers(&dir), Leftover::Nobody);
    helper.wait().unwrap();
    assert_eq!(
        paddock_proc::processes_mentioning(&dir.to_string_lossy()),
        Some(Vec::new())
    );
}

#[test]
fn a_profile_that_cannot_be_removed_is_given_up_without_failing() {
    let d = tempfile::tempdir().unwrap();
    assert!(!cleanup_with(d.path(), &|_| Err(std::io::Error::other(
        "busy"
    ))));
    assert!(
        cleanup_with(&d.path().join("gone"), &|_| Err(std::io::Error::other(
            "busy"
        ))),
        "nothing left to remove"
    );
    cleanup(&d.path().join("kept"), false, &Leftover::Nobody);
}

/// The profile is asked about at each end: a close, the drop after it, and a start that fails.
#[test]
fn the_profile_of_a_browser_that_may_still_run_stays() {
    let f = Fixture::new(Mode::Obey, 1);
    let mut b = Chromium::launch(&f.exe(), &opts(&f.base())).unwrap();
    let dir = b.dir.clone();
    STAYS.set(true);
    b.close();
    assert!(dir.try_exists().unwrap(), "after the close");
    drop(b);
    assert!(dir.try_exists().unwrap(), "after the drop");
    let profiles = || std::fs::read_dir(f.base()).unwrap().count();
    let before = profiles();
    let mut o = opts(&f.base());
    o.memory_cap = Some(1);
    o.memory_sampler = Some(Arc::new(|_| 2));
    assert!(Chromium::launch(&f.exe(), &o).is_err());
    assert_eq!(profiles(), before + 1, "after a start that failed");
    STAYS.set(false);
    assert!(Chromium::launch(&f.exe(), &o).is_err());
    assert_eq!(profiles(), before + 1, "nobody was left of that one");
    // The tree has ended, but nobody could look for a helper that had left it.
    let mut b = Chromium::launch(&f.exe(), &opts(&f.base())).unwrap();
    BLIND.set(true);
    b.close();
    assert_eq!(profiles(), before + 2, "after a search that saw nothing");
    assert!(Chromium::launch(&f.exe(), &o).is_err());
    assert_eq!(profiles(), before + 3, "the same after a failed start");
}

#[test]
fn a_theme_that_cannot_be_written_does_not_stop_the_launch() {
    let f = Fixture::new(Mode::Obey, 1);
    let kept = f.dir.path().join("kept");
    std::fs::create_dir_all(&kept).unwrap();
    std::fs::write(kept.join("Default"), b"a file, not a folder").unwrap();
    let mut o = opts(&f.base());
    (o.profile, o.accent) = (Profile::Persistent(kept), Some(0x336699));
    let mut b = Chromium::launch_with(&f.exe(), &o, Sandbox::On).unwrap();
    // conformance: hang-guard — the exit is waited for on the condition; a loaded runner needs more than the grace
    assert!(b.close_gracefully(paddock_testkit::HANG_GUARD));
}

#[test]
fn a_garbled_port_file_or_a_silent_browser_fails_the_launch() {
    let d = tempfile::tempdir().unwrap();
    let garbled = Browser::chromium(
        paddock_testkit::StandIn::new(d.path(), "garbled")
            .answers(
                paddock_testkit::Actions::new()
                    .writes_with("{flag:--user-data-dir=}/DevToolsActivePort", "nonsense\n"),
            )
            .install()
            .unwrap()
            .program(),
    );
    let e = Chromium::launch_with(&garbled, &opts(&d.path().join("p")), Sandbox::On)
        .err()
        .unwrap();
    assert!(matches!(e, Error::Launch(_)), "{e}");
    let silent = Browser::chromium(
        paddock_testkit::StandIn::new(d.path(), "silent")
            .sleeps(Duration::from_secs(30))
            .install()
            .unwrap()
            .program(),
    );
    let clock = FakeClock::new();
    let mut o = opts(&d.path().join("p"));
    o.cpu_sampler = Some(Arc::new(|_| Some(Duration::ZERO)));
    o.patience = Patience {
        idle: Duration::ZERO,
        cpu_every: 1,
        ..o.patience
    };
    o.clock = Arc::new(clock.clone());
    let e = launch_on_options(&silent, &clock, o).err().unwrap();
    assert!(
        matches!(&e, Error::Launch(m) if m.contains("the browser")),
        "{e}"
    );
    assert!(
        paddock_proc::processes_mentioning(&silent.path.to_string_lossy())
            .unwrap()
            .is_empty(),
        "the silent browser was ended"
    );
}

#[test]
fn the_connection_bounds_waits_and_keeps_only_recent_events() {
    let f = Fixture::new(Mode::Obey, 1);
    let mut b = f.launch();
    assert!(matches!(
        b.conn.call(None, "Debug.hang", json!({}), Duration::ZERO),
        Err(Error::Timeout("a command"))
    ));
    b.conn
        .call(None, "Debug.flood", json!({}), Duration::from_secs(20))
        .unwrap();
    assert!(b.conn.mark() >= 1100);
    assert!(
        b.conn
            .wait_event(0, Duration::ZERO, |e| e.method == "Debug.event")
            .is_some(),
        "the newest events are kept"
    );
    let p = b.start_page().unwrap();
    assert!(
        matches!(p.navigate("https://unreachable.test/", Duration::from_secs(10)), Err(Error::Protocol(m)) if m.contains("did not load"))
    );
    f.fake.act(UserAction::DropConnection).unwrap();
    assert_eq!(
        b.conn
            .wait_event(u64::MAX, Duration::from_secs(20), |_| false)
            .map(|e| e.method),
        None
    );
    assert!(
        b.conn.is_closed(),
        "the wait ended because the connection closed"
    );
    assert!(matches!(
        b.conn
            .call(None, "Target.getTargets", json!({}), Duration::from_secs(5)),
        Err(Error::Closed)
    ));
    b.kill();
}

#[test]
fn going_back_ends_at_once_when_the_window_is_closed_meanwhile() {
    let f = Fixture::new(Mode::Obey, 1);
    let b = f.launch();
    let p = b.start_page().unwrap();
    f.fake.act(UserAction::StallLoads).unwrap();
    let _ = b.page_count();
    std::thread::scope(|s| {
        s.spawn(|| {
            wait_until("the history step", || {
                f.fake
                    .calls()
                    .iter()
                    .any(|c| c == "Page.navigateToHistoryEntry")
            });
            f.fake.act(UserAction::CloseWindow).unwrap();
        });
        assert!(matches!(
            p.back(Duration::from_secs(20)),
            Err(Error::Closed)
        ));
    });
}

/// `capture` applies [`MAX_HTML`] (`capture_within` takes it as a parameter so tests need not move that much); the cap is
/// part of the contract with the apps, so a change to it is a deliberate one.
#[test]
fn the_page_size_cap_is_sixteen_mebibytes() {
    assert_eq!(MAX_HTML, 16 << 20);
}

#[test]
fn a_sweep_removes_nothing_when_the_process_table_cannot_be_read() {
    use paddock_proc::Presence::{Gone, Running, Unknown};
    let base = tempfile::tempdir().unwrap();
    let made = |pid: u32| {
        let d = base.path().join(format!("{PROFILE_PREFIX}{pid}-1-0"));
        std::fs::create_dir(&d).unwrap();
        d
    };
    let (a, b, c) = (made(4_000_001), made(4_000_002), made(4_000_003));
    assert_eq!(sweep_profiles_by_presence(base.path(), &|_, _| Unknown), 0);
    assert_eq!(sweep_profiles_by_presence(base.path(), &|_, _| Running), 0);
    assert!(a.try_exists().unwrap() && b.try_exists().unwrap() && c.try_exists().unwrap());
    assert_eq!(
        sweep_profiles_by_presence(base.path(), &|pid, _| if pid == 4_000_002 {
            Running
        } else {
            Gone
        }),
        2
    );
    assert!(!a.try_exists().unwrap() && b.try_exists().unwrap() && !c.try_exists().unwrap());
}

/// `warm_up` runs the browser's `--version` to its end through the shared `paddock_proc::warm_up` (tested there against a
/// released-by-gate stand-in) and reports a failed first run as a launch error naming the status and the output.
#[cfg(target_os = "macos")]
#[test]
fn warm_up_is_the_shared_first_run_and_a_failure_is_a_launch_error() {
    let base = tempfile::tempdir().unwrap();
    let write = |stand_in: paddock_testkit::StandIn| Browser {
        flavor: crate::discover::Flavor::Chromium,
        path: stand_in.install().unwrap().program().to_path_buf(),
    };
    assert!(
        warm_up(&write(
            paddock_testkit::StandIn::new(base.path(), "good").stdout("Fake Chrome 1.0")
        ))
        .is_ok()
    );
    let e = warm_up(&write(
        paddock_testkit::StandIn::new(base.path(), "bad")
            .stderr("bundle damaged")
            .exit(5),
    ))
    .unwrap_err();
    assert!(matches!(e, Error::Launch(_)), "{e:?}");
    let text = e.to_string();
    assert!(
        text.contains("exit status: 5") && text.contains("bundle damaged"),
        "{text}"
    );
    let missing = Browser {
        flavor: crate::discover::Flavor::Chromium,
        path: base.path().join("nope"),
    };
    assert!(matches!(warm_up(&missing), Err(Error::Launch(_))));
}

/// Off macOS `warm_up` starts nothing: on Windows `chrome --version` starts the browser.
#[cfg(not(target_os = "macos"))]
#[test]
fn warm_up_starts_nothing_off_macos() {
    let missing = Browser {
        flavor: crate::discover::Flavor::Chromium,
        path: std::path::PathBuf::from("/no/such/browser"),
    };
    assert_eq!(warm_up(&missing).unwrap(), Duration::ZERO);
}

/// Launches a stand-in that records the browser's temp folder (`MAC_CHROMIUM_TMPDIR`) and its profile, writes into that temp
/// folder (so it must exist) and exits; returns (temp, profile) as the stand-in saw them.
fn temp_folder_seen(o: &LaunchOptions, d: &Path) -> (String, String) {
    let seen = d.join("seen.txt");
    let exe = Browser::chromium(
        paddock_testkit::StandIn::new(d, "temp-chrome")
            .when_args(
                &[],
                paddock_testkit::Actions::new()
                    .writes_with("{env:MAC_CHROMIUM_TMPDIR|/nonexistent}/written", "x")
                    .writes_with(
                        &seen.to_string_lossy(),
                        "{env:MAC_CHROMIUM_TMPDIR|unset}\n{flag:--user-data-dir=}\n",
                    )
                    .exit(1),
            )
            .install()
            .unwrap()
            .program(),
    );
    let e = Chromium::launch_with(&exe, o, Sandbox::On)
        .err()
        .unwrap()
        .to_string();
    let seen = std::fs::read_to_string(&seen).unwrap_or_else(|_| {
        panic!("the stand-in did not get to write its record (no temp folder?): {e}")
    });
    assert!(
        !e.contains("nonexistent"),
        "the temp folder did not exist: {e}"
    );
    let mut lines = seen.lines().map(str::to_string);
    (
        lines.next().unwrap_or_default(),
        lines.next().unwrap_or_default(),
    )
}

/// The browser's own temp folder is a fresh folder inside its profile (`MAC_CHROMIUM_TMPDIR`), never the user's temp
/// folder: Chrome reads through that folder when it quits, and with 900,000 leftover entries in it the quit outlasted the
/// close grace and the browser was killed (Spotter's copy, CI 8334, 8341, 8346).
#[test]
fn the_browser_gets_a_fresh_temp_folder_inside_its_profile() {
    let d = tempfile::tempdir().unwrap();
    let (temp, profile) = temp_folder_seen(&opts(&d.path().join("p")), d.path());
    assert!(!profile.is_empty());
    assert_eq!(Path::new(&temp), Path::new(&profile).join(BROWSER_TEMP));
    // A kept profile gets the same folder, emptied at each start.
    let kept = d.path().join("kept");
    std::fs::create_dir_all(kept.join(BROWSER_TEMP).join("old")).unwrap();
    let mut o = opts(&d.path().join("p"));
    o.profile = Profile::Persistent(kept.clone());
    let (temp, _) = temp_folder_seen(&o, d.path());
    assert_eq!(Path::new(&temp), kept.join(BROWSER_TEMP));
    assert!(!kept.join(BROWSER_TEMP).join("old").try_exists().unwrap());
}

#[test]
fn planted_late_old_form() {
    let f = Fixture::new(Mode::IgnoreClose, 1);
    let mut b = f.launch();
    f.fake.act(UserAction::ReadLate).unwrap();
    let dir = b.profile_dir().to_path_buf();
    assert_eq!(b.close_answered(), None, "no close sent yet");
    assert!(
        // conformance: expiry-under-test — the browser must not exit in this grace; the close then ends it
        !b.close_gracefully(Duration::from_millis(200)),
        "it had to be ended"
    );
    // It took the request and did not exit: the fake's own record shows the request arrived (awaited on that condition, never on the
    // grace: whether its answer got back inside 200 ms depends on the machine's load, run 11309 job 82322 "crate (ubuntu-latest, 2/3)"
    // read Some(false) on a starved runner). A close was sent, so the answer is some (`close_answered_of` maps it, tested below).
    eprintln!(
        "the fake noted {:?}, runs: {}",
        f.fake.calls(),
        b.is_running()
    );
    wait_until("the fake browser received Browser.close", || {
        f.fake.calls().iter().any(|c| c == "Browser.close")
    });
    assert!(b.close_answered().is_some(), "a close was sent");
    assert!(!b.is_running());
    assert!(!dir.try_exists().unwrap());
}

#[test]
fn planted_late_new_form() {
    let f = Fixture::new(Mode::IgnoreClose, 1);
    let mut b = f.launch();
    f.fake.act(UserAction::ReadLate).unwrap();
    let dir = b.profile_dir().to_path_buf();
    // The test asks first, with all the time it needs, so the browser has taken a close and stayed before the grace begins. Whether it
    // also reads the close of that grace depends on the machine: nothing here waits for it, because an ended browser notes nothing any
    // more (run 16059, job 104718 "crate (ubuntu-latest, 2/3)": 300 s of waiting for a note after the browser had been ended).
    b.conn
        .call(
            None,
            "Browser.close",
            json!({}),
            paddock_testkit::HANG_GUARD,
        )
        .expect("the browser answers the close that it ignores");
    assert!(f.fake.calls().contains(&"Browser.close".to_string()));
    assert_eq!(b.close_answered(), None, "close_gracefully sent none yet");
    assert!(
        // conformance: expiry-under-test — the browser must not exit in this grace; the close then ends it
        !b.close_gracefully(Duration::from_millis(200)),
        "it had to be ended"
    );
    eprintln!(
        "the fake noted {:?}, runs: {}",
        f.fake.calls(),
        b.is_running()
    );
    assert!(b.close_answered().is_some(), "a close was sent");
    assert!(!b.is_running());
    assert!(!dir.try_exists().unwrap());
}

#[test]
fn planted_not_ended() {
    let f = Fixture::new(Mode::IgnoreClose, 1);
    let mut b = f.launch();
    let dir = b.profile_dir().to_path_buf();
    // The test asks first, with all the time it needs, so the browser has taken a close and stayed before the grace begins. Whether it
    // also reads the close of that grace depends on the machine: nothing here waits for it, because an ended browser notes nothing any
    // more (run 16059, job 104718 "crate (ubuntu-latest, 2/3)": 300 s of waiting for a note after the browser had been ended).
    b.conn
        .call(
            None,
            "Browser.close",
            json!({}),
            paddock_testkit::HANG_GUARD,
        )
        .expect("the browser answers the close that it ignores");
    assert!(f.fake.calls().contains(&"Browser.close".to_string()));
    assert_eq!(b.close_answered(), None, "close_gracefully sent none yet");
    assert!(
        // conformance: expiry-under-test — the browser must not exit in this grace; the close then ends it
        !b.close_gracefully(Duration::from_millis(200)),
        "it had to be ended"
    );
    assert!(b.close_answered().is_some(), "a close was sent");
    assert!(!b.is_running());
    assert!(!dir.try_exists().unwrap());
}

#[test]
fn planted_not_sent() {
    let f = Fixture::new(Mode::IgnoreClose, 1);
    let mut b = f.launch();
    let dir = b.profile_dir().to_path_buf();
    // The test asks first, with all the time it needs, so the browser has taken a close and stayed before the grace begins. Whether it
    // also reads the close of that grace depends on the machine: nothing here waits for it, because an ended browser notes nothing any
    // more (run 16059, job 104718 "crate (ubuntu-latest, 2/3)": 300 s of waiting for a note after the browser had been ended).
    b.conn
        .call(
            None,
            "Browser.close",
            json!({}),
            paddock_testkit::HANG_GUARD,
        )
        .expect("the browser answers the close that it ignores");
    assert!(f.fake.calls().contains(&"Browser.close".to_string()));
    assert_eq!(b.close_answered(), None, "close_gracefully sent none yet");
    assert!(
        // conformance: expiry-under-test — the browser must not exit in this grace; the close then ends it
        !b.close_gracefully(Duration::from_millis(200)),
        "it had to be ended"
    );
    assert!(b.close_answered().is_some(), "a close was sent");
    assert!(!b.is_running());
    assert!(!dir.try_exists().unwrap());
}

#[test]
fn planted_no_note() {
    let f = Fixture::new(Mode::Obey, 1);
    let mut b = f.launch();
    f.fake.act(UserAction::NoNote).unwrap();
    assert!(
        f.fake.args().contains(&NO_TESTING_FIELD_TRIALS.to_string()),
        "a Chromium build starts without its testing config"
    );
    assert_eq!(
        b.helper_starts().unwrap(),
        None,
        "a reply without histograms"
    );
    f.fake.histograms(None).unwrap();
    assert_eq!(
        b.helper_starts().unwrap(),
        None,
        "a browser without the method"
    );
    f.fake
        .histograms(Some(&json!({"histograms": [
            {"name": "ChildProcess.Launched.UtilityProcessHash", "count": 2},
            {"name": "ChildProcess.LaunchFailed.UtilityProcessErrorCode", "count": 1}
        ]})))
        .unwrap();
    assert_eq!(
        b.helper_starts().unwrap(),
        Some(HelperStarts {
            started: 2,
            failed: 1,
            ..HelperStarts::default()
        })
    );
    // conformance: hang-guard — the exit is waited for on the condition; a loaded runner needs more than the grace
    assert!(b.close_gracefully(paddock_testkit::HANG_GUARD));
    // The browser notes the close before it exits and has exited: the note is there now or never, so nothing waits for it. Whether its
    // answer was heard in the two seconds that the call allows depends on the machine (`close_answered_of` has the table of that).
    assert!(f.fake.calls().contains(&"Browser.close".to_string()));
    assert!(b.close_answered().is_some(), "a close was sent");
    assert!(
        matches!(b.helper_starts(), Err(Error::Closed)),
        "a closed browser is an error"
    );
}
