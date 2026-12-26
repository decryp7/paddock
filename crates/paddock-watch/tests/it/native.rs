//! The one real-OS smoke test of the adapter (ADR 0127, D2): while the watch is alive, a file the test keeps
//! rewriting in a real folder reaches the debounced action, and a recursive watch also sees a sub-folder. The logic (debounce,
//! rescan, resync, settle) is tested on `FakeSource` in the other modules; this module checks only what the product promises.
//!
//! The product promise is "a change is seen by the next event, rescan or resync", not "each change within a time". FSEvents
//! (macOS) is advisory, coalesced and lossy, and a saturated fseventsd (100% CPU, 11 to 13 GB resident, days up) delays or drops
//! events for 30 s and more (runs 8389, 8466, 9011, 9539 and a member gate). So the test never waits for one event: [`nudge_until`]
//! rewrites the path under test every [`REWRITE_EVERY`] until the action has seen it, so an event the stream lost is followed by a
//! new one. It fails only when the live stream reports nothing at all for [`paddock_testkit::HANG_GUARD`], with the host's watch daemon state in the
//! message. The action reports whether the path existed when it ran, so a late event from before the write cannot stand in for it.
//!
//! The tests are in the cost class `os_watch_` (a name prefix, as `build_`): one thread at a time in the `os-watch` nextest group
//! (`crates/.config/nextest.toml`), and in a push or member run only when the plan reaches this package.
#![cfg(feature = "notify")]

use paddock_jobs::time::SystemClock;
use paddock_testkit::wait::{retry_within, retry_within_on};
use paddock_watch::{ChangeSource, Debouncer, FakeSource, NotifySource, spawn};
use std::path::Path;
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

/// How often the path under test is rewritten until the watch reports it: every write is a new change, so one the stream
/// missed (or coalesced away) is followed by one made after it (a healthy fseventsd reports a change in about 10 ms).
const REWRITE_EVERY: Duration = Duration::from_millis(250);

/// Rewrites `path` every `every` until `seen` says the action reported it, for at most `guard`. `Ok(writes)` when it did; `Err`
/// with a message that names `what`, the writes made and the host's watch daemon state when nothing was reported in time.
fn nudge_until(
    what: &str,
    guard: Duration,
    every: Duration,
    path: &Path,
    seen: impl FnMut() -> bool,
) -> Result<u32, String> {
    nudge_with(what, guard, path, seen, |step| {
        retry_within(guard, every, step)
    })
}

/// [`nudge_until`] with the retry given, so its positive control drives the guard on a clock of its own.
fn nudge_with(
    what: &str,
    guard: Duration,
    path: &Path,
    mut seen: impl FnMut() -> bool,
    retry: impl FnOnce(&mut dyn FnMut() -> bool) -> bool,
) -> Result<u32, String> {
    let mut writes = 0u32;
    let done = retry(&mut || {
        if seen() {
            return true;
        }
        writes += 1;
        std::fs::write(path, writes.to_string())
            .unwrap_or_else(|e| panic!("could not write {}: {e}", path.display()));
        false
    });
    if done {
        Ok(writes)
    } else {
        Err(format!(
            "the watch reported none of {writes} writes of {} within {guard:?}: {what} ({})",
            path.display(),
            host_state()
        ))
    }
}

/// What the host's watch daemon is doing, for a failure message (ER-27): fseventsd's CPU, memory and uptime on macOS, the load
/// and inotify limits on Linux. A read-only look at the system; it never changes it (ER-14).
fn host_state() -> String {
    #[cfg(target_os = "macos")]
    {
        match paddock_env::command::command("ps")
            .args(["-axo", "pid=,pcpu=,rss=,etime=,comm="])
            .output()
        {
            Ok(o) if o.status.success() => fseventsd_state(&String::from_utf8_lossy(&o.stdout)),
            Ok(o) => format!("`ps` failed with {}", o.status),
            Err(e) => format!("could not run `ps`: {e}"),
        }
    }
    #[cfg(target_os = "linux")]
    {
        let read = |p: &str| {
            std::fs::read_to_string(p)
                .map_or_else(|e| format!("unreadable ({e})"), |s| s.trim().to_string())
        };
        format!(
            "load average {}; inotify max_user_watches {}",
            read("/proc/loadavg"),
            read("/proc/sys/fs/inotify/max_user_watches")
        )
    }
    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    {
        format!("no watch daemon state to read on {}", std::env::consts::OS)
    }
}

/// fseventsd's row of `ps -axo pid=,pcpu=,rss=,etime=,comm=` as one sentence; says so when the daemon is not in the listing (a
/// check that cannot see its subject says "not measured", ER-33).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn fseventsd_state(ps: &str) -> String {
    for row in ps.lines() {
        let mut f = row.split_whitespace();
        let (Some(_pid), Some(cpu), Some(rss), Some(up), Some(comm)) =
            (f.next(), f.next(), f.next(), f.next(), f.next())
        else {
            continue;
        };
        if comm.rsplit('/').next() == Some("fseventsd") {
            let gb = rss.parse::<f64>().map_or_else(
                |_| format!("{rss} KB"),
                |kb| format!("{:.1} GB", kb / 1024.0 / 1024.0),
            );
            return format!("fseventsd: {cpu}% CPU, {gb} resident, up {up}");
        }
    }
    "fseventsd: not in the process list (not measured)".to_string()
}

/// A debouncer that runs the action at once.
fn at_once() -> Arc<Debouncer> {
    Arc::new(Debouncer::new(
        Arc::new(SystemClock),
        Duration::ZERO,
        Duration::ZERO,
    ))
}

/// The path under test is reported when the action ran while it existed.
fn reported(rx: &Receiver<bool>) -> bool {
    rx.try_iter().any(|existed| existed)
}

#[test]
fn os_watch_a_change_in_a_real_folder_reaches_the_action() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().join("w");
    let file = dir.join("a.txt");
    let (tx, rx) = mpsc::channel();
    let seen = file.clone();
    let h = spawn(at_once(), &NotifySource, &dir, false, move || {
        let _ = tx.send(seen.try_exists().unwrap());
    })
    .unwrap();
    let r = nudge_until(
        "a change in the watched folder",
        paddock_testkit::HANG_GUARD,
        REWRITE_EVERY,
        &file,
        || reported(&rx),
    );
    h.stop();
    r.unwrap_or_else(|m| panic!("{m}"));
}

#[test]
fn os_watch_a_recursive_watch_sees_a_change_in_a_sub_folder() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().join("w");
    let sub_file = dir.join("sub/a.txt");
    // The sub-folder exists before the watch starts and only its file is rewritten, so no event of the root folder can stand in for
    // the sub-folder's: the action sees the file only after a change inside `sub`.
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let (tx, rx) = mpsc::channel();
    let seen = sub_file.clone();
    let h = spawn(at_once(), &NotifySource, &dir, true, move || {
        let _ = tx.send(seen.try_exists().unwrap());
    })
    .unwrap();
    let r = nudge_until(
        "a change in a sub-folder of a recursive watch",
        paddock_testkit::HANG_GUARD,
        REWRITE_EVERY,
        &sub_file,
        || reported(&rx),
    );
    h.stop();
    r.unwrap_or_else(|m| panic!("{m}"));
}

#[test]
fn watching_a_folder_that_does_not_exist_is_refused() {
    let t = tempfile::tempdir().unwrap();
    let missing = t.path().join("gone");
    // `spawn` creates the folder, so use the source directly on a path that does not exist.
    let (tx, _rx) = mpsc::channel();
    assert!(NotifySource.watch(&missing, false, tx).is_err());
}

/// The positive control of [`nudge_until`] (ER-33): a source that never reports must fail the wait at its guard, keep writing
/// meanwhile and name what it waited for and the host's state; once it reports, the same wait passes.
#[test]
fn the_nudge_fails_at_its_guard_when_the_source_never_reports_and_passes_when_it_does() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path().join("w");
    let file = dir.join("a.txt");
    let source = FakeSource::new();
    let (tx, rx) = mpsc::channel();
    let seen = file.clone();
    let h = spawn(at_once(), &source, &dir, false, move || {
        let _ = tx.send(seen.try_exists().unwrap());
    })
    .unwrap();
    let every = Duration::from_millis(5);
    let guard = Duration::from_millis(120);
    // Time moves only when the retry sleeps: a slow write cannot use the guard up (run 11614, job 85166: one write took it all).
    let clock = std::cell::Cell::new(Duration::ZERO);
    let silent = nudge_with(
        "a change nobody reports",
        guard,
        &file,
        || reported(&rx),
        |step| {
            retry_within_on(guard, every, step, &mut || clock.get(), &mut |d| {
                clock.set(clock.get() + d);
            })
        },
    )
    .unwrap_err();
    assert!(
        silent.contains("a change nobody reports") && silent.contains("within 120ms"),
        "{silent}"
    );
    let label = if cfg!(target_os = "macos") {
        "fseventsd:"
    } else if cfg!(target_os = "linux") {
        "load average"
    } else {
        "no watch daemon state"
    };
    assert!(
        silent.contains(label),
        "the host's state is in the message: {silent}"
    );
    assert!(
        silent.contains("none of 25 writes"),
        "it wrote at once and every 5 ms up to its guard: {silent}"
    );
    assert_eq!(clock.get(), guard, "it gave up at its guard");
    assert!(source.change());
    assert!(
        nudge_until(
            "a reported change",
            paddock_testkit::HANG_GUARD,
            every,
            &file,
            || reported(&rx)
        )
        .is_ok()
    );
    h.stop();
}

/// The positive control of the host-state reader: fed a listing with fseventsd it reports its numbers, fed one without it says
/// "not measured" and never a pass-shaped line.
#[test]
fn the_daemon_state_reads_fseventsd_from_a_process_listing() {
    let ps = "    1   0.0  10240     03:10:11 /sbin/launchd\n  133 101.5 11640832 3-00:37:12 /System/Library/CoreServices/fseventsd\n";
    assert_eq!(
        fseventsd_state(ps),
        "fseventsd: 101.5% CPU, 11.1 GB resident, up 3-00:37:12"
    );
    assert!(
        fseventsd_state("    1   0.0  10240     03:10:11 /sbin/launchd\n").contains("not measured")
    );
    assert!(fseventsd_state("").contains("not measured"));
}
