//! The `--self-test` every sidecar answers (rule 23, plan X34). CI starts each sidecar from the built app with this flag: it
//! must load (every library found, no `Different Team IDs`), run its checks, touch nothing of the user's and exit 0.
//!
//! ```text
//! // The first thing `main` does, before any state is opened:
//! fn early_exit() {
//!     if let Some(code) = paddock_proc::self_test::handle("my-worker", env!("CARGO_PKG_VERSION"), &[
//!         paddock_proc::self_test::Check::new("engine", || Ok(())),
//!     ]) {
//!         std::process::exit(code);
//!     }
//!     // ... the real program
//! }
//! ```
//!
//! The report is one line per check (`ok engine` / `FAIL engine: reason`) after a header line with the name and version.
//! A check that panics fails with its message instead of killing the report.

use std::io::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};

/// The flag that asks for the self-test (the first argument).
pub const FLAG: &str = "--self-test";

/// One thing the sidecar proves it can do (open its library, parse a built-in table). It must not touch user data.
pub struct Check {
    name: &'static str,
    run: Box<dyn Fn() -> Result<(), String> + Send + Sync>,
}

impl Check {
    /// A named check.
    pub fn new(
        name: &'static str,
        run: impl Fn() -> Result<(), String> + Send + Sync + 'static,
    ) -> Check {
        Check {
            name,
            run: Box::new(run),
        }
    }
}

/// Whether the arguments (without the program name) ask for the self-test.
pub fn requested<S: AsRef<str>>(args: &[S]) -> bool {
    args.first().is_some_and(|a| a.as_ref() == FLAG)
}

/// Runs the checks, writes the report to `out` and returns the exit code: 0 when every check passed and the whole report
/// could be written, 1 otherwise (a report that nobody got proves nothing). The
/// executable itself is always checked first (it can name its own path), so a sidecar with no checks of its own still
/// proves that it starts.
pub fn run(name: &str, version: &str, checks: &[Check], out: &mut dyn Write) -> i32 {
    let mut unwritten = None;
    let mut say = |line: String| {
        if let Err(e) = writeln!(out, "{line}") {
            unwritten.get_or_insert(e);
        }
    };
    say(format!("{name} {version} self-test"));
    let mut failed = 0;
    let own = Check::new("executable", || {
        std::env::current_exe()
            .map(|_| ())
            .map_err(|e| e.to_string())
    });
    for check in std::iter::once(&own).chain(checks) {
        let outcome = catch_unwind(AssertUnwindSafe(|| (check.run)()));
        match outcome {
            Ok(Ok(())) => say(format!("ok {}", check.name)),
            Ok(Err(reason)) => {
                failed += 1;
                say(format!("FAIL {}: {reason}", check.name));
            }
            Err(panic) => {
                failed += 1;
                let reason = panic
                    .downcast_ref::<&str>()
                    .map(|s| s.to_string())
                    .or_else(|| panic.downcast_ref::<String>().cloned())
                    .unwrap_or_else(|| "panicked".to_string());
                say(format!("FAIL {}: panicked: {reason}", check.name));
            }
        }
    }
    if let Some(e) = &unwritten {
        log::error!(
            "The report of the self-test could not be written, so it counts as failed: {e}"
        );
    }
    i32::from(failed > 0 || unwritten.is_some())
}

/// For `main`: when the process was started with the flag, runs the checks, prints the report to standard output and
/// returns the exit code; otherwise `None`.
pub fn handle(name: &str, version: &str, checks: &[Check]) -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    requested(&args).then(|| run(name, version, checks, &mut std::io::stdout()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Takes `room` bytes and then no more, as a full disk or a pipe that nobody reads.
    struct Full {
        room: usize,
    }

    impl Write for Full {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len() > self.room {
                return Err(std::io::Error::other("no room"));
            }
            self.room -= bytes.len();
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_report_that_cannot_be_written_is_no_pass() {
        let good = [Check::new("well", || Ok(()))];
        assert_eq!(run("side", "1", &good, &mut Vec::new()), 0);
        crate::testchild::log_lines();
        for room in [0, "side 1 self-test\n".len()] {
            assert_eq!(run("side", "1", &good, &mut Full { room }), 1, "{room}");
            let said = crate::testchild::log_lines().join("\n");
            assert!(said.contains("no room"), "{said}");
        }
    }
}
