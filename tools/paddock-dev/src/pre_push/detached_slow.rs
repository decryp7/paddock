//! The slow rows of a developer's push, run detached on the pushed commit (user decision 323, 2026-12-08).
//!
//! The host tests (`tests <ws>`, `text-audits <ws>`) waited 30 to 60 minutes behind train work in `run`'s queue and were the main cost
//! of every review round, so a developer's push ([`super::push_shape::Shape::Developer`]) runs the fast rows only. When they are green the
//! hook starts [`COMMAND`] detached: the same tool, `check --pre-push --refs-from-stdin --set slow`, fed the push's own lines, so it
//! checks the exact pushed commit in a throw-away worktree of its own (never what the working tree holds later) and goes through
//! `run` in the normal lane. It writes the slow-row record of that commit ([`super::train_split`]), the one record `./dev ci
//! landing-held` and the member gate read (ER-22).
//!
//! **Hold, watch, end (ER-51).** The starter keeps the handle of the run (pid plus start time, the log) in the registry file
//! `<state>/slow-runs/<ref>.json`, one per remote ref, and acts only through it. The run removes its own entry when it ends, on success,
//! failure, cancel or an early return ([`EntryGuard`]); an entry that is not its own (a newer run of the same ref took the file) is left
//! alone. A later push:
//!
//! - of another branch never touches this run (the registry is keyed by the remote ref);
//! - of the same branch at the same commit while its run lives starts nothing ([`Decision::Running`]);
//! - of the same branch at a new commit **cancels the unfinished run of the old commit through its handle** ([`Decision::Start`] with
//!   `supersede`): the old run is asked to stop (SIGTERM, only while its pid still belongs to it, [`paddock_proc::ask`]), ends its rows
//!   through the stop flag, writes its record as not finished (so "not held", never a pass) and removes its worktree. A run that cannot
//!   be confirmed running is left to end by itself; the new run starts either way.
//!
//! A green record of the commit starts nothing ([`Decision::Held`], ER-49: a commit is tested once); a red one starts nothing and says so
//! ([`Decision::Failed`]), so the same red commit is not paid for twice.
//!
//! The decision is pure ([`decide`]); the process work is behind [`Starter`] so a test never starts a process (ER-14, ER-45).

use super::train_split::SlowState;
use paddock_ci_config::settings::PADDOCK_DETACHED_SLOW_ENTRY;
use paddock_proc::{Presence, ProcessId, StartTime};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The environment variable that names the registry entry file of a detached run: set by the starter on the child, read by the child
/// to remove its entry at its end ([`EntryGuard`]).
pub const ENTRY_VAR: &str = PADDOCK_DETACHED_SLOW_ENTRY.name;

/// The command the hook starts, after the program: what the detached run is.
pub const COMMAND: &[&str] = &["check", "--pre-push", "--refs-from-stdin", "--set", "slow"];

/// The handle of one detached run, as the registry holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The remote ref the push was for: the key.
    pub remote_ref: String,
    /// The commit the run checks.
    pub sha: String,
    /// The run's process id.
    pub pid: u32,
    /// When the run's process started (microseconds since the Unix epoch; 0 when it could not be read).
    pub start_micros: u64,
    /// The file the run writes its output to.
    pub log: PathBuf,
}

impl Entry {
    /// The registry's JSON for this entry.
    fn json(&self) -> Value {
        json!({"remote_ref": self.remote_ref, "sha": self.sha, "pid": self.pid, "start_micros": self.start_micros, "log": self.log})
    }

    /// The entry in `text`, or `None` when it is not one.
    fn parse(text: &str) -> Option<Entry> {
        let v: Value = serde_json::from_str(text).ok()?;
        Some(Entry {
            remote_ref: v["remote_ref"].as_str()?.to_string(),
            sha: v["sha"].as_str()?.to_string(),
            pid: u32::try_from(v["pid"].as_u64()?).ok()?,
            start_micros: v["start_micros"].as_u64()?,
            log: PathBuf::from(v["log"].as_str()?),
        })
    }

    /// The process, as the handle names it; `None` when its start time was not read (then nothing is acted on).
    pub fn process(&self) -> Option<ProcessId> {
        (self.start_micros != 0).then(|| ProcessId::new(self.pid, StartTime::from_micros(self.start_micros)))
    }

    /// `pid <n> (started at <µs> µs)`, the identity the push prints.
    pub fn handle(&self) -> String {
        format!("pid {} (started at {} µs)", self.pid, self.start_micros)
    }
}

/// What a push does about the slow rows of its commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    /// A finished green record exists for the commit: nothing to start.
    Held,
    /// A finished red record exists for the commit (the row ids): nothing to start, the failure is named.
    Failed(Vec<String>),
    /// A run of this commit for this ref lives: nothing to start.
    Running(Entry),
    /// Start a run; first cancel `supersede`, the unfinished run of an older commit of the same ref, through its handle.
    Start {
        /// The older run to stop.
        supersede: Option<Entry>,
    },
}

/// The decision, pure: `entry` is the registry's entry for the pushed ref, `slow` the record of the pushed commit, `presence` the look at
/// a run's process (it errs towards "alive": an unknown look never starts a second copy, rule 53).
pub fn decide(entry: Option<&Entry>, slow: &SlowState, sha: &str, remote_ref: &str, presence: &dyn Fn(&Entry) -> Presence) -> Decision {
    match slow {
        SlowState::Green => return Decision::Held,
        SlowState::Failed(ids) => return Decision::Failed(ids.clone()),
        SlowState::NotHeld(_) => {}
    }
    let mine = entry.filter(|e| e.remote_ref == remote_ref && presence(e) != Presence::Gone);
    match mine {
        Some(e) if e.sha == sha => Decision::Running(e.clone()),
        Some(e) => Decision::Start {
            supersede: Some(e.clone()),
        },
        None => Decision::Start { supersede: None },
    }
}

/// `<state>/slow-runs`: the folder the registry, the logs and nothing else of this module live in (owned by this module, ER-51).
pub fn dir(state: &Path) -> PathBuf {
    state.join("slow-runs")
}

/// The registry file of a remote ref: the ref with every character outside `[A-Za-z0-9._-]` as `_`, so no ref names another folder. Two refs that
/// map to one file are told apart by the ref stored inside ([`read_entry`] compares it).
pub fn entry_path(state: &Path, remote_ref: &str) -> PathBuf {
    let name: String = remote_ref
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    dir(state).join(format!("{}.json", name.chars().take(160).collect::<String>()))
}

/// The entry of `remote_ref`, or `None` when there is none, it cannot be read or it names another ref.
pub fn read_entry(state: &Path, remote_ref: &str) -> Option<Entry> {
    let text = std::fs::read_to_string(entry_path(state, remote_ref)).ok()?;
    Entry::parse(&text).filter(|e| e.remote_ref == remote_ref)
}

/// Writes the entry of a run.
pub fn write_entry(state: &Path, entry: &Entry) -> Result<(), String> {
    let path = entry_path(state, &entry.remote_ref);
    std::fs::create_dir_all(dir(state)).map_err(|e| format!("{}: {e}", dir(state).display()))?;
    std::fs::write(&path, entry.json().to_string()).map_err(|e| format!("{}: {e}", path.display()))
}

/// The run removes its own entry when it ends: a guard held for the whole `command_in`, so every way out (success, a failed row, a
/// cancel, an error, a panic) cleans up. It removes the file only when the entry is still its own (this pid): a newer run of the same ref
/// has replaced it otherwise, and that one is not ours to delete (ER-51).
pub struct EntryGuard {
    path: PathBuf,
    pid: u32,
}

impl EntryGuard {
    /// The guard for the entry file `path` this process was started with ([`ENTRY_VAR`]).
    pub fn new(path: PathBuf) -> EntryGuard {
        EntryGuard {
            path,
            pid: std::process::id(),
        }
    }
}

impl Drop for EntryGuard {
    fn drop(&mut self) {
        let own = std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|t| Entry::parse(&t))
            .is_some_and(|e| e.pid == self.pid);
        if own {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// How many logs of detached runs are kept (the newest; the log of a live run is never removed).
pub const KEEP_LOGS: usize = 20;

/// The size limit and eviction of `<state>/slow-runs` (ER-51, docs/kept-folders.toml): registry entries whose process is gone (a run
/// that was killed before its guard ran) are removed, and of the logs the newest [`KEEP_LOGS`] stay, plus any log a live entry names. A
/// file this cannot read or remove is skipped, never fatal. Returns how many files it removed.
pub fn prune(state: &Path, keep: usize, presence: &dyn Fn(&Entry) -> Presence) -> usize {
    let Ok(read) = std::fs::read_dir(dir(state)) else { return 0 };
    let (mut removed, mut live_logs, mut logs) = (0, Vec::new(), Vec::new());
    for f in read.flatten() {
        let path = f.path();
        match path.extension().and_then(|e| e.to_str()) {
            Some("json") => {
                let Some(e) = std::fs::read_to_string(&path).ok().and_then(|t| Entry::parse(&t)) else {
                    continue;
                };
                if presence(&e) == Presence::Gone {
                    removed += usize::from(std::fs::remove_file(&path).is_ok());
                } else {
                    live_logs.push(e.log);
                }
            }
            Some("log") => {
                if let Some(t) = f.metadata().ok().and_then(|m| m.modified().ok()) {
                    logs.push((t, path));
                }
            }
            _ => {}
        }
    }
    logs.sort_by_key(|l| std::cmp::Reverse(l.0));
    for (_, path) in logs.into_iter().skip(keep) {
        if !live_logs.contains(&path) {
            removed += usize::from(std::fs::remove_file(&path).is_ok());
        }
    }
    removed
}

/// What the starter is asked to run.
#[derive(Debug, Clone)]
pub struct Request {
    /// The repository root the detached run checks the commit of (`--root`).
    pub root: PathBuf,
    /// The remote ref and the commit.
    pub remote_ref: String,
    /// The commit.
    pub sha: String,
    /// The push's own lines (git's pre-push input), the run's standard input.
    pub stdin: String,
    /// The remote of the push (`--remote`), when the hook named one.
    pub remote: Option<String>,
    /// `--base`, when the push named one.
    pub base: Option<String>,
    /// `--all-apps`.
    pub all_apps: bool,
    /// The state folder: the registry and the log go under it.
    pub state: PathBuf,
}

/// What the starter does with processes: the real one starts and asks processes; a test's records what it was asked.
pub trait Starter {
    /// Starts the detached run and returns its handle (the entry is written by the caller).
    fn start(&self, req: &Request) -> Result<Entry, String>;
    /// Asks the run `entry` names to stop, through its handle. Returns what was done, for the line the push prints.
    fn cancel(&self, entry: &Entry) -> String;
    /// The look at a run's process (an entry with no readable start time is `Unknown`).
    fn presence(&self, entry: &Entry) -> Presence;
}

/// The real starter: the tool itself, detached ([`paddock_proc::spawn_detached`]: its own process group, outliving the hook).
pub struct Real;

impl Starter for Real {
    fn start(&self, req: &Request) -> Result<Entry, String> {
        use std::io::Write;
        let program = crate::tool_cache::self_exe().map_err(|e| format!("this program cannot be found to start the slow rows: {e}"))?;
        std::fs::create_dir_all(dir(&req.state)).map_err(|e| format!("{}: {e}", dir(&req.state).display()))?;
        let log = dir(&req.state).join(format!("{}-{}.log", &req.sha[..req.sha.len().min(12)], super::exec::run_token()));
        let out = std::fs::File::create(&log).map_err(|e| format!("{}: {e}", log.display()))?;
        let err = out.try_clone().map_err(|e| format!("{}: {e}", log.display()))?;
        let mut child = spawn(&program, req, out, err).map_err(|e| e.to_string())?;
        // The push's lines are a few hundred bytes: the pipe holds them, so the run reads them after the hook has ended.
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(req.stdin.as_bytes())
                .map_err(|e| format!("the push's lines could not be handed to the run: {e}"))?;
        }
        let pid = child.id();
        wait_for_own_hold(pid);
        let start_micros = ProcessId::of(pid).map_or(0, |p| p.started().as_micros());
        Ok(Entry {
            remote_ref: req.remote_ref.clone(),
            sha: req.sha.clone(),
            pid,
            start_micros,
            log,
        })
    }

    fn cancel(&self, entry: &Entry) -> String {
        match entry.process() {
            None => format!(
                "the older run {} has no readable start time, so it is left to end by itself",
                entry.handle()
            ),
            Some(id) => match paddock_proc::ask_outcome(id) {
                paddock_proc::Ending::Ended => format!(
                    "asked the older run {} to stop (it ends its rows and removes its worktree)",
                    entry.handle()
                ),
                other => format!(
                    "the older run {} was not stopped ({other:?}); it is left to end by itself",
                    entry.handle()
                ),
            },
        }
    }

    fn presence(&self, entry: &Entry) -> Presence {
        entry.process().map_or(Presence::Unknown, ProcessId::presence)
    }
}

/// The credentials the run itself uses: the server's token (without it every remote row falls back to this machine, `RemoteJob::ports`)
/// and git's ways to sign in when it pushes the gate ref. Its rows' programs get none of them (`exec::ci_test_env_names`).
const NEEDS: [&str; 4] = ["GITEA_TOKEN", "SSH_AUTH_SOCK", "GIT_ASKPASS", "SSH_ASKPASS"];

/// Starts `program` as the detached run of `req`, writing to `out` and `err`.
fn spawn(program: &Path, req: &Request, out: std::fs::File, err: std::fs::File) -> Result<std::process::Child, paddock_proc::DetachError> {
    let mut cmd = paddock_proc::command(program);
    cmd.args(COMMAND).arg("--root").arg(&req.root);
    if let Some(r) = &req.remote {
        cmd.args(["--remote", r]);
    }
    if let Some(b) = &req.base {
        cmd.args(["--base", b]);
    }
    if req.all_apps {
        cmd.arg("--all-apps");
    }
    // The hook's environment names the pushing worktree; the run names its own folders (crate::git_env).
    for v in crate::git_env::REPO_VARS {
        cmd.env_remove(v);
    }
    cmd.env(ENTRY_VAR, entry_path(&req.state, &req.remote_ref))
        .current_dir(&req.root)
        .stdin(std::process::Stdio::piped())
        .stdout(out)
        .stderr(err);
    crate::child_env::spawn_own_run(&mut cmd, &NEEDS)
}

/// The run holds paddock-dev itself ([`crate::tool_cache::hold_self`]) as its first step; this push releases its own hold when it ends,
/// and the run was started from it. Waits (bounded, ER-32) for the run's own hold before the push goes on; a run that makes none
/// within the bound is said on standard error, and the push still ends (its record then says what the run met).
fn wait_for_own_hold(pid: u32) {
    if !crate::tool_cache::holds_self() {
        return;
    }
    let env: std::collections::HashMap<String, String> = crate::process_env::vars().collect();
    // clock: matter — the push goes on, and says that the run made no hold
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let why = match crate::tool_cache::hold_of_pid(&env, pid) {
            Ok(Some(_)) => return,
            Ok(None) => String::new(),
            Err(why) => format!(" ({why})"),
        };
        if std::time::Instant::now() >= deadline {
            eprintln!(
                "::warning::no hold of paddock-dev by the detached slow run {pid} was seen within 10 s{why}; it may lose its binary when this push ends. Next step: read its log; run `./dev merge check --gates` to run the rows itself."
            );
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

/// What a push printed and did about its slow rows, for the JSON beside the text.
#[derive(Debug, Clone, PartialEq)]
pub struct Started {
    /// The line the push prints (one line, ER-27).
    pub line: String,
    /// The word for the report data: `started`, `held`, `failed`, `running` or `not started`.
    pub outcome: &'static str,
}

/// Starts (or declines to start) the slow rows of the pushed commit `sha` of `remote_ref` and says which in one line. A failure to start is
/// a `::warning::` that says the slow rows were not run and that landing reads them as not held (ER-33): never a pass, never a refusal of a
/// push whose fast rows passed.
pub fn start_for_push(starter: &dyn Starter, req: &Request) -> Started {
    prune(&req.state, KEEP_LOGS, &|e| starter.presence(e));
    let slow = super::train_split::read(&req.state, &req.sha);
    let entry = read_entry(&req.state, &req.remote_ref);
    let short = &req.sha[..req.sha.len().min(12)];
    match decide(entry.as_ref(), &slow, &req.sha, &req.remote_ref, &|e| starter.presence(e)) {
        Decision::Held => Started {
            line: format!("pre-push: slow rows of {short}: a finished green record exists, not run again (ER-49)"),
            outcome: "held",
        },
        Decision::Failed(ids) => Started {
            line: format!(
                "::warning::pre-push: slow rows of {short}: the recorded run FAILED ({}); not run again. Next step: fix and push a new commit, or run `./dev check --pre-push --refs-from-stdin --set slow` yourself",
                ids.join(", ")
            ),
            outcome: "failed",
        },
        Decision::Running(e) => Started {
            line: format!(
                "pre-push: slow rows of {short} already run detached: {}, log {}",
                e.handle(),
                e.log.display()
            ),
            outcome: "running",
        },
        Decision::Start { supersede } => {
            let said = supersede.as_ref().map(|old| {
                format!(
                    "{}; its commit {} is superseded by this push",
                    starter.cancel(old),
                    &old.sha[..old.sha.len().min(12)]
                )
            });
            match starter.start(req) {
                Ok(entry) => {
                    let wrote = write_entry(&req.state, &entry);
                    let mut line = format!(
                        "pre-push: slow rows (host tests) of {short} started detached: {}, log {}. Result: the last line of the log, or `./dev ci landing-held --sha {}`; the member gate reuses a green record and refuses a red one",
                        entry.handle(),
                        entry.log.display(),
                        req.sha
                    );
                    if let Some(s) = said {
                        line.push_str(&format!("\npre-push: {s}"));
                    }
                    if let Err(e) = wrote {
                        line.push_str(&format!(
                            "\n::warning::pre-push: the handle of the detached run was not recorded ({e}); a later push cannot cancel it"
                        ));
                    }
                    Started { line, outcome: "started" }
                }
                Err(e) => Started {
                    line: format!(
                        "::warning::pre-push: the slow rows of {short} were NOT started: {e}. Landing reads them as not held. Next step: run `./dev check --pre-push --refs-from-stdin --set slow` on the commit yourself"
                    ),
                    outcome: "not started",
                },
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    fn entry(remote_ref: &str, sha: &str, pid: u32) -> Entry {
        Entry {
            remote_ref: remote_ref.into(),
            sha: sha.into(),
            pid,
            start_micros: 7,
            log: PathBuf::from("x/log"),
        }
    }

    const NOT_HELD: fn() -> SlowState = || SlowState::NotHeld("none".into());

    fn alive(_: &Entry) -> Presence {
        Presence::Running
    }
    fn gone(_: &Entry) -> Presence {
        Presence::Gone
    }

    /// The pure decision: every record state and every registry state, one answer each.
    #[test]
    fn a_push_starts_a_run_only_when_the_commit_has_no_record_and_no_live_run() {
        let r = "refs/heads/feat/x";
        let mine = entry(r, "aaa", 10);
        assert_eq!(decide(None, &SlowState::Green, "aaa", r, &alive), Decision::Held);
        assert_eq!(
            decide(Some(&mine), &SlowState::Failed(vec!["tests crates".into()]), "aaa", r, &alive),
            Decision::Failed(vec!["tests crates".into()])
        );
        assert_eq!(decide(None, &NOT_HELD(), "aaa", r, &alive), Decision::Start { supersede: None });
        assert_eq!(decide(Some(&mine), &NOT_HELD(), "aaa", r, &alive), Decision::Running(mine.clone()));
        // A run that ended without cleaning up (a crash) is not a live run: the same commit starts again.
        assert_eq!(
            decide(Some(&mine), &NOT_HELD(), "aaa", r, &gone),
            Decision::Start { supersede: None }
        );
        // An unknown look errs towards alive: no second copy.
        assert_eq!(
            decide(Some(&mine), &NOT_HELD(), "aaa", r, &|_| Presence::Unknown),
            Decision::Running(mine.clone())
        );
    }

    /// Hold, watch, end (ER-51): a newer commit of the SAME ref supersedes the unfinished run; another ref's run is never touched.
    #[test]
    fn a_newer_push_of_the_same_branch_supersedes_its_run_and_never_another_branchs() {
        let r = "refs/heads/feat/x";
        let old = entry(r, "aaa", 10);
        assert_eq!(
            decide(Some(&old), &NOT_HELD(), "bbb", r, &alive),
            Decision::Start {
                supersede: Some(old.clone())
            }
        );
        // The older run already ended: nothing to cancel.
        assert_eq!(
            decide(Some(&old), &NOT_HELD(), "bbb", r, &gone),
            Decision::Start { supersede: None }
        );
        // Another branch's entry (the registry file of another ref, or a file that names another ref) is not this ref's.
        let other = entry("refs/heads/feat/y", "ccc", 11);
        assert_eq!(
            decide(Some(&other), &NOT_HELD(), "bbb", r, &alive),
            Decision::Start { supersede: None }
        );
    }

    #[derive(Default)]
    struct Fake {
        started: RefCell<Vec<String>>,
        cancelled: RefCell<Vec<(String, u32)>>,
        fail: bool,
    }

    impl Starter for Fake {
        fn start(&self, req: &Request) -> Result<Entry, String> {
            if self.fail {
                return Err("no program".into());
            }
            self.started.borrow_mut().push(req.sha.clone());
            Ok(Entry {
                remote_ref: req.remote_ref.clone(),
                sha: req.sha.clone(),
                pid: 100 + self.started.borrow().len() as u32,
                start_micros: 9,
                log: req.state.join("slow-runs/x.log"),
            })
        }
        fn cancel(&self, e: &Entry) -> String {
            self.cancelled.borrow_mut().push((e.sha.clone(), e.pid));
            format!("asked {}", e.handle())
        }
        fn presence(&self, _: &Entry) -> Presence {
            Presence::Running
        }
    }

    fn request(state: &Path, remote_ref: &str, sha: &str) -> Request {
        Request {
            root: state.to_path_buf(),
            remote_ref: remote_ref.into(),
            sha: sha.into(),
            stdin: String::new(),
            remote: None,
            base: None,
            all_apps: false,
            state: state.to_path_buf(),
        }
    }

    /// The detached run dispatches the remote gate rows and pushes their ref itself, so it needs the server's token and git's way to sign
    /// in; without the token it runs every row on the Mac and nothing turns red. No other credential reaches it.
    #[test]
    fn the_detached_run_gets_what_the_remote_rows_need_and_no_other_credential() {
        let d = tempfile::tempdir().unwrap();
        let run = paddock_testkit::StandIn::new(d.path(), "run")
            .records_env(&crate::child_env::planted::names())
            .install()
            .unwrap();
        let mut env = paddock_testkit::env_lock();
        crate::child_env::planted::plant(&mut env, d.path());
        let file = |n: &str| std::fs::File::create(d.path().join(n)).unwrap();
        let mut child = spawn(run.program(), &request(d.path(), "refs/heads/x", "abc"), file("out"), file("err")).unwrap();
        assert!(child.wait().unwrap().success());
        crate::child_env::planted::assert_seen(
            &run,
            &["GITEA_TOKEN", "SSH_AUTH_SOCK", crate::child_env::planted::SETTING],
            d.path(),
        );
    }

    /// The whole push-side flow over a fake starter and a temporary state folder (never the real one, ER-14, ER-45).
    #[test]
    fn a_push_starts_one_run_names_it_and_a_second_push_of_the_same_commit_starts_none() {
        let d = tempfile::tempdir().unwrap();
        let f = Fake::default();
        let a = start_for_push(&f, &request(d.path(), "refs/heads/feat/x", "aaaaaaaaaaaaaaaa"));
        assert_eq!(a.outcome, "started");
        assert!(
            a.line.contains("pid 101") && a.line.contains("started at 9") && a.line.contains("log "),
            "{}",
            a.line
        );
        assert!(a.line.contains("landing-held --sha aaaaaaaaaaaaaaaa"), "{}", a.line);
        assert_eq!(read_entry(d.path(), "refs/heads/feat/x").unwrap().pid, 101);
        let b = start_for_push(&f, &request(d.path(), "refs/heads/feat/x", "aaaaaaaaaaaaaaaa"));
        assert_eq!(b.outcome, "running", "{}", b.line);
        assert_eq!(f.started.borrow().len(), 1, "the same commit is not started twice");
        assert!(f.cancelled.borrow().is_empty());
    }

    #[test]
    fn a_newer_commit_cancels_the_old_run_by_its_handle_and_leaves_other_branches_alone() {
        let d = tempfile::tempdir().unwrap();
        let f = Fake::default();
        start_for_push(&f, &request(d.path(), "refs/heads/feat/x", "aaaaaaaaaaaaaaaa"));
        start_for_push(&f, &request(d.path(), "refs/heads/feat/y", "cccccccccccccccc"));
        let n = start_for_push(&f, &request(d.path(), "refs/heads/feat/x", "bbbbbbbbbbbbbbbb"));
        assert_eq!(n.outcome, "started");
        assert_eq!(
            *f.cancelled.borrow(),
            [("aaaaaaaaaaaaaaaa".to_string(), 101)],
            "only feat/x's own older run, by its pid"
        );
        assert!(n.line.contains("superseded") && n.line.contains("pid 101"), "{}", n.line);
        assert_eq!(read_entry(d.path(), "refs/heads/feat/x").unwrap().sha, "bbbbbbbbbbbbbbbb");
        assert_eq!(
            read_entry(d.path(), "refs/heads/feat/y").unwrap().pid,
            102,
            "feat/y's handle is untouched"
        );
    }

    /// A start that fails is said, never a pass (ER-33), and a green or red record starts nothing.
    #[test]
    fn a_failed_start_is_a_warning_and_a_recorded_commit_starts_nothing() {
        let d = tempfile::tempdir().unwrap();
        let bad = Fake {
            fail: true,
            ..Default::default()
        };
        let s = start_for_push(&bad, &request(d.path(), "refs/heads/feat/x", "aaaaaaaaaaaaaaaa"));
        assert_eq!(s.outcome, "not started");
        assert!(s.line.starts_with("::warning::") && s.line.contains("not held"), "{}", s.line);
        let f = Fake::default();
        super::super::train_split::start(d.path(), "aaaaaaaaaaaaaaaa").unwrap();
        super::super::train_split::finish(d.path(), "aaaaaaaaaaaaaaaa", &[]).unwrap();
        assert_eq!(
            start_for_push(&f, &request(d.path(), "refs/heads/feat/x", "aaaaaaaaaaaaaaaa")).outcome,
            "held"
        );
        assert!(f.started.borrow().is_empty());
    }

    /// The run removes its own entry at its end, and only its own: a newer run's entry stays.
    #[test]
    fn the_run_removes_its_own_entry_and_never_a_newer_runs() {
        let d = tempfile::tempdir().unwrap();
        let r = "refs/heads/feat/x";
        write_entry(d.path(), &entry(r, "aaa", std::process::id())).unwrap();
        drop(EntryGuard::new(entry_path(d.path(), r)));
        assert!(read_entry(d.path(), r).is_none(), "its own entry is removed");
        write_entry(d.path(), &entry(r, "bbb", std::process::id() + 1)).unwrap();
        drop(EntryGuard::new(entry_path(d.path(), r)));
        assert_eq!(
            read_entry(d.path(), r).unwrap().sha,
            "bbb",
            "a newer run's entry is not ours to remove"
        );
    }

    /// ER-51: the folder stays bounded: old logs go beyond the newest few, a live run's log stays whatever its age, and the entry of a run
    /// that is gone goes with it.
    #[test]
    fn the_folder_keeps_the_newest_logs_a_live_runs_log_and_drops_the_entries_of_runs_that_are_gone() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir(d.path())).unwrap();
        let log = |n: u32| dir(d.path()).join(format!("{n:02}.log"));
        // Distinct, known ages (no sleep): log n is n minutes newer than log 0.
        for n in 0..6u32 {
            let f = std::fs::File::create(log(n)).unwrap();
            f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000 + u64::from(n) * 60))
                .unwrap();
        }
        let live = Entry {
            log: log(0),
            ..entry("refs/heads/live", "aaa", 1)
        };
        let dead = Entry {
            log: log(1),
            ..entry("refs/heads/dead", "bbb", 2)
        };
        write_entry(d.path(), &live).unwrap();
        write_entry(d.path(), &dead).unwrap();
        let looks = |e: &Entry| if e.pid == 2 { Presence::Gone } else { Presence::Running };
        let removed = prune(d.path(), 2, &looks);
        assert!(read_entry(d.path(), "refs/heads/live").is_some() && read_entry(d.path(), "refs/heads/dead").is_none());
        assert!(log(5).try_exists().unwrap() && log(4).try_exists().unwrap(), "the newest two stay");
        assert!(log(0).try_exists().unwrap(), "a live run's log stays although it is the oldest");
        assert!(!log(1).try_exists().unwrap() && !log(2).try_exists().unwrap() && !log(3).try_exists().unwrap());
        assert_eq!(removed, 4, "the dead entry and three logs");
    }

    #[test]
    fn a_ref_cannot_name_another_folder() {
        let p = entry_path(Path::new("s"), "refs/heads/../../etc/x y");
        assert_eq!(p.parent().unwrap(), Path::new("s/slow-runs"));
        assert!(!p.file_name().unwrap().to_string_lossy().contains('/'));
    }
}
