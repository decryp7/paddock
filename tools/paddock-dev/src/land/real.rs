// ci-runs-reader: ./dev land waits on a run still going, reads a finished run's conclusion and failed jobs (rerun once on infra); its verdict is the one landing reader (verdict_landing_at)
//! The real world of `./dev land` ([`super::Ports`]): git in the invoking checkout and in a landing worktree of its own, the Gitea API
//! through the one landing reader, and the tool's own commands. No decision lives here; they are in the parent module.
//!
//! Which binary runs what (user decisions 758 and 766 a): what touches shared state runs with main's tool: the push check with MAIN's
//! built tool binary (`<tool cache>/bin/<hash of origin/main's tool inputs>/paddock-dev-*`), never the branch's own `./dev`, and the
//! worktree, dispatch, wait, fix-item and clean-up commands with this tool itself (the integrator starts `./dev land` from a checkout of
//! main). What reads the merged tree's own registers runs with the MERGED TREE's tool, built or fetched through that tree's own `./dev`
//! wrapper (`./dev --print-binary`): the self-check rows of the push check (`--tree-tool`: the gate register and the goldens, the check
//! lists among them), rule 54 (its plan and its run) and `landing-held`. Main's tool judges the CI run and opens no register of the tree for
//! it (run 11771: the branch had deleted one, and a green run was "not measured"); main's shared state is read from `origin/main`, by
//! commit. Both must say yes: the tree's tool can only add a no. Each step's end event names the tools it ran with their hashes
//! ([`Ports::take_tools`]). The sccache server is never stopped or restarted here (user decision 723).
//! Every child's whole output goes to a kept log file of its step under `<state>/land/<run id>/`, which the step's events name.

use super::slot;
use super::{
    CiState, Faults, Front, Gates, Held, Merge, NoRun, Numbering, Ports, RecordStart, Released, Rule54, RunWait, Until, preflight,
};
use crate::ci_runs::client::{Client, RunInfo};
use crate::ci_runs::nightly_hold::{Change, Hold, Nightly, Unread};
use crate::ci_runs::{rule54, verdict};
use crate::ci_tool::build_limits;
use crate::git_ask;
use crate::input_hash;
use crate::roadmap::Cleared;
use crate::wait::CurlHttp;
use crate::worktree::git::Repo;
use paddock_cli::Exit;
use paddock_env::{There, there};
use paddock_proc::waiting_lock::{LockWait, NamedLock};
use paddock_proc::{Limits, Outcome as ProcOutcome, RunError, Sink, Waited, run_waited};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The lock file, in the repository's common git dir, that the fetch and the remote read of the numbers take turns on.
pub const REMOTE_LOCK: &str = "paddock-land-remote.lock";

/// The most bytes of a step's log read back for its error line.
const TAIL: usize = 64 * 1024;

/// The real ports.
pub struct Real {
    /// The invoking checkout.
    pub root: PathBuf,
    /// The bound of each long step (a wait, a dispatch, rule 54, a push whose hook runs the due rows).
    pub max: Duration,
    /// Where each step's log goes.
    pub logs: PathBuf,
    /// The Gitea server and repository.
    pub server: String,
    /// The repository.
    pub repo: String,
    /// This tool's binary, for its own commands.
    pub tool: PathBuf,
    /// The folder where this machine has `run` installed, if it has it; `None`: not known.
    front: Option<PathBuf>,
    /// The landing worktree of the branch being landed.
    worktree: Option<PathBuf>,
    /// Main as the last [`Ports::fetch`] found it: what the branch is made ready for when its run is dispatched.
    on_main: Option<String>,
    seq: u32,
    /// The log of the last child, named in its error.
    last_log: Option<PathBuf>,
    /// The tools the steps ran since the last [`Ports::take_tools`].
    tools_used: Vec<String>,
    /// How long a step waits for the repository's remote lock ([`Real::remote_lock`]) before it stops with the holder's file named.
    pub lock_wait: Option<Duration>,
    /// The landing slot this world holds, until it ends (the lock is its field's).
    slot: Option<slot::Slot>,
    /// Notices for the events file ([`Ports::take_notes`]).
    notes: Vec<String>,
    /// The merged tree's own tool: the landing worktree's head it was resolved for, its binary and its embedded hash.
    tree: Option<(String, PathBuf, String)>,
    /// No line on the console for a step ([`Real::quietly`]).
    quiet: bool,
    /// Where a warning of a long step goes while the step runs: this console.
    console: fn(&str),
    /// The second look at a run that the wait told is red: a run is stopped for the answer.
    second_look: fn(&Real, u64) -> Result<Option<crate::ci_runs::first_red::Red>, String>,
}

/// A child's end: its exit code (`None` when we ended it, with the reason in `ended`) and its log.
struct Ran {
    code: Option<i32>,
    ended: String,
    log: PathBuf,
}

impl Ran {
    /// All that it printed, to decide on: an error when it was ended before its end or its log cannot be read.
    fn whole(&self) -> Result<String, String> {
        if self.code.is_none() {
            return Err(format!(
                "what it printed is not all there, it was ended first (log {})",
                self.log.display()
            ));
        }
        std::fs::read(&self.log)
            .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
            .map_err(|e| format!("what it printed cannot be read: {}: {e}", self.log.display()))
    }

    /// How the step `name` ended. `Err` only when it never started.
    fn of(name: &str, waited: Result<Waited, RunError>, log: PathBuf) -> Result<Ran, String> {
        let (code, ended) = match waited {
            Ok(waited) => (
                match waited.outcome {
                    ProcOutcome::Exited(s) => Some(s.code().unwrap_or(-1)),
                    ProcOutcome::TimedOut | ProcOutcome::OutputCap => None,
                },
                waited
                    .not_known
                    .unwrap_or_else(|| "was ended, because it did not get on within its limits".to_string()),
            ),
            Err(e @ RunError::Wait(..)) => (None, format!("was started, and how it ended is not known: {e}")),
            Err(e) => return Err(format!("{name} could not start: {e}")),
        };
        Ok(Ran { code, ended, log })
    }

    /// Whether a command that sends something may have sent it, although nobody can name the run: by its own exit code. One that did not come
    /// to its own end (it was ended, it crashed) has none, and nobody knows how far it came.
    fn perhaps_sent(&self) -> bool {
        matches!(
            self.code.and_then(Exit::of_code),
            None | Some(Exit::PerhapsDone | Exit::Interrupted)
        )
    }

    /// The end of what it printed, to show.
    fn shown(&self) -> String {
        match std::fs::read(&self.log) {
            Ok(bytes) => String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(TAIL)..]).into_owned(),
            Err(e) => format!("(what it printed cannot be read: {e})"),
        }
    }

    /// The `::error::` lines of its output, else its last non-empty line, with the log's path.
    fn why(&self, what: &str) -> String {
        let text = self.shown();
        let errors: Vec<&str> = text.lines().filter(|l| l.contains("::error::")).collect();
        let line = if errors.is_empty() {
            text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").to_string()
        } else {
            errors.join(" | ")
        };
        let ended = match self.code {
            Some(c) => format!("ended exit {c}"),
            None => self.ended.clone(),
        };
        format!("{what} {ended}: {} (log {})", line.trim(), self.log.display())
    }
}

/// The arguments of `./dev land`'s push check: the fast rows (`--set land`, decision 788 b) with the merged tree's own tool for the
/// self-check rows (decision 766 a). A pure function so
/// a test sees the row set.
pub fn push_check_args(tree_tool: &str) -> Vec<String> {
    ["check", "--pre-push", "--set", "land", "--tree-tool", tree_tool]
        .map(String::from)
        .into()
}

/// The answer of [`Ports::merges_cleared`] outside a landing, for the roadmap.
///
/// # Errors
/// Git could not say it.
pub fn merges_cleared(repo: &Repo, asked: Cleared<'_>) -> Result<bool, String> {
    let logs = tempfile::tempdir().map_err(|e| format!("no place for the logs: {e}"))?;
    let tool = crate::tool_cache::self_exe().map_err(|e| format!("this tool cannot name its own binary: {e}"))?;
    let names = (String::new(), String::new());
    Real::new(repo.primary.clone(), Duration::MAX, logs.path().to_path_buf(), names, tool, None)
        .quietly()
        .merges_cleared(asked.at, asked.cleared, asked.main, asked.branch)
}

/// The two parents of `head` in the one line `git rev-list --parents -n 1 <head>` prints (`<head> <parent> <parent>`); `None` for a commit
/// with any other number of parents.
fn merge_parents<'a>(line: &'a str, head: &str) -> Option<(&'a str, &'a str)> {
    let mut words = line.split_whitespace();
    if !words.next().is_some_and(|h| h == head) {
        return None;
    }
    let (a, b) = (words.next()?, words.next()?);
    words.next().is_none().then_some((a, b))
}

/// The spec of `land`'s own merge of main (`main` is main's full commit) into `branch`: the one place its subject and trailers are
/// built, read by [`LandWorld::merge_main`] to make the merge and by [`is_lands_merge_message`] to know it again (ER-22).
fn lands_merge_spec<'a>(branch: &str, main: &'a str) -> crate::merge_check::tool_merge::Spec<'a> {
    crate::merge_check::tool_merge::Spec {
        what: "land",
        subject: format!("Merge origin/main ({}) into {branch}", &main[..9.min(main.len())]),
        member: "origin/main",
        member_sha: main,
        relands: &[],
        known: Vec::new(),
        extra: Vec::new(),
    }
}

/// Whether a commit message carries a marker that makes CI skip the commit (`[skip ci]`, `[ci skip]`, `[no ci]`, `[skip actions]`,
/// `[actions skip]`, in any letter case: the list of `conformance/ci/request-tag.mjs`).
fn has_ci_skip_marker(text: &str) -> bool {
    let lower = text.to_lowercase();
    ["[skip ci]", "[ci skip]", "[no ci]", "[skip actions]", "[actions skip]"]
        .iter()
        .any(|m| lower.contains(m))
}

/// Whether `message` is exactly the one `land`'s own merge of main writes for `branch`: the message `merge_main` builds from the same
/// spec (`main_parent` is main's full commit) with `answers` as the lines the merge check regenerated for that merge (`answer_lines`, the
/// one owner of them: `Reverted:` and the `Hunks-dropped:` lines carried from the member's own commits), byte for byte. Any other text,
/// trailer (in any letter case), `Co-Authored-By` or CI skip marker, in the message or in an answer, makes it a different message.
pub fn is_lands_merge_message(message: &str, branch: &str, main_parent: &str, answers: &[String]) -> bool {
    if main_parent.len() < 9 || has_ci_skip_marker(message) || answers.iter().any(|l| has_ci_skip_marker(l)) {
        return false;
    }
    let spec = lands_merge_spec(branch, main_parent);
    let mut lines = spec.lines();
    lines.extend(answers.iter().cloned());
    message.trim_end() == spec.message(&lines).trim_end()
}

/// What a passing slim push check says for its step's end event: the rows it left to the landing CI run (the `skip` lines of its table
/// whose reason starts with [`crate::pre_push::skip::LANDING_CI_PREFIX`]) and its own summary line. Never "passed" for a left-out row (ER-33).
pub fn push_check_detail(log: &str) -> String {
    let prefix = crate::pre_push::skip::LANDING_CI_PREFIX;
    let left: Vec<&str> = log
        .lines()
        .filter_map(|l| l.strip_prefix("skip "))
        .filter_map(|rest| {
            let rest = rest.trim_start();
            let (id, reason) = rest.split_once("  ")?;
            reason.trim_start().starts_with(prefix).then_some(id.trim())
        })
        .collect();
    let summary = log
        .lines()
        .rev()
        .find(|l| l.starts_with("pre-push:") && l.contains(" passed, "))
        .map_or("the fast rows passed", |l| l.trim_start_matches("pre-push:").trim());
    if left.is_empty() {
        format!("{summary}; no host-test row was due")
    } else {
        format!(
            "{summary}; SKIPPED here, left to the landing CI run (ER-8, not passed): {}",
            left.join(", ")
        )
    }
}

/// The run a successful `ci dispatch` printed (its last `run <id>` line).
fn run_of(ran: &Ran, what: &str) -> Result<u64, NoRun> {
    let no = || NoRun {
        why: ran.why(what),
        perhaps_sent: ran.perhaps_sent(),
    };
    if ran.code != Some(0) {
        return Err(no());
    }
    let run = |l: &str| l.trim().strip_prefix("run ").and_then(|n| n.trim().parse::<u64>().ok());
    let text = ran.whole().map_err(|why| NoRun { why, perhaps_sent: true })?;
    // It ended well, so it was sent.
    text.lines().rev().find_map(run).ok_or_else(|| NoRun {
        perhaps_sent: true,
        ..no()
    })
}

/// How long a step may take.
#[derive(Clone, Copy)]
enum Time {
    /// These limits.
    Limits(Limits),
    /// It waits on the server and is told this `--max`. It ends itself with its reason; its warnings are shown at once.
    Told(Duration),
}

impl From<Limits> for Time {
    fn from(limits: Limits) -> Time {
        Time::Limits(limits)
    }
}

impl Time {
    fn limits(self) -> Limits {
        match self {
            Time::Limits(limits) => limits,
            // clock: matter — the command's own `--max`, and time for it to say so
            Time::Told(max) => Limits::new(max.saturating_add(Duration::from_secs(600))),
        }
    }

    /// The `--max` that the command itself gets, so that it always is the first of the two to end.
    fn told(self) -> Vec<String> {
        match self {
            Time::Limits(_) => Vec::new(),
            Time::Told(max) => vec!["--max".into(), crate::wait::fmt_duration(max)],
        }
    }
}

/// Runs `run`, whose output goes to `log`, and shows each warning in it on this console at once: such a step can take hours.
fn warned_of<T>(log: &Path, say: &(dyn Fn(&str) + Sync), run: impl FnOnce() -> T) -> T {
    use std::io::Read as _;
    let (ended, wait) = std::sync::mpsc::channel::<()>();
    std::thread::scope(|s| {
        s.spawn(move || {
            let (mut seen, mut file) = (super::Warnings::default(), None);
            loop {
                // An error of this channel is its end.
                // clock: matter — how often the log is read; it ends nothing
                let last = wait.recv_timeout(Duration::from_secs(1)) != Err(std::sync::mpsc::RecvTimeoutError::Timeout);
                if file.is_none() {
                    // conformance: dropped-error — the step makes the file; who reads the whole log afterwards says what is wrong with it
                    file = std::fs::File::open(log).ok();
                }
                let mut more = Vec::new();
                if let Some(Err(e)) = file.as_mut().map(|f| f.read_to_end(&mut more)) {
                    say(&format!(
                        "::warning::{} cannot be read, so its warnings are not shown here: {e}",
                        log.display()
                    ));
                    return;
                }
                for line in seen.in_piece(&String::from_utf8_lossy(&more)) {
                    say(&line);
                }
                if last {
                    return;
                }
            }
        });
        let out = run();
        drop(ended);
        out
    })
}

/// The arguments of `ci fix-items` for a landing: the note outside every worktree (`--note`), never docs/lessons.md of the landing's
/// checkout, which a landing leaves clean. A pure function so a test sees them.
pub fn fix_items_args(head: &str, run: u64, root: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = ["ci", "fix-items", "--workflow", "ci.yml", "--sha", head, "--run", &run.to_string()]
        .iter()
        .map(|a| a.to_string())
        .collect();
    if let Some(root) = root {
        args.extend(["--root".to_string(), root.to_string()]);
    }
    args.push("--note".to_string());
    args
}

/// The slug a branch name gives in a folder or ref name (`ci/one-command-land` -> `ci-one-command-land`), as the throwaway refs make it.
pub fn slug(branch: &str) -> String {
    branch
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || "_-".contains(c) { c } else { '-' })
        .collect()
}

/// The remote refs a landed `branch` leaves, from `git ls-remote --heads` lines: the branch, its trial and its rule 54
/// throwaways. Listed for the user's delete script; this tool never deletes a ref.
pub fn leftover_refs(ls_remote: &str, branch: &str) -> Vec<String> {
    let exact = [format!("refs/heads/{branch}"), format!("refs/heads/trial/{branch}")];
    // `throwaway/rule54-<slug>-<the tip's 9 hex digits>-<apps>` ([`crate::ci_runs::rule54::throwaway_ref`]): the digits tell this branch's
    // throwaways from those of a branch whose name only starts with this one.
    let throwaway = format!(
        "refs/heads/{}{}-",
        crate::ci_runs::dispatch::RULE54_PREFIX,
        slug(branch).trim_matches('-')
    );
    let is_throwaway = |r: &str| {
        r.strip_prefix(throwaway.as_str())
            .is_some_and(|rest| rest.len() > 10 && rest.as_bytes()[..9].iter().all(u8::is_ascii_hexdigit) && rest.as_bytes()[9] == b'-')
    };
    let mut out: Vec<String> = ls_remote
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .filter(|r| exact.iter().any(|e| e == r) || is_throwaway(r))
        .map(str::to_string)
        .collect();
    out.sort();
    out.dedup();
    out
}

/// What `ci landing-held`'s exit says (0 may land, 5 refused, 6 not held; anything else, a timeout included, is not held: ER-33).
pub fn held_of(code: Option<i32>, why: String) -> Held {
    match code {
        Some(0) => Held::Landable,
        Some(5) => Held::Refused(why),
        _ => Held::NotHeld(why),
    }
}

/// The gates rule 54 runs with (decided before it starts): off only when it builds something and the counting run tested every app it
/// builds, the reading `landing-held` holds a gates-off record by ([`crate::ci_runs::rule54::landing_state`], decision 382); otherwise on.
pub fn gates_for(targets: &[String], tested: &std::collections::BTreeSet<String>) -> Gates {
    if !targets.is_empty() && targets.iter().all(|t| tested.contains(t)) {
        Gates::Off
    } else {
        Gates::On
    }
}

/// The apps a `ci rule54 --dry-run --json` answer would dispatch (its `apps` with a workflow and no `skipped` verdict).
pub fn rule54_targets(json: &serde_json::Value) -> Result<Vec<String>, String> {
    let apps = json["apps"].as_array().ok_or("the rule 54 plan has no `apps` list")?;
    Ok(apps
        .iter()
        .filter(|a| a["workflow"].is_string() && a["verdict"] != "skipped")
        .filter_map(|a| a["app"].as_str().map(str::to_string))
        .collect())
}

impl Real {
    /// The real ports over the checkout at `root`, the step logs under `logs`.
    /// `front` is the usual folder of the installed `run` ([`paddock_run::front::in_home`]), `None` where the home folder is not known.
    pub fn new(
        root: PathBuf,
        max: Duration,
        logs: PathBuf,
        (server, repo): (String, String),
        tool: PathBuf,
        front: Option<PathBuf>,
    ) -> Real {
        Real {
            root,
            max,
            logs,
            server,
            repo,
            tool,
            front,
            worktree: None,
            on_main: None,
            slot: None,
            notes: Vec::new(),
            seq: 0,
            last_log: None,
            tools_used: Vec::new(),
            lock_wait: None,
            tree: None,
            quiet: false,
            console: |line| eprintln!("land: {line}"),
            second_look: Real::first_red,
        }
    }

    /// The same ports without a line on the console for every step: for a question asked outside a landing.
    #[must_use]
    pub fn quietly(mut self) -> Real {
        self.quiet = true;
        self
    }

    /// The call that starts the run of this landing: it names the main that the branch was made ready for.
    fn landing_run(&self, branch: &str) -> Vec<String> {
        super::dispatch_args(branch, self.on_main.as_deref())
    }

    /// The one repository-wide lock of what reads or updates the remote's refs from this repository: the fetch of the landing thread and
    /// the remote read of the numbering in the preparation thread (and any other landing of this repository) take turns, so neither is
    /// refused with "cannot lock ref" by the other's ref update. Held for the whole step.
    fn remote_lock(&mut self) -> Result<NamedLock, String> {
        let root = self.root.clone();
        let common = self.git_ok(
            "git-common-dir",
            &root,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )?;
        let path = PathBuf::from(common).join(REMOTE_LOCK);
        let started = std::time::Instant::now();
        let held = LockWait::new(&path, "./dev land, a read of the remote")
            .at_most(self.lock_wait)
            .take(&mut |line| eprintln!("land: {line}"))
            .map_err(|e| e.to_string())?;
        eprintln!(
            "land: holding the remote lock {} (waited {} ms)",
            path.display(),
            started.elapsed().as_millis()
        );
        Ok(held)
    }

    /// Puts the landing worktree back after `why`, so the next landing finds it clean. The answer is `why`, and what stayed if that failed too.
    fn put_back(&mut self, step: &str, wt: &Path, why: String) -> String {
        match self.git_ok(step, wt, &["reset", "--hard", "HEAD"]) {
            Ok(_) => why,
            Err(e) => format!("{why}; the landing worktree {} could not be put back either: {e}", wt.display()),
        }
    }

    /// Tells the slot a commit was made in it (the merge of main, the numbering, the growth release), so its next use knows it for land's own.
    fn note_commit(&mut self) {
        if let Some(s) = self.slot.as_mut() {
            s.note_head();
        }
    }

    fn wt(&self) -> Result<&Path, String> {
        self.worktree
            .as_deref()
            .ok_or_else(|| "no landing worktree yet (prepare did not run)".to_string())
    }

    /// The bound that whoever started this landing gave it.
    fn at_most(&self) -> Limits {
        // clock: matter — the caller's own `--max`
        Limits::new(self.max)
    }

    /// Runs `program args` in `cwd`, its whole output into the next step log, within `limits`. Prompts are off (a fetch or push never
    /// waits on a password prompt); the environment is the caller's, so `GITEA_TOKEN` reaches the tool's own commands and never a
    /// command line.
    fn child(&mut self, name: &str, program: &Path, args: &[&str], cwd: &Path, time: impl Into<Time>) -> Result<Ran, String> {
        let time = time.into();
        let limits = time.limits();
        let mut args: Vec<String> = args.iter().map(ToString::to_string).collect();
        args.extend(time.told());
        self.seq += 1;
        std::fs::create_dir_all(&self.logs).map_err(|e| format!("{}: {e}", self.logs.display()))?;
        let log = self.logs.join(format!("{:02}-{name}.log", self.seq));
        // git through the one builder that clears a hook's GIT_DIR and the like (crate::git_env); every other program through paddock-proc.
        let mut cmd = if program == Path::new("git") {
            crate::git_env::git()
        } else {
            paddock_proc::command(program)
        };
        cmd.args(&args)
            .current_dir(cwd)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GCM_INTERACTIVE", "never");
        // What it starts belongs to this landing: the local logs of the push check's rows carry the id, and `runs log` finds them by it.
        if let Some(id) = self.logs.file_name() {
            cmd.env(paddock_run::programs::RUN_ID_VAR, id);
        }
        if !self.quiet {
            let end = match limits.timeout {
                Duration::MAX => "as long as it gets on".to_string(),
                most => format!("at most {}", crate::wait::fmt_duration(most)),
            };
            eprintln!(
                "land: {} {} (in {}, {}; log {})",
                program.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                args.join(" "),
                cwd.display(),
                end,
                log.display()
            );
        }
        let run = || run_waited(cmd, limits, Sink::File(log.clone()));
        let waited = match time {
            Time::Told(_) => warned_of(&log, &self.console, run),
            Time::Limits(_) => run(),
        };
        let ran = Ran::of(name, waited, log)?;
        self.last_log = Some(ran.log.clone());
        Ok(ran)
    }

    fn git(&mut self, name: &str, cwd: &Path, args: &[&str], limits: Limits) -> Result<Ran, String> {
        self.child(name, Path::new("git"), args, cwd, limits)
    }

    /// A git call that must succeed: its standard output and error, trimmed.
    fn git_ok(&mut self, name: &str, cwd: &Path, args: &[&str]) -> Result<String, String> {
        let ran = self.git(name, cwd, args, build_limits())?;
        if ran.code == Some(0) {
            Ok(ran.whole()?.trim().to_string())
        } else {
            Err(ran.why(&format!("git {}", args.join(" "))))
        }
    }

    /// Pushes the commit `head` to `reference`; `(name, what)` are the step's log and its name in a message. When the push fails, the server
    /// says whether it has the commit all the same.
    fn push(&mut self, (name, what): (&str, &str), wt: &Path, head: &str, reference: &str) -> Result<(), String> {
        let ran = self.git(name, wt, &["push", "origin", &format!("{head}:{reference}")], self.at_most())?;
        if ran.code == Some(0) {
            return Ok(());
        }
        let has = self.git_ok(&format!("{name}-asked"), wt, &["ls-remote", "origin", reference]);
        crate::git::push_settled(&ran.why(what), reference, head, has)
    }

    fn own(&mut self, name: &str, cwd: &Path, args: &[&str], time: impl Into<Time>) -> Result<Ran, String> {
        let tool = self.tool.clone();
        self.used(format!(
            "this run's own tool (main's) {} ({})",
            input_hash::EMBEDDED.unwrap_or("of unknown hash"),
            tool.display()
        ));
        self.child(name, &tool, args, cwd, time)
    }

    fn used(&mut self, what: String) {
        if !self.tools_used.contains(&what) {
            eprintln!("land: with {what}");
            self.tools_used.push(what);
        }
    }

    /// The merged tree's own tool (decision 766 a): built or fetched through the landing worktree's own `./dev` wrapper
    /// (`./dev --print-binary`, which builds the binary for that tree's tool inputs when the cache lacks it), once per head.
    fn tree_tool(&mut self) -> Result<PathBuf, String> {
        let wt = self.wt()?.to_path_buf();
        let head = self.git_ok("tree-head", &wt, &["rev-parse", "HEAD"])?;
        if let Some((h, bin, hash)) = self.tree.clone()
            && h == head
        {
            self.used(format!("the merged tree's tool {hash} ({})", bin.display()));
            return Ok(bin);
        }
        let ran = self.child("tree-tool", &wt.join("dev"), &["--print-binary"], &wt, self.at_most())?;
        if ran.code != Some(0) {
            return Err(ran.why("./dev --print-binary in the landing worktree (the merged tree's tool)"));
        }
        let text = ran.whole()?;
        let bin = text
            .lines()
            .rev()
            .map(str::trim)
            // A program that cannot be looked at could not be run either.
            .find(|l| !l.is_empty() && matches!(there(Path::new(l).metadata()), There::Yes(m) if m.is_file()))
            .map(PathBuf::from)
            .ok_or_else(|| ran.why("./dev --print-binary named no binary"))?;
        let said = self.child("tree-tool-hash", &bin, &["self", "hash"], &wt, build_limits())?;
        let hash = said
            .whole()?
            .lines()
            .find_map(|l| l.trim().strip_prefix("embedded ").map(|h| h.trim().to_string()))
            .ok_or_else(|| said.why("self hash of the merged tree's tool (no `embedded` line)"))?;
        self.tree = Some((head, bin.clone(), hash.clone()));
        self.used(format!("the merged tree's tool {hash} ({})", bin.display()));
        Ok(bin)
    }

    /// What the newest `night` says to the landing of `head`.
    fn held_by(&mut self, night: Result<Option<Nightly>, Unread>, main: &str, head: &str) -> Held {
        match crate::ci_runs::nightly_hold_of(
            night,
            &self.root,
            Some(&Change {
                main,
                head: if head.is_empty() { head } else { main },
            }),
        ) {
            Hold::Clear(seen) => {
                self.notes.push(format!("nightly hold: {seen}"));
                Held::Landable
            }
            hold @ Hold::Held { .. } => Held::Refused(hold.line()),
            hold @ Hold::NotMeasured(_) => Held::NotHeld(hold.line()),
        }
    }

    /// Runs the merged tree's own tool (decision 766 a).
    fn tree_run(&mut self, name: &str, cwd: &Path, args: &[&str], time: impl Into<Time>) -> Result<Ran, String> {
        let bin = self.tree_tool()?;
        self.child(name, &bin, args, cwd, time)
    }

    fn rev(&mut self, rev: &str) -> Result<String, String> {
        let root = self.root.clone();
        self.asked("rev-parse", &root, |run| git_ask::known_commit(run, rev))
    }

    /// Asks one of the questions of [`git_ask`] in the checkout at `cwd`; `name` is the step's log.
    fn asked<T>(&mut self, name: &str, cwd: &Path, question: impl FnOnce(&mut git_ask::Run<'_>) -> Result<T, String>) -> Result<T, String> {
        question(&mut |args: &[&str]| {
            let ran = self.git(name, cwd, args, build_limits())?;
            // The log holds both streams, and each answer is one line: a warning of git stands before it.
            let out = ran.whole()?.lines().last().unwrap_or_default().to_string();
            Ok(git_ask::Said {
                code: ran.code,
                out,
                err: ran.shown(),
            })
        })
    }

    /// The tree of the commit `head`.
    fn tree(&mut self, head: &str) -> Result<String, String> {
        let root = self.root.clone();
        self.asked("head-tree", &root, |run| git_ask::id(run, &format!("{head}^{{tree}}")))?
            .ok_or_else(|| format!("this clone has no commit {head}"))
    }

    fn client_token(&self) -> Result<String, String> {
        crate::ci_runs::token().map_err(|e| e.text().to_string())
    }

    /// The first real red of `run` as the server shows it now; `None`: there is none, or the run has ended (its verdict is read then).
    fn first_red(&self, run: u64) -> Result<Option<crate::ci_runs::first_red::Red>, String> {
        let token = self.client_token()?;
        let mut http = CurlHttp;
        let mut client = Client::new(&mut http, &self.server, &self.repo, &token);
        let info = client.run(run)?.ok_or_else(|| format!("the server has no run {run}"))?;
        if info.finished() {
            return Ok(None);
        }
        let touched = |client: &mut Client, run: &RunInfo| crate::ci_runs::first_red::trial_touched(&self.root, client, run);
        let look = crate::ci_runs::first_red::Watch::default().look(&mut client, &info, &touched);
        for note in &look.notes {
            eprintln!("land: {note}");
        }
        Ok(look.red)
    }

    /// MAIN's tool binary: the cached build of `origin/main`'s tool inputs (this binary when it is that build), recorded with its hash.
    /// `Err` names the next step.
    fn main_tool(&mut self) -> Result<PathBuf, String> {
        let (path, hash) = crate::tool_cache::of_main(&self.root)?;
        self.used(format!("main's tool {hash} ({})", path.display()));
        Ok(path)
    }

    /// The worktree root, through the worktree tool's own resolver (`paddock.worktreeRoot`, then its setting).
    fn worktree_root(&mut self) -> Result<PathBuf, String> {
        let repo = crate::worktree::git::Repo::discover(&self.root).map_err(|e| format!("the repository cannot be found: {e}"))?;
        crate::worktree::ops::resolve_root(
            crate::kept_names::For::Kept(crate::kept_names::Kept::LandSlotBuilds),
            &repo,
            None,
            &crate::process_env::var,
        )
        .map_err(|e| e.text().to_string())
    }
}

/// How long a landing waits for the warnings of its run: 0.2 to 1.7 s were measured (five runs of 1 to 20 jobs, 2026-12-23).
const WARNINGS_MOST: Duration = Duration::from_secs(20);

/// What a landing says of the warnings of its run. It is a text whatever happened: a summary that cannot be made stops no landing.
fn warnings_shown(run: u64, said: Result<String, String>) -> String {
    match said {
        Ok(text) => text.trim_end().into(),
        Err(why) => format!("land: not measured: the warnings of run {run} cannot be shown: {why}"),
    }
}

/// How CI stands at the commit `head`: the runs of it are asked for at the server, `root` is the tree whose registers judge them.
fn ci_state_at(client: &mut Client, head: &str, root: &Path) -> CiState {
    // A run of the head still going is waited on, never dispatched again.
    let page = match client.runs_page_where(1, &format!("head_sha={head}")) {
        Ok(p) => p,
        Err(e) => return CiState::NotMeasured(format!("the runs of {head} could not be listed: {e}")),
    };
    let mut runs: Vec<&RunInfo> = page.runs.iter().filter(|r| r.workflow() == "ci.yml").collect();
    runs.sort_by_key(|r| std::cmp::Reverse(r.id));
    if let Some(r) = runs.iter().find(|r| r.status != "completed") {
        return CiState::Running { run: r.id };
    }
    let (why, may_start) = match verdict::verdict_landing_at(client, "ci.yml", head, root) {
        verdict::Verdict::Green { run } | verdict::Verdict::GreenWithFixItems { run, .. } => return CiState::Green { run },
        verdict::Verdict::Red { run: Some(run), reason } => return CiState::Red { run, reason },
        verdict::Verdict::Red { run: None, reason } => (reason, true),
        verdict::Verdict::NotMeasured(why) => (why, !runs.iter().any(|r| r.conclusion != "cancelled")),
    };
    // A run that was stopped at its first real red is a red of this commit. Else the test could pass at the next try, and nobody would hear of it.
    for run in runs.iter().filter(|r| r.conclusion == "cancelled") {
        // per-item: no bulk call gives the jobs of several runs, and a commit has few stopped ones
        match crate::ci_runs::first_red::shown(client, run) {
            Err(why) => return CiState::NotMeasured(format!("what the stopped run {} had shown is not known: {why}", run.id)),
            Ok(look) => {
                for note in &look.notes {
                    eprintln!("land: {note}");
                }
                if let Some(red) = look.red {
                    return CiState::Red {
                        run: run.id,
                        reason: format!("{}; the run was stopped after that", red.line()),
                    };
                }
            }
        }
    }
    if may_start {
        CiState::NoRun(why)
    } else {
        CiState::NotMeasured(why)
    }
}

/// Why the red run `read` failed; `page` is its page on the server. A job that is really red speaks first. One of which nobody can tell (no log,
/// or whether its runner was lost) makes the whole answer "not known": such a run is neither a red to repair nor one to run again.
fn faults_of(read: &rule54::RunRead, page: &str) -> Faults {
    if let Some(j) = read.failed.iter().find(|j| j.fault == rule54::Fault::Real) {
        return Faults::Real {
            job: j.name.clone(),
            error: j.error.clone(),
            url: format!("{page} (job {})", j.id),
        };
    }
    if let Some(j) = read.failed.iter().find(|j| !j.fault.is_infra()) {
        return Faults::Unreadable(format!("job \"{}\": {} ({page} (job {}))", j.name, j.fault, j.id));
    }
    if !read.unsettled.is_empty() {
        return Faults::Unreadable(format!("jobs that did not settle: {}", read.unsettled.join(", ")));
    }
    if read.failed.is_empty() || read.unread > 0 {
        let how_many = match read.failed.len() {
            0 => "none".to_string(),
            n => format!("only {n}"),
        };
        return Faults::Unreadable(format!("run {} is red but {how_many} of its failed jobs could be read", read.run));
    }
    Faults::Infra(
        read.failed
            .iter()
            .map(|j| format!("{}: {}", j.name, j.fault.next_step().unwrap_or_else(|| "infra".into())))
            .collect(),
    )
}

impl Ports for Real {
    fn fetch(&mut self) -> Result<String, String> {
        let root = self.root.clone();
        let _remote = self.remote_lock()?;
        self.git_ok("fetch", &root, &["fetch", "--quiet", "origin"])?;
        let main = self.rev("refs/remotes/origin/main")?;
        self.on_main = Some(main.clone());
        Ok(main)
    }

    fn head(&mut self, branch: &str) -> Result<String, String> {
        let root = self.root.clone();
        self.asked("rev-parse", &root, |run| {
            git_ask::commit(run, &format!("refs/remotes/origin/{branch}"))
        })?
        .ok_or_else(|| format!("origin has no branch {branch}: push it first"))
    }

    fn holds(&mut self, head: &str, main: &str) -> Result<bool, String> {
        let root = self.root.clone();
        self.asked("is-ancestor", &root, |run| git_ask::ancestry(run, main, head))?.known()
    }

    fn merges_cleared(&mut self, head: &str, cleared: &str, main: &str, branch: &str) -> Result<bool, String> {
        let root = self.root.clone();
        let line = self.git_ok("head-parents", &root, &["rev-list", "--parents", "-n", "1", head])?;
        let Some((p1, p2)) = merge_parents(&line, head) else {
            return Ok(false);
        };
        let (cleared_parent, other) = match (p1.starts_with(cleared), p2.starts_with(cleared)) {
            (true, false) => (p1, p2),
            (false, true) => (p2, p1),
            _ => return Ok(false),
        };
        // The other parent is something main already holds (is-ancestor `other` `main`).
        if !self.holds(main, other)? {
            return Ok(false);
        }
        let message = self.git_ok("head-message", &root, &["log", "-1", "--format=%B", head])?;
        // The answers the merge check gives this merge: asked through the one entry (`tool_merge::merge`) of a commit with the same parents
        // and tree and the message before any answer, as `merge_main` asked them (an answered finding is no finding).
        let spec = lands_merge_spec(branch, other);
        let tree = self.tree(head)?;
        let mut maker = crate::merge_check::tool_merge::TreeMaker {
            git: |args: &[&str]| {
                let ran = self.git("answer-probe", &root, args, build_limits())?;
                Ok(crate::merge_check::tool_merge::Ran {
                    ok: ran.code == Some(0),
                    out: ran.whole(),
                    err: String::new(),
                })
            },
            tree,
            first: p1.to_string(),
            second: p2.to_string(),
        };
        let answers =
            match crate::merge_check::tool_merge::merge(&mut maker, &root, &spec, &crate::merge_check::answer_lines, &mut |_, _| ())? {
                crate::merge_check::tool_merge::Merged::Made { answered, .. } => answered,
                _ => return Ok(false),
            };
        if !is_lands_merge_message(&message, branch, other, &answers) {
            return Ok(false);
        }
        let merged = crate::git::Git::new(&root).merge_probe(cleared_parent, other)?;
        Ok(merged.clean && merged.tree == self.tree(head)?)
    }

    fn prepare(&mut self, branch: &str, head: &str) -> Result<(), String> {
        // A fixed slot (`land-1`, `land-2`), switched to the commit and kept (decision 788 a): its path is in the compile cache's base list and
        // its build folders stay warm. The lock is held until this world ends.
        let repo = crate::worktree::git::Repo::discover(&self.root).map_err(|e| format!("the repository cannot be found: {e}"))?;
        let root = self.worktree_root()?;
        let run = self
            .logs
            .file_name()
            .map_or_else(|| "land".to_string(), |n| n.to_string_lossy().into_owned());
        let env: std::collections::HashMap<String, String> = crate::process_env::vars().collect();
        // A second `prepare` (round 2 of the same landing) reuses the slot this world already holds: claiming another one while the first is
        // held would take a second slot, or fail with one slot (`paddock.landSlots` 1).
        if let Some(held) = self.slot.as_mut() {
            held.reuse(branch, head, &run)
                .map_err(|e| format!("the landing slot {} could not be switched to {head}: {e}", held.path().display()))?;
            self.worktree = Some(held.path().to_path_buf());
            return Ok(());
        }
        let known = |p: &Path| crate::local_sccache::started_with_base(&env, p).unwrap_or(true);
        let processes = || crate::worktree::procs::process_folders();
        let claim_env = slot::Env {
            known_to_cache: &known,
            process_folders: &processes,
            line_endings: &slot::machine_line_endings,
            dev_targets: root.parent().map(Path::to_path_buf),
        };
        match slot::claim(&repo, &root, branch, head, &run, &claim_env)? {
            slot::Claimed::Slot(held, notes) => {
                self.worktree = Some(held.path().to_path_buf());
                self.notes.extend(notes);
                self.slot = Some(*held);
                Ok(())
            }
            slot::Claimed::Busy(why) => Err(format!(
                "no landing slot is free or land's own: {}. Nothing was changed.",
                why.join("; ")
            )),
        }
    }

    fn preflight(&mut self, branches: &[String]) -> Result<Vec<preflight::Line>, String> {
        let main = self.fetch()?;
        // A branch whose head cannot be read is a `not measured` line for it alone; the others are still merged.
        let mut slots: Vec<Result<(String, String), preflight::Line>> = Vec::new();
        // per-item: one rev-parse of a ref per branch; the refs are local after the one fetch
        for b in branches {
            slots.push(
                self.head(b)
                    .map(|h| (b.clone(), h))
                    .map_err(|why| preflight::Line::NotMeasured { branch: b.clone(), why }),
            );
        }
        let queue: Vec<(String, String)> = slots.iter().filter_map(|s| s.as_ref().ok().cloned()).collect();
        let root = self.root.clone();
        let git = crate::git::Git::new(&root);
        let mut merge = |a: &str, b: &str| preflight::git_merge(&git, a, b);
        let mut measured = preflight::pairwise(&main, &queue, &mut merge).into_iter();
        // Back in queue order: the answer of each readable branch, the failure of each unreadable one.
        Ok(slots
            .into_iter()
            .filter_map(|s| match s {
                Ok(_) => measured.next(),
                Err(line) => Some(line),
            })
            .collect())
    }

    fn record_start(&mut self, branch: &str) -> Result<RecordStart, String> {
        let head = self.head(branch)?;
        let root = self.root.clone();
        let range = format!("refs/remotes/origin/main..{head}");
        let log = self.git_ok("first-commit", &root, &["log", "--reverse", "--format=%aI", &range])?;
        Ok(RecordStart {
            head,
            first_commit_at: log.lines().next().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()),
        })
    }

    fn merge_main(&mut self, branch: &str, main: &str) -> Result<Merge, String> {
        use crate::merge_check::tool_merge::{self, MergeMaker, Merged, Ran as GitRan};
        let wt = self.wt()?.to_path_buf();
        // The one entry for a tool's merge (user decision 337): its message, the branch's own `Reverted:` answers read from the merge as
        // made, and the merge drivers of `.gitattributes`. The member trailer names origin/main, as the subject did for merges by hand.
        let spec = lands_merge_spec(branch, main);
        let drivers = crate::merge_drivers::merge_prefix(&wt, crate::git::driver_exe().as_deref())?;
        let limits = self.at_most();
        let log = self.logs.join(format!("{:02}-merge-main.log", self.seq + 1));
        self.seq += 1;
        let run = |args: &[&str]| -> Result<GitRan, String> {
            let mut cmd = crate::git_env::git();
            cmd.args(args).current_dir(&wt).env("GIT_TERMINAL_PROMPT", "0");
            let out = paddock_proc::run_bounded(cmd, limits).map_err(|e| format!("git could not run: {e}"))?;
            let note = format!("$ git {}\n{}{}\n", args.join(" "), out.stdout().shown(), out.stderr().shown());
            // The answer goes back to the caller either way.
            let logged = std::fs::OpenOptions::new().create(true).append(true).open(&log).and_then(|mut f| {
                use std::io::Write;
                f.write_all(note.as_bytes())
            });
            if let Err(e) = logged {
                eprintln!("::warning::land: the log {} cannot be written: {e}", log.display());
            }
            Ok(GitRan::of(&out))
        };
        let mut maker = MergeMaker {
            drivers,
            git: run,
            member_sha: main.to_string(),
            quiet: true,
        };
        eprintln!(
            "land: merge origin/main {} into {branch} in {} (log {})",
            &main[..9.min(main.len())],
            wt.display(),
            log.display()
        );
        let merged = tool_merge::merge(&mut maker, &wt, &spec, &crate::merge_check::answer_lines, &mut |_, _| ())?;
        match merged {
            Merged::Made { head, .. } | Merged::Unchanged(head) => {
                self.note_commit();
                Ok(Merge::Made(head))
            }
            Merged::Refused(ran) => {
                let conflicted = self.git_ok("conflicts", &wt, &["diff", "--name-only", "--diff-filter=U"]);
                // The merge is undone, so the worktree is left as it was: the queue goes on past a conflict (user decision 772 b), and
                // the next landing uses this worktree again only when it is clean.
                let aborted = self.git_ok("merge-abort", &wt, &["merge", "--abort"]);
                let left = left_clean(self, &wt);
                match (conflicted, aborted, left) {
                    (_, Err(e), _) => Err(format!(
                        "git merge refused ({}) and `git merge --abort` failed: {e}; the landing worktree {} needs a look",
                        ran.err.trim(),
                        wt.display()
                    )),
                    (_, Ok(_), Err(e)) => Err(format!(
                        "the merge was aborted but the landing worktree {} is not clean: {e}",
                        wt.display()
                    )),
                    (Err(e), Ok(_), Ok(())) => Err(format!(
                        "git merge refused: {} (log {}); whether files conflict is not known: {e}",
                        ran.err.trim(),
                        log.display()
                    )),
                    (Ok(files), Ok(_), Ok(())) if files.is_empty() => {
                        Err(format!("git merge refused: {} (log {})", ran.err.trim(), log.display()))
                    }
                    (Ok(files), Ok(_), Ok(())) => Ok(Merge::Conflict(files.lines().collect::<Vec<_>>().join(", "))),
                }
            }
        }
    }

    fn tree_tool_ready(&mut self, _head: &str) -> Result<String, String> {
        let bin = self.tree_tool()?;
        let hash = self.tree.as_ref().map_or("?".to_string(), |(_, _, h)| h.clone());
        Ok(format!("tool {hash} ({})", bin.display()))
    }

    fn prerequisites_ready(&mut self, main: &str, head: &str) -> Result<String, String> {
        let wt = self.wt()?.to_path_buf();
        // The paths come from the one lister the merge check uses, in full (no tail of a log: a long change was cut silently) and with both
        // names of a rename.
        let git = crate::git::Git::new(&wt);
        let own_files = git
            .changed_paths(main, head)
            .map_err(|e| format!("the paths {head} changes against {main} could not be listed: {e}"))?;
        // What the generators the change makes due `need`, from the one register (docs/generators.toml `needs` naming ids of
        // docs/prerequisites.toml): the generators of the push check's `goldens` row. A register that cannot be read is no ready tree: not measured, never "ready".
        let unreadable =
            |why: String| format!("what the checks need could not be read: {why}. Next step: run `./dev gen check` for the cause");
        let (needs, why) = crate::generators::needs_of(&wt, &|| Ok(own_files.clone()));
        if let Some(why) = why {
            return Err(unreadable(why));
        }
        // The eager prerequisites go through main's tool, as `worktree add` makes them: the merged tree's own tool must not rewrite the
        // shared wt/.cargo/config.toml of every worktree for a branch that has not landed. Only the `--needs` of this tree go through its tool.
        let ran = self.own("prerequisites", &wt, &["worktree", "ready"], self.at_most())?;
        if ran.code != Some(0) {
            return Err(ran.why("./dev worktree ready"));
        }
        if !needs.is_empty() {
            let joined = needs.join(",");
            let ran = self.tree_run(
                "prerequisites-needs",
                &wt,
                &["worktree", "ready", "--needs", &joined],
                self.at_most(),
            )?;
            if ran.code != Some(0) {
                return Err(ran.why(&format!("./dev worktree ready --needs {joined}")));
            }
        }
        Ok(format!(
            "worktree ready (eager){}",
            if needs.is_empty() {
                String::new()
            } else {
                format!(" and --needs {}", needs.join(","))
            }
        ))
    }

    fn merges_to_check(&mut self, head: &str, main: &str) -> Result<Vec<String>, String> {
        let wt = self.wt()?.to_path_buf();
        // The one selection of the push row too: the merges of `main..head` that main does not hold, in one `git rev-list`.
        crate::merge_check::merges_not_in(&crate::git::Git::new(&wt), main, &[format!("{main}..{head}")])
    }

    fn pass_record(&mut self, head: &str, main: &str) -> Result<Option<String>, String> {
        let root = self.root.clone();
        let state = crate::git::state_dir(crate::kept_names::For::Kept(crate::kept_names::Kept::PrePushState), &root);
        let Some(reuse) = crate::pre_push::known::reusable_rows(&root, &state, head, main, crate::pre_push::known::Scope::Land) else {
            return Ok(None);
        };
        // A push judges a missing approval as a warning: only a record of the landing's own strictness stands for this check.
        if reuse.stage != Some(paddock_approvals::Stage::Landing) {
            return Ok(None);
        }
        // A record is made by one tool's rows (it does not hold the tool's hash yet): a branch whose tool inputs differ from main's, the
        // tool's folder and the shared crates it lists, gets its push check. The hash is the one `./dev self hash` reports for a commit.
        let (theirs, ours) = (self.tool_hash_at(head)?, self.tool_hash_at(main)?);
        if theirs != ours {
            return Ok(None);
        }
        Ok(Some(format!("record {}", reuse.id)))
    }

    fn merge_check(&mut self, merges: &[String]) -> Result<(), String> {
        let wt = self.wt()?.to_path_buf();
        let mut args = vec!["merge", "check"];
        args.extend(merges.iter().map(String::as_str));
        args.push("--no-generators");
        let ran = self.own("merge-check", &wt, &args, self.at_most())?;
        if ran.code == Some(0) { Ok(()) } else { Err(ran.why("merge check")) }
    }

    fn number_rules(&mut self, _branch: &str, head: &str) -> Result<Numbering, String> {
        let wt = self.wt()?.to_path_buf();
        eprintln!("land: numbering the NEW- rules of the merged tree in {}", wt.display());
        // The one function `./dev rules number` calls too: free numbers are those of this tree, origin/main and every open origin branch.
        // Its read of the remote may fetch, so it takes the repository's remote lock like the landing thread's fetch does.
        // Only when a placeholder is there to number: a tree with none reads nothing of the remote and takes no lock.
        let remote = if crate::rules_number::has_placeholder(&wt)? {
            Some(self.remote_lock()?)
        } else {
            None
        };
        let numbered = crate::rules_number::number_tree(&crate::input_hash::Real, &wt, false);
        drop(remote);
        let plan = match numbered {
            Ok((plan, _)) => plan,
            Err(e) => return Err(self.put_back("number-reset", &wt, e)),
        };
        if plan.numbered.is_empty() {
            return Ok(Numbering {
                head: head.to_string(),
                assigned: Vec::new(),
            });
        }
        let assigned: Vec<(String, u32)> = plan.numbered.iter().map(|n| (n.slug.clone(), n.number)).collect();
        let finish = |me: &mut Real| -> Result<String, String> {
            // A check whose rule field changed makes the generated lists stale: the merged tree's own tool writes them.
            let ran = me.tree_run("number-lists", &wt, &["check", "lists"], me.at_most())?;
            if ran.code != Some(0) {
                return Err(ran.why("check lists after numbering"));
            }
            me.git_ok("number-add", &wt, &["add", "--all"])?;
            let list = assigned.iter().map(|(s, n)| format!("NEW-{s} {n}")).collect::<Vec<_>>().join(", ");
            let subject = format!("chore(rules): number the new rules at landing ({list})");
            let subject: String = subject.chars().take(100).collect();
            me.git_ok("number-commit", &wt, &["commit", "-q", "-m", &subject])?;
            me.note_commit();
            me.git_ok("number-head", &wt, &["rev-parse", "HEAD"])
        };
        match finish(self) {
            Ok(h) => Ok(Numbering { head: h, assigned }),
            Err(e) => Err(self.put_back("number-reset", &wt, e)),
        }
    }

    fn taken_rule_numbers(&mut self) -> Result<std::collections::BTreeSet<u32>, String> {
        let root = self.root.clone();
        let _remote = self.remote_lock()?;
        crate::rules_number::taken_numbers(&crate::input_hash::Real, &root)
    }

    fn release_growth(&mut self, _branch: &str, main: &str, head: &str) -> Result<Released, String> {
        let wt = self.wt()?.to_path_buf();
        let register = crate::check::growth_approval::REGISTER;
        let nothing = || Released {
            head: head.to_string(),
            removed: Vec::new(),
        };
        let file = wt.join(register);
        let text = match std::fs::read_to_string(&file) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(nothing()),
            Err(e) => return Err(format!("{}: {e}", file.display())),
        };
        // The one reader of the records and the one rule for which are used up: the approvals crate. This reads main's register and
        // writes the merged one; it parses nothing itself.
        let tree = paddock_approvals::parse_gates(&text).map_err(|e| format!("{register} of the landing tree: {e}"))?;
        if tree.growth.is_empty() {
            return Ok(nothing());
        }
        let on_main = crate::check::base_register::register_to_compare(&wt, main)?.unwrap_or_default();
        let main_records = paddock_approvals::parse_gates(&on_main)
            .map_err(|e| format!("{register} of {main}: {e}"))?
            .growth;
        let gone = paddock_approvals::used_up(&main_records, &tree.growth);
        if gone.is_empty() {
            return Ok(nothing());
        }
        let after = paddock_approvals::remove_records(&text, &gone).map_err(|e| format!("{register}: {e}"))?;
        let removed: Vec<(String, String)> = gone
            .iter()
            .map(|r| (r.check.clone(), r.digest.clone().unwrap_or_default()))
            .collect();
        let finish = |me: &mut Real| -> Result<String, String> {
            paddock_env::write_atomic(&file, after.as_bytes(), false).map_err(|e| format!("{}: {e}", file.display()))?;
            me.git_ok("release-add", &wt, &["add", register])?;
            let list = removed.iter().map(|(c, _)| c.as_str()).collect::<Vec<_>>().join(", ");
            let subject = format!("chore(gates): remove the used-up growth approvals of {list} (decision 811)");
            let subject: String = subject.chars().take(100).collect();
            let body = "main already carries the growth these records approved, so the live audit would call them stale for every later branch. \
                        This removes them and writes no approval.";
            me.git_ok("release-commit", &wt, &["commit", "-q", "-m", &subject, "-m", body])?;
            me.note_commit();
            me.git_ok("release-head", &wt, &["rev-parse", "HEAD"])
        };
        match finish(self) {
            Ok(h) => Ok(Released { head: h, removed }),
            Err(e) => Err(self.put_back("release-reset", &wt, e)),
        }
    }

    fn push_check(&mut self, _head: &str) -> Result<String, String> {
        let wt = self.wt()?.to_path_buf();
        let tool = self.main_tool()?;
        let tree = self.tree_tool()?.display().to_string();
        eprintln!(
            "land: the push check runs with main's tool {}; its self-check rows with the merged tree's tool {tree}",
            tool.display()
        );
        // The fast rows only (decision 788 b): the host tests run once, in the landing CI run on this exact commit (ER-8). The table lists
        // each of them as skipped with that reason; this reads those lines back so the step's end event says it too, never "passed".
        let args = push_check_args(&tree);
        let ran = self.child(
            "push-check",
            &tool,
            &args.iter().map(String::as_str).collect::<Vec<_>>(),
            &wt,
            self.at_most(),
        )?;
        // What the push check made in the slot (generator output) is the landing's own: recorded now, so a file that appears later, while CI
        // runs, is foreign.
        if let Some(s) = self.slot.as_mut() {
            s.record_untracked();
        }
        if ran.code == Some(0) {
            Ok(ran.whole().map_or_else(|why| why, |text| push_check_detail(&text)))
        } else {
            Err(ran.why("check --pre-push (main's tool)"))
        }
    }

    fn push_branch(&mut self, branch: &str, head: &str) -> Result<(), String> {
        let wt = self.wt()?.to_path_buf();
        self.push(("push-branch", "git push (branch)"), &wt, head, &format!("refs/heads/{branch}"))
    }

    fn ci_state(&mut self, head: &str) -> CiState {
        let token = match self.client_token() {
            Ok(t) => t,
            Err(e) => return CiState::NotMeasured(e),
        };
        let mut http = CurlHttp;
        let mut client = Client::new(&mut http, &self.server, &self.repo, &token);
        let root = self.worktree.clone().unwrap_or_else(|| self.root.clone());
        ci_state_at(&mut client, head, &root)
    }

    fn dispatch(&mut self, branch: &str, _head: &str) -> Result<u64, NoRun> {
        // What the landing made in the slot so far is its own; a file that appears while CI runs is foreign.
        if let Some(s) = self.slot.as_mut() {
            s.record_untracked();
        }
        let wt = self.wt()?.to_path_buf();
        let args = self.landing_run(branch);
        let ran = self.own(
            "dispatch",
            &wt,
            &args.iter().map(String::as_str).collect::<Vec<_>>(),
            Time::Told(self.max),
        )?;
        run_of(&ran, "ci dispatch")
    }

    fn cancel(&mut self, run: u64) -> Result<String, String> {
        let token = self.client_token()?;
        let sent = crate::ci_runs::cancel::cancel_run(&mut CurlHttp, &self.server, &self.repo, &token, run)?;
        Ok(sent.line())
    }

    fn wait_budget(&self) -> Duration {
        self.max
    }

    fn now(&self) -> Duration {
        use std::sync::OnceLock;
        static START: OnceLock<std::time::Instant> = OnceLock::new();
        START.get_or_init(std::time::Instant::now).elapsed()
    }

    fn wait(&mut self, run: u64, until: Until, budget: Duration) -> Result<RunWait, String> {
        let wt = self.wt()?.to_path_buf();
        let id = run.to_string();
        let began = std::time::Instant::now();
        let mut ran = match until {
            Until::FirstRed => self.own(&format!("wait-{run}"), &wt, &["wait", "--ci-run", &id], Time::Told(budget))?,
            Until::End => self.own(
                &format!("wait-{run}-end"),
                &wt,
                &["wait", "--ci-run", &id, "--to-end"],
                Time::Told(budget),
            )?,
        };
        if until == Until::FirstRed && ran.code == Some(paddock_cli::Exit::Findings as i32) {
            // It is judged here once more, from the server and not from the words of the wait: a run may be stopped for the answer.
            if let Some(red) = (self.second_look)(self, run)? {
                return Ok(RunWait::FirstRed(red));
            }
            eprintln!("land: run {run} was told to be red, and a second look finds no real red: it goes on to its end");
            let left = budget.saturating_sub(began.elapsed());
            ran = self.own(
                &format!("wait-{run}-end"),
                &wt,
                &["wait", "--ci-run", &id, "--to-end"],
                Time::Told(left),
            )?;
        }
        // A run that ended red ends the wait non-zero too: it ended, and the verdict reader judges it.
        if ran.whole()?.contains(&format!("run {run} finished:")) {
            let args = ["runs", "log", &run.to_string(), "--warnings"];
            // clock: matter — the landing goes on without the warnings; they are only shown
            let said = self.own(&format!("warnings-{run}"), &wt, &args, Limits::new(WARNINGS_MOST));
            let said = said.and_then(|s| {
                if s.code == Some(0) {
                    s.whole()
                } else {
                    Err(s.why("runs log --warnings"))
                }
            });
            eprintln!("{}", warnings_shown(run, said));
            Ok(RunWait::Ended)
        } else {
            Err(ran.why("wait --ci-run"))
        }
    }

    fn faults(&mut self, run: u64) -> Faults {
        let token = match self.client_token() {
            Ok(t) => t,
            Err(e) => return Faults::Unreadable(e),
        };
        let mut http = CurlHttp;
        let mut client = Client::new(&mut http, &self.server, &self.repo, &token);
        let read = match rule54::read_run(&mut client, run) {
            Ok(r) => r,
            Err(e) => return Faults::Unreadable(e),
        };
        let page = format!("{}/{}/actions/runs/{run}", self.server.trim_end_matches('/'), self.repo);
        faults_of(&read, &page)
    }

    fn rerun(&mut self, run: u64) -> Result<(), String> {
        let token = self.client_token()?;
        let mut begun = crate::wait::begin(self.max);
        let (attempt, alone) = {
            let mut client = Client::new(&mut begun.http, &self.server, &self.repo, &token);
            let info = client.run(run)?.ok_or_else(|| format!("the server has no run {run}"))?;
            let read = rule54::read_run(&mut client, run)?;
            // A job whose own state or runner was at fault is rerun alone (Gitea's per-job rerun), as `ci rule54` does.
            let alone = match read.failed.as_slice() {
                [one] if one.fault.reruns_alone() => Some(one.id),
                _ => None,
            };
            (info.run_attempt, alone)
        };
        rule54::rerun_failed_jobs(
            &mut begun.http,
            &self.server,
            &self.repo,
            &token,
            run,
            attempt,
            alone,
            &mut begun.clock,
            begun.until,
        )
    }

    fn rule54_gates(&mut self, branch: &str, _head: &str, run: u64) -> Result<Gates, String> {
        let wt = self.wt()?.to_path_buf();
        let train = format!("origin/{branch}");
        let ran = self.tree_run(
            "rule54-plan",
            &wt,
            &["ci", "rule54", "--train", &train, "--dry-run", "--json"],
            self.at_most(),
        )?;
        if ran.code != Some(0) {
            return Err(ran.why("ci rule54 --dry-run"));
        }
        let text = ran.whole()?;
        let json = text
            .lines()
            .rev()
            .find_map(|l| {
                serde_json::from_str::<serde_json::Value>(l.trim())
                    // conformance: dropped-error — the other lines are no JSON; without a line that is, the error below shows what there was
                    .ok()
                    .filter(serde_json::Value::is_object)
            })
            .ok_or_else(|| ran.why("ci rule54 --dry-run --json (no JSON answer)"))?;
        let targets = rule54_targets(&json)?;
        let tested = crate::ci_runs::tested_apps(&self.server, &self.repo, "ci.yml", run);
        let gates = gates_for(&targets, &tested);
        eprintln!(
            "land: rule 54 builds [{}]; run {run} tested [{}]: gates {gates:?}",
            targets.join(", "),
            tested.iter().cloned().collect::<Vec<_>>().join(", ")
        );
        Ok(gates)
    }

    fn rule54(&mut self, branch: &str, _head: &str, gates: Gates) -> Rule54 {
        let wt = match self.wt() {
            Ok(w) => w.to_path_buf(),
            Err(e) => return Rule54::NotMeasured(e),
        };
        let train = format!("origin/{branch}");
        let flag = match gates {
            Gates::On => "--gates",
            Gates::Off => "--no-gates",
        };
        let ran = match self.tree_run("rule54", &wt, &["ci", "rule54", "--train", &train, flag], Time::Told(self.max)) {
            Ok(r) => r,
            Err(e) => return Rule54::NotMeasured(e),
        };
        let lines: Vec<String> = ran
            .shown()
            .lines()
            .filter(|l| {
                [": green", ": red", ": accepted", ": not measured", ": skipped"]
                    .iter()
                    .any(|w| l.contains(w))
            })
            .map(str::to_string)
            .collect();
        let summary = if lines.is_empty() {
            ran.why("ci rule54")
        } else {
            format!("{} (log {})", lines.join(" | "), ran.log.display())
        };
        match ran.code {
            Some(0) => Rule54::Held(summary),
            Some(5) => Rule54::Red(summary),
            _ if ran.perhaps_sent() => Rule54::PerhapsSent(summary),
            _ => Rule54::NotMeasured(summary),
        }
    }

    fn landing_held(&mut self, head: &str) -> Held {
        // The merged tree's own tool (decision 766 a): it reads the tree's rule 54 register and records with the keys the tree uses.
        let wt = match self.wt() {
            Ok(w) => w.to_path_buf(),
            Err(e) => return Held::NotHeld(e),
        };
        let ran = match self.tree_run("landing-held", &wt, &["ci", "landing-held", "--sha", head], build_limits()) {
            Ok(r) => r,
            Err(e) => return Held::NotHeld(e),
        };
        held_of(ran.code, ran.why("ci landing-held"))
    }

    fn nightly_hold(&mut self, main: &str, head: &str) -> Held {
        let night = crate::ci_runs::landing_night(&self.server, &self.repo, &self.root);
        self.held_by(night, main, head)
    }

    fn push_main(&mut self, head: &str, _old_main: &str) -> Result<(), String> {
        let wt = self.wt()?.to_path_buf();
        // A plain push: the server refuses anything but a fast-forward of main, and the pre-push hook holds it on landing-held.
        self.push(("push-main", "git push (main)"), &wt, head, "refs/heads/main")
    }

    fn remote_main(&mut self) -> Result<String, String> {
        let root = self.root.clone();
        let out = self.git_ok("ls-remote", &root, &["ls-remote", "origin", "refs/heads/main"])?;
        out.lines()
            .find_map(|l| l.split_whitespace().next().filter(|s| s.len() == 40).map(str::to_string))
            .ok_or_else(|| format!("git ls-remote gave no main: {out:?}"))
    }

    fn fix_items(&mut self, head: &str, run: u64) -> Result<String, String> {
        let root = self.root.clone();
        let args = fix_items_args(head, run, Some(&root.display().to_string()));
        let ran = self.own(
            "fix-items",
            &root,
            &args.iter().map(String::as_str).collect::<Vec<_>>(),
            build_limits(),
        )?;
        if ran.code == Some(0) {
            // Where the note is and what to do with it are in the command's own lines: the step's end event carries them all.
            let said: Vec<String> = ran
                .whole()?
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map(str::to_string)
                .collect();
            Ok(said.join(" | "))
        } else {
            Err(ran.why("ci fix-items"))
        }
    }

    fn front_there(&self) -> Option<PathBuf> {
        self.front
            .clone()
            // conformance: dropped-error — then the landing tries it, and says why it did not go
            .filter(|dir| paddock_run::front::is_installed(dir).unwrap_or(true))
    }

    fn renew_front(&mut self, old: &str, new: &str) -> Result<Front, String> {
        let root = self.root.clone();
        let folder = self.front.clone().ok_or("the home folder is not known")?;
        let dir = folder.display().to_string();
        if !paddock_run::front::is_installed(&folder).map_err(|e| format!("{dir} cannot be looked at: {e}"))? {
            let paths = ["crates/paddock-run", paddock_run::rules::copy::SOURCE];
            let args = [&["diff", "--name-only", old, new, "--"][..], &paths].concat();
            let changed = !self.git_ok("front-changed", &root, &args)?.is_empty();
            return Ok(if changed { Front::NotThere(dir) } else { Front::Same });
        }
        // The program that landed: it brings the rules that it understands. Started in the checkout the landing was typed in, which is still
        // there later, so that is the one its way back names.
        let checkout = root.display().to_string();
        let args = ["run", "front", "install", &dir, "--rules", &checkout, "--landed", new];
        let ran = self
            .tree_tool()
            .and_then(|tool| self.child("front-install", &tool, &args, &root, build_limits()));
        let failed = match ran {
            Ok(ran) if ran.code == Some(0) => {
                let text = ran.shown();
                let rules = text.lines().find(|l| l.contains("command rules in force"));
                return Ok(Front::Renewed(format!("{dir}; {}", rules.unwrap_or("the rules are as they were"))));
            }
            Ok(ran) => ran.why("run front install"),
            Err(why) => why,
        };
        Err(format!(
            "{failed}. {}",
            paddock_run::program::renew_step("./dev run", &root, &folder, &root)
        ))
    }

    fn clean(&mut self, branch: &str) -> Result<String, String> {
        let root = self.root.clone();
        let mut said = Vec::new();
        // The landing slot stays (its path is in the compile cache's base list): its build folders are cut to their limit while the lock is
        // still held, then the lock goes. A worktree that is no slot (an older landing's) is released and dropped as before.
        if let Some(held) = self.slot.take() {
            said.push(format!("kept {} for the next landing", held.path().display()));
            // The end is written (with the untracked files it leaves), each build folder is cut to its limit, the lock goes: `finish` hands
            // back what the cut removed, one line each.
            said.extend(held.finish());
            self.worktree = None;
        }
        if let Some(wt) = self.worktree.take() {
            let wt_text = wt.display().to_string();
            let released = self.own("worktree-release", &root, &["worktree", "release", &wt_text], build_limits())?;
            let ran = if released.code == Some(0) {
                self.own("worktree-drop", &root, &["worktree", "drop", &wt_text], build_limits())?
            } else {
                released
            };
            if ran.code == Some(0) {
                said.push(format!("dropped {wt_text}"));
            } else {
                said.push(format!("kept {wt_text}: {}", ran.why("worktree release and drop")));
            }
        }
        let ran = self.own(
            "worktree-clean",
            &root,
            &["worktree", "clean", "--landed", branch, "--member", branch],
            build_limits(),
        )?;
        let last = ran.shown().lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").to_string();
        if ran.code != Some(0) {
            return Err(format!("{}; {}", said.join("; "), ran.why("worktree clean --landed")));
        }
        said.push(format!("{last} (log {})", ran.log.display()));
        Ok(said.join("; "))
    }

    fn leftovers(&mut self, branch: &str) -> Result<Vec<String>, String> {
        let root = self.root.clone();
        let out = self.git_ok("ls-remote-heads", &root, &["ls-remote", "--heads", "origin"])?;
        Ok(leftover_refs(&out, branch))
    }

    fn take_tools(&mut self) -> Vec<String> {
        std::mem::take(&mut self.tools_used)
    }

    fn take_notes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.notes)
    }

    fn tool_hash_at(&mut self, rev: &str) -> Result<String, String> {
        let vars = crate::process_env::env_pairs();
        input_hash::compute_at(
            &input_hash::Real,
            &crate::process_env::env_text,
            &vars,
            &self.root,
            "tools/paddock-dev",
            rev,
        )
        .map(|h| h.hash)
        .map_err(|e| format!("the hash of the tool at {rev} could not be computed: {}", e.text()))
    }

    fn leftover_worktree(&mut self) -> Option<String> {
        // A held slot is kept by design (the next landing reuses it), never a leftover.
        if self.slot.is_some() {
            return None;
        }
        self.worktree.as_ref().map(|w| w.display().to_string())
    }

    fn fork(&mut self, label: &str) -> Result<Box<dyn Ports + Send>, String> {
        // Its own log folder (the step logs are numbered per world) and its own landing worktree, made by its `prepare`.
        Ok(Box::new(Real::new(
            self.root.clone(),
            self.max,
            self.logs.join(label),
            (self.server.clone(), self.repo.clone()),
            self.tool.clone(),
            self.front.clone(),
        )))
    }
}

/// Whether the worktree at `wt` has no merge in progress and no uncommitted change to a tracked file.
fn left_clean(r: &mut Real, wt: &Path) -> Result<(), String> {
    if r.asked("merge-head", wt, |run| git_ask::id(run, "MERGE_HEAD"))?.is_some() {
        return Err("a merge is still in progress (MERGE_HEAD is there)".into());
    }
    let status = r.git_ok("status-after-abort", wt, &["status", "--porcelain", "--untracked-files=no"])?;
    if status.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "uncommitted changes: {}",
            status.lines().take(5).collect::<Vec<_>>().join("; ")
        ))
    }
}

/// The run folders under `<state>/land/` that always stay (docs/kept-folders.toml, entry pre-push-state).
pub const KEEP_RUNS: usize = 20;

/// What `<state>/land/` keeps (decision 618; decision 834 of 2026-12-20): the newest [`KEEP_RUNS`] always, and older ones for 14 days,
/// while all of them together take at most 4 GiB. It keeps more than "the newest 20", never fewer; a folder goes at each start of a
/// landing, and a landing that is running is never pruned.
pub const RETENTION: crate::pre_push::exec::Retention = crate::pre_push::exec::Retention {
    newest: KEEP_RUNS,
    max_age: std::time::Duration::from_secs(14 * 24 * 3600),
    max_bytes: Some(4 * 1024 * 1024 * 1024),
};

/// Where a run's step logs and events go: `<state>/land/<run id>/`.
pub fn run_folder(root: &Path, id: &str) -> PathBuf {
    crate::git::state_dir(crate::kept_names::For::Kept(crate::kept_names::Kept::PrePushState), root)
        .join("land")
        .join(id)
}

/// Claims this run's folder (its owner file holds this process's pid, so no prune takes it while it runs) and prunes the folders beyond
/// the [`RETENTION`], through the push gate's own pruner (ER-22, ER-51: a kept folder has a cap and an eviction).
pub fn claim_and_prune(folder: &Path) {
    crate::pre_push::exec::claim_run_logs(folder);
    if let Some(parent) = folder.parent() {
        crate::pre_push::exec::prune_run_logs_aged(parent, &RETENTION);
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Prepared, usable};
    use super::*;
    use std::collections::BTreeSet;

    fn git_in(dir: &Path, args: &[&str]) -> String {
        let out = crate::git_env::git().args(args).current_dir(dir).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    /// A step's text is all of it or an error; its end is only to show.
    #[test]
    fn what_a_step_printed_is_whole_or_an_error() {
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("x.log");
        let long = format!("first\n{}", "x\n".repeat(TAIL));
        std::fs::write(&log, &long).unwrap();
        let ran = |code, log: &Path| Ran {
            code,
            ended: "was ended".into(),
            log: log.into(),
        };
        assert_eq!(ran(Some(0), &log).whole().unwrap(), long);
        assert!(!ran(Some(0), &log).shown().contains("first"));
        assert!(ran(None, &log).whole().is_err(), "ended before its end");
        let gone = d.path().join("gone.log");
        assert!(ran(Some(0), &gone).whole().unwrap_err().contains("gone.log"));
        assert!(ran(Some(0), &gone).shown().contains("cannot be read"));
        assert!(run_of(&ran(Some(0), &gone), "ci dispatch").unwrap_err().why.contains("gone.log"));
        std::fs::write(&log, "run 7\n").unwrap();
        assert_eq!(run_of(&ran(Some(0), &log), "ci dispatch"), Ok(7));
        assert!(
            run_of(&ran(Some(1), &log), "ci dispatch").is_err(),
            "a dispatch that ended badly has started no run to wait for"
        );
        // Whether it may have been sent all the same: by the command's own word, or because it had none.
        let perhaps = |code, text: &str| {
            std::fs::write(&log, text).unwrap();
            run_of(&ran(code, &log), "ci dispatch").unwrap_err().perhaps_sent
        };
        for surely_not in [1, 2, 3, 4, 5, 6, 7] {
            assert!(!perhaps(Some(surely_not), "::error::dispatch: not dispatched\n"), "{surely_not}");
        }
        let says_so = crate::ci_runs::dispatch::perhaps_sent("no run").exit.code();
        assert!(perhaps(Some(says_so), "whatever the words are\n"));
        assert!(perhaps(Some(101), "it panicked\n") && perhaps(Some(-1), "a signal\n") && perhaps(Some(130), "Ctrl+C\n"));
        assert!(perhaps(None, "dispatch: waiting\n"), "it was ended");
        assert!(perhaps(Some(0), "dispatched\n"), "it ended well, without a run");
        assert!(
            run_of(&ran(Some(0), &gone), "ci dispatch").unwrap_err().perhaps_sent,
            "it was sent, and nobody can read the run"
        );
    }

    /// Only a program that never started has surely done nothing.
    #[test]
    fn an_error_after_the_start_is_not_a_start_that_failed() {
        let broken = || std::io::Error::other("broken");
        let of = |e| Ran::of("dispatch", Err(e), "x.log".into());
        let e = of(RunError::Spawn("tool".into(), broken())).err().unwrap();
        assert!(e.contains("dispatch could not start"), "{e}");
        let ran = of(RunError::Wait("tool".into(), broken())).unwrap();
        assert!(ran.perhaps_sent() && ran.ended.contains("was started"), "{}", ran.ended);
    }

    /// A warning is on the console while the step still runs, not hours later.
    #[test]
    fn a_warning_of_a_step_is_shown_while_the_step_runs() {
        let d = tempfile::tempdir().unwrap();
        let log = d.path().join("01-dispatch.log");
        let shown = std::sync::Mutex::new(Vec::new());
        let say = |line: &str| shown.lock().unwrap().push(line.to_string());
        let out = warned_of(&log, &say, || {
            std::fs::write(&log, "dispatched\n::warning::wait: the run is late\n").unwrap();
            paddock_testkit::wait::wait_until("the warning", || !shown.lock().unwrap().is_empty());
            7
        });
        assert_eq!(out, 7);
        assert_eq!(*shown.lock().unwrap(), ["::warning::wait: the run is late"]);
        // One that comes with the end is shown too.
        warned_of(&log, &say, || std::fs::write(&log, "::warning::last\n").unwrap());
        assert_eq!(shown.lock().unwrap().last().unwrap(), "::warning::last");
    }

    #[test]
    fn a_step_with_a_max_of_its_own_gets_time_to_say_why_it_ended() {
        let most = |t: Time| t.limits().timeout;
        let told = Time::Told(Duration::from_secs(3600));
        assert!(most(told) > Duration::from_secs(3600));
        assert_eq!(told.told(), ["--max", "1h"]);
        assert_eq!(most(Limits::new(Duration::from_secs(9)).into()), Duration::from_secs(9));
    }

    /// `main` with `a.txt` changed after the branch `fix/x` (which changed `b.txt`) and `fix/y` (which changed `a.txt` the other way)
    /// left it. Built once per machine; each test copies it.
    fn repo() -> tempfile::TempDir {
        let t = paddock_testkit::git_fixture::template("land-merge-main", include_str!("real.rs"), |build, _ready| {
            git_in(build, &["init", "-q", "-b", "main"]);
            paddock_testkit::git_fixture::lf_only(build);
            let cfg = build.join(".git").join("config");
            let text = std::fs::read_to_string(&cfg).unwrap();
            std::fs::write(
                &cfg,
                format!("{text}[user]\n\tname = t\n\temail = t@example.invalid\n[commit]\n\tgpgsign = false\n"),
            )
            .unwrap();
            std::fs::write(build.join("a.txt"), "one\n").unwrap();
            git_in(build, &["add", "-A"]);
            git_in(build, &["commit", "-q", "-m", "chore: base"]);
            for (branch, file, body) in [("fix/x", "b.txt", "branch\n"), ("fix/y", "a.txt", "theirs\n")] {
                git_in(build, &["checkout", "-q", "-b", branch, "main"]);
                std::fs::write(build.join(file), body).unwrap();
                git_in(build, &["add", "-A"]);
                git_in(build, &["commit", "-qm", &format!("fix: {file}")]);
            }
            git_in(build, &["checkout", "-q", "main"]);
            std::fs::write(build.join("a.txt"), "two\n").unwrap();
            git_in(build, &["commit", "-qam", "feat: main moves"]);
        });
        let d = tempfile::tempdir().unwrap();
        paddock_testkit::git_fixture::copy_tree(&t, d.path());
        d
    }

    fn ports_at(dir: &Path, logs: &Path) -> Real {
        let mut r = Real::new(
            dir.to_path_buf(),
            Duration::from_secs(120),
            logs.to_path_buf(),
            ("https://gitea.invalid".into(), "example/paddock".into()),
            PathBuf::from("paddock-dev"),
            None,
        );
        r.worktree = Some(dir.to_path_buf());
        r
    }

    /// What the tool is really started with: the main that the branch was made ready for.
    #[cfg(unix)]
    #[test]
    fn the_start_of_a_run_hands_the_tool_its_main() {
        let (d, beside) = (repo(), tempfile::tempdir().unwrap());
        let mut p = ports_at(d.path(), &beside.path().join("logs"));
        p.tool = beside.path().join("tool");
        let asked = beside.path().join("asked");
        let text = format!("#!/bin/sh\necho \"$*\" >> '{}'\necho 'run 7'\n", asked.display());
        paddock_testkit::exe::write_program(&p.tool, text).unwrap();
        p.on_main = Some("abc1234".into());
        assert_eq!(p.dispatch("fix/x", "head"), Ok(7));
        assert!(
            p.wait(7, Until::FirstRed, Duration::from_secs(60)).is_err(),
            "it says nothing of an end"
        );
        p.tree = Some((git_in(d.path(), &["rev-parse", "HEAD"]), p.tool.clone(), "hash".into()));
        assert!(matches!(p.rule54("fix/x", "head", Gates::On), Rule54::Held(_)));
        let start = "ci dispatch ci.yml --ref fix/x --landing --main abc1234";
        let said = std::fs::read_to_string(&asked).unwrap();
        let lines: Vec<&str> = said.lines().collect();
        assert_eq!(
            lines,
            [
                format!("{start} --max 2m"),
                "wait --ci-run 7 --max 1m".into(),
                "ci rule54 --train origin/fix/x --gates --max 2m".into()
            ]
        );
        // What rule 54's own exit code says.
        for (code, perhaps) in [(6, false), (8, true)] {
            paddock_testkit::exe::write_program(&p.tool, format!("#!/bin/sh\necho 'dyno: not measured: x'\nexit {code}\n")).unwrap();
            let said = p.rule54("fix/x", "head", Gates::On);
            assert_eq!(matches!(said, Rule54::PerhapsSent(_)), perhaps, "{said:?}");
            assert_eq!(matches!(said, Rule54::NotMeasured(_)), !perhaps, "{said:?}");
        }
    }

    /// The dispatch, the wait and rule 54 can take hours: what they warn of comes to the console of the landing. A short step's doesn't.
    #[cfg(unix)]
    #[test]
    fn a_long_step_warns_on_the_landings_console() {
        static SHOWN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
        let d = repo();
        let logs = tempfile::tempdir().unwrap();
        let mut p = ports_at(d.path(), logs.path());
        p.console = |line| SHOWN.lock().unwrap().push(line.to_string());
        p.tool = logs.path().join("tool");
        paddock_testkit::exe::write_program(&p.tool, "#!/bin/sh\necho \"::warning::$1: late\"\n").unwrap();
        let (tool, cwd) = (p.tool.clone(), d.path().to_path_buf());
        p.child("short", &tool, &["short"], &cwd, build_limits()).unwrap();
        p.child("long", &tool, &["long"], &cwd, Time::Told(Duration::from_secs(60)))
            .unwrap();
        assert_eq!(*SHOWN.lock().unwrap(), ["::warning::long: late"]);
    }

    #[test]
    fn warnings_that_cannot_be_read_are_said_and_stop_no_landing() {
        let failed = warnings_shown(7, Err("the server did not answer in 20 s".into()));
        assert_eq!(
            failed,
            "land: not measured: the warnings of run 7 cannot be shown: the server did not answer in 20 s"
        );
        assert_eq!(warnings_shown(7, Ok("1 warning\n".into())), "1 warning");
    }

    /// The end of a landing through the real `clean`: the slot is kept, the lines of what the cut of its build folders removed come back in
    /// the report (they were lost when the slot was only dropped), and a file saved while CI ran stays and is named by the next claim.
    #[cfg(unix)]
    #[test]
    fn clean_keeps_the_slot_and_reports_what_the_cut_removed() {
        let d = repo();
        let logs = tempfile::tempdir().unwrap();
        let dir = d.path();
        let root = tempfile::tempdir().unwrap();
        git_in(dir, &["config", "paddock.worktreeRoot", root.path().join("wt").to_str().unwrap()]);
        git_in(dir, &["config", "paddock.landSlots", "1"]);
        let x = git_in(dir, &["rev-parse", "fix/x"]);
        // A tool that only succeeds: `clean` also asks main's tool to drop the member worktrees of an earlier landing.
        let stub = root.path().join("stub-tool");
        paddock_testkit::exe::write_program(&stub, "#!/bin/sh\nexit 0\n").unwrap();
        let mut p = Real::new(
            dir.to_path_buf(),
            Duration::from_secs(120),
            logs.path().to_path_buf(),
            ("https://gitea.invalid".into(), "example/paddock".into()),
            stub.clone(),
            None,
        );
        p.prepare("fix/x", &x).unwrap();
        let slot_dir = p.worktree.clone().unwrap();
        // a build folder far over the (test) cap: a Cargo workspace with a target folder
        std::fs::create_dir_all(slot_dir.join("crates/target/debug")).unwrap();
        std::fs::write(slot_dir.join("crates/Cargo.toml"), "[workspace]\n").unwrap();
        std::fs::write(slot_dir.join("crates/target/debug/big"), vec![7u8; 256 * 1024]).unwrap();
        p.slot.as_mut().unwrap().with_cap(1024);
        p.slot.as_mut().unwrap().record_untracked();
        std::fs::write(slot_dir.join("saved-during-the-wait.txt"), "x").unwrap();
        let said = p.clean("fix/x").unwrap();
        assert!(said.contains("kept") && said.contains("for the next landing"), "{said}");
        assert!(
            said.contains("prune:") && said.contains("crates/target"),
            "what the cut removed is in the report: {said}"
        );
        assert!(slot_dir.join("saved-during-the-wait.txt").try_exists().unwrap());
        assert!(p.slot.is_none(), "the lock is let go");
    }

    /// Main never loses a commit to a landing: whoever landed in between stays, and the landing says why it stopped.
    #[test]
    fn a_push_that_would_take_a_commit_off_main_is_refused() {
        let d = repo();
        let (dir, logs) = (d.path(), tempfile::tempdir().unwrap());
        let origin = tempfile::tempdir().unwrap();
        git_in(origin.path(), &["init", "--quiet", "--bare"]);
        git_in(dir, &["config", "remote.origin.url", origin.path().to_str().unwrap()]);
        let main_is = || git_in(origin.path(), &["rev-parse", "refs/heads/main"]);
        let mut p = ports_at(dir, logs.path());
        let (base, moved) = (git_in(dir, &["rev-parse", "main~1"]), git_in(dir, &["rev-parse", "main"]));
        // Premise: what only moves main on goes through.
        assert_eq!((p.push_main(&base, ""), main_is()), (Ok(()), base.clone()));
        assert_eq!((p.push_main(&moved, &base), main_is()), (Ok(()), moved.clone()));
        let branch = git_in(dir, &["rev-parse", "fix/x"]);
        let why = p.push_main(&branch, &moved).unwrap_err();
        assert!(why.contains(&format!("the server has {moved}")), "{why}");
        // Refused for this reason, and not because the server wasn't there: git's own word, in the log that the message names.
        let logged: Vec<String> = std::fs::read_dir(logs.path())
            .unwrap()
            .map(|e| std::fs::read_to_string(e.unwrap().path()).unwrap())
            .filter(|text| text.contains("non-fast-forward"))
            .collect();
        assert_eq!(logged.len(), 1, "{why}");
        assert_eq!(main_is(), moved);
    }

    #[cfg(unix)]
    #[test]
    fn a_landing_whose_push_was_cut_after_the_server_took_it_goes_on() {
        let d = repo();
        let (dir, logs) = (d.path(), tempfile::tempdir().unwrap());
        let origin = tempfile::tempdir().unwrap();
        git_in(origin.path(), &["init", "--quiet", "--bare"]);
        let head = git_in(dir, &["rev-parse", "fix/x"]);
        git_in(dir, &["config", "remote.origin.url", origin.path().to_str().unwrap()]);
        let receives = |program: &str| git_in(dir, &["config", "remote.origin.receivepack", program]);
        let mut p = ports_at(dir, logs.path());
        receives("f() { exit 1; }; f");
        let why = p.push_main(&head, "").unwrap_err();
        assert!(why.contains("the server has nothing at refs/heads/main"), "{why}");
        receives("f() { git receive-pack \"$@\"; exit 1; }; f");
        assert_eq!(p.push_main(&head, ""), Ok(()));
        assert_eq!(p.push_branch("fix/x", &head), Ok(()));
        assert_eq!(git_in(origin.path(), &["rev-parse", "refs/heads/fix/x"]), head);
    }

    /// A job that is really red speaks first; one of which nobody can tell is no red, and no fault of a machine that a second run would mend.
    #[test]
    fn a_red_job_without_a_log_is_not_known_and_neither_red_nor_run_again() {
        let job = |fault: &rule54::Fault| rule54::FailedJob {
            id: 7,
            name: "crate".into(),
            steps: Vec::new(),
            fault: fault.clone(),
            error: "boom".into(),
            tests: None,
            sole_nextest: false,
            flaky: false,
        };
        let of = |faults: &[rule54::Fault], unread: usize| {
            let read = rule54::RunRead {
                run: 41,
                attempt: 1,
                conclusion: "failure".into(),
                failed: faults.iter().map(job).collect(),
                unread,
                unsettled: Vec::new(),
                passed: Vec::new(),
            };
            faults_of(&read, "page")
        };
        let infra = rule54::Fault::Infra("upload timed out");
        let (unread, not_known) = (rule54::Fault::LogNotRead, rule54::Fault::RunnerNotKnown("503".into()));
        assert!(matches!(of(std::slice::from_ref(&infra), 0), Faults::Infra(_)));
        assert!(matches!(of(std::slice::from_ref(&infra), 1), Faults::Unreadable(_)));
        assert!(matches!(of(&[], 0), Faults::Unreadable(_)));
        for one in [unread, not_known] {
            assert!(
                matches!(of(&[infra.clone(), one.clone()], 0), Faults::Unreadable(why) if why.contains("not known")),
                "{one:?}"
            );
            assert!(matches!(of(&[one, rule54::Fault::Real], 0), Faults::Real { .. }));
        }
    }

    /// The commit's only run was stopped: with a real red in it the commit is red, without one a new run may start.
    #[test]
    fn a_stopped_run_makes_its_commit_red_only_when_a_job_of_it_was_really_red() {
        use crate::ci_runs::testutil::Fake;
        const REPO: &str = "example/paddock";
        let state = |shape: &str, run: u64, unread: &[u64]| {
            let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runs").join(shape);
            let read =
                |name: String| -> serde_json::Value { serde_json::from_str(&std::fs::read_to_string(dir.join(name)).unwrap()).unwrap() };
            let of = read(format!("run-{run}.json"));
            let head = of["head_sha"].as_str().unwrap().to_string();
            let mut http = Fake::from_dir(&dir, REPO);
            unread.iter().for_each(|job| http.fail(*job, "curl exited with 28: timed out"));
            http.json(
                &format!("https://gitea.invalid/api/v1/repos/{REPO}/actions/runs?head_sha={head}&limit=50&page=1"),
                serde_json::json!({"total_count": 1, "workflow_runs": [of]}),
            );
            let mut client = Client::new(&mut http, "https://gitea.invalid", REPO, "t");
            ci_state_at(&mut client, &head, &dir)
        };
        for (shape, run) in [("landing-stopped-on-a-red", 11278), ("landing-stopped-on-a-red-2", 11339)] {
            let is = state(shape, run, &[]);
            assert!(
                matches!(&is, CiState::Red { run: r, reason } if *r == run && reason.contains("failed both tries")),
                "{is:?}"
            );
        }
        // The landing is started again and the server does not give the logs of the red jobs: no new run may start on that.
        let reds = [81916, 81931];
        let is = state("landing-stopped-on-a-red", 11278, &reds);
        assert!(matches!(&is, CiState::NotMeasured(why) if why.contains("timed out")), "{is:?}");
        // One of the two is enough to know that the commit is red.
        for one in reds {
            let is = state("landing-stopped-on-a-red", 11278, &[one]);
            assert!(matches!(&is, CiState::Red { run: 11278, .. }), "{is:?}");
        }
        // Run 12992: only the step that writes the job's record failed, when the run was stopped, and the log has no end.
        let is = state("stopped-without-a-red", 12992, &[]);
        assert!(matches!(&is, CiState::NoRun(_)), "{is:?}");
    }

    /// The wait says "a job is red" and the server is asked once more: with a red the landing hears of it, without one it waits on for the end.
    #[cfg(unix)]
    #[test]
    fn a_run_that_the_wait_calls_red_is_looked_at_again_before_the_landing_hears_of_it() {
        use crate::ci_runs::first_red::Red;
        type Look = fn(&Real, u64) -> Result<Option<Red>, String>;
        fn red(run: u64) -> Red {
            Red {
                run,
                job: "crate".into(),
                job_id: 3,
                url: "u".into(),
                what: "a test failed both tries".into(),
            }
        }
        let looks: [(Look, Result<RunWait, String>, bool); 3] = [
            (|_, run| Ok(Some(red(run))), Ok(RunWait::FirstRed(red(7))), false),
            (|_, _| Ok(None), Ok(RunWait::Ended), true),
            (|_, _| Err("the server is away".into()), Err("the server is away".into()), false),
        ];
        for (look, expected, to_the_end) in looks {
            let d = tempfile::tempdir().unwrap();
            let mut p = ports_at(d.path(), &d.path().join("logs"));
            p.tool = d.path().join("tool");
            p.second_look = look;
            let text = "#!/bin/sh\ncase \"$*\" in\n  *--to-end*) echo 'run 7 finished: failure'; touch \"$0.end\"; exit 1 ;;\n  wait*) echo 'run 7 has its first real red'; exit 5 ;;\nesac\n";
            paddock_testkit::exe::write_program(&p.tool, text).unwrap();
            assert_eq!(p.wait(7, Until::FirstRed, Duration::from_secs(60)), expected);
            assert_eq!(d.path().join("tool.end").try_exists().unwrap(), to_the_end, "{expected:?}");
        }
    }

    /// The run ended; its warnings cannot be shown, because the command fails, or because it is not there any more.
    #[cfg(unix)]
    #[test]
    fn a_landing_goes_on_when_the_warnings_of_its_run_cannot_be_shown() {
        for then in ["exit 0", "rm \"$0\""] {
            let d = tempfile::tempdir().unwrap();
            let mut p = ports_at(d.path(), &d.path().join("logs"));
            p.tool = d.path().join("tool");
            let text = format!("#!/bin/sh\n[ \"$1\" = wait ] || exit 3\necho \"run 7 finished: success\"\n{then}\n");
            paddock_testkit::exe::write_program(&p.tool, text).unwrap();
            assert_eq!(p.wait(7, Until::FirstRed, Duration::from_secs(60)), Ok(RunWait::Ended), "{then}");
            assert_eq!(
                p.tool.try_exists().unwrap(),
                then == "exit 0",
                "the second call had its tool or not"
            );
        }
    }

    /// `runs log` finds a landing's local logs by the id every command of it gets.
    #[cfg(unix)]
    #[test]
    fn what_a_landing_starts_carries_its_id() {
        let d = tempfile::tempdir().unwrap();
        let mut p = ports_at(d.path(), &d.path().join("land-20261223102424-1"));
        let args = ["-c", "echo $DEVKIT_RUN_ID"];
        let ran = p.child("id", Path::new("sh"), &args, d.path(), Limits::hang_guarded()).unwrap();
        assert_eq!(ran.whole().unwrap().trim(), "land-20261223102424-1");
    }

    /// A cleared head the branch no longer has, because an earlier `land` run pushed the merge of main into it, is accepted only by content:
    /// two parents, one the cleared commit, the other held by main, and the tree equal to their clean merge. Controls: a merge with an edit
    /// folded in, a merge of a commit main does not hold, and a plain commit on the cleared head are all refused.
    #[test]
    fn a_merge_of_main_into_the_cleared_head_is_accepted_by_its_content_and_nothing_else_is() {
        let d = repo();
        let logs = tempfile::tempdir().unwrap();
        let dir = d.path();
        let mut p = ports_at(dir, logs.path());
        let main = git_in(dir, &["rev-parse", "main"]);
        let x = git_in(dir, &["rev-parse", "fix/x"]);
        let cleared = &x[..10];
        // The message `land` writes for `branch`: the subject and trailers of its spec, as `merge_main` builds them.
        let message = |branch: &str| {
            format!(
                "Merge origin/main ({}) into {branch}\n\nPaddock-Member: main\nPaddock-Sync-Sha: {main}\n",
                &main[..9]
            )
        };
        git_in(dir, &["checkout", "-q", "fix/x"]);
        // The pure merge, as `land` makes it.
        git_in(
            dir,
            &[
                "merge",
                "-q",
                "--no-ff",
                "-m",
                &format!(
                    "Merge origin/main ({}) into fix/x\n\nPaddock-Member: main\nPaddock-Sync-Sha: {main}",
                    &main[..9]
                ),
                "main",
            ],
        );
        let pure = git_in(dir, &["rev-parse", "HEAD"]);
        assert!(
            p.merges_cleared(&pure, cleared, &main, "fix/x").unwrap(),
            "the merge main into the cleared head"
        );
        assert!(p.merges_cleared(&pure, &x, &main, "fix/x").unwrap(), "a full sha as well");
        // The cleared commit itself is not a merge, and neither is a commit on top of the merge.
        assert!(!p.merges_cleared(&x, cleared, &main, "fix/x").unwrap());
        std::fs::write(dir.join("c.txt"), "more\n").unwrap();
        git_in(dir, &["add", "-A"]);
        git_in(dir, &["commit", "-qm", "fix: more"]);
        let on_top = git_in(dir, &["rev-parse", "HEAD"]);
        assert!(
            !p.merges_cleared(&on_top, cleared, &main, "fix/x").unwrap(),
            "a plain commit on the merge"
        );
        // The control for the message: the very same merge content under another subject is refused.
        git_in(dir, &["checkout", "-q", "-B", "worded", &x]);
        git_in(dir, &["merge", "-q", "--no-ff", "-m", "Merge main [skip ci]", "main"]);
        let worded = git_in(dir, &["rev-parse", "HEAD"]);
        assert!(
            !p.merges_cleared(&worded, cleared, &main, "fix/x").unwrap(),
            "another subject, same content"
        );
        // The very same merge with an answer line the check does not regenerate for it (a `Reverted:` that explains nothing, and one
        // carrying a skip marker): refused, though the merge's content is the clean one.
        for (n, extra) in ["Reverted: a.txt: why", "Reverted: a.txt: [ci skip]", "Hunks-dropped: a.txt: why"]
            .into_iter()
            .enumerate()
        {
            git_in(dir, &["checkout", "-q", "-B", &format!("answered{n}"), &x]);
            git_in(
                dir,
                &["merge", "-q", "--no-ff", "-m", &format!("{}{extra}\n", message("fix/x")), "main"],
            );
            let answered = git_in(dir, &["rev-parse", "HEAD"]);
            assert!(!p.merges_cleared(&answered, cleared, &main, "fix/x").unwrap(), "{extra}");
        }
        // The same merge with an edit folded in: its tree is not the clean merge of its parents.
        git_in(dir, &["checkout", "-q", "-B", "edited", &x]);
        git_in(dir, &["merge", "-q", "--no-ff", "--no-commit", "main"]);
        std::fs::write(dir.join("smuggled.txt"), "not in either parent\n").unwrap();
        git_in(dir, &["add", "-A"]);
        git_in(dir, &["commit", "-qm", &message("fix/x")]);
        let edited = git_in(dir, &["rev-parse", "HEAD"]);
        assert!(
            !p.merges_cleared(&edited, cleared, &main, "fix/x").unwrap(),
            "an edit folded into the merge"
        );
        // The merge made the other way round (main first, the cleared commit second) is the same merge.
        git_in(dir, &["checkout", "-q", "-B", "reversed", "main"]);
        git_in(dir, &["merge", "-q", "--no-ff", "-m", &message("fix/x"), &x]);
        let reversed = git_in(dir, &["rev-parse", "HEAD"]);
        assert!(
            p.merges_cleared(&reversed, cleared, &main, "fix/x").unwrap(),
            "the cleared commit as the second parent"
        );
        // Two parents that do not merge cleanly (fix/y and main both change a.txt) are no clean merge, and that is an answer, not an error.
        let y = git_in(dir, &["rev-parse", "fix/y"]);
        git_in(dir, &["checkout", "-q", "-B", "conflicting", &y]);
        git_in(dir, &["merge", "-q", "--no-ff", "-s", "ours", "-m", &message("fix/y"), "main"]);
        let conflicting = git_in(dir, &["rev-parse", "HEAD"]);
        assert_eq!(
            p.merges_cleared(&conflicting, &y, &main, "fix/y"),
            Ok(false),
            "a merge of parents that conflict"
        );
        // A merge of a commit main does not hold (a branch of its own).
        git_in(dir, &["checkout", "-q", "-B", "other", &x]);
        git_in(
            dir,
            &[
                "merge",
                "-q",
                "--no-ff",
                "-m",
                &format!("Merge origin/main ({}) into fix/x", &main[..9]),
                "fix/y",
            ],
        );
        let other = git_in(dir, &["rev-parse", "HEAD"]);
        assert!(
            !p.merges_cleared(&other, cleared, &main, "fix/x").unwrap(),
            "the other parent is not main's"
        );
    }

    /// Roadmap 1319: `land` merges main in the branch's checkout, with the branch's own attributes. The same merge is made again here from
    /// another checkout, which doesn't have them, so it has to read them from the branch.
    #[test]
    fn a_merge_that_needs_the_attributes_of_the_branch_is_known_again_from_another_checkout() {
        let d = repo();
        let logs = tempfile::tempdir().unwrap();
        let dir = d.path();
        let main = git_in(dir, &["rev-parse", "main"]);
        git_in(dir, &["checkout", "-q", "fix/y"]);
        std::fs::write(dir.join(".gitattributes"), "a.txt merge=union\n").unwrap();
        git_in(dir, &["add", "-A"]);
        git_in(dir, &["commit", "-qm", "fix: both sides of a.txt stay"]);
        let cleared = git_in(dir, &["rev-parse", "HEAD"]);
        let subject = format!("Merge origin/main ({}) into fix/y", &main[..9]);
        let message = format!("{subject}\n\nPaddock-Member: main\nPaddock-Sync-Sha: {main}");
        git_in(dir, &["merge", "-q", "--no-ff", "-m", &message, "main"]);
        let head = git_in(dir, &["rev-parse", "HEAD"]);
        git_in(dir, &["checkout", "-q", "main"]);
        assert_eq!(ports_at(dir, logs.path()).merges_cleared(&head, &cleared, &main, "fix/y"), Ok(true));
    }

    /// The parents of a commit are read from the one line `rev-list --parents` prints; any other count is no merge of two.
    #[test]
    fn merge_parents_reads_exactly_two() {
        assert_eq!(merge_parents("h a b", "h"), Some(("a", "b")));
        assert_eq!(merge_parents("h a", "h"), None);
        assert_eq!(merge_parents("h", "h"), None);
        assert_eq!(merge_parents("h a b c", "h"), None);
        assert_eq!(merge_parents("x a b", "h"), None);
    }

    /// Only the message `land`'s own merge writes counts for a cleared head: its subject names main's commit and the branch, its trailers are
    /// the spec's, and what follows is exactly the answers the merge check regenerates for that merge (`Reverted:` and the `Hunks-dropped:`
    /// lines carried from the member's own commits), never a CI skip marker, never another line.
    #[test]
    fn only_lands_own_merge_message_is_accepted() {
        let main = "0123456789abcdef0123456789abcdef01234567";
        let spec_msg = format!("Merge origin/main (012345678) into fix/x\n\nPaddock-Member: main\nPaddock-Sync-Sha: {main}\n");
        let none: Vec<String> = Vec::new();
        assert!(is_lands_merge_message(&spec_msg, "fix/x", main, &none));
        // The answers the check regenerated, written in its order: `Reverted:` and a carried `Hunks-dropped:` line.
        let answers = vec![
            "Reverted: a.txt: why".to_string(),
            "Hunks-dropped: b/c.rs: the branch removed it on purpose".to_string(),
        ];
        let answered = format!("{spec_msg}{}\n", answers.join("\n"));
        assert!(
            is_lands_merge_message(&answered, "fix/x", main, &answers),
            "carried Hunks-dropped lines are the merge's own"
        );
        let bad_cases = [
            ("Merge main\n".to_string(), none.clone()),
            ("Merge origin/main (012345678) into fix/x\n".to_string(), none.clone()),
            (
                format!("Merge origin/main (012345678) into fix/y\n\nPaddock-Member: main\nPaddock-Sync-Sha: {main}\n"),
                none.clone(),
            ),
            (
                format!("Merge origin/main (999999999) into fix/x\n\nPaddock-Member: main\nPaddock-Sync-Sha: {main}\n"),
                none.clone(),
            ),
            (spec_msg.replace("fix/x\n", "fix/x [skip ci]\n"), none.clone()),
            (format!("{spec_msg}body [skip ci]\n"), none.clone()),
            (format!("{spec_msg}[ci skip]\n"), none.clone()),
            (format!("{spec_msg}[NO CI]\n"), none.clone()),
            (format!("{spec_msg}[skip actions]\n"), none.clone()),
            (format!("{spec_msg}[actions skip]\n"), none.clone()),
            (format!("{spec_msg}Co-Authored-By: someone <a@b.c>\n"), none.clone()),
            (format!("{spec_msg}Paddock-Reland: r1\n"), none.clone()),
            (format!("{spec_msg}paddock-reland: r1\n"), none.clone()),
            (format!("{spec_msg}paddock-member: fix/z\n"), none.clone()),
            (format!("{spec_msg}Paddock-Trial-Activate: dyno\n"), none.clone()),
            (format!("{spec_msg}\nfree text\n"), none.clone()),
            (spec_msg.replace("Member: main\n", "Member: fix/z\n"), none.clone()),
            (spec_msg.replace(main, "ffffffffffff"), none.clone()),
            (spec_msg.replace("Paddock-Member:", "paddock-member:"), none.clone()),
            // A line the check does not regenerate, whatever its shape, is not the merge's own.
            (format!("{spec_msg}Reverted: a.txt: why\n"), none.clone()),
            (format!("{spec_msg}Hunks-dropped: a.txt: why\n"), none.clone()),
            // Answers the message lacks, in another order, or changed.
            (spec_msg.clone(), answers.clone()),
            (format!("{spec_msg}{}\n{}\n", answers[1], answers[0]), answers.clone()),
            (
                format!("{spec_msg}Reverted: a.txt: other why\nHunks-dropped: b/c.rs: x\n"),
                answers.clone(),
            ),
            (format!("{answered}Reverted: z.txt: more\n"), answers.clone()),
            (format!("{}{}\n", spec_msg.trim_end(), answers[0]), vec![answers[0].clone()]),
        ];
        for (bad, regenerated) in &bad_cases {
            assert!(
                !is_lands_merge_message(bad, "fix/x", main, regenerated),
                "{bad:?} against {regenerated:?}"
            );
        }
        // The same answer carrying a skip marker is refused even when the check regenerated exactly that line.
        let marked = vec!["Reverted: a.txt: [ci skip]".to_string()];
        assert!(
            !is_lands_merge_message(&format!("{spec_msg}{}\n", marked[0]), "fix/x", main, &marked),
            "a skip marker in an answer"
        );
        let marked_hunks = vec!["Hunks-dropped: a.txt: [skip ci] reason".to_string()];
        assert!(!is_lands_merge_message(
            &format!("{spec_msg}{}\n", marked_hunks[0]),
            "fix/x",
            main,
            &marked_hunks
        ));
        // A main commit of fewer than nine characters names nothing (the subject carries nine); nine is the shortest that does.
        let short8 = &main[..8];
        let short_msg = format!("Merge origin/main ({short8}) into fix/x\n\nPaddock-Member: main\nPaddock-Sync-Sha: {short8}\n");
        assert!(!is_lands_merge_message(&short_msg, "fix/x", short8, &none), "eight characters");
        let nine = &main[..9];
        let nine_msg = format!("Merge origin/main ({nine}) into fix/x\n\nPaddock-Member: main\nPaddock-Sync-Sha: {nine}\n");
        assert!(is_lands_merge_message(&nine_msg, "fix/x", nine, &none), "nine characters");
    }

    /// P1-3: the second `prepare` of one landing (round 2, after main moved) reuses the slot this world holds; with one slot a second claim
    /// would find it held by this very landing and stop it.
    #[test]
    fn a_second_prepare_of_one_landing_reuses_its_slot_with_a_single_slot() {
        let d = repo();
        let logs = tempfile::tempdir().unwrap();
        let dir = d.path();
        let root = tempfile::tempdir().unwrap();
        git_in(dir, &["config", "paddock.worktreeRoot", root.path().join("wt").to_str().unwrap()]);
        git_in(dir, &["config", "paddock.landSlots", "1"]);
        let (x, y) = (git_in(dir, &["rev-parse", "fix/x"]), git_in(dir, &["rev-parse", "fix/y"]));
        let mut p = Real::new(
            dir.to_path_buf(),
            Duration::from_secs(120),
            logs.path().to_path_buf(),
            ("https://gitea.invalid".into(), "example/paddock".into()),
            PathBuf::from("paddock-dev"),
            None,
        );
        p.prepare("fix/x", &x).unwrap();
        let first = p.worktree.clone().unwrap();
        p.prepare("fix/x", &y).expect("round 2 reuses the held slot");
        assert_eq!(p.worktree.as_deref(), Some(first.as_path()));
        assert_eq!(git_in(&first, &["rev-parse", "HEAD"]), y, "switched to the new commit");
    }

    /// ER-33: the merge of main into a branch, against a real local repository: a merge commit with both parents and the subject
    /// integrators wrote by hand, made through the one merge entry; a conflict is undone, named by its files, and leaves the checkout
    /// as it was.
    #[test]
    fn main_is_merged_into_the_branch_as_one_merge_commit_and_a_conflict_is_undone() {
        let d = repo();
        let logs = tempfile::tempdir().unwrap();
        let dir = d.path();
        let main = git_in(dir, &["rev-parse", "main"]);
        git_in(dir, &["checkout", "-q", "--detach", "fix/x"]);
        let branch_tip = git_in(dir, &["rev-parse", "HEAD"]);
        let mut p = ports_at(dir, logs.path());
        let Merge::Made(head) = p.merge_main("fix/x", &main).unwrap() else {
            panic!("no merge commit")
        };
        assert_eq!(git_in(dir, &["rev-parse", "HEAD"]), head);
        assert_eq!(
            git_in(dir, &["rev-parse", &format!("{head}^1")]),
            branch_tip,
            "first parent: the branch"
        );
        assert_eq!(git_in(dir, &["rev-parse", &format!("{head}^2")]), main, "second parent: main");
        let subject = git_in(dir, &["log", "-1", "--format=%s", &head]);
        assert_eq!(subject, format!("Merge origin/main ({}) into fix/x", &main[..9]));
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "two\n");
        // The conflict: fix/y changed a.txt the other way.
        git_in(dir, &["checkout", "-q", "--detach", "fix/y"]);
        let before = git_in(dir, &["rev-parse", "HEAD"]);
        let got = p.merge_main("fix/y", &main).unwrap();
        assert_eq!(got, Merge::Conflict("a.txt".into()));
        assert!(
            crate::git_env::git()
                .args(["rev-parse", "-q", "--verify", "MERGE_HEAD"])
                .current_dir(dir)
                .output()
                .is_ok_and(|o| !o.status.success()),
            "no merge in progress"
        );
        assert_eq!(git_in(dir, &["rev-parse", "HEAD"]), before, "nothing was committed");
        assert_eq!(
            git_in(dir, &["status", "--porcelain", "--untracked-files=no"]),
            "",
            "the merge was undone"
        );
        // Which files conflict is not known: git reads the file order only when it shows a difference.
        git_in(dir, &["config", "diff.orderFile", "no-such-file"]);
        let why = p.merge_main("fix/y", &main).unwrap_err();
        assert!(why.contains("whether files conflict is not known"), "{why}");
    }

    /// Decision 811 through the real path: a landing tree whose register carries a record that main carries too, and one of its own.
    /// The real ports read both registers, remove only the used-up record in one commit that touches only docs/gates.toml, and a second
    /// run finds nothing more. Nothing is filled in by hand: the head, the commit and the register are what git and the tool made.
    #[test]
    fn a_used_up_growth_approval_is_removed_in_one_commit_and_the_branchs_own_stays() {
        let register = |records: &[(&str, &str)]| {
            let mut t = String::from("version = 1\n\n[[ratchet]]\nid = \"C1\"\napproved = \"user\"\n");
            for (c, d) in records {
                t.push_str(&format!(
                    "\n[[register_growth]]\ncheck = \"{c}\"\nby = \"user\"\ndate = \"2026-12-19\"\ncount = 1\ndigest = \"{d}\"\n"
                ));
            }
            t
        };
        let d = repo();
        let logs = tempfile::tempdir().unwrap();
        let dir = d.path();
        std::fs::create_dir_all(dir.join("docs")).unwrap();
        std::fs::write(dir.join("docs/gates.toml"), register(&[("C173", "aa")])).unwrap();
        git_in(dir, &["add", "-A"]);
        git_in(dir, &["commit", "-qm", "chore: main lands an approved growth"]);
        let main = git_in(dir, &["rev-parse", "HEAD"]);
        // The landing tree: main merged in, plus this branch's own approval of another check.
        std::fs::write(dir.join("docs/gates.toml"), register(&[("C173", "aa"), ("C139", "bb")])).unwrap();
        git_in(dir, &["commit", "-qam", "chore: the branch's own growth approval"]);
        let before = git_in(dir, &["rev-parse", "HEAD"]);
        let mut p = ports_at(dir, logs.path());
        let got = p.release_growth("fix/x", &main, &before).unwrap();
        assert_eq!(got.removed, vec![("C173".to_string(), "aa".to_string())]);
        assert_eq!(git_in(dir, &["rev-parse", "HEAD"]), got.head);
        assert_eq!(
            git_in(dir, &["rev-parse", &format!("{}^", got.head)]),
            before,
            "one commit on top of the head"
        );
        assert_eq!(
            git_in(dir, &["diff", "--name-only", &before, &got.head]),
            "docs/gates.toml",
            "only the register changed"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("docs/gates.toml")).unwrap(),
            register(&[("C139", "bb")]),
            "the branch's own record is untouched, byte for byte"
        );
        assert_eq!(git_in(dir, &["status", "--porcelain", "--untracked-files=no"]), "");
        let again = p.release_growth("fix/x", &main, &got.head).unwrap();
        assert_eq!(
            (again.head.as_str(), again.removed.len()),
            (got.head.as_str(), 0),
            "nothing more to remove"
        );
        // Main's register got broken, and the branch repairs it: what the one before it had is used up.
        let commit = |text: &str| {
            std::fs::write(dir.join("docs/gates.toml"), text).unwrap();
            git_in(dir, &["commit", "-qam", "chore: the register"]);
            git_in(dir, &["rev-parse", "HEAD"])
        };
        let broken = commit("[[");
        let repaired = commit(&register(&[("C139", "bb"), ("C1", "cc")]));
        let got = p.release_growth("fix/x", &broken, &repaired).unwrap();
        assert_eq!(got.removed, vec![("C139".to_string(), "bb".to_string())]);
        // No version of main's that can be read: which are used up is not known, and that is no "none".
        git_in(dir, &["checkout", "-q", "--orphan", "never"]);
        let never = commit("[[");
        let own = commit(&register(&[("C139", "bb")]));
        let why = p.release_growth("fix/x", &never, &own).unwrap_err();
        assert!(why.contains("every version before it"), "{why}");
    }

    /// A clone with a real `origin` (a bare repository in a temporary folder) that has a branch whose `docs/rules.md` numbers rule 130.
    fn repo_with_origin() -> (tempfile::TempDir, tempfile::TempDir) {
        let d = repo();
        let origin = tempfile::tempdir().unwrap();
        let dir = d.path();
        git_in(origin.path(), &["init", "-q", "--bare", "-b", "main"]);
        let url = origin.path().display().to_string();
        git_in(dir, &["remote", "add", "origin", &url]);
        git_in(dir, &["push", "-q", "origin", "main"]);
        git_in(dir, &["checkout", "-q", "-b", "fix/other", "main"]);
        std::fs::create_dir_all(dir.join("docs")).unwrap();
        std::fs::write(
            dir.join("docs/rules.md"),
            "# Rules\n\n129. **Old.** text\n130. **Taken by another branch.** text\n",
        )
        .unwrap();
        git_in(dir, &["add", "-A"]);
        git_in(dir, &["commit", "-qm", "docs: another branch numbers 130"]);
        git_in(dir, &["push", "-q", "origin", "fix/other"]);
        git_in(dir, &["checkout", "-q", "main"]);
        (d, origin)
    }

    /// The run of a landing names the main it fetched: `ci dispatch --landing` judges by that one whether land would still add a commit.
    #[test]
    fn the_run_names_the_main_that_was_fetched() {
        let (d, _origin) = repo_with_origin();
        let logs = tempfile::tempdir().unwrap();
        let mut p = ports_at(d.path(), logs.path());
        let main = p.fetch().unwrap();
        let args = p.landing_run("fix/x");
        let at = args.iter().position(|a| a == "--main").expect("--main");
        assert_eq!(args[at + 1], main, "{args:?}");
    }

    /// The nightly ran on main, so its red jobs are sorted with main's apps, not with those of the tree that is about to land.
    #[test]
    fn the_nightly_hold_reads_the_apps_of_main_not_of_the_tree_it_stands_in() {
        use crate::ci_runs::dispatch_guards::apps_on_main;
        let (d, _origin) = repo_with_origin();
        let dir = d.path();
        let contract = dir.join("apps/spare/paddock.ci.json");
        std::fs::create_dir_all(contract.parent().unwrap()).unwrap();
        std::fs::write(&contract, "{}").unwrap();
        git_in(dir, &["add", "-A"]);
        git_in(dir, &["commit", "-qm", "feat: an app"]);
        git_in(dir, &["push", "-q", "origin", "main"]);
        git_in(dir, &["checkout", "-q", "-b", "fix/no-app", "main"]);
        git_in(dir, &["rm", "-q", "-r", "apps"]);
        git_in(dir, &["commit", "-qm", "refactor: the app is gone"]);
        assert_eq!(apps_on_main(dir), Ok(["spare".to_string()].into()));
        // A commit that cannot be read is an error, never "no apps".
        let bare = repo();
        assert!(apps_on_main(bare.path()).unwrap_err().contains("origin/main"));
    }

    /// Debrief is red in the night: the branch that changes Debrief is refused, and the foundation's may land.
    #[test]
    fn an_apps_red_night_refuses_only_the_branches_that_change_it() {
        let (dir, night) = crate::ci_runs::nightly_hold::tests::debrief_is_red();
        let logs = tempfile::tempdir().unwrap();
        let mut p = ports_at(dir.path(), logs.path());
        let mut of = |head: &str| p.held_by(Ok(Some(night.clone())), "main", head);
        assert!(matches!(of("debrief"), Held::Refused(why) if why.contains("app debrief")));
        assert_eq!(of("foundation"), Held::Landable);
        assert_eq!(of("merged"), Held::Landable);
    }

    /// Item 3 through the real path: the numbers another branch took are read live from the real remote with the existing bulk reader, so a
    /// preparation that numbered 130 is told it was taken; and the read and the landing thread's fetch take turns on one repository-wide
    /// lock, so while one holds it the other is not started (it stops naming the lock) and neither is refused with "cannot lock ref".
    #[test]
    fn the_numbers_taken_on_origin_are_read_live_and_the_fetch_and_that_read_share_one_repository_lock() {
        let (d, _origin) = repo_with_origin();
        let logs = tempfile::tempdir().unwrap();
        let mut p = ports_at(d.path(), logs.path());
        let taken = p.taken_rule_numbers().unwrap();
        assert!(taken.contains(&130) && taken.contains(&129), "{taken:?}");
        let prepared = Prepared {
            branch: "b".into(),
            from: "f".into(),
            main: "m".into(),
            head: "h".into(),
            tool_main: "t".into(),
            tool_head: "t".into(),
            assigned: vec![("alpha".into(), 130)],
        };
        assert!(
            usable(&prepared, "b", "m", "f", &taken)
                .unwrap_err()
                .contains("NEW-alpha was numbered 130")
        );
        // The lock: held by another step, both calls stop at once (no wait) naming it; released, both run.
        p.lock_wait = Some(Duration::ZERO);
        let held = p.remote_lock().unwrap();
        let fetch = p.fetch().unwrap_err();
        let read = p.taken_rule_numbers().unwrap_err();
        for e in [&fetch, &read] {
            assert!(e.contains(REMOTE_LOCK) && e.contains("a read of the remote"), "{e}");
        }
        drop(held);
        assert!(p.fetch().is_ok(), "fetch runs once the lock is free");
        assert!(p.taken_rule_numbers().is_ok());
    }

    #[test]
    fn the_landing_files_its_fix_items_as_a_note_never_in_the_lessons_file() {
        let args = fix_items_args("abc", 7, Some("/r"));
        assert_eq!(args.last().map(String::as_str), Some("--note"), "{args:?}");
        assert!(
            args.windows(2).any(|w| w == ["--run", "7"]) && args.windows(2).any(|w| w == ["--root", "/r"]),
            "{args:?}"
        );
    }

    /// P2-7: the numbering's read of the remote takes the repository lock, but only when there is a placeholder to number. With the lock
    /// held by another step, a tree with a placeholder stops naming the lock (it goes red when the lock is taken out of `number_rules`),
    /// and a tree with none is not held up.
    #[test]
    fn the_numbering_takes_the_remote_lock_only_when_a_rule_is_to_be_numbered() {
        let (d, _origin) = repo_with_origin();
        let logs = tempfile::tempdir().unwrap();
        let dir = d.path();
        let mut p = ports_at(dir, logs.path());
        p.lock_wait = Some(Duration::ZERO);
        let head = git_in(dir, &["rev-parse", "HEAD"]);
        let held = p.remote_lock().unwrap();
        // No placeholder: no lock, nothing read, nothing numbered.
        std::fs::create_dir_all(dir.join("docs")).unwrap();
        std::fs::write(dir.join("docs/rules.md"), "# Rules\n\n129. **Old.** text\n").unwrap();
        git_in(dir, &["add", "docs/rules.md"]);
        let none = p.number_rules("fix/x", &head).unwrap();
        assert_eq!((none.head.as_str(), none.assigned.len()), (head.as_str(), 0));
        // A placeholder: the read of origin would fetch, so it waits for the lock and stops naming it.
        std::fs::write(
            dir.join("docs/rules.md"),
            "# Rules\n\n129. **Old.** text\nNEW-alpha. **A new rule.** text\n",
        )
        .unwrap();
        git_in(dir, &["add", "docs/rules.md"]);
        let e = p.number_rules("fix/x", &head).unwrap_err();
        assert!(e.contains(REMOTE_LOCK) && e.contains("a read of the remote"), "{e}");
        drop(held);
    }

    #[test]
    fn the_leftover_refs_are_the_branch_its_trial_and_throwaways_and_nothing_else() {
        let ls = "\
a1\trefs/heads/ci/one-command-land
a2\trefs/heads/trial/ci/one-command-land
a3\trefs/heads/throwaway/rule54-ci-one-command-land-8396815f1-shell-demo
a5\trefs/heads/ci/one-command-land-2
a6\trefs/heads/throwaway/rule54-ci-one-command-land-2-123456789-x
a7\trefs/heads/main
";
        let got = leftover_refs(ls, "ci/one-command-land");
        assert_eq!(
            got,
            [
                "refs/heads/ci/one-command-land",
                "refs/heads/throwaway/rule54-ci-one-command-land-8396815f1-shell-demo",
                "refs/heads/trial/ci/one-command-land",
            ],
            "neither the other branch ci/one-command-land-2 nor its throwaway is listed: {got:?}"
        );
    }

    /// The command line `./dev land` builds is read by the tool's own parser, which must see the land set.
    #[test]
    fn the_land_push_check_is_read_by_the_tools_own_parser() {
        use clap::CommandFactory;
        let argv = std::iter::once("dev".to_string()).chain(push_check_args("/t/bin"));
        let m = crate::cli::Cli::command()
            .try_get_matches_from(argv)
            .unwrap_or_else(|e| panic!("the tool's own parser refuses the land's push check: {e}"));
        let (check, m) = m.subcommand().expect("a command");
        assert_eq!(check, "check");
        let (pre_push, m) = m.subcommand().expect("the pre-push command");
        assert_eq!(pre_push, "pre-push");
        let set = m.get_one::<crate::pre_push::train_split::RowSet>("set").copied();
        assert_eq!(set, Some(crate::pre_push::train_split::RowSet::Land));
        // An older `./dev land` gives the lane of the queue to the tool of the tree it lands, for its own rows and the `goldens` child.
        for old in ["dev check --pre-push --set land --priority train", "dev gen check --priority train"] {
            let read = crate::cli::Cli::command().try_get_matches_from(old.split(' '));
            assert!(read.is_ok(), "{old}: {read:?}");
        }
    }

    /// Decision 788 b: the push check runs the fast rows only, and what it left to the landing run is said as skipped, never as passed.
    #[test]
    fn the_land_push_check_runs_the_fast_set_and_names_the_rows_it_skipped_never_as_passed() {
        let args = push_check_args("/t/bin");
        assert_eq!(args, ["check", "--pre-push", "--set", "land", "--tree-tool", "/t/bin"]);
        let reason = crate::pre_push::skip::SkipReason::NotHere(crate::pre_push::skip::NotHere::LandingCi).text();
        let log = format!(
            "ok            fmt crates                         1.0 s run\n\
             skip          tests crates                       {reason}\n\
             skip          tests tools/paddock-dev            {reason}\n\
             skip          doctests                           doctests: off\n\
             pre-push: 27 passed, 0 failed, 0 not measured, 0 accepted, 0 broken, 8 skipped, 1 inactive\n"
        );
        let said = push_check_detail(&log);
        assert!(said.contains("27 passed"), "{said}");
        assert!(
            said.contains("SKIPPED here") && said.contains("not passed") && said.contains("tests crates, tests tools/paddock-dev"),
            "{said}"
        );
        assert!(
            !said.contains("doctests"),
            "only the rows left to the landing run are named: {said}"
        );
        assert!(push_check_detail("pre-push: 3 passed, 0 failed\n").contains("no host-test row was due"));
    }

    #[test]
    fn landing_held_is_read_from_its_exit_and_anything_but_0_or_5_is_not_held() {
        assert_eq!(held_of(Some(0), "w".into()), Held::Landable);
        assert_eq!(held_of(Some(5), "w".into()), Held::Refused("w".into()));
        for code in [Some(6), Some(1), Some(2), None] {
            assert_eq!(held_of(code, "w".into()), Held::NotHeld("w".into()), "{code:?}");
        }
    }

    #[test]
    fn rule_54_runs_gates_off_only_when_the_counting_run_tested_every_app_it_builds() {
        let set = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<BTreeSet<String>>();
        let apps = |a: &[&str]| a.iter().map(|s| s.to_string()).collect::<Vec<String>>();
        // Today's double pass: the demos ran gates off, the counting run had not tested them, landing-held refused, a gated pass followed.
        assert_eq!(gates_for(&apps(&["shell-demo", "workbench-demo"]), &set(&[])), Gates::On);
        assert_eq!(
            gates_for(&apps(&["shell-demo", "workbench-demo"]), &set(&["shell-demo"])),
            Gates::On
        );
        assert_eq!(gates_for(&apps(&["shell-demo"]), &set(&["shell-demo", "dyno"])), Gates::Off);
        assert_eq!(gates_for(&[], &set(&["dyno"])), Gates::On, "nothing to build: the default");
        let plan = serde_json::json!({"apps": [
            {"app": "shell-demo", "workflow": "shell-demo-release.yml", "verdict": "not measured"},
            {"app": "dyno", "workflow": null, "verdict": "skipped"},
        ]});
        assert_eq!(rule54_targets(&plan).unwrap(), ["shell-demo"]);
        assert!(rule54_targets(&serde_json::json!({})).is_err());
    }

    /// The merges of main in a branch, in a real scratch repository: two on its line, one in a merged sub-branch, a merge of
    /// something that is not main (left out), and a commit after the last merge (the head is not a merge itself).
    #[test]
    fn every_merge_the_branch_adds_is_selected_once_and_main_own_merges_are_not() {
        let logs = tempfile::tempdir().unwrap();
        let d = repo();
        let dir = d.path();
        git_in(dir, &["checkout", "-q", "-b", "br", "main"]);
        std::fs::write(dir.join("b1.txt"), "b1").unwrap();
        git_in(dir, &["add", "b1.txt"]);
        git_in(dir, &["commit", "-q", "-m", "feat: b1"]);
        let b1 = git_in(dir, &["rev-parse", "HEAD"]);
        let main_commit = |file: &str| {
            git_in(dir, &["checkout", "-q", "main"]);
            std::fs::write(dir.join(file), file).unwrap();
            git_in(dir, &["add", file]);
            git_in(dir, &["commit", "-q", "-m", &format!("chore: {file}")]);
            git_in(dir, &["checkout", "-q", "br"]);
        };
        main_commit("m1.txt");
        git_in(dir, &["merge", "-q", "--no-ff", "-m", "Merge main 1", "main"]);
        let merge1 = git_in(dir, &["rev-parse", "HEAD"]);
        git_in(dir, &["checkout", "-q", "-b", "side", &b1]);
        std::fs::write(dir.join("s.txt"), "s").unwrap();
        git_in(dir, &["add", "s.txt"]);
        git_in(dir, &["commit", "-q", "-m", "feat: side"]);
        git_in(dir, &["checkout", "-q", "br"]);
        git_in(dir, &["merge", "-q", "--no-ff", "-m", "Merge side", "side"]);
        let merge_side = git_in(dir, &["rev-parse", "HEAD"]);
        main_commit("m2.txt");
        git_in(dir, &["merge", "-q", "--no-ff", "-m", "Merge main 2", "main"]);
        let merge2 = git_in(dir, &["rev-parse", "HEAD"]);
        // A sub-branch that took main in on its own and was merged into the branch: its merge of main is off the first-parent line.
        main_commit("m3.txt");
        git_in(dir, &["checkout", "-q", "-b", "sub", &merge2]);
        std::fs::write(dir.join("sub.txt"), "sub").unwrap();
        git_in(dir, &["add", "sub.txt"]);
        git_in(dir, &["commit", "-q", "-m", "feat: sub"]);
        git_in(dir, &["merge", "-q", "--no-ff", "-m", "Merge main 3", "main"]);
        let merge3 = git_in(dir, &["rev-parse", "HEAD"]);
        git_in(dir, &["checkout", "-q", "br"]);
        std::fs::write(dir.join("br-after.txt"), "br").unwrap();
        git_in(dir, &["add", "br-after.txt"]);
        git_in(dir, &["commit", "-q", "-m", "feat: br after"]);
        git_in(dir, &["merge", "-q", "--no-ff", "-m", "Merge sub", "sub"]);
        let merge_sub = git_in(dir, &["rev-parse", "HEAD"]);
        // A merge main made itself (a topic branch landed on main), which the branch then takes in with main: not the branch's own.
        git_in(dir, &["checkout", "-q", "-b", "topic", "main"]);
        std::fs::write(dir.join("topic.txt"), "t").unwrap();
        git_in(dir, &["add", "topic.txt"]);
        git_in(dir, &["commit", "-q", "-m", "feat: topic"]);
        git_in(dir, &["checkout", "-q", "main"]);
        git_in(dir, &["merge", "-q", "--no-ff", "-m", "Merge topic", "topic"]);
        let mains_own = git_in(dir, &["rev-parse", "HEAD"]);
        git_in(dir, &["checkout", "-q", "br"]);
        git_in(dir, &["merge", "-q", "--no-ff", "-m", "Merge main 4", "main"]);
        let merge4 = git_in(dir, &["rev-parse", "HEAD"]);
        std::fs::write(dir.join("after.txt"), "after").unwrap();
        git_in(dir, &["add", "after.txt"]);
        git_in(dir, &["commit", "-q", "-m", "fix: after the merge"]);
        let head = git_in(dir, &["rev-parse", "HEAD"]);
        let main = git_in(dir, &["rev-parse", "main"]);
        let mut r = ports_at(dir, logs.path());
        // Order is git's (commit dates, equal inside one test second): the set is what counts.
        let mut found = r.merges_to_check(&head, &main).unwrap();
        found.sort();
        let mut want = vec![merge1, merge2, merge3, merge4, merge_side, merge_sub];
        want.sort();
        assert_eq!(
            found, want,
            "every merge the branch adds, with a commit after and one off the first-parent line"
        );
        assert!(!found.contains(&mains_own), "a merge main made itself is not the branch's own");
        // the control: a branch that has no merge
        assert_eq!(r.merges_to_check(&b1, &main).unwrap(), Vec::<String>::new());
    }

    /// The recorded pass of a head: none, one measured from another base, the landing's own (land set), and a head that changes the tool.
    #[test]
    fn a_pass_record_stands_for_the_push_check_only_for_this_commit_this_base_and_a_head_that_leaves_the_tool_alone() {
        let logs = tempfile::tempdir().unwrap();
        let d = repo();
        let dir = d.path();
        let old = git_in(dir, &["rev-parse", "main"]);
        git_in(dir, &["checkout", "-q", "main"]);
        std::fs::write(dir.join("newer.txt"), "n").unwrap();
        // The tool's input list at every commit (the hash reads it with `git show <rev>:...`): the tool's folder.
        std::fs::create_dir_all(dir.join("tools/paddock-dev")).unwrap();
        std::fs::write(dir.join("tools/paddock-dev/inputs.txt"), "tools/paddock-dev\n").unwrap();
        git_in(dir, &["add", "newer.txt", "tools/paddock-dev/inputs.txt"]);
        git_in(dir, &["commit", "-q", "-m", "chore: newer"]);
        let newer = git_in(dir, &["rev-parse", "HEAD"]);
        git_in(dir, &["checkout", "-q", "-b", "h1", &newer]);
        std::fs::write(dir.join("h1.txt"), "h").unwrap();
        git_in(dir, &["add", "h1.txt"]);
        git_in(dir, &["commit", "-q", "-m", "feat: h1"]);
        let head = git_in(dir, &["rev-parse", "HEAD"]);
        git_in(dir, &["checkout", "-q", "-b", "h2", &newer]);
        std::fs::create_dir_all(dir.join("tools/paddock-dev/src")).unwrap();
        std::fs::write(dir.join("tools/paddock-dev/src/x.rs"), "x").unwrap();
        git_in(dir, &["add", "tools/paddock-dev/src/x.rs"]);
        git_in(dir, &["commit", "-q", "-m", "feat: the tool changes"]);
        let tool_head = git_in(dir, &["rev-parse", "HEAD"]);
        let state = crate::git::state_dir(crate::kept_names::For::Kept(crate::kept_names::Kept::PrePushState), dir);
        let pass = |sha: &str| {
            paddock_cli::measure(
                paddock_cli::CheckId::new("pre-push"),
                crate::subject::subject_of(dir, Some(sha)),
                crate::pre_push::exec::tool(),
                paddock_cli::outcome::UnixSeconds(1),
                || Ok(Vec::new()),
            )
        };
        let mut r = ports_at(dir, logs.path());
        assert_eq!(r.pass_record(&head, &newer).unwrap(), None, "no record");
        let write = |sha: &str, scope, stage: &str| {
            let extra = serde_json::json!({ crate::pre_push::known::STAGE: stage });
            crate::pre_push::known::write_record_with(dir, &state, sha, &newer, &[], 1, &pass(sha), scope, extra).unwrap();
        };
        let (full, land) = (crate::pre_push::known::Scope::Full, crate::pre_push::known::Scope::Land);
        crate::pre_push::known::write_record_scoped(dir, &state, &head, &newer, &[], 1, &pass(&head), land).unwrap();
        assert_eq!(r.pass_record(&head, &newer).unwrap(), None, "an older record names no stage");
        write(&head, full, "branch-push");
        assert_eq!(
            r.pass_record(&head, &newer).unwrap(),
            None,
            "a push took a missing approval for a warning"
        );
        write(&head, land, "landing");
        let said = r.pass_record(&head, &newer).unwrap().expect("the landing's own record counts");
        assert!(said.contains("record"), "{said}");
        assert_eq!(
            r.pass_record(&head, &old).unwrap(),
            None,
            "a record measured from a newer base does not stand for an older one"
        );
        write(&tool_head, land, "landing");
        assert_eq!(
            r.pass_record(&tool_head, &newer).unwrap(),
            None,
            "a head whose tool inputs differ from main's is always checked"
        );
    }

    /// A landing worktree for the prerequisites tests: stand-in tools that record every call (ER-14: nothing builds), a `./dev` wrapper that
    /// names the stand-in, and `docs/generators.toml` (`generators`) beside the real prerequisites register, committed on `side`.
    /// Returns the calls file and the commit.
    #[cfg(unix)]
    fn prerequisites_fixture(dir: &Path, generators: &str, committed: &[(&str, &str)]) -> (PathBuf, String) {
        let calls = dir.join("calls.log");
        let tool = dir.join("stand-in-tool");
        paddock_testkit::exe::write_program(
            &tool,
            format!(
                "#!/bin/sh\necho \"$@\" >> '{}'\nif [ \"$1\" = self ]; then echo 'embedded abc123'; fi\nexit 0\n",
                calls.display()
            ),
        )
        .unwrap();
        paddock_testkit::exe::write_program(dir.join("dev"), format!("#!/bin/sh\necho '{}'\nexit 0\n", tool.display())).unwrap();
        git_in(dir, &["checkout", "-q", "-b", "side", "main"]);
        std::fs::create_dir_all(dir.join("docs/g")).unwrap();
        std::fs::write(dir.join("docs/generators.toml"), generators).unwrap();
        std::fs::write(
            dir.join("docs/prerequisites.toml"),
            include_str!("../../../../docs/prerequisites.toml"),
        )
        .unwrap();
        let mut add = vec!["add", "docs/generators.toml", "docs/prerequisites.toml"];
        for (path, text) in committed {
            std::fs::write(dir.join(path), text).unwrap();
            add.push(path);
        }
        git_in(dir, &add);
        git_in(dir, &["commit", "-q", "-m", "chore: registry"]);
        (calls, git_in(dir, &["rev-parse", "HEAD"]))
    }

    #[cfg(unix)]
    const GENERATOR_G: &str = "version = 1\n\n[[generator]]\nid = \"g\"\nwhat = \"x\"\ncheck = [\"true\"]\nregenerate = \"none: x\"\npaths = [\"docs/g/**\"]\ncost = \"fast\"\nneeds = [\"libduckdb\"]\n";

    /// The paths of a long change are read in full and a rename counts under both names (the merge check's own lister): 1,300 files whose
    /// marked one sorts first (a tail of 64 KiB of `git diff --name-only` cut it silently, so `libduckdb` was never asked for), and a file
    /// moved out of a marked folder, whose old path only a rename-aware diff hides.
    #[cfg(unix)]
    #[test]
    fn a_long_change_and_a_rename_still_name_the_prerequisites_their_paths_make_due() {
        let logs = tempfile::tempdir().unwrap();
        // 1,300 names of about 60 bytes are over 64 KiB; `docs/g/` sorts before `docs/many/`.
        let long = |dir: &Path| {
            std::fs::create_dir_all(dir.join("docs/many")).unwrap();
            for i in 0..1300 {
                std::fs::write(
                    dir.join(format!(
                        "docs/many/file-{i:04}-with-a-long-name-to-pad-the-list-out-over-the-limit.txt"
                    )),
                    "x",
                )
                .unwrap();
            }
            std::fs::write(dir.join("docs/g/first.txt"), "x").unwrap();
        };
        let d = repo();
        let dir = d.path();
        let (calls, base) = prerequisites_fixture(dir, GENERATOR_G, &[]);
        long(dir);
        git_in(dir, &["add", "-A", "docs"]);
        git_in(dir, &["commit", "-q", "-m", "feat: many files"]);
        let head = git_in(dir, &["rev-parse", "HEAD"]);
        let mut r = ports_at(dir, logs.path());
        r.tool = dir.join("stand-in-tool");
        let said = r.prerequisites_ready(&base, &head).unwrap();
        assert!(
            said.contains("--needs libduckdb"),
            "the marked file of a long list was not seen: {said}"
        );
        assert!(
            std::fs::read_to_string(&calls)
                .unwrap()
                .lines()
                .any(|l| l.trim() == "worktree ready --needs libduckdb")
        );
        // The rename: the old path is in the marked folder, the new one is not.
        let d = repo();
        let dir = d.path();
        let (_calls, base) = prerequisites_fixture(
            dir,
            GENERATOR_G,
            &[("docs/g/old.txt", "same text\nover several lines\nso git sees a rename\n")],
        );
        std::fs::create_dir_all(dir.join("elsewhere")).unwrap();
        git_in(dir, &["mv", "docs/g/old.txt", "elsewhere/new.txt"]);
        git_in(dir, &["commit", "-q", "-m", "refactor: move it out"]);
        let head = git_in(dir, &["rev-parse", "HEAD"]);
        let mut r = ports_at(dir, logs.path());
        r.tool = dir.join("stand-in-tool");
        let said = r.prerequisites_ready(&base, &head).unwrap();
        assert!(said.contains("--needs libduckdb"), "the old name of a rename was not seen: {said}");
    }

    /// A register that cannot be read is no ready tree: the step ends not measured with the reason, never as "ready". Control: the same
    /// change with a readable register is made.
    #[cfg(unix)]
    #[test]
    fn an_unreadable_generator_register_ends_the_step_as_an_error_not_as_ready() {
        let logs = tempfile::tempdir().unwrap();
        let d = repo();
        let dir = d.path();
        let (calls, base) = prerequisites_fixture(dir, "this is not toml [[", &[]);
        std::fs::write(dir.join("docs/g/x.txt"), "x").unwrap();
        git_in(dir, &["add", "docs/g/x.txt"]);
        git_in(dir, &["commit", "-q", "-m", "feat: x"]);
        let head = git_in(dir, &["rev-parse", "HEAD"]);
        let mut r = ports_at(dir, logs.path());
        r.tool = dir.join("stand-in-tool");
        let err = r.prerequisites_ready(&base, &head).unwrap_err();
        assert!(err.contains("could not be read") && err.contains("gen check"), "{err}");
        assert!(
            !calls.try_exists().unwrap(),
            "nothing was made: {:?}",
            std::fs::read_to_string(&calls)
        );
    }

    /// The real path of the two new steps, with a stand-in `./dev` in the landing worktree (ER-14: nothing builds, nothing is installed):
    /// `--print-binary` names a stand-in tool, and that tool records every call it gets. The tool is asked before anything else, once, and
    /// `worktree ready` runs through it (the eager prerequisites); a wrapper that names no binary is the failure of the tool step, with
    /// nothing run through any tool.
    #[cfg(unix)]
    #[test]
    fn the_trees_tool_is_asked_for_once_and_worktree_ready_runs_through_it_and_a_missing_tool_is_an_error_before_any_check() {
        let write_exec = |path: &Path, text: &str| {
            paddock_testkit::exe::write_program(path, text).unwrap();
        };
        let d = repo();
        let logs = tempfile::tempdir().unwrap();
        let dir = d.path();
        let calls = dir.join("calls.log");
        let tool = dir.join("stand-in-tool");
        write_exec(
            &tool,
            &format!(
                "#!/bin/sh\necho \"$@\" >> '{}'\nif [ \"$1\" = self ]; then echo 'embedded abc123'; fi\nexit 0\n",
                calls.display()
            ),
        );
        // A wrapper that names no binary: the tool step fails, and nothing was started through any tool.
        write_exec(&dir.join("dev"), "#!/bin/sh\necho 'no binary here'\nexit 0\n");
        let head = git_in(dir, &["rev-parse", "HEAD"]);
        let main = git_in(dir, &["rev-parse", "main"]);
        let mut r = ports_at(dir, logs.path());
        let err = r.tree_tool_ready(&head).unwrap_err();
        assert!(err.contains("named no binary"), "{err}");
        assert!(!calls.try_exists().unwrap(), "no tool was started");
        // A wrapper that names the stand-in: made once, then `worktree ready` through it.
        write_exec(&dir.join("dev"), &format!("#!/bin/sh\necho '{}'\nexit 0\n", tool.display()));
        let mut r = ports_at(dir, logs.path());
        let said = r.tree_tool_ready(&head).unwrap();
        assert!(said.contains("abc123"), "{said}");
        // The eager prerequisites go through main's tool (`self.tool`), never the merged tree's: a stand-in records what it is asked.
        let own_calls = dir.join("own-calls.log");
        let own_tool = dir.join("stand-in-main-tool");
        write_exec(&own_tool, &format!("#!/bin/sh\necho \"$@\" >> '{}'\nexit 0\n", own_calls.display()));
        r.tool = own_tool;
        let made = r.prerequisites_ready(&main, &head).unwrap();
        assert!(made.contains("worktree ready"), "{made}");
        assert!(
            std::fs::read_to_string(&own_calls)
                .unwrap()
                .lines()
                .any(|l| l.trim() == "worktree ready"),
            "the eager prerequisites are made with main's tool"
        );
        r.tree_tool_ready(&head).unwrap();
        let log = std::fs::read_to_string(&calls).unwrap();
        assert_eq!(
            log.lines().filter(|l| l.starts_with("self hash")).count(),
            1,
            "the tool is asked once per head: {log}"
        );
        assert!(
            !log.lines().any(|l| l.trim() == "worktree ready"),
            "the merged tree's tool makes no eager prerequisite (it would rewrite the shared cargo config for an unlanded branch): {log}"
        );
    }

    /// The installed `run` is renewed by the merged tree's own tool at every landing, into the folder it is in: what an earlier landing failed
    /// to do is done by the next. A stand-in records what it is asked.
    #[cfg(unix)]
    #[test]
    fn what_is_installed_of_run_is_renewed_by_the_tool_that_landed() {
        let d = repo();
        let logs = tempfile::tempdir().unwrap();
        let (dir, front) = (d.path(), logs.path().join("front"));
        let calls = logs.path().join("calls.log");
        let tool = logs.path().join("stand-in-tool");
        let write_exec = |path: &Path, text: String| {
            paddock_testkit::exe::write_program(path, text).unwrap();
        };
        let answers = |code: i32| {
            write_exec(
                &tool,
                format!(
                    "#!/bin/sh\n[ \"$1\" = self ] && {{ echo 'embedded abc123'; exit 0; }}\necho \"$@\" >> '{}'\necho '3 command rules in force'\nexit {code}\n",
                    calls.display()
                ),
            )
        };
        answers(0);
        write_exec(&dir.join("dev"), format!("#!/bin/sh\necho '{}'\n", tool.display()));
        let old = git_in(dir, &["rev-parse", "HEAD"]);
        let commit = |file: &str| {
            std::fs::create_dir_all(dir.join(file).parent().unwrap()).unwrap();
            std::fs::write(dir.join(file), "x").unwrap();
            git_in(dir, &["add", file]);
            git_in(dir, &["commit", "-q", "-m", "x"]);
            git_in(dir, &["rev-parse", "HEAD"])
        };
        let other = commit("docs/x.md");
        let rules = commit(".agent-commands.toml");
        let program = commit("crates/paddock-run/src/x.rs");
        let mut r = ports_at(dir, logs.path());
        assert!(r.renew_front(&other, &rules).unwrap_err().contains("home folder"));
        r.front = Some(front.clone());
        assert_eq!(r.renew_front(&old, &other).unwrap(), Front::Same);
        assert!(matches!(r.renew_front(&other, &rules).unwrap(), Front::NotThere(_)));
        assert!(!calls.try_exists().unwrap());
        // The disk behind the folder is away: not "nothing is installed".
        std::os::unix::fs::symlink(logs.path().join("away"), &front).unwrap();
        for (from, to) in [(&old, &other), (&other, &rules)] {
            let why = r.renew_front(from, to).unwrap_err();
            assert!(why.contains("leads to nothing"), "{why}");
        }
        std::fs::remove_file(&front).unwrap();
        std::fs::create_dir_all(&front).unwrap();
        std::fs::write(front.join("devkit-front.json"), "{}").unwrap();
        for (from, to) in [(&old, &other), (&other, &rules), (&rules, &program)] {
            let said = r.renew_front(from, to).unwrap();
            assert!(matches!(&said, Front::Renewed(s) if s.contains("3 command rules")), "{said:?}");
        }
        let asked = |to: &str| {
            let (front, dir) = (front.display(), dir.display());
            format!("run front install {front} --rules {dir} --landed {to}\n")
        };
        let all = [&other, &rules, &program].map(|to| asked(to)).concat();
        assert_eq!(std::fs::read_to_string(&calls).unwrap(), all);
        answers(77);
        let why = r.renew_front(&rules, &program).unwrap_err();
        let step = paddock_run::program::renew_step("./dev run", dir, &front, dir);
        assert!(why.contains("ended exit 77") && why.contains(&step), "{why}");
        assert!(step.contains("is the main checkout") && !step.contains("git checkout"), "{step}");
    }

    /// The merge check reads git alone: the generators of the merged tree are judged by its own tool (the `goldens` row), never by
    /// main's reader of a register the branch may have changed. A stand-in records what it is asked (ER-14: nothing builds).
    #[cfg(unix)]
    #[test]
    fn the_merge_check_leaves_the_generators_to_the_trees_own_tool() {
        let d = repo();
        let logs = tempfile::tempdir().unwrap();
        let (calls, _) = prerequisites_fixture(d.path(), GENERATOR_G, &[]);
        let mut r = ports_at(d.path(), logs.path());
        r.tool = d.path().join("stand-in-tool");
        r.merge_check(&["abc123".to_string(), "fed987".to_string()]).unwrap();
        let log = std::fs::read_to_string(&calls).unwrap();
        assert_eq!(log.trim(), "merge check abc123 fed987 --no-generators");
    }

    /// Decision 618: a landing's folder is kept 14 days whatever their number, so 21 folders with the oldest one day old lose none.
    #[test]
    fn claim_and_prune_keeps_a_day_old_folder_beyond_the_newest_twenty() {
        let root = tempfile::tempdir().unwrap();
        let now = std::time::SystemTime::now();
        let mut made = Vec::new();
        for i in 0..21u64 {
            let d = root.path().join(format!("land-{i:02}"));
            std::fs::create_dir(&d).unwrap();
            std::fs::write(d.join("events.clef"), "x").unwrap();
            // Oldest first: the first is a day old, the rest minutes.
            let age = if i == 0 { 24 * 3600 } else { (21 - i) * 60 };
            paddock_testkit::file_time::set_folder_time(&d, now - std::time::Duration::from_secs(age));
            made.push(d);
        }
        let mine = root.path().join("land-new");
        std::fs::create_dir(&mine).unwrap();
        claim_and_prune(&mine);
        assert!(
            made.iter().all(|d| d.try_exists().unwrap()),
            "no folder under 14 days old is removed: {made:?}"
        );
        assert!(mine.try_exists().unwrap());
    }

    /// A clone with a local bare `origin` (ER-14: never a real service): `main` moved twice after `fix/a` left it, and `fix/a` merged main
    /// both times (its own first commit is dated 2026-01-02); `fix/b` touches another file; `fix/c` touches `a.txt` like `fix/a`; `fix/d`
    /// touches `m.txt` like main's first move. Built once per machine; each test copies it and points `origin` at its own copy.
    fn queue_repo() -> tempfile::TempDir {
        let t = paddock_testkit::git_fixture::template("land-preflight-queue", include_str!("real.rs"), |build, _ready| {
            let (origin, work) = (build.join("origin.git"), build.join("work"));
            git_in(build, &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
            git_in(build, &["init", "-q", "-b", "main", work.to_str().unwrap()]);
            paddock_testkit::git_fixture::lf_only(&work);
            let cfg = work.join(".git").join("config");
            let text = std::fs::read_to_string(&cfg).unwrap();
            std::fs::write(
                &cfg,
                format!("{text}[user]\n\tname = t\n\temail = t@example.invalid\n[commit]\n\tgpgsign = false\n"),
            )
            .unwrap();
            let commit = |date: &str, msg: &str| {
                let out = crate::git_env::git()
                    .args(["commit", "-qam", msg])
                    .env("GIT_AUTHOR_DATE", date)
                    .env("GIT_COMMITTER_DATE", date)
                    .current_dir(&work)
                    .output()
                    .unwrap();
                assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            };
            for f in ["a.txt", "b.txt", "m.txt", "n.txt"] {
                std::fs::write(work.join(f), "base\n").unwrap();
            }
            git_in(&work, &["add", "-A"]);
            git_in(&work, &["commit", "-qm", "chore: base"]);
            let base = git_in(&work, &["rev-parse", "HEAD"]);
            for (name, file, text) in [
                ("fix/a", "a.txt", "from a\n"),
                ("fix/b", "b.txt", "from b\n"),
                ("fix/c", "a.txt", "from c\n"),
                ("fix/d", "m.txt", "from d\n"),
            ] {
                git_in(&work, &["checkout", "-q", "-b", name, &base]);
                std::fs::write(work.join(file), text).unwrap();
                commit("2026-01-02T03:04:05+00:00", &format!("fix: {name}"));
            }
            git_in(&work, &["checkout", "-q", "main"]);
            std::fs::write(work.join("m.txt"), "main one\n").unwrap();
            commit("2026-01-03T00:00:00+00:00", "feat: main moves");
            git_in(&work, &["checkout", "-q", "fix/a"]);
            git_in(&work, &["merge", "-q", "--no-ff", "-m", "Merge main into fix/a", "main"]);
            git_in(&work, &["checkout", "-q", "main"]);
            std::fs::write(work.join("n.txt"), "main two\n").unwrap();
            commit("2026-01-04T00:00:00+00:00", "feat: main moves again");
            git_in(&work, &["checkout", "-q", "fix/a"]);
            git_in(&work, &["merge", "-q", "--no-ff", "-m", "Merge main into fix/a again", "main"]);
            git_in(&work, &["checkout", "-q", "main"]);
            git_in(&work, &["remote", "add", "origin", origin.to_str().unwrap()]);
            git_in(&work, &["push", "-q", "origin", "main", "fix/a", "fix/b", "fix/c", "fix/d"]);
        });
        let d = tempfile::tempdir().unwrap();
        paddock_testkit::git_fixture::copy_tree(&t, d.path());
        git_in(
            &d.path().join("work"),
            &["remote", "set-url", "origin", d.path().join("origin.git").to_str().unwrap()],
        );
        d
    }

    /// The real preflight on a real queue: a clean branch that merged main twice, one that conflicts with an earlier queued branch, one
    /// that conflicts with main, and one that does not exist (its line alone is `not measured`, the others are still judged).
    #[test]
    fn the_real_preflight_judges_each_branch_and_a_missing_one_only_for_itself() {
        let d = queue_repo();
        let logs = tempfile::tempdir().unwrap();
        let mut p = ports_at(&d.path().join("work"), logs.path());
        let queue: Vec<String> = ["fix/a", "fix/missing", "fix/b", "fix/c", "fix/d"].map(String::from).to_vec();
        let lines = p.preflight(&queue).unwrap();
        assert_eq!(lines.len(), 5, "{lines:?}");
        assert_eq!(lines[0], preflight::Line::Ok("fix/a".into()));
        assert!(
            matches!(&lines[1], preflight::Line::NotMeasured { branch, .. } if branch == "fix/missing"),
            "{lines:?}"
        );
        assert_eq!(lines[2], preflight::Line::Ok("fix/b".into()));
        assert_eq!(
            lines[3],
            preflight::Line::ConflictWith {
                branch: "fix/c".into(),
                other: "fix/a".into(),
                paths: vec!["a.txt".into()]
            }
        );
        assert_eq!(
            lines[4],
            preflight::Line::ConflictMain {
                branch: "fix/d".into(),
                paths: vec!["m.txt".into()]
            }
        );
        // Nothing was written to a ref or the checkout.
        let work = d.path().join("work");
        assert_eq!(git_in(&work, &["status", "--porcelain"]), "");
    }

    /// The record's start: the head, and the author time of the branch's own first commit even after it merged main twice.
    #[test]
    fn the_real_record_start_is_the_branchs_own_first_commit_after_two_merges_of_main() {
        let d = queue_repo();
        let logs = tempfile::tempdir().unwrap();
        let mut p = ports_at(&d.path().join("work"), logs.path());
        p.fetch().unwrap();
        let start = p.record_start("fix/a").unwrap();
        assert_eq!(
            start.head,
            git_in(&d.path().join("work"), &["rev-parse", "refs/remotes/origin/fix/a"])
        );
        assert_eq!(start.first_commit_at.as_deref(), Some("2026-01-02T03:04:05Z"));
        assert!(p.record_start("fix/missing").is_err());
    }
}
