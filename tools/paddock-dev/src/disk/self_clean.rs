//! The self-scheduled weekly `disk clean` (user decision, 2026-11-29: the clean must not depend on a machine path in CI, ER-62).
//!
//! The first heavy `./dev` step of a process ([`on_heavy_step`], called from the one resolver every heavy step goes through,
//! [`crate::heavy_tool::throttle_command_for`]) reads two numbers from the disk tool's own index (`last_clean_done` and
//! `last_clean_started`, table `meta`) and, when a clean is due, starts `./dev disk clean --apply --scheduled` DETACHED, at nice 10
//! (bulk work, rule 52), and goes on: it never waits for the clean and never fails the command. Due means: no clean ever finished or
//! the last one is 7+ days old, or the dev disk is above 70% used (ER-24). A clean that started within the last 6 hours is not started
//! again whatever its outcome (a clean that cannot get the disk under 70% would otherwise start with every command). One lock
//! ([`crate::wait_lock`]) keeps one clean per machine: the child takes it, a second child exits at once. Every place comes from the
//! worktree configuration ([`crate::places::dev_targets`]), never a named path (ER-62). It never runs in CI or under a test run.
//!
//! It takes folders of every worktree of the machine, so only landed code starts it ([`landed`], ER-51): the tool of a branch says that a
//! clean is due and leaves it to main's.

use super::check::TARGET_USED_PERCENT;
use super::config::{CommonArgs, Settings};
use super::index::Index;
use paddock_ci_config::settings::PADDOCK_DF;
use std::path::{Path, PathBuf};

/// A clean is due when the last finished one is this old: seven days.
pub const DUE_AFTER_SECS: u64 = 7 * 86_400;
/// A clean that started this recently is not started again, whatever its outcome: six hours.
pub const RETRY_AFTER_SECS: u64 = 6 * 3_600;
/// The `meta` key of the time the last clean finished (written by every `disk clean --apply`).
pub const KEY_DONE: &str = "last_clean_done";
/// The `meta` key of the time the last scheduled clean started.
pub const KEY_STARTED: &str = "scheduled_clean_started";
/// The name [`KEY_STARTED`] had before the removal rules of roadmap 1116. A checkout with that code still reads it: its trigger
/// starts nothing while it is under [`RETRY_AFTER_SECS`] old, and a time ahead of the clock is under it.
const KEY_OLD_CHECKOUTS: &str = "last_clean_started";
/// How far ahead of the clock each heavy step of this code puts that time: the old trigger stays off this long after the last one.
/// It runs out by itself, so a machine that goes back to the old code gets its clean again.
pub const OLD_HOLD_SECS: u64 = 30 * 86_400;

/// Keeps a checkout with the old rules from starting its scheduled clean on this machine (review P2-6): a gone session freed a lock
/// at once there, and it ignores claims. Written at most once a day; a failure is left to the next heavy step.
fn hold_old_checkouts(index: &Path, now: u64) {
    let held = Index::open_read_only(index)
        .ok()
        .and_then(|i| i.meta(KEY_OLD_CHECKOUTS).ok().flatten());
    if held.is_some_and(|t| t >= now + OLD_HOLD_SECS - 86_400) {
        return;
    }
    if let Err(why) = Index::open(index).and_then(|i| i.set_meta(KEY_OLD_CHECKOUTS, now + OLD_HOLD_SECS)) {
        eprintln!("::warning::disk clean (scheduled): an older checkout may still start its own clean: {why}.");
    }
}

/// Whether the running tool is main's, so it may start something that takes other people's folders. `Err` is the sentence for the
/// person: why not, and who does it.
pub fn landed(root: &Path) -> Result<(), String> {
    crate::hook::install::is_from(root, "origin/main").map_err(|why| {
        format!(
            "only main's tool starts it, and whether this is main's is not shown: {} It starts with the next heavy step of a checkout \
             that has main's tool, for example `./dev land`",
            why.trim()
        )
    })
}

/// Why a clean is due.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// None finished yet (`None`) or the last one finished this many whole days ago.
    Weekly(Option<u64>),
    /// The dev disk is this many percent used.
    DiskFull(u8),
}

/// What the stamps and the disk say.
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

/// The verdict. `used_percent` is asked only when the weekly rule did not already decide (it runs `df`); a disk whose fullness is not
/// measured never makes a clean due (ER-33: not measured, not guessed).
pub fn decide(now: u64, stamps: &Stamps, used_percent: &dyn Fn() -> Result<u8, String>) -> Verdict {
    if stamps.started.is_some_and(|t| now.saturating_sub(t) < RETRY_AFTER_SECS) {
        return Verdict::RecentAttempt;
    }
    match stamps.done {
        None => return Verdict::Due(Why::Weekly(None)),
        Some(t) if now.saturating_sub(t) >= DUE_AFTER_SECS => return Verdict::Due(Why::Weekly(Some(now.saturating_sub(t) / 86_400))),
        Some(_) => {}
    }
    match used_percent() {
        Ok(p) if p > TARGET_USED_PERCENT => Verdict::Due(Why::DiskFull(p)),
        _ => Verdict::NotDue,
    }
}

impl std::fmt::Display for Why {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Why::Weekly(None) => f.write_str("no clean has finished yet"),
            Why::Weekly(Some(d)) => write!(f, "the last clean finished {d} days ago"),
            Why::DiskFull(p) => write!(f, "the disk is {p}% used, above the {TARGET_USED_PERCENT}% target (ER-24)"),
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

/// What [`trigger`] reaches through: the clock, the stamps, the disk, the lock and the start (each a seam a test replaces).
pub struct Deps<'a> {
    /// Seconds since the epoch.
    pub now: u64,
    /// The stamps of the index (`Err`: it exists and cannot be read).
    pub stamps: &'a dyn Fn() -> Result<Stamps, String>,
    /// How full the dev disk is.
    pub used_percent: &'a dyn Fn() -> Result<u8, String>,
    /// Whether no clean holds the lock now.
    pub lock_free: &'a dyn Fn() -> bool,
    /// Whether the running tool is main's: `Err` says why not, or why that is not known.
    pub landed: &'a dyn Fn() -> Result<(), String>,
    /// Starts the detached clean and gives its pid.
    pub spawn: &'a dyn Fn(&Why) -> Result<u32, String>,
}

/// What [`trigger`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Not here: CI, a test run, or a platform without the clean.
    Skipped(&'static str),
    /// Neither the week nor the disk asks for it.
    NotDue,
    /// A clean started within the last six hours.
    RecentAttempt,
    /// Another clean holds the lock.
    Busy,
    /// One is due, and the running tool is not main's: why, and who starts it.
    NotLanded(String, Why),
    /// A clean was started (pid).
    Started(u32, Why),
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
    let why = match decide(d.now, &stamps, d.used_percent) {
        Verdict::NotDue => return Outcome::NotDue,
        Verdict::RecentAttempt => return Outcome::RecentAttempt,
        Verdict::Due(why) => why,
    };
    if !(d.lock_free)() {
        return Outcome::Busy;
    }
    if let Err(not) = (d.landed)() {
        return Outcome::NotLanded(not, why);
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
    crate::child_env::spawn_own_run(cmd, &[]).map_err(|e| e.to_string())
}

/// Tries the lock the clean holds for its whole run; free means this call could take it (and it is given back at once).
pub fn lock_is_free(dir: &Path) -> bool {
    // A lock that cannot be made (no folder, no permission) is not free: nothing is started on a guess.
    take_lock(dir).is_ok()
}

/// Reads the stamps from the index file: none when there is no index yet (a machine that never cleaned), `Err` when it exists and
/// cannot be read.
pub fn read_stamps(index: &Path) -> Result<Stamps, String> {
    if !index.exists() {
        return Ok(Stamps::default());
    }
    let i = Index::open_read_only(index)?;
    Ok(Stamps {
        done: i.meta(KEY_DONE)?,
        started: i.meta(KEY_STARTED)?,
    })
}

/// The real thing, once per process: called by every heavy step's resolver, and `None` when it was asked before. The cost on a
/// command that starts nothing is the environment test, one `git config` (the dev-targets folder), one read-only index query, one `df`
/// when the week did not decide, one list of git's worktrees and the notes of what is set aside; once a day one write to the index, and
/// while a clean is due in a checkout with another tool than main's the hash of main's sources. docs/benchmarks.md measured the first
/// form (29 November 2026): without the list, the notes, the write and the hash.
pub fn on_heavy_step(root: &Path, env: &std::collections::HashMap<String, String>) -> Option<Outcome> {
    static ASKED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    ASKED.set(()).ok()?;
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
        crate::places::dev_targets(root, &get).map_err(|e| e.message.clone())
    });
    let Ok(index) = s.index_file().map(Path::to_path_buf) else {
        let why = s.unlocated.unwrap_or_default();
        return warn_once(Outcome::Failed(format!("the dev-targets folder cannot be derived ({why})")));
    };
    let df = get(PADDOCK_DF.name).filter(|v| !v.is_empty()).unwrap_or_else(|| "df".to_string());
    let disk_path = s
        .roots
        .iter()
        .find(|r| r.is_dir())
        .cloned()
        .unwrap_or_else(|| index.parent().map(Path::to_path_buf).unwrap_or_default());
    let lock_dir = lock_dir_of(&index);
    let log = index.parent().map(|p| p.join(LOG_FILE)).unwrap_or_else(|| PathBuf::from(LOG_FILE));
    let stamps = || read_stamps(&index);
    let used = || crate::env_health::read::used_percent(&disk_path, &df);
    let free = || lock_is_free(&lock_dir);
    let spawn = |why: &Why| spawn_clean(root, &log, why);
    let d = Deps {
        now: crate::worktree::note::now_secs(),
        stamps: &stamps,
        used_percent: &used,
        lock_free: &free,
        landed: &|| landed(root),
        spawn: &spawn,
    };
    hold_old_checkouts(&index, d.now);
    let outcome = trigger(&get, test_run, &d);
    match &outcome {
        Outcome::Started(pid, why) => eprintln!(
            "disk clean: started in the background (pid {pid}, nice 10): {why}. It never blocks this command; its log is {}.",
            log.display()
        ),
        Outcome::NotLanded(not, why) => eprintln!("disk clean: due ({why}), not started: {not}."),
        Outcome::Failed(_) => {
            return warn_once(outcome);
        }
        _ => {}
    }
    if let Some(root_of) = s.roots.first()
        && let Some(line) = super::aside::unseen(&super::aside::homes_near(root_of, Some(root), &get))
    {
        eprintln!("{line}");
    }
    outcome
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
    let _ = writeln!(&out, "disk clean (scheduled): starting because {why}");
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
    let s = Settings::resolve(&a.common, env);
    let index = s.index_file()?.to_path_buf();
    let _lock = match take_lock(&lock_dir_of(&index)) {
        Ok(l) => l,
        Err(LockError::Held { pid, .. }) => {
            let msg = format!("disk clean (scheduled): another clean holds the lock (pid {pid}); nothing to do.");
            note(&msg);
            return Ok(Report::new(serde_json::json!({"skipped": "lock held", "pid": pid}), msg));
        }
        Err(LockError::Io(e)) => return Err(CliError::failure(format!("disk clean (scheduled): the lock cannot be taken: {e}"))),
    };
    let began = std::time::Instant::now();
    let now = crate::worktree::note::now_secs();
    let (opened, notes) = Index::open_or_recover(&index, now);
    for n in &notes {
        note(&format!("disk clean (scheduled): {n}"));
    }
    // The start is stamped before the clean runs: a clean that fails, or one that cannot bring the disk under 70%, is not started
    // again by the next command for six hours. Without the stamp nothing runs: the next command would start it again.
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
    let result = super::clean::run(a, env, note);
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
    use std::cell::Cell;
    #[cfg(unix)]
    use std::cell::RefCell;

    const NOW: u64 = 10_000_000;
    const DAY: u64 = 86_400;

    fn used(p: u8) -> impl Fn() -> Result<u8, String> {
        move || Ok(p)
    }
    fn no_env(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn due_when_no_clean_ever_finished_or_the_last_is_seven_days_old() {
        let never = Stamps::default();
        assert_eq!(decide(NOW, &never, &used(10)), Verdict::Due(Why::Weekly(None)));
        let week = Stamps {
            done: Some(NOW - 7 * DAY),
            started: None,
        };
        assert_eq!(decide(NOW, &week, &used(10)), Verdict::Due(Why::Weekly(Some(7))));
        let nearly = Stamps {
            done: Some(NOW - 7 * DAY + 1),
            started: None,
        };
        assert_eq!(decide(NOW, &nearly, &used(10)), Verdict::NotDue);
    }

    #[test]
    fn not_due_when_recent_and_under_seventy_percent() {
        let s = Stamps {
            done: Some(NOW - DAY),
            started: Some(NOW - DAY),
        };
        assert_eq!(decide(NOW, &s, &used(50)), Verdict::NotDue);
        assert_eq!(decide(NOW, &s, &used(70)), Verdict::NotDue, "70% is the target, not above it");
    }

    #[test]
    fn due_when_the_disk_is_above_seventy_percent_even_after_a_recent_clean() {
        let s = Stamps {
            done: Some(NOW - DAY),
            started: Some(NOW - 2 * DAY),
        };
        assert_eq!(decide(NOW, &s, &used(71)), Verdict::Due(Why::DiskFull(71)));
    }

    #[test]
    fn a_disk_that_cannot_be_measured_never_makes_a_clean_due() {
        let s = Stamps {
            done: Some(NOW - DAY),
            started: None,
        };
        assert_eq!(decide(NOW, &s, &|| Err("df failed".into())), Verdict::NotDue);
    }

    #[test]
    fn a_clean_that_started_in_the_last_six_hours_is_not_started_again_whatever_the_disk_says() {
        let s = Stamps {
            done: None,
            started: Some(NOW - 3_600),
        };
        assert_eq!(decide(NOW, &s, &used(95)), Verdict::RecentAttempt);
        let later = Stamps {
            done: None,
            started: Some(NOW - RETRY_AFTER_SECS),
        };
        assert_eq!(decide(NOW, &later, &used(95)), Verdict::Due(Why::Weekly(None)));
    }

    #[test]
    fn the_disk_is_asked_only_when_the_week_did_not_decide() {
        let asked = Cell::new(0);
        let probe = || {
            asked.set(asked.get() + 1);
            Ok(10)
        };
        decide(NOW, &Stamps::default(), &probe);
        assert_eq!(asked.get(), 0, "never cleaned: due without running df");
        decide(
            NOW,
            &Stamps {
                done: Some(NOW - DAY),
                started: None,
            },
            &probe,
        );
        assert_eq!(asked.get(), 1);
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
        let (stamps, free) = (|| Ok(Stamps::default()), || true);
        let o = trigger(
            &no_env,
            false,
            &Deps {
                now: NOW,
                stamps: &stamps,
                used_percent: &used(99),
                lock_free: &free,
                landed: &|| Ok(()),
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
    fn fire(w: &World, env: &dyn Fn(&str) -> Option<String>, test_run: bool, stamps: Stamps, pct: u8) -> Outcome {
        let dir = w.lock.path().to_path_buf();
        let stamps_f = move || Ok(stamps);
        let used_f = used(pct);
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
                used_percent: &used_f,
                lock_free: &free,
                landed: &|| Ok(()),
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
        assert_eq!(fire(&w, &no_env, false, due, 10), Outcome::Started(4242, Why::Weekly(Some(8))));
        assert_eq!(fire(&w, &no_env, false, due, 10), Outcome::Busy);
        assert_eq!(w.spawned.borrow().len(), 1);
        w.held.borrow_mut().clear();
        assert!(
            matches!(fire(&w, &no_env, false, due, 10), Outcome::Started(..)),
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
                    used_percent: &used(10),
                    lock_free: &|| true,
                    landed: &|| landed.map_err(str::to_string),
                    spawn: &spawn,
                },
            );
            assert_eq!(started.get() == 1, starts, "{landed:?}: {o:?}");
            assert_eq!(
                matches!(&o, Outcome::NotLanded(why, Why::Weekly(None)) if Err(why.as_str()) == landed),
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

    #[test]
    fn a_second_clean_that_finds_the_lock_taken_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let first = take_lock(d.path()).unwrap();
        assert!(take_lock(d.path()).is_err());
        assert!(!lock_is_free(d.path()));
        drop(first);
        assert!(lock_is_free(d.path()));
    }

    /// The positive control for the skips: the very same facts do start a clean when nothing skips it.
    #[cfg(unix)]
    #[test]
    fn positive_control_the_facts_that_start_a_clean_start_none_in_ci_or_under_a_test_run() {
        let due = Stamps { done: None, started: None };
        let w = world();
        assert!(matches!(fire(&w, &no_env, false, due, 10), Outcome::Started(..)), "control");
        let w = world();
        assert!(matches!(fire(&w, &ci, false, due, 10), Outcome::Skipped(_)));
        assert!(matches!(fire(&w, &no_env, true, due, 10), Outcome::Skipped(_)));
        assert!(w.spawned.borrow().is_empty());
        let w = world();
        assert_eq!(
            fire(
                &w,
                &no_env,
                false,
                Stamps {
                    done: Some(NOW - DAY),
                    started: None,
                },
                40
            ),
            Outcome::NotDue
        );
        assert_eq!(
            fire(
                &w,
                &no_env,
                false,
                Stamps {
                    done: Some(NOW - DAY),
                    started: None,
                },
                71
            ),
            Outcome::Started(4242, Why::DiskFull(71))
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_index_warns_and_starts_nothing() {
        let w = world();
        let bad = || Err("the index is locked".to_string());
        let free = || true;
        let spawn = |_: &Why| -> Result<u32, String> { panic!("started") };
        let o = trigger(
            &no_env,
            false,
            &Deps {
                now: NOW,
                stamps: &bad,
                used_percent: &used(10),
                lock_free: &free,
                landed: &|| Ok(()),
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
                used_percent: &used(10),
                lock_free: &free,
                landed: &|| Ok(()),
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
                started: Some(22),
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
        let env = std::collections::HashMap::from([
            ("PADDOCK_DEV_TARGETS".to_string(), d.path().display().to_string()),
            (PADDOCK_DF.name.to_string(), d.path().join("no-df").display().to_string()),
        ]);
        let got = on_heavy_step_as(d.path(), &env, false);
        let Outcome::NotLanded(why, Why::Weekly(Some(8))) = &got else {
            panic!("{got:?}")
        };
        assert!(why.contains("only main's tool starts it"), "{why}");
        assert!(!d.path().join(LOG_FILE).exists(), "nothing was started");
    }

    /// Review P2-6: a checkout with the old code runs the old removal rules. Its trigger reads `last_clean_started` and starts
    /// nothing while that is under six hours old, so a heavy step of this code puts it ahead of the clock.
    #[cfg(unix)]
    #[test]
    fn a_heavy_step_keeps_an_older_checkout_from_starting_its_clean() {
        let d = tempfile::tempdir().unwrap();
        let dt = d.path().display().to_string();
        let index = d.path().join(crate::disk::config::INDEX_FILE);
        let now = crate::worktree::note::now_secs();
        Index::open(&index).unwrap().set_meta(KEY_DONE, now).unwrap();
        let env = std::collections::HashMap::from([
            ("PADDOCK_DEV_TARGETS".to_string(), dt),
            (PADDOCK_DF.name.to_string(), d.path().join("no-df").display().to_string()),
        ]);
        assert_eq!(on_heavy_step_as(d.path(), &env, false), Outcome::NotDue);
        // What the old code reads, by the name it has there.
        let old = Stamps {
            done: None,
            started: Index::open_read_only(&index).unwrap().meta("last_clean_started").unwrap(),
        };
        let later = now + 29 * DAY;
        assert_eq!(decide(later, &old, &used(99)), Verdict::RecentAttempt, "{old:?}");
        // This code does not take the hold for a start of its own.
        assert_eq!(read_stamps(&index).unwrap().started, None);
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
