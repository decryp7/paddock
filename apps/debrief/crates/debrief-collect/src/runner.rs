//! Running external tools (`wevtutil`, `reg`, `typeperf`, ...) behind a trait,
//! so the collection logic can be tested with a fake.

use paddock_proc::{Limits, Outcome, Output, RunError};
use std::sync::mpsc;
use std::time::Duration;
use thiserror::Error;

/// Captured output of a finished process.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CommandOutput {
    /// `None` when the process was ended by a signal.
    pub exit_code: Option<i32>,
    /// What there is of its output; when that is not known to be all, its last line says so. Whoever decides on it takes [`CommandOutput::all`].
    pub stdout: Vec<u8>,
    /// Why `stdout` is not known to be all of it; `None` when it is.
    pub cut: Option<String>,
    pub stderr: String,
}

impl CommandOutput {
    pub fn success(&self) -> bool {
        self.exit_code == Some(0)
    }

    /// All of its output, or an error when a part is or could be missing.
    pub fn all(&self) -> Result<&[u8], CommandError> {
        match &self.cut {
            Some(why) => Err(CommandError::Cut(why.clone())),
            None => Ok(&self.stdout),
        }
    }
}

#[derive(Debug, Error, PartialEq)]
pub enum CommandError {
    #[error("{0} was not found on this machine")]
    NotFound(String),
    #[error("{0} did not finish within {1} s and was stopped")]
    TimedOut(String, u64),
    #[error("{0} was stopped, because the collection was cancelled")]
    Cancelled(String),
    #[error("could not run {0}: {1}")]
    Io(String, String),
    /// Why its output is not whole, in words that name the program.
    #[error("{0}")]
    Cut(String),
}

/// Contract: runs `program` with `args` (no shell), waits at most `timeout`,
/// and returns its output or a typed error. Never panics.
pub trait CommandRunner {
    fn run(&self, program: &str, args: &[String], timeout: Duration) -> Result<CommandOutput, CommandError>;

    /// [`CommandRunner::run`] that stops the program once `cancelled` says so. A runner that can't do that waits for its end.
    fn run_until(
        &self,
        program: &str,
        args: &[String],
        timeout: Duration,
        _cancelled: &dyn Fn() -> bool,
    ) -> Result<CommandOutput, CommandError> {
        self.run(program, args, timeout)
    }
}

/// How often a running tool is looked at for its end and a Cancel.
const LOOK: Duration = Duration::from_millis(10);
/// Largest stdout kept per command.
const MAX_STDOUT: usize = 256 << 20;

/// Runs real processes. At the end of the time the tool and everything it started are ended; that is also how long a program that a
/// tool left behind may go on holding the output.
pub struct SystemRunner;

impl CommandRunner for SystemRunner {
    fn run(&self, program: &str, args: &[String], timeout: Duration) -> Result<CommandOutput, CommandError> {
        self.run_until(program, args, timeout, &|| false)
    }

    fn run_until(
        &self,
        program: &str,
        args: &[String],
        timeout: Duration,
        cancelled: &dyn Fn() -> bool,
    ) -> Result<CommandOutput, CommandError> {
        let mut cmd = paddock_proc::command(program);
        cmd.args(args);
        // clock: matter — the caller's plan says how long a tool may take
        let limits = Limits::new(timeout).max_output(MAX_STDOUT);
        let (started, process) = mpsc::channel();
        let (out, stopped) = std::thread::scope(|scope| {
            let run = scope.spawn(move || paddock_proc::run_bounded_noting(cmd, limits, &|id| paddock_env::nobody_waits(started.send(id))));
            let (mut tool, mut stopped) = (None, false);
            while !run.is_finished() {
                tool = process.try_recv().ok().flatten().or(tool);
                if let (false, true, Some(id)) = (stopped, cancelled(), tool) {
                    stopped = true;
                    let left = paddock_proc::kill_tree(id);
                    log::info!("{program} was stopped, because the collection was cancelled: {left:?}");
                }
                std::thread::park_timeout(LOOK);
            }
            (run.join(), stopped)
        });
        let out = out
            .map_err(|_| CommandError::Io(program.into(), "the run failed inside Debrief".into()))?
            .map_err(|e| match e {
                RunError::NotFound(_) => CommandError::NotFound(program.into()),
                e => CommandError::Io(program.into(), e.to_string()),
            })?;
        if stopped {
            return Err(CommandError::Cancelled(program.into()));
        }
        outcome_of(program, timeout, &out)
    }
}

fn outcome_of(program: &str, timeout: Duration, out: &Output) -> Result<CommandOutput, CommandError> {
    let Outcome::Exited(status) = out.outcome else {
        return Err(match out.not_known() {
            Some(why) => CommandError::Io(program.into(), format!("it {why}")),
            None => CommandError::TimedOut(program.into(), timeout.as_secs()),
        });
    };
    let (stdout, cut) = match out.stdout().bytes() {
        Ok(all) => (all.to_vec(), None),
        Err(why) => (out.stdout().shown().into_bytes(), Some(why.to_string())),
    };
    Ok(CommandOutput {
        exit_code: status.code(),
        stdout,
        cut,
        stderr: out.stderr().shown().trim().to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tool that runs for long ends with the Cancel.
    #[test]
    fn a_cancelled_tool_is_stopped() {
        let looks = std::cell::Cell::new(0);
        let cancelled = || {
            looks.set(looks.get() + 1);
            looks.get() > 3
        };
        let answer = SystemRunner.run_until(
            "sh",
            &["-c".into(), "exec sleep 600".into()],
            paddock_testkit::HANG_GUARD,
            &cancelled,
        );
        assert_eq!(answer, Err(CommandError::Cancelled("sh".into())));
    }

    /// Output that is missing a part, or may be: what there is of it is kept, and nobody takes it for the whole.
    #[test]
    fn output_that_may_not_be_whole_is_kept_but_is_no_answer() {
        let ran = |out: Output| outcome_of("tool", Duration::from_secs(9), &out);
        let ended = || Output::fake(Outcome::fake_exit(0), "kept\n", "");
        assert_eq!(ran(ended()).unwrap().all(), Ok(&b"kept\n"[..]));
        for (out, says) in [(ended().held(), "left behind"), (ended().cut_stdout(), "more than 4 bytes")] {
            let out = ran(out).unwrap();
            assert!(out.success() && out.stdout.starts_with(b"kept\n"), "{out:?}");
            assert!(matches!(out.all(), Err(CommandError::Cut(why)) if why.contains(says)), "{out:?}");
        }
        // Nobody knows whether it had stopped: that is not "it took too long and was stopped".
        let unknown = ran(ended().ended_unknown("nobody could look")).unwrap_err();
        assert!(
            matches!(&unknown, CommandError::Io(_, why) if why.contains("nobody could look")),
            "{unknown:?}"
        );
    }
}
