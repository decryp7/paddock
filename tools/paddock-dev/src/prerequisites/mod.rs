//! `./dev worktree ready`: a worktree is made ready in one step from one register (`docs/prerequisites.toml`), and a check never prepares
//! anything (ADR NEW-worktree-ready, option B; user decision 263, 2026-12-04; ER-21, ER-45).
//!
//! Before it, five places prepared a worktree each their own way: `worktree add` cloned `node_modules`, `sccache env` was run by hand,
//! generators printed `setup` strings that said `npm ci`, `cargo xtask libduckdb` was run by hand, and `debrief test-setup` was the sixth.
//! Now the register declares each prerequisite once ([`registry`]); [`run`] decides what a request reaches and whether each is current;
//! this module holds the one per-worktree lock, the real commands and the callers' entry points:
//!
//! - `worktree add` makes the eager entries ([`ready_note`]; a failure is a warning with the next step, never a failed `add`);
//! - `merge sync-member` makes the eager entries and what the generators its change makes due `need` ([`crate::merge_check::sync_member`]);
//! - `./dev worktree ready [--needs <id>,...]` by hand.
//!
//! The lock is `<git dir of the worktree>/paddock-ready/ready.lock` (kernel file lock, [`std::fs::File::try_lock`]), held for a whole run so
//! two preparers of one worktree never make a prerequisite twice; the second finds it current. It is waited for by [`paddock_proc::waiting_lock`] and
//! never taken while holding a cache's per-key lock (ER-43): a setup takes those inside its own process. Stamps (the content key of
//! the last good setup) live beside it. Commands inherit the caller's environment (ER-47); a machine tool is checked and named, never
//! installed (ER-14); nothing is written outside the worktree or a cache that has its own entry (ER-51).
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod before_rows;
pub mod registry;
pub mod run;

use clap::Args;
use paddock_cli::{CliError, Report};
use paddock_proc::waiting_lock::{LockWait, NamedLock};
use registry::Registry;
use run::{Host, Verdict};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Most output of a command kept (the tail names a failure).
const OUTPUT_CAP: usize = 64 * 1024;
/// The folder below the worktree's git dir that holds the lock and the stamps.
const STATE: &str = "paddock-ready";

/// How a command ended that a person stopped.
const STOPPED: &str = "stopped (Ctrl+C or a stop signal)";

/// Arguments of `dev worktree ready`.
#[derive(Args, Debug)]
pub struct ReadyArgs {
    /// Make these prerequisites (and what they require) instead of the eager ones; comma-separated or repeated. Ids are in
    /// docs/prerequisites.toml.
    #[arg(long, value_delimiter = ',')]
    pub needs: Vec<String>,
}

/// The state folder of the worktree at `root`: below its own git dir, so it goes with the worktree.
fn state_dir(root: &Path) -> Result<PathBuf, String> {
    let dir = crate::git::Git::new(root)
        .text(&["rev-parse", "--absolute-git-dir"])
        .map_err(|e| format!("the git dir of {} cannot be read: {e}", root.display()))?;
    Ok(PathBuf::from(dir.trim()).join(STATE))
}

/// Takes the lock of `dir`; `log` hears whom it waits for, and `stop` ends the wait.
pub fn lock(dir: &Path, stop: &AtomicBool, log: &dyn Fn(&str)) -> Result<NamedLock, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    LockWait::new(&dir.join("ready.lock"), "./dev worktree ready")
        .until(&|| stop.load(Ordering::SeqCst))
        .take(&mut |line| log(line))
        .map_err(|e| e.to_string())
}

/// Passes on to a person what a running program writes into a file.
struct Follow {
    file: std::fs::File,
    /// What came of a line that has not ended.
    begun: Vec<u8>,
}

impl Follow {
    /// Hands the whole lines that came since the last call to `log`, and at the `end` what stands behind the last one too.
    fn pass_on(&mut self, end: bool, log: &dyn Fn(&str)) -> std::io::Result<()> {
        use std::io::Read;
        self.file.read_to_end(&mut self.begun)?;
        let whole = match self.begun.iter().rposition(|b| *b == b'\n') {
            _ if end => self.begun.len(),
            Some(last) => last + 1,
            None => 0,
        };
        let lines: Vec<u8> = self.begun.drain(..whole).collect();
        String::from_utf8_lossy(&lines).lines().for_each(log);
        Ok(())
    }
}

/// Runs `cmd`, which writes into `file`, and hands each of its lines to `log` as it comes: a set-up that waits for another one's lock says there
/// for whom. The caller holds the worktree's lock, so the file has one writer. `stop` ends `cmd` and what it started.
fn run_followed(cmd: std::process::Command, file: &Path, what: &str, stop: &AtomicBool, log: &dyn Fn(&str)) -> Result<(), String> {
    use paddock_proc::{Outcome, Sink, run_waited_noting};
    let made = std::fs::File::create(file).and_then(|_| std::fs::File::open(file));
    let file_read = made.map_err(|e| format!("cannot make {}: {e}", file.display()))?;
    let mut follow = Follow {
        file: file_read,
        begun: Vec::new(),
    };
    let unread = |e: std::io::Error| log(&format!("ready: what {what} says cannot be read: {e}"));
    let ran = std::thread::scope(|s| {
        // `deps` has ends of its own, and one that waits says so every minute.
        let run = s.spawn(|| run_waited_noting(cmd, crate::ci_tool::build_limits(), Sink::File(file.to_path_buf()), stop, &|_| {}));
        while !run.is_finished() {
            // pace: a person reads along
            std::thread::sleep(Duration::from_millis(100));
            if let Err(e) = follow.pass_on(false, log) {
                unread(e);
                break;
            }
        }
        run.join()
    });
    if let Err(e) = follow.pass_on(true, log) {
        unread(e);
    }
    let ran = ran
        .map_err(|_| format!("{what}: the wait for it panicked"))?
        .map_err(|e| format!("cannot start {what}: {e}"))?;
    let said = || crate::ci_tool::read_tail(file, 600).trim().to_string();
    match ran.outcome {
        _ if ran.cancelled => Err(format!("{what} was {STOPPED}")),
        Outcome::Exited(s) if s.success() => Ok(()),
        Outcome::Exited(s) => Err(format!("{what} ended with {s}: {}", said())),
        Outcome::TimedOut | Outcome::OutputCap => Err(format!(
            "{what} {}: {}",
            ran.not_known.as_deref().unwrap_or("was ended, because it did not get on"),
            said()
        )),
    }
}

/// Makes what `ids` reach ready under the worktree's lock with `host`; `stop` ends the wait for that lock.
pub fn ready_locked(
    reg: &Registry,
    ids: &[String],
    host: &dyn Host,
    state: &Path,
    stop: &AtomicBool,
    log: &dyn Fn(&str),
) -> Result<Vec<run::Line>, String> {
    let _held = lock(state, stop, log)?;
    run::ready(reg, ids, host, log)
}

/// The real [`Host`]: files of the worktree, stamps beside its lock, `./dev` through this very binary and machine tools through the path.
struct Real<'a> {
    root: PathBuf,
    state: PathBuf,
    /// Set when a person stops the command: the set-up that runs is ended, and none is started any more.
    stop: &'a AtomicBool,
    /// Hears what a set-up prints.
    log: &'a dyn Fn(&str),
}

impl Real<'_> {
    fn stamp_file(&self, id: &str) -> PathBuf {
        stamp_file(&self.state, id)
    }
}

fn stamp_file(state: &Path, id: &str) -> PathBuf {
    state.join(format!("{id}.key"))
}

/// Forgets in `state` which key the last good setup of `id` saw. Nothing to forget is fine.
fn forget_in(state: &Path, id: &str) -> Result<(), String> {
    match std::fs::remove_file(stamp_file(state, id)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// For a command that a person can start by hand and that replaces what `id` provides in the worktree at `root`: call it first. What
/// lies there afterwards, whole or half, is not what `ready` recorded.
pub fn forget(root: &Path, id: &str) -> Result<(), String> {
    state_dir(root)
        .and_then(|state| forget_in(&state, id))
        .map_err(|why| format!("not started, because the record of the last good {id} stays: {why}"))
}

/// The text a failed command leaves: the tail of its stderr, else of its stdout.
fn tail_of(out: &paddock_proc::Output) -> String {
    let said = out.stderr().last_words();
    let text = if said.is_empty() { out.stdout().last_words() } else { said };
    let text = text.trim();
    let from = text.len().saturating_sub(600);
    let from = (from..text.len()).find(|i| text.is_char_boundary(*i)).unwrap_or(0);
    text[from..].to_string()
}

fn run_checked(cmd: std::process::Command, limits: paddock_proc::Limits, what: &str) -> Result<paddock_proc::Output, String> {
    let out = paddock_proc::run_bounded(cmd, limits.max_output(OUTPUT_CAP)).map_err(|e| format!("cannot start {what}: {e}"))?;
    match &out.outcome {
        paddock_proc::Outcome::Exited(s) if s.success() => Ok(out),
        paddock_proc::Outcome::Exited(s) => Err(format!("{what} ended with {s}: {}", tail_of(&out))),
        _ => Err(format!("{what} {}", out.unfinished().unwrap_or_default())),
    }
}

impl Host for Real<'_> {
    fn exists(&self, path: &str) -> Result<bool, String> {
        self.root.join(path).try_exists().map_err(|e| e.to_string())
    }

    fn key_of(&self, keys: &[String]) -> Result<String, String> {
        let mut h = Sha256::new();
        for k in keys {
            let p = self.root.join(k);
            let is_dir = p.metadata().map_err(|e| format!("{k} cannot be read: {e}"))?.is_dir();
            let part = if is_dir {
                // A folder's committed tree id: one git call, content-addressed.
                crate::git::Git::new(&self.root)
                    .text(&["rev-parse", &format!("HEAD:{k}")])
                    .map(|t| t.trim().to_string())
                    .map_err(|e| format!("the tree id of {k} cannot be read: {e}"))?
            } else {
                let bytes = std::fs::read(&p).map_err(|e| format!("{k} cannot be read: {e}"))?;
                Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect()
            };
            h.update(format!("{k}:{part}\n").as_bytes());
        }
        Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
    }

    fn stamp(&self, id: &str) -> Option<String> {
        // conformance: dropped-error — without a stamp the setup counts as due and runs again
        std::fs::read_to_string(self.stamp_file(id)).ok().map(|t| t.trim().to_string())
    }

    fn write_stamp(&self, id: &str, key: &str) -> Result<(), String> {
        std::fs::create_dir_all(&self.state).map_err(|e| format!("cannot make {}: {e}", self.state.display()))?;
        std::fs::write(self.stamp_file(id), format!("{key}\n")).map_err(|e| format!("cannot write the stamp of {id}: {e}"))
    }

    fn forget_stamp(&self, id: &str) -> Result<(), String> {
        forget_in(&self.state, id)
    }

    fn run_setup(&self, command: &str) -> Result<(), String> {
        if self.stop.load(Ordering::SeqCst) {
            return Err(format!("not started, because this command was {STOPPED}"));
        }
        let mut words = command.split_whitespace();
        let program = match words.next() {
            // This binary, not the worktree's `./dev` script: the script may first build paddock-dev for a tree that has none yet.
            Some("./dev") => crate::tool_cache::self_exe().map_err(|e| format!("cannot find this program: {e}"))?,
            Some("npm") => PathBuf::from("npm"),
            _ => return Err(format!("`{command}` is neither a `./dev` command nor an `npm run` script")),
        };
        let mut cmd = paddock_proc::command(&program);
        cmd.args(words).current_dir(&self.root);
        std::fs::create_dir_all(&self.state).map_err(|e| format!("cannot make {}: {e}", self.state.display()))?;
        run_followed(cmd, &self.state.join("set-up.log"), &format!("`{command}`"), self.stop, self.log)
    }

    fn probe(&self, argv: &[String]) -> Result<String, String> {
        let (program, args) = argv.split_first().ok_or("no command")?;
        let mut cmd = paddock_proc::command(program);
        // A check never installs anything (ER-45): rustup must not fetch a toolchain to answer `cargo about --version`.
        cmd.args(args).current_dir(&self.root).env("RUSTUP_AUTO_INSTALL", "0");
        let out = run_checked(cmd, paddock_proc::Limits::hang_guarded(), &format!("`{}`", argv.join(" ")))?;
        Ok(format!("{}{}", out.stdout().text()?, out.stderr().text()?))
    }
}

/// Makes ready, in the worktree at `root` and for real, the eager entries (when `eager`) and the entries `extra` names, with what they
/// require, in register order and once each. `Ok(None)`: the tree declares no register (another repository, a fixture), so there is
/// nothing to prepare. A stop (Ctrl+C) ends the set-up that runs: left behind it would go on waiting and then write into the worktree.
pub fn ready_in(root: &Path, extra: &[String], eager: bool, log: &dyn Fn(&str)) -> Result<Option<(Registry, Vec<run::Line>)>, String> {
    let Some(reg) = registry::load(root)? else {
        return Ok(None);
    };
    let mut ids = if eager { reg.eager() } else { Vec::new() };
    for id in extra {
        if !ids.contains(id) {
            ids.push(id.clone());
        }
    }
    let state = state_dir(root)?;
    let lines = crate::stop_signals::while_heard(|stop| {
        let host = Real {
            root: root.to_path_buf(),
            state: state.clone(),
            stop,
            log,
        };
        ready_locked(&reg, &ids, &host, &state, stop, log)
    })?;
    Ok(Some((reg, lines)))
}

/// What `worktree add` appends to its report: the eager prerequisites made in the new worktree at `root`. A failure is a warning with
/// the next step, never a failed `add` (the worktree exists and is locked; `./dev worktree ready` finishes it). Empty when the tree
/// declares no register.
pub fn ready_note(root: &Path) -> String {
    let log = |l: &str| eprintln!("{l}");
    match ready_in(root, &[], true, &log) {
        Ok(None) => String::new(),
        Ok(Some((reg, lines))) => format!("\n{}", run::render(&reg, &lines, "warning").join("\n")),
        Err(e) => format!(
            "\n::warning::worktree add: the prerequisites were not made: {e}. Next step: run `./dev worktree ready` in {}.",
            root.display()
        ),
    }
}

/// `./dev worktree ready`, in the worktree the caller is in.
pub fn command(repo: &crate::worktree::git::Repo, a: &ReadyArgs) -> Result<Report, CliError> {
    let cwd = std::env::current_dir().map_err(|e| CliError::failure(format!("Cannot read the current folder: {e}.")))?;
    let root = crate::worktree::build_dir::worktree_of(repo, &cwd)?;
    let log = |l: &str| eprintln!("{l}");
    let started = Instant::now();
    // No `--needs`: the eager entries, what `worktree add` makes. With it: exactly what it names (and what those require).
    let Some((reg, lines)) = ready_in(&root, &a.needs, a.needs.is_empty(), &log).map_err(|e| {
        CliError::failure(format!("::error::worktree ready: {e}")).with_hint("Fix what it names; the register is docs/prerequisites.toml.")
    })?
    else {
        return Ok(Report::new(
            json!({"outcome": "no register", "prerequisites": []}),
            format!(
                "worktree ready: {} declares no {}; nothing to prepare.",
                root.display(),
                registry::PATH
            ),
        ));
    };
    let text = run::render(&reg, &lines, "error");
    let data = json!({
        "seconds": started.elapsed().as_secs_f64(),
        "prerequisites": lines.iter().map(|l| json!({
            "id": l.id,
            "outcome": match &l.verdict {
                Verdict::Current => "current",
                Verdict::Prepared => "made",
                Verdict::Failed(_) => "failed",
                Verdict::NotMeasured(_) => "not measured",
            },
            "why": match &l.verdict { Verdict::Failed(w) | Verdict::NotMeasured(w) => w.as_str(), _ => "" },
            "seconds": l.took.as_secs_f64(),
        })).collect::<Vec<_>>(),
    });
    Ok(Report::new(data, text.join("\n")).with_exit(if crate::stop_signals::came() {
        paddock_cli::Exit::Interrupted
    } else {
        run::exit_of(&lines)
    }))
}

#[cfg(test)]
mod tests;

/// The paths provided by entries whose content key no longer matches the stamp of their last good setup in the worktree at `root` (or that
/// have keys and no stamp): files an earlier commit's inputs made. Never runs a setup; a key that cannot be read counts as stale (ER-33).
/// `land`'s slot switch removes these so `worktree ready` makes them again from the new commit instead of keeping them.
pub fn stale_provides(root: &Path, reg: &Registry) -> Vec<String> {
    // conformance: dropped-error — every one with keys then counts as stale and is made again
    let Ok(state) = state_dir(root) else {
        return reg
            .entries
            .iter()
            .filter(|e| !e.keys.is_empty())
            .flat_map(|e| e.provides.clone())
            .collect();
    };
    let host = Real {
        root: root.to_path_buf(),
        state,
        stop: &AtomicBool::new(false),
        log: &|_| {},
    };
    reg.entries
        .iter()
        .filter(|e| !e.keys.is_empty())
        .filter(|e| {
            host.key_of(&e.keys)
                // conformance: dropped-error — it then counts as stale and is made again
                .ok()
                .is_none_or(|k| host.stamp(&e.id).as_deref() != Some(k.as_str()))
        })
        .flat_map(|e| e.provides.clone())
        .collect()
}

/// Test seam: writes the stamp of every keyed entry as the last good setup would have, so a test can show a current and a stale one.
#[cfg(test)]
pub(crate) fn write_current_stamps(root: &Path, reg: &Registry, only: &[&str]) -> Result<(), String> {
    let host = Real {
        root: root.to_path_buf(),
        state: state_dir(root)?,
        stop: &AtomicBool::new(false),
        log: &|_| {},
    };
    for e in reg.entries.iter().filter(|e| !e.keys.is_empty() && only.contains(&e.id.as_str())) {
        host.write_stamp(&e.id, &host.key_of(&e.keys)?)?;
    }
    Ok(())
}
