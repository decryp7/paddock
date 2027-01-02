//! `dev ci kept-clone`: the kept clone of a host job (the action `.gitea/actions/kept-clone`;
//! ADR 0025, "Kept clones"; docs/plans/ci-in-rust.md, WP-5).
//!
//! A host runner checks out into a per-job folder that is deleted afterwards, so every job paid for a full fetch and a write of the whole
//! tree. Instead each job slot keeps ONE git clone in its own kept folder (`ci isolation path src <name>`), brought to the job's exact
//! commit by a fetch of that commit and a checkout, so only what changed since the slot's last job crosses the network or the disk, and a
//! profile (`conformance/ci/checkout-profiles.txt`) leaves out the paths the job never reads.
//!
//! The caller first runs `actions/checkout` sparse and partial (the bootstrap folders). This step then:
//!
//! 1. resolves the slot's kept folder (per slot, so concurrent jobs never share a clone);
//! 2. makes the clone (no checkout, `blob:none`, depth 1) when it is missing, broken, of another repository, marked by nobody, carries a
//!    git config key this step did not write, or is larger than `PADDOCK_KEPT_CLONE_MAX_MIB` (default 3072); a tag run (`--fresh`) always
//!    makes it again;
//! 3. cleans a reused clone, fetches the exact commit (depth 1, no blobs) and then the commits of it and of `main` (no trees: `origin/main`
//!    and a merge base, as on the other OS), writes the profile's sparse patterns, checks the commit out and re-applies them;
//! 4. verifies: HEAD is the commit, the tree has no change or stray file, no excluded path exists;
//! 5. exports `PADDOCK_WORKSPACE` and, off Windows, leaves a link at the work folder.
//!
//! A phase ends when nothing of it moves for `PADDOCK_KEPT_CLONE_TIMEOUT` seconds (default 900; one phase's own limit
//! `PADDOCK_KEPT_CLONE_TIMEOUT_<ID>`), and logs its duration (ER-27). A clone that cannot be made
//! never fails the job, and neither does a phase that hangs: a phase that fails is retried once on a new clone (stale `.git` locks removed
//! first), and then the work folder is expanded to the profile instead (one `::warning::`; only the compile cache of the workspace crates
//! is lost). The clone's `.git` survives between jobs and is shared by every job of the slot, so nothing in it is trusted: every git
//! command runs with `core.hooksPath` on an empty folder this step owns, `.git/hooks` is emptied, `info/attributes`, `info/exclude` and
//! `refs/replace` are removed, and a local config key outside an allow-list makes the clone be made again.
//! The checkout's credentials (its http extra header) reach git through the environment, never a command line, never kept.

use super::phase::{ClockMark, Held, Phase, bounded_marked};
use super::{Step, folder_name, isolation_full};
use crate::ci_isolation::{git_copies::is_link, home};
use crate::ci_tool::{NETWORK_ENV, Ran, ToolCall};
use crate::fan_out::held;
use crate::git_ask;
use crate::safe_remove;
use clap::Args as ClapArgs;
use paddock_ci_config::settings::{
    PADDOCK_KEPT_CLONE_CLOCK_MARK, PADDOCK_KEPT_CLONE_MAX_MIB, PADDOCK_KEPT_CLONE_TIMEOUT, PADDOCK_KEPT_CLONE_TIMEOUT_CHECKOUT,
    PADDOCK_KEPT_CLONE_TIMEOUT_CLEAN, PADDOCK_KEPT_CLONE_TIMEOUT_CREATE, PADDOCK_KEPT_CLONE_TIMEOUT_FETCH, PADDOCK_KEPT_CLONE_TIMEOUT_LINK,
    PADDOCK_KEPT_CLONE_TIMEOUT_RESOLVE, PADDOCK_KEPT_CLONE_TIMEOUT_VERIFY,
};
use paddock_cli::note;
use paddock_env::{There, there};
use std::collections::HashMap;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// `dev ci kept-clone`.
#[derive(ClapArgs, Debug)]
pub struct KeptCloneArgs {
    /// Folder name under the CI home's `src/` (the job's slot is appended): one per repository and job.
    #[arg(long)]
    pub name: String,
    /// The checkout profile of `conformance/ci/checkout-profiles.txt` (`full` leaves nothing out).
    #[arg(long)]
    pub profile: String,
    /// Never reuse the slot's clone, make it again (a tag run).
    #[arg(long)]
    pub fresh: bool,
    /// The profile file (default: `KEPT_CLONE_PROFILES`, else `conformance/ci/checkout-profiles.txt` of the action's checkout).
    #[arg(long)]
    pub profiles: Option<PathBuf>,
}

/// The short name the CLI uses.
pub type Args = KeptCloneArgs;

const NAME: &str = "kept-clone";

/// Local config keys a clone of this step may carry: what git itself writes for a partial, shallow clone, the remote, and the sparse
/// settings this step sets. A key such as `core.autocrlf`, `core.fsmonitor`, `core.sshCommand`, `credential.helper` or an include changes
/// what a git command does, so the clone that carries one is not reused.
const ALLOWED_KEYS: &str = r"^(core\.(repositoryformatversion|filemode|bare|logallrefupdates|ignorecase|precomposeunicode|symlinks|sparsecheckout|sparsecheckoutcone)|extensions\.(partialclone|objectformat)|remote\.origin\.(url|fetch|tagopt|promisor|partialclonefilter)|branch\.[^.=]+\.(remote|merge))$";

/// Tests only: a file the test's hanging git writes; each phase's limit counts from it (ADR 0103, "Hang-point signal").
const CLOCK_MARK: &str = PADDOCK_KEPT_CLONE_CLOCK_MARK.name;

thread_local! {
    /// Set on a phase's own thread: how long nothing may move of its git commands. One outside a phase (reading the work folder, the health
    /// probe, the fallback's expansion) has the guard of every program: a short limit of the phases must not end it.
    static IN_PHASE: std::cell::Cell<Option<Duration>> = const { std::cell::Cell::new(None) };
}

/// The phases, each with its own limit `PADDOCK_KEPT_CLONE_TIMEOUT_<ID>` over the general `PADDOCK_KEPT_CLONE_TIMEOUT` (the shell's
/// `phase <ID>`): a job (or a test) can bound one phase tightly without the others meeting that bound.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PhaseId {
    Resolve,
    Create,
    Clean,
    Fetch,
    Checkout,
    Verify,
    Link,
}

impl PhaseId {
    /// The variable of the phase's own limit.
    fn var(self) -> &'static str {
        match self {
            PhaseId::Resolve => PADDOCK_KEPT_CLONE_TIMEOUT_RESOLVE.name,
            PhaseId::Create => PADDOCK_KEPT_CLONE_TIMEOUT_CREATE.name,
            PhaseId::Clean => PADDOCK_KEPT_CLONE_TIMEOUT_CLEAN.name,
            PhaseId::Fetch => PADDOCK_KEPT_CLONE_TIMEOUT_FETCH.name,
            PhaseId::Checkout => PADDOCK_KEPT_CLONE_TIMEOUT_CHECKOUT.name,
            PhaseId::Verify => PADDOCK_KEPT_CLONE_TIMEOUT_VERIFY.name,
            PhaseId::Link => PADDOCK_KEPT_CLONE_TIMEOUT_LINK.name,
        }
    }
}

/// The phase's limit: its own variable when it is a whole number above 0 (digits, no leading zero, as the shell tests it), else
/// `general`.
fn phase_limit(env: &HashMap<String, String>, id: PhaseId, general: Duration) -> Duration {
    env.get(id.var())
        .filter(|v| !v.is_empty() && !v.starts_with('0') && v.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|v| v.parse::<u64>().ok())
        .map_or(general, Duration::from_secs)
}

/// What one phase writes (what the shell's `$scratch/err` and the `run:` lines were). Each phase writes to its own, set on the phase's own thread ([`PHASE_OUT`]): a phase abandoned at its bound can still finish
/// a git command later, and that command then writes only here, where nobody reads any more. With one shared state it set the next
/// phase's flag, and that phase (`create the clone`) reported a hang it never had (1 of 80 parity runs under load, 2026-11-15).
#[derive(Default)]
struct PhaseOut {
    /// The error output.
    err: Mutex<String>,
    /// `run:` and `ran:` lines of the noisy git commands, flushed to the job log after the phase.
    log: Mutex<Vec<u8>>,
    /// The phase was abandoned at its bound: its thread may still run, but it starts no git command, removes nothing and writes no
    /// file any more ([`Kc::live`]), because the next phase may already be removing or making the same folder. The shell's `bounded`
    /// ends the whole function's process tree instead.
    abandoned: AtomicBool,
}

thread_local! {
    /// Set on a phase's own thread: where its git commands and notes write.
    static PHASE_OUT: std::cell::RefCell<Option<Arc<PhaseOut>>> = const { std::cell::RefCell::new(None) };
    /// Set on a phase's own thread: the programs its git commands start, which the phase ends if it is abandoned.
    static PHASE_HELD: std::cell::RefCell<Option<Arc<Held>>> = const { std::cell::RefCell::new(None) };
}

/// What the phases share: the job's environment, the credentials for git, the folders, and the step's own output: what was written
/// outside any phase, and what the last phase wrote once it ended or was abandoned (`last_lines` reads it).
struct Kc {
    env: HashMap<String, String>,
    windows: bool,
    limit: Duration,
    /// The checkout's `http.*.extraheader` value, for git's environment only.
    header: Option<String>,
    /// An empty folder this step owns: `core.hooksPath` of every git command.
    hooks: PathBuf,
    home: Option<PathBuf>,
    /// The step's output outside the phases, and the last phase's error output (cleared at the start of each phase).
    own: Arc<PhaseOut>,
}

impl Kc {
    /// Where this thread writes: its phase's output on a phase's thread, else the step's own.
    fn out(&self) -> Arc<PhaseOut> {
        PHASE_OUT.with(|p| p.borrow().clone()).unwrap_or_else(|| self.own.clone())
    }

    /// Takes a phase's output as the step's: its error output replaces the last phase's, its log lines are appended. A command the
    /// phase still runs writes into `phase` only, after this.
    fn adopt(&self, phase: &PhaseOut) {
        let err = held(&phase.err).clone();
        *held(&self.own.err) = err;
        let log = std::mem::take(&mut *held(&phase.log));
        held(&self.own.log).extend_from_slice(&log);
    }

    /// The error output so far (outside a phase, or the last phase's).
    fn err_text(&self) -> String {
        held(&self.own.err).clone()
    }

    /// `Err` once this thread's phase was abandoned: every git command, removal and file write of a phase asks first.
    fn live(&self) -> Result<(), String> {
        if self.out().abandoned.load(Ordering::SeqCst) {
            Err("the phase was abandoned".into())
        } else {
            Ok(())
        }
    }

    fn note(&self, text: impl AsRef<str>) {
        // A command that wrote nothing (a git ended at its limit) adds nothing, as the shell's `$scratch/err` (no blank line).
        if text.as_ref().is_empty() {
            return;
        }
        let out = self.out();
        let mut e = held(&out.err);
        e.push_str(text.as_ref());
        if !text.as_ref().ends_with('\n') {
            e.push('\n');
        }
    }

    /// The last four whole, non-blank lines of the phase's error output on one line (never cut in the middle of a path).
    fn last_lines(&self) -> String {
        let text = self.err_text();
        let lines: Vec<&str> = text.split('\n').filter(|l| !l.trim().is_empty()).collect();
        let from = lines.len().saturating_sub(4);
        lines[from..].join("\n").replace(['\r', '\n'], " ")
    }

    /// One git command with this step's guard: no hooks, no replace objects, no prompts, the credentials through the environment.
    /// `noisy`: the command is logged and a failure names it in the phase's error output (the shell's `g`; `gq` is the quiet probe).
    /// `Ok` is standard output without the trailing newlines; `Err` is how it ended.
    fn git(&self, noisy: bool, args: &[&str]) -> Result<String, String> {
        let r = self.started(noisy, args)?;
        if r.success {
            if let Some(words) = crate::git::left_out(args, &r.stderr) {
                return Err(format!("git {} may have left something out: {words}", subcommand(args)));
            }
            return r.stdout.map(|text| text.trim_end_matches(['\n', '\r']).to_string());
        }
        if noisy {
            self.note(format!("{NAME}: git {} failed ({})", subcommand(args), r.how));
        }
        Err(r.how)
    }

    /// One question of [`git_ask`] to the clone at `dir`, asked with this step's guard.
    fn asked<T>(&self, dir: &str, question: impl FnOnce(&mut git_ask::Run<'_>) -> Result<T, String>) -> Result<T, String> {
        question(&mut |args: &[&str]| {
            let r = self.started(false, &[&["-C", dir], args].concat())?;
            if r.code.is_none() {
                return Err(r.how);
            }
            Ok(git_ask::Said {
                code: r.code,
                out: r.stdout?,
                err: r.stderr,
            })
        })
    }

    /// Runs one git command with the guard of [`KeptClone::git`].
    fn started(&self, noisy: bool, args: &[&str]) -> Result<Ran, String> {
        self.live()?;
        let programs = PHASE_HELD.with(|h| h.borrow().clone()).unwrap_or_default();
        let mut call = ToolCall::new("git")
            .args(["-c".to_string(), format!("core.hooksPath={}", self.hooks.display())])
            .args(args.iter().map(|a| a.to_string()))
            .pass(NETWORK_ENV.iter().copied())
            .pass(["GIT_CONFIG_NOSYSTEM", "GIT_CONFIG_GLOBAL", "GIT_SSL_CAINFO", "GIT_SSL_CAPATH"])
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .held_by(programs.clone());
        if let Some(limit) = IN_PHASE.with(std::cell::Cell::get) {
            call = call.stall(limit);
        }
        if let Some(h) = &self.header {
            call = call
                .env("GIT_CONFIG_COUNT", "1")
                .env("GIT_CONFIG_KEY_0", "http.extraheader")
                .env("GIT_CONFIG_VALUE_0", h.clone())
                .secret(h.clone());
        }
        // The `run:` lines go to a buffer of this command, then to the thread's log: a command never holds the log while it runs (a hung
        // one would block whoever reads the log next).
        let ran = if noisy {
            let mut buf = Vec::new();
            let ran = call.run(&self.env, &mut buf);
            held(&self.out().log).extend_from_slice(&buf);
            ran
        } else {
            call.run(&self.env, &mut io::sink())
        };
        match ran {
            Ok(r) => {
                self.note(&r.stderr);
                Ok(r)
            }
            Err(e) => {
                // The phase itself says that it was given up; that is no output of git's.
                if !programs.given_up() {
                    self.note(&e);
                }
                Err(e)
            }
        }
    }

    /// `rm -rf target`, guarded: only strictly under `root`, a link as a link ([`safe_remove`]).
    fn remove(&self, root: &Path, target: &Path) -> Result<(), String> {
        self.live()?;
        safe_remove::remove_under(root, target, self.home.as_deref())
            .map(|_| ())
            .map_err(|e| e.to_string())
    }
}

/// The git subcommand: the first word that is not `-C <dir>` or `-c <key=value>` (for the failure line).
fn subcommand(args: &[&str]) -> String {
    let mut skip = false;
    for a in args {
        if skip {
            skip = false;
            continue;
        }
        match *a {
            "-C" | "-c" => skip = true,
            x if x.starts_with('-') => {}
            x => return x.to_string(),
        }
    }
    String::new()
}

/// What the profile file leaves out for `profile`: the paths of its `exclude <profile> <path> ...` lines, a trailing `/` dropped.
pub fn excludes_of(text: &str, profile: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            let (kind, prof, path) = (w.next()?, w.next()?, w.next()?);
            (kind == "exclude" && prof == profile).then(|| path.trim_end_matches('/').to_string())
        })
        .collect()
}

/// One path segment pattern against a name: `*` is any run of characters, every other character stands for itself; a name that starts with
/// a dot is matched only by a pattern that starts with one (a shell glob without `dotglob`).
fn segment_matches(pattern: &str, name: &str) -> bool {
    if name.starts_with('.') && !pattern.starts_with('.') {
        return false;
    }
    let (p, n): (Vec<char>, Vec<char>) = (pattern.chars().collect(), name.chars().collect());
    let (mut pi, mut ni, mut star, mut mark) = (0, 0, None, 0);
    while ni < n.len() {
        if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ni;
            pi += 1;
        } else if pi < p.len() && p[pi] == n[ni] {
            pi += 1;
            ni += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// The paths under `base` that `pattern` (folder names, `*` inside a name) names and that exist (`compgen -G`).
///
/// # Errors
///
/// When a place on the way cannot be read: a path that is not found then may be there.
pub fn glob_expand(base: &Path, pattern: &str) -> Result<Vec<PathBuf>, String> {
    let (paths, unread) = glob_look(base, pattern);
    if unread.is_empty() { Ok(paths) } else { Err(unread.join("; ")) }
}

/// As [`glob_expand`], for who can use a part of it: what was found, and each place on the way that cannot be read.
pub fn glob_look(base: &Path, pattern: &str) -> (Vec<PathBuf>, Vec<String>) {
    let mut unread = Vec::new();
    let mut told = |path: &Path, why: std::io::Error| unread.push(format!("{} cannot be read: {why}", path.display()));
    let mut paths = vec![base.to_path_buf()];
    for seg in pattern.split('/').filter(|s| !s.is_empty()) {
        let mut next = Vec::new();
        for dir in paths {
            let (path, look) = if seg.contains('*') {
                let look = std::fs::read_dir(&dir).map(|list| {
                    let mut names = Vec::new();
                    for e in list {
                        match e {
                            Ok(e) => names.push(e.file_name()),
                            Err(why) => told(&dir, why),
                        }
                    }
                    names.retain(|n| segment_matches(seg, &n.to_string_lossy()));
                    names.sort();
                    names.into_iter().map(|n| dir.join(n)).collect()
                });
                (dir, look)
            } else {
                let path = dir.join(seg);
                let look = std::fs::symlink_metadata(&path).map(|_| vec![path.clone()]);
                (path, look)
            };
            match there(look) {
                There::Yes(found) => next.extend(found),
                There::No => {}
                // Nothing stands below a file.
                There::NotKnown(why) if why.kind() == std::io::ErrorKind::NotADirectory => {}
                There::NotKnown(why) => told(&path, why),
            }
        }
        paths = next;
    }
    (paths, unread)
}

/// The keys of `git config --local --list` output that this step did not write: the first one, lower-cased (empty when there is none).
fn foreign_key_of(list: &str) -> String {
    // A pattern that cannot be built (it can not, a test builds it) would count every key as foreign: the clone is made again.
    let Ok(allowed) = regex::Regex::new(ALLOWED_KEYS) else {
        return "(the allow-list)".to_string();
    };
    list.lines()
        .map(|l| l.split('=').next().unwrap_or("").to_lowercase())
        .find(|k| !allowed.is_match(k))
        .unwrap_or_default()
}

/// The size of a clone in KiB from `git count-objects -v` (the sum of `size:` and `size-pack:`).
fn clone_kib_of(counts: &str) -> u64 {
    counts
        .lines()
        .filter(|l| l.starts_with("size: ") || l.starts_with("size-pack: "))
        .filter_map(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok())
        .sum()
}

/// The `.angular/cache` links of a clone (a symlink, a junction on Windows) up to six levels deep, outside `node_modules` and `.git`.
/// They point to a kept folder outside the clone and are removed by themselves first: a clean must never reach the target through them.
/// `Err` when a folder on the way cannot be read: a link may be in it.
fn angular_cache_links(stable: &Path) -> Result<Vec<PathBuf>, String> {
    fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) -> Result<(), String> {
        let told = |p: &Path, e: std::io::Error| format!("{} cannot be read: {e}", p.display());
        let entries = match there(std::fs::read_dir(dir).and_then(Iterator::collect::<std::io::Result<Vec<_>>>)) {
            There::Yes(entries) => entries,
            There::No => return Ok(()),
            There::NotKnown(e) => return Err(told(dir, e)),
        };
        for e in entries {
            let p = e.path();
            let meta = match there(std::fs::symlink_metadata(&p)) {
                There::Yes(meta) => meta,
                There::No => continue,
                There::NotKnown(e) => return Err(told(&p, e)),
            };
            let name = e.file_name();
            if name == "cache" && dir.file_name().is_some_and(|d| d == ".angular") && is_link(&meta) {
                out.push(p.clone());
            }
            if depth < 6 && meta.is_dir() && !is_link(&meta) && name != "node_modules" && name != ".git" {
                walk(&p, depth + 1, out)?;
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(stable, 1, &mut out)?;
    Ok(out)
}

/// The command over the real machine.
pub fn run(env: &HashMap<String, String>, windows: bool, args: &Args, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let mut step = Step {
        env,
        out,
        windows,
        name: NAME,
    };
    let Some(os) = step.var("RUNNER_OS").map(str::to_string) else {
        return step.fail("RUNNER_OS is not set.", "run this step in a runner job.");
    };
    // Linux jobs run in a container with a fixed workspace.
    if os == "Linux" {
        return 0;
    }
    let started = Instant::now();
    let limit = Duration::from_secs(
        env.get(PADDOCK_KEPT_CLONE_TIMEOUT.name)
            .and_then(|v| v.parse::<u64>().ok())
            .filter(|n| *n > 0)
            .unwrap_or(900),
    );
    let max_mib: u64 = env
        .get(PADDOCK_KEPT_CLONE_MAX_MIB.name)
        .and_then(|v| v.parse().ok())
        .unwrap_or(3072);
    let profile = args.profile.clone();
    let profiles: PathBuf = args
        .profiles
        .clone()
        .or_else(|| step.var("KEPT_CLONE_PROFILES").map(PathBuf::from))
        .or_else(|| {
            step.var("GITHUB_ACTION_PATH")
                .map(|p| Path::new(p).join("../../../conformance/ci/checkout-profiles.txt"))
        })
        .unwrap_or_else(|| {
            PathBuf::from(step.var("GITHUB_WORKSPACE").unwrap_or("."))
                .join("conformance")
                .join("ci")
                .join("checkout-profiles.txt")
        });
    let hint = "list and end processes using the CI home's src folder on the runner (a git or an editor left from an earlier job), then re-run the job.";

    // --- the profile ---
    let declared = match there(std::fs::read_to_string(&profiles)) {
        There::Yes(text) => text,
        There::No => String::new(),
        // 'full' leaves nothing out, whatever the file says.
        There::NotKnown(_) if profile == "full" => String::new(),
        There::NotKnown(why) => {
            return step.fail(
                format!(
                    "what profile '{profile}' leaves out is not known: {} cannot be read: {why}.",
                    profiles.display()
                ),
                "give the runner's user the right to read it.",
            );
        }
    };
    let excludes = excludes_of(&declared, &profile);
    if profile != "full" && excludes.is_empty() {
        return step.fail(
            format!(
                "profile '{profile}' is not declared in {} (an `exclude {profile} <path>` line).",
                profiles.display()
            ),
            "declare it there, or use 'full'.",
        );
    }

    // --- what the plain checkout left ---
    let Some(work) = step.var("GITHUB_WORKSPACE").map(str::to_string) else {
        return step.fail(
            "GITHUB_WORKSPACE is not set.",
            "run this step in a runner job, after actions/checkout.",
        );
    };
    let ws = match paddock_env::winpath::real(Path::new(&work)) {
        Ok(p) => p,
        Err(e) => {
            return step.fail(
                format!("cannot read the work folder {work}: {e}."),
                "check the runner's work folder.",
            );
        }
    };
    let ws_text = ws.display().to_string();
    // The empty hooks folder goes in the job's temp folder; without one in the environment, beside the work folder (the runner's own
    // per-job folder, which is writable).
    let Some(temp_root) = super::temp_folder(env).or_else(|| ws.parent().map(Path::to_path_buf)) else {
        return step.fail(
            "no folder for the empty hooks folder (no temp variable is set and the work folder has no parent).",
            "run this step in a runner job.",
        );
    };
    let hooks = match paddock_env::new_folder(&temp_root, "paddock-kept-clone-") {
        Ok(hooks) => hooks,
        Err(e) => {
            return step.fail(
                format!("cannot make the empty hooks folder in {}: {e}.", temp_root.display()),
                "make the runner's temp folder writable.",
            );
        }
    };
    let kc = Arc::new(Kc {
        env: env.clone(),
        windows,
        limit,
        header: None,
        hooks: hooks.clone(),
        home: env.get("HOME").or_else(|| env.get("USERPROFILE")).map(PathBuf::from),
        own: Default::default(),
    });
    let code = run_inner(
        &mut step, kc, args, &profile, &excludes, &ws, &ws_text, started, limit, max_mib, hint, err,
    );
    if let Err(why) = std::fs::remove_dir(&hooks) {
        step.warn(format!("the empty hooks folder {} stays: {why}", hooks.display()));
    }
    code
}

/// What the last phase's commands wrote as errors.
fn show(err: &mut dyn Write, kc: &Kc) {
    let text = kc.err_text();
    if !text.is_empty() {
        note(err, text.trim_end_matches('\n'));
    }
}

#[allow(clippy::too_many_arguments)]
fn run_inner(
    step: &mut Step<'_>,
    kc: Arc<Kc>,
    args: &Args,
    profile: &str,
    excludes: &[String],
    ws: &Path,
    ws_text: &str,
    started: Instant,
    limit: Duration,
    max_mib: u64,
    hint: &str,
    err: &mut dyn Write,
) -> i32 {
    let git_ws = |kc: &Kc, rest: &[&str]| -> Result<String, String> {
        let mut a = vec!["-C", ws_text];
        a.extend_from_slice(rest);
        kc.git(true, &a)
    };
    let (sha, url) = match (git_ws(&kc, &["rev-parse", "HEAD"]), git_ws(&kc, &["remote", "get-url", "origin"])) {
        (Ok(s), Ok(u)) => (s, u),
        (a, b) => {
            let why = a.err().or(b.err()).unwrap_or_default();
            show(err, &kc);
            return step.fail(
                format!("cannot read the commit and the origin of the work folder {ws_text} ({why})."),
                "run this step after actions/checkout, in the job's checkout.",
            );
        }
    };
    // The checkout's credential header, passed through the environment (git >= 2.31), never on a command line. A checkout without one is
    // fine.
    let headers = kc.asked(ws_text, |run| git_ask::settings_like(run, &["--local"], r"^http\..*\.extraheader$"));
    let headers = match headers {
        Ok(found) => found,
        Err(why) => {
            show(err, &kc);
            return step.fail(
                format!("cannot read the login of the work folder {ws_text} ({why})."),
                "run `git config --list` in that folder: it names what git cannot read.",
            );
        }
    };
    let header = headers
        .lines()
        .next()
        .and_then(|l| l.split_once(' ').map(|(_, v)| v.to_string()))
        .filter(|v| !v.is_empty());
    // The shared context is made again with the header (it is immutable behind the Arc).
    let kc = Arc::new(Kc {
        env: kc.env.clone(),
        windows: kc.windows,
        limit: kc.limit,
        header,
        hooks: kc.hooks.clone(),
        home: kc.home.clone(),
        own: Default::default(),
    });
    let mut flow = Flow {
        kc,
        ws: ws.to_path_buf(),
        ws_text: ws_text.to_string(),
        stable: PathBuf::new(),
        sha,
        url,
        excludes: excludes.to_vec(),
        limit,
        hint: hint.to_string(),
    };

    // fallback <why>: build from the work folder, expanded to the profile; never fails the job for lack of a clone.
    macro_rules! fallback {
        ($why:expr) => {{
            step.warn(format!(
                "{}; building from the work folder (the compile cache misses the workspace crates).",
                $why
            ));
            if let Err(why) = flow.apply_profile(&flow.ws) {
                step.warn(format!(
                    "the paths that profile '{profile}' leaves out may stay in the work folder: {why}"
                ));
            }
            match flow.kc.git(true, &["-C", &flow.ws_text, "read-tree", "-mu", "HEAD"]) {
                Ok(t) => {
                    if !t.is_empty() {
                        step.say(t);
                    }
                }
                Err(why) => {
                    flow.flush(step);
                    step.say(flow.kc.err_text().trim_end().to_string());
                    step.warn(format!(
                        "could not expand the work folder to the profile ({why}); steps that read paths outside the bootstrap will fail."
                    ));
                }
            }
            flow.flush(step);
            return 0;
        }};
    }

    // --- the slot's kept folder ---
    let folder = folder_name(&args.name);
    let resolved = {
        let (env2, win) = (flow.kc.env.clone(), flow.kc.windows);
        flow.phase(step, PhaseId::Resolve, "resolve the job slot's kept folder", move |_| {
            let (code, o, e) = isolation_full(&env2, win, &["path", "src", &folder]);
            if code == 0 { Ok((o, e)) } else { Err(e) }
        })
    };
    let stable_text = match resolved {
        Ok((path, notes)) => {
            if !notes.is_empty() {
                note(err, &notes);
            }
            path
        }
        Err(Failed(why)) => {
            note(err, &why);
            fallback!("no kept folder of this job's slot (see the message above)");
        }
        Err(Hung) => {
            fallback!("no kept folder of this job's slot (see the message above)");
        }
    };
    let stable = PathBuf::from(&stable_text);
    flow.stable = stable.clone();

    // --- the clone ---
    let mut mode_created = args.fresh;
    let healthy = !mode_created
        && match flow.healthy() {
            Ok(healthy) => healthy,
            // It stays as it is: starting again would delete it.
            Err(why) => fallback!(why),
        };
    if healthy {
        let kib = match flow.kc.git(false, &["-C", &stable_text, "count-objects", "-v"]) {
            Ok(counts) => clone_kib_of(&counts),
            Err(why) => {
                step.warn(format!(
                    "how large the clone at {stable_text} is, is not known ({why}); it is used even if it is over its limit of {max_mib} MiB."
                ));
                0
            }
        };
        let foreign = match flow.foreign_key() {
            Ok(bad) if bad.is_empty() => None,
            Ok(bad) => Some(format!(
                "the clone at {stable_text} carries the local git config key '{bad}', which this script did not write"
            )),
            Err(why) => Some(why),
        };
        if let Some(why) = foreign {
            step.warn(format!("{why}; starting again."));
            mode_created = true;
        } else if kib > max_mib * 1024 {
            step.say(format!(
                "{NAME}: the clone at {stable_text} is {} MiB, larger than {max_mib} MiB; starting again.",
                kib / 1024
            ));
            mode_created = true;
        }
    } else {
        mode_created = true;
    }
    if mode_created && flow.create(step, err).is_err() {
        fallback!(format!("could not create the clone at {stable_text} ({})", flow.kc.last_lines()));
    }

    // bring_up: clean (a reused clone), fetch, check out, verify; each phase bounded.
    if !flow.bring_up(step, mode_created) {
        step.warn(format!(
            "the clone at {stable_text} could not be brought to {} ({}); removing its locks and making it again.",
            flow.sha,
            flow.kc.last_lines()
        ));
        for why in flow.remove_locks() {
            step.warn(why);
        }
        mode_created = true;
        if flow.create(step, err).is_err() {
            fallback!(format!(
                "could not make the clone again at {stable_text} ({})",
                flow.kc.last_lines()
            ));
        }
        if !flow.bring_up(step, mode_created) {
            fallback!(format!(
                "the clone at {stable_text} could not be brought to {} ({})",
                flow.sha,
                flow.kc.last_lines()
            ));
        }
    }
    let files = match flow.kc.git(true, &["-C", &stable_text, "ls-files", "-v"]) {
        Ok(list) => list.lines().filter(|l| !l.starts_with('S')).count().to_string(),
        Err(why) => format!("not known how many ({why})"),
    };
    flow.flush(step);

    // --- hand over ---
    // RUNNER_OS decides, as in the shell (the runner's OS, not the host's semantics).
    let runner_windows = step.var("RUNNER_OS") == Some("Windows");
    let shown = if runner_windows {
        home::native(&stable_text)
    } else {
        stable_text.clone()
    };
    if let Err(e) = step.append_to("GITHUB_ENV", &format!("PADDOCK_WORKSPACE={shown}")) {
        return step.fail(
            format!("could not export PADDOCK_WORKSPACE: {e}."),
            "run this step in a runner job.",
        );
    }
    // Where the work folder can be replaced (not under act on Windows, which holds it open) a link keeps every path that names it valid.
    if !runner_windows {
        let (ws2, stable2) = (flow.ws.clone(), stable.clone());
        let label = format!("link {ws_text} to {stable_text}");
        if flow
            .phase(step, PhaseId::Link, &label, move |kc| link_work_folder(kc, &ws2, &stable2))
            .is_err()
        {
            step.warn(format!(
                "could not link {ws_text} to {stable_text} ({}); steps build from PADDOCK_WORKSPACE.",
                flow.kc.last_lines()
            ));
        }
    }
    step.say(format!(
        "{NAME}: ready: {} ({}, profile {profile}, {files} files) in {} s",
        flow.sha,
        if mode_created { "created" } else { "reused" },
        started.elapsed().as_secs()
    ));
    0
}

/// Rename, then link, then delete the old folder: a folder held open (or a failed link) leaves the work folder where it was.
fn link_work_folder(kc: &Kc, ws: &Path, stable: &Path) -> Result<(), String> {
    let parent = ws.parent().ok_or("the work folder has no parent")?;
    let old = PathBuf::from(format!("{}.old-{}", ws.display(), std::process::id()));
    kc.live()?;
    std::fs::rename(ws, &old).map_err(|e| {
        kc.note(format!("cannot move {} aside: {e}", ws.display()));
        e.to_string()
    })?;
    let linked = super::links::OsLinks {
        env: &kc.env,
        windows: kc.windows,
    };
    if let Err(e) = kc.live().and_then(|()| super::links::Links::link_dir(&linked, stable, ws)) {
        kc.note(format!("cannot link {} to {}: {e}", ws.display(), stable.display()));
        if let Err(why) = std::fs::rename(&old, ws) {
            kc.note(format!("the work folder is now {}, it cannot be moved back: {why}", old.display()));
        }
        return Err(e);
    }
    if let Err(e) = kc.remove(parent, &old) {
        kc.note(format!("{NAME}: could not delete the replaced work folder {}: {e}", old.display()));
    }
    Ok(())
}

/// Why a soft phase gave no value.
enum Soft {
    /// It failed with this message.
    Failed(String),
    /// It did not get on and was ended (the warning is already printed).
    Hung,
}
use Soft::{Failed, Hung};

/// The kept clone's state through the phases.
struct Flow {
    kc: Arc<Kc>,
    ws: PathBuf,
    ws_text: String,
    /// The kept folder (set once resolved).
    stable: PathBuf,
    sha: String,
    url: String,
    excludes: Vec<String>,
    limit: Duration,
    hint: String,
}

impl Flow {
    fn stable_text(&self) -> String {
        self.stable.display().to_string()
    }

    /// Moves the `run:` lines of the noisy git commands to the job log.
    fn flush(&self, step: &mut Step<'_>) {
        let log = std::mem::take(&mut *held(&self.kc.own.log));
        for line in String::from_utf8_lossy(&log).lines() {
            step.say(line);
        }
    }

    /// A bounded phase that never fails the job (the shell's `BOUNDED_SOFT=1`): a failure is the caller's to handle, a timeout is one
    /// `::warning::` naming the phase, the last output and the next step.
    fn phase<T: Send + 'static>(
        &self,
        step: &mut Step<'_>,
        id: PhaseId,
        label: &str,
        f: impl FnOnce(&Kc) -> Result<T, String> + Send + 'static,
    ) -> Result<T, Soft> {
        let limit = phase_limit(&self.kc.env, id, self.limit);
        held(&self.kc.own.err).clear();
        let out = Arc::new(PhaseOut::default());
        let (kc, mine) = (self.kc.clone(), out.clone());
        // The phase's thread writes only to `out`: what it wrote by now becomes the step's, anything it writes after that goes nowhere.
        // With a clock mark (tests only, `PADDOCK_KEPT_CLONE_CLOCK_MARK`) the phase ends its limit after the mark that the test's hanging
        // git writes, and until then the general limit bounds it. The git's own guard has the general limit then: a stand-in that is slow
        // to start would otherwise meet the phase's limit before its mark.
        let mark_file = self.kc.env.get(CLOCK_MARK).filter(|v| !v.is_empty()).map(PathBuf::from);
        let mark = mark_file.as_deref().map(|file| ClockMark { file, wait: self.limit });
        let git_limit = if mark_file.is_some() { self.limit } else { limit };
        let (r, before_mark) = bounded_marked(step, label, limit, mark, move |held| {
            IN_PHASE.with(|p| p.set(Some(git_limit)));
            PHASE_HELD.with(|h| *h.borrow_mut() = Some(held));
            PHASE_OUT.with(|p| *p.borrow_mut() = Some(mine));
            f(&kc)
        });
        // The line names the phase's limit, or the general one when the phase ended before its clock mark.
        let shown = if before_mark { self.limit } else { limit };
        if matches!(r, Err(Phase::Timeout)) {
            // Its thread may still be running: from now on it changes nothing (`Kc::live`), and writes only to `out`.
            out.abandoned.store(true, Ordering::SeqCst);
        }
        self.kc.adopt(&out);
        self.flush(step);
        match r {
            Ok(v) => Ok(v),
            Err(Phase::Failed(e)) => Err(Failed(e)),
            Err(Phase::Timeout) => {
                step.warn(format!(
                    "'{label}' did not get on for {} s. Last output: {}. Next step: {}",
                    shown.as_secs(),
                    self.kc.last_lines(),
                    self.hint
                ));
                Err(Hung)
            }
        }
    }

    /// The sparse patterns of the profile (everything but the excluded paths) for the tree's git.
    fn apply_profile(&self, tree: &Path) -> Result<(), String> {
        let t = tree.display().to_string();
        self.kc
            .git(true, &["-C", &t, "config", "core.sparseCheckout", "true"])
            .map_err(|e| e.to_string())?;
        self.kc
            .git(true, &["-C", &t, "config", "core.sparseCheckoutCone", "false"])
            .map_err(|e| e.to_string())?;
        let info = tree.join(".git").join("info");
        self.kc.live()?;
        std::fs::create_dir_all(&info).map_err(|e| e.to_string())?;
        let mut text = String::from("/*\n");
        for p in &self.excludes {
            text.push_str(&format!("!/{p}/\n"));
        }
        self.kc.live()?;
        std::fs::write(info.join("sparse-checkout"), text).map_err(|e| e.to_string())
    }

    /// Whether the kept folder holds a usable clone of this repository, made by this step (the marker). `Err`: not known.
    fn healthy(&self) -> Result<bool, String> {
        let t = self.stable_text();
        match there(self.stable.join(".git").join("paddock-kept-clone").metadata()) {
            There::Yes(m) if m.is_file() => {}
            There::Yes(_) | There::No => return Ok(false),
            There::NotKnown(e) => {
                return Err(format!(
                    "whether {t} is a clone of this step is not known ({e}): give the runner's user the right to look at it, or delete the folder"
                ));
            }
        }
        // A clone that git refuses is made again; a git that gave no answer has refused nothing.
        let answer = |question: &[&str]| {
            self.kc
                .asked(&t, |run| run(question))
                .map(|said| (said.code == Some(0)).then(|| said.out.trim().to_string()))
                .map_err(|why| format!("whether {t} is a usable clone is not known: {why}"))
        };
        Ok(answer(&["rev-parse", "--git-dir"])?.is_some() && answer(&["config", "remote.origin.url"])?.as_ref() == Some(&self.url))
    }

    /// The first local config key outside the allow-list (empty when there is none), or why the settings could not be read.
    fn foreign_key(&self) -> Result<String, String> {
        let t = self.stable_text();
        self.kc
            .git(false, &["-C", &t, "config", "--local", "--list"])
            .map(|l| foreign_key_of(&l))
            .map_err(|why| format!("the local git config of {t} could not be read ({why})"))
    }

    /// Nothing a job could have planted in `.git` is left to act: hooks (also never run: core.hooksPath), attributes, excludes, replace
    /// objects.
    fn sanitize(&self) -> Result<(), String> {
        let dotgit = self.stable.join(".git");
        self.kc.remove(&dotgit, &dotgit.join("hooks"))?;
        self.kc.live()?;
        std::fs::create_dir_all(dotgit.join("hooks")).map_err(|e| e.to_string())?;
        self.kc.remove(&dotgit, &dotgit.join("info").join("attributes"))?;
        self.kc.remove(&dotgit, &dotgit.join("info").join("exclude"))?;
        self.kc.remove(&dotgit, &dotgit.join("refs").join("replace"))
    }

    /// A job's `.angular/cache` is a link to a kept folder outside the clone; each link is removed by itself before a clean. `Err` when
    /// one stays, or may be there.
    fn unlink_caches(&self) -> Result<(), String> {
        for l in angular_cache_links(&self.stable).map_err(|why| format!("whether the clone links to a cache is not known: {why}"))? {
            self.kc.live()?;
            // `remove_file` on a symlink, `remove_dir` on a junction (removes only the junction).
            std::fs::remove_file(&l)
                .or_else(|_| std::fs::remove_dir(&l))
                .map_err(|e| format!("could not remove the link {}: {e}", l.display()))?;
        }
        Ok(())
    }

    /// Makes the clone: no checkout, no tags, depth 1, no blobs; the marker says this step made it.
    fn create(&self, step: &mut Step<'_>, err: &mut dyn Write) -> Result<(), Soft> {
        let (stable, url) = (self.stable.clone(), self.url.clone());
        let flow = Flow {
            kc: self.kc.clone(),
            ws: self.ws.clone(),
            ws_text: self.ws_text.clone(),
            stable: self.stable.clone(),
            sha: self.sha.clone(),
            url: self.url.clone(),
            excludes: self.excludes.clone(),
            limit: self.limit,
            hint: self.hint.clone(),
        };
        let r = self.phase(step, PhaseId::Create, "create the clone", move |kc| {
            // The removal below takes a link away as a link and never goes through it, so one that stays here stops nothing.
            if let Err(e) = flow.unlink_caches() {
                kc.note(format!("{NAME}: {e}"));
            }
            let parent = stable.parent().ok_or("the kept folder has no parent")?.to_path_buf();
            kc.remove(&parent, &stable)?;
            kc.live()?;
            std::fs::create_dir_all(&parent).map_err(|e| e.to_string())?;
            let s = stable.display().to_string();
            kc.git(
                true,
                &[
                    "clone",
                    "-q",
                    "--no-checkout",
                    "--no-tags",
                    "--depth=1",
                    "--filter=blob:none",
                    &url,
                    &s,
                ],
            )
            .map_err(|e| e.to_string())?;
            kc.live()?;
            std::fs::write(stable.join(".git").join("paddock-kept-clone"), "1\n").map_err(|e| e.to_string())
        });
        if r.is_err() {
            show(err, &self.kc);
        }
        r
    }

    /// Clean (a reused clone), fetch, check out, verify; each phase bounded. `true` when the clone is at the commit.
    fn bring_up(&self, step: &mut Step<'_>, created: bool) -> bool {
        let make = |f: fn(&Flow) -> Result<(), String>| {
            let flow = Flow {
                kc: self.kc.clone(),
                ws: self.ws.clone(),
                ws_text: self.ws_text.clone(),
                stable: self.stable.clone(),
                sha: self.sha.clone(),
                url: self.url.clone(),
                excludes: self.excludes.clone(),
                limit: self.limit,
                hint: self.hint.clone(),
            };
            move |_: &Kc| f(&flow)
        };
        // A reused clone is cleaned first; a clone just created has nothing to clean (its patterns come first: before them, a reset
        // would write the whole tree of the clone's branch, run 7808).
        if !created && self.phase(step, PhaseId::Clean, "clean", make(Flow::clean)).is_err() {
            return false;
        }
        self.phase(step, PhaseId::Fetch, &format!("fetch {}", self.sha), make(Flow::fetch))
            .is_ok()
            && self.phase(step, PhaseId::Checkout, "check out", make(Flow::checkout)).is_ok()
            && self.phase(step, PhaseId::Verify, "verify", make(Flow::verify)).is_ok()
    }

    /// The shell's `clean_clone` is not a chain: `set -e` does not act inside a function that runs under `||`, so only the status of its
    /// last command, `git clean`, is the phase's. The steps before it note their failure and go on (a reset that fails on a lock is then
    /// found by the check-out, which names it); the port keeps that, so a clone is not made again for what a later step repairs.
    fn clean(&self) -> Result<(), String> {
        let t = self.stable_text();
        if let Err(e) = self.sanitize() {
            self.kc.note(format!("{NAME}: {e}"));
        }
        // `git clean` may go through a link, so without this it does not start: the clone is then made again.
        self.unlink_caches()
            .inspect_err(|e| self.kc.note(format!("{NAME}: not cleaned, {e}")))?;
        if let Err(e) = self.apply_profile(&self.stable) {
            self.kc.note(format!("{NAME}: {e}"));
        }
        match self.kc.asked(&t, |run| git_ask::commit(run, "HEAD")) {
            // A failure is named in the phase's error output by the command's own line.
            Ok(Some(_)) => drop(self.kc.git(true, &["-C", &t, "reset", "-q", "--hard", "HEAD"])),
            Ok(None) => {}
            Err(why) => self.kc.note(format!("{NAME}: not reset, the clone's HEAD is not known: {why}")),
        }
        // conformance: scoped-cleanup — the kept clone is this step's own folder (a slot's src/<name>-<slot>): nothing else lives in it, and a clean of the whole clone is its job
        self.kc.git(true, &["-C", &t, "clean", "-q", "-ffdx"]).map(|_| ())
    }

    fn fetch(&self) -> Result<(), String> {
        let t = self.stable_text();
        self.kc.git(
            true,
            &[
                "-C",
                &t,
                "fetch",
                "-q",
                "--depth=1",
                "--no-tags",
                "--filter=blob:none",
                "origin",
                &self.sha,
            ],
        )?;
        let head = self.kc.git(true, &["-C", &t, "rev-parse", "FETCH_HEAD"])?;
        if head != self.sha {
            return Err(format!("FETCH_HEAD is {head}"));
        }
        self.fetch_history()
    }

    /// The commits (no trees, no blobs: about 4 MiB for 10 000 commits) of the job's commit and of the server's `main`, and `main` as
    /// `refs/remotes/origin/main`: what the Linux and Windows legs' full checkout has and a job reads (`git merge-base HEAD origin/main`,
    /// the plan's base). The commit's own tree came with the depth-1 fetch above, which also cut its history at the commit, so the history
    /// is fetched after it and unshallows; `main` is named by its full ref because the depth-1 clone's own `origin/main` is only its
    /// creation-time snapshot of one commit. The refusal is the phase's: a clone that cannot tell its fork point is not held (ER-33).
    fn fetch_history(&self) -> Result<(), String> {
        let t = self.stable_text();
        let shallow = self.kc.asked(&t, git_ask::is_cut)?;
        let mut args = vec!["-C", &t, "fetch", "-q", "--no-tags", "--filter=tree:0"];
        if shallow {
            args.push("--unshallow");
        }
        args.extend(["origin", &self.sha, "+refs/heads/main:refs/remotes/origin/main"]);
        self.kc.git(true, &args)?;
        let base = self
            .kc
            .asked(&t, |run| git_ask::merge_base(run, &self.sha, "refs/remotes/origin/main"));
        base.and_then(|found| found.ok_or_else(|| "they have no commit in common".into()))
            .map(|_| ())
            .map_err(|e| format!("{NAME}: no merge base of {} with origin/main ({e})", self.sha))
    }

    fn checkout(&self) -> Result<(), String> {
        let t = self.stable_text();
        self.sanitize()?;
        self.apply_profile(&self.stable)?;
        self.kc.git(
            true,
            &[
                "-C",
                &t,
                "-c",
                "advice.detachedHead=false",
                "checkout",
                "-q",
                "-f",
                "--detach",
                &self.sha,
            ],
        )?;
        self.kc.git(true, &["-C", &t, "read-tree", "-mu", "HEAD"])?;
        // conformance: scoped-cleanup — the kept clone is this step's own folder (a slot's src/<name>-<slot>): nothing else lives in it, and a clean of the whole clone is its job
        self.kc.git(true, &["-C", &t, "clean", "-q", "-ffdx"])?;
        // git clean leaves untracked files outside the sparse patterns alone (git 2.34+), so a file a job wrote into an excluded folder
        // would stay for ever: the excluded paths are removed by name.
        for p in &self.excludes {
            for d in glob_expand(&self.stable, p)? {
                self.kc.remove(&self.stable, &d)?;
            }
        }
        Ok(())
    }

    fn verify(&self) -> Result<(), String> {
        let t = self.stable_text();
        let fail = |msg: String| {
            self.kc.note(&msg);
            Err(msg)
        };
        let bad = match self.foreign_key() {
            Ok(bad) => bad,
            Err(why) => return fail(why),
        };
        if !bad.is_empty() {
            return fail(format!("the local git config key '{bad}' is not one this script writes"));
        }
        let head = self.kc.git(true, &["-C", &t, "rev-parse", "HEAD"])?;
        if head != self.sha {
            return fail(format!("HEAD is {head}, not the job's commit {}", self.sha));
        }
        let status = self.kc.git(true, &["-C", &t, "status", "--porcelain", "--untracked-files=all"])?;
        if !status.is_empty() {
            let first: Vec<&str> = status.lines().take(3).collect();
            return fail(format!("the tree is not clean: {} ", first.join(" ")));
        }
        for p in &self.excludes {
            match glob_expand(&self.stable, p) {
                Ok(found) if found.is_empty() => {}
                Ok(_) => return fail(format!("excluded path {p} exists")),
                Err(why) => return fail(format!("whether the excluded path {p} exists is not measured: {why}")),
            }
        }
        Ok(())
    }

    /// Stale `.git` locks (an earlier job's git that died), at most three levels deep. Returns a sentence for each place in which one may stay.
    fn remove_locks(&self) -> Vec<String> {
        let dotgit = self.stable.join(".git");
        let mut stay = Vec::new();
        let mut look = vec![(dotgit.clone(), 1)];
        while let Some((path, depth)) = look.pop() {
            let below = std::fs::symlink_metadata(&path).and_then(|m| {
                let enter = m.is_dir() && depth <= 3;
                let lock = m.is_file() && path.extension().is_some_and(|x| x == "lock");
                Ok((lock, if enter { crate::look::listing(&path)? } else { Vec::new() }))
            });
            match there(below) {
                There::Yes((true, _)) => {
                    if let Err(why) = self.kc.remove(&dotgit, &path) {
                        stay.push(format!("the git lock {} stays: {why}", path.display()));
                    }
                }
                There::Yes((false, below)) => look.extend(below.iter().map(|e| (e.path(), depth + 1))),
                There::No => {}
                There::NotKnown(why) => stay.push(format!("a git lock may stay: {} cannot be read: {why}", path.display())),
            }
        }
        stay
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [PhaseId; 7] = [
        PhaseId::Resolve,
        PhaseId::Create,
        PhaseId::Clean,
        PhaseId::Fetch,
        PhaseId::Checkout,
        PhaseId::Verify,
        PhaseId::Link,
    ];

    /// The step's shared context with a `git` of the test's own (a script in `bin`) first on PATH.
    #[cfg(unix)]
    fn kc_with_git(bin: &Path, env: &[(&str, &str)]) -> Arc<Kc> {
        let mut env: HashMap<String, String> = env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let mut path = vec![bin.to_path_buf()];
        if cfg!(unix) {
            path.extend(["/usr/bin", "/bin"].map(PathBuf::from));
        }
        env.insert("PATH".into(), std::env::join_paths(path).unwrap().to_string_lossy().into_owned());
        Arc::new(Kc {
            env,
            windows: false,
            limit: Duration::from_secs(900),
            header: None,
            hooks: bin.join("no-hooks"),
            home: None,
            own: Default::default(),
        })
    }

    #[cfg(unix)]
    fn flow_of(kc: Arc<Kc>) -> Flow {
        Flow {
            kc,
            ws: PathBuf::new(),
            ws_text: String::new(),
            stable: PathBuf::new(),
            sha: String::new(),
            url: String::new(),
            excludes: Vec::new(),
            limit: Duration::from_secs(900),
            hint: "h".into(),
        }
    }

    /// The environment of a hung-phase test: the fetch phase has a 1 s limit, which counts from the mark the stand-in git writes as it
    /// enters its hang (ADR 0103, "Hang-point signal"), and the general limit ([`crate::ci_host::phase::HUNG_TEST_GENERAL_LIMIT`]) bounds
    /// everything before it, so no setup call (a git that is slow to start) can meet the 1 s. `Flow::limit` is that general limit.
    #[cfg(unix)]
    fn hang_env(mark: &Path) -> Vec<(&'static str, String)> {
        vec![
            (PhaseId::Fetch.var(), "1".into()),
            (CLOCK_MARK, mark.display().to_string()),
            (
                "PADDOCK_KEPT_CLONE_TIMEOUT",
                crate::ci_host::phase::HUNG_TEST_GENERAL_LIMIT.as_secs().to_string(),
            ),
        ]
    }

    #[cfg(unix)]
    fn hang_flow(bin: &Path, mark: &Path) -> Flow {
        let env = hang_env(mark);
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let mut flow = flow_of(kc_with_git(bin, &env));
        flow.limit = crate::ci_host::phase::HUNG_TEST_GENERAL_LIMIT;
        flow
    }

    #[cfg(unix)]
    #[test]
    fn a_hung_phase_counts_its_limit_from_the_hang_mark_not_from_its_first_git_call() {
        // The class of the kept-clone flake (fourth sighting, 2026-11-19; load 31): a stand-in git that is slow before it enters its hang
        // (a loaded machine starting it) met the phase's 1 s limit in that setup, recorded no call and the test failed on the setup.
        // Here the stand-in takes 1.5 s, past the limit, before it writes its mark and hangs: the limit must count from the mark.
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let mark = dir.path().join("hang-mark");
        let git = paddock_testkit::StandIn::new(&bin, "git")
            .records_args()
            .sleeps(Duration::from_millis(1500))
            .writes(&mark, "hang")
            .sleeps(crate::ci_host::phase::HUNG_TEST_HANG)
            .install()
            .unwrap();
        let flow = hang_flow(&bin, &mark);
        let mut out = Vec::new();
        let mut step = Step {
            env: &flow.kc.env.clone(),
            out: &mut out,
            windows: false,
            name: NAME,
        };
        let r = flow.phase(&mut step, PhaseId::Fetch, "fetch", |kc| kc.git(true, &["fetch"]));
        let text = String::from_utf8_lossy(&out).into_owned();
        assert!(matches!(r, Err(Hung)), "the hang is reported as a hung phase: {text}");
        assert!(
            text.contains("'fetch' did not get on for 1 s"),
            "the limit counted from the mark is the phase's own, 1 s, not the setup's: {text}"
        );
        assert!(
            mark.try_exists().unwrap() && git.calls().unwrap().len() == 1,
            "the git reached its hang (mark written, one call recorded) before the phase ended"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_phase_abandoned_at_its_bound_writes_nothing_into_the_next_phase() {
        use std::sync::mpsc;
        // The fetch phase (own limit 1 s from the hang mark, bound 2 s) runs one git, which hangs and is ended when the phase is
        // abandoned (a git that logs its call and sleeps), and the phase is then held until it is abandoned. While the next phase runs,
        // the held phase goes on: its second git must not start (the next phase may be removing or making the same folder), the next
        // phase must not be reported as hung, and its error output must not carry the abandoned phase's lines.
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        // A git that logs its call, writes the hang mark and sleeps (the stand-in records every call's arguments and stays until
        // it is ended); the phase's 1 s counts from the mark, so the stand-in's start-up under load is not in it.
        let mark = dir.path().join("hang-mark");
        let git = paddock_testkit::StandIn::new(&bin, "git")
            .records_args()
            .writes(&mark, "hang")
            .sleeps(crate::ci_host::phase::HUNG_TEST_HANG)
            .install()
            .unwrap();
        let flow = hang_flow(&bin, &mark);
        let mut out = Vec::new();
        let mut step = Step {
            env: &flow.kc.env.clone(),
            out: &mut out,
            windows: false,
            name: NAME,
        };
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let first = flow.phase(&mut step, PhaseId::Fetch, "fetch", move |kc| {
            let _ = kc.git(true, &["fetch", "first"]); // ended when the phase is abandoned
            go_rx.recv().ok(); // held past the phase's bound (limit + 1 s)
            let r = kc.git(true, &["fetch", "late"]);
            done_tx.send(()).ok();
            r
        });
        assert!(matches!(first, Err(Hung)), "the held phase is abandoned at its bound");
        let second = flow.phase(&mut step, PhaseId::Checkout, "check out", move |_| {
            go_tx.send(()).ok();
            done_rx.recv().ok(); // the abandoned phase's git has ended and written what it writes
            Ok(())
        });
        let text = String::from_utf8_lossy(&out).into_owned();
        assert!(second.is_ok(), "the next phase did not hang; it was reported as hung: {text}");
        assert!(
            !flow.kc.last_lines().contains("git fetch failed"),
            "the next phase's error output carries the abandoned phase's line: {:?}",
            flow.kc.last_lines()
        );
        assert!(!text.contains("'check out' did not get on"), "{text}");
        let ran: Vec<String> = git.calls().unwrap().iter().map(|c| c.join(" ")).collect();
        let fetches: Vec<&String> = ran.iter().filter(|l| l.contains("fetch")).collect();
        let first = format!(" -c core.hooksPath={} fetch first", bin.join("no-hooks").display());
        assert!(
            fetches.len() == 1 && fetches[0].ends_with(&first),
            "the abandoned phase started no git after it was abandoned: {ran:?}"
        );
    }

    /// The stand-ins of the abandoned-phase test: a `sleeper`, and a git that waits `delay` (a loaded machine starting it), starts the
    /// sleeper below it (as a `git fetch` has helpers), writes the hang mark and hangs. A sleeper that nobody ends writes `slept`.
    #[cfg(unix)]
    fn git_with_a_program_below(bin: &Path, pid_file: &Path, mark: &Path, slept: &Path, delay: Duration) {
        paddock_testkit::StandIn::new(bin, "sleeper")
            .sleeps(crate::ci_host::phase::HUNG_TEST_HANG)
            .writes(slept, "")
            .install()
            .unwrap();
        paddock_testkit::StandIn::new(bin, "git")
            .sleeps(delay)
            .spawns(&paddock_testkit::Spawn::new("sleeper").pid_file(pid_file))
            .writes(mark, "hang")
            .sleeps(crate::ci_host::phase::HUNG_TEST_HANG)
            .install()
            .unwrap();
    }

    /// The git command ends itself at the phase's limit, one second before the phase's bound; but ending it takes time (a loaded
    /// machine), and when it outlasts that second the phase is abandoned with its git still running, and the step ends with it: the
    /// program outlives the step (the reaper's "below a child", run 2026-11-18 of
    /// `kept_clone_the_create_phase_is_bounded_by_its_own_limit`). Stood in here by a git whose own limit is past the general limit,
    /// with a program below it; both must be gone when `phase` returns. `delay` is how long the git takes to start: the phase's limit
    /// counts from the hang mark, so a start past the bound (2.5 s, the control) must not end the phase before the program below runs.
    #[cfg(unix)]
    fn a_phase_abandoned_at_its_bound_ends_its_programs(delay: Duration) {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let (pid_file, mark) = (dir.path().join("below.pid"), dir.path().join("hang-mark"));
        let slept = dir.path().join("slept-to-the-end");
        git_with_a_program_below(&bin, &pid_file, &mark, &slept, delay);
        let flow = hang_flow(&bin, &mark);
        let mut out = Vec::new();
        let mut step = Step {
            env: &flow.kc.env.clone(),
            out: &mut out,
            windows: false,
            name: NAME,
        };
        let r = flow.phase(&mut step, PhaseId::Fetch, "fetch", move |kc| {
            // The git's own limit is not what ends it: it comes after the general one, which bounds the time to the mark.
            IN_PHASE.with(|p| p.set(Some(crate::ci_host::phase::HUNG_TEST_GENERAL_LIMIT * 2)));
            kc.git(true, &["fetch"])
        });
        let text = String::from_utf8_lossy(&out).into_owned();
        assert!(matches!(r, Err(Hung)), "the phase is abandoned at its bound: {text}");
        let below = paddock_testkit_start::recorded::read_pid_file(&pid_file, "the program below the abandoned phase's git");
        assert!(
            below.has_ended(),
            "a program below the abandoned phase's git ({}) still runs when the phase returns",
            below.pid()
        );
        crate::ci_host::phase::assert_nobody_slept_to_the_end(&slept);
    }

    #[cfg(unix)]
    #[test]
    fn a_phase_abandoned_at_its_bound_leaves_no_program_of_its_own_running() {
        a_phase_abandoned_at_its_bound_ends_its_programs(Duration::ZERO);
    }

    #[cfg(unix)]
    #[test]
    fn a_phase_abandoned_at_its_bound_ends_its_programs_when_the_git_was_slow_to_start() {
        // The control: red without the mark (a start past the phase's bound, 2 s from its start, ended the phase before the git had started
        // the program below).
        a_phase_abandoned_at_its_bound_ends_its_programs(Duration::from_millis(2500));
    }

    #[test]
    fn each_phase_reads_only_its_own_limit_and_falls_back_to_the_general_one() {
        let general = Duration::from_secs(900);
        for id in ALL {
            let env = HashMap::from([(id.var().to_string(), "7".to_string())]);
            for other in ALL {
                let want = if other == id { Duration::from_secs(7) } else { general };
                assert_eq!(phase_limit(&env, other, general), want, "{id:?} set, {other:?} read");
            }
        }
        // As the shell's `^[1-9][0-9]*$`: anything else is the general limit.
        for bad in ["", "0", "07", "-1", "+5", "1.5", " 5", "x"] {
            let env = HashMap::from([(PhaseId::Fetch.var().to_string(), bad.to_string())]);
            assert_eq!(phase_limit(&env, PhaseId::Fetch, general), general, "{bad:?}");
        }
    }

    /// `git clean` starts only when every link to a kept cache is gone. A folder that can't be read may hold one.
    #[cfg(unix)]
    #[test]
    fn a_clone_that_cannot_be_read_whole_is_not_cleaned() {
        let dir = tempfile::tempdir().unwrap();
        let (bin, stable, kept) = (dir.path().join("bin"), dir.path().join("clone"), dir.path().join("kept"));
        let angular = stable.join("app/.angular");
        for d in [&bin, &stable.join(".git"), &angular, &kept] {
            std::fs::create_dir_all(d).unwrap();
        }
        let git = paddock_testkit::StandIn::new(&bin, "git").records_args().install().unwrap();
        let cleans = || {
            let calls = git.calls().unwrap();
            calls.iter().filter(|c| c.iter().any(|a| a == "clean")).count()
        };
        let mut flow = flow_of(kc_with_git(&bin, &[]));
        flow.stable = stable.clone();
        let link = angular.join("cache");
        std::os::unix::fs::symlink(&kept, &link).unwrap();

        let shut = paddock_testkit::shut_folder(&angular, 0o000);
        if std::fs::read_dir(&angular).is_ok() {
            paddock_testkit::not_measured!("this user may pass over the rights of a file or folder", "run it as another user");
        }
        let why = flow.clean().unwrap_err();
        assert!(why.contains("is not known") && why.contains(".angular"), "{why}");
        assert!(flow.kc.err_text().contains("not cleaned"), "{}", flow.kc.err_text());
        assert_eq!(cleans(), 0);
        drop(shut);
        assert!(link.symlink_metadata().is_ok());

        // Its names can be read, and nothing about them.
        let shut = paddock_testkit::shut_folder(&angular, 0o600);
        let why = flow.clean().unwrap_err();
        assert!(why.contains("is not known") && why.contains(".angular/cache"), "{why}");
        assert_eq!(cleans(), 0);
        drop(shut);

        // The link is known but stays: no clean either.
        let shut = paddock_testkit::shut_folder(&angular, 0o500);
        assert!(flow.clean().unwrap_err().contains("could not remove the link"));
        assert_eq!(cleans(), 0);
        drop(shut);

        flow.clean().unwrap();
        assert_eq!(cleans(), 1, "control");
        assert!(link.symlink_metadata().is_err() && kept.try_exists().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn a_clone_whose_settings_git_cannot_list_does_not_pass_the_check() {
        use paddock_testkit::{Actions, Case, StandIn};
        let bin = tempfile::tempdir().unwrap();
        let git = |list: Actions| {
            StandIn::new(bin.path(), "git")
                .when(&Case::new().args_text_contains("--local --list"), list)
                .when(&Case::new().args_text_contains("rev-parse HEAD"), Actions::new().stdout("c0"))
                // Nothing to say: the tree is clean.
                .when(
                    &Case::new().args_text_contains("status --porcelain --untracked-files=all"),
                    Actions::new(),
                )
                .install()
                .unwrap();
        };
        let mut flow = flow_of(kc_with_git(bin.path(), &[]));
        flow.sha = "c0".into();
        git(Actions::new());
        flow.verify().unwrap();
        // Nothing can look at a path with a zero byte in it.
        let excludes = std::mem::replace(&mut flow.excludes, vec!["a\0b".into()]);
        let why = flow.verify().unwrap_err();
        assert!(why.contains("the excluded path") && why.contains("is not measured"), "{why}");
        flow.excludes = excludes;
        git(Actions::new().exit(3));
        let why = flow.verify().unwrap_err();
        assert!(why.contains("could not be read") && why.contains('3'), "{why}");
    }

    #[cfg(unix)]
    #[test]
    fn a_clone_that_git_did_not_judge_is_not_a_broken_one() {
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("bin");
        let stable = dir.path().join("clone");
        std::fs::create_dir_all(stable.join(".git")).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(stable.join(".git/paddock-kept-clone"), "1\n").unwrap();
        let mut flow = flow_of(kc_with_git(&bin, &[]));
        flow.stable = stable;
        let git = |answer| paddock_testkit::StandIn::new(&bin, "git").answers(answer).install().unwrap();
        git(paddock_testkit::Actions::new().stderr("fatal: not a git repository").exit(128));
        assert_eq!(flow.healthy(), Ok(false), "git says no");
        std::fs::remove_file(bin.join("git")).unwrap();
        std::fs::create_dir(bin.join("git")).unwrap();
        let mut env = flow.kc.env.clone();
        env.insert("PATH".into(), bin.display().to_string());
        flow.kc = kc_with_git(&bin, &[]);
        let kc = Arc::get_mut(&mut flow.kc).unwrap();
        kc.env = env;
        let why = flow.healthy().unwrap_err();
        assert!(why.contains("is not known"), "{why}");
    }

    #[cfg(unix)]
    #[test]
    fn a_lock_that_may_stay_is_named_and_the_others_go() {
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
        }
        let dir = crate::ci_host::canonical_tempdir();
        let mut flow = flow_of(kc_with_git(dir.path(), &[]));
        flow.stable = dir.path().join("clone");
        let git = flow.stable.join(".git");
        std::fs::create_dir_all(git.join("refs/heads")).unwrap();
        std::fs::create_dir_all(git.join("shut")).unwrap();
        for lock in ["index.lock", "refs/heads/main.lock", "shut/a.lock"] {
            std::fs::write(git.join(lock), "").unwrap();
        }
        let shut = paddock_testkit::shut_folder(&git.join("shut"), 0o000);
        let said = flow.remove_locks();
        assert!(said.len() == 1 && said[0].contains("shut cannot be read"), "{said:?}");
        assert!(!git.join("index.lock").try_exists().unwrap() && !git.join("refs/heads/main.lock").try_exists().unwrap());
        drop(shut);
        assert!(flow.remove_locks().is_empty() && !git.join("shut/a.lock").try_exists().unwrap());
    }
}
