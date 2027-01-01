//! The one reader of cargo-nextest's output in a CI job log, shared by the rerun planner ([`crate::plan_since`]) and the flake
//! reader ([`crate::ci_runs`]).
//!
//! A log is a series of runs (`Starting N tests` ... `Summary [..] N tests run: ...`). A run is read only when it is provably
//! whole: it printed its summary, ran every test it started, was not cut short (fail-fast), and its summary's counts of failed
//! and flaky tests are met by the names the log gives. Anything else is [`NextestError::Partial`] with the reason, never a
//! quiet empty answer (ER-33). Within a run the **last status line of a test decides**: with `retries >= 1` a hard failure
//! prints only `TRY n FAIL` lines and never a bare `FAIL` (a timeout: `TRY n TMT`; `SIG*`, `ABORT` and `LEAK-FAIL` endings
//! have no captured log), and a test that passed on a retry ends `FLAKY a/b` (`flaky-result = "pass"`) or `FLKY-FL a/b`
//! (`"fail"`). A stress run (`--stress-count`, `--stress-duration`) prints the iteration behind the time, `FAIL [ 2.645s] [1/3] (11/11) ..`:
//! each iteration of a test ends for itself, and one that failed in any of them failed. The forms are read from the source of the pinned
//! version (0.9.154, `nextest-runner/src/reporter/displayer/imp.rs` and `helpers.rs`). The fixtures in `tests/ci-runs/nextest-*.log` were captured with cargo-nextest 0.9.149 (the CI pin,
//! `.gitea/actions/host-tools/action.yml`); 0.9.151 prints the same status lines.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::log_text::plain;
use regex::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

fn re(pattern: &str) -> Regex {
    // The patterns are literals of this file, checked by the tests below.
    #[allow(clippy::expect_used)]
    Regex::new(pattern).expect("a valid pattern")
}

/// A test as nextest names it: the binary id and the test name.
pub type TestId = (String, String);

/// The tests of a log that ended failed or flaky.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Nextest {
    /// Ended failed (`FAIL`, `TIMEOUT`, `TMT`, `SIG*`, or a last `TRY n FAIL`).
    pub failed: BTreeSet<TestId>,
    /// Ended flaky (`FLAKY`, `FLKY-*`, or a retry that passed).
    pub flaky: BTreeSet<TestId>,
    /// The failures the runs' summaries count. With `flaky-result = "fail"` a flaky test counts among them, so a row whose exit is
    /// non-zero is explained by the log only when this equals what the log names ([`Nextest::explains_failure_by_flaky_only`]).
    pub counted_failed: usize,
}

impl Nextest {
    /// Whether the log accounts for a failed run by flaky tests alone (ER-12, user decision 292): no test failed both tries, at least
    /// one passed on its retry, and every failure the summaries count is one of those. Anything else (a count the log does not name, a
    /// failure with no flaky test) is not explained, so the failure stands (ER-33).
    pub fn explains_failure_by_flaky_only(&self) -> bool {
        self.failed.is_empty() && !self.flaky.is_empty() && self.counted_failed == self.flaky.len()
    }
}

/// Why a log gives no answer.
#[derive(Debug, PartialEq, Eq)]
pub enum NextestError {
    /// No nextest run is in the log.
    NoRun,
    /// A run is in the log but cannot be read whole; the reason.
    Partial(String),
}

impl std::fmt::Display for NextestError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NextestError::NoRun => f.write_str("no nextest run was found in the log"),
            NextestError::Partial(why) => f.write_str(why),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Last {
    Passed,
    PassedOnRetry,
    Flaky,
    Failed,
}

/// nextest's two counters in a status line, the one definition every reader of them takes (ER-22). nextest pads each number with spaces to
/// the width of its total (`[ 1/20]`, `( 1/13)`), so a pattern of `\d+/\d+` loses every test numbered below 10: the reader of `ci run-test`
/// counted 4 of 13 tests (runs 11234, 11249) and the recorder dropped nine iterations of run 11224 that way.
/// The stress iteration, `[ 1/20]`, or `[1]` in a run that is limited by time and not by a count; its number is the one capture group.
pub const ITERATION: &str = r"\[\s*(\d+)(?:/\s*\d+)?\]";
/// The time a finished try took, `[   0.063s]`; no capture group. A test that still runs has `[> 60.000s]`, a try that only begins `[         ]`.
pub const TOOK: &str = r"\[\s*[\d.]+s\]";
/// The test's place in the iteration, `( 1/13)`; no capture group. The status lines of a stress run always have digits here; the lines of a
/// retry do not (`(───)`), which [`LINE`] reads with its own looser pattern.
pub const POSITION: &str = r"\(\s*\d+/\s*\d+\)";

static STARTING: LazyLock<Regex> = LazyLock::new(|| re(r"^\s*Starting (\d+) tests? across"));
// The end of a run, and of one iteration of a stress run (`Stress test [   2.664s] iteration 1/3: 11 tests run: ..`).
static SUMMARY: LazyLock<Regex> =
    LazyLock::new(|| re(r"^\s*(?:Summary|(Stress test)) \[[^\]]*\]\s+(?:iteration \d+(?:/\d+)?: )?(\d+)(?:/\d+)? tests? run:(.*)$"));
/// The end of a stress run: how many iterations ended, of how many (none when a time limits it), and what became of them.
static STRESS_SUMMARY: LazyLock<Regex> = LazyLock::new(|| re(r"^\s*Summary \[[^\]]*\]\s+(\d+)(?:/(\d+))? stress run iterations?: (.*)$"));
static FAILED_COUNT: LazyLock<Regex> = LazyLock::new(|| re(r"(\d+) (?:[a-z]+ )?(?:failed|timed out)"));
static FLAKY_COUNT: LazyLock<Regex> = LazyLock::new(|| re(r"\((\d+) flaky\)"));
// nextest prints `Cancelling due to` before the summary and `N/M tests were not run due to test failure` after it.
static NOT_RUN: LazyLock<Regex> = LazyLock::new(|| re(r"tests? (?:were |was )?not run"));
static CANCELLING: LazyLock<Regex> = LazyLock::new(|| re(r"Cancelling due to"));
// The position in the parentheses is anything: a try that is not the last prints `(───)` (a retry has no number), so `TRY 1 FAIL` and
// `TMT` lines are read too; only [`POSITION`] (digits, for the stress status lines of `ci run-test`) is stricter.
/// The final status words of a test that passed, as cargo-nextest 0.9.154 prints them (read from the installed binary's strings; its
/// source and docs are not on this machine, so the meaning is the word's own): `PASS`; `LEAK` (passed, leaked handles); `TMPASS` and
/// its long form `TIMEOUT-PASS` (passed with a timeout); `SLOW`, `SLOW + LEAK` and `SLOW+TMPASS` (the same in the list after the summary, of a
/// test that was slow). `SLOW` before the summary is a test that still runs: its time has a `>` ([`TOOK`]).
pub const PASSED_WORDS: &[&str] = &["PASS", "LEAK", "TMPASS", "TIMEOUT-PASS", "SLOW + LEAK", "SLOW+TMPASS", "SLOW"];
/// The final status words of a test that did not pass, same source: `FAIL`; `LKFAIL` and `LEAK-FAIL`, `FL+LK` and `FAIL + LEAK` (failed,
/// leaked handles); `TMT` and `TIMEOUT` (timed out); `ABORT` (and `SIG*` and `ABORT SIG 34`, below); `XFAIL` (a test that could not be
/// started; the pages nexte.st has on status levels and configuration do not define it), which is not a pass either way (ER-33).
pub const FAILED_WORDS: &[&str] = &[
    "FAIL + LEAK",
    "FL+LK",
    "LEAK-FAIL",
    "LKFAIL",
    "XFAIL",
    "FAIL",
    "TIMEOUT",
    "TMT",
    "ABORT",
];
/// A line with these labels is a test still running or being ended, never its last status line.
pub const NON_FINAL_WORDS: &[&str] = &["SLOW", "TRMNTG", "TERMINATING"];

/// Whether a final status word is a pass.
pub fn passed(word: &str) -> bool {
    PASSED_WORDS.contains(&word)
}

/// The one list of final status words as a regex alternation (no capture group), for every reader of a status line (ER-22): the plain
/// run's [`LINE`] and the stress run's reader.
pub static STATUS_WORDS: LazyLock<String> = LazyLock::new(|| {
    let mut words: Vec<String> = FAILED_WORDS.iter().chain(PASSED_WORDS).map(|w| regex::escape(w)).collect();
    words.push("SIG[A-Z0-9]+".into());
    words.push(r"ABORT SIG \d+".into());
    words.push("(?:FLAKY|FLKY)[-A-Z]*".into());
    words.join("|")
});

// After `TRY n` any word is taken: a signal stands there by its bare name (`TRY 1 SEGV`), and a word nobody knows is no pass.
static LINE: LazyLock<Regex> = LazyLock::new(|| {
    re(&format!(
        r"^\s*(?:(TRY \d+ )(SIG \d+|[A-Z][A-Z0-9+-]*)|({})(?: \d+/\d+)?)\s+({TOOK})\s+(?:{ITERATION}\s+)?(?:\([^)]*\)\s+)?(\S+)\s+(\S.*?)\s*$",
        *STATUS_WORDS
    ))
});

/// One end of a test, as a status line gives it.
struct Ended {
    /// The test, and the stress iteration it ran in (0 in a plain run): each iteration ends for itself.
    test: (TestId, u32),
    /// Which try of it this was, where the line numbers the tries.
    nth: Option<u32>,
    last: Last,
    secs: Option<f64>,
}

/// What a line (ANSI codes removed) says of a test's end; `None` when it is no status line.
fn ended(line: &str) -> Option<Ended> {
    let c = LINE.captures(line)?;
    let retry = c.get(1).is_some();
    let word = c.get(2).or(c.get(3)).map_or("", |w| w.as_str());
    let last = if word.starts_with("FLAKY") || word.starts_with("FLKY") {
        Last::Flaky
    } else if !passed(word) {
        Last::Failed
    } else if retry {
        Last::PassedOnRetry
    } else {
        Last::Passed
    };
    Some(Ended {
        test: (
            (c[6].to_string(), c[7].to_string()),
            c.get(5).map_or(0, |n| n.as_str().parse().unwrap_or(u32::MAX)),
        ),
        nth: c.get(1).and_then(|t| t.as_str().trim_start_matches("TRY").trim().parse().ok()),
        last,
        secs: c[4].trim_matches(['[', ']', 's', ' ']).parse().ok(),
    })
}

/// The try of a test that `line` (ANSI codes removed) says has failed: the test as `binary test`, and the seconds it took when they are there.
pub fn failed_try(line: &str) -> Option<(String, Option<f64>)> {
    let e = ended(line).filter(|e| e.last == Last::Failed)?;
    let ((binary, test), _) = e.test;
    Some((format!("{binary} {test}"), e.secs))
}

/// Where the `[` of the time can stand in a status line of nextest itself: the word before it is set right in twelve columns, and a long one such as
/// `TRY 2 SIGABRT` takes a little more. What a test printed stands four columns further in, also when it looks like such a line.
const TIME_AT: std::ops::Range<usize> = 13..17;

/// The test that `line` (ANSI codes and the log's time removed) says has failed for good: at its second try, or at the only one where the run
/// gives no other.
pub fn failed_for_good(line: &str) -> Option<String> {
    let e = ended(line).filter(|e| e.last == Last::Failed && e.nth.is_none_or(|n| n > 0))?;
    let ((binary, test), _) = e.test;
    line.find('[')
        .is_some_and(|at| TIME_AT.contains(&at))
        .then(|| format!("{binary} {test}"))
}

/// One finished try of a test.
#[derive(Debug, Clone, PartialEq)]
pub struct Try {
    /// The test.
    pub test: TestId,
    /// The stress iteration that it ran in; 0 in a plain run.
    pub round: u32,
    /// Which try it was; 1 where the line does not number them.
    pub nth: u32,
    /// How many seconds it took.
    pub secs: f64,
    /// It passed.
    pub passed: bool,
}

/// The try whose end `line` (ANSI codes removed) tells. After the sum of a run the lines of its failures stand once more: they are no new tries,
/// so ask only between the two [`bound`]s of a run. `None` also for the line that sums up a flaky test.
pub fn finished_try(line: &str) -> Option<Try> {
    let e = ended(line).filter(|e| e.last != Last::Flaky)?;
    let (test, round) = e.test;
    Some(Try {
        test,
        round,
        nth: e.nth.unwrap_or(1),
        secs: e.secs?,
        passed: e.last != Last::Failed,
    })
}

/// The test whose end `line` (ANSI codes removed) tells, as `binary test`: what stands below it is what that test printed.
pub fn test_of(line: &str) -> Option<String> {
    ended(line).map(|e| format!("{} {}", e.test.0.0, e.test.0.1))
}

/// The stress iteration that a status line (ANSI codes removed) names, and of how many: a run that a time limits does not say that. `None` for a
/// line of a plain run.
pub fn iteration_of(line: &str) -> Option<(u32, Option<u32>)> {
    static OF: LazyLock<Regex> = LazyLock::new(|| re(&format!(r"^{TOOK}\s+\[\s*(\d+)(?:/\s*(\d+))?\]")));
    ended(line)?;
    let c = OF.captures(&line[line.find('[')?..])?;
    Some((c[1].parse().ok()?, c.get(2).and_then(|n| n.as_str().parse().ok())))
}

/// The last status line of each test of a log, by iteration.
fn last_lines(log: &str) -> BTreeMap<(TestId, u32), Last> {
    let ends = log.lines().filter_map(|l| ended(&plain(l)));
    ends.map(|e| (e.test, e.last)).collect()
}

/// Whether `line` (ANSI codes already removed) is a nextest status line the reader of a plain run takes: the one question the readers and the
/// test over every recorded log ask (ER-22).
pub fn is_status_line(line: &str) -> bool {
    LINE.is_match(line)
}

/// Whether `line` (ANSI codes removed) ends a test in anything but a pass at the first try: what a recording of a log must keep.
pub fn is_problem_line(line: &str) -> bool {
    ended(line).is_some_and(|e| e.last != Last::Passed)
}

/// Whether nextest itself wrote `line` (ANSI codes removed): the end of a test or the sum of a run. What a test printed is over there.
pub fn is_own_line(line: &str) -> bool {
    is_status_line(line) || SUMMARY.is_match(line) || STRESS_SUMMARY.is_match(line)
}

/// Where a run of nextest begins or ends in a log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bound {
    /// `Starting N tests across ..`
    Begins,
    /// The sum of the whole run.
    Ends,
}

/// How many tests a run says it begins, from the line that [`bound`] calls its beginning.
pub fn begins_with(line: &str) -> Option<usize> {
    STARTING.captures(line)?[1].parse().ok()
}

/// What `line` (ANSI codes removed) bounds, when nextest itself wrote it: what a test printed stands four places further in.
pub fn bound(line: &str) -> Option<Bound> {
    if line.starts_with("    Starting ") && STARTING.is_match(line) {
        return Some(Bound::Begins);
    }
    let sum = line.starts_with("     Summary [") && (SUMMARY.is_match(line) || STRESS_SUMMARY.is_match(line));
    sum.then_some(Bound::Ends)
}

/// The tests that ended well in the test runs of a log, as `package test`, each as often as it did. The list behind the sum of a run names some
/// of them a second time and does not count.
pub fn passes(log: &str) -> Vec<String> {
    let mut inside = false;
    let mut out = Vec::new();
    for line in log.lines().map(crate::log_text::plain) {
        match bound(&line) {
            Some(bound) => inside = bound == Bound::Begins,
            None if inside => out.extend(ended(&line).filter(|e| e.last != Last::Failed).map(|e| {
                let ((binary, test), _) = e.test;
                format!("{} {test}", binary.split("::").next().unwrap_or(&binary))
            })),
            None => {}
        }
    }
    out
}

/// `lines` (ANSI codes removed) without what passed tests printed: a control's error is no error of the step. All of it goes that stands
/// between a pass and nextest's next line. When none follows, only what nextest indented is known to be the test's: the rest can be the step's own.
pub fn without_passing_output(lines: Vec<String>) -> Vec<String> {
    fn end_of_indented(open: Option<usize>, out: &mut Vec<String>) {
        if let Some(at) = open {
            let last = out[at..].iter().rposition(|l| l.starts_with("    "));
            out.drain(at..last.map_or(at, |last| at + last + 1));
        }
    }
    let mut out: Vec<String> = Vec::with_capacity(lines.len());
    // Where the output of a passed test begins in `out`.
    let mut open = None;
    for line in lines {
        let end = ended(&line);
        if end.is_some() || is_own_line(&line) {
            out.truncate(open.take().unwrap_or(out.len()));
        } else if STARTING.is_match(&line) {
            // Another run: between the two the step can have spoken.
            end_of_indented(open.take(), &mut out);
        }
        out.push(line);
        open = match end.map(|e| e.last) {
            Some(Last::Passed | Last::PassedOnRetry) => Some(out.len()),
            _ => open,
        };
    }
    end_of_indented(open, &mut out);
    out
}

#[derive(Default)]
struct Block {
    started: u64,
    summarised: bool,
    counted_failed: usize,
    counted_flaky: usize,
    states: BTreeMap<(TestId, u32), Last>,
}

impl Block {
    fn named(&self, want: &[Last]) -> usize {
        self.states.values().filter(|s| want.contains(s)).count()
    }

    fn finish(self, out: &mut Nextest) -> Result<(), NextestError> {
        if !self.summarised {
            return Err(NextestError::Partial(
                "a nextest run ended without its summary (it crashed or was stopped)".into(),
            ));
        }
        out.counted_failed += self.counted_failed;
        let (mut failed, mut flaky) = (BTreeSet::new(), BTreeSet::new());
        for ((id, _), state) in self.states {
            match state {
                Last::Failed => failed.insert(id),
                Last::Flaky | Last::PassedOnRetry => flaky.insert(id),
                Last::Passed => false,
            };
        }
        // Failed in one iteration is failed, whatever the others were.
        out.flaky.extend(flaky.difference(&failed).cloned());
        out.failed.extend(failed);
        Ok(())
    }

    /// A summary's counts, added to those of the iterations before it. `Err` when the log names fewer tests than are counted.
    fn count(&mut self, said: &str) -> Result<(), NextestError> {
        let count = |r: &Regex| r.captures_iter(said).filter_map(|c| c[1].parse::<usize>().ok()).sum::<usize>();
        self.counted_failed += count(&FAILED_COUNT);
        self.counted_flaky += count(&FLAKY_COUNT);
        let short = |counted: usize, what: &str, named: usize| {
            let why = format!("a nextest summary counts {counted} {what} but the log names {named}");
            if named < counted { Err(NextestError::Partial(why)) } else { Ok(()) }
        };
        // With `flaky-result = "fail"` nextest counts a flaky test among the failed ones.
        let problems = self.named(&[Last::Failed, Last::Flaky, Last::PassedOnRetry]);
        short(self.counted_failed, "failures", problems)?;
        short(self.counted_flaky, "flaky", self.named(&[Last::Flaky, Last::PassedOnRetry]))
    }

    /// The end of a stress run, whose summary counts iterations.
    fn end_of_stress(&mut self, done: &str, total: Option<&str>, said: &str) -> Result<(), NextestError> {
        if let Some(total) = total.filter(|t| *t != done) {
            return Err(NextestError::Partial(format!(
                "a nextest stress run ended after {done} of {total} iterations"
            )));
        }
        let failed: usize = FAILED_COUNT.captures_iter(said).filter_map(|c| c[1].parse::<usize>().ok()).sum();
        let problems = self.states.iter().filter(|(_, s)| **s != Last::Passed);
        let named = problems.map(|((_, iteration), _)| iteration).collect::<BTreeSet<_>>().len();
        if named < failed {
            return Err(NextestError::Partial(format!(
                "a nextest stress run counts {failed} failed iterations but the log names a failed test in {named}"
            )));
        }
        // A recorded log can be without the line that ends each iteration.
        self.counted_failed = self.counted_failed.max(failed);
        self.summarised = true;
        Ok(())
    }
}

static PANIC: LazyLock<Regex> = LazyLock::new(|| re(r"^\s*(thread '.*' (?:\(\d+\) )?panicked at .*?):?\s*$"));

/// What a failed step's nextest output shows so far: for the one-line cause of a push gate's row, never for a decision (that is
/// [`read`]'s, which refuses a run that was cut short).
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Seen {
    /// The tests whose last status line is a failure, `binary test`, in the order nextest names them (sorted).
    pub failed: Vec<String>,
    /// The first panic line with its message (`thread 't' (163) panicked at src/lib.rs:7:9: no`).
    pub first_panic: Option<String>,
}

/// [`Seen`] for a step's output, also when the run was cut short (nextest's fail-fast prints `Cancelling due to test failure`, which
/// [`read`] refuses). `None` when the output has no nextest run.
pub fn seen(log: &str) -> Option<Seen> {
    let (mut ran, mut first_panic, mut panic_at) = (false, None, None::<String>);
    for raw in log.lines() {
        let l = plain(raw);
        if let Some(head) = panic_at.take() {
            // The panic's message is the line after it; the backtrace note is not a message.
            let msg = l.trim();
            first_panic = Some(if msg.is_empty() || msg.starts_with("note:") {
                head
            } else {
                format!("{head}: {msg}")
            });
        }
        if STARTING.is_match(&l) {
            ran = true;
        } else if first_panic.is_none()
            && let Some(m) = PANIC.captures(&l)
        {
            panic_at = Some(m[1].trim().to_string());
        }
    }
    if let Some(head) = panic_at {
        first_panic.get_or_insert(head);
    }
    ran.then(|| {
        let failed = last_lines(log).into_iter().filter(|(_, s)| *s == Last::Failed);
        let names: BTreeSet<TestId> = failed.map(|((test, _), _)| test).collect();
        Seen {
            failed: names.into_iter().map(|(b, t)| format!("{b} {t}")).collect(),
            first_panic,
        }
    })
}

/// What each test of a log said as it panicked, by the test with its program; by its name alone where the log has no line of nextest above it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Panics(pub BTreeMap<String, Vec<String>>);

impl Panics {
    /// Reads them from a log: the place and the first lines of the message, of the test's first try, and how many lines of it are left out.
    pub fn of(log: &str) -> Panics {
        const MESSAGE: usize = 3;
        let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let over = |l: &String| {
            let l = l.trim_start();
            l.is_empty() || ["note: run with", "thread '"].iter().any(|s| l.starts_with(s)) || is_own_line(l)
        };
        let mut lines = log.lines().map(plain).peekable();
        // The test that nextest named last.
        let mut named: Option<String> = None;
        while let Some(l) = lines.next() {
            named = test_of(&l).or(named);
            // thread '<test>' (<number>) panicked at <file>:<line>:<column>:
            let Some((test, at)) = l
                .trim_start()
                .strip_prefix("thread '")
                .and_then(|r| r.split_once('\''))
                .and_then(|(test, r)| Some((test, r.split_once(" panicked at ")?.1)))
            else {
                continue;
            };
            let mut said = vec![at.to_string()];
            while said.len() <= MESSAGE
                && let Some(l) = lines.next_if(|l| !over(l))
            {
                said.push(l.trim().to_string());
            }
            let mut more = 0;
            while lines.next_if(|l| !over(l)).is_some() {
                more += 1;
            }
            if more > 0 {
                said.push(format!("(and {more} more line{} of its message)", if more == 1 { "" } else { "s" }));
            }
            let whole = named.as_ref().filter(|n| n.rsplit(' ').next() == Some(test));
            out.entry(whole.map_or(test, |n| n).into()).or_insert(said);
        }
        Panics(out)
    }

    /// What `test` (`binary test`) said: the place first, then its message. Empty when the log shows no panic of it.
    pub fn of_test(&self, test: &str) -> &[String] {
        let name = test.rsplit(' ').next().unwrap_or(test);
        self.0.get(test).or_else(|| self.0.get(name)).map_or(&[], Vec::as_slice)
    }
}

/// The binaries a log ran, by how their tests ended.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Ran {
    /// Binary ids all of whose tests ended `PASS` on the first try.
    pub clean: BTreeSet<String>,
    /// Binary ids with a test that failed, ended flaky or passed on a retry (ADR 0116 §3: never a pass, ER-12).
    pub not_clean: BTreeSet<String>,
    /// How many tests each binary id ran.
    pub tests: BTreeMap<String, u64>,
}

/// The binaries of a log by how their tests ended, from each test's last status line. Binary ids come as nextest prints them:
/// `package` or `package::binary`. Whether the run was whole is [`read`]'s to say.
pub fn ran_binaries(log: &str) -> Ran {
    let states = last_lines(log);
    let tests: BTreeSet<&TestId> = states.keys().map(|(test, _)| test).collect();
    let mut out = Ran::default();
    for (b, _) in &tests {
        *out.tests.entry(b.clone()).or_default() += 1;
    }
    for (((b, _), _), s) in &states {
        if *s != Last::Passed {
            out.not_clean.insert(b.clone());
        }
    }
    for (b, _) in tests {
        if !out.not_clean.contains(b) {
            out.clean.insert(b.clone());
        }
    }
    out
}

/// Reads every nextest run of a job log.
pub fn read(log: &str) -> Result<Nextest, NextestError> {
    let partial = |s: String| NextestError::Partial(s);
    let mut out = Nextest::default();
    let mut block: Option<Block> = None;
    let mut seen = false;
    for raw in log.lines() {
        let l = plain(raw);
        if let Some(m) = STARTING.captures(&l) {
            if let Some(b) = block.take() {
                b.finish(&mut out)?;
            }
            seen = true;
            block = Some(Block {
                started: m[1].parse().unwrap_or(u64::MAX),
                ..Block::default()
            });
            continue;
        }
        let Some(b) = block.as_mut() else {
            continue;
        };
        if NOT_RUN.is_match(&l) || (!b.summarised && CANCELLING.is_match(&l)) {
            return Err(partial(format!("a nextest run stopped before every test ran ({})", l.trim())));
        }
        if let Some(m) = SUMMARY.captures(&l) {
            let ran: u64 = m[2].parse().unwrap_or(0);
            // An iteration of a stress run ends; the run has its own summary.
            b.summarised = m.get(1).is_none();
            if ran != b.started {
                return Err(partial(format!("a nextest run started {} tests but ran {ran}", b.started)));
            }
            b.count(&m[3])?;
        } else if let Some(m) = STRESS_SUMMARY.captures(&l) {
            b.end_of_stress(&m[1], m.get(2).map(|t| t.as_str()), &m[3])?;
        } else if let Some(e) = ended(&l) {
            b.states.insert(e.test, e.last);
        }
    }
    match block {
        Some(b) => b.finish(&mut out)?,
        None if !seen => return Err(NextestError::NoRun),
        None => {}
    }
    Ok(out)
}

/// The time nextest gives a test on its last status line (`PASS [  12.345s]`, a timeout's `TMT [  60.003s]`): the try that decided.
#[derive(Debug, Clone, PartialEq)]
pub struct Timed {
    /// The test.
    pub id: TestId,
    /// Seconds of its last try.
    pub secs: f64,
    /// It ended failed (a failure, a timeout or a signal) rather than passed or flaky.
    pub failed: bool,
}

/// The duration of every test of a log's nextest runs, read only from runs [`read`] accepts as whole (a partial log is the same error,
/// never a shorter list). A test that runs in several runs of the log keeps its longest time.
pub fn durations(log: &str) -> Result<Vec<Timed>, NextestError> {
    let decided = read(log)?;
    let mut out: BTreeMap<TestId, Timed> = BTreeMap::new();
    let mut last: BTreeMap<(TestId, u32), f64> = BTreeMap::new();
    let mut in_run = false;
    for raw in log.lines() {
        let l = plain(raw);
        if STARTING.is_match(&l) {
            for ((id, _), secs) in std::mem::take(&mut last) {
                keep(&mut out, &decided, id, secs);
            }
            in_run = true;
            continue;
        }
        if !in_run {
            continue;
        }
        if let Some(e) = ended(&l)
            && let Some(secs) = e.secs
        {
            last.insert(e.test, secs);
        }
    }
    for ((id, _), secs) in last {
        keep(&mut out, &decided, id, secs);
    }
    Ok(out.into_values().collect())
}

fn keep(out: &mut BTreeMap<TestId, Timed>, decided: &Nextest, id: TestId, secs: f64) {
    let failed = decided.failed.contains(&id);
    let e = out.entry(id.clone()).or_insert(Timed { id, secs, failed });
    if secs > e.secs {
        e.secs = secs;
    }
    e.failed |= failed;
}

/// A whole nextest run (`retries = 1`, `flaky-result = "fail"`) in which `test` of `binary` failed once and passed its retry and
/// one other test passed: the shape of the captured `nextest-r1-fail.log` with the always-failing test removed. Invented names only (ER-46).
#[cfg(test)]
pub(crate) fn flaky_only_log(binary: &str, test: &str) -> String {
    [
        "     Starting 2 tests across 1 binary".to_string(),
        format!("        PASS [   0.063s] (1/2) {binary} t::passes"),
        format!("  TRY 1 FAIL [   0.065s] (───) {binary} {test}"),
        "  stderr ───".to_string(),
        "    thread 'x' (279) panicked at src/lib.rs:14:13:".to_string(),
        "    first attempt fails".to_string(),
        format!("  TRY 2 PASS [   0.057s] (2/2) {binary} {test}"),
        "           - test configured to fail if flaky".to_string(),
        "────────────".to_string(),
        "     Summary [   0.120s] 2 tests run: 1 passed, 1 failed, 0 skipped".to_string(),
        format!(" FLKY-FL 2/2 [   0.057s] (2/2) {binary} {test}"),
        "error: test run failed".to_string(),
    ]
    .join("\n")
        + "\n"
}

#[cfg(test)]
mod tests {
    use super::*;

    const R0_PASS: &str = include_str!("../tests/ci-runs/nextest-r0-pass.log");
    const R1_PASS: &str = include_str!("../tests/ci-runs/nextest-r1-pass.log");
    const R1_FAIL: &str = include_str!("../tests/ci-runs/nextest-r1-fail.log");
    const TIMEOUT_R1: &str = include_str!("../tests/ci-runs/nextest-timeout-r1.log");

    fn id(t: &str) -> TestId {
        ("nxflaky".into(), t.into())
    }

    fn cut_before(log: &str, needle: &str) -> String {
        log.lines()
            .take_while(|l| !plain(l).trim_start().starts_with(needle))
            .map(|l| format!("{l}\n"))
            .collect()
    }

    /// nextest pads `( 3/12)`: a test numbered below 10 is read like any other.
    #[test]
    fn a_test_that_ended_well_is_counted_each_time_and_not_again_behind_the_sum() {
        let run =
            |ends: &str| format!("    Starting 2 tests across 1 binary\n{ends}     Summary [   0.5s] 2 tests run: 2 passed, 0 skipped\n");
        let a = "        PASS [   0.127s] (1/2) box::program leak::a\n";
        let slow = "        SLOW [> 60.000s] (───) box leak::b\n        PASS [  61.000s] (2/2) box leak::b\n";
        let log = format!(
            "{a}{}        SLOW [  61.000s] (2/2) box leak::b\n{}",
            run(&format!("{a}{slow}")),
            run(&format!("{a}        FAIL [   0.1s] (2/2) box leak::b\n"))
        );
        assert_eq!(passes(&log), ["box leak::a", "box leak::b", "box leak::a"]);
    }

    #[test]
    fn a_failure_numbered_below_ten_in_a_padded_log_is_named() {
        let mut log = String::from("    Starting 12 tests across 1 binary\n");
        for n in 1..=12 {
            let status = if n == 3 { "FAIL" } else { "PASS" };
            log.push_str(&format!("        {status} [   0.010s] ({n:>2}/12) nxflaky t::test_{n}\n"));
        }
        log.push_str("     Summary [   0.100s] 12 tests run: 11 passed, 1 failed, 0 skipped\n");
        assert_eq!(seen(&log).unwrap().failed, ["nxflaky t::test_3"]);
        assert!(log.contains("( 3/12)"), "the fixture is padded");
    }

    /// A try that is not the last prints `(───)`, a position with no number: its `TRY 1 FAIL` line names the failed test. A row that ends during
    /// the retry (the log ends after that line) must still name it (the P1 of the review: the pattern had taken only digits).
    #[test]
    fn a_log_that_ends_after_a_try_that_is_not_the_last_names_the_failed_test() {
        let log = "    Starting 2 tests across 1 binary\n\
                       PASS [   0.010s] ( 1/2) nxflaky t::fine\n\
                   TRY 1 FAIL [   0.061s] (───) nxflaky t::always_fails\n";
        assert_eq!(seen(log).unwrap().failed, ["nxflaky t::always_fails"]);
    }

    /// A push gate's failed nextest row (member-audits, fail-fast on): the names and the first panic, also when the run was cut short.
    #[test]
    fn seen_names_the_failed_tests_and_first_panic_also_of_a_run_cut_short() {
        let r0 = include_str!("../tests/ci-runs/nextest-r0-fail.log");
        let s = seen(r0).unwrap();
        assert_eq!(s.failed, ["nxflaky t::always_fails", "nxflaky t::flaky_once"]);
        assert_eq!(
            s.first_panic.as_deref(),
            Some("thread 't::always_fails' (163) panicked at src/lib.rs:7:9: no")
        );
        let cut = r0
            .lines()
            .take_while(|l| !l.contains("(3/3)"))
            .chain([
                "  Cancelling due to test failure: 1 test still running",
                "     Summary [   0.100s] 2/3 tests run: 1 passed, 1 failed",
                "warning: 1/3 tests were not run due to test failure",
            ])
            .collect::<Vec<_>>()
            .join("\n");
        assert!(read(&cut).is_err(), "the control: the decision reader refuses a cut run");
        assert_eq!(seen(&cut).unwrap().failed, ["nxflaky t::always_fails"]);
        // No nextest run: nothing is named, whatever panicked.
        assert_eq!(
            seen("error: could not compile `x`\nthread 'main' panicked at a.rs:1:1:\nboom\n"),
            None
        );
    }

    #[test]
    fn the_last_line_of_a_test_decides_in_every_captured_configuration() {
        for log in [R1_PASS, R1_FAIL] {
            let n = read(log).unwrap();
            assert_eq!(n.failed, [id("t::always_fails")].into());
            assert_eq!(n.flaky, [id("t::flaky_once")].into());
        }
        assert_eq!(read(R0_PASS).unwrap().failed.len(), 2);
        assert_eq!(read(TIMEOUT_R1).unwrap().failed, [id("slow::hangs")].into());
    }

    /// ER-12, user decision 292: a failed run is explained by flaky tests alone only when the summaries count exactly those failures.
    #[test]
    fn a_failed_run_is_explained_by_flaky_tests_only_when_the_summary_counts_just_them() {
        let flaky_only = flaky_only_log("nxflaky", "t::flaky_once");
        let n = read(&flaky_only).unwrap();
        assert_eq!((n.counted_failed, n.flaky.len(), n.failed.len()), (1, 1, 0));
        assert!(n.explains_failure_by_flaky_only());
        // A test that failed both tries: not explained by flakiness.
        assert!(!read(R1_FAIL).unwrap().explains_failure_by_flaky_only());
        // The summary counts a failure the log does not name as flaky (a second, hidden failure): not explained.
        let hidden = flaky_only.replace("1 passed, 1 failed", "1 passed, 2 failed");
        assert_ne!(hidden, flaky_only);
        let n = read(&hidden);
        assert!(n.map_or(true, |n| !n.explains_failure_by_flaky_only()));
        // No flaky test at all: nothing to explain it by.
        assert!(!read(R0_PASS).unwrap().explains_failure_by_flaky_only());
    }

    #[test]
    fn a_run_without_its_summary_is_partial_not_empty() {
        let cut = cut_before(R1_FAIL, "Summary");
        assert!(
            matches!(read(&cut), Err(NextestError::Partial(w)) if w.contains("without its summary")),
            "{:?}",
            read(&cut)
        );
        let cut = cut_before(R0_PASS, "FAIL");
        assert!(matches!(read(&cut), Err(NextestError::Partial(_))));
    }

    #[test]
    fn durations_are_the_last_try_of_each_test_and_a_partial_log_gives_none() {
        let d = durations(R1_FAIL).unwrap();
        let of = |t: &str| d.iter().find(|x| x.id == id(t)).cloned().unwrap();
        assert_eq!(of("t::passes").secs, 0.063);
        assert!(!of("t::passes").failed);
        assert_eq!(of("t::flaky_once").secs, 0.057);
        assert!(of("t::always_fails").failed);
        assert_eq!(of("t::always_fails").secs, 0.060);
        let t = durations(TIMEOUT_R1).unwrap();
        assert_eq!(
            t,
            vec![Timed {
                id: id("slow::hangs"),
                secs: 1.017,
                failed: true
            }]
        );
        assert!(matches!(durations(&cut_before(R1_FAIL, "Summary")), Err(NextestError::Partial(_))));
        assert_eq!(durations("clippy output\n"), Err(NextestError::NoRun));
    }

    /// Every status line of the pinned nextest (its source: `status_str`, `short_status_str` and `write_status_line_prefix`), with every way it
    /// writes the test's place, and the lines beside them that end no test. A form this table lacks is a failed test nobody is told of.
    #[test]
    fn every_status_line_of_the_pinned_nextest_is_read_wherever_the_test_stands_in_its_run() {
        use Last::{Failed, Flaky, Passed, PassedOnRetry};
        let words = [
            ("PASS", Passed),
            ("LEAK", Passed),
            ("TIMEOUT-PASS", Passed),
            ("SLOW", Passed),
            ("SLOW + LEAK", Passed),
            ("SLOW+TMPASS", Passed),
            ("FAIL", Failed),
            ("FAIL + LEAK", Failed),
            ("LEAK-FAIL", Failed),
            ("XFAIL", Failed),
            ("TIMEOUT", Failed),
            ("ABORT", Failed),
            ("SIGSEGV", Failed),
            ("ABORT SIG 34", Failed),
            ("TRY 1 FAIL", Failed),
            ("TRY 2 FL+LK", Failed),
            ("TRY 2 LKFAIL", Failed),
            ("TRY 2 XFAIL", Failed),
            ("TRY 2 TMT", Failed),
            ("TRY 2 ABORT", Failed),
            ("TRY 2 SEGV", Failed),
            ("TRY 2 SIG 34", Failed),
            ("TRY 2 PASS", PassedOnRetry),
            ("FLAKY 2/3", Flaky),
            ("FLKY-FL 2/3", Flaky),
        ];
        let places = [
            ("", 0),
            ("(1/2) ", 0),
            ("( 3/12) ", 0),
            ("(───) ", 0),
            ("[2/3] (1/2) ", 2),
            ("[ 2/20] ( 1/13) ", 2),
            ("[2/3] (───) ", 2),
            ("[2] (1/2) ", 2),
        ];
        for (word, last) in words {
            for (place, iteration) in places {
                let line = format!("{word:>12} [   1.017s] {place}shop::it cart::adds");
                let read = ended(&line).unwrap_or_else(|| panic!("not read: {line}"));
                assert_eq!(read.test, (("shop::it".into(), "cart::adds".into()), iteration), "{line}");
                assert!(read.last == last, "{line}");
                assert_eq!(read.secs, Some(1.017), "{line}");
            }
        }
        for line in [
            "        SLOW [> 60.000s] [1/3] (───) shop::it cart::adds",
            "  TRY 2 SLOW [> 60.000s] (───) shop::it cart::adds",
            " TERMINATING [> 60.000s] (───) shop::it cart::adds",
            "TRY 1 TRMNTG [> 60.000s] (───) shop::it cart::adds",
            " TRY 2 START [         ] (───) shop::it cart::adds",
            "  Stress test [   2.664s] iteration 1/3: 11 tests run: 10 passed, 1 failed, 4352 skipped",
        ] {
            assert!(ended(line).is_none(), "ends no test: {line}");
        }
    }

    /// A stress run of two iterations over two tests: `rows` are the ends of the first test in each, the second one passes.
    fn stress_log(first: &str, second: &str, end: &str) -> String {
        let one = |n: u32, ends: &str| {
            let counts = if ends.contains("PASS") { "2 passed" } else { "1 passed, 1 failed" };
            format!(
                " Stress test iteration {n}/2 (00:00:00 elapsed so far)\n  {ends} [   0.010s] [{n}/2] (1/2) nxflaky t::a\n        \
                 PASS [   0.010s] [{n}/2] (2/2) nxflaky t::b\n Stress test [   0.020s] iteration {n}/2: 2 tests run: {counts}, 0 skipped\n"
            )
        };
        let runs = one(1, first) + &one(2, second);
        format!("    Starting 2 tests across 1 binary\n{runs}     Summary [   0.040s] {end}\n")
    }

    /// Run 12085: a test that failed in an iteration was named by nobody, and the log counted as cut short.
    #[test]
    fn a_test_that_failed_in_one_iteration_is_failed_whatever_the_later_ones_said() {
        for ends in [("FAIL", "PASS"), ("PASS", "SIGSEGV"), ("TRY 2 SEGV", "TRY 2 PASS")] {
            let log = stress_log(ends.0, ends.1, "2/2 stress run iterations: 1 passed, 1 failed");
            let n = read(&log).unwrap_or_else(|e| panic!("{ends:?}: {e}"));
            assert_eq!(n.failed, [id("t::a")].into(), "{ends:?}");
            assert!(n.flaky.is_empty(), "{ends:?}: never flaky and failed at once");
            assert_eq!(seen(&log).unwrap().failed, ["nxflaky t::a"], "{ends:?}");
            let ran = ran_binaries(&log);
            assert_eq!((ran.tests["nxflaky"], ran.clean.len()), (2, 0), "{ends:?}");
        }
        let green = stress_log("PASS", "PASS", "2/2 stress run iterations: 2 passed");
        assert_eq!(read(&green).unwrap(), Nextest::default());
    }

    #[test]
    fn a_stress_run_that_stopped_or_counts_what_the_log_does_not_name_is_partial() {
        let why = |log: &str| match read(log) {
            Err(NextestError::Partial(why)) => why,
            other => panic!("{other:?}"),
        };
        let stopped = stress_log("PASS", "PASS", "1/2 stress run iterations: 1 passed");
        assert_eq!(why(&stopped), "a nextest stress run ended after 1 of 2 iterations");
        let red = stress_log("FAIL", "FAIL", "2/2 stress run iterations: 0 passed, 2 failed");
        let nameless = |log: &str| {
            log.lines()
                .filter(|l| !l.contains("t::a"))
                .map(|l| format!("{l}\n"))
                .collect::<String>()
        };
        assert_eq!(why(&nameless(&red)), "a nextest summary counts 1 failures but the log names 0");
        // A recording made without the line that ends each iteration has the run's summary to be measured by.
        let trimmed: String = nameless(&red)
            .lines()
            .filter(|l| !l.contains("Stress test"))
            .map(|l| format!("{l}\n"))
            .collect();
        assert_eq!(
            why(&trimmed),
            "a nextest stress run counts 2 failed iterations but the log names a failed test in 0"
        );
        let cut: String = red.lines().take(5).map(|l| format!("{l}\n")).collect();
        assert_eq!(why(&cut), "a nextest run ended without its summary (it crashed or was stopped)");
    }

    #[test]
    fn a_log_with_no_run_says_so() {
        assert_eq!(read("clippy output\n"), Err(NextestError::NoRun));
    }

    #[test]
    fn counted_failures_and_flaky_tests_the_log_does_not_name_are_partial() {
        let nameless: String = R0_PASS
            .lines()
            .filter(|l| !plain(l).trim_start().starts_with("FAIL "))
            .map(|l| format!("{l}\n"))
            .collect();
        assert!(matches!(read(&nameless), Err(NextestError::Partial(w)) if w.contains("counts 2 failures")));
        // `(1 flaky)` in the summary of the `flaky-result = "pass"` capture, with every line that names the test removed.
        let nameless: String = R1_PASS
            .lines()
            .filter(|l| !plain(l).contains("flaky_once"))
            .map(|l| format!("{l}\n"))
            .collect();
        assert!(
            matches!(read(&nameless), Err(NextestError::Partial(w)) if w.contains("counts 1 flaky")),
            "{:?}",
            read(&nameless)
        );
    }

    #[test]
    fn a_cut_short_phrase_outside_a_nextest_run_is_not_a_partial_run() {
        // The text of another tool before the first `Starting` line says nothing about this run.
        let log = format!("some tool: 2 tests were not run\nCancelling due to something else\n{R1_FAIL}");
        assert!(read(&log).is_ok(), "{:?}", read(&log));
        // Nor is the same text in the output of a later step, after the run's summary.
        let log = format!("{R1_FAIL}Cancelling due to a later step\n");
        assert!(read(&log).is_ok(), "{:?}", read(&log));
    }

    #[test]
    fn a_run_cut_short_or_with_a_different_count_is_partial() {
        let started: String = R0_PASS
            .lines()
            .map(|l| {
                if plain(l).contains("Starting 3 tests") {
                    plain(l).replace("Starting 3", "Starting 4")
                } else {
                    l.to_string()
                }
            })
            .map(|l| format!("{l}\n"))
            .collect();
        assert!(matches!(read(&started), Err(NextestError::Partial(w)) if w.contains("started 4 tests but ran 3")));
        // Fail-fast: `Cancelling due to` before the summary, `tests were not run` after it.
        let before: String = R0_PASS
            .lines()
            .flat_map(|l| {
                let cancel = plain(l)
                    .trim_start()
                    .starts_with("Summary")
                    .then(|| "Cancelling due to test failure: 2 tests still running".to_string());
                cancel.into_iter().chain([l.to_string()])
            })
            .map(|l| format!("{l}\n"))
            .collect();
        assert!(matches!(read(&before), Err(NextestError::Partial(w)) if w.contains("before every test ran")));
        let after = format!("{R0_PASS}warning: 2/3 tests were not run due to test failure\n");
        assert!(matches!(read(&after), Err(NextestError::Partial(w)) if w.contains("before every test ran")));
    }
}
