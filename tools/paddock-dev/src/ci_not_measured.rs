//! The CI side of the not-measured channel (rule 109 and 113, ER-33, ER-22): nextest has no "not measured" state, so a test that calls
//! `paddock_testkit::not_measured!` passes in a CI step unless the step tells the test where to record itself and reads the file back.
//! This module is that one way, for every CI step that runs tests:
//!
//! 1. [`Channel::open`] makes the run's file empty and its folder present, and names it for the child in
//!    [`paddock_env::not_measured::VAR`];
//! 2. the child runs (the whole environment it was given, ER-47);
//! 3. [`Channel::verdict`] reads the file through the one reader, [`paddock_env::not_measured::read`]: a clean, present file is a run
//!    that measured everything it asked; a file with records or lines that cannot be read, a file that is gone (the step made it, so
//!    something removed it) and a file that cannot be read are [`Verdict::NotMeasured`];
//! 4. [`finish`] turns the child's exit code and the verdict into the step's: a pass with a not-measured verdict ends
//!    [`Exit::NotMeasured`] (6) with one `::error::` line (rule 113: shown as not measured, never green); a failure stays the child's
//!    own code (a failed test stays failed); a clean pass stays 0.
//!
//! Two callers: `dev ci not-measured [--file F] -- <command>` for a workflow step that runs nextest itself, and `dev ci run` for every
//! command line of a project's phase ([`crate::ci_run`]). A step whose later step needs the same file (the test-cache record step of
//! ci.yml) names it with `--file` and gives the later step `PADDOCK_NOT_MEASURED_FILE` with the same path; the file is then kept.
//! A caller that already named the variable (the push gate's own rows) is not overridden: it reads its own file.

use crate::log_text::error_line;
use clap::Args;
use paddock_cli::Exit;
use paddock_env::not_measured::{self, Read};
use paddock_proc::{Outcome, Sink, run_waited_cancellable};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

/// Arguments of `dev ci not-measured`.
#[derive(Args, Debug)]
pub struct NotMeasuredArgs {
    /// The not-measured file of the run. Given: it is emptied first and kept, so a later step (the test-cache record step) reads the
    /// same file through `PADDOCK_NOT_MEASURED_FILE`. Omitted: a file of the run's own in the temporary folder, removed afterwards.
    #[arg(long, value_name = "FILE")]
    pub file: Option<PathBuf>,
    /// The most seconds the command may run before its process tree is ended (a hang detector, ER-12, never a speed limit).
    #[arg(long, default_value_t = crate::ci_run::DEFAULT_MAX_SECS)]
    pub max_secs: u64,
    /// The command and its arguments, after `--` (a test runner: `cargo nextest run ...`, with any wrapper in front of cargo).
    #[arg(last = true, required = true, value_name = "COMMAND")]
    pub command: Vec<String>,
}

/// The folder a run's own file goes in: the job's temporary folder from `get` (`RUNNER_TEMP`, else `TMPDIR`, `TEMP`, `TMP`).
pub fn scratch_of(get: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    ["RUNNER_TEMP", "TMPDIR", "TEMP", "TMP"]
        .iter()
        .find_map(|k| get(k).filter(|v| !v.is_empty()))
        .map(PathBuf::from)
}

/// What the run's not-measured file says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The file is there, empty: every test looked.
    Measured,
    /// At least one test could not look, or the file cannot be trusted.
    NotMeasured {
        /// One plain line per test (`<package> <test>: <reason>`), printed before the annotation.
        detail: Vec<String>,
        /// The one `::error::` line: what was not measured, and the next step.
        error: String,
    },
}

/// The run's not-measured file: made before the command, read after it.
#[derive(Debug)]
pub struct Channel {
    file: PathBuf,
    /// The file is this run's own (removed by [`Channel::close`]); a file a caller named stays for the step that reads it later.
    owned: bool,
}

static SEQ: AtomicUsize = AtomicUsize::new(0);

impl Channel {
    /// Makes `file` (or, without one, a file of the run's own below `scratch`) empty, with its folder. The scratch folder is explicit,
    /// never a guess (clippy bans `std::env::temp_dir` here): callers pass [`scratch_of`] over their environment.
    ///
    /// # Errors
    /// The folder or the file cannot be made, or neither a file nor a scratch folder was given.
    pub fn open(file: Option<&Path>, scratch: Option<&Path>) -> std::io::Result<Channel> {
        let (file, owned) = match (file, scratch) {
            (Some(f), _) => (f.to_path_buf(), false),
            (None, Some(dir)) => (
                dir.join(format!(
                    "paddock-not-measured-{}-{}.jsonl",
                    std::process::id(),
                    SEQ.fetch_add(1, Ordering::SeqCst)
                )),
                true,
            ),
            (None, None) => {
                return Err(std::io::Error::other(
                    "no --file and no temporary folder in the environment (RUNNER_TEMP, TMPDIR, TEMP or TMP)",
                ));
            }
        };
        if let Some(dir) = file.parent().filter(|d| !d.as_os_str().is_empty()) {
            std::fs::create_dir_all(dir)?;
        }
        std::fs::write(&file, b"")?;
        Ok(Channel { file, owned })
    }

    /// The file the child records in.
    #[must_use]
    pub fn file(&self) -> &Path {
        &self.file
    }

    /// What the file says now. Read through the one reader ([`paddock_env::not_measured::read`]); that reader calls an absent file
    /// clean (no test wrote it), which is right for a gate that never made it, so presence is checked here first: this file was made
    /// empty before the run, and one that is gone was removed by something, so nothing is known (ER-33).
    #[must_use]
    pub fn verdict(&self) -> Verdict {
        let shown = self.file.display();
        match std::fs::metadata(&self.file) {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                return Verdict::NotMeasured {
                    detail: Vec::new(),
                    error: error_line(
                        &format!("not measured: the not-measured file {shown} is gone, so no test of the run can be said to have looked."),
                        "find what removed it (a test or step that cleans the temporary folder) and run the step again",
                    ),
                };
            }
            Err(e) => return unreadable(&shown.to_string(), &e),
        }
        match not_measured::read(&self.file) {
            Err(e) => unreadable(&shown.to_string(), &e),
            Ok(read) if read.is_clean() => Verdict::Measured,
            Ok(read) => from_read(&read),
        }
    }

    /// Removes the file when it is this run's own.
    pub fn close(self) {
        if self.owned {
            let _ = std::fs::remove_file(&self.file);
        }
    }
}

fn unreadable(file: &str, e: &std::io::Error) -> Verdict {
    Verdict::NotMeasured {
        detail: Vec::new(),
        error: error_line(
            &format!("not measured: the not-measured file {file} cannot be read ({e})."),
            "run the step again; a file that cannot be read is never a pass",
        ),
    }
}

fn from_read(read: &Read) -> Verdict {
    let mut detail: Vec<String> = Vec::new();
    let mut nexts: Vec<&str> = Vec::new();
    for r in &read.records {
        let who = if r.package.is_empty() {
            r.test.clone()
        } else {
            format!("{} {}", r.package, r.test)
        };
        let line = format!("  {who}: {}", r.reason);
        if !detail.contains(&line) {
            detail.push(line);
        }
        if !r.next.is_empty() && !nexts.contains(&r.next.as_str()) {
            nexts.push(&r.next);
        }
    }
    let next = if nexts.is_empty() {
        "make the machine able to look (each test's reason is above), then run the step again".to_string()
    } else {
        nexts.join("; ")
    };
    Verdict::NotMeasured {
        detail,
        error: format!("::error::{}. Next step: {next}", read.summary()),
    }
}

/// The step's exit code from the command's own `code` and the run's `verdict`, said to `out`: a clean pass is 0; a pass whose tests could
/// not all look is [`Exit::NotMeasured`] (6) after one `::error::` line (rule 113); a failure keeps its own code (a failed test stays
/// failed) and only notes the not-measured tests as a warning.
pub fn finish(code: i32, verdict: &Verdict, out: &mut dyn Write) -> i32 {
    let Verdict::NotMeasured { detail, error } = verdict else {
        return code;
    };
    for d in detail {
        let _ = writeln!(out, "{d}");
    }
    if code == 0 {
        let _ = writeln!(out, "{error}");
        Exit::NotMeasured as i32
    } else {
        let _ = writeln!(
            out,
            "{}",
            error.replacen("::error::", &format!("::warning::the run also failed (exit {code}); "), 1)
        );
        code
    }
}

/// `dev ci not-measured`: runs the command with the not-measured file named, then judges the file ([`finish`]).
pub fn run(a: &NotMeasuredArgs, out: &mut dyn Write, _err: &mut dyn Write) -> i32 {
    let stop = Arc::new(AtomicBool::new(false));
    crate::stop_signals::stop_on_signals(&stop);
    run_with(a, scratch_of(&|k| std::env::var(k).ok()).as_deref(), &stop, out)
}

/// [`run`] with the scratch folder and the stop flag given (tests).
pub fn run_with(a: &NotMeasuredArgs, scratch: Option<&Path>, stop: &Arc<AtomicBool>, out: &mut dyn Write) -> i32 {
    let channel = match Channel::open(a.file.as_deref(), scratch) {
        Ok(c) => c,
        Err(e) => {
            let _ = writeln!(
                out,
                "{}",
                error_line(
                    &format!(
                        "ci not-measured: the not-measured file cannot be made ({e}); the command was not started, so nothing is measured."
                    ),
                    "check the --file folder and the temporary folder, then run the step again"
                )
            );
            return Exit::NotMeasured as i32;
        }
    };
    let Some((program, rest)) = a.command.split_first() else {
        let _ = writeln!(
            out,
            "{}",
            error_line("ci not-measured: no command after `--`.", "pass the test command after `--`")
        );
        channel.close();
        return Exit::Usage as i32;
    };
    let mut cmd = paddock_proc::command(program);
    cmd.args(rest).env(not_measured::VAR, channel.file());
    let code = match run_waited_cancellable(cmd, Duration::from_secs(a.max_secs), Sink::Inherit, stop) {
        Ok((Outcome::Exited(s), _)) => s.code().unwrap_or(1),
        Ok((_, true)) => 130,
        Ok((_, false)) => {
            let _ = writeln!(
                out,
                "{}",
                error_line(
                    &format!(
                        "ci not-measured: `{program}` timed out after {} s; its process tree was ended.",
                        a.max_secs
                    ),
                    "find the hung test in the output above"
                )
            );
            124
        }
        Err(e) => {
            let _ = writeln!(
                out,
                "{}",
                error_line(
                    &format!("ci not-measured: `{program}` was not started: {e}."),
                    "check that the program is installed and on PATH"
                )
            );
            127
        }
    };
    let verdict = channel.verdict();
    channel.close();
    finish(code, &verdict, out)
}

#[cfg(test)]
mod tests;
