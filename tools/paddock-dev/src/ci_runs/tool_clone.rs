//! git in a clone of the tool's own, with the token for the push alone: what the trials, the throwaway of rule 54 and the
//! dispatches push and merge with. No code of a branch runs in this process or in any child of it: git runs with hooks off
//! (`core.hooksPath=/dev/null`), no file transport (`protocol.file.allow=never`), no global or system configuration and no filter driver
//! (a fresh clone has none, and the repository cannot define one); the merges are made in the clone of an explicit URL, never in the
//! job's checkout; and the token reaches exactly one child, the push, through a `GIT_ASKPASS` program scoped to that command.

use crate::child_env::scrub;
use crate::git_ask;
use paddock_ci_config::settings::PADDOCK_QUEUE_PUSH_TOKEN;
use paddock_cli::{CliError, Report};
use paddock_proc::waiting_lock::{LockWait, NamedLock};
use std::path::{Path, PathBuf};
use std::time::Duration;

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
pub struct ToolClone {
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
    /// When a git command is ended: when nothing of it moves, also at a silent server ([`crate::git_env::NEVER_WAITS`]).
    pub limits: paddock_proc::Limits,
    /// How long a push waits while Gitea is down ([`crate::health::hold_gitea`]): the calling command's own `--max`. `None` (the queue,
    /// the member gate: they try again on their next turn) sends the push at once, as before.
    pub push_hold: Option<Duration>,
    /// The look and clock of that hold; [`real_gitea_look`] outside the tests.
    pub gitea_look: GiteaLookFn,
    /// The lock on the clone, held from [`ToolClone::open`] until [`ToolClone::release_clone`] or the drop: the clone is one folder
    /// every agent's trial and sync-member shares (`<dev-targets>/trials`), and two runs fetching, merging and moving its `trusted`
    /// worktree at once corrupt each other (ER-51: one lock held for the whole use). `None` for a checkout that is not the clone.
    pub clone_hold: Option<CloneHold>,
}

/// The lock file of a clone, in the scratch folder beside `merge`.
const CLONE_LOCK_FILE: &str = "clone.lock";

/// A hold on the shared trial clone: an advisory file lock, dropped with the process however it ends.
#[derive(Debug)]
pub struct CloneHold {
    _lock: NamedLock,
}

impl CloneHold {
    /// Takes the lock of the clone under `scratch`, waiting while another run holds it, `at_most` that long when the caller has a limit.
    pub fn take(scratch: &Path, at_most: Option<Duration>) -> Result<CloneHold, String> {
        std::fs::create_dir_all(scratch).map_err(|e| format!("cannot create {}: {e}", scratch.display()))?;
        LockWait::new(&scratch.join(CLONE_LOCK_FILE), "a trial")
            .at_most(at_most)
            .take(&mut |line| eprintln!("trial: {line}"))
            .map(|lock| CloneHold { _lock: lock })
            .map_err(|e| format!("the trial clone {} is not ours yet: {e}", scratch.display()))
    }
}

impl ToolClone {
    /// The queue's clone of `url` under `scratch` (made once, then fetched into), and a worktree of `main` beside it for the
    /// planner. Nothing here is the job's own checkout, and nothing in it ever runs.
    pub fn open(url: &str, scratch: &Path, token: Option<String>, authed_fetch: bool, allow_file: bool) -> Result<ToolClone, String> {
        ToolClone::open_waiting(url, scratch, token, authed_fetch, allow_file, None)
    }

    /// [`ToolClone::open`] with the longest wait for another run's hold on the clone given (the tests wait a moment, not minutes).
    /// The hold lasts until [`ToolClone::release_clone`] or the drop of the value: a caller that goes on to wait for something else
    /// (a CI run) releases it first, and takes it again with [`CloneHold::take`] before it uses the clone once more.
    pub fn open_waiting(
        url: &str,
        scratch: &Path,
        token: Option<String>,
        authed_fetch: bool,
        allow_file: bool,
        at_most: Option<Duration>,
    ) -> Result<ToolClone, String> {
        std::fs::create_dir_all(scratch).map_err(|e| format!("cannot create {}: {e}", scratch.display()))?;
        let hold = CloneHold::take(scratch, at_most)?;
        let g = ToolClone {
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
            limits: paddock_proc::Limits::hang_guarded(),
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

    /// [`ToolClone::open`] for a command that a person gave the longest time (`--max`): it holds for the wait for the clone, and for a push while
    /// the server is down.
    pub fn open_at_most(url: &str, scratch: &Path, token: Option<String>, max: Duration) -> Result<ToolClone, String> {
        let mut g = ToolClone::open_waiting(url, scratch, token, true, false, Some(max))?;
        g.push_hold = Some(max);
        Ok(g)
    }

    /// An existing clone, for the tests (its `origin` is already right).
    pub fn for_clone(root: PathBuf, url: &str) -> ToolClone {
        ToolClone {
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
            limits: paddock_proc::Limits::hang_guarded(),
            push_hold: None,
            gitea_look: real_gitea_look,
            clone_hold: None,
        }
    }

    /// A checkout that is not the queue's clone (the integrator's member worktree), to push from through the same runner: the token
    /// reaches the push child alone through the scoped askpass program in `scratch`, and nothing else of the environment is cleared
    /// beyond [`scrub`]. A local-path `url` (no `://`) is allowed as the `file` transport, as git itself allows a direct one.
    pub fn for_checkout(root: &Path, url: &str, scratch: &Path, token: Option<String>) -> ToolClone {
        ToolClone {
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
            limits: paddock_proc::Limits::hang_guarded(),
            push_hold: None,
            gitea_look: real_gitea_look,
            clone_hold: None,
        }
    }

    /// Lets go of the clone lock ([`ToolClone::open`]): the caller is done with the clone for now.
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
        c.args(ident());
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

    /// Before a push to an http(s) server, when the caller gave a bound ([`ToolClone::push_hold`], its own `--max`): holds while Gitea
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
        let out = paddock_proc::run_bounded(cmd, self.limits).map_err(|e| format!("cannot run git: {e}"))?;
        if let Some(why) = out.unfinished() {
            return Err(format!(
                "git {} {why}, before it answered: {}",
                args.first().unwrap_or(&""),
                self.redact(out.stderr().last_words().trim())
            ));
        }
        Ok(out)
    }

    /// Pushes the commit `sha` to `reference` on origin; `how` are further options of the push. When the push fails, the server says whether
    /// it has the commit all the same ([`crate::git::push_settled`]).
    pub fn push(&self, how: &[&str], sha: &str, reference: &str) -> Result<(), String> {
        let spec = format!("{sha}:{reference}");
        let failed = match self.run_git(Child::Authed, &[&["push", "--quiet"], how, &["origin", &spec]].concat()) {
            Ok((true, _)) => return Ok(()),
            Ok((false, said)) => format!("git push failed: {}", said.trim()),
            Err(why) => why,
        };
        let has = self.run_git(Child::Authed, &["ls-remote", "origin", reference]);
        let has = has.and_then(|(ok, said)| if ok { Ok(said) } else { Err(said.trim().to_string()) });
        crate::git::push_settled(&failed, reference, sha, has)
    }

    pub(crate) fn run_in(&self, dir: Option<&Path>, kind: Child, args: &[&str]) -> Result<(bool, String), String> {
        let out = self.ended(dir, kind, args)?;
        let (mut text, said) = crate::git::answer(&out)?;
        if !out.success() {
            text.push_str(&said);
        }
        Ok((out.success(), text))
    }

    pub(crate) fn git(&self, args: &[&str]) -> Result<(bool, String), String> {
        self.run_in(None, Child::Local, args)
    }

    /// One git command in the clone as `kind` (`Authed` for a fetch or push that needs the token): whether it succeeded and its
    /// output (the token redacted). The trial merge of `./dev ci dispatch --trial` reads and pushes through it.
    pub fn run_git(&self, kind: Child, args: &[&str]) -> Result<(bool, String), String> {
        self.run_in(None, kind, args).map(|(ok, out)| (ok, self.redact(&out)))
    }

    /// A question to git in the clone that exit 0 answers with yes and exit 1 with no (an ancestor, a merge without a conflict), and its
    /// standard output. Any other end is no answer ([`git_ask`]).
    pub fn ask(&self, kind: Child, args: &[&str]) -> Result<(bool, String), String> {
        self.asked(kind, |run| git_ask::yes_no(run, args))
    }

    /// Asks one of the questions of [`git_ask`] in the clone (the token redacted).
    pub fn asked<T>(&self, kind: Child, question: impl FnOnce(&mut git_ask::Run<'_>) -> Result<T, String>) -> Result<T, String> {
        question(&mut |args: &[&str]| {
            let mut said = git_ask::Said::of(&self.ended(None, kind, args)?)?;
            said.out = self.redact(&said.out);
            Ok(said)
        })
        .map_err(|e| self.redact(&e))
    }

    pub(crate) fn ok(&self, args: &[&str]) -> Result<String, String> {
        let (ok, out) = self.git(args)?;
        if ok {
            Ok(out)
        } else {
            Err(format!("git {} failed: {}", args.join(" "), out.trim()))
        }
    }

    pub(crate) fn ok_kind(&self, kind: Child, args: &[&str]) -> Result<String, String> {
        let (ok, out) = self.run_in(None, kind, args)?;
        if ok {
            Ok(out)
        } else {
            Err(format!("git {} failed: {}", args.first().unwrap_or(&""), self.redact(out.trim())))
        }
    }

    pub(crate) fn fetch_kind(&self) -> Child {
        if self.authed_fetch { Child::Authed } else { Child::Local }
    }
}

/// Who the commits of the clone are by, at the host of the one CI server.
fn ident() -> [String; 4] {
    let mail = format!("user.email=queue-bot@{}", crate::ci_server::host());
    ["-c".into(), "user.name=queue-bot".into(), "-c".into(), mail]
}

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

#[cfg(test)]
mod tests;
