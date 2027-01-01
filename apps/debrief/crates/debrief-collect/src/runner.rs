//! Running external tools (`wevtutil`, `reg`, `typeperf`, ...) behind a trait,
//! so the collection logic can be tested with a fake.

use paddock_proc::{Limits, Outcome, Output, RunError};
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
}

/// Largest stdout kept per command.
const MAX_STDOUT: usize = 256 << 20;

/// Runs real processes. At the end of the time the tool and everything it started are ended; that is also how long a program that a
/// tool left behind may go on holding the output.
pub struct SystemRunner;

impl CommandRunner for SystemRunner {
    fn run(&self, program: &str, args: &[String], timeout: Duration) -> Result<CommandOutput, CommandError> {
        let mut cmd = paddock_proc::command(program);
        cmd.args(args);
        // clock: matter — the caller's plan says how long a tool may take
        let out = paddock_proc::run_bounded(cmd, Limits::new(timeout).max_output(MAX_STDOUT)).map_err(|e| match e {
            RunError::NotFound(_) => CommandError::NotFound(program.into()),
            e => CommandError::Io(program.into(), e.to_string()),
        })?;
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
