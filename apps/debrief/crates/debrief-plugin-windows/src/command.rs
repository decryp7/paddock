//! Running external tools (`relog`, `logman`) behind a small trait, so callers can be tested with a fake.

use paddock_proc::{Limits, Outcome, Output, RunError};
use std::io;
use std::time::Duration;

/// Default time allowed for one external command.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Debug, Clone, Default, PartialEq)]
pub struct CommandOutput {
    /// Exit code; `None` when the process was killed by a signal.
    pub code: Option<i32>,
    /// What it printed, to show to a person: when it is not known to be all of it, the last line says so.
    pub stdout: String,
    pub stderr: String,
}

impl CommandOutput {
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }
}

/// Runs a program to completion. Implementations must end it and what it started after `timeout` and
/// return an [`io::ErrorKind::TimedOut`] error.
pub trait CommandRunner: Send + Sync {
    fn run(&self, program: &str, args: &[String], timeout: Duration) -> io::Result<CommandOutput>;
}

/// Runs real processes. At the end of the time the program and everything it started are ended; that is also how long a program that it
/// left behind may go on holding the output.
pub struct SystemRunner;

impl CommandRunner for SystemRunner {
    fn run(&self, program: &str, args: &[String], timeout: Duration) -> io::Result<CommandOutput> {
        let mut cmd = paddock_proc::command(program);
        cmd.args(args);
        // clock: matter — the user's setting says how long the program may take
        let out = paddock_proc::run_bounded(cmd, Limits::new(timeout)).map_err(|e| match e {
            RunError::NotFound(_) => io::Error::new(io::ErrorKind::NotFound, e),
            RunError::PermissionDenied(_) => io::Error::new(io::ErrorKind::PermissionDenied, e),
            e => io::Error::other(e),
        })?;
        outcome_of(program, timeout, &out)
    }
}

fn outcome_of(program: &str, timeout: Duration, out: &Output) -> io::Result<CommandOutput> {
    let Outcome::Exited(status) = out.outcome else {
        let why = out.not_known().map_or(format!("did not finish within {timeout:?}"), str::to_owned);
        return Err(io::Error::new(io::ErrorKind::TimedOut, format!("{program} {why}")));
    };
    Ok(CommandOutput {
        code: status.code(),
        stdout: String::from_utf8_lossy(out.stdout().bytes().unwrap_or(
            b"kept
",
        ))
        .into_owned(),
        stderr: out.stderr().shown(),
    })
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use std::sync::Mutex;

    type Handler = Box<dyn Fn(&str, &[String]) -> io::Result<CommandOutput> + Send + Sync>;

    /// Records every call and answers with a closure.
    pub struct FakeRunner {
        pub calls: Mutex<Vec<String>>,
        handler: Handler,
    }

    impl FakeRunner {
        pub fn new(handler: impl Fn(&str, &[String]) -> io::Result<CommandOutput> + Send + Sync + 'static) -> Self {
            FakeRunner {
                calls: Mutex::new(Vec::new()),
                handler: Box::new(handler),
            }
        }

        pub fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl CommandRunner for FakeRunner {
        fn run(&self, program: &str, args: &[String], _timeout: Duration) -> io::Result<CommandOutput> {
            self.calls.lock().unwrap().push(format!("{program} {}", args.join(" ")));
            (self.handler)(program, args)
        }
    }

    impl CommandRunner for std::sync::Arc<FakeRunner> {
        fn run(&self, program: &str, args: &[String], timeout: Duration) -> io::Result<CommandOutput> {
            self.as_ref().run(program, args, timeout)
        }
    }

    pub fn ok(stdout: &str) -> io::Result<CommandOutput> {
        Ok(CommandOutput {
            code: Some(0),
            stdout: stdout.into(),
            stderr: String::new(),
        })
    }

    pub fn fail(code: i32, stdout: &str, stderr: &str) -> io::Result<CommandOutput> {
        Ok(CommandOutput {
            code: Some(code),
            stdout: stdout.into(),
            stderr: stderr.into(),
        })
    }
}

// The only test drives `sh`, so the module exists on Unix only.
#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn system_runner_captures_output_and_codes() {
        let sh = |script: &str, secs: u64| SystemRunner.run("sh", &["-c".into(), script.into()], Duration::from_secs(secs));
        let out = sh("echo hi; echo oops >&2; exit 3", 10).unwrap();
        assert_eq!((out.code, out.stdout.trim(), out.stderr.trim()), (Some(3), "hi", "oops"));
        assert!(!out.success());
        assert!(sh("true", 10).unwrap().success());
        let err = SystemRunner
            .run("sh", &["-c".into(), "sleep 5".into()], Duration::from_millis(100))
            .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::TimedOut);
        assert!(SystemRunner.run("/nonexistent/debrief-tool", &[], Duration::from_secs(1)).is_err());
    }

    /// Output that is missing a part, or may be, is shown with the remark that it is not all.
    #[test]
    fn output_that_may_not_be_whole_says_so() {
        let ended = || Output::fake(Outcome::fake_exit(0), "kept\n", "");
        let shown = |out: Output| outcome_of("tool", Duration::from_secs(9), &out).unwrap().stdout;
        assert_eq!(shown(ended()), "kept\n");
        for out in [ended().held(), ended().cut_stdout()] {
            let text = shown(out);
            assert!(text.starts_with("kept\n") && text.contains("not all of it"), "{text}");
        }
    }
}
