//! A CI job log line without the runner's timestamp and colours: the one reader for the planner's and the run readers' logs; and the
//! one writer of a whole log line ([`write_line`], [`eline`], [`oline`]); and the one wording of a failure
//! line ([`error_line`]) and of how a process ended ([`describe_status`], [`describe_code`]), which every layer prints.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use paddock_proc::{Outcome, Output};
use regex::Regex;
use std::io::Write;
use std::process::ExitStatus;
use std::sync::LazyLock;

fn re(pattern: &str) -> Regex {
    // The patterns are literals of this file.
    #[allow(clippy::expect_used)]
    Regex::new(pattern).expect("a valid pattern")
}

/// Any ANSI escape sequence (colours, cursor moves).
static ANSI: LazyLock<Regex> = LazyLock::new(|| re(r"\x1b\[[0-9;]*[A-Za-z]"));
/// The runner's `2026-11-09T10:24:37.4427582Z ` stamp.
static STAMP: LazyLock<Regex> = LazyLock::new(|| re(r"^\d{4}-\d\d-\d\dT[0-9:.]+Z ?"));

/// A log line without the runner's timestamp and colours.
pub fn plain(line: &str) -> String {
    let no_colour = ANSI.replace_all(line.trim_end_matches('\r'), "");
    STAMP.replace(&no_colour, "").to_string()
}

/// Writes `line` and its newline in one `write_all`, so a log line or a workflow command (`::notice::`, `::warning::`) arrives whole.
/// `eprintln!` writes the text and the newline as two writes on unbuffered standard error, and the runner, which merges standard
/// output and standard error chunk by chunk, put a line from standard output between them: ci.yml run 8976, plan job 48889 printed
/// `...nothing else is needed.::notice::inactive: ...`, so the notice was not a notice.
pub fn write_line(w: &mut dyn Write, line: &str) -> std::io::Result<()> {
    let mut whole = String::with_capacity(line.len() + 1);
    whole.push_str(line);
    whole.push('\n');
    w.write_all(whole.as_bytes())?;
    w.flush()
}

/// A whole line on standard error (a command's log). A write that fails (a closed pipe) is dropped: the log is not the answer.
pub fn eline(line: &str) {
    #[cfg(test)]
    SAID.with_borrow_mut(|said| said.push(line.to_string()));
    if write_line(&mut std::io::stderr().lock(), line).is_err() {}
}

#[cfg(test)]
thread_local! {
    /// The lines that this thread, one test, gave to [`eline`].
    static SAID: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// What `act` gives, and the lines that it said on this thread.
#[cfg(test)]
pub fn heard<T>(act: impl FnOnce() -> T) -> (T, String) {
    let before = SAID.with_borrow(Vec::len);
    let given = act();
    (given, SAID.with_borrow(|said| said[before..].join("\n")))
}

/// The answer of a look, or `None` after a warning that says what is not known now, and why. For a look without which the caller goes on in a
/// known way; one that decides whether something is deleted or lands gives its error back instead.
pub fn or_warn<T>(said: Result<T, impl std::fmt::Display>, not_known: &str) -> Option<T> {
    match said {
        Ok(answer) => Some(answer),
        Err(why) => {
            eline(&format!("::warning::{not_known}: {why}"));
            None
        }
    }
}

/// Adds `line` to the log `path`, whose folder is made first. Nothing is decided by that log, so a line that cannot be kept is only a warning.
pub fn keep(path: &std::path::Path, line: impl std::fmt::Display) {
    let kept = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| paddock_env::append_line(path, line));
    or_warn(kept, &format!("a line of {} is not kept", path.display()));
}

/// A whole line on standard output (a workflow command or an answer line).
pub fn oline(line: &str) {
    if write_line(&mut std::io::stdout().lock(), line).is_err() {}
}

/// `exit <n>` (with the NTSTATUS in hex for a Windows crash code) or `signal <n>`.
pub fn describe_status(s: ExitStatus) -> String {
    if let Some(code) = s.code() {
        return describe_code(code);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(sig) = s.signal() {
            return format!("signal {sig}");
        }
    }
    "ended without an exit code".to_string()
}

/// What a bounded program did, for the message of a failed call: how it ended, then what it wrote on both streams. A program that our own
/// limit or hang detector ended often wrote nothing, and `git commit` says "nothing to commit" on standard output: an error text alone
/// would be an empty reason.
pub fn describe_output(out: &Output) -> String {
    let how = match out.outcome {
        Outcome::Exited(s) => describe_status(s),
        Outcome::TimedOut | Outcome::OutputCap => out.unfinished().unwrap_or_default().to_string(),
    };
    format!(
        "{how}; stdout: {:?}; stderr: {:?}",
        out.stdout().last_words().trim_end(),
        out.stderr().last_words().trim_end()
    )
}

/// An exit code for a person: Windows reports a crash as an NTSTATUS (0xC0000005 is an access violation, 0xC0000409 a fast
/// fail), which reads as a huge or negative number in decimal.
pub fn describe_code(code: i32) -> String {
    let unsigned = code as u32;
    if unsigned >= 0xC000_0000 {
        format!("exit {unsigned} (0x{unsigned:08X}, an NTSTATUS crash code)")
    } else {
        format!("exit {code}")
    }
}

/// The one `::error::` line of a failure: the cause, then the next step.
pub fn error_line(cause: &str, next: &str) -> String {
    format!("::error::{cause} Next step: {next}")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Records each `write` call as one chunk, the unit in which the runner merges two streams.
    struct Calls(Vec<Vec<u8>>);
    impl Write for Calls {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            self.0.push(b.to_vec());
            Ok(b.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// Standard error's first chunk, then standard output's line, then the rest of standard error: the worst merge.
    fn merged(err: &[Vec<u8>], out: &[Vec<u8>]) -> String {
        let mut m = err[0].clone();
        m.extend(out.concat());
        m.extend(err[1..].concat());
        String::from_utf8_lossy(&m).into_owned()
    }

    #[test]
    fn a_program_ended_by_our_limit_has_a_reason_although_it_wrote_none() {
        use paddock_proc::{Limits, run_bounded};
        let dir = tempfile::tempdir().unwrap();
        let slow = paddock_testkit::StandIn::new(dir.path(), "slow")
            .sleeps(std::time::Duration::from_secs(40))
            .install()
            .unwrap();
        // clock: expires — the stand-in that sleeps longer than the limit
        let limit = std::time::Duration::from_millis(500);
        let out = run_bounded(paddock_proc::command(slow.program()), Limits::new(limit)).unwrap();
        assert_eq!(out.stderr().last_words(), "", "nothing of the program's own explains the failure");
        assert_eq!(
            describe_output(&out),
            "was ended, because it did not get on within its limits; stdout: \"\"; stderr: \"\""
        );
        let ends = paddock_testkit::StandIn::new(dir.path(), "ends")
            .stdout("nothing to commit")
            .exit(1)
            .install()
            .unwrap();
        let out = run_bounded(paddock_proc::command(ends.program()), Limits::hang_guarded()).unwrap();
        assert_eq!(describe_output(&out), "exit 1; stdout: \"nothing to commit\"; stderr: \"\"");
    }

    #[test]
    fn a_line_is_one_write_so_a_notice_from_the_other_stream_starts_its_own_line() {
        let warning = "::warning::the selection record of this plan was not saved (x); Next: fix the cause above; nothing else is needed.";
        let notice = "::notice::inactive: debrief, dyno";
        let (mut err, mut out) = (Calls(Vec::new()), Calls(Vec::new()));
        write_line(&mut err, warning).unwrap();
        write_line(&mut out, notice).unwrap();
        assert_eq!(err.0.len(), 1, "one write per line");
        let text = merged(&err.0, &out.0);
        assert!(text.lines().any(|l| l == notice) && text.lines().any(|l| l == warning), "{text}");
        // Positive control: the old form (`writeln!` on an unbuffered writer, what `eprintln!` does) splits the line in two writes, and
        // the notice is glued to the warning, as in run 8976.
        let mut old = Calls(Vec::new());
        writeln!(old, "{warning}").unwrap();
        assert!(old.0.len() > 1, "the old form writes the newline apart");
        let text = merged(&old.0, &out.0);
        assert!(!text.lines().any(|l| l == notice), "{text}");
        assert!(text.contains("needed.::notice::inactive"), "{text}");
    }

    #[test]
    fn stamps_colours_and_carriage_returns_are_removed() {
        assert_eq!(plain("2026-11-09T10:24:37.4427582Z \x1b[32m  PASS\x1b[0m x\r"), "  PASS x");
        assert_eq!(plain("no stamp"), "no stamp");
    }

    #[test]
    fn windows_crash_codes_are_named_in_hex() {
        assert_eq!(describe_code(1), "exit 1");
        assert_eq!(describe_code(127), "exit 127");
        assert_eq!(
            describe_code(-1_073_741_819),
            "exit 3221225477 (0xC0000005, an NTSTATUS crash code)"
        );
    }

    #[test]
    fn an_error_line_has_the_cause_and_the_next_step() {
        assert_eq!(error_line("x failed.", "do y."), "::error::x failed. Next step: do y.");
    }
}
