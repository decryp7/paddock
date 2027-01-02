//! The wrapper contract for third-party programs that a CI step runs (cargo, npm, curl, tar, sccache, apt-get, ...): the
//! programs we cannot rewrite get a thin wrapper instead (docs/plans/ci-in-rust.md, "The wrapper contract"; ER-27).
//!
//! A [`ToolCall`] is the exact command line, built by the caller from typed values (never a shell string), with:
//!
//! - the environment set for this program only ([`ToolCall::env`]): a secret reaches the one program that needs it, never the
//!   whole step;
//! - the values to mask ([`ToolCall::secret`]): every line this module prints (the command, the stderr tail) has them replaced
//!   by `***`;
//! - an end that a slow machine never meets: a program is ended when nothing of it moves (`paddock_proc::Limits::hang_guarded`), one that
//!   compiles or installs only after a longer silence ([`ToolCall::builds`]). A fixed time ([`ToolCall::timeout`]) is for a call whose time is
//!   the matter. The whole tree is ended (ADR 0033);
//! - one of three ways to treat its output ([`Output`]): captured (short programs; the tail is printed when it fails), streamed
//!   to the job log as it comes (long programs such as apt-get: the log holds every line), or written to a file (a program that
//!   leaves a daemon behind, such as `sccache --start-server`, whose server would hold a pipe open for its whole life).
//!
//! [`ToolCall::run`] logs one `run:` line before (the masked command line and the names, never the values, of the variables it
//! sets) and one `ran:` line after (how it ended: the exit code, with the NTSTATUS in hex on Windows, the signal on Unix, or why we
//! ended it; and the duration). The caller decides what a failure means and prints exactly one `::error::` line for it with
//! [`crate::log_text::error_line`]: the cause, then `Next step:`.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::log_text::describe_status;
use paddock_proc::{
    KEPT_ENV, Limits, Outcome, RunError, Sink, command, run_bounded_noting, run_bounded_with_input_noting, run_waited_noting,
};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Variables every program keeps besides `paddock_proc::KEPT_ENV`: what Windows programs need to start and find their own
/// files (PowerShell its modules). None of them holds a secret.
const WINDOWS_BASE: &[&str] = &[
    "SystemDrive",
    "ProgramData",
    "ProgramFiles",
    "ProgramFiles(x86)",
    "ProgramW6432",
    "CommonProgramFiles",
    "PATHEXT",
    "COMSPEC",
    "APPDATA",
    "LOCALAPPDATA",
    "PSModulePath",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
];

/// The proxy and certificate variables a program that reaches the network may need.
pub const NETWORK_ENV: &[&str] = &[
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "ALL_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "all_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "CURL_CA_BUNDLE",
];

/// How long nothing of a program that compiles or installs may move before it is ended: the `step_silence_min` of docs/runs.toml.
pub const BUILD_STALL: Duration = Duration::from_secs(30 * 60);

/// The limits of a program that compiles or installs: [`BUILD_STALL`], and no spin (a long link prints nothing): one that
/// only computes is ended after 60 minutes without output, reads or writes.
pub fn build_limits() -> Limits {
    Limits {
        spin: None,
        ..Limits::hang_guarded().stall(BUILD_STALL)
    }
}

/// How many lines of a failed program's error output are printed.
pub const TAIL_LINES: usize = 40;

/// What happens to the program's standard output and standard error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Output {
    /// Kept in memory (bounded); [`Ran::stdout`] and [`Ran::stderr`] hold them.
    Capture,
    /// Inherited: the job log shows them as they come.
    Stream,
    /// Both written to this file, which the caller reads afterwards ([`Ran::stderr`] holds its text).
    File(PathBuf),
}

/// Who is told the identity of a streamed or file run's program when it has started ([`ToolCall::on_start`]).
#[derive(Clone)]
struct StartNote(std::sync::Arc<dyn Fn(Option<paddock_proc::ProcessId>) + Send + Sync>);

impl std::fmt::Debug for StartNote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StartNote")
    }
}

/// One run of a third-party program.
#[derive(Debug, Clone)]
pub struct ToolCall {
    program: String,
    args: Vec<String>,
    env: Vec<(String, String)>,
    pass: Vec<String>,
    secrets: Vec<String>,
    limits: Limits,
    output: Output,
    cwd: Option<PathBuf>,
    unset: Vec<String>,
    cancel: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    held: Option<std::sync::Arc<crate::ci_host::phase::Held>>,
    started: Option<StartNote>,
    input: Option<Vec<u8>>,
    max_output: Option<usize>,
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ran {
    /// It exited with status 0.
    pub success: bool,
    /// Its exit code; `None` when a signal or we ended it.
    pub code: Option<i32>,
    /// How it ended, for a person: `exit 0`, `exit 3221225477 (0xC0000005)`, `signal 9`, `timed out after 60 s`,
    /// `ended, because it did not get on`.
    pub how: String,
    /// We ended it: its time was up, nothing of it moved, or nobody could see whether anything did.
    pub gave_up: bool,
    /// Standard output (captured runs only). After a good end it is all of it, or why it is not; after a bad one it is what there is, to show.
    pub stdout: Result<String, String>,
    /// Standard error (captured runs), or the file's text (file runs).
    pub stderr: String,
}

impl ToolCall {
    /// A call of `program` with the default limits: captured output, ended when nothing of it moves.
    pub fn new(program: impl Into<String>) -> ToolCall {
        let program: String = program.into();
        // Whatever a caller passes through, git never gets the variables that select a repository (crate::git_env).
        let unset = if program == "git" {
            crate::git_env::never_given().map(str::to_string).collect()
        } else {
            Vec::new()
        };
        ToolCall {
            program,
            args: Vec::new(),
            env: Vec::new(),
            pass: Vec::new(),
            secrets: Vec::new(),
            limits: Limits::hang_guarded(),
            output: Output::Capture,
            cwd: None,
            unset,
            cancel: None,
            held: None,
            started: None,
            input: None,
            max_output: None,
        }
    }

    /// Adds arguments.
    pub fn args<I: IntoIterator<Item = S>, S: Into<String>>(mut self, args: I) -> ToolCall {
        self.args.extend(args.into_iter().map(Into::into));
        self
    }

    /// Sets a variable for this program only.
    pub fn env(mut self, key: impl Into<String>, value: impl Into<String>) -> ToolCall {
        self.env.push((key.into(), value.into()));
        self
    }

    /// Variables of the caller's environment this program also gets, besides the base list and the restricting ones
    /// ([`paddock_env::RESTRICTING`], always): exact names, or a prefix ending
    /// in `*` (`SCCACHE_*`). Everything else (tokens above all) never reaches it.
    pub fn pass<I: IntoIterator<Item = S>, S: Into<String>>(mut self, names: I) -> ToolCall {
        self.pass.extend(names.into_iter().map(Into::into));
        self
    }

    /// A variable of the caller's environment this program never gets, though a passed name matches it (the build folder as
    /// `CARGO_TARGET_DIR`, which sccache hashes: [`crate::cargo_target`]).
    pub fn without(mut self, name: impl Into<String>) -> ToolCall {
        self.unset.push(name.into());
        self
    }

    /// A variable this call set itself is taken out again, and the caller's one is not passed either: the program never sees it.
    pub fn without_own(mut self, name: &str) -> ToolCall {
        self.env.retain(|(k, _)| k != name);
        self.unset.push(name.to_string());
        self
    }

    /// The child's environment: the base list and the passed names from `parent`, then the call's own variables.
    pub fn child_env(&self, parent: &HashMap<String, String>) -> Vec<(String, String)> {
        let keep = |k: &str| {
            KEPT_ENV.contains(&k)
                || paddock_env::restricting_names().any(|n| n == k)
                || WINDOWS_BASE.iter().any(|b| b.eq_ignore_ascii_case(k))
                || self.pass.iter().any(|p| match p.strip_suffix('*') {
                    Some(prefix) => k.starts_with(prefix),
                    None => p == k,
                })
        };
        let mut env: Vec<(String, String)> = parent
            .iter()
            .filter(|(k, _)| keep(k) && !self.unset.iter().any(|u| u == k.as_str()))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        env.sort();
        env.extend(self.env.iter().cloned());
        env
    }

    /// A value that is never printed (empty values are ignored).
    pub fn secret(mut self, value: impl Into<String>) -> ToolCall {
        let v = value.into();
        if !v.is_empty() {
            self.secrets.push(v);
        }
        self
    }

    /// Runs the program in this folder (default: the caller's).
    pub fn cwd(mut self, dir: impl Into<PathBuf>) -> ToolCall {
        self.cwd = Some(dir.into());
        self
    }

    /// Ends the program's whole tree when this flag is set (a Ctrl+C or SIGTERM of the caller); `how` is then `cancelled`. Only for
    /// [`Output::Stream`] and [`Output::File`] runs.
    pub fn cancel_on(mut self, flag: std::sync::Arc<std::sync::atomic::AtomicBool>) -> ToolCall {
        self.cancel = Some(flag);
        self
    }

    /// Tells `held` who this program is when it starts, so its caller can end it (captured runs only).
    pub fn held_by(mut self, held: std::sync::Arc<crate::ci_host::phase::Held>) -> ToolCall {
        self.held = Some(held);
        self
    }

    /// Tells `note` who the program is (pid and start time, rule 53) as soon as it has started, so a watcher can read its tree's CPU
    /// time and end it through `paddock_proc`. Only for [`Output::Stream`] and [`Output::File`] runs.
    pub fn on_start(mut self, note: std::sync::Arc<dyn Fn(Option<paddock_proc::ProcessId>) + Send + Sync>) -> ToolCall {
        self.started = Some(StartNote(note));
        self
    }

    /// Bytes written to the program's standard input, then closed (a captured run only): a list for a batch program
    /// (`git fetch --stdin`, `git cat-file --batch-check`) in one start.
    pub fn input(mut self, bytes: Vec<u8>) -> ToolCall {
        self.input = Some(bytes);
        self
    }

    /// The most bytes kept of each output stream (a captured run only); a program that writes more is ended and the run reports
    /// `stopped at the output cap`, never a cut answer (ER-33). Without it the program runs on past
    /// the default cap, and after a good end [`Ran::stdout`] is then the reason why it is not whole.
    pub fn max_output(mut self, bytes: usize) -> ToolCall {
        self.max_output = Some(bytes);
        self
    }

    /// Whether `arg` is one of the arguments given so far (a caller's own option, so a shared wrapper does not add a second).
    pub fn has_arg(&self, arg: &str) -> bool {
        self.args.iter().any(|a| a == arg)
    }

    /// Ends it after this time, however well it gets on: only where the time itself is the matter, with the reason beside the call.
    pub fn timeout(mut self, timeout: Duration) -> ToolCall {
        // clock: matter — the caller says why; C201 asks each one in shipped code of the tool
        self.limits = Limits::new(timeout);
        self
    }

    /// Ends it when nothing of it moves for this long (instead of `paddock_proc::STALL`).
    pub fn stall(mut self, quiet: Duration) -> ToolCall {
        self.limits = self.limits.stall(quiet);
        self
    }

    /// It compiles or installs ([`build_limits`]).
    pub fn builds(mut self) -> ToolCall {
        self.limits = build_limits();
        self
    }

    /// The treatment of its output.
    pub fn output(mut self, output: Output) -> ToolCall {
        self.output = output;
        self
    }

    /// The command line as it is logged: each argument quoted when it needs it, the secrets masked.
    pub fn display(&self) -> String {
        let mut line = quote(&self.program);
        for a in &self.args {
            line.push(' ');
            line.push_str(&quote(a));
        }
        mask(&line, &self.secrets)
    }

    /// Masks this call's secrets in `text`.
    pub fn masked(&self, text: &str) -> String {
        mask(text, &self.secrets)
    }

    /// Runs it with an environment built from `parent` ([`ToolCall::child_env`]), logging the `run:` and `ran:` lines to `log`.
    /// `Err` only when it could not be started (the message names the program and what to do); every way it ends after a start
    /// is an `Ok`.
    pub fn run(&self, parent: &HashMap<String, String>, log: &mut dyn Write) -> Result<Ran, String> {
        let names: Vec<&str> = self.env.iter().map(|(k, _)| k.as_str()).collect();
        let set = if names.is_empty() {
            String::new()
        } else {
            format!(" (sets {})", names.join(" "))
        };
        paddock_cli::note(log, &format!("run: {}{set}", self.display()));
        let started = Instant::now();
        let ran = match &self.output {
            Output::Capture => self.run_captured(parent),
            Output::Stream => self.run_to(self.command(parent), Sink::Inherit, None),
            Output::File(p) => self.run_to(self.command(parent), Sink::File(p.clone()), Some(p)),
        }
        .map_err(|e| self.masked(&e))?;
        paddock_cli::note(
            log,
            &format!("ran: {} ({}, {:.1} s)", self.program, ran.how, started.elapsed().as_secs_f64()),
        );
        Ok(Ran {
            stdout: ran.stdout.as_ref().map(|t| self.masked(t)).map_err(String::clone),
            stderr: self.masked(&ran.stderr),
            ..ran
        })
    }

    /// The program with its arguments, folder and environment ([`ToolCall::child_env`]), for a caller that starts it another way.
    #[cfg_attr(test, track_caller)]
    pub fn command(&self, parent: &HashMap<String, String>) -> std::process::Command {
        let mut cmd = command(&self.program);
        if self.program == "git" {
            #[cfg(test)]
            crate::git_played::refuse_a_way_past();
            cmd.args(crate::git_env::plain_args());
        }
        cmd.args(&self.args);
        // The one clearing function, over the caller's map: it passes the restricting variables (ER-47); the listed ones follow.
        paddock_env::clear_env_from(&mut cmd, &[], |k| parent.get(k).map(std::ffi::OsString::from));
        if let Some(dir) = &self.cwd {
            cmd.current_dir(dir);
        }
        if self.program == "git" {
            cmd.envs(crate::git_env::NEVER_WAITS);
        }
        for (k, v) in self.child_env(parent) {
            cmd.env(k, v);
        }
        cmd
    }

    /// The command line.
    pub fn argv(&self) -> paddock_run::safe::Argv {
        paddock_run::safe::Argv::new(std::iter::once(&self.program).chain(&self.args).cloned())
    }

    /// The same call of another command line.
    pub fn with_argv(mut self, words: &[String]) -> ToolCall {
        if let Some((program, args)) = words.split_first() {
            self.program.clone_from(program);
            self.args = args.to_vec();
        }
        self
    }

    fn not_started(&self, e: RunError) -> String {
        match e {
            RunError::NotFound(_) => format!("{} is not installed on this runner (or not on PATH).", self.program),
            other => other.to_string(),
        }
    }

    /// How it ended, when we ended it; `not_known` says that nobody could see it.
    fn given_up(&self, not_known: Option<&str>) -> String {
        match not_known {
            Some(why) => why.to_string(),
            None if self.limits.timeout < Duration::MAX => format!("timed out after {} s", self.limits.timeout.as_secs()),
            None => "ended, because it did not get on".to_string(),
        }
    }

    fn run_captured(&self, parent: &HashMap<String, String>) -> Result<Ran, String> {
        let _runs = self.held.as_ref().map(|h| h.runs());
        let note = |id: Option<paddock_proc::ProcessId>| {
            if let Some(h) = &self.held {
                h.note(id);
            }
        };
        let limits = match self.max_output {
            Some(n) => self.limits.max_output(n).stop_on_cap(),
            None => self.limits,
        };
        let out = match &self.input {
            input if self.program == "git" => crate::git_env::run(|| self.command(parent), input.clone(), limits, &note),
            Some(bytes) => run_bounded_with_input_noting(self.command(parent), bytes.clone(), limits, &note),
            None => run_bounded_noting(self.command(parent), limits, &note),
        }
        .map_err(|e| self.not_started(e))?;
        // Windows ends a program with an exit code, so its end and its text would look like its own.
        if self.held.as_ref().is_some_and(|h| h.given_up()) {
            return Err(format!("{} was ended, because the phase it belongs to was given up", self.program));
        }
        if let (Some(h), Outcome::TimedOut) = (&self.held, &out.outcome) {
            h.note_hung();
        }
        let code = match out.outcome {
            Outcome::Exited(s) => s.code(),
            _ => None,
        };
        let (success, how) = match out.outcome {
            Outcome::Exited(s) => (s.success(), describe_status(s)),
            Outcome::TimedOut => (false, self.given_up(out.not_known())),
            Outcome::OutputCap => (false, "stopped at the output cap".to_string()),
        };
        Ok(Ran {
            success,
            code,
            how,
            gave_up: out.outcome == Outcome::TimedOut,
            stdout: out.printed().map_err(|cut| cut.to_string()),
            // `how` says the end.
            stderr: out.stderr().last_words(),
        })
    }

    /// Streamed or file output, through `paddock_proc::run_waited` (within the call's limits, the whole tree ended).
    fn run_to(&self, cmd: std::process::Command, sink: Sink, file: Option<&PathBuf>) -> Result<Ran, String> {
        debug_assert!(
            self.held.is_none(),
            "held_by is for captured runs: a streamed or file run is ended through cancel_on"
        );
        let idle = std::sync::atomic::AtomicBool::new(false);
        let flag: &std::sync::atomic::AtomicBool = self.cancel.as_deref().unwrap_or(&idle);
        let noted = |id: Option<paddock_proc::ProcessId>| {
            if let Some(n) = &self.started {
                (n.0)(id);
            }
        };
        let waited = run_waited_noting(cmd, self.limits, sink, flag, &noted).map_err(|e| self.not_started(e))?;
        let text = file.map(|p| tail_or_why(p, FILE_TAIL_BYTES)).unwrap_or_default();
        let code = match waited.outcome {
            Outcome::Exited(s) => s.code(),
            _ => None,
        };
        let (success, how) = match waited.outcome {
            Outcome::Exited(s) => (s.success(), describe_status(s)),
            Outcome::TimedOut if waited.cancelled => (false, "cancelled".to_string()),
            Outcome::TimedOut => (false, self.given_up(waited.not_known.as_deref())),
            Outcome::OutputCap => (false, "stopped at the output cap".to_string()),
        };
        Ok(Ran {
            success,
            code,
            how,
            gave_up: waited.outcome == Outcome::TimedOut && !waited.cancelled,
            stdout: Ok(String::new()),
            stderr: text,
        })
    }
}

/// The most of a run's output file that is read back: its end, where a failure says what happened. A cargo build can write
/// hundreds of megabytes; the whole file stays on disk for a person.
pub const FILE_TAIL_BYTES: u64 = 256 * 1024;

/// How many of its last non-blank standard-error lines [`probe_failure`] shows.
pub const PROBE_TAIL_LINES: usize = 4;

/// The one line for a probe that gave no answer (ER-27): `<what> failed (<how it ended>)`, then `: ` and its last
/// [`PROBE_TAIL_LINES`] non-blank standard-error lines joined by spaces when it wrote any; `<what> could not start: <why>` when it did
/// not run. `None` when it succeeded. `conformance/ci/boot-volume.sh`'s `probe` prints the same words for an exit or a signal.
pub fn probe_failure(what: &str, ran: &Result<Ran, String>) -> Option<String> {
    match ran {
        Ok(r) if r.success => None,
        Ok(r) => {
            let lines: Vec<&str> = r.stderr.lines().filter(|l| !l.trim().is_empty()).collect();
            let tail = lines[lines.len().saturating_sub(PROBE_TAIL_LINES)..].join(" ");
            Some(if tail.is_empty() {
                format!("{what} failed ({})", r.how)
            } else {
                format!("{what} failed ({}): {tail}", r.how)
            })
        }
        Err(e) => Some(format!("{what} could not start: {e}")),
    }
}

/// The last `max` bytes of the file at `path` (all of it when it is shorter; lossy UTF-8). The
/// first line of a cut text is dropped, as it may start mid-line.
///
/// # Errors
/// The file is not there or can't be read, which is not the same as an empty one.
pub fn read_tail(path: &Path, max: u64) -> std::io::Result<String> {
    use std::io::{Read, Seek, SeekFrom};
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    let cut = len > max;
    if cut {
        f.seek(SeekFrom::Start(len - max))?;
    }
    let mut bytes = Vec::new();
    f.take(max).read_to_end(&mut bytes)?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    Ok(if cut {
        text.split_once('\n').map_or(String::new(), |(_, rest)| rest.to_string())
    } else {
        text
    })
}

/// [`read_tail`] for a person who looks for the cause of a failure: when the file cannot be read, that stands in its place.
pub fn tail_or_why(path: &Path, max: u64) -> String {
    read_tail(path, max).unwrap_or_else(|e| format!("(what it wrote is not known: {} cannot be read: {e})\n", path.display()))
}

/// How many `::error` lines before the last `n` lines [`tail`] keeps.
const KEPT_ERRORS: usize = 10;

/// The last `n` lines of `text`, each indented, or nothing. A line that starts with `::error` and falls before them is kept too (the
/// last [`KEPT_ERRORS`] of them, in order, before the window): it names the cause, and a summary printed after it must not push it
/// out (ER-27; C100's finding was cut off by its own table).
pub fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let from = lines.len().saturating_sub(n);
    let mut earlier: Vec<&str> = lines[..from].iter().copied().filter(|l| l.starts_with("::error")).collect();
    earlier.drain(..earlier.len().saturating_sub(KEPT_ERRORS));
    let mut out = String::new();
    for l in earlier.into_iter().chain(lines[from..].iter().copied()) {
        out.push_str(&format!("  {l}\n"));
    }
    out
}

/// `text` with every secret replaced by `***` (longest first, so a secret that contains another is masked whole).
pub fn mask(text: &str, secrets: &[String]) -> String {
    let mut sorted: Vec<&String> = secrets.iter().filter(|s| !s.is_empty()).collect();
    sorted.sort_by_key(|s| std::cmp::Reverse(s.len()));
    let mut out = text.to_string();
    for s in sorted {
        out = out.replace(s.as_str(), "***");
    }
    out
}

/// `arg` as one `sh` word: as it is when plain, else in single quotes with a `'` written `'\''`.
pub fn quote(arg: &str) -> String {
    let plain = !arg.is_empty()
        && arg
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_./:=,+@%".contains(c) || (c == '\\' && cfg!(windows)));
    if plain {
        arg.to_string()
    } else {
        format!("'{}'", arg.replace('\'', r"'\''"))
    }
}

#[cfg(test)]
mod tests {
    /// A program whose phase was given up gives no answer, whatever its exit code.
    #[test]
    fn a_program_of_a_phase_that_was_given_up_gives_no_answer() {
        let held = std::sync::Arc::new(crate::ci_host::phase::Held::default());
        let (program, args) = if cfg!(windows) {
            ("cmd", ["/c", "exit 0"])
        } else {
            ("sh", ["-c", "exit 0"])
        };
        let call = super::ToolCall::new(program).args(args).held_by(held.clone());
        let env = crate::process_env::vars().collect();
        assert!(call.run(&env, &mut Vec::new()).unwrap().success);
        held.end_all(&mut |_| {});
        let why = call.run(&env, &mut Vec::new()).unwrap_err();
        assert!(why.contains("given up"), "{why}");
    }

    #[test]
    fn a_file_that_cannot_be_read_says_so_where_its_text_would_stand() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("out.log");
        let said = super::tail_or_why(&file, 100);
        assert!(said.contains("is not known") && said.contains("out.log"), "{said}");
        std::fs::write(&file, "").unwrap();
        assert_eq!(super::tail_or_why(&file, 100), "", "an empty one is empty");
    }

    /// The caller reads the file through its path, and it can be gone by then.
    #[cfg(unix)]
    #[test]
    fn a_run_whose_output_file_is_gone_does_not_look_silent() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("out.log");
        let moves = format!("echo a finding; mv '{0}' '{0}.gone'; exit 3", file.display());
        let call = super::ToolCall::new("sh").args(["-c", &moves]).output(super::Output::File(file));
        let ran = call.run(&crate::process_env::vars().collect(), &mut Vec::new()).unwrap();
        assert!(!ran.success && ran.stderr.contains("what it wrote is not known"), "{}", ran.stderr);
    }

    #[test]
    fn a_failed_probe_is_one_line_with_how_it_ended_and_its_last_words() {
        use super::{Ran, probe_failure};
        let ran = |success: bool, how: &str, stderr: &str| -> Result<Ran, String> {
            Ok(Ran {
                success,
                code: None,
                how: how.into(),
                gave_up: false,
                stdout: Ok("ignored".into()),
                stderr: stderr.into(),
            })
        };
        assert_eq!(probe_failure("df -P /x", &ran(true, "exit 0", "a warning")), None);
        assert_eq!(
            probe_failure("df -P /x", &ran(false, "exit 1", "")).as_deref(),
            Some("df -P /x failed (exit 1)")
        );
        assert_eq!(
            probe_failure("df -P /x", &ran(false, "signal 9", "1\n\n2\n3\n  \n4\n5\n")).as_deref(),
            Some("df -P /x failed (signal 9): 2 3 4 5")
        );
        assert_eq!(
            probe_failure("df -P /x", &Err("df is not installed".into())).as_deref(),
            Some("df -P /x could not start: df is not installed")
        );
    }

    #[test]
    fn only_the_end_of_a_big_output_file_is_read_back() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("out.log");
        let mut text = String::new();
        for i in 0..2000 {
            text.push_str(&format!("line {i:05}\n"));
        }
        std::fs::write(&f, &text).unwrap();
        let tail = super::read_tail(&f, 100).unwrap();
        assert!(tail.len() <= 100 && tail.ends_with("line 01999\n"), "{tail:?}");
        assert!(tail.starts_with("line "), "the cut first line is dropped: {tail:?}");
        assert_eq!(super::read_tail(&f, 1 << 20).unwrap(), text, "a short file is read whole");
        std::fs::write(d.path().join("empty"), "").unwrap();
        assert_eq!(super::tail_or_why(&d.path().join("empty"), 100), "");
        for not_read in [d.path().join("missing"), d.path().to_path_buf()] {
            assert!(super::read_tail(&not_read, 100).is_err());
            let said = super::tail_or_why(&not_read, 100);
            assert!(
                said.contains("is not known") && said.contains(&*not_read.to_string_lossy()),
                "{said}"
            );
        }
    }

    use super::*;

    #[test]
    fn the_logged_command_line_quotes_what_needs_it_and_masks_secrets() {
        let call = ToolCall::new("curl")
            .args(["-fsSL", "-o", "/tmp/a b", "https://u:pw@h/x"])
            .secret("pw")
            .secret("");
        assert_eq!(call.display(), "curl -fsSL -o '/tmp/a b' https://u:***@h/x");
        assert_eq!(mask("ab abc", &["abc".into(), "ab".into()]), "*** ***");
    }

    #[test]
    fn the_tail_is_the_last_lines_indented() {
        assert_eq!(tail("a\nb\nc\n", 2), "  b\n  c\n");
        assert_eq!(tail("", 5), "");
    }

    #[test]
    fn an_error_line_before_the_window_is_kept_and_the_others_are_not() {
        let text = "noise\n::error::first\nmore\n::error::second\n1\n2\n3\n";
        assert_eq!(tail(text, 2), "  ::error::first\n  ::error::second\n  2\n  3\n");
        assert_eq!(tail("::error::a\nb\n", 5), "  ::error::a\n  b\n", "inside the window: once");
        let many: String = (0..30).map(|i| format!("::error::e{i}\n")).chain(["tail\n".to_string()]).collect();
        let t = tail(&many, 1);
        assert_eq!(t.lines().count(), 1 + KEPT_ERRORS + 1 - 1, "{t}");
        assert!(t.contains("::error::e29") && !t.contains("::error::e5\n"), "{t}");
    }

    fn parent(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn a_child_gets_the_base_list_and_what_the_call_passes_never_an_unlisted_token() {
        let env = parent(&[
            ("PATH", "/bin"),
            ("HOME", "/h"),
            ("PADDOCK_DEV_TOKEN", "t1"),
            ("GITHUB_TOKEN", "t2"),
            ("SCCACHE_DIR", "/s"),
            ("CARGO_HOME", "/c"),
            ("HTTPS_PROXY", "p"),
            ("ProgramData", "C:/pd"),
        ]);
        let call = ToolCall::new("x").pass(["SCCACHE_*", "CARGO_*"]).env("SCCACHE_SERVER_PORT", "4227");
        let names: Vec<String> = call.child_env(&env).into_iter().map(|(k, _)| k).collect();
        assert_eq!(
            names,
            ["CARGO_HOME", "HOME", "PATH", "ProgramData", "SCCACHE_DIR", "SCCACHE_SERVER_PORT"]
        );
        let curl: Vec<String> = ToolCall::new("curl")
            .pass(NETWORK_ENV.iter().copied())
            .child_env(&env)
            .into_iter()
            .map(|(k, _)| k)
            .collect();
        assert!(
            curl.contains(&"HTTPS_PROXY".to_string()) && !curl.iter().any(|k| k.ends_with("_TOKEN")),
            "{curl:?}"
        );
    }

    /// ER-47: the restricting variables of the caller (a download ban, an install ban, an offline switch) reach every program, listed
    /// or not, with the value the caller has (a production tool inherits as it is, a loosening value too). The positive control: an
    /// unlisted variable of another name does not.
    #[test]
    fn a_child_keeps_the_restricting_variables_the_caller_has_without_a_pass() {
        for value in ["restricting", "loosen"] {
            let mut pairs = vec![
                ("PATH".to_string(), "/bin".to_string()),
                ("PADDOCK_DEV_TOKEN".to_string(), "t".to_string()),
            ];
            pairs.extend(paddock_env::RESTRICTING.iter().map(|r| {
                (
                    r.name.to_string(),
                    if value == "restricting" { r.pinned() } else { value }.to_string(),
                )
            }));
            let refs: Vec<(&str, &str)> = pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            let env = parent(&refs);
            let got = ToolCall::new("x").child_env(&env);
            for r in paddock_env::RESTRICTING {
                let want = env[r.name].clone();
                assert!(
                    got.contains(&(r.name.to_string(), want)),
                    "{} ({value}) was stripped: {got:?}",
                    r.name
                );
            }
            assert!(!got.iter().any(|(n, _)| n == "PADDOCK_DEV_TOKEN"), "{got:?}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn an_unlisted_token_does_not_reach_the_program() {
        let env = parent(&[("PATH", "/usr/bin:/bin"), ("PADDOCK_DEV_TOKEN", "hunter2"), ("SCCACHE_DIR", "/s")]);
        let ran = ToolCall::new("sh")
            .args(["-c", "env"])
            .pass(["SCCACHE_*"])
            .run(&env, &mut Vec::new())
            .unwrap();
        assert!(ran.success);
        let printed = ran.stdout.as_deref().unwrap();
        assert!(printed.contains("SCCACHE_DIR=/s"), "{}", printed);
        assert!(
            !printed.contains("PADDOCK_DEV_TOKEN") && !printed.contains("hunter2"),
            "{}",
            printed
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_run_reports_how_it_ended_and_what_it_wrote() {
        let mut log = Vec::new();
        let ran = ToolCall::new("sh")
            .args(["-c", "echo out; echo err-$SECRET >&2; exit 3"])
            .env("SECRET", "hunter2")
            .secret("hunter2")
            .run(&parent(&[("PATH", "/usr/bin:/bin")]), &mut log)
            .unwrap();
        assert!(!ran.success);
        assert_eq!(ran.how, "exit 3");
        assert_eq!(ran.stdout.as_deref(), Ok("out\n"));
        assert_eq!(ran.stderr, "err-***\n", "a secret in the output is masked too");
        let log = String::from_utf8(log).unwrap();
        assert!(log.contains("(sets SECRET)") && !log.contains("hunter2"), "{log}");
        assert!(log.contains("ran: sh (exit 3, "), "{log}");
    }

    #[test]
    fn a_build_may_be_silent_as_long_as_the_settings_of_the_repository_say() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let settings = crate::run_settings::Settings::read(&root).unwrap();
        assert_eq!(BUILD_STALL, settings.step_silence);
    }

    /// Without a time of its own, a call that does nothing is ended as one that did not get on, captured and streamed alike.
    #[cfg(unix)]
    #[test]
    fn a_call_that_does_nothing_is_ended_without_a_time_of_its_own() {
        let dir = tempfile::tempdir().unwrap();
        let env = parent(&[("PATH", "/usr/bin:/bin")]);
        for output in [Output::Capture, Output::File(dir.path().join("out.txt"))] {
            let call = ToolCall::new("sleep").args(["50"]).stall(Duration::from_secs(1)).output(output);
            let ran = call.run(&env, &mut Vec::new()).unwrap();
            assert_eq!((ran.gave_up, ran.how.as_str()), (true, "ended, because it did not get on"));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_waited_run_is_bounded_ends_its_tree_and_a_file_run_keeps_its_output() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("out.txt");
        let report = dir.path().join("grandchild.identity");
        let env = parent(&[("PATH", "/usr/bin:/bin")]);
        let reported_in_time = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        // The grandchild reports its own identity (pid and start time) when it runs: after the run it is gone, and a bare pid of
        // an ended process reads the same as a failed look (rule 53).
        let call = ToolCall::new("sh")
            .args([
                "-c".to_string(),
                format!("echo started; {} & wait", crate::test_sleeper::shell_command()),
            ])
            .env(crate::test_sleeper::FILE_VAR, report.display().to_string())
            .timeout(Duration::from_millis(500))
            // The limit's clock starts after this hook returns (`run_waited_noting`): the run waits here for the grandchild (this
            // test binary, run again) to report, so the 500 ms is never spent on how fast the binary loads (the same race as
            // input_hash's test, run 9767). The wait is on the report, with a hang guard.
            .on_start({
                let (report, seen) = (report.clone(), std::sync::Arc::clone(&reported_in_time));
                std::sync::Arc::new(move |_| {
                    seen.store(
                        paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, || {
                            crate::test_sleeper::reported(&report).is_some()
                        }),
                        std::sync::atomic::Ordering::SeqCst,
                    );
                })
            })
            .output(Output::File(file));
        let ran = call.run(&env, &mut Vec::new()).unwrap();
        assert!(
            reported_in_time.load(std::sync::atomic::Ordering::SeqCst),
            "the grandchild never reported its identity, so the limit was not tested"
        );
        assert!(!ran.success);
        assert!(ran.gave_up && ran.how == "timed out after 0 s", "{}", ran.how);
        assert_eq!(ran.stderr, "started\n");
        let grandchild =
            crate::test_sleeper::reported(&report).expect("the grandchild reported its identity before the limit ended the run");
        paddock_testkit::wait_until_within("the grandchild to be gone", paddock_testkit::HANG_GUARD, || grandchild.has_ended());
        let missing = ToolCall::new("paddock-no-such-program")
            .output(Output::Stream)
            .run(&env, &mut Vec::new());
        assert!(missing.unwrap_err().contains("not installed"));
    }
}
