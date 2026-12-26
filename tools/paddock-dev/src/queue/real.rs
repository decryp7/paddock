// ci-runs-reader: the queue lists the runs of its train head (running, finished, failed) to take its next step; the landing verdict is ./dev ci verdict (ci_runs::verdict)
//! The real adapters of the queue's ports: Gitea through [`crate::pr::gitea::Api`], git in the queue's own clone, and CI through
//! `ci dispatch`, `ci verdict` and `ci triage`. No logic of the queue lives here; the decisions are in [`super::tick`].
//!
//! **No code of a pull request runs in this process or in any child of it.** git runs with hooks off (`core.hooksPath=/dev/null`),
//! no file transport (`protocol.file.allow=never`), no global or system configuration and no filter driver (a fresh clone has
//! none, and the repository cannot define one); the merges are made in the queue's own clone of an explicit URL, never in the job's
//! checkout; no cargo, node or npm runs from the merged tree (the planner runs in a checkout of `main`); and the token reaches
//! exactly one child, the push, through a `GIT_ASKPASS` program scoped to that command. The local gates (conformance, gate
//! register, commit lint, workspace hack, publish dry run, cargo metadata) are jobs of the dispatched workflow, which runs
//! without the queue's token.

use super::ports::{Blame, Built, Ci, CiRun, Failure, Ledger, Marker, RunState, Sent, TRAIN_BRANCH, Train, TrainMember};
use crate::ci_runs::client::Client;
use crate::ci_runs::triage::{self, Status, Test};
use crate::ci_runs::verdict::{self, Verdict};
use crate::ci_runs::{dispatch, dispatch_guards, time};
use crate::http::Http;
use crate::merge_check::tool_merge::{self, MergeMaker, Merged, MessageArg, Ran, TreeMaker};
use crate::pr::gitea::{Api, Pull, approved_at};
use crate::pr::labels::{self, LabelSpec};
use paddock_ci_config::settings::PADDOCK_QUEUE_PUSH_TOKEN;
use paddock_cli::{CliError, Report};
use std::collections::BTreeMap;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Lower case, letters and digits only, no plural `s`: `paddock-tools` and `PaddockTool` are one project.
pub fn norm(name: &str) -> String {
    let s: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    s.strip_suffix('s').map(str::to_string).unwrap_or(s)
}

/// The projects the planner's answer (`dev plan <base> <head>`) reaches, normalised: its true flags (`crates`, `ui`,
/// `paddockDev`), its `apps`, its package names, and `*` when it runs everything.
pub fn projects_of_plan(plan: &serde_json::Value) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (k, v) in plan.as_object().into_iter().flatten() {
        match (k.as_str(), v) {
            ("all", serde_json::Value::Bool(true)) => {
                out.insert("*".to_string());
            }
            ("apps", serde_json::Value::Array(a)) => out.extend(a.iter().filter_map(|x| x.as_str()).map(norm)),
            ("packages", serde_json::Value::Object(m)) => {
                for names in m.values().filter_map(|v| v.as_array()) {
                    out.extend(names.iter().filter_map(|x| x.as_str()).map(norm));
                }
            }
            (_, serde_json::Value::Bool(true)) => {
                out.insert(norm(k));
            }
            _ => {}
        }
    }
    out
}

/// The projects a failed row belongs to: the crate of a nextest test (`paddock-service per_machine::x`), the app of the job's `app` leg in
/// the run's scope line (`expected`), else the job's id from the line (`ui`, `conformance`); a job the line does not hold falls back to
/// the first word of its name.
pub fn projects_of_row(expected: &crate::run_scope::ExpectedMap, job: &str, test: &Test) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let entry = crate::run_scope::lookup_entry(expected, job);
    let app = entry.and_then(|e| e.leg.get("app")).filter(|a| !a.is_empty());
    if let Some(app) = app {
        out.insert(norm(app));
    }
    match test {
        Test::Named(n) => {
            if let Some(binary) = n.split_whitespace().next() {
                out.insert(norm(binary.split("::").next().unwrap_or(binary)));
            }
        }
        _ if app.is_none() => {
            let own = entry.map_or_else(|| job.split(" (").next().unwrap_or(job), |e| e.job.as_str());
            out.insert(norm(own));
        }
        _ => {}
    }
    out
}

/// Gitea as the queue's ledger.
pub struct GiteaLedger<'a> {
    /// The Gitea API.
    pub api: Api<'a>,
    /// `.gitea/labels.toml`.
    pub known: Vec<LabelSpec>,
}

impl Ledger for GiteaLedger<'_> {
    fn open_pulls(&mut self) -> Result<Vec<Pull>, String> {
        self.api.pulls("open")
    }

    fn relabel(&mut self, number: u64, changes: &[&str]) -> Result<(), String> {
        let words: Vec<String> = changes.iter().map(|s| s.to_string()).collect();
        let changes = labels::parse_changes(&words)?;
        // Read through the issue, so a closed pull request works too, and just before the write: the change merges into what the
        // labels are now, never replaces them (a `queue/hold` set in between survives).
        let now = self.api.issue_labels(number)?;
        let after = labels::apply(&now, &changes, &self.known)?;
        let server = self.api.labels()?;
        let ids = after
            .iter()
            .map(|n| {
                server
                    .iter()
                    .find(|l| &l.name == n)
                    .map(|l| l.id)
                    .ok_or_else(|| format!("the server has no label `{n}`; run `./dev pr sync`"))
            })
            .collect::<Result<Vec<_>, _>>()?;
        self.api.set_labels(number, &ids).map(|_| ())
    }

    fn closed_held(&mut self) -> Result<Vec<u64>, String> {
        self.api.closed_with_label("queue/hold")
    }

    fn comment(&mut self, number: u64, text: &str) -> Result<(), String> {
        self.api.comment(number, text)
    }

    fn comments(&mut self, number: u64) -> Result<Vec<String>, String> {
        self.api.comments(number)
    }

    fn approved_head(&mut self, pr: &Pull) -> Result<bool, String> {
        // Never the pull request's own author, even if review-bot opened it.
        let allowed: Vec<&str> = APPROVERS.iter().copied().filter(|a| *a != pr.author).collect();
        Ok(approved_at(&self.api.reviews(pr.number)?, &pr.head, &allowed))
    }
}

/// The accounts whose approvals count: review-bot alone (its approvals are the official ones, main's approvals whitelist). Reviewer
/// agents post an approval through it after a passing review round; the queue's and the release bots never approve.
pub const APPROVERS: &[&str] = &["review-bot"];

/// How triage's answer for a failed test counts for blame: flaky is still red (ER-12), so it is blamed, unless the same test also
/// failed on the baseline run (then it is main's).
pub fn blame_of(status: &Status) -> Blame {
    match status {
        Status::New => Blame::New,
        Status::Flaky {
            also_on_baseline: true, ..
        }
        | Status::FlakyThisRun { also_on_baseline: true }
        | Status::Failed {
            also_on_baseline: true, ..
        }
        | Status::OnBaseline => Blame::OnMain,
        // Failed on every attempt: the flake history beside it does not make it anyone else's.
        Status::Failed { .. } => Blame::New,
        Status::Flaky { .. } | Status::FlakyThisRun { .. } => Blame::Flaky,
        Status::Unknown(_) => Blame::Unknown,
        // The infrastructure, not a member (user decision 289): nobody is blamed until the rerun decides.
        Status::Infra(_) => Blame::Unknown,
    }
}

/// How a git child is started: with no token at all, or as the one push that gets it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Child {
    /// Everything but the push: no token in its environment.
    Local,
    /// The push (and the fetch, when asked): `GIT_ASKPASS` answers with the token, for this child only.
    Authed,
}

/// The planner as the train asks it: the projects `main..head` reaches, run from a checkout of `main` (never of the pull request).
pub type PlannerFn = fn(trusted: &Path, main: &str, head: &str) -> Result<serde_json::Value, String>;

/// The merge check as the train builder calls it.
pub type MergeCheckFn = fn(&crate::merge_check::Request) -> Result<Report, CliError>;

/// What reads a merge the train builder made for the lines its message needs: [`crate::merge_check::answer_lines`] outside the tests.
pub type AnswersFn = fn(&Path, &str) -> Result<Vec<String>, String>;

/// How a push looks at Gitea before it is sent, and the clock its hold runs on: [`real_gitea_look`] outside the tests, which give a
/// scripted look and a fake clock so the hold's outcome never depends on how fast a process starts on a loaded host.
pub type GiteaLookFn = fn() -> (Box<dyn crate::health::Reacher>, Box<dyn crate::wait::Clock>);

/// The real look: `curl` at the server, on the system clock.
pub fn real_gitea_look() -> (Box<dyn crate::health::Reacher>, Box<dyn crate::wait::Clock>) {
    (Box::new(crate::health::CurlReach), Box::new(crate::wait::SystemClock::new()))
}

/// git in the queue's own clone, as queue-bot.
pub struct GitTrain {
    /// The clone the merges are made in.
    pub root: PathBuf,
    /// A checkout of `main` for the planner (a worktree of the clone); `None` where the planner is not used.
    pub trusted: Option<PathBuf>,
    /// The explicit URL of the repository (`origin` is set to it, whatever the job's checkout says).
    pub url: String,
    /// The token for the push (and the fetch with `authed_fetch`); `None` for a queue that cannot push.
    pub token: Option<String>,
    /// Whether fetch and clone also get the token (a private repository); the default reads without it.
    pub authed_fetch: bool,
    /// Whether the `file` transport is allowed (a local path as URL: the tests; never in production).
    pub allow_file: bool,
    /// The folder of the askpass program.
    pub scratch: PathBuf,
    /// The merge check; [`crate::merge_check::command`] outside the tests.
    pub merge_check: MergeCheckFn,
    /// The branch's own answers of a merge ([`crate::merge_check::tool_merge::merge`]); [`crate::merge_check::answer_lines`] outside
    /// the tests.
    pub answers: AnswersFn,
    /// The planner; [`run_planner`] outside the tests.
    pub planner: PlannerFn,
    /// The longest one git command may run: new, not raised (the calls had no bound); it only ends a hang.
    pub timeout: Duration,
    /// How long a push waits while Gitea is down ([`crate::health::hold_gitea`]): the calling command's own `--max`. `None` (the queue,
    /// the member gate: they try again on their next turn) sends the push at once, as before.
    pub push_hold: Option<Duration>,
    /// The look and clock of that hold; [`real_gitea_look`] outside the tests.
    pub gitea_look: GiteaLookFn,
    /// The lock on the clone, held from [`GitTrain::open`] until [`GitTrain::release_clone`] or the drop: the clone is one folder
    /// every agent's trial and sync-member shares (`<dev-targets>/trials`), and two runs fetching, merging and moving its `trusted`
    /// worktree at once corrupt each other (ER-51: one lock held for the whole use). `None` for a checkout that is not the clone.
    pub clone_hold: Option<CloneHold>,
}

/// How long [`GitTrain::open`] waits for another run's hold on the clone: a trial's merge, merge check and push take minutes; a
/// hold of a run that died is gone with its process, so this only ends a wait behind a run that is still working (ER-32).
pub const CLONE_LOCK_WAIT: Duration = Duration::from_secs(20 * 60);

/// How often a waiter looks at the held clone lock again.
const CLONE_LOCK_POLL: Duration = Duration::from_millis(200);

/// The lock file of a clone, in the scratch folder beside `merge`.
const CLONE_LOCK_FILE: &str = "clone.lock";

/// A hold on the shared trial clone: an advisory file lock, dropped with the process however it ends.
#[derive(Debug)]
pub struct CloneHold {
    _lock: paddock_env::held_lock::HeldLock,
}

impl CloneHold {
    /// Takes the lock of the clone under `scratch`, waiting at most `wait` while another run holds it. The holder writes its process
    /// id and start time into the file, so the waiter that gives up can name it (ER-27).
    pub fn take(scratch: &Path, wait: Duration) -> Result<CloneHold, String> {
        std::fs::create_dir_all(scratch).map_err(|e| format!("cannot create {}: {e}", scratch.display()))?;
        let path = scratch.join(CLONE_LOCK_FILE);
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&path)
            .map_err(|e| format!("cannot open the clone lock {}: {e}", path.display()))?;
        let began = std::time::Instant::now();
        let mut said = false;
        let mut file = file;
        loop {
            use paddock_env::held_lock::{Attempt, HeldLock, Mode};
            match HeldLock::attempt(file, Mode::Exclusive) {
                Ok(Attempt::Held(lock)) => {
                    use std::io::Write;
                    let started = std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .map_or(0, |d| d.as_secs());
                    let mut f = lock.file();
                    let _ = lock.file().set_len(0);
                    let _ = writeln!(f, "pid {} since {started}", std::process::id());
                    return Ok(CloneHold { _lock: lock });
                }
                Ok(Attempt::Busy(back)) => file = back,
                Err(e) => {
                    return Err(format!(
                        "cannot lock the trial clone {}: {e}. Next step: check the folder is on a local disk",
                        path.display()
                    ));
                }
            }
            let holder = std::fs::read_to_string(&path).unwrap_or_default();
            if !said {
                said = true;
                eprintln!(
                    "trial: the clone {} is in use by another run ({}); waiting for it, at most {} s",
                    scratch.display(),
                    holder.trim(),
                    wait.as_secs()
                );
            }
            if began.elapsed() >= wait {
                return Err(format!(
                    "the trial clone {} is held by another run ({}) and was not free within {} s. Next step: wait for that run to end, or stop it; the lock goes with its process",
                    scratch.display(),
                    holder.trim(),
                    wait.as_secs()
                ));
            }
            std::thread::sleep(CLONE_LOCK_POLL);
        }
    }
}

/// [`GitTrain::timeout`] by default: a clone or fetch of this repository over the network takes seconds to a few minutes.
pub const GIT_TIMEOUT: Duration = Duration::from_secs(600);

impl GitTrain {
    /// The queue's clone of `url` under `scratch` (made once, then fetched into), and a worktree of `main` beside it for the
    /// planner. Nothing here is the job's own checkout, and nothing in it ever runs.
    pub fn open(url: &str, scratch: &Path, token: Option<String>, authed_fetch: bool, allow_file: bool) -> Result<GitTrain, String> {
        GitTrain::open_waiting(url, scratch, token, authed_fetch, allow_file, CLONE_LOCK_WAIT)
    }

    /// [`GitTrain::open`] with the longest wait for another run's hold on the clone given (the tests wait a moment, not minutes).
    /// The hold lasts until [`GitTrain::release_clone`] or the drop of the value: a caller that goes on to wait for something else
    /// (a CI run) releases it first, and takes it again with [`CloneHold::take`] before it uses the clone once more.
    pub fn open_waiting(
        url: &str,
        scratch: &Path,
        token: Option<String>,
        authed_fetch: bool,
        allow_file: bool,
        wait: Duration,
    ) -> Result<GitTrain, String> {
        std::fs::create_dir_all(scratch).map_err(|e| format!("cannot create {}: {e}", scratch.display()))?;
        let hold = CloneHold::take(scratch, wait)?;
        let g = GitTrain {
            root: scratch.join("merge"),
            trusted: Some(scratch.join("trusted")),
            url: url.to_string(),
            token,
            authed_fetch,
            allow_file,
            scratch: scratch.to_path_buf(),
            merge_check: crate::merge_check::command,
            answers: crate::merge_check::answer_lines,
            planner: run_planner,
            timeout: GIT_TIMEOUT,
            push_hold: None,
            gitea_look: real_gitea_look,
            clone_hold: Some(hold),
        };
        let cloned = g.root.join(".git").try_exists();
        if !cloned.map_err(|e| format!("whether {} is a clone is not known: {e}", g.root.display()))? {
            let kind = if authed_fetch { Child::Authed } else { Child::Local };
            let (ok, out) = g.run_in(
                Some(scratch),
                kind,
                &["clone", "--quiet", "--no-checkout", "--no-tags", url, &g.root.display().to_string()],
            )?;
            if !ok {
                return Err(format!("cannot clone {url}: {}", g.redact(&out)));
            }
        }
        // The URL is ours, not whatever an earlier run or the job's configuration said.
        g.ok(&["remote", "set-url", "origin", url])?;
        Ok(g)
    }

    /// An existing clone, for the tests (its `origin` is already right).
    pub fn for_clone(root: PathBuf, url: &str) -> GitTrain {
        GitTrain {
            scratch: root.clone(),
            root,
            trusted: None,
            url: url.to_string(),
            token: None,
            authed_fetch: false,
            allow_file: true,
            merge_check: crate::merge_check::command,
            answers: crate::merge_check::answer_lines,
            planner: run_planner,
            timeout: GIT_TIMEOUT,
            push_hold: None,
            gitea_look: real_gitea_look,
            clone_hold: None,
        }
    }

    /// A checkout that is not the queue's clone (the integrator's member worktree), to push from through the same runner: the token
    /// reaches the push child alone through the scoped askpass program in `scratch`, and nothing else of the environment is cleared
    /// beyond [`scrub`]. A local-path `url` (no `://`) is allowed as the `file` transport, as git itself allows a direct one.
    pub fn for_checkout(root: &Path, url: &str, scratch: &Path, token: Option<String>) -> GitTrain {
        GitTrain {
            root: root.to_path_buf(),
            trusted: None,
            url: url.to_string(),
            token,
            authed_fetch: false,
            allow_file: !url.contains("://"),
            scratch: scratch.to_path_buf(),
            merge_check: crate::merge_check::command,
            answers: crate::merge_check::answer_lines,
            planner: run_planner,
            timeout: GIT_TIMEOUT,
            push_hold: None,
            gitea_look: real_gitea_look,
            clone_hold: None,
        }
    }

    /// The message the queue writes for its merge of `branch` at `head` onto `first` with the tree `tree`: the one entry's, with the
    /// answers read from that merge written again by `commit-tree` (an object only; no ref moves). How a train it reads is told from one
    /// someone else wrote.
    fn expected_message(&self, branch: &str, head: &str, tree: &str, first: &str) -> Result<String, String> {
        let mut maker = TreeMaker {
            git: |args: &[&str]| {
                self.git(args).map(|(ok, out)| Ran {
                    ok,
                    out: Ok(out),
                    err: String::new(),
                })
            },
            tree: tree.to_string(),
            first: first.to_string(),
            second: head.to_string(),
        };
        match tool_merge::merge(&mut maker, &self.root, &merge_spec(branch, head), &self.answers, &mut |_, _| ())? {
            Merged::Made { message, .. } => Ok(message),
            Merged::Refused(ran) => Err(format!("git commit-tree failed: {}", ran.shown().trim())),
            Merged::Unchanged(c) => Err(format!("git commit-tree made no new commit ({c})")),
        }
    }

    /// Lets go of the clone lock ([`GitTrain::open`]): the caller is done with the clone for now.
    pub fn release_clone(&mut self) {
        self.clone_hold = None;
    }

    fn redact(&self, text: &str) -> String {
        match self.token.as_deref() {
            Some(t) if !t.is_empty() => text.replace(t, "***"),
            _ => text.to_string(),
        }
    }

    /// The git child: hooks off, no file transport, no global or system configuration, no prompt, and no token unless this is the
    /// push. `dir` is the checkout to work in (the clone when `None`).
    pub fn command(&self, dir: Option<&Path>, kind: Child) -> std::process::Command {
        let mut c = crate::git_env::git();
        c.arg("-C").arg(dir.unwrap_or(&self.root));
        c.args(IDENT);
        c.args(["-c", "core.hooksPath=/dev/null"]);
        c.args([
            "-c",
            if self.allow_file {
                "protocol.file.allow=user"
            } else {
                "protocol.file.allow=never"
            },
        ]);
        c.args([
            "-c",
            "core.fsmonitor=false",
            "-c",
            "core.sshCommand=false",
            "-c",
            "credential.helper=",
        ]);
        let parent: Vec<String> = std::env::vars_os().filter_map(|(k, _)| k.into_string().ok()).collect();
        scrub(&mut c, &parent);
        if let (Child::Authed, Some(t)) = (kind, &self.token) {
            c.env("GIT_ASKPASS", self.scratch.join("askpass.sh"))
                .env(PADDOCK_QUEUE_PUSH_TOKEN.name, t);
        }
        c
    }

    /// Writes the askpass program: it answers a username prompt with the bot's name and anything else with the token from the
    /// environment of the one child it runs for.
    fn ensure_askpass(&self) -> Result<(), String> {
        let path = self.scratch.join("askpass.sh");
        // Production code, not a test fixture: git runs this script as GIT_ASKPASS in the real queue.
        let body =
            "#!/bin/sh\ncase \"$1\" in\n  Username*) echo queue-bot ;;\n  *) printf '%s\\n' \"$PADDOCK_QUEUE_PUSH_TOKEN\" ;;\nesac\n";
        std::fs::write(&path, body).map_err(|e| format!("cannot write {}: {e}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| format!("cannot protect the askpass program: {e}"))?;
        }
        Ok(())
    }

    /// Before a push to an http(s) server, when the caller gave a bound ([`GitTrain::push_hold`], its own `--max`): holds while Gitea
    /// answers 5xx or not at all, so a push is never sent into an outage and fails with a 502 nobody can read. Nothing to hold for
    /// a `file` clone or without a bound. The error is the `::error::` text.
    fn hold_for_gitea(&self, reach: &mut dyn crate::health::Reacher, clock: &mut dyn crate::wait::Clock) -> Result<(), String> {
        let (Some(max), Some(server)) = (self.push_hold, crate::health::server_of(&self.url)) else {
            return Ok(());
        };
        crate::health::hold_gitea(&server, reach, clock, max, &mut std::io::stderr()).map(|_| ())
    }

    /// One git command, run until it ended by itself.
    fn ended(&self, dir: Option<&Path>, kind: Child, args: &[&str]) -> Result<paddock_proc::Output, String> {
        if kind == Child::Authed {
            self.ensure_askpass()?;
            if args.first() == Some(&"push") {
                let (mut reach, mut clock) = (self.gitea_look)();
                self.hold_for_gitea(reach.as_mut(), clock.as_mut())?;
            }
        }
        let mut cmd = self.command(dir, kind);
        cmd.args(args);
        // Bounded (ER-32): a fetch or push that never answers ends the git tree and says so, instead of holding the tool.
        let out = paddock_proc::run_bounded(cmd, paddock_proc::Limits::new(self.timeout)).map_err(|e| format!("cannot run git: {e}"))?;
        if !matches!(out.outcome, paddock_proc::Outcome::Exited(_)) {
            return Err(format!(
                "git {} ended before it answered (limit {}): {}",
                args.first().unwrap_or(&""),
                crate::wait::fmt_duration(self.timeout),
                self.redact(out.stderr().last_words().trim())
            ));
        }
        Ok(out)
    }

    fn run_in(&self, dir: Option<&Path>, kind: Child, args: &[&str]) -> Result<(bool, String), String> {
        let out = self.ended(dir, kind, args)?;
        let (mut text, said) = crate::git::answer(&out)?;
        if !out.success() {
            text.push_str(&said);
        }
        Ok((out.success(), text))
    }

    fn git(&self, args: &[&str]) -> Result<(bool, String), String> {
        self.run_in(None, Child::Local, args)
    }

    /// One git command in the clone as `kind` (`Authed` for a fetch or push that needs the token): whether it succeeded and its
    /// output (the token redacted). The trial merge of `./dev ci dispatch --trial` reads and pushes through it.
    pub fn run_git(&self, kind: Child, args: &[&str]) -> Result<(bool, String), String> {
        self.run_in(None, kind, args).map(|(ok, out)| (ok, self.redact(&out)))
    }

    /// A question to git in the clone that exit 0 answers with yes and exit 1 with no (an ancestor, a merge without a conflict), and its
    /// standard output. Any other end is no answer: the error says it in git's words.
    pub fn ask(&self, kind: Child, args: &[&str]) -> Result<(bool, String), String> {
        let out = self.ended(None, kind, args)?;
        let (text, said) = crate::git::answer(&out)?;
        let paddock_proc::Outcome::Exited(end) = out.outcome else {
            return Err(format!("git {} was ended before it answered", args.join(" ")));
        };
        match end.code() {
            Some(0 | 1) => Ok((end.success(), self.redact(&text))),
            _ => Err(self.redact(&format!(
                "git {} failed ({}): {}",
                args.join(" "),
                crate::log_text::describe_status(end),
                said.trim()
            ))),
        }
    }

    fn ok(&self, args: &[&str]) -> Result<String, String> {
        let (ok, out) = self.git(args)?;
        if ok {
            Ok(out)
        } else {
            Err(format!("git {} failed: {}", args.join(" "), out.trim()))
        }
    }

    fn ok_kind(&self, kind: Child, args: &[&str]) -> Result<String, String> {
        let (ok, out) = self.run_in(None, kind, args)?;
        if ok {
            Ok(out)
        } else {
            Err(format!("git {} failed: {}", args.first().unwrap_or(&""), self.redact(out.trim())))
        }
    }

    /// A checkout of `main` for the planner: the worktree beside the clone, moved to `main`. The planner reads the pull request's
    /// changes through git; it never runs from the pull request's tree.
    fn trusted_main(&self, main: &str) -> Result<PathBuf, String> {
        let dir = self
            .trusted
            .clone()
            .ok_or_else(|| "this train has no checkout of main for the planner".to_string())?;
        let there = dir.join(".git").try_exists();
        if !there.map_err(|e| format!("whether {} is a checkout is not known: {e}", dir.display()))? {
            self.ok(&["worktree", "add", "--force", "--detach", &dir.display().to_string(), main])?;
        } else {
            let (ok, out) = self.run_in(Some(&dir), Child::Local, &["checkout", "--quiet", "--force", "--detach", main])?;
            if !ok {
                return Err(format!("cannot move the planner's checkout to {main}: {}", out.trim()));
            }
        }
        Ok(dir)
    }

    fn fetch_kind(&self) -> Child {
        if self.authed_fetch { Child::Authed } else { Child::Local }
    }
}

const IDENT: [&str; 4] = ["-c", "user.name=queue-bot", "-c", "user.email=queue-bot@dev.decryptology.net"];

/// The planner child: `plan <main> <head>` in `trusted`, without the queue's token (`parent`: the names of this process's
/// environment).
pub fn planner_command(me: &Path, trusted: &Path, main: &str, head: &str, parent: &[String]) -> std::process::Command {
    let mut c = paddock_proc::command(me);
    c.args(["plan", main, head]).current_dir(trusted);
    scrub(&mut c, parent);
    c
}

/// The planner as a child of this tool in `trusted` (a checkout of main), without the queue's token.
pub fn run_planner(trusted: &Path, main: &str, head: &str) -> Result<serde_json::Value, String> {
    let me = crate::tool_cache::self_exe().map_err(|e| format!("cannot find this program: {e}"))?;
    let parent: Vec<String> = std::env::vars_os().filter_map(|(k, _)| k.into_string().ok()).collect();
    let mut c = planner_command(&me, trusted, main, head, &parent);
    let out = c.output().map_err(|e| format!("cannot start the planner: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "the planner failed on {main}..{head}: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    serde_json::from_slice(&out.stdout).map_err(|e| format!("the planner's answer is not JSON: {e}"))
}

pub use crate::child_env::scrub;

/// What the queue's merge of a pull request says before it is read: the subject it always had, then the trailers every tool-made train
/// merge carries ([`crate::trailers`]). The one entry ([`crate::merge_check::tool_merge::merge`]) adds the branch's own answers.
fn merge_spec<'a>(branch: &'a str, head: &'a str) -> crate::merge_check::tool_merge::Spec<'a> {
    crate::merge_check::tool_merge::Spec {
        what: "queue",
        subject: format!("Merge {branch} ({}) into train", head.get(..9).unwrap_or(head)),
        member: branch,
        member_sha: head,
        relands: &[],
        known: Vec::new(),
        extra: Vec::new(),
    }
}

/// The message of the queue's merge of a pull request with no answers to add: [`merge_spec`]'s.
pub fn merge_message(branch: &str, head: &str) -> String {
    let spec = merge_spec(branch, head);
    spec.message(&spec.lines()).trim_end().to_string()
}

fn short_id(sha: &str) -> &str {
    sha.get(..10).unwrap_or(sha)
}

/// The repository files a gate's log names (`crates/x/src/lib.rs:12`, `ui/a.ts`), in order of first mention, at most 50.
pub fn files_named(text: &str) -> Vec<String> {
    static PATH: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        #[allow(clippy::expect_used)]
        regex::Regex::new(r"(?:^|[\s'\x22`(\[=:])((?:[A-Za-z0-9_.@-]+/)+[A-Za-z0-9_.@-]+\.[A-Za-z0-9]{1,6})").expect("a valid pattern")
    });
    let mut out: Vec<String> = Vec::new();
    for m in PATH.captures_iter(text) {
        let f = m[1].trim_start_matches("./").to_string();
        if !out.contains(&f) {
            out.push(f);
        }
        if out.len() == 50 {
            break;
        }
    }
    out
}

/// `(app, workflow)` of every app whose `paddock.ci.json` names its own workflow, as `main` has it.
pub fn app_workflows(ls_tree: &str, show: &mut dyn FnMut(&str) -> Option<String>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for line in ls_tree.lines() {
        let Some(app) = line.strip_prefix("apps/") else { continue };
        let wf = show(&format!("apps/{app}/paddock.ci.json"))
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
            .and_then(|v| v["workflow"].as_str().map(str::to_string));
        if let Some(wf) = wf.filter(|w| !w.is_empty() && w.ends_with(".yml") && !w.contains('/')) {
            out.insert(app.to_string(), wf);
        }
    }
    out
}

/// `ci.yml`, then each app workflow whose app the plan reaches (all of them when the plan runs everything).
pub fn select_workflows(apps: &BTreeMap<String, String>, reached: &BTreeSet<String>) -> Vec<String> {
    let mut out = vec!["ci.yml".to_string()];
    for (app, wf) in apps {
        if (reached.contains("*") || reached.contains(&norm(app))) && !out.contains(wf) {
            out.push(wf.clone());
        }
    }
    out
}

fn marker_text(m: &Marker) -> String {
    let prs = m.prs.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
    let mut s = format!("Queue-Prs: {prs}\nQueue-Round: {}\n", m.round);
    if let (Some(r), Some(w)) = (m.since_run, &m.since_workflow) {
        s.push_str(&format!("Queue-Since-Run: {r}\nQueue-Since-Workflow: {w}\n"));
    }
    s
}

/// A commit as its raw object says: its tree, its parents in order and its message byte for byte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawCommit {
    /// The `tree` header.
    pub tree: String,
    /// The `parent` headers, in order.
    pub parents: Vec<String>,
    /// What follows the headers' blank line.
    pub message: String,
}

/// Parses `git cat-file commit` output as git writes it, and fails closed on anything else: the first header is `tree`, the
/// `parent` headers follow it, ids are lowercase hex of 40 (SHA-1) or 64 (SHA-256) characters, and the headers hold no carriage
/// return (lines end at `\n` only). A continuation line of a multi-line header (a signature, an embedded tag) starts with a
/// space and is never read as a `tree` or `parent` header. The message is kept byte for byte.
pub fn parse_raw_commit(raw: &str) -> Option<RawCommit> {
    fn id(v: &str) -> Option<String> {
        (matches!(v.len(), 40 | 64) && v.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))).then(|| v.to_string())
    }
    let (headers, message) = raw.split_once("\n\n").unwrap_or((raw, ""));
    if headers.contains('\r') {
        return None;
    }
    let mut lines = headers.split('\n').peekable();
    let tree = id(lines.next()?.strip_prefix("tree ")?)?;
    let mut parents = Vec::new();
    while let Some(p) = lines.peek().and_then(|l| l.strip_prefix("parent ")) {
        parents.push(id(p)?);
        lines.next();
    }
    Some(RawCommit {
        tree,
        parents,
        message: message.to_string(),
    })
}

/// Reads the trailers of a marker commit message.
pub fn parse_marker(message: &str) -> Option<Marker> {
    let field = |k: &str| message.lines().find_map(|l| l.strip_prefix(k)).map(|v| v.trim().to_string());
    let prs = field("Queue-Prs:")?;
    let mut nums: Vec<u64> = prs
        .split(',')
        .filter(|s| !s.is_empty())
        .map(|s| s.trim().parse().ok())
        .collect::<Option<_>>()?;
    nums.sort_unstable();
    Some(Marker {
        prs: nums,
        round: field("Queue-Round:")?.parse().ok()?,
        since_run: field("Queue-Since-Run:").and_then(|v| v.parse().ok()),
        since_workflow: field("Queue-Since-Workflow:"),
    })
}

impl Train for GitTrain {
    fn fetch(&mut self, branches: &[String]) -> Result<(), String> {
        // One fetch for every branch that must exist (one connection, one git child: a tick fetches on every call), then the train
        // branch on its own, since it may be absent. A missing branch still fails the whole fetch, as one fetch per branch did.
        let specs: Vec<String> = branches
            .iter()
            .filter(|b| b.as_str() != TRAIN_BRANCH)
            .map(|b| format!("+refs/heads/{b}:refs/remotes/origin/{b}"))
            .collect();
        if !specs.is_empty() {
            let mut args = vec!["fetch", "--quiet", "--no-tags", "origin"];
            args.extend(specs.iter().map(String::as_str));
            self.ok_kind(self.fetch_kind(), &args)?;
        }
        let spec = format!("+refs/heads/{TRAIN_BRANCH}:refs/remotes/origin/{TRAIN_BRANCH}");
        if !self
            .run_in(None, self.fetch_kind(), &["fetch", "--quiet", "--no-tags", "origin", &spec])?
            .0
        {
            // No train branch on the server (or it was deleted): forget our copy.
            let _ = self.git(&["update-ref", "-d", &format!("refs/remotes/origin/{TRAIN_BRANCH}")])?;
        }
        Ok(())
    }

    fn main_head(&mut self) -> Result<String, String> {
        Ok(self
            .ok(&["rev-parse", "--verify", "refs/remotes/origin/main^{commit}"])?
            .trim()
            .to_string())
    }

    fn train_head(&mut self) -> Result<Option<String>, String> {
        let (ok, out) = self.git(&[
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/remotes/origin/{TRAIN_BRANCH}^{{commit}}"),
        ])?;
        Ok(ok.then(|| out.trim().to_string()).filter(|s| !s.is_empty()))
    }

    fn marker(&mut self, head: &str) -> Result<Option<Marker>, String> {
        Ok(parse_marker(&self.ok(&["show", "-s", "--format=%B", head])?))
    }

    fn contains(&mut self, ancestor: &str, descendant: &str) -> Result<bool, String> {
        // `--is-ancestor` fails for an object that is missing or no commit as it does for one that is not an ancestor: both are
        // "not contained", in one git child.
        Ok(self
            .git(&["merge-base", "--is-ancestor", "--end-of-options", ancestor, descendant])?
            .0)
    }

    fn build(&mut self, main: &str, prs: &[Pull], marker: &Marker) -> Result<Built, String> {
        self.ok(&["checkout", "--quiet", "--force", "--detach", main])?;
        let (mut merged, mut dropped) = (Vec::new(), Vec::new());
        for pr in prs {
            let before = self.ok(&["rev-parse", "HEAD"])?.trim().to_string();
            // The message, the branch's own answers and the check are the one entry's (decision 337).
            let merge_check = self.merge_check;
            let root = self.root.clone();
            let drivers = crate::merge_drivers::merge_prefix(&root, crate::git::driver_exe().as_deref())?;
            let merged_now = {
                let mut maker = MergeMaker {
                    drivers,
                    git: |args: &[&str]| {
                        self.git(args).map(|(ok, out)| Ran {
                            ok,
                            out: Ok(out),
                            err: String::new(),
                        })
                    },
                    member_sha: pr.head.clone(),
                    how: MessageArg::Inline,
                    quiet: true,
                };
                tool_merge::merge(
                    &mut maker,
                    &root,
                    &merge_spec(&pr.branch, &pr.head),
                    &self.answers,
                    &mut |root, _| {
                        // ADR 0089: a merge that dropped a side's hunks or tests; a check that could not look stops the queue.
                        merge_check(&crate::merge_check::Request {
                            root: Some(root.to_path_buf()),
                            commit: Some("HEAD".into()),
                            branch: None,
                            target: None,
                            // The queue runs no code of any pull request (docs/plans/merge-queue.md); the generator checks run the
                            // registry's commands in the tree, so they are the landing gates' job, not the queue's.
                            generators: false,
                            gates: false,
                            write_reverted: None,
                            old_base_anyway: None,
                            no_trial: None,
                            no_rule54: None,
                            heavy_generators: false,
                            gates_base: None,
                        })
                    },
                )?
            };
            match merged_now {
                Merged::Refused(ran) => {
                    let files = self.git(&["diff", "--name-only", "--diff-filter=U"])?.1;
                    let _ = self.git(&["merge", "--abort"])?;
                    let files: Vec<&str> = files.lines().take(20).collect();
                    let why = if files.is_empty() {
                        ran.shown().trim().to_string()
                    } else {
                        format!("conflicts with the train or main in: {}", files.join(", "))
                    };
                    dropped.push((pr.number, why));
                }
                Merged::Unchanged(_) => dropped.push((
                    pr.number,
                    "its head is already contained in main or an earlier pull request of the train; there is nothing to merge".into(),
                )),
                Merged::Made { checked: Ok(_), .. } => merged.push(pr.number),
                Merged::Made { checked: Err(e), .. } if e.exit == paddock_cli::Exit::Findings => {
                    self.ok(&["reset", "--quiet", "--hard", &before])?;
                    dropped.push((pr.number, format!("the merge check found what the merge dropped:\n{}", e.message)));
                }
                Merged::Made { checked: Err(e), .. } => return Err(format!("merge check of #{} did not look: {}", pr.number, e.message)),
            }
        }
        let m = Marker {
            prs: merged.clone(),
            ..marker.clone()
        };
        let subject = format!("chore(queue): train round {}", m.round);
        self.ok(&["commit", "--quiet", "--allow-empty", "-m", &subject, "-m", &marker_text(&m)])?;
        let head = self.ok(&["rev-parse", "HEAD"])?.trim().to_string();
        Ok(Built { head, merged, dropped })
    }

    fn pr_files(&mut self, main: &str, head: &str) -> Result<Vec<String>, String> {
        Ok(self
            .ok(&["diff", "--name-only", &format!("{main}...{head}")])?
            .lines()
            .map(str::to_string)
            .collect())
    }

    fn verify_train(&mut self, base: Option<&str>, head: &str, members: &[TrainMember], marker: &Marker) -> Result<Option<String>, String> {
        if members.is_empty() {
            return Ok(Some("it merges no pull request".into()));
        }
        let numbers: Vec<u64> = members.iter().map(|m| m.number).collect();
        if marker.prs != numbers {
            return Ok(Some("its marker lists other pull requests than the train's".into()));
        }
        if marker.round == 0 || (marker.round == 1 && (marker.since_run.is_some() || marker.since_workflow.is_some())) {
            return Ok(Some("its marker has a since-run on round 1, or round 0".into()));
        }
        // Each commit is read once, as its raw object: its tree, its parents and its message byte for byte (one git child per
        // commit instead of three; a tick verifies the train once or twice).
        let mut seen: BTreeMap<String, RawCommit> = BTreeMap::new();
        // `None`: an object git would not write as a commit, which refuses the train (fails closed).
        let mut read = |g: &GitTrain, c: &str| -> Result<Option<RawCommit>, String> {
            if let Some(r) = seen.get(c) {
                return Ok(Some(r.clone()));
            }
            let Some(r) = parse_raw_commit(&g.ok(&["cat-file", "commit", c])?) else {
                return Ok(None);
            };
            seen.insert(c.to_string(), r.clone());
            Ok(Some(r))
        };
        let unreadable = |c: &str| Some(format!("commit {} is not a commit object as git writes it", short_id(c)));
        // The marker commit.
        let mut cur = head.to_string();
        let expected = format!("chore(queue): train round {}\n\n{}", marker.round, marker_text(marker));
        let Some(top) = read(self, &cur)? else {
            return Ok(unreadable(&cur));
        };
        if top.message != expected {
            return Ok(Some(format!(
                "the marker commit {} has a message the queue did not write",
                short_id(&cur)
            )));
        }
        if top.parents.len() != 1 {
            return Ok(Some(format!(
                "the marker commit {} does not have exactly one parent and its parent's tree",
                short_id(&cur)
            )));
        }
        let Some(parent) = read(self, &top.parents[0])? else {
            return Ok(unreadable(&top.parents[0]));
        };
        if top.tree != parent.tree {
            return Ok(Some(format!(
                "the marker commit {} does not have exactly one parent and its parent's tree",
                short_id(&cur)
            )));
        }
        cur = top.parents[0].clone();
        // The merges, last first: every first-parent commit down to the base is one of them.
        for m in members.iter().rev() {
            let Some(c) = read(self, &cur)? else {
                return Ok(unreadable(&cur));
            };
            let ps = &c.parents;
            if ps.len() != 2 || ps[1] != m.head {
                return Ok(Some(format!(
                    "commit {} is not a --no-ff merge of #{}'s approved head {}",
                    short_id(&cur),
                    m.number,
                    short_id(&m.head)
                )));
            }
            let want = self.expected_message(&m.branch, &m.head, &c.tree, &ps[0])?;
            if c.message != want {
                return Ok(Some(format!(
                    "the merge {} of #{} has a message the queue did not write",
                    short_id(&cur),
                    m.number
                )));
            }
            let (ok, out) = self.git(&["merge-tree", "--write-tree", "--no-messages", &ps[0], &ps[1]])?;
            if !ok || out.lines().next().map(str::trim) != Some(c.tree.as_str()) {
                return Ok(Some(format!(
                    "the tree of the merge of #{} ({}) is not what merging its parents gives",
                    m.number,
                    short_id(&cur)
                )));
            }
            cur = ps[0].clone();
        }
        if let Some(b) = base
            && cur != b
        {
            return Ok(Some(format!("it does not start at {} but at {}", short_id(b), short_id(&cur))));
        }
        Ok(None)
    }

    fn affected(&mut self, main: &str, head: &str) -> Result<BTreeSet<String>, String> {
        let trusted = self.trusted_main(main)?;
        Ok(projects_of_plan(&(self.planner)(&trusted, main, head)?))
    }

    fn reached_workflows(&mut self, main: &str, head: &str) -> Result<Vec<String>, String> {
        let reached = self.affected(main, head)?;
        // The apps and their workflows are read from main: a pull request cannot take its own app out of the gates.
        let ls = self.ok(&["ls-tree", "--name-only", main, "apps/"])?;
        let apps = app_workflows(&ls, &mut |path| {
            let (ok, text) = self.git(&["show", &format!("{main}:{path}")]).ok()?;
            ok.then_some(text)
        });
        Ok(select_workflows(&apps, &reached))
    }

    fn push_train(&mut self, head: &str, old: Option<&str>) -> Result<(), String> {
        let lease = format!("--force-with-lease=refs/heads/{TRAIN_BRANCH}:{}", old.unwrap_or(""));
        self.ok_kind(
            Child::Authed,
            &["push", "--quiet", &lease, "origin", &format!("{head}:refs/heads/{TRAIN_BRANCH}")],
        )
        .map(|_| ())
    }

    fn land(&mut self, head: &str) -> Result<(), String> {
        // A plain push: the server refuses anything that is not a fast-forward.
        self.ok_kind(Child::Authed, &["push", "--quiet", "origin", &format!("{head}:refs/heads/main")])?;
        self.ok_kind(
            self.fetch_kind(),
            &[
                "fetch",
                "--quiet",
                "--no-tags",
                "origin",
                "+refs/heads/main:refs/remotes/origin/main",
            ],
        )?;
        let now = self.main_head()?;
        if now == head {
            Ok(())
        } else {
            Err(format!("after the push origin/main is {now}, not the train head {head}"))
        }
    }
}

/// CI through the tool's own readers.
pub struct GiteaCi<'a> {
    /// Gitea.
    pub server: String,
    /// `decryp7/paddock`.
    pub repo: String,
    /// The token.
    pub token: String,
    /// The checkout (workflow files for the runner classes).
    pub root: PathBuf,
    /// How long a dispatch waits for a busy runner.
    pub max_wait: Duration,
    /// The reader; real or a test's.
    pub http: &'a mut dyn Http,
}

impl Ci for GiteaCi<'_> {
    fn run(&mut self, workflow: &str, head: &str, id: u64) -> Result<CiRun, String> {
        let mut c = Client::new(self.http, &self.server, &self.repo, &self.token);
        let r = c.run(id)?.ok_or_else(|| format!("the server has no run {id}"))?;
        // The identity read from the record is verified before it is acted on (rule 53): its workflow and commit.
        if r.workflow() != workflow || r.head_sha != head {
            return Err(format!(
                "run {id} is {} on {}, not {workflow} on {head}",
                r.workflow(),
                if r.head_sha.is_empty() { "an unknown commit" } else { &r.head_sha }
            ));
        }
        Ok(CiRun {
            id: r.id,
            state: if !r.finished() {
                RunState::Running
            } else if r.conclusion == "success" || r.status == "success" {
                RunState::Success
            } else {
                RunState::Failed(if r.conclusion.is_empty() {
                    r.status.clone()
                } else {
                    r.conclusion.clone()
                })
            },
        })
    }

    fn verdict(&mut self, workflow: &str, head: &str) -> Verdict {
        let mut c = Client::new(self.http, &self.server, &self.repo, &self.token);
        // The queue's own checkout: its register and its first-parent history, not the folder the tool was started in. A landing
        // accepts a run that ran exactly its own diff's narrowed selection (review round 2 P1-A); a base and a tag never do.
        verdict::verdict_landing_at(&mut c, workflow, head, &self.root)
    }

    fn dispatch(&mut self, workflow: &str, inputs: &[(String, String)]) -> Result<Sent, String> {
        let d = HeldDispatch {
            target: dispatch::Target {
                server: &self.server,
                repo: &self.repo,
                token: &self.token,
            },
            root: &self.root,
            git_ref: TRAIN_BRANCH,
            max_wait: self.max_wait,
            find_max: dispatch::FIND_MAX,
            find_interval: dispatch::FIND_INTERVAL,
        };
        let mut clock = dispatch::system_clock();
        let mut reach = crate::health::CurlReach;
        let mut health = crate::health::Health::new(crate::health::real_services(&self.server, "dispatch", false), &mut reach);
        dispatch_held(
            self.http,
            &d,
            workflow,
            inputs,
            &mut clock,
            Some(&mut health),
            &mut std::io::stderr(),
        )
    }

    fn failures(&mut self, run: u64) -> Result<Vec<Failure>, String> {
        let report = {
            let mut c = Client::new(self.http, &self.server, &self.repo, &self.token);
            let req = triage::Request {
                run,
                against: None,
                app: None,
                days: 14,
                history: true,
                repo: self.repo.clone(),
                now_secs: time::now_secs(),
            };
            triage::collect(&mut c, &req, &mut |l| crate::log_text::eline(l))?
        };
        Ok(failures_of(&report, run, self.http, &self.server, &self.repo, &self.token))
    }
}

/// Where and how the queue dispatches: the server, its checkout (the workflow files and the guards' register) and the bounds.
pub struct HeldDispatch<'a> {
    /// Gitea, the repository and the token.
    pub target: dispatch::Target<'a>,
    /// The checkout.
    pub root: &'a Path,
    /// The branch to run on (the train branch, a member's scratch ref).
    pub git_ref: &'a str,
    /// How long a dispatch waits for a busy runner.
    pub max_wait: Duration,
    /// How long the run that carries the dispatch's token is looked for ([`dispatch::FIND_MAX`]).
    pub find_max: Duration,
    /// How often it is looked for.
    pub find_interval: Duration,
}

/// The dispatch of the queue, the same path as `./dev ci dispatch`: the landing base, the dispatch guards ([`dispatch_guards::check_train`],
/// with no override), a `dispatch_id` token, the wait for a free runner, the send, and the run that carries the token
/// ([`dispatch::find_run`]): the handle the tick records. A service that stays down or a busy runner is a busy answer (nothing sent).
pub fn dispatch_held(
    http: &mut dyn Http,
    d: &HeldDispatch<'_>,
    workflow: &str,
    inputs: &[(String, String)],
    clock: &mut dyn crate::wait::Clock,
    health: Option<&mut crate::health::Health<'_>>,
    log: &mut dyn std::io::Write,
) -> Result<Sent, String> {
    // The landing dispatch (a full ci.yml run on the train) tests the train's diff from main's last complete commit (ADR 0117 WP-8).
    let inputs = crate::ci_runs::landing::with_real_landing_base(http, &d.target, d.root, workflow, d.git_ref, false, inputs.to_vec());
    let kv: Vec<String> = inputs.iter().map(|(k, v)| format!("{k}={v}")).collect();
    let local = dispatch::LocalLanding::of_repo(d.root.to_path_buf());
    let mut req = dispatch::parse_request(workflow, d.git_ref, &kv, &format!("{}s", d.max_wait.as_secs().max(1)), None, local)?;
    let root = d.root.to_path_buf();
    let read = move |name: &str| std::fs::read_to_string(root.join(".gitea/workflows").join(name)).ok();
    if let Err(stop) = dispatch_guards::check_train(http, &d.target, d.root, &read, &req, Default::default(), log) {
        return Ok(Sent::Refused {
            why: stop.message,
            measured: !stop.not_measured,
        });
    }
    let (with_id, id) = dispatch::with_dispatch_id(&req.workflow, &read, std::mem::take(&mut req.inputs), false)?;
    req.inputs = with_id;
    let Some(id) = id else {
        return Err(format!(
            "{workflow} declares no {} input: the queue would not find the run it starts (ER-51); nothing was sent. Next step: add the input and its run-name line",
            dispatch::DISPATCH_ID
        ));
    };
    // ER-51: the other caller of the raw dispatch; the run it starts is found by its dispatch token below.
    #[expect(
        clippy::disallowed_methods,
        reason = "dispatch_held holds the run it starts: find_run by the dispatch token"
    )]
    let sent = dispatch::run(http, &d.target, &req, &read, clock, log, health)?;
    match sent {
        dispatch::Dispatched::Yes { .. } => {}
        dispatch::Dispatched::StillBusy { last } | dispatch::Dispatched::ServiceDown { last } => return Ok(Sent::Busy(last)),
        dispatch::Dispatched::RunnerOffline { runners } => return Ok(Sent::Busy(format!("runner offline: {runners}"))),
    }
    Ok(
        match dispatch::find_run(http, &d.target, workflow, &id, clock, d.find_max, d.find_interval, log) {
            Ok(Some(run)) => Sent::Yes { run },
            Ok(None) => Sent::Lost(format!(
                "no run showed dispatch id {id} within {}",
                crate::wait::fmt_duration(d.find_max)
            )),
            Err(e) => Sent::Lost(format!("the run with dispatch id {id} could not be found: {e}")),
        },
    )
}

/// The failures of a triaged run as the queue and `ci triage --members` blame them: the projects each row belongs to and, for a
/// gate job (train gates, commit messages), the files its log names.
pub fn failures_of(report: &triage::Report, run: u64, http: &mut dyn Http, server: &str, repo: &str, token: &str) -> Vec<Failure> {
    // The gate jobs (train gates, commit messages) fail on files: read their logs for the paths.
    let is_gate = |job: &str| job.starts_with("train gates") || job.starts_with("commit messages");
    let mut files: BTreeMap<String, Vec<String>> = BTreeMap::new();
    // The run's plan job log holds its scope line (the display names of its jobs with their app and projects), read once per run.
    let mut runs = crate::plan_since::GiteaRuns::new(http, server, repo, token.to_string());
    let jobs = runs.jobs(run).unwrap_or_default();
    let expected = jobs
        .iter()
        .find(|j| crate::plan_since::is_plan_name(&j.name))
        .and_then(|j| runs.log(j.id).ok())
        .and_then(|log| crate::run_scope::read(&log))
        .and_then(Result::ok)
        .map(|d| d.expected)
        .unwrap_or_default();
    if report.rows.iter().any(|r| is_gate(&r.job)) {
        for r in report.rows.iter().filter(|r| is_gate(&r.job)) {
            if let Some(j) = jobs.iter().find(|j| j.name == r.job)
                && let Ok(log) = runs.log(j.id)
            {
                files.insert(
                    r.job.clone(),
                    files_named(&log.lines().map(crate::log_text::plain).collect::<Vec<_>>().join("\n")),
                );
            }
        }
    }
    report
        .rows
        .iter()
        .map(|r| Failure {
            what: format!(
                "{}: {}",
                r.job,
                match &r.test {
                    Test::Named(n) => n.clone(),
                    Test::WholeJob => "the job failed outside any test".into(),
                    Test::Unread(w) => format!("failing tests not readable ({w})"),
                }
            ),
            projects: projects_of_row(&expected, &r.job, &r.test),
            files: files.get(&r.job).cloned().unwrap_or_default(),
            blame: blame_of(&r.status),
        })
        .collect()
}
