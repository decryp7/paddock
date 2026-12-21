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
//! two preparers of one worktree never make a prerequisite twice; the second finds it current. It is waited for at most [`LOCK_WAIT`] and
//! never taken while holding a cache's per-key lock (ER-43): a setup takes those inside its own process. Stamps (the content key of
//! the last good setup) live beside it. Commands inherit the caller's environment (ER-47); a machine tool is checked and named, never
//! installed (ER-14); nothing is written outside the worktree or a cache that has its own entry (ER-51).

pub mod before_rows;
pub mod registry;
pub mod run;

use clap::Args;
use paddock_cli::{CliError, Report};
use paddock_env::held_lock::{Attempt, HeldLock, Mode};
use registry::Registry;
use run::{Host, Verdict};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The longest a second preparer waits for the worktree's lock: the `./dev` build wait (60 minutes), the longest wait this tool has. A hang
/// detector, not a speed limit (ER-12).
pub const LOCK_WAIT: Duration = Duration::from_secs(60 * 60);
/// How often a waiter looks at a held lock again.
const LOCK_POLL: Duration = Duration::from_millis(500);
/// The longest one setup runs: a cold `npm ci` and the ui build, with the same wait for the cache's lock (`deps_cache` waits at most
/// `NPM_CI_TIMEOUT + UI_BUILD_TIMEOUT`); a hang detector.
const SETUP_LIMIT: Duration = Duration::from_secs(60 * 60);
/// The longest a machine tool's version check runs (`cargo about --version` answers at once); a hang detector.
const PROBE_LIMIT: Duration = Duration::from_secs(60);
/// Most output of a command kept (the tail names a failure).
const OUTPUT_CAP: usize = 64 * 1024;
/// The folder below the worktree's git dir that holds the lock and the stamps.
const STATE: &str = "paddock-ready";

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

/// Takes the exclusive lock of `dir`, waiting at most `wait` and polling (never blocking forever, ER-32). The returned file holds the
/// lock until it is dropped (a [`HeldLock`]: unlocked before it closes, user decision 747).
pub fn lock(dir: &Path, wait: Duration) -> Result<HeldLock, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
    let path = dir.join("ready.lock");
    lock_file(
        &path,
        wait,
        || {},
        || {
            format!(
                "another `./dev worktree ready` holds {} and did not finish within {} s. Next: wait for it, or look for a stuck setup in this worktree",
                path.display(),
                wait.as_secs()
            )
        },
    )
}

/// Takes the exclusive kernel lock of the file at `path` (made when missing; its folder must exist), waiting at most `wait` and polling
/// (never blocking forever, ER-32): the one waiting lock of the tool. `busy` words the error when it was not free in time. The file is
/// only a place for the lock: opening it never claims anything by its existence (rule 105). `waiting` runs once, when the lock is first
/// found held (the caller says that a wait starts).
pub fn lock_file(path: &Path, wait: Duration, waiting: impl FnOnce(), busy: impl FnOnce() -> String) -> Result<HeldLock, String> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|e| format!("cannot open {}: {e}", path.display()))?;
    let deadline = Instant::now() + wait;
    let mut file = file;
    let mut waiting = Some(waiting);
    loop {
        match HeldLock::attempt(file, Mode::Exclusive) {
            Ok(Attempt::Held(held)) => return Ok(held),
            Ok(Attempt::Busy(back)) if Instant::now() < deadline => {
                if let Some(say) = waiting.take() {
                    say();
                }
                file = back;
                std::thread::sleep(LOCK_POLL.min(wait));
            }
            Ok(Attempt::Busy(_)) => return Err(busy()),
            Err(e) => return Err(format!("cannot lock {}: {e}", path.display())),
        }
    }
}

/// Makes what `ids` reach ready under the worktree's lock with `host`, the lock waited for at most `wait`.
pub fn ready_locked(
    reg: &Registry,
    ids: &[String],
    host: &dyn Host,
    state: &Path,
    wait: Duration,
    log: &dyn Fn(&str),
) -> Result<Vec<run::Line>, String> {
    let _held = lock(state, wait)?;
    run::ready(reg, ids, host, log)
}

/// The real [`Host`]: files of the worktree, stamps beside its lock, `./dev` through this very binary and machine tools through the path.
struct Real {
    root: PathBuf,
    state: PathBuf,
}

impl Real {
    fn stamp_file(&self, id: &str) -> PathBuf {
        self.state.join(format!("{id}.key"))
    }
}

/// The text a failed command leaves: the tail of its stderr, else of its stdout.
fn tail_of(out: &paddock_proc::Output) -> String {
    let text = if out.stderr.is_empty() { &out.stdout } else { &out.stderr };
    let text = String::from_utf8_lossy(text);
    let text = text.trim();
    let from = text.len().saturating_sub(600);
    let from = (from..text.len()).find(|i| text.is_char_boundary(*i)).unwrap_or(0);
    text[from..].to_string()
}

fn run_checked(cmd: std::process::Command, limit: Duration, what: &str) -> Result<paddock_proc::Output, String> {
    let limits = paddock_proc::Limits::new(limit).max_output(OUTPUT_CAP);
    let out = paddock_proc::run_bounded(cmd, limits).map_err(|e| format!("cannot start {what}: {e}"))?;
    match &out.outcome {
        paddock_proc::Outcome::Exited(s) if s.success() => Ok(out),
        paddock_proc::Outcome::Exited(s) => Err(format!("{what} ended with {s}: {}", tail_of(&out))),
        paddock_proc::Outcome::TimedOut => Err(format!("{what} took longer than {} s", limit.as_secs())),
        paddock_proc::Outcome::OutputCap => Err(format!("{what} wrote too much")),
    }
}

impl Host for Real {
    fn exists(&self, path: &str) -> bool {
        self.root.join(path).exists()
    }

    fn key_of(&self, keys: &[String]) -> Result<String, String> {
        let mut h = Sha256::new();
        for k in keys {
            let p = self.root.join(k);
            let part = if p.is_dir() {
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
        std::fs::read_to_string(self.stamp_file(id)).ok().map(|t| t.trim().to_string())
    }

    fn write_stamp(&self, id: &str, key: &str) -> Result<(), String> {
        std::fs::create_dir_all(&self.state).map_err(|e| format!("cannot make {}: {e}", self.state.display()))?;
        std::fs::write(self.stamp_file(id), format!("{key}\n")).map_err(|e| format!("cannot write the stamp of {id}: {e}"))
    }

    fn run_setup(&self, command: &str) -> Result<(), String> {
        let mut words = command.split_whitespace();
        let program = match words.next() {
            // This binary, not the worktree's `./dev` script: the script may first build paddock-dev for a tree that has none yet.
            Some("./dev") => crate::tool_cache::self_exe().map_err(|e| format!("cannot find this program: {e}"))?,
            Some("npm") => PathBuf::from("npm"),
            _ => return Err(format!("`{command}` is neither a `./dev` command nor an `npm run` script")),
        };
        let mut cmd = paddock_proc::command(&program);
        cmd.args(words).current_dir(&self.root);
        run_checked(cmd, SETUP_LIMIT, &format!("`{command}`")).map(|_| ())
    }

    fn probe(&self, argv: &[String]) -> Result<String, String> {
        let (program, args) = argv.split_first().ok_or("no command")?;
        let mut cmd = paddock_proc::command(program);
        // A check never installs anything (ER-45): rustup must not fetch a toolchain to answer `cargo about --version`.
        cmd.args(args).current_dir(&self.root).env("RUSTUP_AUTO_INSTALL", "0");
        let out = run_checked(cmd, PROBE_LIMIT, &format!("`{}`", argv.join(" ")))?;
        Ok(format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

/// Makes ready, in the worktree at `root` and for real, the eager entries (when `eager`) and the entries `extra` names, with what they
/// require, in register order and once each. `Ok(None)`: the tree declares no register (another repository, a fixture), so there is
/// nothing to prepare.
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
    let host = Real {
        root: root.to_path_buf(),
        state: state.clone(),
    };
    let lines = ready_locked(&reg, &ids, &host, &state, LOCK_WAIT, log)?;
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
    Ok(Report::new(data, text.join("\n")).with_exit(run::exit_of(&lines)))
}

#[cfg(test)]
mod tests;

/// The paths provided by entries whose content key no longer matches the stamp of their last good setup in the worktree at `root` (or that
/// have keys and no stamp): files an earlier commit's inputs made. Never runs a setup; a key that cannot be read counts as stale (ER-33).
/// `land`'s slot switch removes these so `worktree ready` makes them again from the new commit instead of keeping them.
pub fn stale_provides(root: &Path, reg: &Registry) -> Vec<String> {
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
    };
    reg.entries
        .iter()
        .filter(|e| !e.keys.is_empty())
        .filter(|e| {
            host.key_of(&e.keys)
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
    };
    for e in reg.entries.iter().filter(|e| !e.keys.is_empty() && only.contains(&e.id.as_str())) {
        host.write_stamp(&e.id, &host.key_of(&e.keys)?)?;
    }
    Ok(())
}
