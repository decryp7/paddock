//! `dev ci run <project> <phase>`: the gate executor (ADR 0038 §1, CI-in-Rust WP-3). It runs the commands of one phase of a
//! project's `paddock.ci.json` ([`contract`]), the port of `conformance/ci/run-commands.sh` (which `app-gates` ran) for every
//! project: ci.yml's root jobs, the app legs and `./dev check --pre-push` read the same files.
//!
//! The rules are the script's, case for case:
//!
//! - one command per line, blank lines skipped, run from the repository root;
//! - a `cd <folder>` line holds for the lines after it (a plain folder; a `cd` with a variable, quote or operator is refused:
//!   it could not hold);
//! - each line runs in its own `bash -euo pipefail -c <line>` (the script's `( set -e; eval line )` under `set -uo pipefail`),
//!   with the job's whole environment, as the step's shell had it; so `$((..))`, pipes, `VAR=1 cmd` and `$NAME` work;
//! - the first failing line ends the phase with its exit code, unless `--keep-going` (every line runs, the exit is 1).
//!
//! What it adds (ER-27, ER-32, ER-33): every line is logged with its duration and how it ended (`ran:`, with the NTSTATUS in hex for
//! a Windows crash code), a failure is one `::error::` line with the line, the folder and the next step, no line runs unbounded
//! (`--max-secs`, a line's whole process tree is ended at the limit through `paddock_proc`), a phase that does not exist is an error,
//! and a Ctrl+C or SIGTERM ends the running line's tree. At its end a phase names its tests that could not look ([`Ask`]). The conformance project's `conformance` field becomes
//! `PADDOCK_CONFORMANCE_ARGS` (the JavaScript host's list) and `PADDOCK_CONFORMANCE_RUST_ARGS` (the Rust host's) for every line (the one copy of the check list). `E2E_INDEX` is derived from `E2E_SHARD` (`i/N`
//! gives `i`; empty without a shard), as the end-to-end step did, and the download credential of `./dev` (`PADDOCK_DEV_TOKEN`) is not passed on. `export` in one line does not carry to the next (each line is its own shell, as before).
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod contract;
pub mod select;

use crate::child_env::{Ask, Tell};
use crate::log_text::{describe_status, error_line, or_warn};
use clap::Args;
use paddock_ci_config::settings::{PADDOCK_CONFORMANCE_ARGS, PADDOCK_CONFORMANCE_RUST_ARGS, PADDOCK_DEV_TOKEN, PADDOCK_GATE_TARGET_DIR};
use paddock_cli::note;
use paddock_run::launch::{self, By, Ended, NotRun, Step, Stop};
use paddock_run::programs::{Title, Work};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// A line's limit when the caller sets none: well above the longest gate (the crates coverage run), well below a job's own limit.
pub const DEFAULT_MAX_SECS: u64 = 10_800;

/// What the line about a command that failed begins with, up to how it ended. It names no cause: who looks for one reads it by this.
pub const COMMAND_FAILED: &str = "command failed (";

/// `dev ci run`.
#[derive(Args, Debug, Clone)]
pub struct RunArgs {
    /// The project: an app under apps/, or crates, ui, conformance, tools, icons, eslint.
    pub project: String,
    /// The phase: a field of the project's paddock.ci.json that lists commands (prepare, checks, ui, ...).
    pub phase: String,
    /// More phases, run in this order after it. The first phase that fails ends them.
    #[arg(value_name = "MORE_PHASES")]
    pub then: Vec<String>,
    /// Run every line even after one failed (the exit code is then 1); the default stops at the first failure.
    #[arg(long)]
    pub keep_going: bool,
    /// Print the lines of the phase, one per line with the folder they run in, and run nothing. The run's selection
    /// (`PADDOCK_PLAN_SELECTION`) does not narrow the list: it is what the contract declares.
    #[arg(long)]
    pub list: bool,
    /// The most seconds one line may run before its process tree is ended.
    #[arg(long, default_value_t = DEFAULT_MAX_SECS)]
    pub max_secs: u64,
    /// What the lines are for, in the record of a job that keeps one: setup, compile, test, check, installer or other.
    #[arg(long, value_parser = work, default_value = "other")]
    pub kind: Work,
    /// As in `ci step`: the system refuses the lines what the rights of a file forbid, also where the job is root on Linux.
    #[arg(long)]
    pub obey_file_rights: bool,
    /// Read what Windows builds, from another system: each line of the phase has to be a `cargo check` and runs as `cargo xwin check` for
    /// Windows. In a job of CI `./dev ci windows-files` comes first.
    #[arg(long)]
    pub windows: bool,
    /// The repository root (default: the folder with a `.git` above the current one).
    #[arg(long)]
    pub root: Option<PathBuf>,
}

/// A step's kind from its word.
pub fn work(word: &str) -> Result<Work, String> {
    Work::of(word).ok_or_else(|| {
        let all: Vec<&str> = Work::ALL.iter().map(|w| w.word()).collect();
        format!("one of {}", all.join(", "))
    })
}

/// Who writes down what a line did (`ci_runs::step`).
pub trait Records {
    /// Runs `step`, whose command is `argv` in `dir`, and records it.
    fn run(&self, step: Step, argv: &[String], dir: &Path, stop: Stop<'_>) -> Result<Ended, NotRun>;
}

/// Finds the recorder of the job an environment describes, for a checkout. `None`: its lines are not recorded.
pub type FindRecords<'a> = &'a dyn Fn(&dyn Fn(&str) -> Option<String>, &Path) -> Option<Box<dyn Records>>;

/// What the lines of a phase run in.
pub(crate) struct Job<'a> {
    /// The checkout.
    pub root: &'a Path,
    /// The whole environment of each line.
    pub env: &'a HashMap<String, String>,
    /// Set when the run is to stop.
    pub stop: &'a Arc<AtomicBool>,
    /// Who writes the lines down.
    pub recorder: Option<&'a dyn Records>,
    /// Told to the command of each line.
    pub tell: Tell<'a>,
}

/// One step of a phase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    /// A `cd` to this folder (relative to the root, normalised).
    Cd(String),
    /// A command, with the folder it runs in (relative to the root; empty for the root).
    Cmd {
        /// The shell line.
        text: String,
        /// The folder it runs in.
        cwd: String,
    },
}

/// The lines of a phase after the `cd`s are applied: what runs where. `Err` for a `cd` that cannot be held.
pub fn expand(lines: &[String]) -> Result<Vec<Line>, String> {
    let mut cwd = String::new();
    let mut out = Vec::new();
    for raw in lines {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(target) = line.strip_prefix("cd ").map(str::trim) {
            if target.is_empty() || target.contains(['$', '"', '\'', '`', '\\', ';', '&', '|', '<', '>', '(', ')', '*', '?', ' ']) {
                return Err(format!(
                    "`{line}`: only a plain folder can be held by a cd line (no variable, quote, space or operator); write the path out"
                ));
            }
            cwd = join(&cwd, target)?;
            out.push(Line::Cd(cwd.clone()));
            continue;
        }
        out.push(Line::Cmd {
            text: line.to_string(),
            cwd: cwd.clone(),
        });
    }
    Ok(out)
}

/// The lines of a phase as `--windows` runs them. `Err` for a line that is no `cargo check`: it would read this system's code, not Windows'.
fn for_windows(lines: Vec<Line>) -> Result<Vec<Line>, String> {
    let each = |line| match line {
        Line::Cmd { text, cwd } => match text.strip_prefix("cargo check ") {
            Some(rest) => Ok(Line::Cmd {
                text: format!("cargo xwin check --target {} {rest}", crate::clippy_forms::WINDOWS),
                cwd,
            }),
            None => Err(format!("`{text}` is no `cargo check`, so --windows can't run it for Windows")),
        },
        cd @ Line::Cd(_) => Ok(cd),
    };
    lines.into_iter().map(each).collect()
}

/// `base` then `target`, normalised (`..` resolved); a path that leaves the repository root is refused.
fn join(base: &str, target: &str) -> Result<String, String> {
    if target.starts_with('/') || target.starts_with('~') || target.chars().nth(1) == Some(':') {
        return Err(format!("`cd {target}` leaves the repository: use a folder below the root"));
    }
    let mut parts: Vec<&str> = base.split('/').filter(|p| !p.is_empty()).collect();
    for p in target.split('/').filter(|p| !p.is_empty() && *p != ".") {
        if p == ".." {
            if parts.pop().is_none() {
                return Err(format!("`cd {target}` leaves the repository: use a folder below the root"));
            }
        } else {
            parts.push(p);
        }
    }
    Ok(parts.join("/"))
}

/// The repository root above `start`: the nearest folder with a `.git` (a folder or the file of a worktree).
pub fn find_root(start: &Path) -> Option<PathBuf> {
    crate::git::repository_above(start)
}

/// `dev ci run`: a CI step's contract (plain lines, `::error::` on failure, the failing line's exit code).
pub fn run(args: &RunArgs, records: FindRecords<'_>, ask: Ask<'_>, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let env: HashMap<String, String> = crate::process_env::vars().collect();
    let stop = crate::stop_signals::stop_flag();
    run_with(args, &env, &stop, records, ask, out, err)
}

/// [`run`] with the environment and the stop flag given (tests).
pub fn run_with(
    args: &RunArgs,
    env: &HashMap<String, String>,
    stop: &Arc<AtomicBool>,
    records: FindRecords<'_>,
    ask: Ask<'_>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let mut code = one_phase(args, env, stop, records, ask, out, err);
    for phase in &args.then {
        if code != 0 {
            break;
        }
        let next = RunArgs {
            phase: phase.clone(),
            ..args.clone()
        };
        code = one_phase(&next, env, stop, records, ask, out, err);
    }
    code
}

fn one_phase(
    args: &RunArgs,
    env: &HashMap<String, String>,
    stop: &Arc<AtomicBool>,
    records: FindRecords<'_>,
    ask: Ask<'_>,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let fail = |out: &mut dyn Write, cause: String, next: &str| {
        note(out, &error_line(&format!("ci run {} {}: {cause}", args.project, args.phase), next));
        1
    };
    let found = match &args.root {
        Some(root) => Some(root.clone()),
        None => match std::env::current_dir() {
            Ok(here) => find_root(&here),
            Err(e) => {
                let next = "change to a folder that is there, or pass --root";
                return fail(out, format!("the current folder cannot be read: {e}"), next);
            }
        },
    };
    let Some(root) = found else {
        return fail(
            out,
            "no repository root (a folder with .git) above the current folder".into(),
            "run it inside the checkout, or pass --root",
        );
    };
    let contract = match contract::load(&root, &args.project) {
        Ok(c) => c,
        Err(e) => {
            return fail(
                out,
                e,
                "check the project name and that its paddock.ci.json is in the checkout (sparse checkouts need the folder)",
            );
        }
    };
    let of_phase = contract::phase_lines(&contract, &args.project, &args.phase).and_then(|l| expand(&l));
    let mut lines = match of_phase.and_then(|l| if args.windows { for_windows(l) } else { Ok(l) }) {
        Ok(l) => l,
        Err(e) => return fail(out, e, "fix the phase in the project's paddock.ci.json"),
    };
    // The plan's selection of this project (ADR 0117 §5): a phase it does not keep is skipped, a test runner gets only its affected
    // files. A value that cannot be read runs everything (never less than declared) and says so. `--list` answers what the phase
    // declares, so the selection does not narrow it (a test that reads the contract from inside a CI job, train run 9240).
    let id = select::project_id(&args.project);
    let selection = if args.list {
        ""
    } else {
        env.get(select::ENV).map(String::as_str).unwrap_or("")
    };
    match select::of(selection, &id) {
        Ok(Some(n)) => {
            if n.phases.as_ref().is_some_and(|p| !p.contains(&args.phase)) {
                note(
                    out,
                    &format!(
                        "::notice::ci run {} {}: skipped, not run: this run's selection (the plan job's `selection` output: a smoke set or \
                         affected tests, ADR 0117) does not keep this phase; the run declares that it was not complete",
                        args.project, args.phase
                    ),
                );
                return 0;
            }
            if !n.files.is_empty() {
                let (narrowed, kept) = select::narrow_lines(&lines, &n.files);
                let files = n.files.values().flatten().cloned().collect::<Vec<_>>().join(" ");
                note(
                    out,
                    &format!(
                        "::notice::ci run {} {}: only the affected test files run ({kept} test runner line(s) kept): {files}",
                        args.project, args.phase
                    ),
                );
                lines = narrowed;
            }
        }
        Ok(None) => {}
        Err(e) => {
            note(
                out,
                &format!("::warning::ci run {} {}: {e}; every line runs", args.project, args.phase),
            );
        }
    }
    let mut child_env = job_env(env);
    if args.project == "conformance" && contract.get("conformance").is_some() {
        match contract::conformance_args(&contract) {
            Ok(Some(a)) => {
                child_env.insert(PADDOCK_CONFORMANCE_ARGS.name.into(), a[1..].join(" "));
            }
            Ok(None) => {}
            Err(e) => return fail(out, e, "fix the `conformance` object in conformance/paddock.ci.json"),
        }
        match contract::conformance_rust_args(&contract) {
            Ok(a) => {
                child_env.insert(PADDOCK_CONFORMANCE_RUST_ARGS.name.into(), a.join(" "));
            }
            Err(e) => return fail(out, e, "fix the `conformance.rust` list in conformance/paddock.ci.json"),
        }
    }
    if args.list {
        return match print_lines(&lines, out) {
            Ok(()) => 0,
            Err(e) => {
                let cause = format!("ci run {} {}: the list of its lines is cut off: {e}", args.project, args.phase);
                note(err, &error_line(&cause, "run it again and read it to the end"));
                1
            }
        };
    }
    let get = |name: &str| env.get(name).cloned();
    let recorder = records(&get, &root);
    ask(args.kind, &get, &mut |tell| {
        let job = Job {
            root: &root,
            env: &child_env,
            stop,
            recorder: recorder.as_deref(),
            tell,
        };
        execute(args, &job, &lines, out)
    })
}

/// The lines, one per line with the folder each runs in (`--list`). They are the answer, so a write that fails is an error.
pub(crate) fn print_lines(lines: &[Line], out: &mut dyn Write) -> std::io::Result<()> {
    for l in lines {
        match l {
            Line::Cd(dir) => writeln!(out, "cd {dir}"),
            Line::Cmd { text, cwd } => writeln!(out, "[{}] {text}", if cwd.is_empty() { "." } else { cwd }),
        }?;
    }
    out.flush()
}

/// Runs the lines in order, each logged with its duration and end; the first failing line's exit code (`args.project` and `args.phase` name
/// the run in its messages).
pub(crate) fn execute(args: &RunArgs, job: &Job<'_>, lines: &[Line], out: &mut dyn Write) -> i32 {
    let Job {
        root,
        env,
        stop,
        recorder,
        tell,
    } = *job;
    let started = Instant::now();
    let (mut ran, mut failed, mut first_code) = (0usize, 0usize, 0i32);
    let count = lines.iter().filter(|l| matches!(l, Line::Cmd { .. })).count();
    for l in lines {
        let (text, cwd) = match l {
            Line::Cd(dir) => {
                note(out, &format!("+ cd {dir}"));
                let found = crate::pathfind::exists_exact(root, dir).and_then(|yes| Ok(yes && root.join(dir).metadata()?.is_dir()));
                let missing = match found {
                    Ok(true) => None,
                    Ok(false) => Some("the folder is not in this checkout (a sparse checkout or a stale contract)".to_string()),
                    Err(e) => Some(format!("whether the folder is in this checkout is not known ({e})")),
                };
                if let Some(why) = missing {
                    let cause = format!("ci run {} {}: {COMMAND_FAILED}exit 1): cd {dir}", args.project, args.phase);
                    note(out, &error_line(&cause, &why));
                    return 1;
                }
                continue;
            }
            Line::Cmd { text, cwd } => (text, cwd),
        };
        if stop.load(Ordering::SeqCst) {
            let cause = format!("ci run {} {}: cancelled before `{text}`", args.project, args.phase);
            note(out, &error_line(&cause, "re-run the job"));
            return 130;
        }
        let dir = root.join(cwd);
        // The push gate hands over its build folder for the line that compiles (the contracts step of the conformance job).
        let run_text = match env.get(GATE_TARGET_DIR) {
            Some(folder) => with_build_folder(text, folder),
            None => text.clone(),
        };
        let mut title = format!("{} {}", args.project, args.phase);
        if count > 1 {
            title = format!("{title} {}/{count}", ran + 1);
        }
        let shell = Shell {
            dir: &dir,
            env,
            max_secs: args.max_secs,
            stop,
            tell,
            obey_file_rights: args.obey_file_rights,
        };
        let (code, how) = shell.run_line(&run_text, recorder, Title::given(Some(&title)), args.kind, out);
        ran += 1;
        if code != 0 {
            failed += 1;
            if first_code == 0 {
                first_code = code;
            }
            let shown = if cwd.is_empty() { ".".to_string() } else { cwd.clone() };
            let cause = format!("{COMMAND_FAILED}{how}): {text} (in {shown})");
            let next = format!(
                "run `{text}` in {shown} to reproduce, or `./dev ci run {} {}`",
                args.project, args.phase
            );
            note(out, &error_line(&cause, &next));
            if !args.keep_going {
                return code;
            }
        }
    }
    let secs = started.elapsed().as_secs_f64();
    note(
        out,
        &format!(
            "ci run {} {}: {ran} command(s), {failed} failed, {secs:.1} s",
            args.project, args.phase
        ),
    );
    if failed == 0 { 0 } else { 1 }
}

/// The credentials a CI job has that its test and gate commands never get: the download credential of `./dev` itself, and the token the
/// runner puts into every step for its cache and artifacts (ER-54: no contract line uses either).
pub const JOB_ENV_DROPPED: [&str; 3] = [PADDOCK_DEV_TOKEN.name, "BUILD_INPUTS_TOKEN", "ACTIONS_RUNTIME_TOKEN"];

/// The environment CI gives a job's commands: the job's whole environment as the runner and the step's `env:` give it (the account,
/// HOME, TMPDIR, the toolchain, the job's settings), less [`JOB_ENV_DROPPED`]. The one definition: `ci run` runs every contract line
/// with it, and the push gate's test rows (`tests <ws>`) take it, less the secrets (`pre_push::exec`), instead
/// of a list of their own that twice differed from CI (`USER` missing; train 2026-11-26-g).
pub fn job_env(env: &HashMap<String, String>) -> HashMap<String, String> {
    env.iter()
        .filter(|(k, _)| !JOB_ENV_DROPPED.contains(&k.as_str()))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect()
}

/// The variable through which the push gate hands the executor the build folder of the `cargo nextest run` line of a phase. Not a
/// `CARGO_*` name: sccache hashes those into its cache key, so the folder goes in as `--config build.target-dir=...` instead.
pub const GATE_TARGET_DIR: &str = PADDOCK_GATE_TARGET_DIR.name;

/// `line` with the build folder as cargo configuration after `cargo nextest run`, when it is such a line that names no folder
/// itself (the one accessor of the configuration is [`crate::cargo_target::config_value`]).
pub fn with_build_folder(line: &str, folder: &str) -> String {
    const PREFIX: &str = "cargo nextest run";
    let Some(rest) = line.strip_prefix(PREFIX) else {
        return line.to_string();
    };
    if line.contains("build.target-dir") || line.contains("--target-dir") {
        return line.to_string();
    }
    let value = crate::cargo_target::config_value(folder).replace('\'', "'\\''");
    format!("{PREFIX} --config '{value}'{rest}")
}

/// The command that runs one line: `bash -euo pipefail -c <text>`, in `dir`, with the job's environment; `obey`: held to the rights of files.
/// `env` is the whole environment; the one clearing function keeps its restricting variables as the job has them (ER-47) before
/// the rest is set.
fn line_command(text: &str, dir: &Path, env: &HashMap<String, String>, obey: bool) -> std::process::Command {
    let mut argv = ["bash", "-euo", "pipefail", "-c", text].map(String::from).to_vec();
    if obey {
        argv = crate::child_env::obeying_file_rights(&argv);
    }
    let mut cmd = paddock_proc::command(&argv[0]);
    cmd.args(&argv[1..]).current_dir(dir);
    paddock_env::clear_env_from(&mut cmd, &[], |k| env.get(k).map(std::ffi::OsString::from));
    cmd.envs(env);
    // The prompt policy last (ER-47, named: paddock_env::command::no_prompts): no standard input, no toolchain auto-install.
    paddock_env::command::no_prompts(&mut cmd);
    cmd
}

/// What every line of a phase runs in.
struct Shell<'a> {
    dir: &'a Path,
    env: &'a HashMap<String, String>,
    max_secs: u64,
    stop: &'a Arc<AtomicBool>,
    tell: Tell<'a>,
    obey_file_rights: bool,
}

impl Shell<'_> {
    /// Runs one line; the exit code (124 for the time limit, 81 when the judge ended it, 130 cancelled, 126 or 127 not started) and how it ended. `recorder`: who
    /// records it.
    fn run_line(&self, text: &str, recorder: Option<&dyn Records>, title: Title, work: Work, out: &mut dyn Write) -> (i32, String) {
        note(out, &format!("::group::{text}"));
        or_warn(out.flush(), "ci run: the head of the next command may stand behind what it prints");
        let mut cmd = line_command(text, self.dir, self.env, self.obey_file_rights);
        (self.tell)(&mut cmd);
        let start = Instant::now();
        if self.max_secs == 1 {
            std::thread::sleep(Duration::from_secs(21));
        }
        let program = cmd.get_program().to_string_lossy().into_owned();
        let step = Step {
            // clock: matter — the last net of a line, 3 hours or what the caller gave: a job of CI ends before it, and a silent line is found by the judge of its record
            limit: Some(Duration::from_secs(self.max_secs)),
            ..Step::new(cmd, program, title, work)
        };
        let (code, how) = self.step(recorder, step, text);
        let secs = start.elapsed().as_secs_f64();
        note(out, &format!("ran: {text} ({how}, {secs:.1} s)"));
        note(out, "::endgroup::");
        (code, how)
    }

    fn step(&self, recorder: Option<&dyn Records>, step: Step, text: &str) -> (i32, String) {
        let mut told = false;
        // The flag says that a stop came, not which: the one a CI runner sends. It is handed on once.
        let mut stop = || (self.stop.load(Ordering::SeqCst) && !std::mem::replace(&mut told, true)).then_some(TERM);
        let plain = |step: Step, stop: Stop<'_>| {
            #[expect(clippy::disallowed_methods, reason = "a step of a CI job, whose log is its log")]
            launch::run(step, None, stop)
        };
        let ran = match recorder {
            None => plain(step, &mut stop),
            Some(recorder) => match recorder.run(step, &[text.to_string()], self.dir, &mut stop) {
                Err(NotRun::Unrecorded(step, why)) => {
                    launch::say(&format!("this step is not recorded: {why}"));
                    plain(*step, &mut stop)
                }
                ran => ran,
            },
        };
        match ran {
            Ok(e) => match (e.by, e.status) {
                (By::Stop(_), _) => cancelled(),
                (By::Judge(found), _) => (paddock_run::exit::HUNG, format!("hung: {}", found.text(true))),
                (By::Limit | By::Still, _) => self.over_limit(),
                (By::Itself, Some(s)) => ended(s),
                (By::Itself, None) => (1, "its exit status could not be read".into()),
            },
            Err(NotRun::NoStart(code, why)) => (code, format!("not started: {why}")),
            Err(NotRun::Unrecorded(_, why)) => (126, format!("not started: {why}")),
        }
    }

    fn over_limit(&self) -> (i32, String) {
        let text = format!("timed out after {} s; the line's process tree was ended", self.max_secs);
        (124, text)
    }
}

/// SIGTERM.
const TERM: i32 = 15;

fn ended(status: std::process::ExitStatus) -> (i32, String) {
    (status.code().unwrap_or(1), describe_status(status))
}

fn cancelled() -> (i32, String) {
    (130, "cancelled".into())
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod line_command_tests {
    use super::*;

    #[test]
    fn a_restricting_variable_in_the_map_reaches_the_built_command() {
        let mut env: HashMap<String, String> = HashMap::new();
        env.insert("PATH".into(), "/bin".into());
        env.insert("PADDOCK_DEV_DOWNLOAD".into(), "0".into());
        env.insert("CARGO_NET_OFFLINE".into(), "true".into());
        let cmd = line_command("echo hi", Path::new("."), &env, false);
        let got: Vec<(String, String)> = cmd
            .get_envs()
            .filter_map(|(k, v)| v.map(|v| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned())))
            .collect();
        for (k, v) in [("PADDOCK_DEV_DOWNLOAD", "0"), ("CARGO_NET_OFFLINE", "true")] {
            assert!(got.contains(&(k.to_string(), v.to_string())), "{k}: {got:?}");
        }
        // Not taken from the process, but pinned by the prompt policy (a line never lets rustup install a toolchain, ER-45).
        assert!(got.contains(&("RUSTUP_AUTO_INSTALL".to_string(), "0".to_string())), "{got:?}");
    }

    #[test]
    fn a_line_never_waits_on_standard_input_and_never_lets_rustup_install() {
        // The job's own environment says rustup may install: the policy still pins the ban (a caller opts in on the command).
        let mut env: HashMap<String, String> = HashMap::new();
        env.insert("RUSTUP_AUTO_INSTALL".into(), "1".into());
        let cmd = line_command("cat; echo done", Path::new("."), &env, false);
        let got: Vec<(String, String)> = cmd
            .get_envs()
            .filter_map(|(k, v)| v.map(|v| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned())))
            .collect();
        assert!(got.contains(&("RUSTUP_AUTO_INSTALL".to_string(), "0".to_string())), "{got:?}");
        // End of file at once: `cat` returns instead of waiting for this test's input.
        // Only the Unix run mutates the command, so the binding is mutable there alone (`-D warnings` on Windows, ci.yml 8495).
        #[cfg(unix)]
        {
            let mut cmd = cmd;
            let out = cmd.stdout(std::process::Stdio::piped()).output().expect("bash runs");
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "done");
        }
    }
}
