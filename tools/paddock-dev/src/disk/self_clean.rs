//! The daily `disk clean`, started by the machine's own work: no CI job and no path in a setting (ER-62).
//!
//! The first heavy `./dev` step of a process ([`on_heavy_step`], called from the one resolver every heavy step goes through,
//! [`crate::run_step::run`]) reads two times from the disk tool's own index (table `meta`) and, when the last clean
//! finished a day ago or more, starts `./dev disk clean --apply --scheduled` DETACHED, at nice 10 (bulk work, rule 52), and goes on: it
//! never waits for the clean and never fails the command. How full the disk is does not matter. A clean that started within the last 6
//! hours is not started again whatever its outcome. One lock ([`crate::wait_lock`]) keeps one clean per machine. Every place comes from
//! the worktree configuration ([`crate::places::dev_targets`]), never a named path (ER-62). It never runs in CI or under a test run.
//!
//! It takes folders of every worktree of the machine, so only landed code starts it ([`landed`], ER-51): the tool of a branch says that
//! a clean is due and leaves it to main's.

use super::config::{CommonArgs, Settings};
use super::index::Index;
use std::path::{Path, PathBuf};

/// A clean is due when the last finished one is this old: a day.
pub const DUE_AFTER_SECS: u64 = 86_400;
/// A clean that started this recently is not started again, whatever its outcome: six hours.
pub const RETRY_AFTER_SECS: u64 = 6 * 3_600;
/// The `meta` key of the time the last clean finished (written by every `disk clean --apply`).
pub const KEY_DONE: &str = "last_clean_done";
/// The `meta` key of the time the last scheduled clean started.
pub const KEY_STARTED: &str = "scheduled_clean_started";
/// The name [`KEY_STARTED`] had until December 2026. A checkout from then still starts its own clean, which removes worktrees, but not
/// within six hours of this time, and a time ahead of the clock is within them.
const KEY_OLD_CHECKOUTS: &str = "last_clean_started";
/// How far ahead of the clock a heavy step puts that time, so that no old checkout cleans for as long after the last heavy step.
const OLD_HOLD_SECS: u64 = 30 * 86_400;
/// The `meta` key of the time a heavy step last named a lock that cannot be read ([`Outcome::LockNotKnown`]).
const KEY_LOCK_SAID: &str = "clean_lock_not_known_said";

/// A stamp this far ahead of now is no fault of the clock worth a clean.
pub const AHEAD_SECS: u64 = 3_600;

/// Why a clean is due: none finished yet (`None`), or the last one finished this many whole hours ago.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Why(pub Option<u64>);

/// What the stamps say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Nothing to do.
    NotDue,
    /// A clean started within [`RETRY_AFTER_SECS`].
    RecentAttempt,
    /// Start one.
    Due(Why),
}

/// The two stamps of the index.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Stamps {
    /// When the last clean finished.
    pub done: Option<u64>,
    /// When the last scheduled clean started.
    pub started: Option<u64>,
}

/// The verdict. A stamp more than an hour ahead counts as none: the clock was wrong when it was written, and nothing would start until
/// that day.
pub fn decide(now: u64, stamps: &Stamps) -> Verdict {
    let of = |t: Option<u64>| t.filter(|t| *t <= now + AHEAD_SECS);
    let stamps = Stamps {
        done: of(stamps.done),
        started: of(stamps.started),
    };
    if stamps.started.is_some_and(|t| now.saturating_sub(t) < RETRY_AFTER_SECS) {
        return Verdict::RecentAttempt;
    }
    match stamps.done.map(|t| now.saturating_sub(t)) {
        None => Verdict::Due(Why(None)),
        Some(ago) if ago >= DUE_AFTER_SECS => Verdict::Due(Why(Some(ago / 3_600))),
        Some(_) => Verdict::NotDue,
    }
}

impl std::fmt::Display for Why {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Why(None) => f.write_str("no clean has finished yet"),
            Why(Some(h)) => write!(f, "the last clean finished {h} hours ago"),
        }
    }
}

/// Whether this process is a CI job: the runners set `CI`, and Gitea's and GitHub's act runners set their own variable, to `true`.
pub fn in_ci(env: &dyn Fn(&str) -> Option<String>) -> bool {
    let on = |k: &str| env(k).is_some_and(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "" | "0" | "false"));
    ["CI", "GITHUB_ACTIONS", "GITEA_ACTIONS"].iter().any(|k| on(k))
}

/// Why this process must not start a clean, `None` when it may.
pub fn skip_reason(env: &dyn Fn(&str) -> Option<String>, test_run: bool) -> Option<&'static str> {
    if cfg!(not(unix)) {
        return Some("this platform cannot read which folders are in use, so the clean does not run here");
    }
    if in_ci(env) {
        return Some("this is a CI job: the runner's disk is not the developer's");
    }
    if test_run {
        return Some("this is a test run: tests use injected roots and never start the real clean");
    }
    None
}

/// Whether the running tool is main's, so that it may start something that takes other people's folders. `Err` is the sentence for the
/// person: why not, and who does it.
pub fn landed(root: &Path) -> Result<(), String> {
    let shown = crate::base_ref::origin_is_a_server(root).and_then(|()| crate::hook::install::is_from(root, "origin/main"));
    shown.map_err(|why| {
        format!(
            "only main's tool starts it, and this is not shown to be main's: {} It starts with the next heavy step of a checkout that has \
             main's tool, for example `./dev land`",
            why.trim()
        )
    })
}

/// Keeps a checkout from before the daily clean from starting its own ([`KEY_OLD_CHECKOUTS`]). Written at most once a day, and only by
/// main's tool (`landed`): a branch changes nothing that others use.
fn hold_old_checkouts(index: &Path, now: u64, landed: &dyn Fn() -> Result<(), String>) {
    let held = match stamp(index, KEY_OLD_CHECKOUTS) {
        Ok(held) => held,
        // conformance: dropped-error — `trigger` reads the same index next and says why it can't
        Err(_) => return,
    };
    if held.is_some_and(|t| t >= now + OLD_HOLD_SECS - 86_400) || landed().is_err() {
        return;
    }
    if let Err(why) = Index::open(index).and_then(|i| i.set_meta(KEY_OLD_CHECKOUTS, now + OLD_HOLD_SECS)) {
        eprintln!("::warning::disk clean (scheduled): an older checkout may still start its own clean: {why}.");
    }
}

/// What [`trigger`] reaches through: the clock, the stamps, whose tool this is, the lock and the start (each a seam a test replaces).
pub struct Deps<'a> {
    /// Seconds since the epoch.
    pub now: u64,
    /// The stamps of the index (`Err`: it exists and cannot be read).
    pub stamps: &'a dyn Fn() -> Result<Stamps, String>,
    /// Whether the running tool is main's: `Err` says why not, or why that is not known.
    pub landed: &'a dyn Fn() -> Result<(), String>,
    /// Whether no clean holds the lock now (`Err`: that is not known, and why).
    pub lock_free: &'a dyn Fn() -> Result<bool, String>,
    /// Starts the detached clean and gives its pid.
    pub spawn: &'a dyn Fn(&Why) -> Result<u32, String>,
}

/// What [`trigger`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Not here: CI, a test run, or a platform without the clean.
    Skipped(&'static str),
    /// The last one finished less than a day ago.
    NotDue,
    /// A clean started within the last six hours.
    RecentAttempt,
    /// Another clean holds the lock.
    Busy,
    /// One is due, and the running tool is not main's: why, and who starts it.
    NotLanded(String, Why),
    /// A clean was started (pid).
    Started(u32, Why),
    /// Whether another clean holds the lock is not known, and why: said once a day.
    LockNotKnown(String),
    /// The state could not be read or the clean not started: warned once, the command goes on.
    Failed(String),
}

/// The decision and the start, with every outside thing passed in. Never waits for the clean.
pub fn trigger(env: &dyn Fn(&str) -> Option<String>, test_run: bool, d: &Deps<'_>) -> Outcome {
    if let Some(why) = skip_reason(env, test_run) {
        return Outcome::Skipped(why);
    }
    let stamps = match (d.stamps)() {
        Ok(s) => s,
        Err(e) => {
            return Outcome::Failed(format!(
                "the usage index cannot be read ({e}), so whether a clean is due is not known"
            ));
        }
    };
    let why = match decide(d.now, &stamps) {
        Verdict::NotDue => return Outcome::NotDue,
        Verdict::RecentAttempt => return Outcome::RecentAttempt,
        Verdict::Due(why) => why,
    };
    if let Err(not) = (d.landed)() {
        return Outcome::NotLanded(not, why);
    }
    match (d.lock_free)() {
        Ok(true) => {}
        Ok(false) => return Outcome::Busy,
        // Said by the step itself: no clean starts, so no log would ever tell why.
        Err(why) => return Outcome::LockNotKnown(why),
    }
    match (d.spawn)(&why) {
        Ok(pid) => Outcome::Started(pid, why),
        Err(e) => Outcome::Failed(format!("the clean could not be started ({e})")),
    }
}

/// The folder of the clean's lock: beside the index, in the folder the disk tool owns.
pub fn lock_dir_of(index: &Path) -> PathBuf {
    index.parent().unwrap_or_else(|| Path::new(".")).join("disk-clean-lock")
}

/// The one lock of the clean (ER-51: one clean per machine), taken by the clean itself with its own pid and start time.
pub fn take_lock(dir: &Path) -> Result<crate::wait_lock::WaitLock, crate::wait_lock::LockError> {
    let me = paddock_proc::ProcessId::of(std::process::id())
        .ok_or_else(|| crate::wait_lock::LockError::Io("this process's start time cannot be read".into()))?;
    let presence = |id: paddock_proc::ProcessId| id.presence();
    crate::wait_lock::acquire(
        &crate::wait_lock::Locks {
            dir: dir.to_path_buf(),
            me,
            presence: &presence,
        },
        "disk-clean",
    )
}

/// Starts `cmd` detached (its own process group, outliving this process) and returns at once.
pub fn start_detached(cmd: &mut std::process::Command) -> Result<std::process::Child, String> {
    // The clean and the prune ask no server and sign in nowhere.
    let started = crate::child_env::spawn_own_run(cmd, &[]).map_err(|e| e.to_string());
    std::thread::sleep(std::time::Duration::from_secs(3));
    started
}

/// Tries the lock the clean holds for its whole run; free means this call could take it (and it is given back at once).
/// `Err`: that is not known (its file cannot be read, or none can be made), so nothing is started, and somebody has to hear why.
pub fn lock_is_free(dir: &Path) -> Result<bool, String> {
    use crate::wait_lock::LockError;
    match take_lock(dir) {
        Ok(_) => Ok(true),
        Err(LockError::Held { .. }) => Ok(false),
        Err(LockError::NotKnown(why)) => Err(crate::wait_lock::held_unread(&why)),
        Err(LockError::Io(e)) => Err(format!("the lock cannot be taken: {e}")),
    }
}

/// The index, only to read; none when there is none yet (a machine that never cleaned), `Err` when it exists and cannot be read.
fn there_to_read(index: &Path) -> Result<Option<Index>, String> {
    if index
        .try_exists()
        .map_err(|e| format!("whether {} is there is not known ({e})", index.display()))?
    {
        Index::open_read_only(index).map(Some)
    } else {
        Ok(None)
    }
}

/// One stamp of the index.
fn stamp(index: &Path, key: &str) -> Result<Option<u64>, String> {
    there_to_read(index)?.map_or(Ok(None), |i| i.meta(key))
}

/// Reads the stamps from the index file: none when there is no index yet, `Err` when it exists and cannot be read.
pub fn read_stamps(index: &Path) -> Result<Stamps, String> {
    let Some(i) = there_to_read(index)? else {
        return Ok(Stamps::default());
    };
    Ok(Stamps {
        done: i.meta(KEY_DONE)?,
        started: i.meta(KEY_STARTED)?,
    })
}

/// The real thing, once per process: called by every heavy step's resolver, and `None` when it was asked before. The cost on a
/// command that starts nothing is the environment test, one `git config` (the dev-targets folder) and one read-only index query; once a
/// day one write to the index, and while either is due the hash of main's sources.
pub fn on_heavy_step(root: &Path, env: &std::collections::HashMap<String, String>) -> Option<Outcome> {
    static ASKED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if ASKED.set(()).is_err() {
        return None;
    }
    let test_run = crate::ci_server::under_test(&|k: &str| env.get(k).cloned());
    Some(on_heavy_step_as(root, env, test_run))
}

/// [`on_heavy_step`] with "is this a test run" given.
fn on_heavy_step_as(root: &Path, env: &std::collections::HashMap<String, String>, test_run: bool) -> Outcome {
    let get = |k: &str| env.get(k).cloned();
    // The cheap refusals first: nothing is derived or read for a CI job or a test.
    if let Some(why) = skip_reason(&get, test_run) {
        return Outcome::Skipped(why);
    }
    let s = Settings::resolve_with(&CommonArgs::default(), &get, &|| {
        crate::places::dev_targets(crate::kept_names::For::Kept(crate::kept_names::Kept::DiskCleanSchedule), root, &get)
            .map_err(|e| e.message.clone())
    });
    let index = match s.index_file() {
        Ok(index) => index.to_path_buf(),
        Err(e) => return warn_once(Outcome::Failed(format!("the dev-targets folder cannot be derived ({})", e.message))),
    };
    let lock_dir = lock_dir_of(&index);
    let log = index.parent().map(|p| p.join(LOG_FILE)).unwrap_or_else(|| PathBuf::from(LOG_FILE));
    let stamps = || read_stamps(&index);
    let free = || lock_is_free(&lock_dir);
    let spawn = |why: &Why| spawn_clean(root, &log, why);
    let d = Deps {
        now: crate::worktree::note::now_secs(),
        stamps: &stamps,
        landed: &|| landed(root),
        lock_free: &free,
        spawn: &spawn,
    };
    hold_old_checkouts(&index, d.now, d.landed);
    let outcome = trigger(&get, test_run, &d);
    match &outcome {
        Outcome::Started(pid, why) => eprintln!(
            "disk clean: started in the background (pid {pid}, nice 10): {why}. It never blocks this command; its log is {}.",
            log.display()
        ),
        Outcome::NotLanded(not, why) => eprintln!("disk clean: due ({why}), not started: {not}."),
        Outcome::Failed(_) => return warn_once(outcome),
        Outcome::LockNotKnown(why) if first_today(&index, d.now) => {
            eprintln!("::warning::disk clean (scheduled): not started: {why}. This command goes on; this is said once a day.");
        }
        _ => {}
    }
    outcome
}

/// Whether the lock that cannot be read has not been named within the last day, and marks it as named now. Only main's tool gets here. Where
/// the mark cannot be read or written it is named again, and that is said: too often is better than never.
fn first_today(index: &Path, now: u64) -> bool {
    let mark = match stamp(index, KEY_LOCK_SAID) {
        Ok(Some(t)) if t <= now && now - t < 86_400 => return false,
        Ok(_) => Index::open(index).and_then(|i| i.set_meta(KEY_LOCK_SAID, now)),
        Err(why) => Err(why),
    };
    if let Err(why) = mark {
        eprintln!("disk clean: whether the next warning was said today is not known ({why}), so the next heavy step says it again.");
    }
    true
}

/// The file the scheduled clean writes its log to (overwritten by the next one), in the folder the index lives in.
pub const LOG_FILE: &str = "disk-clean-last.log";

fn warn_once(o: Outcome) -> Outcome {
    if let Outcome::Failed(why) = &o {
        eprintln!(
            "::warning::disk clean (scheduled): not started: {why}. Next step: run `./dev disk clean --apply` by hand; this command goes on."
        );
    }
    o
}

#[cfg(unix)]
fn spawn_clean(root: &Path, log: &Path, why: &Why) -> Result<u32, String> {
    let exe = crate::tool_cache::self_exe().map_err(|e| format!("this program's own path is unknown: {e}"))?;
    let out = std::fs::File::create(log).map_err(|e| format!("the log {} cannot be written: {e}", log.display()))?;
    let err = out.try_clone().map_err(|e| format!("the log cannot be shared: {e}"))?;
    use std::io::Write as _;
    let first = format!("disk clean (scheduled): starting because {why}");
    #[expect(
        clippy::let_underscore_must_use,
        reason = "a full disk takes no line, and that is when the clean has to start"
    )]
    let _ = writeln!(&out, "{}", super::timed(&first, jiff::Timestamp::now()));
    // Bulk work nobody waits on: nice 10 (rule 52), its own process group, and its output goes to the log, never to this command's.
    let mut cmd = paddock_proc::command("nice");
    cmd.args(["-n", "10"])
        .arg(exe)
        .args(["disk", "clean", "--apply", "--scheduled"])
        .current_dir(root)
        .stdin(std::process::Stdio::null())
        .stdout(out)
        .stderr(err);
    start_detached(&mut cmd).map(|c| c.id())
}

#[cfg(not(unix))]
fn spawn_clean(_: &Path, _: &Path, _: &Why) -> Result<u32, String> {
    Err("the scheduled clean runs on Unix only".to_string())
}

/// `disk clean --scheduled`: takes the lock (a second clean exits at once), stamps the start, runs the clean and logs the start, the
/// result and the duration (ER-27). A failed clean is an error in the log and the exit code, never in the command that started it.
pub fn run_scheduled(
    a: &super::clean::CleanArgs,
    env: &dyn Fn(&str) -> Option<String>,
    note: &mut dyn FnMut(&str),
) -> Result<paddock_cli::Report, paddock_cli::CliError> {
    use crate::wait_lock::LockError;
    use paddock_cli::{CliError, Report};
    let s = Settings::resolve(
        crate::kept_names::For::Kept(crate::kept_names::Kept::DiskCleanSchedule),
        &a.common,
        env,
    );
    super::clean::only_a_tests_folders(&s)?;
    let index = s.index_file()?.to_path_buf();
    let _lock = match take_lock(&lock_dir_of(&index)) {
        Ok(l) => l,
        Err(LockError::Held { pid, .. }) => {
            let msg = format!("disk clean (scheduled): another clean holds the lock (pid {pid}); nothing to do.");
            note(&msg);
            return Ok(Report::new(serde_json::json!({"skipped": "lock held", "pid": pid}), msg));
        }
        Err(LockError::NotKnown(why)) => {
            let why = crate::wait_lock::held_unread(&why);
            let msg = format!("::warning::disk clean (scheduled): nothing was cleaned: {why}.");
            note(&msg);
            return Ok(Report::new(serde_json::json!({"skipped": "lock not known", "why": why}), msg));
        }
        Err(LockError::Io(e)) => return Err(CliError::failure(format!("disk clean (scheduled): the lock cannot be taken: {e}"))),
    };
    let began = std::time::Instant::now();
    let now = crate::worktree::note::now_secs();
    let (opened, notes) = Index::open_or_recover(&index, now);
    for n in &notes {
        note(&format!("disk clean (scheduled): {n}"));
    }
    // The start is stamped before the clean runs: a clean that fails is not started again by the next command for six hours. Without the
    // stamp nothing runs: the next command would start it again.
    let stamped = opened
        .as_ref()
        .ok_or("the usage index cannot be used")
        .and_then(|i| i.set_meta(KEY_STARTED, now).map_err(|_| "the start cannot be stamped in the index"));
    if let Err(why) = stamped {
        return Err(CliError::failure(format!("disk clean (scheduled): not run: {why}."))
            .with_hint("Run `./dev disk scan`, then `./dev disk clean --apply` by hand."));
    }
    drop(opened);
    note(&format!(
        "disk clean: scheduled clean started (pid {}, index {})",
        std::process::id(),
        index.display()
    ));
    let result = super::clean::run_locked(a, env, note);
    let secs = began.elapsed().as_secs_f64();
    match &result {
        Ok(r) => note(&format!(
            "disk clean: scheduled clean finished in {secs:.1} s: removed {} folder(s), {} bytes",
            r.data["removed"].as_array().map_or(0, Vec::len),
            r.data["bytes"]
        )),
        Err(e) => note(&format!(
            "::error::disk clean: scheduled clean failed after {secs:.1} s: {e}. Next step: run `./dev disk clean --apply` by hand to see why."
        )),
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::cell::{Cell, RefCell};

    const NOW: u64 = 10_000_000;
    const DAY: u64 = 86_400;

    fn no_env(_: &str) -> Option<String> {
        None
    }

    /// An index that cannot be looked at (a name with a zero byte, for root too) is not a machine that never cleaned.
    #[test]
    fn stamps_that_cannot_be_looked_at_are_not_known() {
        let why = read_stamps(Path::new("a\0b")).unwrap_err();
        assert!(why.contains("is not known"), "{why}");
        let d = tempfile::tempdir().unwrap();
        assert_eq!(read_stamps(&d.path().join("none")).unwrap().done, None);
    }

    /// Once a day, and not again within six hours of a start; how full the disk is plays no part (it is not among the facts).
    #[test]
    fn a_clean_is_due_a_day_after_the_last_finished_and_not_right_after_a_start() {
        for (done, started, want) in [
            (None, None, Verdict::Due(Why(None))),
            (Some(DAY), None, Verdict::Due(Why(Some(24)))),
            (Some(DAY - 1), None, Verdict::NotDue),
            (None, Some(RETRY_AFTER_SECS - 1), Verdict::RecentAttempt),
            (None, Some(RETRY_AFTER_SECS), Verdict::Due(Why(None))),
        ] {
            let ago = |t: Option<u64>| t.map(|t| NOW - t);
            let s = Stamps {
                done: ago(done),
                started: ago(started),
            };
            assert_eq!(decide(NOW, &s), want, "{done:?} {started:?}");
        }
        // A stamp from the future: the clock was ahead then. An hour is no fault of a clock worth a clean.
        for (ahead, want) in [(3_600, Verdict::RecentAttempt), (3_601, Verdict::Due(Why(None)))] {
            let s = Stamps {
                done: Some(NOW + ahead),
                started: Some(NOW + ahead),
            };
            assert_eq!(decide(NOW, &s), want, "{ahead}");
        }
    }

    #[cfg(unix)]
    fn ci(k: &str) -> Option<String> {
        (k == "GITEA_ACTIONS").then(|| "true".into())
    }

    /// The positive control of the platform skip: where the clean cannot run, nothing starts, for any environment, and the message
    /// says why. (The tests that expect a start are Unix only.)
    #[cfg(not(unix))]
    #[test]
    fn off_unix_nothing_starts_whatever_the_environment_and_the_reason_is_named() {
        for test_run in [false, true] {
            let why = skip_reason(&no_env, test_run).expect("skipped off Unix");
            assert!(why.contains("cannot read which folders are in use"), "{why}");
        }
        let spawn = |_: &Why| -> Result<u32, String> { panic!("started off Unix") };
        let (stamps, free) = (|| Ok(Stamps::default()), || Ok(true));
        let o = trigger(
            &no_env,
            false,
            &Deps {
                now: NOW,
                stamps: &stamps,
                landed: &|| Ok(()),
                lock_free: &free,
                spawn: &spawn,
            },
        );
        assert!(matches!(o, Outcome::Skipped(why) if why.contains("cannot read which folders")));
    }

    #[cfg(unix)]
    #[test]
    fn ci_and_test_runs_are_skipped_and_a_plain_environment_is_not() {
        assert_eq!(skip_reason(&no_env, false), None);
        assert!(skip_reason(&ci, false).is_some_and(|r| r.contains("CI")));
        for k in ["CI", "GITHUB_ACTIONS", "GITEA_ACTIONS"] {
            let env = move |n: &str| (n == k).then(|| "true".to_string());
            assert!(skip_reason(&env, false).is_some(), "{k}");
        }
        let off = |n: &str| (n == "CI").then(|| "false".to_string());
        assert_eq!(skip_reason(&off, false), None, "CI=false is not CI");
        assert!(skip_reason(&no_env, true).is_some_and(|r| r.contains("test")));
    }

    #[cfg(unix)]
    struct World {
        lock: tempfile::TempDir,
        spawned: RefCell<Vec<Why>>,
        held: RefCell<Vec<crate::wait_lock::WaitLock>>,
    }

    /// Runs one trigger the way a heavy step does; the spawned "child" takes the real lock like `run_scheduled` does.
    #[cfg(unix)]
    fn fire(w: &World, env: &dyn Fn(&str) -> Option<String>, test_run: bool, stamps: Stamps) -> Outcome {
        let dir = w.lock.path().to_path_buf();
        let stamps_f = move || Ok(stamps);
        let free = || lock_is_free(&dir);
        let spawn = |why: &Why| {
            w.spawned.borrow_mut().push(*why);
            let l = take_lock(w.lock.path()).map_err(|e| format!("{e:?}"))?;
            w.held.borrow_mut().push(l);
            Ok(4242)
        };
        trigger(
            env,
            test_run,
            &Deps {
                now: NOW,
                stamps: &stamps_f,
                landed: &|| Ok(()),
                lock_free: &free,
                spawn: &spawn,
            },
        )
    }

    #[cfg(unix)]
    fn world() -> World {
        World {
            lock: tempfile::tempdir().unwrap(),
            spawned: RefCell::default(),
            held: RefCell::default(),
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_due_clean_starts_once_and_the_lock_keeps_the_second_trigger_from_starting_another() {
        let w = world();
        let due = Stamps {
            done: Some(NOW - 8 * DAY),
            started: None,
        };
        assert_eq!(fire(&w, &no_env, false, due), Outcome::Started(4242, Why(Some(8 * 24))));
        assert_eq!(fire(&w, &no_env, false, due), Outcome::Busy);
        assert_eq!(w.spawned.borrow().len(), 1);
        w.held.borrow_mut().clear();
        assert!(
            matches!(fire(&w, &no_env, false, due), Outcome::Started(..)),
            "the lock is free again when the clean ended"
        );
    }

    /// Only landed code cleans the whole machine (ER-51). The start is recorded, never done.
    #[cfg(unix)]
    #[test]
    fn only_mains_tool_starts_a_due_clean() {
        for (landed, starts) in [
            (Ok(()), true),
            (Err("this binary was built from other sources than origin/main"), false),
            (Err("whether this is main's tool is not known: no git"), false),
        ] {
            let started = Cell::new(0);
            let spawn = |_: &Why| -> Result<u32, String> {
                started.set(started.get() + 1);
                Ok(1)
            };
            let o = trigger(
                &no_env,
                false,
                &Deps {
                    now: NOW,
                    stamps: &|| Ok(Stamps::default()),
                    lock_free: &|| Ok(true),
                    landed: &|| landed.map_err(str::to_string),
                    spawn: &spawn,
                },
            );
            assert_eq!(started.get() == 1, starts, "{landed:?}: {o:?}");
            assert_eq!(
                matches!(&o, Outcome::NotLanded(why, Why(None)) if Err(why.as_str()) == landed),
                !starts,
                "{o:?}"
            );
        }
    }

    /// Where main cannot be read, whether this is its tool is not known: that is a no, and it says who starts the clean.
    #[test]
    fn a_tool_that_cannot_be_compared_with_mains_is_not_mains() {
        let d = tempfile::tempdir().unwrap();
        let why = landed(d.path()).unwrap_err();
        assert!(
            why.contains("only main's tool") && why.contains("origin/main") && why.contains("./dev land"),
            "{why}"
        );
    }

    /// In a clone of a folder `origin/main` is what somebody has in that folder, so it can name the sources of any tool.
    #[test]
    fn main_of_a_folder_is_not_main() {
        let d = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| crate::git::Git::new(d.path()).text(args).unwrap();
        git(&["init", "-q", "clone"]);
        let clone = d.path().join("clone");
        let origin = d.path().join("origin.git");
        let folder = origin.to_str().unwrap();
        let slashes = folder.replace('\\', "/");
        let git = |args: &[&str]| crate::git::Git::new(&clone).text(args).unwrap();
        git(&["remote", "add", "origin", folder]);
        for url in [
            folder,
            "../origin.git",
            &format!("file:///{}", slashes.trim_start_matches('/')),
            &slashes,
        ] {
            git(&["remote", "set-url", "origin", url]);
            let why = landed(&clone).unwrap_err();
            assert!(
                why.contains("origin is a folder on this machine") && why.contains("./dev land"),
                "{url}: {why}"
            );
        }
        // A short name for a folder is a folder.
        git(&["config", "url.../.insteadOf", "https://git.example.invalid/"]);
        git(&["remote", "set-url", "origin", "https://git.example.invalid/origin.git"]);
        assert!(landed(&clone).unwrap_err().contains("origin is a folder on this machine"));
        // With a server it is the older question that says no here.
        git(&["remote", "set-url", "origin", "https://other.example.invalid/origin.git"]);
        let why = landed(&clone).unwrap_err();
        assert!(!why.contains("folder on this machine") && why.contains("origin/main"), "{why}");
    }

    #[test]
    fn a_second_clean_that_finds_the_lock_taken_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let first = take_lock(d.path()).unwrap();
        assert!(take_lock(d.path()).is_err());
        assert_eq!(lock_is_free(d.path()), Ok(false));
        drop(first);
        assert_eq!(lock_is_free(d.path()), Ok(true));
    }

    /// A lock file that cannot be read (it is no text, on every system) keeps the clean from starting. The step that would start it
    /// says so, and so does the log of a scheduled clean, which is no failure. Removing it, as the text says, lets the next one run.
    #[test]
    fn a_lock_that_cannot_be_read_stops_the_clean_and_is_named() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("dev-targets");
        let index = root.join(".paddock-disk.sqlite");
        let lock = lock_dir_of(&index).join(crate::wait_lock::file_name("disk-clean"));
        std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
        std::fs::write(&lock, b"\xff").unwrap();
        let named = |why: &str| {
            assert!(
                why.contains(&*lock.to_string_lossy()) && why.contains("delete it and try again"),
                "{why}"
            )
        };
        let free = || lock_is_free(&lock_dir_of(&index));
        named(&free().unwrap_err());
        if cfg!(unix) {
            let o = trigger(
                &no_env,
                false,
                &Deps {
                    now: NOW,
                    stamps: &|| Ok(Stamps::default()),
                    landed: &|| Ok(()),
                    lock_free: &free,
                    spawn: &|_| panic!("started"),
                },
            );
            assert!(matches!(&o, Outcome::LockNotKnown(_)), "{o:?}");
        }
        // The step names it once a day.
        let day = 86_400;
        let said = [NOW, NOW + 1, NOW + day - 1, NOW + day, NOW + day + 1].map(|at| first_today(&index, at));
        assert_eq!(said, [true, false, false, true, false]);
        let args = super::super::clean::CleanArgs {
            common: CommonArgs {
                roots: vec![root.clone()],
                index: Some(index.clone()),
                jobs: Some(1),
                ..CommonArgs::default()
            },
            apply: true,
            dry_run: false,
            scheduled: true,
        };
        let mut logged = Vec::new();
        let r = run_scheduled(&args, &|_| None, &mut |l| logged.push(l.to_string())).unwrap();
        named(&r.text);
        assert_eq!(logged, [r.text]);
        std::fs::remove_file(&lock).unwrap();
        assert_eq!(free(), Ok(true));
    }

    /// The positive control for the skips: the very same facts do start a clean when nothing skips it.
    #[cfg(unix)]
    #[test]
    fn positive_control_the_facts_that_start_a_clean_start_none_in_ci_or_under_a_test_run() {
        let due = Stamps { done: None, started: None };
        let w = world();
        assert!(matches!(fire(&w, &no_env, false, due), Outcome::Started(..)), "control");
        let w = world();
        assert!(matches!(fire(&w, &ci, false, due), Outcome::Skipped(_)));
        assert!(matches!(fire(&w, &no_env, true, due), Outcome::Skipped(_)));
        assert!(w.spawned.borrow().is_empty());
        let w = world();
        let done = Some(NOW - DAY / 2);
        assert_eq!(fire(&w, &no_env, false, Stamps { done, started: None }), Outcome::NotDue);
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_index_warns_and_starts_nothing() {
        let w = world();
        let bad = || Err("the index is locked".to_string());
        let free = || Ok(true);
        let spawn = |_: &Why| -> Result<u32, String> { panic!("started") };
        let o = trigger(
            &no_env,
            false,
            &Deps {
                now: NOW,
                stamps: &bad,
                landed: &|| Ok(()),
                lock_free: &free,
                spawn: &spawn,
            },
        );
        assert!(matches!(o, Outcome::Failed(m) if m.contains("locked")));
        let _ = w;
        let start_fails = |_: &Why| Err("no such program".to_string());
        let never = || Ok(Stamps::default());
        let o = trigger(
            &no_env,
            false,
            &Deps {
                now: NOW,
                stamps: &never,
                landed: &|| Ok(()),
                lock_free: &free,
                spawn: &start_fails,
            },
        );
        assert!(matches!(o, Outcome::Failed(m) if m.contains("no such program")));
    }

    /// The clean and the prune (both start here) follow the developer's settings and get no credential.
    #[test]
    fn the_clean_gets_the_developers_settings_and_no_credential() {
        let d = tempfile::tempdir().unwrap();
        let clean = paddock_testkit::StandIn::new(d.path(), "clean")
            .records_env(&crate::child_env::planted::names())
            .install()
            .unwrap();
        let mut env = paddock_testkit::env_lock();
        crate::child_env::planted::plant(&mut env, d.path());
        let mut child = start_detached(&mut paddock_proc::command(clean.program())).unwrap();
        assert!(child.wait().unwrap().success());
        crate::child_env::planted::assert_seen(&clean, &[crate::child_env::planted::SETTING], d.path());
    }

    #[cfg(unix)]
    #[test]
    fn the_start_never_waits_for_the_clean() {
        let started = std::time::Instant::now();
        let mut cmd = paddock_proc::command("sleep");
        cmd.arg("20");
        let mut child = start_detached(&mut cmd).unwrap();
        assert!(
            started.elapsed() < std::time::Duration::from_secs(2),
            "start_detached returned only after {:?}",
            started.elapsed()
        );
        assert!(child.try_wait().unwrap().is_none(), "the clean is still running");
        child.kill().unwrap();
        child.wait().unwrap();
    }

    #[test]
    fn the_stamps_come_from_the_index_and_no_index_means_a_machine_that_never_cleaned() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("i.sqlite");
        assert_eq!(read_stamps(&p).unwrap(), Stamps::default());
        let i = Index::open(&p).unwrap();
        i.set_meta(KEY_DONE, 11).unwrap();
        i.set_meta(KEY_STARTED, 22).unwrap();
        drop(i);
        assert_eq!(
            read_stamps(&p).unwrap(),
            Stamps {
                done: Some(11),
                started: Some(22)
            }
        );
        std::fs::write(d.path().join("bad.sqlite"), b"not a database at all, just text").unwrap();
        assert!(read_stamps(&d.path().join("bad.sqlite")).is_err());
    }

    #[test]
    fn under_a_test_run_the_real_entry_starts_nothing_and_writes_nothing() {
        let d = tempfile::tempdir().unwrap();
        let env = std::collections::HashMap::from([("PADDOCK_DEV_TARGETS".to_string(), d.path().display().to_string())]);
        assert!(matches!(on_heavy_step(d.path(), &env), Some(Outcome::Skipped(_))));
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 0, "nothing was created");
    }

    /// The real wiring asks whose tool this is: in a folder without `origin/main` that is not known, so a clean that is due does not start.
    #[cfg(unix)]
    #[test]
    fn a_heavy_step_starts_no_due_clean_when_the_tool_is_not_shown_to_be_mains() {
        let d = tempfile::tempdir().unwrap();
        let index = d.path().join(crate::disk::config::INDEX_FILE);
        let now = crate::worktree::note::now_secs();
        Index::open(&index).unwrap().set_meta(KEY_DONE, now - 8 * DAY).unwrap();
        let env = std::collections::HashMap::from([("PADDOCK_DEV_TARGETS".to_string(), d.path().display().to_string())]);
        let got = on_heavy_step_as(d.path(), &env, false);
        let Outcome::NotLanded(why, Why(Some(192))) = &got else {
            panic!("{got:?}")
        };
        assert!(why.contains("only main's tool starts it"), "{why}");
        assert!(!d.path().join(LOG_FILE).try_exists().unwrap(), "nothing was started");
    }

    /// A checkout with the old code runs the old removal rules. Its trigger reads `last_clean_started` and starts nothing while that is
    /// under six hours old, so main's tool puts it ahead of the clock. A branch's tool leaves it alone, in the real wiring too.
    #[test]
    fn main_keeps_an_older_checkout_from_starting_its_clean_and_a_branch_changes_nothing() {
        // The old code's rule, copied from 788b3199d9 and the same in every checkout that has one. Never today's [`decide`], which is free
        // to read a time ahead of the clock another way.
        let old_starts = |now: u64, started: Option<u64>| !started.is_some_and(|t| now.saturating_sub(t) < 21_600);
        for (started, starts) in [
            (None, true),
            (Some(NOW - 21_600), true),
            (Some(NOW - 21_599), false),
            (Some(NOW + 1), false),
        ] {
            assert_eq!(old_starts(NOW, started), starts, "{started:?}");
        }
        let d = tempfile::tempdir().unwrap();
        let index = d.path().join(crate::disk::config::INDEX_FILE);
        let now = crate::worktree::note::now_secs();
        Index::open(&index).unwrap().set_meta(KEY_DONE, now).unwrap();
        let hold = || Index::open_read_only(&index).unwrap().meta("last_clean_started").unwrap();
        #[cfg(unix)]
        let new_tool = || {
            let env = std::collections::HashMap::from([("PADDOCK_DEV_TARGETS".to_string(), d.path().display().to_string())]);
            on_heavy_step_as(d.path(), &env, false)
        };
        #[cfg(unix)]
        assert_eq!(new_tool(), Outcome::NotDue);
        assert_eq!(hold(), None);
        hold_old_checkouts(&index, now, &|| Ok(()));
        let held = hold();
        assert!(!old_starts(now, held) && !old_starts(now + 29 * DAY, held));
        // The new code reads another name: the hold is neither a start of its own nor a reason to clean, and it stays as it is.
        assert_eq!(read_stamps(&index).unwrap().started, None);
        #[cfg(unix)]
        assert_eq!(new_tool(), Outcome::NotDue);
        hold_old_checkouts(&index, now + 1, &|| Ok(()));
        assert_eq!(hold(), held);
        // An index that can't be read (a folder in its place) is not one without a hold: nothing is asked and nothing is written.
        hold_old_checkouts(d.path(), now, &|| panic!("the stamp is not known"));
    }

    #[cfg(unix)]
    #[test]
    fn the_scheduled_run_stamps_its_start_logs_and_a_second_one_exits_at_once() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("dev-targets");
        std::fs::create_dir_all(&root).unwrap();
        let args = super::super::clean::CleanArgs {
            common: CommonArgs {
                roots: vec![root.clone()],
                index: Some(root.join(".paddock-disk.sqlite")),
                jobs: Some(1),
                ..CommonArgs::default()
            },
            apply: true,
            dry_run: false,
            scheduled: true,
        };
        let mut lines = Vec::new();
        run_scheduled(&args, &|_| None, &mut |l| lines.push(l.to_string())).unwrap();
        let i = Index::open_read_only(&root.join(".paddock-disk.sqlite")).unwrap();
        assert!(i.meta(KEY_STARTED).unwrap().is_some(), "start stamped");
        assert!(i.meta(KEY_DONE).unwrap().is_some(), "the clean's end stamped");
        assert!(
            lines.iter().any(|l| l.contains("scheduled clean started")) && lines.iter().any(|l| l.contains("scheduled clean finished")),
            "{lines:?}"
        );
        // A held lock: the second one does nothing and says so.
        let held = take_lock(&lock_dir_of(&root.join(".paddock-disk.sqlite"))).unwrap();
        let mut again = Vec::new();
        let r = run_scheduled(&args, &|_| None, &mut |l| again.push(l.to_string())).unwrap();
        assert!(r.text.contains("another clean holds the lock"), "{}", r.text);
        drop(held);
    }
}
