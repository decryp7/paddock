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
//!   with the job's whole environment, as the step's shell had it; so `$((..))`, pipes, `VAR=1 cmd` and `$E2E_INDEX` work;
//! - the first failing line ends the phase with its exit code, unless `--keep-going` (every line runs, the exit is 1).
//!
//! What it adds (ER-27, ER-32, ER-33): every line is logged with its duration and how it ended (`ran:`, with the NTSTATUS in hex for
//! a Windows crash code), a failure is one `::error::` line with the line, the folder and the next step, no line runs unbounded
//! (`--max-secs`, a line's whole process tree is ended at the limit through `paddock_proc`), a phase that does not exist is an error,
//! and a Ctrl+C or SIGTERM ends the running line's tree. The conformance project's `conformance` field becomes
//! `PADDOCK_CONFORMANCE_ARGS` (the JavaScript host's list) and `PADDOCK_CONFORMANCE_RUST_ARGS` (the Rust host's) for every line (the one copy of the check list). `E2E_INDEX` is derived from `E2E_SHARD` (`i/N`
//! gives `i`; empty without a shard), as the end-to-end step did, and the download credential of `./dev` (`PADDOCK_DEV_TOKEN`) is not passed on. `export` in one line does not carry to the next (each line is its own shell, as before). `--heavy` puts each line through the machine-wide slot (ER-24), as the pre-push gate does.

pub mod contract;
pub mod select;

use crate::log_text::{describe_status, error_line};
use clap::Args;
use paddock_ci_config::settings::{PADDOCK_CONFORMANCE_ARGS, PADDOCK_CONFORMANCE_RUST_ARGS, PADDOCK_DEV_TOKEN, PADDOCK_GATE_TARGET_DIR};
use paddock_proc::{Outcome, Sink, run_waited_cancellable};
use paddock_throttle::launch::{By, Ended, NotRun, Step, Stop};
use paddock_throttle::programs::{Title, Work};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// A line's limit when the caller sets none: well above the longest gate (the crates coverage run), well below a job's own limit.
pub const DEFAULT_MAX_SECS: u64 = 10_800;

/// `dev ci run`.
#[derive(Args, Debug)]
pub struct RunArgs {
    /// The project: an app under apps/, or crates, ui, conformance, tools, icons, eslint.
    pub project: String,
    /// The phase: a field of the project's paddock.ci.json that lists commands (prepare, checks, ui, ...).
    pub phase: String,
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
    /// Put every line through the machine-wide heavy slot (ER-24): `PADDOCK_THROTTLE`, else `throttle` on PATH.
    #[arg(long)]
    pub heavy: bool,
    /// What the lines are for, in the record of a job that keeps one: setup, compile, test, check, installer or other.
    #[arg(long, value_parser = work, default_value = "other")]
    pub kind: Work,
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
    start.ancestors().find(|d| d.join(".git").exists()).map(Path::to_path_buf)
}

/// `dev ci run`: a CI step's contract (plain lines, `::error::` on failure, the failing line's exit code).
pub fn run(args: &RunArgs, records: FindRecords<'_>, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let env: HashMap<String, String> = crate::process_env::vars().collect();
    let stop = Arc::new(AtomicBool::new(false));
    crate::stop_signals::stop_on_signals(&stop);
    run_with(args, &env, &stop, records, out, err)
}

/// [`run`] with the environment and the stop flag given (tests).
pub fn run_with(
    args: &RunArgs,
    env: &HashMap<String, String>,
    stop: &Arc<AtomicBool>,
    records: FindRecords<'_>,
    out: &mut dyn Write,
    _err: &mut dyn Write,
) -> i32 {
    let fail = |out: &mut dyn Write, cause: String, next: &str| {
        let _ = writeln!(
            out,
            "{}",
            error_line(&format!("ci run {} {}: {cause}", args.project, args.phase), next)
        );
        1
    };
    let Some(root) = args
        .root
        .clone()
        .or_else(|| std::env::current_dir().ok().and_then(|d| find_root(&d)))
    else {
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
    let mut lines = match contract::phase_lines(&contract, &args.project, &args.phase).and_then(|l| expand(&l)) {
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
                let _ = writeln!(
                    out,
                    "::notice::ci run {} {}: skipped, not run: this run's selection (the plan job's `selection` output: a smoke set or \
                     affected tests, ADR 0117) does not keep this phase; the run declares that it was not complete",
                    args.project, args.phase
                );
                return 0;
            }
            if !n.files.is_empty() {
                let (narrowed, kept) = select::narrow_lines(&lines, &n.files);
                let _ = writeln!(
                    out,
                    "::notice::ci run {} {}: only the affected test files run ({kept} test runner line(s) kept): {}",
                    args.project,
                    args.phase,
                    n.files.values().flatten().cloned().collect::<Vec<_>>().join(" ")
                );
                lines = narrowed;
            }
        }
        Ok(None) => {}
        Err(e) => {
            let _ = writeln!(out, "::warning::ci run {} {}: {e}; every line runs", args.project, args.phase);
        }
    }
    let mut child_env = job_env(env);
    if args.project == "conformance" && contract.get("conformance").is_some() {
        match contract::conformance_args(&contract) {
            Ok(a) => {
                child_env.insert(PADDOCK_CONFORMANCE_ARGS.name.into(), a[1..].join(" "));
            }
            Err(e) => return fail(out, e, "fix the `conformance` object in conformance/paddock.ci.json"),
        }
        match contract::conformance_rust_args(&contract) {
            Ok(a) => {
                child_env.insert(PADDOCK_CONFORMANCE_RUST_ARGS.name.into(), a.join(" "));
            }
            Err(e) => return fail(out, e, "fix the `conformance.rust` list in conformance/paddock.ci.json"),
        }
    }
    // The end-to-end step's index: `i` of a shard `i/N`, empty for a leg without one (the WebKit leg), so `bash -u` never meets it unset.
    let shard = env.get("E2E_SHARD").map(String::as_str).unwrap_or("");
    child_env.insert("E2E_INDEX".into(), shard.split('/').next().unwrap_or("").to_string());
    if args.list {
        print_lines(&lines, out);
        return 0;
    }
    let heavy = if args.heavy { throttle_prefix(env) } else { Vec::new() };
    if args.heavy && heavy.is_empty() {
        return fail(
            out,
            "--heavy asked for the machine-wide slot, but neither PADDOCK_THROTTLE nor `throttle` is available".into(),
            "install tools/throttle (`cargo install --path tools/throttle --locked`), or run without --heavy",
        );
    }
    let recorder = records(&|name| env.get(name).cloned(), &root);
    let job = Job {
        root: &root,
        env: &child_env,
        stop,
        recorder: recorder.as_deref(),
    };
    execute(args, &job, &lines, &heavy, out)
}

fn throttle_prefix(env: &HashMap<String, String>) -> Vec<String> {
    crate::throttle::throttle_prefix(env, &|p| crate::pathfind::on_path(env, p))
}

/// The lines, one per line with the folder each runs in (`--list`).
pub(crate) fn print_lines(lines: &[Line], out: &mut dyn Write) {
    for l in lines {
        let _ = match l {
            Line::Cd(dir) => writeln!(out, "cd {dir}"),
            Line::Cmd { text, cwd } => writeln!(out, "[{}] {text}", if cwd.is_empty() { "." } else { cwd }),
        };
    }
}

/// Runs the lines in order, each logged with its duration and end; the first failing line's exit code (`args.project` and `args.phase` name
/// the run in its messages).
pub(crate) fn execute(args: &RunArgs, job: &Job<'_>, lines: &[Line], heavy: &[String], out: &mut dyn Write) -> i32 {
    let Job { root, env, stop, recorder } = *job;
    let started = Instant::now();
    let (mut ran, mut failed, mut first_code) = (0usize, 0usize, 0i32);
    let count = lines.iter().filter(|l| matches!(l, Line::Cmd { .. })).count();
    for l in lines {
        let (text, cwd) = match l {
            Line::Cd(dir) => {
                let _ = writeln!(out, "+ cd {dir}");
                if !(crate::pathfind::exists_exact(root, dir) && root.join(dir).is_dir()) {
                    let cause = format!("ci run {} {}: command failed (exit 1): cd {dir}", args.project, args.phase);
                    let _ = writeln!(
                        out,
                        "{}",
                        error_line(&cause, "the folder is not in this checkout (a sparse checkout or a stale contract)")
                    );
                    return 1;
                }
                continue;
            }
            Line::Cmd { text, cwd } => (text, cwd),
        };
        if stop.load(Ordering::SeqCst) {
            let _ = writeln!(
                out,
                "{}",
                error_line(
                    &format!("ci run {} {}: cancelled before `{text}`", args.project, args.phase),
                    "re-run the job"
                )
            );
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
            heavy,
            max_secs: args.max_secs,
            stop,
        };
        let recorded = recorder.map(|r| (r, Title::given(Some(&title)), args.kind));
        let (code, how) = shell.run_line(&run_text, recorded, out);
        ran += 1;
        if code != 0 {
            failed += 1;
            if first_code == 0 {
                first_code = code;
            }
            let shown = if cwd.is_empty() { ".".to_string() } else { cwd.clone() };
            let cause = format!("command failed ({how}): {text} (in {shown})");
            let next = format!(
                "run `{text}` in {shown} to reproduce, or `./dev ci run {} {}`",
                args.project, args.phase
            );
            let _ = writeln!(out, "{}", error_line(&cause, &next));
            if !args.keep_going {
                return code;
            }
        }
    }
    let _ = writeln!(
        out,
        "ci run {} {}: {ran} command(s), {failed} failed, {:.1} s",
        args.project,
        args.phase,
        started.elapsed().as_secs_f64()
    );
    if failed == 0 { 0 } else { 1 }
}

/// The credentials a CI job has that its test and gate commands never get: the download credential of `./dev` itself, and the token the
/// runner puts into every step for its cache and artifacts (ER-54: no contract line uses either).
pub const JOB_ENV_DROPPED: [&str; 3] = [PADDOCK_DEV_TOKEN.name, "BUILD_INPUTS_TOKEN", "ACTIONS_RUNTIME_TOKEN"];

/// The environment CI gives a job's commands: the job's whole environment as the runner and the step's `env:` give it (the account,
/// HOME, TMPDIR, the toolchain, the job's settings), less [`JOB_ENV_DROPPED`]. The one definition: `ci run` runs every contract line
/// with it, and the member gate's test rows (`tests <ws>`) take it, less the secrets (`pre_push::exec`), instead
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

/// The command that runs one line: `bash -euo pipefail -c <text>` behind the heavy prefix, in `dir`, with the job's environment.
/// `env` is the whole environment; the one clearing function keeps its restricting variables as the job has them (ER-47) before
/// the rest is set.
fn line_command(text: &str, dir: &Path, env: &HashMap<String, String>, heavy: &[String]) -> std::process::Command {
    // A line that only probes for a tool is declared light (`crate::light`, decision 418): it does not queue behind a build.
    let mut argv: Vec<String> = crate::throttle::with_light(heavy, crate::light::is_light_line(text));
    argv.extend(["bash", "-euo", "pipefail", "-c", text].map(String::from));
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
    heavy: &'a [String],
    max_secs: u64,
    stop: &'a Arc<AtomicBool>,
}

impl Shell<'_> {
    /// Runs one line; the exit code (124 for the time limit, 130 cancelled, 126 or 127 not started) and how it ended. `recorded`: where its
    /// record goes, under which title and as what.
    fn run_line(&self, text: &str, recorded: Option<(&dyn Records, Title, Work)>, out: &mut dyn Write) -> (i32, String) {
        let _ = writeln!(out, "::group::{text}");
        let _ = out.flush();
        let (heavy, limit) = crate::throttle::run_time_only(self.heavy, Duration::from_secs(self.max_secs));
        let cmd = line_command(text, self.dir, self.env, &heavy);
        let start = Instant::now();
        let (code, how) = match recorded {
            Some((recorder, title, work)) => {
                let step = Step {
                    program: cmd.get_program().to_string_lossy().into_owned(),
                    command: cmd,
                    title,
                    work,
                    limit: Some(limit),
                };
                self.record_line(recorder, step, text)
            }
            None => self.plain_line(cmd, limit),
        };
        let secs = start.elapsed().as_secs_f64();
        let _ = writeln!(out, "ran: {text} ({how}, {secs:.1} s)");
        let _ = writeln!(out, "::endgroup::");
        (code, how)
    }

    fn plain_line(&self, cmd: std::process::Command, limit: Duration) -> (i32, String) {
        match run_waited_cancellable(cmd, limit, Sink::Inherit, self.stop) {
            Ok((Outcome::Exited(s), _)) => ended(s),
            Ok((_, true)) => cancelled(),
            Ok((_, false)) => self.over_limit(),
            Err(e) => (127, format!("not started: {e}")),
        }
    }

    fn record_line(&self, recorder: &dyn Records, step: Step, text: &str) -> (i32, String) {
        let limit = step.limit.unwrap_or(Duration::MAX);
        let mut told = false;
        // The flag says that a stop came, not which: the one a CI runner sends. It is handed on once.
        let mut stop = || (self.stop.load(Ordering::SeqCst) && !std::mem::replace(&mut told, true)).then_some(TERM);
        match recorder.run(step, &[text.to_string()], self.dir, &mut stop) {
            Ok(e) => match (e.by, e.status) {
                (By::Stop(_), _) => cancelled(),
                (By::Limit, _) => self.over_limit(),
                (By::Itself, Some(s)) => ended(s),
                (By::Itself, None) => (1, "its exit status could not be read".into()),
            },
            Err(NotRun::NoStart(code, why)) => (code, format!("not started: {why}")),
            Err(NotRun::Unrecorded(step, why)) => {
                paddock_throttle::launch::say(&format!("this step is not recorded: {why}"));
                self.plain_line(step.command, limit)
            }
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

    /// Decision 418: a probe line goes through the quick lane; a build line (the control) and a prefix that is not our `throttle` do not.
    #[test]
    fn a_probe_line_gets_the_light_flag_and_a_build_line_does_not() {
        let env: HashMap<String, String> = HashMap::new();
        let ours: Vec<String> = ["/t/throttle", "run", "pre-push", "--"].map(String::from).to_vec();
        let argv = |text: &str, heavy: &[String]| -> Vec<String> {
            let c = line_command(text, Path::new("."), &env, heavy);
            std::iter::once(c.get_program().to_string_lossy().into_owned())
                .chain(c.get_args().map(|a| a.to_string_lossy().into_owned()))
                .collect()
        };
        assert_eq!(
            argv("command -v cargo-about >/dev/null", &ours)[..4],
            ["/t/throttle", "run", "--light", "pre-push"]
        );
        assert!(
            !argv("cargo build", &ours).iter().any(|a| a == "--light"),
            "control: a build line queues as before"
        );
        assert!(
            !argv("command -v x", &[]).iter().any(|a| a == "--light"),
            "no throttle prefix, no flag"
        );
    }

    #[test]
    fn a_restricting_variable_in_the_map_reaches_the_built_command() {
        let mut env: HashMap<String, String> = HashMap::new();
        env.insert("PATH".into(), "/bin".into());
        env.insert("PADDOCK_DEV_DOWNLOAD".into(), "0".into());
        env.insert("CARGO_NET_OFFLINE".into(), "true".into());
        let cmd = line_command("echo hi", Path::new("."), &env, &[]);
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
        let cmd = line_command("cat; echo done", Path::new("."), &env, &[]);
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
