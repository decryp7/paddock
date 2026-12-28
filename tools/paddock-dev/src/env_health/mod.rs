//! `./dev health`: one environment check over every machine resource (decision 805; replaces the fixed per-folder size caps of
//! decision 804).
//!
//! - `./dev health` shows the status, read-only: disk, load and CPU, memory and swap, the open-file limit, the sccache server, whether
//!   the CI server answers and the size of each kept build folder.
//! - `./dev health check` applies the levels of [`config`]: the disk warns at 70% full and names the biggest kept folders (nothing is
//!   deleted), and at 85% prunes the oldest build output and says what went; load, memory, swap and the rest only warn. **It never turns
//!   a code check red** ([`check::Outcome::exit_code`] is 0): a wrong setting, an unreadable resource or a prune that failed is a line.
//!
//! One reader ([`read`]) serves it, `./dev load`, `./dev disk` and the disk self-clean; thresholds are the machine's own
//! ([`config`]: git config, then `~/.config/paddock/health.toml`, then defaults in code, never a repository file). It runs at the start
//! of each CI job that has a kept build folder (the `build-folder` action), at the first heavy `./dev` step of a process on a developer
//! machine ([`on_heavy_step`], beside the disk self-clean) and as one line in `./dev land`'s summary ([`summary_line`]).
//!
//! Plugin-ready shape (decisions 806 and 810): the reader is the [`read::Machine`] trait, the effects are [`check::Ground`], the
//! levels are data ([`config::Config`]); a plugin adds a resource by adding a finding, not a special case here.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod check;
pub mod config;
pub mod folders;
pub mod judge;
pub mod read;
pub mod schedule;
#[cfg(test)]
mod tests;

use check::{Ground, Outcome, lines};
use clap::{Args, Subcommand};
use config::Limits;
use paddock_cli::{CliError, Exit, Report};
use paddock_env::{There, there};
use read::RealMachine;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// `./dev health`.
#[derive(Args, Debug)]
pub struct HealthArgs {
    /// Apply the levels (the default is the read-only status).
    #[command(subcommand)]
    pub command: Option<HealthCommand>,
    /// The folder whose disk is judged (default: the job's kept build folder, else the dev-targets folder, else the current folder).
    #[arg(long, global = true)]
    pub path: Option<PathBuf>,
}

/// The subcommands of `./dev health`.
#[derive(Subcommand, Debug)]
pub enum HealthCommand {
    /// Apply the levels: warn at 70% disk (naming the biggest kept folders), prune the oldest build output at 85%, warn on load,
    /// memory and swap. It never fails: its exit is always 0.
    Check {
        /// Only warn, even at the emergency level.
        #[arg(long)]
        no_prune: bool,
        /// Started by a heavy `./dev` step at the emergency level: takes the lock the disk clean holds (one at a time), prunes, ends.
        #[arg(long, hide = true)]
        scheduled: bool,
    },
}

/// Everything a run needs that comes from the machine's own settings.
pub struct Setup {
    /// The process environment.
    pub env: HashMap<String, String>,
    /// The thresholds, or why they are not known.
    pub limits: Limits,
    /// The dev-targets folder, or why it is not known; `None` in a CI job, which looks at its own kept folder only.
    pub dev_targets: Result<Option<PathBuf>, String>,
    /// The folder whose disk is judged.
    pub disk_path: PathBuf,
    /// Said beside the disk line when the folder judged is not the one named (the build folder's parent, see [`build_folder_disk`]).
    pub disk_note: Option<String>,
}

impl Setup {
    /// The dev-targets folder, or why there is none here.
    fn targets(&self) -> Result<&Path, String> {
        let found = self.dev_targets.as_ref().map_err(String::clone)?;
        found
            .as_deref()
            .ok_or_else(|| "a CI job does not look at the dev-targets folder".into())
    }
}

/// Reads the settings of this machine for a run from `cwd`.
pub fn setup(env: HashMap<String, String>, cwd: &Path, path: Option<&Path>) -> Setup {
    let get = |k: &str| env.get(k).cloned();
    let file = match config::file_path(&get).map(|p| (std::fs::read_to_string(&p), p)) {
        None => Ok(None),
        Some((Ok(text), _)) => Ok(Some(text)),
        Some((Err(e), _)) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Some((Err(e), p)) => Err(format!(
            "{} cannot be read: {e}. Next: give this user the right to read it",
            p.display()
        )),
    };
    let limits = config::from_git(cwd).and_then(|set| config::resolve(&set, file?.as_deref()));
    // A CI job names only its own kept folder: walking the dev-targets folder is a developer machine's business (as `self_clean`).
    let dev_targets = match crate::disk::self_clean::in_ci(&get) {
        true => Ok(None),
        false => crate::places::dev_targets(
            crate::kept_names::For::Kept(crate::kept_names::Kept::HealthPruneSchedule),
            cwd,
            &get,
        )
        .map(Some)
        .map_err(|e| e.to_string()),
    };
    let mut disk_note = None;
    let disk_path = path
        .map(Path::to_path_buf)
        .or_else(|| {
            env.get(paddock_ci_config::settings::PADDOCK_BUILD_FOLDER.name)
                .filter(|v| !v.is_empty())
                .map(|v| {
                    let (p, note) = build_folder_disk(Path::new(v));
                    disk_note = note;
                    p
                })
        })
        .or_else(|| match &dev_targets {
            Ok(known) => known.clone(),
            Err(why) => {
                disk_note = Some(format!(
                    "measured on the current folder, because the dev-targets folder is not known: {why}"
                ));
                None
            }
        })
        .unwrap_or_else(|| cwd.to_path_buf());
    Setup {
        env,
        limits,
        dev_targets,
        disk_path,
        disk_note,
    }
}

/// The path whose disk is judged for a CI job's build folder, and what to say when it is not the folder itself. The job's step runs
/// before the first build made the folder: when it is not there (`NotFound`), its DIRECT parent is the disk it will be made on, one level
/// and no more. Every other answer (a parent that is missing too, a folder that cannot be read, a link) keeps the folder itself, and
/// the reader then says "not measured": climbing further would read the system disk for a disk that is not mounted.
pub fn build_folder_disk(folder: &Path) -> (PathBuf, Option<String>) {
    build_folder_disk_with(folder, &|p| std::fs::symlink_metadata(p).map(|_| ()))
}

/// [`build_folder_disk`] over a reader of the folder (`Ok` when it is there, the error the file system gave otherwise): a test injects
/// `PermissionDenied` here, because a real unreadable folder cannot be made for a process that is root (CI's Linux jobs) or on Windows.
pub fn build_folder_disk_with(folder: &Path, stat: &dyn Fn(&Path) -> std::io::Result<()>) -> (PathBuf, Option<String>) {
    match stat(folder) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => match folder
            .parent()
            .filter(|p| !p.as_os_str().is_empty() && !matches!(there(p.metadata()), There::No))
        {
            // One that cannot be looked at is measured too: the measure then says why it cannot.
            Some(parent) => (
                parent.to_path_buf(),
                Some(format!("measured on {}: {} is not made yet", parent.display(), folder.display())),
            ),
            None => (folder.to_path_buf(), None),
        },
        _ => (folder.to_path_buf(), None),
    }
}

/// The ground of this machine for a setup.
pub fn ground<'a>(s: &'a Setup) -> folders::RealGround<'a> {
    folders::RealGround {
        env: &s.env,
        dev_targets: s.dev_targets.clone(),
        now: crate::worktree::note::now_secs(),
        disk_path: s.disk_path.clone(),
        df: read::df_program(&s.env).to_string(),
    }
}

/// Checks the real machine: reads it through the one reader, judges it and (when `prune`) prunes at the emergency level.
pub fn check_here(s: &Setup, prune: bool, wait_for_cpu: bool, name_from: Option<judge::Level>) -> Outcome {
    let machine = RealMachine { env: &s.env, wait_for_cpu };
    let mut g = ground(s);
    let mut o = check::check_machine(&machine, &s.disk_path, &s.limits, &mut g, prune, name_from);
    if let Some(note) = &s.disk_note {
        // Only when the disk was really read: a reading that failed says why in its own words, and no parent was measured.
        for f in o
            .findings
            .iter_mut()
            .filter(|f| f.item == judge::Item::Disk && f.level != judge::Level::NotMeasured)
        {
            f.text = format!("{} ({note})", f.text);
        }
    }
    o
}

/// One line: what `./dev land` ends its summary with. Read-only (it prunes nothing).
pub fn summary_line(o: &Outcome) -> String {
    let named = |level: judge::Level| -> Vec<&str> {
        o.findings
            .iter()
            .filter(|f| f.level == level && f.item.in_a_job_line())
            .map(|f| f.item.name())
            .collect()
    };
    let warned: Vec<&str> = o
        .findings
        .iter()
        .filter(|f| f.level >= judge::Level::Warn && f.item.in_a_job_line())
        .map(|f| f.item.name())
        .collect();
    let unread = named(judge::Level::NotMeasured);
    // The disk's figure only when it was read: a reason for not reading it is in the "not measured" list already (no brackets in brackets).
    let disk = o
        .findings
        .iter()
        .find(|f| f.item == judge::Item::Disk && f.level != judge::Level::NotMeasured)
        .map_or(String::new(), |f| {
            format!(" (disk: {})", f.text.split(" free").next().unwrap_or(""))
        });
    // A warning first, then what could not be read, and "ok" only when everything was read and inside its limit (ER-33).
    if !warned.is_empty() {
        let more = if unread.is_empty() {
            String::new()
        } else {
            format!("; not measured: {}", unread.join(", "))
        };
        format!("health: WARN {}{more}{disk}; run `./dev health` for the detail", warned.join(", "))
    } else if !unread.is_empty() {
        format!(
            "health: not measured: {}{disk}; run `./dev health` for the detail",
            unread.join(", ")
        )
    } else {
        format!("health: ok{disk}")
    }
}

/// `./dev health [check]`.
pub fn command(a: &HealthArgs) -> Result<Report, CliError> {
    let cwd = std::env::current_dir().map_err(|e| CliError::failure(format!("the current folder cannot be read: {e}")))?;
    let s = setup(paddock_env::vars().collect(), &cwd, a.path.as_deref());
    match &a.command {
        Some(HealthCommand::Check { no_prune, scheduled }) => {
            // A scheduled prune holds the clean's lock for its whole run: one prune or clean at a time per machine (ER-51).
            let began = std::time::Instant::now();
            let now = crate::worktree::note::now_secs();
            let _lock = if *scheduled {
                match prune_lock(&s) {
                    Ok(l) => {
                        // Stamped before the prune runs: a prune that cannot reach its target is not started again for six hours.
                        let index = s.targets().map(schedule::index_of);
                        if let Err(why) = index.and_then(|i| schedule::stamp_started(&i, now)) {
                            return Ok(Report::new(
                                serde_json::json!({"skipped": why}),
                                format!("health: scheduled prune not run: {why}"),
                            ));
                        }
                        eprintln!("{}", schedule::start_line(now, std::process::id()));
                        Some(l)
                    }
                    Err(why) => {
                        return Ok(Report::new(
                            serde_json::json!({"skipped": why}),
                            format!("health: scheduled prune not run: {why}"),
                        ));
                    }
                }
            } else {
                None
            };
            let o = check_here(&s, !no_prune, false, Some(judge::Level::Warn));
            if *scheduled {
                let bytes = o.removed.iter().map(|r| r.bytes).sum();
                eprintln!(
                    "{}",
                    schedule::end_line(began.elapsed().as_secs_f64(), o.removed.len(), bytes, o.notes.len())
                );
            }
            Ok(report(&o, false, &[]))
        }
        None => {
            let o = check_here(&s, false, true, Some(judge::Level::Warn));
            let mut g = ground(&s);
            let kept_text = match g.kept() {
                Ok(found) => {
                    let sized = found.kept.into_iter().map(|k| (g.size_of(&k.path), k.path)).collect();
                    let mut text = kept_lines(sized, !found.unread.is_empty());
                    // At a warning level the outcome has said these.
                    let new = found.unread.iter().filter(|l| !o.notes.contains(l));
                    text.extend(new.map(|l| format!("::warning::health: {l}")));
                    text
                }
                Err(e) => vec![format!("health: kept build folders: not measured ({e})")],
            };
            let done = s
                .targets()
                .map(schedule::index_of)
                .and_then(|i| crate::disk::self_clean::read_stamps(&i).map(|s| s.done));
            let clean = clean_line(done, crate::worktree::note::now_secs());
            Ok(report(&o, true, &[kept_text, vec![clean, server_line()]].concat()))
        }
    }
}

/// The kept folders, those of unknown size first. `more`: something could not be looked at, and a line behind these says what.
fn kept_lines(mut kept: Vec<(Result<u64, String>, PathBuf)>, more: bool) -> Vec<String> {
    if kept.is_empty() {
        let none = if more {
            "none among those that could be looked at"
        } else {
            "none found"
        };
        return vec![format!("health: kept build folders: {none}")];
    }
    let known = |size: &Result<u64, String>| size.as_ref().map_or(u64::MAX, |bytes| *bytes);
    kept.sort_by(|a, b| known(&b.0).cmp(&known(&a.0)).then_with(|| a.1.cmp(&b.1)));
    let mut out = vec![format!("health: kept build folders ({}):", kept.len())];
    out.extend(kept.iter().map(|(size, path)| match size {
        Ok(bytes) => format!("  {:>10}  {}", judge::gib(*bytes), path.display()),
        Err(why) => format!("  {:>10}  {} ({why})", "not known", path.display()),
    }));
    out
}

/// When the last disk clean finished, with a warning when that is two of its days ago or more.
fn clean_line(done: Result<Option<u64>, String>, now: u64) -> String {
    use crate::disk::self_clean::DUE_AFTER_SECS;
    let next = "Next: it starts with the next heavy step of a checkout that has main's tool, for example `./dev land`";
    match done {
        Err(why) => format!("::warning::health: last disk clean: not known ({why})"),
        Ok(None) => format!("::warning::health: last disk clean: none finished yet. {next}"),
        Ok(Some(t)) if t > now + crate::disk::self_clean::AHEAD_SECS => format!(
            "::warning::health: last disk clean: its time {} is in the future, so it counts as none. {next}",
            crate::worktree::note::format_utc(t)
        ),
        Ok(Some(t)) => {
            let line = format!("health: last disk clean: finished {}", crate::worktree::note::format_utc(t));
            match now.saturating_sub(t) / DUE_AFTER_SECS {
                0 | 1 => line,
                days => format!("::warning::{line}, {days} days ago. {next}"),
            }
        }
    }
}

/// Whether the CI server answers (the one place the runners' side is known from here; nothing is sent but a GET of its version).
fn server_line() -> String {
    use crate::health::{Reach, Reacher};
    let url = format!("{}/api/v1/version", crate::ci_server::REAL);
    match crate::health::CurlReach.reach(&url) {
        Reach::Answered(code) if code < 500 => format!("health: ci server: answers (HTTP {code})"),
        other => format!(
            "::warning::health: ci server: not answering ({})",
            other.why_down().unwrap_or_default()
        ),
    }
}

fn report(o: &Outcome, status: bool, extra: &[String]) -> Report {
    let mut text = lines(o, status);
    text.extend(extra.iter().cloned());
    // The one ok line is for `health check` (a CI job's step); a heavy step on a developer machine prints only what needs a person.
    if !status {
        text.extend(check::ok_line(o));
    }
    let data = serde_json::json!({
        "findings": o.findings.iter().map(|f| serde_json::json!({"item": f.item.name(), "level": f.level.word(), "text": f.text})).collect::<Vec<_>>(),
        "biggest": o.biggest.iter().map(|(p, b)| serde_json::json!({"path": p.display().to_string(), "bytes": b})).collect::<Vec<_>>(),
        "removed": o.removed.iter().map(|r| serde_json::json!({"path": r.path.display().to_string(), "what": r.what, "bytes": r.bytes})).collect::<Vec<_>>(),
        "notes": o.notes,
    });
    let text = if text.is_empty() { summary_line(o) } else { text.join("\n") };
    debug_assert_eq!(o.exit_code(), 0);
    Report::new(data, text).with_exit(Exit::Ok)
}

/// The lock a scheduled prune holds: the disk clean's own (`self_clean::take_lock`), so a prune and a clean never run together.
fn prune_lock(s: &Setup) -> Result<crate::wait_lock::WaitLock, String> {
    let dt = s.targets()?;
    // Before the lock and the stamp: a test's prune would keep the real one from starting for six hours.
    crate::safe_remove::only_a_tests_own(&dt.join(crate::disk::config::INDEX_FILE))?;
    let dir = crate::disk::self_clean::lock_dir_of(&dt.join(crate::disk::config::INDEX_FILE));
    crate::disk::self_clean::take_lock(&dir).map_err(|e| match e {
        crate::wait_lock::LockError::Held { pid, .. } => format!("another prune or clean holds the lock (pid {pid})"),
        crate::wait_lock::LockError::NotKnown(why) => crate::wait_lock::held_unread(&why),
        crate::wait_lock::LockError::Io(e) => format!("the lock cannot be taken: {e}"),
    })
}

/// Starts the detached prune (see [`schedule`]) from `root`, its output in its own log (overwritten by the next prune).
#[cfg(unix)]
fn start_prune(s: &Setup, root: &Path) -> Result<u32, String> {
    let dt = s.targets()?;
    let log = dt.join(schedule::LOG_FILE);
    let out = std::fs::File::create(&log).map_err(|e| format!("the log {} cannot be written: {e}", log.display()))?;
    let err = out.try_clone().map_err(|e| format!("the log cannot be shared: {e}"))?;
    let exe = crate::tool_cache::self_exe().map_err(|e| format!("this program's own path is unknown: {e}"))?;
    let mut cmd = schedule::prune_command(&exe, root);
    cmd.stdin(std::process::Stdio::null()).stdout(out).stderr(err);
    crate::disk::self_clean::start_detached(&mut cmd).map(|c| c.id())
}

#[cfg(not(unix))]
fn start_prune(_: &Setup, _: &Path) -> Result<u32, String> {
    Err("the scheduled prune runs on Unix only".to_string())
}

/// The first heavy `./dev` step of a process on a developer machine: one read-only check, beside the disk self-clean. Skipped in CI
/// (the `build-folder` action runs the check there) and under tests, like the clean. Prints only what needs a person, to standard
/// error. It reads `df`, the load and the memory and never prunes inline: at the emergency level the prune is started detached
/// (`health check --scheduled`, nice 10, one at a time under the clean's lock) and this step goes on at once.
pub fn on_heavy_step(root: &Path, env: &HashMap<String, String>) -> Option<Outcome> {
    static ASKED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
    if ASKED.set(()).is_err() {
        return None;
    }
    let test_run = crate::ci_server::under_test(&|k: &str| env.get(k).cloned());
    let (o, said) = on_heavy_step_as(root, env, test_run)?;
    for l in said {
        eprintln!("{l}");
    }
    Some(o)
}

/// [`on_heavy_step`] with "is this a test run" given; the lines it says.
fn on_heavy_step_as(root: &Path, env: &HashMap<String, String>, test_run: bool) -> Option<(Outcome, Vec<String>)> {
    let get = |k: &str| env.get(k).cloned();
    if crate::disk::self_clean::skip_reason(&get, test_run).is_some() {
        return None;
    }
    let s = setup(env.clone(), root, None);
    // Sizes nothing: the detached prune does the measuring, and this step goes on at once.
    let o = check_here(&s, false, false, None);
    let mut said = lines(&o, false);
    let emergency = o
        .findings
        .iter()
        .any(|f| f.item == judge::Item::Disk && f.level == judge::Level::Emergency);
    if emergency {
        said.push(prune_beside(&s, root));
    }
    Some((o, said))
}

/// Starts the prune at the emergency level when it is due, nobody else has the lock and this is main's tool; what happened.
fn prune_beside(s: &Setup, root: &Path) -> String {
    let full = "the disk is at the emergency level";
    let not = |why: &dyn std::fmt::Display| format!("::warning::health: {full}; the prune is not started: {why}.");
    let index = match s.targets() {
        Ok(dt) => dt.join(crate::disk::config::INDEX_FILE),
        Err(why) => return not(&why),
    };
    if let Err(why) = schedule::due(crate::worktree::note::now_secs(), &index) {
        return format!("health: {full}; no new prune is started ({why}).");
    }
    match crate::disk::self_clean::lock_is_free(&crate::disk::self_clean::lock_dir_of(&index)) {
        Ok(true) => {}
        Ok(false) => return format!("health: {full}; a prune or clean is already running."),
        Err(why) => return not(&why),
    }
    if let Err(why) = crate::disk::self_clean::landed(root) {
        return not(&why);
    }
    match start_prune(s, root) {
        Ok(pid) => format!("health: {full}: pruning the oldest build output in the background (pid {pid}, nice 10)."),
        Err(e) => format!("::warning::health: the prune could not be started ({e}). Next: run `./dev health check` by hand."),
    }
}
