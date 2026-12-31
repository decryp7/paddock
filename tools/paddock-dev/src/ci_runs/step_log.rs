//! The first error of a failed job, read from the failed step itself (user decision 349, 2026-12-09; ER-21, ER-33, ER-42).
//!
//! The jobs API lists every step with its name, its conclusion and the second it started and completed. The raw job log has no
//! step boundary for a main step, but every line carries the runner's time stamp, so a step's own part of the log is the lines
//! stamped between its start and its end. The error comes from that part only, never from text matching across the whole job:
//! run 9969's one line named a passing negative control's output (`svg-drift: draw.io ... no-such-drawio`, printed minutes
//! before the failing step) instead of the `cargo deny` failure, and train bb's earlier fix of the same reader did not hold.
//!
//! A step is read in this order, the first that finds a line wins:
//! 1. the step's own annotation: the last `::error::` or `##[error]` line of the step, other than the runner's generic exit line
//!    and the `failed (exit N): <command>` wrapper that `./dev` prints after a command;
//! 2. the first error that a compiler or a linter gives with its place (`error: ..`, and below it ` --> src/a.rs:3:5`), with the place: cargo
//!    goes on after it, and its last line can be a warning (run 12445);
//! 3. the last rustc `error[E....]:` line;
//! 4. the first line that says what failed: `error: ` with more than that something did (a linker's error or a build script's has no place),
//!    `npm error `, or the launcher's reason ([`paddock_run::launch::is_reason`]);
//! 5. the `failed (exit N): <command>` wrapper;
//! 6. the first other `error: ` line: `error: test run failed`.
//!
//! Where a form is recognised it is also said whether it names the cause ([`FirstError`]): only that is compared with other failures.
//! Any other line is never called the error (ER-33). A step without one of these is [`FirstError::NotFound`], with the last line before the
//! runner's `##[error]Process completed with exit code N.` that says something, of a PowerShell error its words and not the place below them.

use crate::log_text::plain;
use crate::nextest_log::without_passing_output;
use paddock_run::exit;

/// One step of a job, as the jobs API lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepSpan {
    /// The step's name.
    pub name: String,
    /// The second it started (`2026-12-09T03:44:44Z`), when the API gave one.
    pub started: Option<String>,
    /// The second it completed, when the API gave one.
    pub completed: Option<String>,
}

/// The most characters of a first-error line.
const CLIP: usize = 160;
/// The runner's own line for a `run:` step that exited with a code.
const RUNNER_EXIT: &str = "Process completed with exit code ";
/// What the runner's group with a script begins with; the script's first line follows.
pub const SCRIPT: &str = "::group::Run ";
/// What `./dev` prints after a command that failed, with its exit code.
const WRAPPER: &str = "failed (exit ";

/// The first 19 characters of an ISO time (`YYYY-MM-DDTHH:MM:SS`), when `s` starts like one. Such times compare as text.
fn second(s: &str) -> Option<&str> {
    let b = s.as_bytes();
    let shaped = b.len() >= 19
        && b[..19].iter().enumerate().all(|(i, c)| match i {
            4 | 7 => *c == b'-',
            10 => *c == b'T',
            13 | 16 => *c == b':',
            _ => c.is_ascii_digit(),
        });
    shaped.then(|| &s[..19])
}

/// The lines of `log` stamped within `step`'s start and end, without stamps, colours and what passed tests printed. A line without a stamp
/// (a continuation) belongs to the stamped line before it. `None` when the step has no usable times or the log holds no line in its range.
pub fn step_lines(log: &str, step: &StepSpan) -> Option<Vec<String>> {
    let start = second(step.started.as_deref()?)?;
    let end = second(step.completed.as_deref()?)?;
    let mut inside = false;
    let mut out = Vec::new();
    for raw in log.lines() {
        if let Some(at) = second(raw) {
            inside = start <= at && at <= end;
        }
        if inside {
            out.push(plain(raw));
        }
    }
    // Behind the exit line stand lines of the next step.
    let after = out.split_off(exit_line(&out).unwrap_or(out.len()));
    let mut out = without_passing_output(out);
    out.extend(after);
    (!out.is_empty()).then_some(out)
}

/// The text after an annotation marker at the edge of `line`: further in stands what a test printed.
fn annotation(line: &str) -> Option<&str> {
    line.strip_prefix("::error::").or_else(|| line.strip_prefix("##[error]"))
}

/// Whether `line` is a rustc error (`error[E0433]: ...`). The compiler writes it at the edge; nextest sets in what a test printed.
pub fn is_rustc_error(line: &str) -> bool {
    line.strip_prefix("error[E").is_some_and(|code| {
        let digits = code.bytes().take_while(u8::is_ascii_digit).count();
        digits > 0 && code[digits..].starts_with("]:")
    })
}

/// The first error among `lines` that a compiler or a linter gives with its place, and the place as it stands there. It begins at the edge:
/// further in stands what a test printed, and our own tests print such errors.
pub fn placed_error(lines: &[String]) -> Option<(&str, &str)> {
    lines.iter().enumerate().find_map(|(at, error)| {
        let starts = error.starts_with("error: ") || error.starts_with("error[");
        // A warning that begins below the error has a place of its own.
        let others = |l: &&String| !l.starts_with("warning") && !l.starts_with("error");
        let below = starts.then(|| lines[at + 1..].iter().take(2).take_while(others))?;
        Some((error.as_str(), below.into_iter().find_map(|l| l.trim_start().strip_prefix("--> "))?))
    })
}

/// `s` cut to `wide` characters.
pub(super) fn clip(s: &str, wide: usize) -> String {
    let s = s.trim();
    s.char_indices()
        .nth(wide)
        .map_or_else(|| s.into(), |(at, _)| format!("{}...", &s[..at]))
}

/// Where the runner says that a script of the step left with a code. A test can print the same words inside a text of its own (run 13669), so
/// the line has to be exactly the runner's.
pub fn exit_line(lines: &[String]) -> Option<usize> {
    let code = |l: &String| exit_code(l).is_some_and(|c| !c.is_empty() && c.bytes().all(|b| b.is_ascii_digit()));
    lines.iter().position(code)
}

/// What stands where the runner's line about the end of a script has the code.
fn exit_code(line: &str) -> Option<&str> {
    annotation(line)?.strip_prefix(RUNNER_EXIT)?.trim_end().strip_suffix('.')
}

/// The first error of a failed step, or that its log names none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FirstError {
    /// The line that says why. Only this can be compared with another failure.
    Cause(String),
    /// A line that says only that something failed: it is the same whatever the cause was.
    Failed(String),
    /// No line of the step is known to be an error. The sentence says what there is instead.
    NotFound(String),
}

impl std::fmt::Display for FirstError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (FirstError::Cause(text) | FirstError::Failed(text) | FirstError::NotFound(text)) = self;
        f.write_str(text)
    }
}

/// Whether `line` is an error that says what failed. cargo's and nextest's sums say only that something did.
fn says_what_failed(line: &str) -> bool {
    let more = |said: &str| !said.starts_with("could not compile ") && said != "test run failed";
    line.strip_prefix("error: ").is_some_and(more) || line.starts_with("npm error ") || paddock_run::launch::is_reason(line)
}

/// Whether `line`, one of [`says_what_failed`] in a step that left with `code`, also says why. npm begins with the script or a code of its own, and
/// the launcher knows why a command could not start (then it leaves with the shell's codes for that), but not why one hung.
fn names_the_cause(line: &str, code: Option<&str>) -> bool {
    // cargo's lines that name a step of its work, and not what was wrong in it.
    let of_cargo = [
        "linking with ",
        "failed to run custom build command",
        "process didn't exit successfully",
        "test failed, to rerun pass",
    ];
    if let Some(said) = line.strip_prefix("error: ") {
        return !of_cargo.iter().any(|g| said.starts_with(g));
    }
    let no_start = [exit::NOT_FOUND, exit::NOT_RUNNABLE].map(|c| c.to_string());
    paddock_run::launch::is_reason(line) && code.is_some_and(|c| no_start.iter().any(|n| n == c))
}

/// Whether a person can read something in `line`: no blank line, and no mark of the CI's format but a warning or a notice with words.
fn says_something(line: &str) -> bool {
    let line = line.trim();
    let mark = line.strip_prefix("::").and_then(|m| m.split_once("::"));
    match mark.or_else(|| line.strip_prefix("##[").and_then(|m| m.split_once(']'))) {
        Some((name, said)) => ["warning", "notice"].iter().any(|n| name.starts_with(n)) && !said.trim().is_empty(),
        None => !line.is_empty(),
    }
}

/// The group in which the runner shows a script and its settings before it runs it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScriptGroup {
    /// The line that opens it.
    pub at: usize,
    /// The line where the runner names its shell: the script ends before it. Without one nobody knows what of the group is script.
    pub shell: Option<usize>,
    /// The first line behind the group, when it was closed.
    pub end: Option<usize>,
}

/// The last group among `lines` in which the runner shows a script. A command can print a group that begins the same, so one that names a shell
/// goes before one that doesn't.
pub fn script_group(lines: &[String]) -> Option<ScriptGroup> {
    let groups = lines.iter().enumerate().filter(|(_, l)| l.trim_start().starts_with(SCRIPT));
    let mut groups = groups.map(|(at, _)| {
        let after = |find: &str| lines[at + 1..].iter().position(|l| l.starts_with(find)).map(|n| at + 1 + n);
        let end = after("::endgroup::");
        let next = after("::group::").unwrap_or(lines.len()).min(end.unwrap_or(lines.len()));
        ScriptGroup {
            at,
            shell: after("shell: ").filter(|shell| *shell < next),
            end: end.map(|end| end + 1),
        }
    });
    let last = groups.next_back()?;
    Some(if last.shell.is_some() {
        last
    } else {
        groups.rfind(|g| g.shell.is_some()).unwrap_or(last)
    })
}

/// What the script of the step printed.
fn printed(body: &[String]) -> &[String] {
    &body[script_group(body).and_then(|g| g.end).unwrap_or(0)..]
}

/// The last line of `body` that says something. PowerShell writes the words of an error, then `At <place>` and lines that begin with `+`: the
/// words are taken.
fn last_said(body: &[String]) -> Option<&String> {
    let last = body.iter().rposition(|l| says_something(l))?;
    let powershell = body[last].trim_start().starts_with("+ FullyQualifiedErrorId");
    let place = powershell.then(|| body[..last].iter().rposition(|l| l.starts_with("At ") && l.contains(" char:")));
    let words = place.flatten().and_then(|at| at.checked_sub(1));
    Some(&body[words.unwrap_or(last)])
}

/// The error of one step from its own lines; `None` when they hold neither an error nor the runner's line about its end.
fn error_in(step: &str, lines: &[String], wide: usize) -> Option<FirstError> {
    let clip = |s: &str| clip(s, wide);
    let cause = |text: String| Some(FirstError::Cause(text));
    let failed = |text: String| Some(FirstError::Failed(text));
    let exit = exit_line(lines);
    let body = &lines[..exit.unwrap_or(lines.len())];
    let own = |wrapper: bool| {
        body.iter()
            .rev()
            .filter_map(|l| annotation(l))
            .filter(|t| !t.starts_with(RUNNER_EXIT))
            .find(|t| t.trim_start().starts_with(WRAPPER) == wrapper)
    };
    if let Some(t) = own(false) {
        // `./dev ci run` names the command that failed.
        return if t.trim_start().starts_with(crate::ci_run::COMMAND_FAILED) {
            failed(clip(t))
        } else {
            cause(clip(t))
        };
    }
    if let Some((error, place)) = placed_error(body) {
        return cause(format!("{} at {}", clip(error), clip(place)));
    }
    if let Some(l) = body.iter().rev().find(|l| is_rustc_error(l)) {
        return cause(clip(l));
    }
    let code = exit.and_then(|at| exit_code(&lines[at]));
    let with_code = |said: String| match code {
        Some(code) => format!("{said} (step {step:?} exited with code {code})"),
        None => said,
    };
    if let Some(l) = body.iter().find(|l| says_what_failed(l)) {
        let said = with_code(clip(l));
        return if names_the_cause(l, code) { cause(said) } else { failed(said) };
    }
    if let Some(t) = own(true) {
        return failed(clip(t));
    }
    if let Some(l) = body.iter().find(|l| l.starts_with("error: ")) {
        return failed(with_code(clip(l)));
    }
    let code = code?;
    let printed = printed(body);
    let none = format!("no error found: step {step:?} exited with code {code} and printed");
    let mark = printed.iter().find(|l| !l.trim().is_empty());
    Some(FirstError::NotFound(match (last_said(printed), mark) {
        (Some(last), _) => with_code(format!("no error found; it ended with: {}", clip(last))),
        (None, Some(mark)) => format!("{none} only marks for the CI, the first one {}", clip(mark)),
        (None, None) => format!("{none} nothing"),
    }))
}

/// What the launcher's lines begin with; a test compares it with what the launcher writes.
const LAUNCHER: &str = "launcher: ";

/// Whether `step` failed because it could not look and says so: its script left with the tool's code for "not measured", and the step's own last
/// error has these words. The code alone can be another program's. What the launcher says behind it is not the step's own.
pub fn not_measured(log: &str, step: &StepSpan) -> bool {
    let Some(mut lines) = step_lines(log, step) else { return false };
    lines.retain(|l| !l.starts_with(LAUNCHER) || paddock_run::launch::is_reason(l));
    let Some(exit) = exit_line(&lines) else { return false };
    let code = format!("{RUNNER_EXIT}{}.", paddock_cli::Exit::NotMeasured as i32);
    annotation(&lines[exit]).is_some_and(|l| l.trim_end() == code)
        && error_in(&step.name, &lines, CLIP).is_some_and(|said| said.to_string().contains("not measured"))
}

/// The first error of a failed job: the error of its first failed step, read from that step's own lines of `log`
/// (see the module's order). `step` is `None` when the job's step list names no failed step.
pub fn first_error(log: Option<&str>, step: Option<&StepSpan>) -> FirstError {
    error_of(log, step, CLIP)
}

/// The same with whole lines, for a reader that masks them before it cuts them: half of a secret is not recognised.
pub fn whole_error(log: Option<&str>, step: Option<&StepSpan>) -> FirstError {
    error_of(log, step, usize::MAX)
}

fn error_of(log: Option<&str>, step: Option<&StepSpan>, wide: usize) -> FirstError {
    let Some(step) = step else {
        return FirstError::NotFound("first error not found (no failed step in the job's step list)".into());
    };
    log.and_then(|l| step_lines(l, step))
        .and_then(|lines| error_in(&step.name, &lines, wide))
        .unwrap_or_else(|| FirstError::NotFound(format!("first error not found (step {:?})", step.name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text of what the reader found.
    fn first_error(log: Option<&str>, step: Option<&StepSpan>) -> String {
        super::first_error(log, step).to_string()
    }

    /// Lines of run 13669: everything compiled, and a failed test had printed the text of an invented run.
    #[test]
    fn an_error_that_a_test_printed_is_not_the_steps() {
        let s = step("Test", "2026-12-29T15:52:00Z", "2026-12-29T15:52:20Z");
        let log = |printed: &str| {
            let lines = [
                "        FAIL [   0.043s] (152/351) paddock-dev runs::log_tests::a_quiet_time",
                "  stderr ───",
                "    thread 'runs::log_tests::a_quiet_time' (9063) panicked at src/runs/log_tests.rs:1016:5:",
                printed,
                "         --> src/a.rs:1:1",
                "     Summary [   9.000s] 351 tests run: 338 passed, 13 failed, 0 skipped",
                "error: test run failed",
                "##[error]Process completed with exit code 100.",
            ];
            lines.map(|l| format!("2026-12-29T15:52:13.8950379Z {l}\n")).concat()
        };
        for printed in [
            "      error[E0425]: cannot find value `x` in this scope",
            "    error: an invented one",
            "    ::error::an invented one",
            "::error::Process completed with exit code 101.\"]",
        ] {
            let found = first_error(Some(&log(printed)), Some(&s));
            assert!(found.starts_with("error: test run failed"), "{found}");
        }
        let own = first_error(Some(&log("error[E0425]: cannot find value `x` in this scope")), Some(&s));
        assert!(own.starts_with("error[E0425]"), "{own}");
    }

    /// Half of a secret is not recognised, so a reader that masks takes the whole line.
    #[test]
    fn a_reader_that_masks_gets_the_whole_line() {
        let s = step("Test", "2026-12-29T15:52:00Z", "2026-12-29T15:52:20Z");
        let line = format!("error: {}", "é".repeat(2 * CLIP));
        let log = format!("2026-12-29T15:52:13.0Z {line}\n2026-12-29T15:52:13.0Z ##[error]Process completed with exit code 1.\n");
        assert!(super::whole_error(Some(&log), Some(&s)).to_string().starts_with(&line));
        assert!(!first_error(Some(&log), Some(&s)).contains(&line));
    }

    fn step(name: &str, from: &str, to: &str) -> StepSpan {
        StepSpan {
            name: name.to_string(),
            started: Some(from.to_string()),
            completed: Some(to.to_string()),
        }
    }

    /// Run 9969's shape: an earlier, passing step printed a negative control's `::error::` line; the failing step printed no annotation
    /// and ended on the tool's verdict line and the runner's exit line.
    const RUN_9969: &str = "2026-12-09T03:38:11.7641741Z ::error::ci-image/Dockerfile: svg-drift: draw.io '/tmp/x/no-such-drawio' is not runnable\n\
        2026-12-09T03:44:44.6172127Z   308 passed (5.7m)\n\
        2026-12-09T03:44:44.6688505Z ::group::Run cargo deny check\n\
        2026-12-09T03:46:21.9722326Z \n\
        2026-12-09T03:46:21.9774860Z advisories FAILED, bans ok, licenses ok, sources ok\n\
        2026-12-09T03:46:22.0105115Z ##[error]Process completed with exit code 1.\n\
        2026-12-09T03:46:22.1800879Z Success - Post actions/checkout@11d5960a\n";

    #[test]
    fn a_long_error_shows_where_it_was_cut() {
        assert_eq!(clip(&"é".repeat(CLIP), CLIP), "é".repeat(CLIP));
        assert_eq!(clip(&"é".repeat(CLIP + 1), CLIP), format!("{}...", "é".repeat(CLIP)));
    }

    #[test]
    fn the_error_comes_from_the_failed_step_not_from_a_passing_steps_negative_control() {
        let gates = step("App (fmt, clippy, advisories)", "2026-12-09T03:44:44Z", "2026-12-09T03:46:24Z");
        assert_eq!(
            first_error(Some(RUN_9969), Some(&gates)),
            "no error found; it ended with: advisories FAILED, bans ok, licenses ok, sources ok (step \"App (fmt, clippy, advisories)\" exited with code 1)"
        );
        // Positive control (ER-33): the step that did print that annotation gets it.
        let svg = step("Tests", "2026-12-09T03:38:00Z", "2026-12-09T03:38:30Z");
        assert!(first_error(Some(RUN_9969), Some(&svg)).starts_with("ci-image/Dockerfile: svg-drift"));
    }

    #[test]
    fn the_steps_own_annotation_beats_the_runners_exit_line_and_the_command_wrapper() {
        let s = step("Gates", "2026-12-09T01:00:00Z", "2026-12-09T01:00:09Z");
        let log = "2026-12-09T01:00:01.0Z error[E0599]: no method named `x`\n\
                   2026-12-09T01:00:02.0Z ::error::failed (exit 101): cargo clippy\n\
                   2026-12-09T01:00:03.0Z ##[error]Process completed with exit code 1.\n";
        // The compiler's line over the wrapper, then the wrapper alone, then a real annotation over both.
        assert_eq!(first_error(Some(log), Some(&s)), "error[E0599]: no method named `x`");
        let wrapper = "2026-12-09T01:00:02.0Z ::error::failed (exit 101): cargo clippy\n2026-12-09T01:00:03.0Z ##[error]Process completed with exit code 1.\n";
        assert_eq!(first_error(Some(wrapper), Some(&s)), "failed (exit 101): cargo clippy");
        let own = "2026-12-09T01:00:01.0Z error[E0599]: no method named `x`\n\
                   2026-12-09T01:00:02.0Z ::error::icons: the pin is 1.2.3. Fix: rebuild the image\n\
                   2026-12-09T01:00:03.0Z ::error::failed (exit 101): cargo clippy\n\
                   2026-12-09T01:00:04.0Z ##[error]Process completed with exit code 1.\n";
        assert_eq!(first_error(Some(own), Some(&s)), "icons: the pin is 1.2.3. Fix: rebuild the image");
    }

    /// Run 12214: the runner takes the indent from an `::error::`, so what a passed test printed is known by nextest's next line.
    #[test]
    fn what_a_passed_test_printed_is_no_error_of_the_step_and_what_the_step_says_after_the_tests_is() {
        let s = step("Tests", "2026-12-09T01:00:00Z", "2026-12-09T01:00:09Z");
        let shown = |lines: &[&str]| {
            let log: String = lines.iter().map(|l| format!("2026-12-09T01:00:01.0Z {l}\n")).collect();
            first_error(Some(&log), Some(&s))
        };
        let pass = "        PASS [   0.010s] (1/2) shop::it cart::refuses";
        let control = ["  stderr ───", "::error::a control", "    more of it", ""];
        let summary = "     Summary [   0.100s] 1 test run: 1 passed, 0 skipped";
        let (own, exit) = ("::error::the folder is gone", "##[error]Process completed with exit code 1.");
        let block = [&[pass][..], &control].concat();
        let red = "error: test run failed (step \"Tests\" exited with code 1)";
        assert_eq!(shown(&[&block[..], &[summary, "error: test run failed", exit]].concat()), red);
        // The step's own words: after the sum, after a run that was cut, and between two runs.
        for after in [
            &[summary, own][..],
            &[own],
            &[own, "    Starting 1 test across 1 binary", pass, summary],
        ] {
            assert_eq!(shown(&[&block[..], after, &[exit]].concat()), "the folder is gone", "{after:?}");
        }
        // What a failed test printed stays.
        let failed = pass.replace("PASS", "FAIL");
        assert_eq!(shown(&[&failed, "::error::why", summary, exit]), "why");
    }

    /// Run 12445: Clippy's error, then its count, then cargo's own warning as the last line.
    #[test]
    fn an_error_with_its_place_beats_what_cargo_prints_after_it() {
        let s = step("Clippy", "2026-12-09T01:00:00Z", "2026-12-09T01:00:09Z");
        let shown = |lines: &[&str]| {
            let log: String = lines.iter().map(|l| format!("2026-12-09T01:00:01.0Z {l}\n")).collect();
            first_error(Some(&log), Some(&s))
        };
        let first = [
            "error: use of a disallowed method `a::b`",
            "    --> shop/src/cart.rs:13:20",
            "     |",
        ];
        let second = ["error: use of a disallowed method `a::c`", "    --> shop/src/cart.rs:25:20"];
        let count = "error: could not compile `shop` (lib) due to 2 previous errors";
        let rest = [
            "warning: build failed, waiting for other jobs to finish...",
            "warning: `x` (manifest) generated 1 warning",
        ];
        let exit = "##[error]Process completed with exit code 101.";
        let want = "error: use of a disallowed method `a::b` at shop/src/cart.rs:13:20";
        let log = [&first[..], &second, &[count], &rest, &[exit]].concat();
        assert_eq!(shown(&log), want);
        // The line about the command says less than the error; what the step says itself says more.
        assert_eq!(
            shown(&[&log[..8], &["::error::failed (exit 101): cargo clippy", exit]].concat()),
            want
        );
        assert_eq!(
            shown(&[&log[..8], &["::error::the lint list is old", exit]].concat()),
            "the lint list is old"
        );
        // A warning's place is none of an error above it.
        let far = ["error: something", "", "", "    --> shop/src/cart.rs:1:1", "the last word", exit];
        assert_eq!(shown(&far), "error: something (step \"Clippy\" exited with code 101)");
    }

    /// A linker's error, a build script's and npm's have no place.
    #[test]
    fn an_error_without_a_place_is_found() {
        let s = step("Build", "2026-12-09T01:00:00Z", "2026-12-09T01:00:09Z");
        let shown = |lines: &[&str]| {
            let exit = "##[error]Process completed with exit code 101.";
            let log: String = lines
                .iter()
                .chain([&exit])
                .map(|l| format!("2026-12-09T01:00:01.0Z {l}\n"))
                .collect();
            first_error(Some(&log), Some(&s))
        };
        let warning = [
            "warning: unused import: `a`",
            " --> src/a.rs:1:5",
            "  |",
            "1 | use a;",
            "help: remove it",
        ];
        let count = "error: could not compile `shop` (bin \"shop\") due to 1 previous error";
        for error in [
            "error: linking with `cc` failed: exit status: 1",
            "error: failed to run custom build command for `shop v0.1.0 (/a)`",
        ] {
            let log = [&[error, "  = note: ld: library not found"][..], &[count], &warning].concat();
            let want = format!("{error} (step \"Build\" exited with code 101)");
            assert_eq!(shown(&log), want);
            // The tool's line about the command says less.
            assert_eq!(shown(&[&log[..], &["::error::failed (exit 101): cargo build"]].concat()), want);
        }
        let end = " (step \"Build\" exited with code 101)";
        // Two crates fail at once: the one that says why stands behind the sum of the other.
        let why = "error: linking with `cc` failed: exit status: 1";
        assert_eq!(shown(&[count, why, count]), format!("{why}{end}"));
        // The tool's line names the command, nextest's says nothing.
        assert_eq!(
            shown(&["error: test run failed", "::error::failed (exit 100): cargo nextest run -p shop"]),
            "failed (exit 100): cargo nextest run -p shop"
        );
        // Run 12452.
        let launcher = "launcher: the step left 1 that is ended: ? (6906)";
        let red = "error: test run failed";
        assert_eq!(shown(&["fine", red, launcher]), format!("{red}{end}"));
        assert_eq!(
            shown(&[count, "warning: build failed, waiting for other jobs to finish..."]),
            format!("{count}{end}")
        );
        // Run 12769: the closing line of a step whose tests could not all look.
        assert_eq!(shown(&[red, "::warning::not measured: 17 tests (a b)"]), format!("{red}{end}"));
        let npm = ["npm error code ELIFECYCLE", "npm error path /a", "npm warn deprecated a@1: use b"];
        assert_eq!(shown(&npm), format!("npm error code ELIFECYCLE{end}"));
    }

    /// Only a line that is known to be an error is called one. What else stands last is told as that.
    #[test]
    fn any_other_last_line_is_never_the_error() {
        let s = step("Build", "2026-12-09T01:00:00Z", "2026-12-09T01:00:09Z");
        let read = |lines: &[&str]| {
            let exit = "##[error]Process completed with exit code 101.";
            let all = lines.iter().chain([&exit]);
            let log: String = all.map(|l| format!("2026-12-09T01:00:01.0Z {l}\n")).collect();
            super::first_error(Some(&log), Some(&s))
        };
        let header = [
            "::group::Run ../dev check",
            "../dev check",
            "shell: bash -e {0}",
            "env:",
            "  A: 1",
            "::endgroup::",
        ];
        for (lines, last) in [
            (
                &["warning: `x` (manifest) generated 1 warning"][..],
                "warning: `x` (manifest) generated 1 warning",
            ),
            (&["::warning::the cache is off", "::endgroup::", ""], "::warning::the cache is off"),
            (
                &["launcher: the step left 1 that is ended: ? (6906)"],
                "launcher: the step left 1 that is ended: ? (6906)",
            ),
            // cargo's last lines, then those of the program it ran.
            (
                &[
                    "warning: unused import: `a`",
                    "    Finished `dev` profile",
                    "  shop.toml: the key `a` is missing",
                ],
                "shop.toml: the key `a` is missing",
            ),
        ] {
            let lines = [&header[..], lines].concat();
            let want = format!("no error found; it ended with: {last} (step \"Build\" exited with code 101)");
            assert_eq!(read(&lines), FirstError::NotFound(want), "{lines:?}");
        }
        // The script that the runner shows is nothing the step printed.
        let none = "no error found: step \"Build\" exited with code 101 and printed nothing";
        assert_eq!(read(&header), FirstError::NotFound(none.into()));
        // Run 12423, and a step that hung: the launcher says why it ended.
        let start = "launcher: cannot run `../dev`: %1 is not a valid Win32 application. (os error 193)";
        let hung = "launcher: stuck? nothing printed, no processor time, nothing read or written for 900 s; the step is ended with everything it started";
        for reason in [start, hung] {
            let lines = [&header[..], &["   Compiling shop v0.1.0", reason, "::endgroup::"]].concat();
            let (FirstError::Failed(said) | FirstError::Cause(said)) = read(&lines) else {
                panic!("{reason}")
            };
            assert!(said.starts_with(&reason[..100.min(reason.len())]), "{said}");
        }
    }

    /// Each form says itself whether it names the cause: what is the same for every fault does not.
    #[test]
    fn a_line_that_only_says_that_something_failed_is_not_the_cause() {
        let s = step("Build", "2026-12-09T01:00:00Z", "2026-12-09T01:00:09Z");
        let read = |lines: &[&str], code: i32| {
            let exit = format!("##[error]Process completed with exit code {code}.");
            let log: String = lines
                .iter()
                .chain([&&*exit])
                .map(|l| format!("2026-12-09T01:00:01.0Z {l}\n"))
                .collect();
            super::first_error(Some(&log), Some(&s))
        };
        for (line, code, cause) in [
            ("::error::the pin is 1.2.3", 1, true),
            ("error[E0599]: no method named `x`", 101, true),
            ("error: no such file `a.toml`", 1, true),
            ("launcher: cannot run `x`: No such file or directory (os error 2)", 127, true),
            ("launcher: cannot run `x`: Permission denied (os error 13)", 126, true),
            (
                "launcher: stuck? nothing printed; the step is ended with everything it started",
                81,
                false,
            ),
            ("::error::failed (exit 101): cargo clippy", 101, false),
            ("::error::command failed (exit 1): npm run test:scripts (in ui)", 1, false),
            ("npm error code 1", 1, false),
            ("error: test run failed", 100, false),
            ("error: could not compile `shop` (lib) due to 1 previous error", 101, false),
            ("error: test failed, to rerun pass `-p shop --lib`", 101, false),
            (
                "error: process didn't exit successfully: `target/debug/shop` (exit status: 1)",
                1,
                false,
            ),
            ("error: linking with `cc` failed: exit status: 1", 101, false),
            ("error: failed to run custom build command for `shop v0.1.0 (/a)`", 101, false),
        ] {
            match read(&[line], code) {
                FirstError::Cause(_) => assert!(cause, "{line}"),
                FirstError::Failed(_) => assert!(!cause, "{line}"),
                FirstError::NotFound(why) => panic!("{line}: {why}"),
            }
        }
        let placed = ["error: use of a disallowed method `a::b`", "    --> shop/src/cart.rs:13:20"];
        assert!(matches!(read(&placed, 101), FirstError::Cause(_)));
    }

    /// A step that could not look leaves with the tool's own code and says so. Each alone is another thing.
    #[test]
    fn a_step_that_could_not_look_is_not_measured_and_no_other() {
        let s = step("Collect", "2026-12-09T01:00:00Z", "2026-12-09T01:00:09Z");
        let is = |said: &str, code: i32| {
            let at = "2026-12-09T01:00:01.0Z";
            let log = format!("{at} {said}\n{at} ##[error]Process completed with exit code {code}.\n");
            not_measured(&log, &s)
        };
        assert!(is("::error::not measured: 2 tests (a b, a c).", 6));
        assert!(is("::error::check secrets: not measured: no gitleaks", 6));
        assert!(!is("::error::not measured: 2 tests (a b, a c).", 1));
        assert!(!is("curl: (6) could not resolve host", 6));
        let at = "2026-12-09T01:00:01.0Z";
        let left = format!("not measured: 2 tests\n{at} launcher: the step left 1 that is ended: ? (6906)");
        assert!(is(&left, 6), "the launcher speaks after the command");
        assert!(!is(&left, 1));
        let hung = "launcher: stuck? nothing printed; the step is ended with everything it started";
        assert!(!is(&format!("not measured: 2 tests\n{at} {hung}"), 6), "it hung");
        assert!(
            paddock_run::launch::is_reason(&hung.replace("launcher: ", LAUNCHER))
                && !paddock_run::launch::is_reason(&hung[LAUNCHER.len()..]),
            "the launcher writes these words"
        );
        assert!(
            !not_measured("2026-12-09T01:00:01.0Z ::error::not measured: x\n", &s),
            "it has no end"
        );
    }

    /// Run 11862: PowerShell puts the place and its own words for it below the error, and the last of them says nothing of the cause.
    #[test]
    fn the_words_of_a_powershell_error_are_shown_and_not_the_place_below_them() {
        let s = step("measure", "2026-12-09T01:00:00Z", "2026-12-09T01:00:09Z");
        let error = [
            "---- A1/A2: side by side",
            "bash.exe : /usr/bin/bash: line 1: cygpath: command not found",
            "At line:34 char:47",
            "+ ... ion Ask($bash, $t, $cmd) { WithTmp $t { (& $bash -c $cmd 2>&1) -join  ...",
            "+                                              ~~~~~~~~~~~~~~~~~~~~",
            "    + CategoryInfo          : NotSpecified: (/usr/bin/bash: ...mmand not found:String) [], RemoteException",
            "    + FullyQualifiedErrorId : NativeCommandError",
            " ",
            "##[error]Process completed with exit code 1.",
        ];
        let log = |lines: &[&str]| -> String { lines.iter().map(|l| format!("2026-12-09T01:00:01.0Z {l}\n")).collect() };
        let shown = |lines: &[&str]| first_error(Some(&log(lines)), Some(&s));
        assert_eq!(
            shown(&error),
            "no error found; it ended with: bash.exe : /usr/bin/bash: line 1: cygpath: command not found (step \"measure\" exited with code 1)"
        );
        // Without the place nobody knows which line has the words; and a shell that prints its commands begins them with a `+` too.
        assert!(shown(&error[4..]).starts_with("no error found; it ended with: + FullyQualifiedErrorId : NativeCommandError"));
        assert!(
            shown(&["a", "+ cargo build", "##[error]Process completed with exit code 1."])
                .starts_with("no error found; it ended with: + cargo build")
        );
    }

    #[test]
    fn lines_after_the_runners_exit_line_and_unstamped_continuations_are_read_right() {
        let s = step("Gates", "2026-12-09T01:00:00Z", "2026-12-09T01:00:05Z");
        // A post step in the step's last second prints its own error annotation after the exit line: not the step's.
        let log = "2026-12-09T01:00:01.0Z tests failed\n\
                   a continuation line without a stamp\n\
                   2026-12-09T01:00:02.0Z ##[error]Process completed with exit code 3.\n\
                   2026-12-09T01:00:05.0Z ::error::post: something else\n";
        assert_eq!(
            first_error(Some(log), Some(&s)),
            "no error found; it ended with: a continuation line without a stamp (step \"Gates\" exited with code 3)"
        );
        let silent = "2026-12-09T01:00:02.0Z ##[error]Process completed with exit code 2.\n";
        assert_eq!(
            first_error(Some(silent), Some(&s)),
            "no error found: step \"Gates\" exited with code 2 and printed nothing"
        );
    }

    /// A command can print what looks like the runner's own group. Only the runner's names its shell.
    #[test]
    fn a_group_that_the_command_printed_is_not_the_runners_script() {
        let s = step("Gates", "2026-12-09T01:00:00Z", "2026-12-09T01:00:09Z");
        let read = |printed: &[&str]| {
            let script = ["::group::Run ./dev ci run", "./dev ci run", "shell: bash -e {0}", "::endgroup::"];
            let all = script
                .iter()
                .chain(printed)
                .chain(&["##[error]Process completed with exit code 2."]);
            let log: String = all.map(|l| format!("2026-12-09T01:00:01.0Z {l}\n")).collect();
            first_error(Some(&log), Some(&s))
        };
        let group = ["::group::Run the tests", "::endgroup::"];
        assert_eq!(
            read(&[&["3 of 7 are wrong"], &group[..]].concat()),
            "no error found; it ended with: 3 of 7 are wrong (step \"Gates\" exited with code 2)"
        );
        // It printed something, only nothing that says what is wrong.
        assert_eq!(
            read(&group),
            "no error found: step \"Gates\" exited with code 2 and printed only marks for the CI, the first one ::group::Run the tests"
        );
        assert_eq!(
            read(&["", " "]),
            "no error found: step \"Gates\" exited with code 2 and printed nothing"
        );
    }

    #[test]
    fn a_step_that_cannot_be_read_says_so_and_never_borrows_a_line_from_elsewhere() {
        let log = "2026-12-09T01:00:01.0Z ::error::a line of another step\n";
        let named = |s: &StepSpan| first_error(Some(log), Some(s));
        // No failed step in the step list.
        assert_eq!(
            first_error(Some(log), None),
            "first error not found (no failed step in the job's step list)"
        );
        // No times, malformed times, no line in the range, no log, and a range with no error in it.
        let none = StepSpan {
            name: "X".into(),
            started: None,
            completed: None,
        };
        assert_eq!(named(&none), "first error not found (step \"X\")");
        assert_eq!(named(&step("X", "yesterday", "today")), "first error not found (step \"X\")");
        assert_eq!(
            named(&step("X", "2026-12-09T02:00:00Z", "2026-12-09T02:00:05Z")),
            "first error not found (step \"X\")"
        );
        assert_eq!(
            first_error(None, Some(&step("X", "2026-12-09T01:00:00Z", "2026-12-09T01:00:05Z"))),
            "first error not found (step \"X\")"
        );
        let quiet = "2026-12-09T01:00:01.0Z all fine\n";
        assert_eq!(
            first_error(Some(quiet), Some(&step("X", "2026-12-09T01:00:00Z", "2026-12-09T01:00:05Z"))),
            "first error not found (step \"X\")"
        );
    }
}
