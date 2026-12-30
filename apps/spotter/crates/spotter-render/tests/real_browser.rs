//! Runs the dedicated test browser (pinned Chrome for Testing; not measured when absent, never the system Chrome) against a local server.
//! Profiles live in temp folders; nothing touches a user profile or a real host.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::await_holding_lock)] // the lock is what serialises the tests

mod support;

use paddock_proc::Terminated;
use spotter_render::discover::{find_for_tests, test_browser_flags, Browser};
use spotter_render::launch::{Chromium, EndedBy, LaunchOptions, Mode};
use spotter_render::process::processes_mentioning;
use spotter_render::{ChromiumRenderer, PageRenderer, RenderError};
use std::path::Path;
use std::time::{Duration, Instant};
use support::net_log::NetLog;
use support::{serve, Reply};

const PAGE: &str = "<!doctype html><html><head><title>Rendered</title></head><body><div id=v>loading</div><ul id=r></ul>\
<script>setTimeout(()=>{document.getElementById('v').textContent='version 1.2.3';\
for(let i=1;i<=3;i++){const l=document.createElement('li');l.className='rel';l.textContent='item '+i;r.appendChild(l);}},400)</script></body></html>";

/// The guard for a browser start that hangs. A start ends when the browser is ready or has exited (ADR 0071); on a shared
/// host a starved browser gets its first CPU late (run 7918 and 7929: over 20 s), and only a start that is still silent
/// after this long is a failure. nextest's waiver for these tests (apps/spotter/.config/nextest.toml) allows for it.
const START_GUARD: Duration = Duration::from_secs(120);

/// The guard for a browser that never quits after `Browser.close`: a hang detector, never a speed limit (ER-12). A browser that quits
/// takes the time the host gives it (5.6 s on a loaded macOS runner, trial 9952); only one still running after this long is hung.
const QUIT_HANG_LIMIT: Duration = Duration::from_secs(120);

/// Real browsers are heavy: started side by side on a small CI runner they starve each other (a DevTools call then
/// times out and the render is reported as a slow page), so the tests in this file take turns.
fn serial() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// The first run of a browser bundle on macOS is held by the OS for 4.2 to 42.06 s on an idle host (docs/performance.md, 2026-11-11),
/// far more on a busy one, with no CPU and no child to judge it by (`launch::warm_up`). The first test of a test process pays it
/// here, outside any start guard, by waiting for the browser's own `--version` to end; only the first pays the OS hold, every
/// later start is about half a second. Its time comes out of the test's slow-timeout (nextest's 240 s, the waiver in
/// apps/spotter/.config/nextest.toml), which is its only bound.
fn warm(b: &Browser) {
    static WARM: std::sync::OnceLock<Result<Duration, String>> = std::sync::OnceLock::new();
    // A failed first run fails every test of the process, not only the first one to call it. `warm_up` runs on macOS only.
    if let Err(e) = WARM.get_or_init(|| spotter_render::launch::warm_up(b).map_err(|e| e.to_string())) {
        panic!("{e}");
    }
}

/// Why a test without a test browser could not measure, and what to do (`paddock_testkit::not_measured!`: a bare early return counted as a pass).
const NO_BROWSER: &str = "no test browser was found (installed browsers are never used in tests)";
const NO_BROWSER_NEXT: &str = "run `node conformance/ci/install-test-browser.mjs --catalogue apps/spotter/crates/spotter-render/src/chromium-manifest.toml --dir ~/.cache/spotter-test-browser` at the repository's root (pinned Chrome for Testing), or set SPOTTER_TEST_BROWSER to its executable";

/// The test browser, or `None`: the test then records itself as not measured.
fn browser() -> Option<Browser> {
    // Only the dedicated test browser, never an installed Chrome/Edge (see `find_for_tests`).
    let b = find_for_tests();
    if let Some(b) = &b {
        warm(b);
    }
    if b.is_none() {
        // CI sets this: a skipped real-browser test there means the install step failed, which must not pass silently.
        assert!(
            std::env::var("SPOTTER_REQUIRE_TEST_BROWSER").map_or(true, |v| v != "1"),
            "SPOTTER_REQUIRE_TEST_BROWSER=1 but no test browser was found (SPOTTER_TEST_BROWSER_DIR={:?})",
            std::env::var("SPOTTER_TEST_BROWSER_DIR").ok()
        );
    }
    b
}

async fn site() -> u16 {
    serve(|p| match p {
        "/hang" => Reply::Hang,
        "/captcha" => Reply::Html("<title>Just a moment...</title><body>Checking your browser before accessing the site.</body>".into()),
        "/login" => Reply::Html(
            "<title>Sign in</title><body><h1>Sign in</h1><form>Email <input> Password <input type=password></form></body>".into(),
        ),
        "/redirect" => Reply::Html("<script>location.replace('/final')</script>".into()),
        "/final" => Reply::Html("<title>Final</title><p id=done>arrived</p>".into()),
        _ => Reply::Html(PAGE.into()),
    })
    .await
}

/// A headless renderer for the test browser, and the net log its browser writes (a failed assertion shows its tail).
fn renderer(b: Browser, base: &Path) -> (ChromiumRenderer, NetLog) {
    let log = NetLog::new();
    let mut flags = test_browser_flags();
    flags.extend(log.flags());
    let r = ChromiumRenderer::new(base, base)
        .with_browser(b)
        .with_mode(Mode::Headless)
        .with_start_limit(START_GUARD)
        .with_extra_args(flags);
    (r, log)
}

/// No browser process mentions the folder any more (allowing a moment for the OS to reap).
fn assert_no_leftovers(marker: &str) {
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end {
        if processes_mentioning(marker).unwrap().is_empty() {
            return;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    panic!("browser processes are left over for {marker}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn renders_a_scripted_page_and_leaves_nothing_behind() {
    let _turn = serial();
    let Some(b) = browser() else {
        paddock_testkit::not_measured!(NO_BROWSER, NO_BROWSER_NEXT)
    };
    let port = site().await;
    let base = tempfile::tempdir().unwrap();
    let marker = base.path().to_string_lossy().to_string();
    let (r, log) = renderer(b, base.path());
    let page = r
        .render(&format!("http://127.0.0.1:{port}/"), Some("li.rel"), Duration::from_secs(40))
        .await
        .unwrap_or_else(|e| panic!("{e:?}\n{}", log.tail()));
    assert!(page.html.contains("version 1.2.3"), "script output missing: {}", page.html);
    assert!(page.html.contains("item 3"));
    assert_eq!(page.final_url, format!("http://127.0.0.1:{port}/"));
    assert_eq!(std::fs::read_dir(base.path()).unwrap().count(), 0, "throwaway profile not deleted");
    assert_no_leftovers(&marker);
    // The test browser stays off the network (discover::TEST_ISOLATION_FLAGS): it connected to the test server only.
    let addresses = log.connected_addresses();
    assert!(!addresses.is_empty(), "the net log saw no connection at all\n{}", log.tail());
    assert!(addresses.iter().all(|a| a.starts_with("127.0.0.1:")), "{addresses:?}");
}

/// A page that sends its reader on is read where it ends.
async fn follows_a_redirect(mode: Mode) {
    let _turn = serial();
    let Some(b) = browser() else {
        paddock_testkit::not_measured!(NO_BROWSER, NO_BROWSER_NEXT)
    };
    let port = site().await;
    let base = tempfile::tempdir().unwrap();
    let marker = base.path().to_string_lossy().to_string();
    let r = ChromiumRenderer::new(base.path(), base.path())
        .with_browser(b)
        .with_mode(mode)
        .with_start_limit(START_GUARD)
        .with_extra_args(test_browser_flags());
    let page = r
        .render(&format!("http://127.0.0.1:{port}/redirect"), Some("#done"), Duration::from_secs(40))
        .await
        .unwrap();
    assert_eq!(page.final_url, format!("http://127.0.0.1:{port}/final"));
    assert!(page.html.contains("arrived"));
    assert_no_leftovers(&marker);
}

/// Not on macOS: the runner there is a computer that somebody works on, and a real window is seen on it although it opens at -32000,-32000 (ER-14).
#[cfg(not(target_os = "macos"))]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn off_screen_headful_mode_and_redirects() {
    follows_a_redirect(Mode::OffScreen).await;
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_redirect_without_a_window() {
    follows_a_redirect(Mode::Headless).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn challenges_become_needs_you() {
    let _turn = serial();
    let Some(b) = browser() else {
        paddock_testkit::not_measured!(NO_BROWSER, NO_BROWSER_NEXT)
    };
    let port = site().await;
    let base = tempfile::tempdir().unwrap();
    let (r, log) = renderer(b, base.path());
    for path in ["captcha", "login"] {
        let e = r
            .render(&format!("http://127.0.0.1:{port}/{path}"), Some("#never"), Duration::from_secs(40))
            .await
            .unwrap_err();
        assert!(matches!(e, RenderError::NeedsYou(_)), "{path}: {e:?}\n{}", log.tail());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missing_element_times_out_as_failed() {
    let _turn = serial();
    let Some(b) = browser() else {
        paddock_testkit::not_measured!(NO_BROWSER, NO_BROWSER_NEXT)
    };
    let port = site().await;
    let base = tempfile::tempdir().unwrap();
    let marker = base.path().to_string_lossy().to_string();
    let (r, log) = renderer(b, base.path());
    let e = r
        .render(&format!("http://127.0.0.1:{port}/"), Some("#absent"), Duration::from_secs(15))
        .await
        .unwrap_err();
    // The render ran out of the time it was given, and says so. Which of its three messages (the load, the whole budget, the element)
    // depends on what the host gave it first: a Windows runner's Chromium once sat 15 s in its disk-cache backend before the page was even
    // requested (run 10318, FLAKY on Windows), so the test judges the kind of failure through the renderer's own classifier, never by one
    // of its words (ER-42). The messages themselves are tested apart, in adapter.rs, on every host.
    assert!(spotter_render::adapter::ran_out_of_time(&e), "{e:?}\n{}", log.tail());
    assert_no_leftovers(&marker);
}

/// The page's own budget ends a hang. The browser is started first (a starved start is not what is tested), then the clock
/// runs only over the load: it must end at the 6 s budget (not before, not at the watchdog), and the renderer reports it as a
/// failed render.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_server_that_never_answers_is_stopped_at_the_timeout() {
    let _turn = serial();
    let Some(b) = browser() else {
        paddock_testkit::not_measured!(NO_BROWSER, NO_BROWSER_NEXT)
    };
    let port = site().await;
    let base = tempfile::tempdir().unwrap();
    let marker = base.path().to_string_lossy().to_string();
    let dir = base.path().to_path_buf();
    let (elapsed, error, profile) = tokio::task::spawn_blocking(move || {
        let mut opts = LaunchOptions::new(&dir);
        opts.extra_args = test_browser_flags();
        opts.mode = Mode::Headless;
        opts.start_limit = START_GUARD;
        let c = Chromium::launch(&b, &opts).unwrap();
        let page = c.new_page().unwrap();
        let t = Instant::now();
        let e = page
            .navigate(&format!("http://127.0.0.1:{port}/hang"), Duration::from_secs(6))
            .unwrap_err();
        let elapsed = t.elapsed();
        let profile = c.profile_dir().to_path_buf();
        drop(c);
        (elapsed, e, profile)
    })
    .await
    .unwrap();
    assert!(matches!(error, spotter_render::Error::Timeout(_)), "{error:?}");
    assert!(elapsed >= Duration::from_millis(5500), "ended before the 6 s budget: {elapsed:?}");
    // conformance: hang-guard — the budget is 6 s; this bound (at least 10 s) only keeps a broken run from waiting for the watchdog
    assert!(elapsed < Duration::from_secs(20), "the load took {elapsed:?}: {error:?}");
    assert!(!profile.exists(), "profile not removed");
    assert_no_leftovers(&marker);
    // The same hang through the renderer is a failed render.
    let (r, log) = renderer(browser().unwrap(), base.path());
    let e = r
        .render(&format!("http://127.0.0.1:{port}/hang"), None, Duration::from_secs(6))
        .await
        .unwrap_err();
    assert!(matches!(e, RenderError::Failed(_)), "{e:?}\n{}", log.tail());
    assert_no_leftovers(&marker);
}

/// A load that something else replaces before it commits (Chrome answers `Page.navigate` with `net::ERR_ABORTED`) says
/// which navigation took over, instead of a bare error code. The replacement is made on purpose here: the first request
/// is held at the server until the second navigation starts, so the order is fixed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_load_replaced_by_another_navigation_names_it() {
    let _turn = serial();
    let Some(b) = browser() else {
        paddock_testkit::not_measured!(NO_BROWSER, NO_BROWSER_NEXT)
    };
    let (arrived, first_request) = std::sync::mpsc::channel();
    let port = serve(move |p| match p {
        "/held" => {
            let _ = arrived.send(());
            Reply::Hang
        }
        _ => Reply::Html("<title>Other</title><p>other</p>".into()),
    })
    .await;
    let base = tempfile::tempdir().unwrap();
    let marker = base.path().to_string_lossy().to_string();
    let dir = base.path().to_path_buf();
    let e = tokio::task::spawn_blocking(move || {
        let mut opts = LaunchOptions::new(&dir);
        opts.extra_args = test_browser_flags();
        opts.mode = Mode::Headless;
        opts.start_limit = START_GUARD;
        let c = Chromium::launch(&b, &opts).unwrap();
        let page = c.new_page().unwrap();
        std::thread::scope(|s| {
            let first = s.spawn(|| page.navigate(&format!("http://127.0.0.1:{port}/held"), Duration::from_secs(40)));
            first_request
                .recv_timeout(Duration::from_secs(40))
                .expect("the first load reached the server");
            page.navigate(&format!("http://127.0.0.1:{port}/other"), Duration::from_secs(40))
                .unwrap();
            first.join().unwrap().unwrap_err()
        })
    })
    .await
    .unwrap();
    let m = e.to_string();
    assert!(
        m.contains("replaced") && m.contains(&format!("http://127.0.0.1:{port}/other")),
        "{m}"
    );
    assert_no_leftovers(&marker);
}

/// A load Chrome cancels for a reason the driver does not name (here a `204 No Content`, which Chrome also reports as
/// `net::ERR_ABORTED`) carries what the browser reported about the tab, so a cause nobody has seen yet (Windows CI run
/// 6563) can be read off the error instead of guessed at.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unexplained_abort_says_what_the_browser_reported() {
    let _turn = serial();
    let Some(b) = browser() else {
        paddock_testkit::not_measured!(NO_BROWSER, NO_BROWSER_NEXT)
    };
    let port = serve(|_| Reply::Status(204)).await;
    let base = tempfile::tempdir().unwrap();
    let marker = base.path().to_string_lossy().to_string();
    let (r, log) = renderer(b, base.path());
    let e = r
        .render(&format!("http://127.0.0.1:{port}/empty"), None, Duration::from_secs(40))
        .await
        .unwrap_err();
    let m = e.to_string();
    assert!(
        m.contains("net::ERR_ABORTED") && m.contains("what the browser reported"),
        "{m}\n{}",
        log.tail()
    );
    // The document request and its answer are in it, after the mark where the navigation was sent.
    let after = m.split("[Page.navigate sent]").nth(1).unwrap_or_default();
    assert!(
        after.contains(&format!("requestWillBeSent url=http://127.0.0.1:{port}/empty")) && after.contains("status=204"),
        "{m}\n{}",
        log.tail()
    );
    assert_no_leftovers(&marker);
}

/// An address that answers with a file is reported as a download, not as a page that "did not load: net::ERR_ABORTED".
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_download_address_is_reported_as_a_download() {
    let _turn = serial();
    let Some(b) = browser() else {
        paddock_testkit::not_measured!(NO_BROWSER, NO_BROWSER_NEXT)
    };
    let port = serve(|_| Reply::Bytes(b"PK\x05\x06".to_vec())).await;
    let base = tempfile::tempdir().unwrap();
    let marker = base.path().to_string_lossy().to_string();
    let (r, log) = renderer(b, base.path());
    let e = r
        .render(&format!("http://127.0.0.1:{port}/release.zip"), None, Duration::from_secs(40))
        .await
        .unwrap_err();
    assert!(
        matches!(&e, RenderError::Failed(m) if m.contains("download")),
        "{e:?}\n{}",
        log.tail()
    );
    assert_no_leftovers(&marker);
}

#[test]
fn the_watchdog_kills_the_whole_tree_at_the_wall_clock_limit() {
    let _turn = serial();
    let Some(b) = browser() else {
        paddock_testkit::not_measured!(NO_BROWSER, NO_BROWSER_NEXT)
    };
    let base = tempfile::tempdir().unwrap();
    let mut opts = LaunchOptions::new(base.path());
    opts.extra_args = test_browser_flags();
    opts.mode = Mode::Headless;
    opts.start_limit = START_GUARD;
    // The launch's own cap runs from the spawn and stays out of the way; the cap under test is armed once the browser is up,
    // so a slow start on a loaded host is not what is measured.
    opts.max_lifetime = Duration::from_secs(600);
    let mut c = Chromium::launch(&b, &opts).unwrap();
    let dir = c.profile_dir().to_path_buf();
    assert!(c.is_running());
    let marker = dir.to_string_lossy().to_string();
    assert!(!processes_mentioning(&marker).unwrap().is_empty());
    c.limit_lifetime(Duration::from_secs(2));
    let end = Instant::now() + Duration::from_secs(60);
    while c.is_running() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!c.is_running(), "still running after the limit");
    assert_eq!(c.ended_by(), EndedBy::TimeLimit);
    assert_no_leftovers(&marker);
    drop(c);
    assert!(!dir.exists(), "profile not removed");
}

#[test]
fn the_memory_cap_kills_the_tree() {
    let _turn = serial();
    let Some(b) = browser() else {
        paddock_testkit::not_measured!(NO_BROWSER, NO_BROWSER_NEXT)
    };
    let base = tempfile::tempdir().unwrap();
    let mut opts = LaunchOptions::new(base.path());
    opts.extra_args = test_browser_flags();
    opts.mode = Mode::Headless;
    opts.start_limit = START_GUARD;
    opts.memory_cap = Some(1);
    let marker = base.path().to_string_lossy().to_string();
    // The cap also applies while the browser starts: it may be stopped before the connection is up, or after.
    if let Ok(mut c) = Chromium::launch(&b, &opts) {
        let end = Instant::now() + Duration::from_secs(20);
        while c.is_running() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(100));
        }
        assert!(!c.is_running());
        assert_eq!(c.ended_by(), EndedBy::MemoryCap);
    }
    assert_no_leftovers(&marker);
}

#[test]
fn dropping_a_running_browser_kills_it_and_removes_the_profile() {
    let _turn = serial();
    let Some(b) = browser() else {
        paddock_testkit::not_measured!(NO_BROWSER, NO_BROWSER_NEXT)
    };
    let base = tempfile::tempdir().unwrap();
    let mut opts = LaunchOptions::new(base.path());
    opts.extra_args = test_browser_flags();
    opts.mode = Mode::Headless;
    opts.start_limit = START_GUARD;
    let c = Chromium::launch(&b, &opts).unwrap();
    let dir = c.profile_dir().to_path_buf();
    let marker = dir.to_string_lossy().to_string();
    drop(c);
    assert!(!dir.exists());
    assert_no_leftovers(&marker);
}

#[test]
fn closing_quits_the_browser_by_itself_before_any_kill() {
    let _turn = serial();
    let Some(b) = browser() else {
        paddock_testkit::not_measured!(NO_BROWSER, NO_BROWSER_NEXT)
    };
    let base = tempfile::tempdir().unwrap();
    let mut opts = LaunchOptions::new(base.path());
    opts.extra_args = test_browser_flags();
    opts.mode = Mode::Headless;
    opts.start_limit = START_GUARD;
    let mut c = Chromium::launch(&b, &opts).unwrap();
    let marker = c.profile_dir().to_string_lossy().to_string();
    // What the product promises is that `Browser.close` makes the browser exit on its own, so the end path (the polite request, then
    // the kill) is never taken: `Terminated::Gone` is the process handle's own answer that nothing was left to end. How long the exit
    // took is not asserted (ER-12: trial 9952 failed twice at 5.6 s on a loaded runner); the grace is only a hang detector here.
    let ended = c.close_within(QUIT_HANG_LIMIT);
    assert_eq!(
        ended,
        Terminated::Gone,
        "the browser did not quit by itself and was ended by the end path"
    );
    assert!(!c.is_running());
    assert_eq!(c.ended_by(), EndedBy::Nothing);
    assert_no_leftovers(&marker);
}
