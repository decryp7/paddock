//! Running the gates: each one decided by an [`Exec`] (real processes, or a fake in the tests), several at a time, cheapest first,
//! each bounded by its own cap on its own run time (no total shared by the rows, 2026-11-21), and stopped when the person stops the push.

use super::budget::{Timing, hang_limit};
use super::gates::{Gate, Need, Planned};
use super::progress::{Counter, Progress, with_cargo_json, without_json};
use super::skip::{NotHere, SkipReason};
use super::stacks;
use super::watchdog::{Observation, StepInfo, StepWatch, Stuck, WATCH_POLL, Watchdog, phase_line, stuck_how};
use crate::ci_tool::{ToolCall, tail};
use crate::fan_out::held;
use crate::log_text::or_warn;
use crate::pathfind::on_path;
use crate::run_step::{CAP_GRACE, QUEUE_STALL, ROW_CAP};
use paddock_cli::{CheckId, Finding, Outcome, Reason, Subject, ToolVersion, UnixSeconds, measure};
use paddock_env::{There, there};
use paddock_proc::waiting_lock::{LockWait, NamedLock, NotTaken};
use paddock_run::launch::{By, LogFile, Target};
use paddock_run::program::{Around, Job};
use paddock_run::runner::{Given, Over, RunOpts as StepOpts};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The name the summary gives the row cap as the guard that ended a step.
pub const ROW_CAP_GUARD: &str = "row cap";

/// The name the summary gives `run --stall` as the guard that ended a step.
pub const HANG_GUARD: &str = "hang detector";

/// What one step may wait for its build folder. Its run time has no limit
/// here: that is [`ROW_CAP`], from the moment it starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    /// How long after its holder's own cap the wait goes on ([`QUEUE_STALL`]).
    pub stall: Duration,
}

/// How a run ended, as a type (review P2-1): every decision about an ending (is it cut short, which guard ended it, must the container be
/// stopped, did it ever start) reads this and never a text, so a new ending cannot be forgotten by one of them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ending {
    /// It ended by itself, with any exit code.
    Exited,
    /// The watchdog ended it as stuck.
    Stuck {
        /// The guard's name.
        guard: String,
        /// What the step said last: its log goes on with `run`'s own words about the end.
        last_line: String,
    },
    /// It reached the row cap (or the backstop beyond it).
    RowCap,
    /// The person stopped the push.
    Cancelled,
    /// Another run of this checkout kept its build folder for too long: the command never ran.
    FolderInUse,
    /// It wrote more output than the cap allows.
    OutputCap,
    /// `run --stall` ended it: no output and no CPU for the row's hang limit ([`super::budget::hang_limit`]).
    Hung,
}

impl Ending {
    /// It did not end by itself: a guard, the cap or the person stopped it. Nothing is proven either way, and anything it started
    /// (a container) must be stopped.
    pub fn cut_short(&self) -> bool {
        !matches!(self, Ending::Exited | Ending::FolderInUse)
    }

    /// The guard that ended it, as the summary names it.
    pub fn guard(&self) -> Option<String> {
        match self {
            Ending::Stuck { guard, .. } => Some(guard.clone()),
            Ending::RowCap => Some(ROW_CAP_GUARD.to_string()),
            Ending::Hung => Some(HANG_GUARD.to_string()),
            _ => None,
        }
    }

    /// The ending a process reported in words, for a run that was not made by [`RealExec::run`] (a stand-in executor, `--warm-linux`).
    /// `RealExec::run` itself sets the ending where it knows why.
    pub fn from_how(how: &str) -> Ending {
        if how.starts_with("timed out") {
            Ending::RowCap
        } else if how == "cancelled" {
            Ending::Cancelled
        } else if how.starts_with("stopped at the output cap") {
            Ending::OutputCap
        } else {
            Ending::Exited
        }
    }
}

/// How one run ended.
#[derive(Debug, Clone, PartialEq)]
pub struct Done {
    /// Exit status 0.
    pub success: bool,
    /// `exit 101`, `timed out after 2400 s`, `cancelled`.
    pub how: String,
    /// The last lines of the output, for the failure line.
    pub tail: String,
    /// The file that holds the whole output, when there is one.
    pub log: Option<String>,
    /// Queue and run seconds as `run` measured them; none for a gate that did not go through it.
    pub timing: Option<Timing>,
    /// How it ended, typed ([`Ending`]); `how` is the same in words for a person.
    pub ending: Ending,
}

impl Done {
    /// It did not end by itself: a guard or the gate's own limit stopped it, or the person did. Nothing is proven either way.
    pub fn cut_short(&self) -> bool {
        self.ending.cut_short()
    }

    /// The guard that ended the run ([`Ending::guard`]): the watchdog's name, or `row cap`.
    pub fn ended_by(&self) -> Option<String> {
        self.ending.guard()
    }

    /// What a step that the watchdog ended had said last.
    fn last_line(&self) -> &str {
        match &self.ending {
            Ending::Stuck { last_line, .. } if !last_line.trim().is_empty() => last_line.trim(),
            _ => "(none)",
        }
    }

    /// The command never ran: its build folder stayed in use.
    pub fn never_ran(&self) -> bool {
        self.ending == Ending::FolderInUse
    }
}

/// What the gate needs from the machine. The real one starts processes; the tests' one answers from a table (ER-14).
pub trait Exec: Sync {
    /// Is `program` on PATH?
    fn has_tool(&self, program: &str) -> bool;
    /// Runs the gate; `limits` bounds its wait for a build folder.
    /// `Err`: it could not be started (the program is missing).
    fn run(&self, gate: &Gate, limits: Limits) -> Result<Done, String>;
    /// The 1-minute load average now, for the reason of a row that was stopped (None: unknown).
    fn load(&self) -> Option<f64> {
        None
    }
    /// The file a row that runs nextest ([`Gate::reads_not_measured`]) hands its tests in [`paddock_env::not_measured::VAR`], and the
    /// gate reads after the run. `None`: the executor has no such channel (a test's stand-in), so nothing is read.
    fn not_measured_file(&self, _gate: &Gate) -> Option<PathBuf> {
        None
    }
    /// Whether the caller named a test browser ([`TEST_BROWSER_VAR`]): the real-browser tests then run here and are judged like any
    /// other. A stand-in that does not say has one, the strict answer.
    fn has_test_browser(&self) -> bool {
        true
    }
    /// This program as the rows `./dev` runs itself start it ([`crate::tool_cache::self_exe`]), or why it cannot be started again.
    /// A test's executor gives a stand-in, so those rows reach it instead of being not measured in a test process.
    fn dev_program(&self) -> Result<String, String> {
        crate::tool_cache::self_exe()
            .map(|p| p.to_string_lossy().to_string())
            .map_err(|e| e.to_string())
    }
    /// What makes the tree ready before the rows ([`crate::prerequisites::before_rows`], decision 356). `Err` says why this executor
    /// prepares nothing: a test's stand-in unless it gives one, and the real one in a CI job or a test run, so a test never installs or
    /// builds on the machine (ER-14, ER-45) and a CI job keeps the preparation its own steps did.
    fn readiness(&self) -> Result<&dyn crate::prerequisites::before_rows::Readiness, &'static str> {
        Err("this executor prepares nothing")
    }
}

/// One table row: a shared [`Outcome`] (ADR 0089 amendment, WP-T3) plus what the table prints around it. A pass or a failure is
/// built only through [`measure`] (with the commit and tree as evidence); there is no status a caller can set by hand.
#[derive(Debug, Clone)]
pub struct Row {
    /// How the gate ended: `Clean` (ran and passed), `Findings` (ran and failed), `NotApplicable` (the change does not reach it),
    /// `NotMeasured` (it could not look: nothing is proven, ER-33) or `CheckBroken` (the check itself cannot be trusted).
    pub outcome: Outcome,
    /// Seconds the gate ran (0 when it did not).
    pub secs: f64,
    /// The tail of its output, for a failure.
    pub tail: String,
    /// What to do and how to re-run (failure, not measured, broken).
    pub next: String,
    /// A not-measured row a person named in the override: who. Logged; the push may go, but the row is still not proven.
    pub excused_by: Option<String>,
    /// The guard that ended the step: the watchdog's name, or `row cap` (the summary names it).
    pub ended_by: Option<String>,
    /// A failed step that ran nextest: the tests that ended failed, as nextest names them (binary and test).
    pub failed_tests: Vec<String>,
    /// A failed step that ran nextest: the first panic line of its output, with the panic's message.
    pub first_panic: Option<String>,
    /// A host-test row that passed although FLAKY tests outside the change's reach failed once and passed their retry (user decision 292,
    /// ER-12): the tests, reported loudly and filed as fix items. Empty for every other row.
    pub flaky_outside: Vec<super::flaky::Outside>,
    /// The tests of a passed host-test row that did not run here and are CI's ([`ci_owned`]): named in the table, never counted as
    /// passed, and the row leaves no record for reuse. Empty for every other row.
    pub ci_owned: Vec<String>,
    /// The earlier green run this row rests on instead of a run of its own ([`super::reuse`]); `None` for a row that ran.
    pub reused: Option<super::reuse::Reused>,
    /// The file that holds the whole output of the step, when it ran (ER-27: the JSON reader names it beside the cause).
    pub log: Option<String>,
    /// The `::warning::` lines of that output: a passed row shows nothing else of it (roadmap 1869).
    pub warnings: Vec<String>,
    /// The row can only warn ([`crate::gate_rows::only_warns`]): it is no pass and stops no push.
    pub only_warns: bool,
    /// Why the row was skipped: set for a skipped row and only for one (`Row::skipped` takes nothing but a [`SkipReason`]).
    pub skip: Option<SkipReason>,
}

/// The kind of a row, for the table and its JSON.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// It ran and passed.
    Passed,
    /// It ran and failed.
    Failed,
    /// The change does not reach it.
    Skipped,
    /// It could not look.
    NotMeasured,
    /// It found something or could not look, and it can only warn.
    Warned,
    /// Not measured, and a person named this gate in the override.
    Accepted,
    /// The check itself cannot be trusted.
    Broken,
}

fn check_id(id: &str) -> CheckId {
    CheckId::new(format!("pre-push:{id}"))
}

impl Row {
    fn plain(outcome: Outcome, secs: f64, tail: String, next: String) -> Row {
        Row {
            outcome,
            secs,
            tail,
            next,
            excused_by: None,
            ended_by: None,
            failed_tests: Vec::new(),
            first_panic: None,
            flaky_outside: Vec::new(),
            ci_owned: Vec::new(),
            reused: None,
            log: None,
            warnings: Vec::new(),
            only_warns: false,
            skip: None,
        }
    }

    /// A pass that rests on an earlier green run with the same key ([`super::reuse`]): a pass like any other for the verdict, made
    /// by [`measure`] for `subject`, and the table says when it was green.
    pub fn reused(id: &str, subject: &Subject, green: super::reuse::Reused) -> Row {
        let o = measure(check_id(id), subject.clone(), tool(), UnixSeconds::now(), || Ok(Vec::new()));
        let mut r = Row::plain(o, 0.0, String::new(), String::new());
        r.reused = Some(green);
        r
    }

    /// A pass this run measured itself: the only kind stored for reuse (never a reused row, a failure, a skipped, not-measured,
    /// broken or excused row).
    pub fn is_fresh_pass(&self) -> bool {
        matches!(self.outcome, Outcome::Clean(_))
            && self.reused.is_none()
            && self.excused_by.is_none()
            && self.flaky_outside.is_empty()
            && self.ci_owned.is_empty()
    }

    /// The row with the guard that ended its step named.
    pub fn ended_by_guard(mut self, guard: Option<String>) -> Row {
        self.ended_by = guard;
        self
    }

    /// The gate `id` ran to its end (not cut short): the measurement reads how it ended. A clean exit finds nothing; any other ends in
    /// one failing finding with `cause` in one line. `tail` and `next` are the caller's to set on a failure.
    pub fn from_run(id: &str, subject: &Subject, done: &Done, cause: impl Into<String>, secs: f64) -> Row {
        let cause = cause.into();
        let o = measure(check_id(id), subject.clone(), tool(), UnixSeconds::now(), || {
            if done.success {
                Ok(Vec::new())
            } else {
                Ok(vec![Finding::failing(cause)])
            }
        });
        Row::plain(o, secs, String::new(), String::new())
    }

    /// The gate `id` ran and failed: `cause` in one line, the `tail` of its output, `next` what to do.
    pub fn failed(id: &str, subject: &Subject, cause: String, tail: String, next: String, secs: f64) -> Row {
        let o = measure(check_id(id), subject.clone(), tool(), UnixSeconds::now(), || {
            Ok(vec![Finding::failing(cause)])
        });
        Row::plain(o, secs, tail, next)
    }

    /// The change does not reach it.
    pub fn skipped(reason: SkipReason) -> Row {
        let mut r = Row::plain(
            Outcome::NotApplicable(Reason::new(reason.text())),
            0.0,
            String::new(),
            String::new(),
        );
        r.skip = Some(reason);
        r
    }

    /// It could not look: nothing is proven.
    pub fn not_measured(reason: impl Into<String>, next: impl Into<String>) -> Row {
        Row::plain(Outcome::NotMeasured(Reason::new(reason)), 0.0, String::new(), next.into())
    }

    /// The check itself cannot be trusted.
    pub fn broken(cause: impl Into<String>, next: impl Into<String>) -> Row {
        Row::plain(Outcome::CheckBroken(Reason::new(cause)), 0.0, String::new(), next.into())
    }

    /// The row's kind.
    pub fn kind(&self) -> Kind {
        let proven = matches!(
            self.outcome,
            Outcome::Clean(_) | Outcome::KnownCommit(_) | Outcome::NotApplicable(_)
        );
        if self.only_warns && !proven {
            return Kind::Warned;
        }
        match (&self.outcome, &self.excused_by) {
            (Outcome::NotMeasured(_), Some(_)) => Kind::Accepted,
            (Outcome::Clean(_) | Outcome::KnownCommit(_), _) => Kind::Passed,
            (Outcome::Findings(_), _) => Kind::Failed,
            (Outcome::NotApplicable(_), _) => Kind::Skipped,
            (Outcome::NotMeasured(_), None) => Kind::NotMeasured,
            (Outcome::CheckBroken(_), _) => Kind::Broken,
        }
    }

    /// Why (not measured, skipped, broken), or the failure's cause.
    pub fn reason(&self) -> String {
        self.outcome.detail()
    }
}

/// The tool, with its version.
pub fn tool() -> ToolVersion {
    ToolVersion::new(concat!("paddock-dev pre-push ", env!("CARGO_PKG_VERSION")))
}

pub(crate) fn first_word(id: &str) -> &str {
    id.split(' ').next().unwrap_or(id)
}

/// The limits of a row's step: the row cap with the time the stacks take ([`CAP_GRACE`]), and the hang limit of its kind.
fn step_opts(gate: &Gate) -> StepOpts {
    StepOpts {
        run_max: Some(ROW_CAP + CAP_GRACE),
        stall: hang_limit(first_word(&gate.id)),
        ..StepOpts::default()
    }
}

/// How a step ended, as a row says it. `Err`: it could not be started.
fn end_of(over: &Over) -> Result<(String, Ending), String> {
    Ok(match over.by {
        None => return Err(over.why.clone()),
        Some(By::Itself) => (format!("exit {}", over.end.exit), Ending::Exited),
        Some(By::Stop(_)) => ("cancelled".into(), Ending::Cancelled),
        Some(By::Limit) => (format!("timed out after {:.0} s of running", over.end.seconds), Ending::RowCap),
        // Silent and idle for the hang limit of its kind.
        Some(By::Still | By::Judge(_)) => (over.why.clone(), Ending::Hung),
    })
}

/// For a command that `run` ended at its limit (the backstop beyond the row cap), with the run time it had (empty for any other ending).
fn run_limit_note(done: &Done) -> String {
    match (done.ending == Ending::RowCap, done.timing) {
        (true, Some(t)) => format!("; the row cap of {} min spent after {:.0} s of run", ROW_CAP.as_secs() / 60, t.ran),
        _ => String::new(),
    }
}

/// The verdict of one gate: its needs first, then the run.
pub fn decide(gate: &Gate, exec: &dyn Exec, subject: &Subject) -> Row {
    decide_with(gate, exec, Limits { stall: QUEUE_STALL }, subject, &mut |_| {})
}

/// [`decide`], telling `seen` how the run ended (its queue and run time) before the row is made.
pub fn decide_with(gate: &Gate, exec: &dyn Exec, limits: Limits, subject: &Subject, seen: &mut dyn FnMut(&Done)) -> Row {
    match &gate.need {
        Need::Tool(t) if !exec.has_tool(t) => {
            return Row::not_measured(
                format!("{t} is not installed"),
                format!(
                    "install it (`cargo install {t} --locked`), then re-run `./dev check --pre-push`; an agent reports this instead (ER-33)"
                ),
            );
        }
        _ => {}
    }
    let started = Instant::now();
    let result = exec.run(gate, limits);
    if let Ok(done) = &result {
        seen(done);
    }
    // The run time of a step that went through heavy; the wall time (queue included) only when there is no timing.
    let secs = |d: &Done| d.timing.map_or_else(|| started.elapsed().as_secs_f64(), |t| t.ran);
    let log = result.as_ref().ok().and_then(|d| d.log.clone());
    let mut row = match result {
        Err(e) => Row::not_measured(e, "install the program, then re-run `./dev check --pre-push`"),
        // The command never ran. Not measured, never a pass or a failure (ADR 0102 on ADR 0089's rows).
        Ok(done) if done.never_ran() => Row::not_measured(
            format!("{}: {}, so nothing was measured", gate.rerun(), done.how),
            format!(
                "look for another push of this checkout (`./dev load`), and re-run `./dev check --pre-push --only {}` when it has ended; an agent reports this (ER-33)",
                first_word(&gate.id)
            ),
        ),
        // The watchdog ended it: the step made no progress. Not measured, never a finding or a pass; the row names the step, the last
        // output line and how long nothing moved.
        Ok(done) if matches!(done.ending, Ending::Stuck { .. }) => Row::not_measured(
            format!(
                "stuck: {} was stopped by the watchdog ({}); last output line: {}{}",
                gate.rerun(),
                done.how,
                done.last_line(),
                done.log.as_ref().map_or(String::new(), |l| format!("; output so far in {l}"))
            ),
            format!(
                "read the log, then re-run it alone: {} (a step the watchdog stops is hung or deadlocked, not a finding in your change); an agent reports it (ER-33)",
                gate.rerun()
            ),
        )
        .ended_by_guard(done.ended_by()),
        // `run --stall` ended it: nothing moved and nothing computed for the row's hang limit. Not measured, never a pass.
        Ok(done) if done.ending == Ending::Hung => Row::not_measured(
            format!(
                "{}: {}{}",
                gate.rerun(),
                done.how,
                done.log.as_ref().map_or(String::new(), |l| format!("; output so far in {l}"))
            ),
            format!(
                "read the log, check the local sccache server (`./dev sccache env`; a hung server stalls every compile) and other agents' load, then re-run it alone: {} (it is hung, not a finding in your change); an agent reports it (ER-33)",
                gate.rerun()
            ),
        )
        .ended_by_guard(done.ended_by()),
        Ok(done) if done.cut_short() => Row::not_measured(
            format!(
                "{} ({}{}) before it finished{}",
                gate.rerun(),
                done.how,
                run_limit_note(&done),
                done.log.as_ref().map_or(String::new(), |l| format!("; output so far in {l}"))
            ),
            format!(
                    "re-run it alone: {} (a row may run {} min from the moment it starts)",
                    gate.rerun(),
                    ROW_CAP.as_secs() / 60
                )
        )
        .ended_by_guard(done.ended_by()),
        // A `./dev` child's own contract (paddock_cli::Exit): 6 is "did not look", never a finding (ER-33). The child's tail is the reason.
        Ok(done) if !done.success && gate.child_builds && done.how == format!("exit {}", paddock_cli::Exit::NotMeasured as i32) => {
            Row::not_measured(
                format!(
                    "{} ({}, not measured): {}{}",
                    gate.rerun(),
                    done.how,
                    done.tail.trim_end().replace('\n', " | "),
                    done.log.as_ref().map_or(String::new(), |l| format!("; full output {l}"))
                ),
                format!(
                    "do what the child's `Next step` above says (a generator whose precondition is missing is not a finding in your change), then re-run alone: {}; an agent reports this (ER-33)",
                    gate.rerun()
                ),
            )
        }
        Ok(done) => {
            let hint = gate.next.clone();
            let full = done.log.as_ref().map_or(String::new(), |l| format!(" Full output: {l}."));
            // A failed step that ran nextest names its failed tests and first panic, read from its whole output by the one nextest
            // reader (ER-42): the tail alone often ends in the summary, and the exit code says nothing (2026-11-24).
            let (text, unread) = match done.log.as_ref().filter(|_| !done.success).map(std::fs::read) {
                Some(Ok(b)) => (Some(String::from_utf8_lossy(&b).into_owned()), None),
                Some(Err(e)) => (None, Some(e)),
                None => (None, None),
            };
            let seen = text.as_deref().and_then(crate::nextest_log::seen);
            let mut cause = format!("{} ({})", gate.rerun(), done.how);
            if let Some(e) = unread {
                cause.push_str(&format!("; what failed in it is not known, its log cannot be read: {e}"));
            }
            if let Some(s) = &seen {
                if !s.failed.is_empty() {
                    cause.push_str(&format!("; failed tests: {}", s.failed.join(", ")));
                }
                if let Some(p) = &s.first_panic {
                    cause.push_str(&format!("; first panic: {p}"));
                }
            }
            let mut row = Row::from_run(&gate.id, subject, &done, cause, secs(&done));
            if let Some(s) = seen {
                row.failed_tests = s.failed;
                row.first_panic = s.first_panic;
            }
            if !done.success {
                row.tail = done.tail.trim_end().to_string();
                row.next = format!("{hint}. Re-run alone: {}.{full}", gate.rerun());
                // A host-test row that failed only by FLAKY tests (failed once, passed the one retry) is graded against the change's
                // reach (ER-12, user decision 292).
                if let (Some(grading), Some(text)) = (&gate.flaky, &text) {
                    row = flaky_graded(row, grading, text, gate, subject);
                }
            } else if let Some(file) = exec.not_measured_file(gate) {
                // nextest passed, but a test may have recorded that it could not look (`paddock_testkit::not_measured`): the run
                // measured less than it asked for, which is never a pass (ER-33). A failed test stays a failure above.
                row = not_measured_by_tests(row, &file, gate, exec.has_test_browser());
            }
            row
        }
    };
    row.warnings = log.as_deref().map(warnings_in).unwrap_or_default();
    row.log = log;
    row
}

/// The `::warning` lines of the log at `path`, each once. A log that cannot be read is one itself: what a step warned about is then not known.
fn warnings_in(path: &str) -> Vec<String> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => {
            return vec![format!(
                "::warning::what this row warned about is not known, its log cannot be read: {path}: {e}"
            )];
        }
    };
    let mut found: Vec<String> = Vec::new();
    for line in String::from_utf8_lossy(&bytes).lines().map(str::trim) {
        if line.starts_with("::warning") && !found.iter().any(|f| f == line) {
            found.push(line.to_string());
        }
    }
    found
}

/// The failed host-test `row` read against the change's reach (ER-12, user decision 292, [`super::flaky`]): FLAKY tests outside it
/// alone make the row a pass that carries them (reported and filed by the caller), one inside it keeps the failure and names it, a
/// reach that cannot be told is not measured, and any other failure is unchanged.
fn flaky_graded(row: Row, grading: &super::flaky::Grading, text: &str, gate: &Gate, subject: &Subject) -> Row {
    use super::flaky::Verdict;
    let named = |items: &[super::flaky::Outside]| {
        items
            .iter()
            .map(|o| format!("{} ({})", o.test, o.why))
            .collect::<Vec<_>>()
            .join("; ")
    };
    match super::flaky::grade(grading, text) {
        Verdict::NotFlakyOnly => row,
        Verdict::Blocks(items) => {
            let cause = format!("{}; FLAKY test(s) inside this change's reach: {}", row.reason(), named(&items));
            let mut out = Row::failed(&gate.id, subject, cause, row.tail, row.next, row.secs);
            out.log = row.log;
            out
        }
        Verdict::NotMeasured(why) => {
            let mut out = Row::not_measured(
                why,
                format!(
                    "run `./dev plan origin/main --explain` to see why the reach is unknown, or re-run alone: {}; this is not a finding in your change (ER-33)",
                    gate.rerun()
                ),
            );
            out.secs = row.secs;
            out.log = row.log;
            out
        }
        Verdict::Outside(items) => {
            let o = measure(check_id(&gate.id), subject.clone(), tool(), UnixSeconds::now(), || Ok(Vec::new()));
            let mut out = Row::plain(o, row.secs, String::new(), String::new());
            out.flaky_outside = items;
            out.log = row.log;
            out
        }
    }
}

/// The variable that names the test browser (`paddock_chromium::discover::TEST_BROWSER_ENV`; this tool does not depend on the driver).
const TEST_BROWSER_VAR: &str = "CHROMIUM_TEST_PATH";

/// The nextest test group of the tests that need a real browser: `crates/.config/nextest.toml` is the one place that says which they are.
pub const BROWSER_GROUP: &str = "real-browser";

/// The one workspace whose real-browser tests CI runs on every OS and fails without the browser (ci.yml's `crate` job,
/// `PADDOCK_REQUIRE_TEST_BROWSER`; `tests/it/browser_tests_in_ci.rs` checks it). An app's group of the same name is not CI's here: an
/// inactive app runs nothing in CI.
pub const BROWSER_WORKSPACE: &str = "crates";

/// Whether the recorded test is CI's to run and not this push's: a real-browser test of [`BROWSER_WORKSPACE`] on a machine that was
/// given no test browser (ER-14: a local test installs none).
fn ci_owned(r: &paddock_env::not_measured::Record, gate: &Gate, browser: bool) -> bool {
    !browser && r.group == BROWSER_GROUP && gate.flaky.as_ref().is_some_and(|f| f.workspace == BROWSER_WORKSPACE)
}

/// What the not-measured file of a run says: `Some((reason, next step))` when a test recorded that it could not look or the file cannot
/// be read (never a pass, ER-33), `None` for a clean read (an absent file is a run no test asked about).
fn unmeasured_by(read: std::io::Result<paddock_env::not_measured::Read>, file: &Path) -> Option<(String, String)> {
    match read {
        Ok(read) if read.is_clean() => None,
        Ok(read) => {
            let next = read
                .records
                .iter()
                .map(|r| r.next.as_str())
                .find(|n| !n.is_empty())
                .unwrap_or(DEFAULT_NEXT)
                .to_string();
            Some((read.summary(), next))
        }
        Err(e) => Some((
            format!(
                "not measured: the not-measured file {} cannot be read ({e}), so what the tests recorded is unknown",
                file.display()
            ),
            String::new(),
        )),
    }
}

/// `row` (a run nextest passed) read against the run's not-measured file ([`unmeasured_by`]): `not measured: <n> tests
/// (<names>)` when a test recorded itself or the file cannot be read, else `row`, with the tests that are CI's ([`ci_owned`]) named.
fn not_measured_by_tests(mut row: Row, file: &Path, gate: &Gate, browser: bool) -> Row {
    let mut read = paddock_env::not_measured::read(file);
    if let Ok(read) = &mut read {
        let (theirs, ours) = std::mem::take(&mut read.records)
            .into_iter()
            .partition(|r| ci_owned(r, gate, browser));
        read.records = ours;
        row.ci_owned = paddock_env::not_measured::Read {
            records: theirs,
            unreadable: 0,
        }
        .names();
    }
    let Some((reason, next)) = unmeasured_by(read, file) else {
        return row;
    };
    let next = if next.is_empty() {
        format!("re-run {}", gate.rerun())
    } else {
        format!("{next}; then re-run {}", gate.rerun())
    };
    let mut out = Row::not_measured(reason, next);
    out.secs = row.secs;
    out.log = row.log;
    out
}

/// What a record with no next step says to do (the kit's own default, kept in words here: the tool does not depend on the kit).
const DEFAULT_NEXT: &str = "make the test's precondition true (its reason is above) and run the test again";

/// How a run is bounded.
pub struct RunOpts<'a> {
    /// How long a step's wait for its build folder may go without progress ([`QUEUE_STALL`]). No total is shared by the rows.
    pub queue_stall: Duration,
    /// Set by SIGINT or SIGTERM: nothing more starts.
    pub stop: &'a AtomicBool,
    /// What the run is about (the commit and its tree): the evidence of every pass.
    pub subject: &'a Subject,
    /// The reuse of green results ([`super::reuse`]); `None`: off (`--no-reuse`, `PADDOCK_NO_REUSE`) or a test without it.
    pub reuse: Option<&'a super::reuse::Reuse>,
}

/// Every planned row decided, all at once (one worker per row: [`crate::fan_out::one_per_item`]), lowest rank first; the result keeps the planned order. The default stall limit,
/// never stopped.
pub fn run_all(planned: &[Planned], exec: &dyn Exec, subject: &Subject) -> Vec<(String, Row)> {
    run_all_with(
        planned,
        exec,
        &RunOpts {
            queue_stall: QUEUE_STALL,
            stop: &AtomicBool::new(false),
            subject,
            reuse: None,
        },
    )
}

fn row_id(p: &Planned) -> &str {
    match p {
        Planned::Run(g) => &g.id,
        Planned::Skip { id, .. } | Planned::NotMeasured { id, .. } | Planned::Broken { id, .. } => id,
    }
}

/// [`run_all`] with its bounds. A gate that panics, one that never ran and one a guard or a signal cut off are "not measured",
/// never a pass.
pub fn run_all_with(planned: &[Planned], exec: &dyn Exec, opts: &RunOpts) -> Vec<(String, Row)> {
    run_all_timed(planned, exec, opts).0
}

/// Whether a row may start, from [`Turns::next`].
enum Start {
    /// It may run; `concurrent` is the number of heavy steps of this push in flight with it, itself included when it is heavy.
    Go(Limits, usize),
    Interrupted,
    /// A heavy row, and the cheap static row (its id) that is red: it does not start (speed lever 4).
    StaticRed(String),
}

/// The rows left and the heavy steps of the push in flight; no number of them is limited (user decisions 606, 652). Each
/// waits for room by itself before its command starts, one after the other (`paddock_run::room`), and that holds no light row up. Earlier, one heavy step at a time: heavy's slots followed the machine's
/// load (several when it is low), so a second heavy step of the same push would queue behind the first at high load, and that
/// wait could not be told from waiting for other agents (ADR 0102). With one in flight, every second a heavy step queues is time
/// spent waiting for others, and the next heavy step is decided only after the one before has ended. While a heavy step is in
/// flight, a free worker takes the next light row instead of waiting.
struct Turns {
    state: Mutex<TurnState>,
    changed: std::sync::Condvar,
}

/// What [`Turns`] guards.
struct TurnState {
    /// The rows left.
    queue: VecDeque<usize>,
    /// The heavy steps in flight.
    in_flight: usize,
    /// The most heavy steps seen in flight at once.
    peak: usize,
    /// The cheap static rows ([`crate::gate_rows::RowKind::static_first`]) that have not ended yet.
    static_pending: usize,
    /// The first static row that ended red: no heavy row starts after it.
    static_red: Option<String>,
}

/// Whether a planned row builds, itself or in a child: the rows a red static row keeps from starting.
fn is_heavy_work(p: &Planned) -> bool {
    matches!(p, Planned::Run(g) if g.heavy || g.child_builds)
}

/// Whether a planned row is a cheap static row that decides before any heavy row starts.
fn is_static_first(p: &Planned) -> bool {
    matches!(p, Planned::Run(g) if crate::gate_rows::is_static_first(&g.id))
}

impl Turns {
    fn new(order: VecDeque<usize>, planned: &[Planned]) -> Turns {
        // A static row that is also heavy would wait for itself: it never decides first (ER-43).
        let static_pending = planned.iter().filter(|p| is_static_first(p) && !is_heavy_work(p)).count();
        Turns {
            state: Mutex::new(TurnState {
                queue: order,
                in_flight: 0,
                peak: 0,
                static_pending,
                static_red: None,
            }),
            changed: std::sync::Condvar::new(),
        }
    }

    /// The next row a free worker takes, and for a gate that runs whether it may start, with the wait it may spend. `None`: nothing
    /// is left.
    fn next(&self, planned: &[Planned], opts: &RunOpts) -> Option<(usize, Option<Start>)> {
        let heavy = |i: usize| matches!(&planned[i], Planned::Run(g) if g.heavy);
        let mut st = held(&self.state);
        loop {
            if st.queue.is_empty() {
                return None;
            }
            if opts.stop.load(Ordering::SeqCst) {
                let i = st.queue.pop_front()?;
                return Some((i, matches!(planned[i], Planned::Run(_)).then_some(Start::Interrupted)));
            }
            // A heavy row of the push is held back until every cheap static row has ended, and not started at all once one is red.
            let held = st.static_red.is_none() && st.static_pending > 0;
            let eligible = |i: usize| {
                if !is_heavy_work(&planned[i]) {
                    return true;
                }
                st.static_red.is_some() || !held
            };
            if let Some(pos) = st.queue.iter().position(|&i| eligible(i)) {
                let i = st.queue.remove(pos)?;
                if !matches!(planned[i], Planned::Run(_)) {
                    return Some((i, None));
                }
                if is_heavy_work(&planned[i])
                    && let Some(red) = st.static_red.clone()
                {
                    return Some((i, Some(Start::StaticRed(red))));
                }
                if heavy(i) {
                    st.in_flight += 1;
                    st.peak = st.peak.max(st.in_flight);
                }
                let start = Start::Go(Limits { stall: opts.queue_stall }, st.in_flight);
                return Some((i, Some(start)));
            }
            // Only heavy rows are left and the static rows have not ended: woken when one does; the timeout only re-reads the stop flag.
            // clock: matter — how often the stop is looked at; it ends nothing
            st = self
                .changed
                .wait_timeout(st, Duration::from_millis(500))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// A step that [`Turns::next`] let start has ended.
    fn end(&self, heavy: bool) {
        if !heavy {
            return;
        }
        let mut st = held(&self.state);
        st.in_flight = st.in_flight.saturating_sub(1);
        drop(st);
        self.changed.notify_all();
    }

    /// A row has its verdict: a cheap static row that ended lets the heavy rows go (or, red, stops them).
    fn settled(&self, planned: &Planned, row: &Row) {
        if !is_static_first(planned) || is_heavy_work(planned) {
            return;
        }
        let mut st = held(&self.state);
        st.static_pending = st.static_pending.saturating_sub(1);
        if matches!(row.kind(), Kind::Failed | Kind::Broken) && st.static_red.is_none() {
            st.static_red = Some(row_id(planned).to_string());
        }
        drop(st);
        self.changed.notify_all();
    }

    /// The most heavy steps that were in flight at once.
    fn peak(&self) -> usize {
        held(&self.state).peak
    }
}

/// [`run_all_with`], and the waiting and run time of every row that went through `run`. A row's run time is its own: the rows share
/// no total, and how long a step waited for a free machine is reported apart and never counted as run time.
pub fn run_all_timed(planned: &[Planned], exec: &dyn Exec, opts: &RunOpts) -> (Vec<(String, Row)>, BTreeMap<String, Timing>) {
    let d = run_all_detailed(planned, exec, opts);
    (d.rows, d.timings)
}

/// Everything one run measured: the rows, the waiting and run time of the steps that went through `run`, how many heavy steps were in
/// flight when each row started (itself included), and the most heavy steps in flight at once (never above the limit).
pub struct RunDetail {
    /// The verdict of every planned row, in the planned order.
    pub rows: Vec<(String, Row)>,
    /// Queue and run seconds of every row that went through `heavy`.
    pub timings: BTreeMap<String, Timing>,
    /// Heavy steps in flight at the start of each row that ran a command (a light row counts the heavy steps beside it).
    pub concurrency: BTreeMap<String, usize>,
    /// The most heavy steps in flight at once.
    pub peak_heavy: usize,
}

/// [`run_all_timed`] with the concurrency of every row.
pub fn run_all_detailed(planned: &[Planned], exec: &dyn Exec, opts: &RunOpts) -> RunDetail {
    let mut order: Vec<usize> = (0..planned.len()).collect();
    order.sort_by_key(|&i| match &planned[i] {
        Planned::Run(g) => g.rank,
        _ => 0,
    });
    let turns = Turns::new(order.into_iter().collect::<VecDeque<_>>(), planned);
    let timings = Mutex::new(BTreeMap::<String, Timing>::new());
    let concurrency = Mutex::new(BTreeMap::<String, usize>::new());
    let results: Vec<Mutex<Option<Row>>> = planned.iter().map(|_| Mutex::new(None)).collect();
    std::thread::scope(|s| {
        for _ in 0..crate::fan_out::one_per_item(planned.len()) {
            s.spawn(|| {
                while let Some((i, start)) = turns.next(planned, opts) {
                    let v = match &planned[i] {
                        Planned::Run(g) => match start.unwrap_or(Start::Interrupted) {
                            Start::Interrupted => Row::not_measured(
                                "the push was interrupted before it started",
                                format!("re-run `./dev check --pre-push --only {}`", first_word(&g.id)),
                            ),
                            Start::StaticRed(red) => Row::skipped(SkipReason::NotHere(NotHere::StaticRed(red))),
                            Start::Go(limits, in_flight) => {
                                held(&concurrency).insert(g.id.clone(), in_flight);
                                let key = match opts.reuse.map(|r| r.lookup(g)) {
                                    Some(super::reuse::Lookup::Hit(green)) => {
                                        turns.end(g.heavy);
                                        let row = Row::reused(&g.id, opts.subject, green);
                                        turns.settled(&planned[i], &row);
                                        *held(&results[i]) = Some(row);
                                        continue;
                                    }
                                    Some(super::reuse::Lookup::Miss(k)) => k,
                                    None => None,
                                };
                                let mut seen = |d: &Done| {
                                    if let Some(t) = d.timing {
                                        held(&timings).insert(g.id.clone(), t);
                                    }
                                };
                                let row = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                                    decide_with(g, exec, limits, opts.subject, &mut seen)
                                }))
                                .unwrap_or_else(|_| {
                                    Row::not_measured(
                                        "the gate's runner crashed",
                                        "report this with the command that ran; re-run it alone",
                                    )
                                });
                                if let (Some(r), Some(k)) = (opts.reuse, &key) {
                                    r.store(g, k, &row);
                                }
                                turns.end(g.heavy);
                                row
                            }
                        },
                        Planned::Skip { reason, .. } => Row::skipped(reason.clone()),
                        Planned::NotMeasured { reason, next, .. } => Row::not_measured(reason.clone(), next.clone()),
                        Planned::Broken { cause, next, .. } => Row::broken(cause.clone(), next.clone()),
                    };
                    turns.settled(&planned[i], &v);
                    *held(&results[i]) = Some(v);
                }
            });
        }
    });
    let rows = planned
        .iter()
        .zip(results)
        .map(|(p, r)| {
            let mut v = r.into_inner().unwrap_or_else(PoisonError::into_inner).unwrap_or_else(|| {
                Row::not_measured(
                    "the gate never ran",
                    "re-run `./dev check --pre-push`; if it happens again, report it",
                )
            });
            // Here, where every row passes: one that could not start only warns too.
            v.only_warns = crate::gate_rows::only_warns(row_id(p));
            (row_id(p).to_string(), v)
        })
        .collect();
    RunDetail {
        rows,
        timings: timings.into_inner().unwrap_or_else(PoisonError::into_inner),
        concurrency: concurrency.into_inner().unwrap_or_else(PoisonError::into_inner),
        peak_heavy: turns.peak(),
    }
}

/// The 1-minute load average from `uptime`'s text (`load averages: 21.92 22.50 17.34` or `load average: 1.0, 2.0, 3.0`).
pub fn parse_load(uptime: &str) -> Option<f64> {
    let rest = uptime.split("load average").nth(1)?;
    let rest = rest.trim_start_matches('s').trim_start_matches(':').trim();
    rest.split(|c: char| c.is_whitespace() || c == ',')
        .next()?
        .replace(',', ".")
        .parse()
        .ok()
}

/// The real machine: processes through [`ToolCall`] (bounded, environment listed, output in a file per gate).
pub struct RealExec {
    /// The repository root.
    pub root: PathBuf,
    /// The caller's environment.
    pub env: HashMap<String, String>,
    /// Where each gate's whole output goes (one `.log` per gate).
    pub logs: PathBuf,
    /// Set by SIGINT or SIGTERM: the running gates' process trees are ended.
    pub stop: Arc<AtomicBool>,
    /// The local sccache wrapper for the gates that compile (`None`: off, or CI; [`crate::local_sccache`]).
    pub wrapper: crate::local_sccache::Lazy,
    /// What ends a step that has stopped making progress ([`super::watchdog`]); [`super::watchdog::Never`] leaves it to the row cap.
    pub watchdog: Arc<dyn Watchdog>,
    /// What one started row may run ([`ROW_CAP`]); a test sets a short one.
    pub row_cap: Duration,
    /// How long another run may honestly hold a build folder: a row of its own to its end ([`ROW_CAP`]) and what it writes down then.
    pub folder_limit: Duration,
    /// The state folder of this checkout (`<git common dir>/paddock-pre-push`): the history and the build-folder locks live in it. Given
    /// by the caller, never derived from the logs folder (review P2-2: a test's logs folder gave a lock file in `$TMPDIR`).
    pub state: PathBuf,
    /// Makes a row's log; a test gives one that cannot be written.
    pub open_log: fn(&Path) -> std::io::Result<std::fs::File>,
    /// What `run` is told of this repository ([`crate::run_step::around`]): its folders, and the `TMPDIR` of the rows.
    pub around: Around,
}

/// The caller's variables a row that runs CI's own tests ([`Gate::ci_env`]) gets: CI's job environment ([`crate::ci_run::job_env`],
/// the one definition `ci run` uses) less every secret ([`crate::child_env::is_secret`]: a developer's `GITEA_TOKEN` stays out).
pub(crate) fn ci_test_env_names(env: &HashMap<String, String>) -> Vec<String> {
    let mut names: Vec<String> = crate::ci_run::job_env(env)
        .into_keys()
        .filter(|k| !crate::child_env::is_secret(k))
        .collect();
    names.sort();
    names
}

fn slug(id: &str) -> String {
    id.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// The log's file name for a gate id: a short readable prefix plus a hash of the whole id, so it stays well under the 255 bytes
/// of a file name however many workspaces the id names, and two ids never share a log. The full id goes to the `.id` file beside it.
fn log_name(id: &str) -> String {
    use sha2::{Digest, Sha256};
    let prefix: String = slug(id).chars().take(48).collect();
    let hash: String = Sha256::digest(id.as_bytes()).iter().take(6).map(|b| format!("{b:02x}")).collect();
    format!("{prefix}-{hash}")
}

impl RealExec {
    /// The Windows cross-compile environment for a `cargo xwin ...` row, prepared once per process under one lock ([`super::xwin_env`]).
    /// `Ok(None)` for any other row; `Err` (the row is not measured, with this cause) when the preparation failed: no fallback into the
    /// race the preparation exists to avoid.
    fn xwin_prepared(&self, gate: &Gate) -> Result<Option<Vec<(String, String)>>, String> {
        if !crate::cargo_target::is_cargo(&gate.program) || super::xwin_env::plain_cargo_args(&gate.args).is_none() {
            return Ok(None);
        }
        // In the checkout's own state folder (every worktree of the repository shares it, as the build-folder locks of this gate do).
        let lock = self.state.join("xwin-cache.lock");
        std::fs::create_dir_all(&self.state).map_err(|e| format!("the state folder {} cannot be made: {e}", self.state.display()))?;
        let stop = || self.stop.load(Ordering::SeqCst);
        let wait = LockWait::new(&lock, "cargo xwin env").until(&stop);
        let prepared = super::xwin_env::environment(wait, &|l| eprintln!("{l}"), || {
            let call = ToolCall::new("cargo")
                .args(["xwin", "env", "--target", "x86_64-pc-windows-msvc"])
                .pass(crate::child_env::PASS.iter().copied())
                .cwd(self.root.clone())
                .builds()
                .cancel_on(Arc::clone(&self.stop));
            let ran = call.run(&self.env, &mut std::io::sink())?;
            if ran.success {
                ran.stdout
            } else {
                Err(format!("cargo xwin env failed ({})", ran.how))
            }
        });
        match prepared {
            Ok(v) => Ok(Some(v.clone())),
            Err(why) => Err(format!(
                "the Windows environment could not be prepared ({why}). Next step: run `cargo xwin env --target x86_64-pc-windows-msvc` by hand, then push again"
            )),
        }
    }

    /// The command of a row, with its environment.
    fn call(&self, gate: &Gate) -> ToolCall {
        // Cargo's JSON messages are the progress of a build row (the diagnostics stay rendered on stderr); the command a person re-runs
        // (`Gate::rerun`) has no such flag.
        let gate_args = if gate.progress == Progress::CargoJson && crate::cargo_target::is_cargo(&gate.program) {
            with_cargo_json(&gate.args)
        } else {
            gate.args.clone()
        };
        // A Windows Clippy row runs plain `cargo clippy --target ...` with the environment `cargo xwin env` printed once (under one lock):
        // `cargo xwin` itself would rewrite the user's shared cache folder at every start, and the rows start together.
        // conformance: dropped-error — `run` asked the same before, and without an answer the row did not come here
        let xwin = self.xwin_prepared(gate).ok().flatten();
        let gate_args = match xwin.as_ref().and_then(|_| super::xwin_env::plain_cargo_args(&gate_args)) {
            Some(plain) => plain,
            None => gate_args,
        };
        let call = ToolCall::new(gate.program.clone()).args(gate_args);
        let call = if gate.ci_env {
            call.pass(ci_test_env_names(&self.env))
        } else {
            call.pass(crate::child_env::PASS.iter().copied())
        };
        let mut call = call.cwd(self.root.join(&gate.cwd));
        if let Some(prepared) = &xwin {
            call = super::xwin_env::apply(call, prepared, self.env.get("PATH").map_or("", String::as_str));
        }
        for (k, v) in &gate.env {
            call = call.env(k, v);
        }
        // A row that runs nextest tells its tests where to record that they could not measure (`paddock_env::not_measured`); the gate
        // reads the file when the run ends ([`decide_with`]). The file is the run's own: an earlier run's is cleared first.
        if let Some(file) = self.not_measured_file(gate) {
            crate::look::done_with(&file);
            call = call.env(paddock_env::not_measured::VAR, file.to_string_lossy().to_string());
        }
        // A cargo gate that names its build folder as configuration never also gets it as a variable (the variable would win over
        // the configuration and sccache hashes it), and compiles through the local sccache when there is one.
        let hands_folder = gate.env.iter().any(|(k, _)| k == crate::ci_run::GATE_TARGET_DIR);
        if hands_folder || (crate::cargo_target::is_cargo(&gate.program) && crate::cargo_target::names_target_dir(&gate.args)) {
            call = call.without("CARGO_TARGET_DIR").without("CARGO_BUILD_TARGET_DIR");
            // The folder is kept: cargo marks what the row uses of it, so that the rest can go one day.
            let (marks, on) = devkit_build_sweep::marks::VARIABLE;
            call = call.env(marks, on);
            if gate.heavy {
                // No cache for this build: the worktree's own cargo configuration names the shim, which would use a server that got no
                // answer (decision 815 of 2026-12-20), so the shim is told.
                call = crate::local_sccache::apply_or_off(call, self.wrapper.get(), &self.env);
            }
        }
        call
    }
}

/// In a unit test the dev binary ([`crate::tool_cache::self_exe`]) is the test harness itself: started as a gate, `<harness> gates
/// check` is a nested run of every unit test whose name holds `gates` or `check` (about 335), 10 s alone and over 30 s under load,
/// with the fixture repository as its folder (2026-11-18, `a_delete_only_push_and_an_explicit_base_never_use_evidence` stopped at
/// nextest's 60 s twice in a row). Refused with its cause, so a test that reaches the real executor fails fast and named.
#[cfg(test)]
fn harness_as_gate(program: &str) -> Option<String> {
    let me = std::env::current_exe().ok()?;
    (Path::new(program) == me)
        .then(|| format!("a unit test would start its own test binary ({program}) as a gate: give command_in a fake executor (exec::Exec)"))
}

/// The agent name of one heavy step of this process: `pre-push-<pid>-<n>`.
fn step_name() -> String {
    static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    format!("pre-push-{}-{}", std::process::id(), N.fetch_add(1, Ordering::SeqCst))
}

/// What a folder of run logs keeps. The newest `newest` folders always stay. Of the older ones a folder stays while it is younger than
/// `max_age`, and while all the folders together are not over `max_bytes` (when there is a limit): the oldest go first. It only ever
/// keeps MORE than "the newest `newest`", never fewer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Retention {
    /// The folders that always stay.
    pub newest: usize,
    /// How old a folder beyond them may be and stay (`ZERO`: none stays).
    pub max_age: std::time::Duration,
    /// The most bytes all the folders together may take before the oldest go (beyond the newest `newest`); `None`: no limit.
    pub max_bytes: Option<u64>,
}

impl Retention {
    /// Only the newest `newest` folders stay (the push gate's rule).
    pub const fn newest_only(newest: usize) -> Retention {
        Retention {
            newest,
            max_age: std::time::Duration::ZERO,
            max_bytes: None,
        }
    }
}

/// The indexes of `entries` (oldest first: modified time and size in bytes) that `r` lets go at `now`. Pure: the clock is passed in.
pub fn retention_drops(entries: &[(std::time::SystemTime, u64)], r: &Retention, now: std::time::SystemTime) -> Vec<usize> {
    let candidates = entries.len().saturating_sub(r.newest);
    let mut dropped = vec![false; entries.len()];
    for (i, (modified, _)) in entries.iter().enumerate().take(candidates) {
        let age = now.duration_since(*modified).unwrap_or_default();
        dropped[i] = age >= r.max_age;
    }
    if let Some(cap) = r.max_bytes {
        let mut total: u64 = entries.iter().zip(&dropped).filter(|(_, d)| !**d).map(|(e, _)| e.1).sum();
        for (i, (_, size)) in entries.iter().enumerate().take(candidates) {
            if total <= cap {
                break;
            }
            if !dropped[i] {
                dropped[i] = true;
                total = total.saturating_sub(*size);
            }
        }
    }
    dropped.iter().enumerate().filter(|(_, d)| **d).map(|(i, _)| i).collect()
}

/// The bytes under `dir` (files only; a link is not followed), and what of it could not be read: the real size is then larger.
fn folder_bytes(dir: &Path) -> (u64, Vec<String>) {
    let (mut bytes, mut unread, mut todo) = (0, Vec::new(), vec![dir.to_path_buf()]);
    while let Some(dir) = todo.pop() {
        let mut look = || -> std::io::Result<()> {
            for e in std::fs::read_dir(&dir)? {
                let e = e?;
                let kind = e.file_type()?;
                if kind.is_dir() {
                    todo.push(e.path());
                } else if kind.is_file() {
                    bytes += e.metadata()?.len();
                }
            }
            Ok(())
        };
        if let There::NotKnown(e) = there(look()) {
            unread.push(format!("{}: {e}", dir.display()));
        }
    }
    (bytes, unread)
}

/// Deletes all but the newest `keep` run folders under `root` (each push run has its own log folder): a folder at a time, by exact
/// path, through the one guarded remover. A folder that cannot be removed stays. So does one of which it cannot be read whether its run still
/// goes on; both are said on the error output.
pub fn prune_run_logs(root: &Path, keep: usize) {
    prune_run_logs_aged(root, &Retention::newest_only(keep));
}

/// [`prune_run_logs`] with a [`Retention`]: the newest folders and the younger ones stay, within the size limit.
pub fn prune_run_logs_aged(root: &Path, keep: &Retention) {
    prune_run_logs_with(
        root,
        keep,
        &paddock_proc::ProcessId::recorded_presence,
        // conformance: pid-liveness — the process table alone is the point: the recorded start is what a clock step breaks; a reused pid only keeps a record up to a week
        &|pid| paddock_proc::presence(pid),
        cfg!(target_os = "linux"),
        std::time::SystemTime::now(),
        &mut |line| eprintln!("::warning::run logs: {line}"),
    );
}

fn prune_run_logs_with(
    root: &Path,
    keep: &Retention,
    recorded: &dyn Fn(u32, i64) -> paddock_proc::Presence,
    alive: &dyn Fn(u32) -> paddock_proc::Presence,
    linux: bool,
    now: std::time::SystemTime,
    say: &mut dyn FnMut(String),
) {
    let now_ms = now
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    // A folder whose owner (the pid that made it) still runs is a push in progress: never pruned, whatever its age. `Err`: that is not known.
    let owner_runs = |dir: &Path| -> std::io::Result<bool> {
        let file = dir.join("owner");
        let text = match there(std::fs::read_to_string(&file)) {
            There::Yes(text) => text,
            // `claim_run_logs` writes it right after it has made the folder: without one it is a folder from before there were owners, or one
            // that could not be claimed, and nothing else ever says who has it.
            There::No => return Ok(false),
            There::NotKnown(e) => return Err(e),
        };
        let written_ms = std::fs::metadata(&file)?
            .modified()?
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
        let within_a_week = now_ms.saturating_sub(written_ms) <= crate::tool_cache::FOREIGN_HOLD_MAX_AGE_MS;
        let Some(pid) = text.split_once('\n').and_then(|(l, _)| l.trim().parse::<u32>().ok()) else {
            // `claim_run_logs` makes the file and then fills it, so a full disk leaves it empty or cut while the run goes on: a number without
            // the end of its line may be the start of another. No run lasts a week.
            return Ok(within_a_week);
        };
        // Gone only when the process table says so; unreadable counts as running (never pruned on a failed read).
        // ADR 0136 P10: on Linux a recorded start that says gone while the pid runs may be a clock step: kept for a week.
        Ok(recorded(pid, written_ms) != paddock_proc::Presence::Gone
            || (linux && alive(pid) != paddock_proc::Presence::Gone && within_a_week))
    };
    const NEXT: &str = "Give this user the right to read it, or delete it by hand when no push and no landing runs";
    let read = match there(std::fs::read_dir(root)) {
        There::Yes(read) => read,
        There::No => return,
        There::NotKnown(e) => {
            return say(format!(
                "{} cannot be listed ({e}), so nothing in it is removed. {NEXT}",
                root.display()
            ));
        }
    };
    let mut dirs: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for e in read {
        let seen = e.and_then(|e| Ok((e.file_type()?.is_dir(), e.metadata()?.modified()?, e.path())));
        match there(seen) {
            There::Yes((true, time, path)) => dirs.push((time, path)),
            There::Yes(_) | There::No => {}
            There::NotKnown(e) => say(format!(
                "something in {} cannot be looked at ({e}), so it stays. {NEXT}",
                root.display()
            )),
        }
    }
    dirs.sort();
    // The sizes are measured only when there is a limit to hold (the push gate's folders are not walked).
    let sizes: Vec<(std::time::SystemTime, u64)> = dirs
        .iter()
        .map(|(time, dir)| {
            let (bytes, unread) = if keep.max_bytes.is_some() {
                folder_bytes(dir)
            } else {
                (0, Vec::new())
            };
            if let Some(why) = unread.first() {
                say(format!(
                    "the size of {} is not known whole ({why}), so more may stay than the limit allows. {NEXT}",
                    dir.display()
                ));
            }
            (*time, bytes)
        })
        .collect();
    for i in retention_drops(&sizes, keep, now) {
        let d = &dirs[i].1;
        match owner_runs(d) {
            Ok(false) => {}
            Ok(true) => continue,
            Err(e) => {
                say(format!(
                    "whether the run of {} still goes on is not known, its owner file cannot be read ({e}), so it stays. {NEXT}",
                    d.display()
                ));
                continue;
            }
        }
        if let Err(e) = crate::safe_remove::remove_under(root, d, None) {
            say(format!(
                "{} cannot be removed ({e}), so what is left of it stays. Delete it by hand when no push and no landing runs",
                d.display()
            ));
        }
    }
}

/// Marks `dir` (this run's log folder) as a push in progress: its owner file holds this process's pid. Best effort: without it the run goes on, and
/// that is said on the error output.
pub fn claim_run_logs(dir: &Path) {
    if let Err(e) = claim(dir) {
        eprintln!(
            "::warning::run logs: {} does not say that this run uses it ({e}), so a later push may remove it while this run goes on. Next step: \
             make room there and see that this user may write there",
            dir.display()
        );
    }
}

fn claim(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join("owner"), format!("{}\n", std::process::id()))
}

/// A token no other run has: process id and clock.
pub fn run_token() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("{:x}-{nanos:x}", std::process::id())
}

/// Why the real executor makes nothing ready, or `None` when it does: a CI job's own steps prepare its tree (the runners set `CI`, and
/// Gitea's and GitHub's act runners their own variable), and a test run never installs or builds on the machine (ER-14, ER-45). The same
/// facts `disk::self_clean` reads.
pub fn readiness_skipped(env: &dyn Fn(&str) -> Option<String>) -> Option<&'static str> {
    let on = |k: &str| env(k).is_some_and(|v| !matches!(v.trim().to_ascii_lowercase().as_str(), "" | "0" | "false"));
    if ["CI", "GITHUB_ACTIONS", "GITEA_ACTIONS"].iter().any(|k| on(k)) {
        return Some("this is a CI job: its own steps prepare the tree");
    }
    if crate::ci_server::under_test(env) {
        return Some("this is a test run: a test never installs or builds on the machine (ER-14, ER-45)");
    }
    None
}

impl Exec for RealExec {
    fn readiness(&self) -> Result<&dyn crate::prerequisites::before_rows::Readiness, &'static str> {
        match readiness_skipped(&|k| self.env.get(k).cloned()) {
            Some(why) => Err(why),
            None => Ok(&crate::prerequisites::before_rows::RealReady),
        }
    }
    fn has_tool(&self, program: &str) -> bool {
        on_path(&self.env, program)
    }

    fn has_test_browser(&self) -> bool {
        self.env.get(TEST_BROWSER_VAR).is_some_and(|v| !v.is_empty())
    }

    fn not_measured_file(&self, gate: &Gate) -> Option<PathBuf> {
        gate.reads_not_measured.then(|| {
            self.logs
                .join(format!("{}.{}", log_name(&gate.id), paddock_env::not_measured::FILE_NAME))
        })
    }

    fn load(&self) -> Option<f64> {
        let ran = ToolCall::new("uptime").run(&self.env, &mut std::io::sink());
        // Windows has no such program, and there is nothing to repair there.
        if cfg!(windows) {
            return None;
        }
        parse_load(&or_warn(ran.and_then(|r| r.stdout), "the load of this machine is not known")?)
    }

    fn run(&self, gate: &Gate, limits: Limits) -> Result<Done, String> {
        #[cfg(test)]
        if let Some(why) = harness_as_gate(&gate.program) {
            return Err(why);
        }
        crate::test_cost::charge_argv("pre_push::exec (gate row)", &gate.program, &gate.args)?;
        // A Windows Clippy row whose environment could not be prepared is not measured, with the cause.
        self.xwin_prepared(gate)?;
        std::fs::create_dir_all(&self.logs).map_err(|e| format!("the folder of the logs cannot be made ({}: {e})", self.logs.display()))?;
        let log = self.logs.join(format!("{}.log", log_name(&gate.id)));
        // The .id file only helps a reader; a failed write never stops the gate.
        let named = std::fs::write(log.with_extension("id"), format!("{}\n", gate.id));
        or_warn(named, &format!("the file that names the row of {} is not written", log.display()));
        // Each step has a name of its own for heavy (`pre-push-<pid>-<n>`), and its log is new: nothing an earlier or another push
        // wrote can be read for this step's lines.
        let name = step_name();
        // The cargo build folder is shared by the clippy and doctest rows of a workspace and by other pushes of this checkout. The wait
        // for it is here and not inside cargo, so it is counted as waiting and said; the lock is held until the step ends.
        let (build_lock, lock_wait) = match gate.build_dir.as_deref().filter(|_| gate.heavy) {
            Some(dir) => match self.lock_build_folder(dir, &gate.id, limits.stall) {
                Ok(held) => held,
                Err((waited, why)) => {
                    return Ok(Done {
                        success: false,
                        how: format!("its build folder is in use by another run of this checkout: {why}"),
                        tail: String::new(),
                        log: None,
                        timing: Some(Timing {
                            queued: waited.as_secs_f64(),
                            ran: 0.0,
                        }),
                        ending: Ending::FolderInUse,
                    });
                }
            },
            None => (BuildLock { held: None }, Duration::ZERO),
        };
        let call = self.call(gate);
        let file = (self.open_log)(&log).map_err(|e| format!("the log of the row cannot be made ({}: {e})", log.display()))?;
        // Which build folder the row holds and how long it waited for it, beside its log (user decision 756b): a row that waits
        // inside cargo for a folder another row builds in shows here which folder it locked (best-effort, like the .id file).
        if let Some(dir) = gate.build_dir.as_deref().filter(|_| gate.heavy) {
            let written = std::fs::write(
                log.with_extension("folder"),
                format!(
                    "build folder {dir}; held: {}; waited for it {:.1} s\n",
                    build_lock.held.is_some(),
                    lock_wait.as_secs_f64()
                ),
            );
            or_warn(written, &format!("the build folder of {} is not written beside its log", gate.id));
        }
        let kept = Arc::new(LogFile::new(file));
        let info = StepInfo {
            id: &gate.id,
            heavy: gate.heavy,
            progress: gate.progress,
            kind: gate.id.split(' ').next().unwrap_or(&gate.id),
            ws: &gate.cwd,
        };
        let watch = self.watchdog.watch(&info);
        let root: Arc<Mutex<Option<paddock_proc::ProcessId>>> = Arc::default();
        // When the command started: what the row waited for room before is no part of its cap.
        let started: Arc<std::sync::OnceLock<Instant>> = Arc::default();
        let given = Given {
            argv: call.argv(),
            command: Box::new(|words| call.clone().with_argv(words).command(&self.env)),
            target: Arc::clone(&kept) as Arc<dyn Target>,
            started: Some({
                let (root, started) = (Arc::clone(&root), Arc::clone(&started));
                Box::new(move |id| {
                    started.get_or_init(Instant::now);
                    *held(&root) = id;
                })
            }),
        };
        let job = Job {
            name: &name,
            given,
            opts: step_opts(gate),
            row: gate.heavy.then_some(gate.id.as_str()),
        };
        let stuck: Mutex<Option<(Stuck, String)>> = Mutex::new(None);
        let done = AtomicBool::new(false);
        let ran = std::thread::scope(|s| {
            // Always watched: the row cap is enforced here (so the stacks are written before the tree is ended), and the
            // watchdog, when there is one, judges the step.
            let (log, root, done, stuck, progress) = (&log, &root, &done, &stuck, gate.progress);
            let started = &started;
            let watcher = s.spawn(move || self.watch_step(watch, log, root, done, stuck, started, progress));
            let over = crate::run_step::run(&self.root, &self.env, &self.around, job, &self.stop);
            done.store(true, Ordering::SeqCst);
            (over, watcher.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
        });
        let (over, watch) = ran;
        // The one place the step's end becomes the row's; every later decision reads `ending`.
        let (mut how, mut ending) = end_of(&over)?;
        let mut success = over.end.exit == 0;
        // The watchdog or the row cap ended the tree: say so, whatever the OS reported (a signal), so the row is "not measured".
        if let Some((s, last_line)) = stuck.into_inner().unwrap_or_else(PoisonError::into_inner) {
            success = false;
            if s.guard == ROW_CAP_GUARD {
                // The row cap reads as a timeout (it is one), not as a stall.
                how = format!("timed out after {} s of running ({ROW_CAP_GUARD})", s.quiet.as_secs());
                ending = Ending::RowCap;
            } else {
                how = stuck_how(&s);
                ending = Ending::Stuck { guard: s.guard, last_line };
            }
        }
        // The wait for the build folder and for room was waiting for others, not run time.
        let timing = Timing {
            queued: (lock_wait + over.waited).as_secs_f64(),
            ran: over.end.seconds,
        };
        // The step's phases with their durations (ER-27): on the console and beside the gate logs.
        drop(build_lock);
        let note = watch.and_then(|mut w| w.finish(timing.ran, success));
        // A reader who finds the end missing must not look for it in the command (a full disk).
        let cut = kept
            .fault()
            .map(|why| format!("the log of this row ends early, the rest could not be written: {why}"));
        let mut line = phase_line(
            &gate.id,
            Some(timing.queued),
            timing.ran,
            &how,
            ending.guard().as_deref(),
            note.as_deref(),
        );
        if let Some(cut) = &cut {
            line = format!("{line}; {cut}");
        }
        eprintln!("{line}");
        // The rows of one push run side by side and share the file.
        crate::log_text::keep(&self.logs.join("phases.log"), &line);
        let text = crate::ci_tool::tail_or_why(&log, crate::ci_tool::FILE_TAIL_BYTES);
        let last = tail(
            &if gate.progress == Progress::CargoJson {
                without_json(&text)
            } else {
                text
            },
            12,
        );
        Ok(Done {
            success,
            how,
            tail: match cut {
                Some(cut) => format!("{}\n{cut}", last.trim_end()),
                None => last,
            },
            log: Some(log.display().to_string()),
            timing: Some(timing),
            ending,
        })
    }
}

/// The row cap's verdict: a row that has run for its whole cap, counted from its start, is ended. The one place the cap is decided, so a test reads it with plain durations.
fn row_cap_verdict(active_for: Duration, cap: Duration) -> Option<Stuck> {
    (active_for >= cap).then(|| Stuck {
        guard: ROW_CAP_GUARD.into(),
        reason: format!("the row ran its whole cap of {} s", cap.as_secs()),
        quiet: active_for,
    })
}

/// A held advisory lock on a build folder; dropping it (or the process ending) releases it.
pub struct BuildLock {
    held: Option<NamedLock>,
}

impl RealExec {
    /// The lock file of a build folder: in the state folder beside the gate logs, so every push of this checkout names the same file
    /// for the same folder, and nothing is written into the repository or the build folder.
    pub(crate) fn build_lock_path(&self, dir: &str) -> PathBuf {
        self.state
            .join("build-locks")
            .join(format!("{}.lock", log_name(&self.root.join(dir).to_string_lossy())))
    }

    /// Takes the lock of build folder `dir` for step `id`, waiting while another run holds it (the wait is never run time). One holder may keep
    /// it for a whole row and `stall` after that. `Ok` carries the lock and how long it waited; `Err` how long it waited before giving up,
    /// and why (the limit, or the person stopped the push).
    fn lock_build_folder(&self, dir: &str, id: &str, stall: Duration) -> Result<(BuildLock, Duration), (Duration, String)> {
        let path = self.build_lock_path(dir);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| (Duration::ZERO, format!("{} cannot be made: {e}", parent.display())))?;
        }
        let began = Instant::now();
        let mut said = false;
        let stop = || self.stop.load(Ordering::SeqCst);
        let taken = LockWait::new(&path, id)
            .holder_limit(self.folder_limit + stall)
            .until(&stop)
            .take(&mut |line| {
                said = true;
                eprintln!("pre-push: {id}: the build folder {dir} is in use: {line}");
            });
        let waited = began.elapsed();
        match taken {
            Ok(lock) => {
                if said {
                    eprintln!("pre-push: the build folder {dir} is free after {:.1} s", waited.as_secs_f64());
                }
                Ok((BuildLock { held: Some(lock) }, if said { waited } else { Duration::ZERO }))
            }
            // Without a lock file cargo's own lock serialises, as before.
            Err(NotTaken::Unusable { why, .. }) => {
                eprintln!(
                    "pre-push: no lock for the build folder {dir} ({}: {why}): the step runs without it",
                    path.display()
                );
                Ok((BuildLock { held: None }, Duration::ZERO))
            }
            Err(why @ (NotTaken::Held { .. } | NotTaken::Stopped { .. })) => Err((waited, why.to_string())),
        }
    }

    /// Writes down where the step's tree is (process list, stacks) and only then ends it, by identity through `paddock_proc`
    /// (rule 53); the capture is bounded ([`crate::run_step::STACK_CAPTURE_LIMIT`]) and its file named in the log (ER-27).
    fn capture_then_kill(&self, root: paddock_proc::ProcessId, why: &Stuck, log: &Path) {
        let name = log.file_stem().map_or("step".to_string(), |n| n.to_string_lossy().to_string());
        let c = stacks::capture(
            stacks::this_os(),
            &stacks::tree(root),
            &format!("{}: {} (no progress for {} s)", why.guard, why.reason, why.quiet.as_secs()),
            &self.logs,
            &name,
            &self.env,
            &|p| self.has_tool(p),
        );
        eprintln!("pre-push: {name}: {}", c.note);
        paddock_proc::kill_tree(root);
    }

    /// Shows a running step to its watch once per [`WATCH_POLL`] until it ends; a `Some` verdict ends the step's whole process tree
    /// through `paddock_proc` (by identity, rule 53) and is left in `stuck`.
    #[allow(clippy::too_many_arguments)]
    fn watch_step(
        &self,
        mut w: Option<Box<dyn StepWatch>>,
        log: &Path,
        root: &Mutex<Option<paddock_proc::ProcessId>>,
        done: &AtomicBool,
        stuck: &Mutex<Option<(Stuck, String)>>,
        started: &std::sync::OnceLock<Instant>,
        progress: Progress,
    ) -> Option<Box<dyn StepWatch>> {
        let mut counter = Counter::new(progress);
        let mut last_check = Instant::now();
        while !done.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(100));
            // clock: matter — how often it is looked, and it ends nothing
            if last_check.elapsed() < WATCH_POLL {
                continue;
            }
            last_check = Instant::now();
            let Some(id) = *held(root) else { continue };
            counter.read_new(log);
            // conformance: dropped-error — a line not known is no news of the step, as a length not known is below
            let tail = crate::ci_tool::read_tail(log, 4096).unwrap_or_default();
            let last_line = tail.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").to_string();
            let now = Instant::now();
            let active_for = started.get().map_or(Duration::ZERO, |from| now.saturating_duration_since(*from));
            // conformance: dropped-error — a length not known is no news of the step: its processor time still counts, and one that is ended is not measured
            let log_len = std::fs::metadata(log).map_or(0, |m| m.len());
            let verdict = if let Some(over) = row_cap_verdict(active_for, self.row_cap) {
                Some(over)
            } else {
                w.as_mut().and_then(|w| {
                    w.check(&Observation {
                        now,
                        active_for,
                        log_len,
                        last_line: &last_line,
                        progress: counter.events(),
                        units: counter.units().0,
                        compiled: counter.units().1,
                        last_event: counter.last_event(),
                        waiting_on: counter.waiting_on(),
                        cpu: paddock_proc::tree_cpu_time(id),
                        root: id,
                    })
                })
            };
            if let Some(s) = verdict {
                eprintln!(
                    "pre-push: {} ends the step: {} (after {} s; last output line: {})",
                    s.guard,
                    s.reason,
                    s.quiet.as_secs(),
                    last_line
                );
                self.capture_then_kill(id, &s, log);
                *held(stuck) = Some((s, last_line));
                return w;
            }
        }
        w
    }
}

/// A commit and tree for tests that need a [`Subject`].
#[cfg(test)]
pub(crate) fn test_subject() -> Subject {
    use paddock_cli::outcome::{Sha, TreeId};
    Subject::Commit {
        sha: Sha::new("a1"),
        tree: TreeId::new("t1"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Folders `(age in days, size in GiB)`, oldest first, as `retention_drops` reads them at a fixed clock.
    fn folders(now: std::time::SystemTime, spec: &[(u64, u64)]) -> Vec<(std::time::SystemTime, u64)> {
        spec.iter()
            .map(|(days, gib)| (now - Duration::from_secs(days * 24 * 3600), gib * 1024 * 1024 * 1024))
            .collect()
    }

    const LAND: Retention = Retention {
        newest: 2,
        max_age: Duration::from_secs(14 * 24 * 3600),
        max_bytes: Some(4 * 1024 * 1024 * 1024),
    };

    /// Decision 834 of 2026-12-20: the newest folders always stay, a younger one stays, an older one goes, and the oldest go when the
    /// folders together are over the limit. The clock is passed in.
    #[test]
    fn retention_keeps_the_newest_and_the_young_and_drops_the_old_and_the_oversize() {
        let now = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(100 * 24 * 3600);
        // Ages 40, 20, 10, 3, 1 days; 2 newest always stay; the 20- and 40-day ones are over 14 days.
        let f = folders(now, &[(40, 0), (20, 0), (10, 0), (3, 0), (1, 0)]);
        assert_eq!(
            retention_drops(&f, &LAND, now),
            vec![0, 1],
            "older than 14 days, beyond the newest 2"
        );
        // The newest 2 stay whatever their age or size.
        let f = folders(now, &[(90, 5), (80, 5)]);
        assert_eq!(retention_drops(&f, &LAND, now), Vec::<usize>::new());
        // Over the limit: the oldest of the young ones go until the total fits (sizes 3 + 3 + 3 + 1 + 1 = 11 GiB, limit 4).
        let f = folders(now, &[(10, 3), (8, 3), (6, 3), (3, 1), (1, 1)]);
        assert_eq!(
            retention_drops(&f, &LAND, now),
            vec![0, 1, 2],
            "11 GiB: the oldest go until 4 GiB fit; the newest 2 stay"
        );
        let f = folders(now, &[(10, 1), (8, 1), (6, 1), (3, 1), (1, 1)]);
        assert_eq!(
            retention_drops(&f, &LAND, now),
            vec![0],
            "5 young folders of 1 GiB: 5 > 4 drops the oldest one only"
        );
    }

    /// The real folders of `land::real::RETENTION`'s kind: over the size limit the oldest go, the newest always stays, and a folder whose
    /// owner still runs is never removed even when it is the oldest and the limit says so.
    #[test]
    fn a_size_limit_removes_the_oldest_real_folders_but_never_one_with_a_live_owner() {
        let root = tempfile::tempdir().unwrap();
        let now = std::time::SystemTime::now();
        // The owner file is written before the folder's time is set: a write into a folder changes its time.
        let make = |name: &str, age_days: u64, owner: bool| {
            let d = root.path().join(name);
            std::fs::create_dir(&d).unwrap();
            std::fs::write(d.join("events.clef"), vec![b'x'; 60]).unwrap();
            if owner {
                std::fs::write(d.join("owner"), "4242\n").unwrap();
            }
            paddock_testkit::file_time::set_folder_time(&d, now - Duration::from_secs(age_days * 24 * 3600));
            d
        };
        let oldest = make("a-oldest", 5, true);
        let (b, c, newest) = (make("b", 4, false), make("c", 3, false), make("d-newest", 0, false));
        let keep = Retention {
            newest: 1,
            max_age: Duration::from_secs(14 * 24 * 3600),
            max_bytes: Some(100),
        };
        let running = |_: u32, _: i64| paddock_proc::Presence::Running;
        let alive = |_: u32| paddock_proc::Presence::Running;
        prune_run_logs_with(root.path(), &keep, &running, &alive, false, now, &mut |l| panic!("{l}"));
        assert!(oldest.try_exists().unwrap(), "its owner still runs: never removed");
        assert!(
            !b.try_exists().unwrap() && !c.try_exists().unwrap(),
            "the next oldest went to fit the limit"
        );
        assert!(newest.try_exists().unwrap(), "the newest always stays");
        // Control: the same folders with no owner file lose the oldest too.
        let again = tempfile::tempdir().unwrap();
        let d = again.path().join("a-oldest");
        std::fs::create_dir(&d).unwrap();
        std::fs::write(d.join("events.clef"), vec![b'x'; 60]).unwrap();
        paddock_testkit::file_time::set_folder_time(&d, now - Duration::from_secs(5 * 24 * 3600));
        let n = again.path().join("n");
        std::fs::create_dir(&n).unwrap();
        std::fs::write(n.join("events.clef"), vec![b'x'; 60]).unwrap();
        prune_run_logs_with(again.path(), &keep, &running, &alive, false, now, &mut |l| panic!("{l}"));
        assert!(!d.try_exists().unwrap() && n.try_exists().unwrap());
    }

    /// What is under a folder that cannot be read is not counted as nothing without a word.
    #[cfg(unix)]
    #[test]
    fn a_size_that_is_not_known_whole_names_what_could_not_be_read() {
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!("this user may pass over the rights of a folder", "run it as another user");
        }
        let d = tempfile::tempdir().unwrap();
        let shut = d.path().join("shut");
        std::fs::create_dir(&shut).unwrap();
        for file in [d.path().join("a"), shut.join("b")] {
            std::fs::write(file, "12345").unwrap();
        }
        assert_eq!(folder_bytes(d.path()), (10, Vec::new()));
        let _rights = paddock_testkit::shut_folder(&shut, 0o300);
        let (bytes, unread) = folder_bytes(d.path());
        assert!(bytes == 5 && unread.len() == 1 && unread[0].contains("shut"), "{unread:?}");
        assert_eq!(folder_bytes(&d.path().join("none")), (0, Vec::new()));
    }

    #[test]
    fn retention_never_keeps_fewer_than_the_newest_n_rule_of_before() {
        let now = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(100 * 24 * 3600);
        let before = Retention::newest_only(2);
        for spec in [
            vec![(40, 1), (20, 1), (10, 1), (3, 1), (1, 1)],
            vec![(5, 9), (4, 9), (3, 9), (2, 9), (1, 9), (0, 9)],
            vec![(1, 0)],
            vec![],
        ] {
            let f = folders(now, &spec);
            let drops_before: Vec<usize> = retention_drops(&f, &before, now);
            for d in retention_drops(&f, &LAND, now) {
                assert!(drops_before.contains(&d), "{spec:?}: folder {d} would go now but stayed before");
            }
        }
        assert_eq!(
            retention_drops(&folders(now, &[(0, 0), (0, 0), (0, 0)]), &before, now),
            vec![0],
            "the push gate's rule is unchanged"
        );
    }

    #[test]
    fn load_comes_out_of_both_uptime_formats() {
        assert_eq!(parse_load("16:09  up 17:24, 1 user, load averages: 21.92 22.50 17.34"), Some(21.92));
        assert_eq!(parse_load("up 3 days, load average: 0.52, 0.58, 0.59"), Some(0.52));
        assert_eq!(parse_load("no numbers"), None);
    }

    /// A stand-in for `run`: a directory is the lock (`mkdir`), a waiter prints who holds it as heavy does, the holder runs
    /// its command with the lock held. Fake commands only (ER-14): no real build runs.
    #[cfg(unix)]
    mod slot {
        use super::*;
        use crate::pre_push::gates::Gate;

        fn real(dir: &Path) -> RealExec {
            RealExec {
                root: dir.to_path_buf(),
                env: HashMap::from([("PATH".to_string(), std::env::var("PATH").unwrap_or_default())]),
                logs: dir.join("logs"),
                stop: Arc::new(AtomicBool::new(false)),
                wrapper: crate::local_sccache::Lazy::off(),
                watchdog: Arc::new(crate::pre_push::watchdog::Never),
                row_cap: ROW_CAP,
                folder_limit: ROW_CAP + CAP_GRACE,
                state: dir.join("state"),
                open_log: |log| std::fs::File::create(log),
                around: crate::run_step::around_in(dir),
            }
        }

        fn gate(id: &str, command: &str) -> Gate {
            Gate {
                id: id.into(),
                cwd: String::new(),
                program: "sh".into(),
                args: vec!["-c".into(), command.into()],
                env: Vec::new(),
                heavy: true,
                need: Need::Nothing,
                rank: 2,
                next: "fix it".into(),
                workspaces: Vec::new(),
                notice: None,
                progress: crate::pre_push::progress::Progress::Lines,
                build_dir: None,
                child_builds: false,
                ci_env: false,
                reads_not_measured: false,
                flaky: None,
            }
        }

        /// The positive control of `harness_as_gate` (ER-33): the test binary itself is refused as a gate, by the guard and by the
        /// real executor, with the cause named; any other program is not.
        #[test]
        fn the_real_executor_refuses_to_start_the_test_binary_as_a_gate() {
            let me = std::env::current_exe().unwrap().to_string_lossy().to_string();
            let why = harness_as_gate(&me).expect("the test binary is refused");
            assert!(why.contains("its own test binary") && why.contains(&me), "{why}");
            assert_eq!(harness_as_gate("/bin/true"), None);
            let d = tempfile::tempdir().unwrap();
            let ex = real(d.path());
            let g = Gate {
                program: me,
                args: vec!["gates".into(), "check".into()],
                heavy: false,
                ..gate("gates-register", "")
            };
            let limits = Limits {
                stall: Duration::from_secs(5),
            };
            let err = ex.run(&g, limits).expect_err("the test binary never starts as a gate");
            assert!(err.contains("its own test binary"), "{err}");
        }

        /// The gates-register row's finding (C100's `::error` line, as `./dev gates check` prints it for a check no CI line runs) comes
        /// before a 14-line table; it must be in the failed row's output, not cut off by the table (review of feat/pre-push-unwired-check).
        #[test]
        fn a_finding_printed_before_a_long_table_is_in_the_failed_rows_output() {
            let d = tempfile::tempdir().unwrap();
            let ex = real(d.path());
            let cmd = "echo '::error file=conformance/src/checks/C999.mjs,line=1::C100 conformance C999 is run by no reachable, resolved CI line'; \
                       i=0; while [ $i -lt 14 ]; do echo \"| table row $i |\"; i=$((i+1)); done; exit 5";
            let g = Gate {
                heavy: false,
                ..gate("gates-register", cmd)
            };
            let row = decide(&g, &ex, &test_subject());
            assert_eq!(row.kind(), Kind::Failed);
            assert!(row.tail.contains("C100 conformance C999 is run by no reachable"), "{}", row.tail);
        }

        /// A row's child keeps the caller's account (`USER`, `LOGNAME`) as CI's runner gives it (ER-47): the `tests crates`
        /// row once ran paddock-env's macOS ACL test without `USER`, so it wrote `user: allow ...` and failed (train 2026-11-26-g). A token
        /// stays out (the control).
        #[test]
        fn a_rows_child_keeps_the_callers_account_and_never_a_token() {
            let d = tempfile::tempdir().unwrap();
            let mut ex = real(d.path());
            ex.env.insert("USER".into(), "someone".into());
            ex.env.insert("LOGNAME".into(), "someone".into());
            ex.env.insert("GITEA_TOKEN".into(), "secret".into());
            let g = Gate {
                heavy: false,
                ..gate(
                    "tests crates",
                    r#"test "$USER" = someone && test "$LOGNAME" = someone && test -z "${GITEA_TOKEN:-}""#,
                )
            };
            let row = decide(&g, &ex, &test_subject());
            assert_eq!(row.kind(), Kind::Passed, "{}", row.reason());
        }

        /// What a row waited for room before its command started is queued time of the row, never its run time. By its limit
        /// every machine is full, so the row waits its whole second and then starts with one thread.
        #[test]
        fn the_wait_for_room_is_queued_time_of_the_row() {
            let d = tempfile::tempdir().unwrap();
            let mut ex = real(d.path());
            for (name, value) in [
                (paddock_run::room::PASSED_VAR, ""),
                ("DEVKIT_RUN_WAIT_IDLE", "101"),
                ("DEVKIT_RUN_WAIT_MAX", "1"),
            ] {
                ex.env.insert(name.into(), value.into());
            }
            // A command that waits for room is one that compiles or tests by its own words.
            let program = d.path().join("vitest");
            paddock_testkit::exe::write_program(&program, "#!/bin/sh\nexit 0\n").unwrap();
            let g = Gate {
                program: program.to_string_lossy().into_owned(),
                args: Vec::new(),
                heavy: false,
                ..gate("tests crates", "")
            };
            let done = ex
                .run(
                    &g,
                    Limits {
                        stall: Duration::from_secs(60),
                    },
                )
                .expect("the row ran");
            assert!(done.success, "{}", done.how);
            let timing = done.timing.expect("the row is timed");
            assert!(timing.queued >= 1.0, "it waited a second for room: {timing:?}");
        }

        /// The row cap counts from the start of the command: what the row waited for room is not taken from it.
        #[test]
        fn the_row_cap_does_not_count_the_wait_for_room() {
            let d = tempfile::tempdir().unwrap();
            let mut ex = real(d.path());
            for (name, value) in [
                (paddock_run::room::PASSED_VAR, ""),
                ("DEVKIT_RUN_WAIT_IDLE", "101"),
                ("DEVKIT_RUN_WAIT_MAX", "3"),
            ] {
                ex.env.insert(name.into(), value.into());
            }
            // clock: expires — the wait of 3 s spends the cap; the command after it takes a third of the cap.
            ex.row_cap = Duration::from_secs(3);
            let program = d.path().join("vitest");
            paddock_testkit::exe::write_program(&program, "#!/bin/sh\nsleep 1\n").unwrap();
            let g = Gate {
                program: program.to_string_lossy().into_owned(),
                args: Vec::new(),
                heavy: false,
                ..gate("tests crates", "")
            };
            let done = ex
                .run(
                    &g,
                    Limits {
                        stall: Duration::from_secs(60),
                    },
                )
                .expect("the row ran");
            assert!(done.success, "{}", done.how);
        }

        /// A green row says nothing but its warnings; one whose log is gone says that they are not known.
        #[test]
        fn a_row_keeps_the_warnings_of_its_command_and_says_when_they_are_not_known() {
            let d = tempfile::tempdir().unwrap();
            let said = "echo '::warning::one'; echo ' ::warning file=a.rs,line=2::two'; echo '::warning::one'; echo 'no ::warning:: this'";
            let row = decide(&gate("tests crates", said), &real(d.path()), &test_subject());
            assert_eq!(row.kind(), Kind::Passed, "{}", row.reason());
            assert_eq!(row.warnings, ["::warning::one", "::warning file=a.rs,line=2::two"]);
            let gone = warnings_in(d.path().join("gone.log").to_str().unwrap());
            assert!(
                gone.len() == 1 && gone[0].contains("not known") && gone[0].contains("gone.log"),
                "{gone:?}"
            );
        }

        /// A log that a full disk cut says so where the row is read, and the row's result is still the command's.
        #[test]
        fn a_row_whose_log_was_cut_says_why() {
            let d = tempfile::tempdir().unwrap();
            let mut ex = real(d.path());
            // Opened to read: every write is refused.
            ex.open_log = |log| std::fs::write(log, "").and_then(|()| std::fs::File::open(log));
            let run = |command: &str| {
                let g = gate("tests crates", command);
                decide(&g, &ex, &test_subject())
            };
            let red = run("echo a finding; exit 3");
            assert_eq!(red.kind(), Kind::Failed, "{}", red.reason());
            assert!(red.tail.contains("the log of this row ends early"), "{}", red.tail);
            let green = run("echo well");
            assert_eq!(green.kind(), Kind::Passed, "{}", green.reason());
            let phases = std::fs::read_to_string(d.path().join("logs/phases.log")).unwrap();
            assert_eq!(phases.matches("the log of this row ends early").count(), 2, "{phases}");
        }

        /// A red row whose log is gone says that in the place of its last lines.
        #[test]
        fn a_red_row_whose_log_is_gone_says_so() {
            let d = tempfile::tempdir().unwrap();
            let moves = format!(
                "cd '{}/logs' && for f in *.log; do mv \"$f\" \"$f.gone\"; done; exit 3",
                d.path().display()
            );
            let red = decide(&gate("tests crates", &moves), &real(d.path()), &test_subject());
            assert_eq!(red.kind(), Kind::Failed, "{}", red.reason());
            assert!(red.tail.contains("what it wrote is not known"), "{}", red.tail);
        }

        /// WP-1 (fseventsd churn): a row's child gets the worktree's test temp folder as `TMPDIR`; where there is none it keeps the caller's.
        #[test]
        fn a_rows_child_gets_the_worktrees_test_temp_folder_as_tmpdir() {
            let d = tempfile::tempdir().unwrap();
            let mut ex = real(d.path());
            ex.env.insert("TMPDIR".into(), "/callers/tmp".into());
            let says = |ex: &RealExec, tmp: &str| {
                let row = decide(&gate("tests crates", &format!(r#"test "$TMPDIR" = '{tmp}'"#)), ex, &test_subject());
                assert_eq!(row.kind(), Kind::Passed, "{}", row.reason());
            };
            says(&ex, "/callers/tmp");
            let tmp = d.path().join("test-tmp/wt-1");
            ex.around.set.push(("TMPDIR".into(), tmp.clone().into_os_string()));
            says(&ex, &tmp.display().to_string());
        }

        /// The test rows take CI's job environment ([`crate::ci_run::job_env`], what `ci run` gives a contract line), not
        /// the hand-kept [`crate::child_env::PASS`] list, which twice differed from CI (`USER` missing, train 2026-11-26-g). A variable CI's job has and
        /// PASS never named reaches the row; a credential never does (`GITEA_TOKEN`, `PADDOCK_DEV_TOKEN`: the control).
        #[test]
        fn a_ci_test_rows_child_has_cis_job_environment_and_never_a_credential() {
            let d = tempfile::tempdir().unwrap();
            let mut ex = real(d.path());
            ex.env.insert("RUST_BACKTRACE".into(), "1".into());
            ex.env.insert("CI_ONLY_SETTING".into(), "on".into());
            ex.env.insert("GITEA_TOKEN".into(), "secret".into());
            ex.env.insert("PADDOCK_DEV_TOKEN".into(), "secret".into());
            let g = Gate {
                heavy: false,
                ci_env: true,
                ..gate(
                    "tests crates",
                    r#"test "$RUST_BACKTRACE" = 1 && test "$CI_ONLY_SETTING" = on && test -z "${GITEA_TOKEN:-}" && test -z "${PADDOCK_DEV_TOKEN:-}""#,
                )
            };
            let row = decide(&g, &ex, &test_subject());
            assert_eq!(row.kind(), Kind::Passed, "{}", row.reason());
            // The positive control: a row that keeps the PASS list does not see the CI-only variable.
            let other = Gate {
                heavy: false,
                ..gate("clippy crates", r#"test -z "${CI_ONLY_SETTING:-}""#)
            };
            assert_eq!(decide(&other, &ex, &test_subject()).kind(), Kind::Passed);
        }

        /// Every row is told which step it is a part of, so a `run` in it is a part of the row ([`paddock_run::runner::HELD_VAR`]); a variable
        /// the lists do not name (a stray `DEVKIT_RUN_OTHER`) does not reach a row with the PASS list.
        #[test]
        fn a_rows_child_sees_the_marker_of_its_own_step() {
            let d = tempfile::tempdir().unwrap();
            let mut ex = real(d.path());
            ex.env.insert("DEVKIT_RUN_HELD".into(), "run1:4242".into());
            ex.env.insert("DEVKIT_RUN_OTHER".into(), "x".into());
            let ours = format!(r#"case "$DEVKIT_RUN_HELD" in *:{}-*) true;; *) false;; esac"#, std::process::id());
            let listed = gate("clippy crates", &format!(r#"{ours} && test -z "${{DEVKIT_RUN_OTHER:-}}""#));
            let ci = Gate {
                ci_env: true,
                ..gate("tests crates", &ours)
            };
            for g in [listed, ci] {
                let row = decide(&g, &ex, &test_subject());
                assert_eq!(row.kind(), Kind::Passed, "{}", row.reason());
            }
        }

        /// Rule 55: the member rows' environment is CI's job environment less the secrets, variable for variable, for the same caller.
        #[test]
        fn the_member_rows_environment_is_cis_job_environment_less_the_secrets() {
            let parent: std::collections::HashMap<String, String> = [
                ("PATH", "/bin"),
                ("HOME", "/h"),
                ("USER", "u"),
                ("LOGNAME", "u"),
                ("TMPDIR", "/t"),
                ("RUST_BACKTRACE", "1"),
                ("NEXTEST_PROFILE", "ci"),
                ("CI_ONLY_SETTING", "on"),
                ("GITEA_TOKEN", "s"),
                ("PADDOCK_DEV_TOKEN", "s"),
                ("BUILD_INPUTS_TOKEN", "s"),
                ("AWS_SECRET_ACCESS_KEY", "s"),
                ("RUSTUP_AUTO_INSTALL", "0"),
            ]
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
            let member: std::collections::BTreeSet<String> = ToolCall::new("x")
                .pass(ci_test_env_names(&parent))
                .child_env(&parent)
                .into_iter()
                .map(|(k, _)| k)
                .collect();
            let ci: std::collections::BTreeSet<String> = crate::ci_run::job_env(&parent).into_keys().collect();
            let want: std::collections::BTreeSet<String> = ci.iter().filter(|k| !crate::child_env::is_secret(k)).cloned().collect();
            assert_eq!(member, want);
            assert!(
                ci.contains("GITEA_TOKEN") && !ci.contains("PADDOCK_DEV_TOKEN"),
                "CI's own definition: {ci:?}"
            );
            assert!(!member.iter().any(|k| k.contains("TOKEN") || k.contains("SECRET")), "{member:?}");
        }

        /// A failed nextest row said only "exit 100": its failed tests and first panic line are in the row's cause and its JSON, read
        /// from the step's whole output by the one nextest reader (ER-42), not only from the tail.
        #[test]
        fn a_failed_nextest_row_names_its_failed_tests_and_first_panic() {
            let d = tempfile::tempdir().unwrap();
            let ex = real(d.path());
            let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/ci-runs/nextest-r0-fail.log");
            // Forty lines after the run push the panic out of the 12-line tail.
            let cmd = format!(
                "cat '{}' >&2; i=0; while [ $i -lt 40 ]; do echo \"after $i\" >&2; i=$((i+1)); done; exit 100",
                fixture.display()
            );
            let g = Gate {
                heavy: false,
                ..gate("member-audits", &cmd)
            };
            let row = decide(&g, &ex, &test_subject());
            assert_eq!(row.kind(), Kind::Failed);
            assert!(
                !row.tail.contains("panicked"),
                "the control: the tail alone has no panic: {}",
                row.tail
            );
            assert_eq!(row.failed_tests, ["nxflaky t::always_fails", "nxflaky t::flaky_once"]);
            assert_eq!(
                row.first_panic.as_deref(),
                Some("thread 't::always_fails' (163) panicked at src/lib.rs:7:9: no")
            );
            let reason = row.reason();
            assert!(
                reason.contains("failed tests: nxflaky t::always_fails, nxflaky t::flaky_once")
                    && reason.contains("first panic: thread 't::always_fails' (163) panicked at src/lib.rs:7:9: no"),
                "{reason}"
            );
            let r = crate::pre_push::render("h", &[("member-audits".to_string(), row)]);
            let j = &r.data["gates"][0];
            assert_eq!(
                j["failed_tests"],
                serde_json::json!(["nxflaky t::always_fails", "nxflaky t::flaky_once"]),
                "{}",
                r.data
            );
            assert_eq!(j["first_panic"], "thread 't::always_fails' (163) panicked at src/lib.rs:7:9: no");
            // Control: a failed row that ran no nextest names no tests.
            let plain = decide(
                &Gate {
                    heavy: false,
                    ..gate("lint", "echo bad >&2; exit 1")
                },
                &ex,
                &test_subject(),
            );
            assert!(plain.failed_tests.is_empty() && plain.first_panic.is_none());
        }

        /// The row's command, as a test that recorded itself would leave the run's file: one line of the declared format
        /// ([`paddock_env::not_measured::Record::line`], written by `paddock_testkit::not_measured`), appended to the variable's file.
        fn records(test: &str) -> String {
            records_in("@global", test)
        }

        /// [`records`] for a test nextest ran in `group`.
        fn records_in(group: &str, test: &str) -> String {
            let line = paddock_env::not_measured::Record {
                test: test.into(),
                package: "debrief-chromium-driver".into(),
                reason: "no pinned test browser".into(),
                next: "install the pin".into(),
                group: group.into(),
            }
            .line();
            format!(
                "printf '%s\\n' '{}' >> \"${}\"; exit 0",
                line.replace('\'', "'\\''"),
                paddock_env::not_measured::VAR
            )
        }

        fn tests_row(id: &str, command: &str) -> Gate {
            Gate {
                heavy: false,
                reads_not_measured: true,
                ..gate(id, command)
            }
        }

        /// ER-33, build decision 255: nextest has no "not measured" state, so a test that returned early passed. A row whose test recorded
        /// itself through `paddock_testkit::not_measured` is `not measured: <n> tests (<names>)`, never passed, and its next step is the test's.
        /// Call site (rule 106): `decide_with`, the `else if let Some(file) = exec.not_measured_file(gate)` branch; a mutant that drops it goes red here.
        #[test]
        fn a_tests_row_with_a_test_that_recorded_not_measured_is_not_measured_and_never_passed() {
            let d = tempfile::tempdir().unwrap();
            let ex = real(d.path());
            let row = decide(
                &tests_row("tests crates", &records("it::real_browser::opens")),
                &ex,
                &test_subject(),
            );
            assert_eq!(row.kind(), Kind::NotMeasured, "{}", row.reason());
            assert_eq!(
                row.reason(),
                "not measured: 1 tests (debrief-chromium-driver it::real_browser::opens)"
            );
            assert!(row.next.contains("install the pin"), "{}", row.next);
            assert!(!row.is_fresh_pass(), "a not-measured row is never stored for reuse");
        }

        /// `command` as the host-test row of `ws`, on a machine whose test browser is `browser` (`None`: none was given).
        fn browser_row(ws: &str, command: &str, browser: Option<&str>) -> Row {
            let d = tempfile::tempdir().unwrap();
            let mut ex = real(d.path());
            ex.env.remove(TEST_BROWSER_VAR);
            if let Some(b) = browser {
                ex.env.insert(TEST_BROWSER_VAR.into(), b.into());
            }
            let gate = Gate {
                flaky: Some(Box::new(crate::pre_push::flaky::Grading {
                    workspace: ws.into(),
                    reach: Err("not asked here".into()),
                })),
                ..tests_row(&format!("tests {ws}"), command)
            };
            decide(&gate, &ex, &test_subject())
        }

        /// ER-14 against ER-33: no agent may install the test browser, so a push without one leaves the real-browser tests to CI, says so
        /// by count and name, and never calls them passed or stores the row.
        #[test]
        fn without_a_test_browser_the_browser_tests_are_cis_and_named_and_the_row_leaves_no_record() {
            let row = browser_row("crates", &records_in(BROWSER_GROUP, "real_browser::opens"), None);
            assert_eq!(row.kind(), Kind::Passed, "{}", row.reason());
            assert_eq!(row.ci_owned, ["debrief-chromium-driver real_browser::opens"]);
            assert!(!row.is_fresh_pass(), "a row with tests left to CI is never stored for reuse");
            let r = crate::pre_push::render("h", &[("tests crates".to_string(), row)]);
            assert!(
                r.text
                    .contains("CI-owned: 1 test(s) not run here and not passed (debrief-chromium-driver real_browser::opens)"),
                "{}",
                r.text
            );
            assert_eq!(
                r.data["gates"][0]["ci_owned"],
                serde_json::json!(["debrief-chromium-driver real_browser::opens"])
            );
        }

        /// The control: any other test that could not look still blocks, alone or beside a browser test, and only it is named as the reason.
        #[test]
        fn another_unmeasured_test_still_blocks_beside_a_browser_test() {
            let both = format!(
                "{}; {}",
                records_in(BROWSER_GROUP, "real_browser::opens").replace("; exit 0", ""),
                records("store::needs_a_library")
            );
            for command in [both, records("store::needs_a_library")] {
                let row = browser_row("crates", &command, None);
                assert_eq!(row.kind(), Kind::NotMeasured, "{}", row.reason());
                assert_eq!(
                    row.reason(),
                    "not measured: 1 tests (debrief-chromium-driver store::needs_a_library)"
                );
            }
        }

        /// A browser was named, so a browser test that still could not look blocks as before; and so does an app's: CI does not run it.
        #[test]
        fn a_browser_test_blocks_when_a_browser_was_given_or_the_workspace_is_not_cis() {
            let command = records_in(BROWSER_GROUP, "real_browser::opens");
            for (ws, browser) in [("crates", Some("/no/such/chrome")), ("apps/debrief", None)] {
                let row = browser_row(ws, &command, browser);
                assert_eq!(row.kind(), Kind::NotMeasured, "{ws} {browser:?}: {}", row.reason());
                assert!(row.ci_owned.is_empty(), "{ws} {browser:?}");
            }
        }

        /// The positive control: a row whose tests all measured stays passed, and a gate that did not ask is not judged by the file.
        #[test]
        fn a_tests_row_whose_tests_all_measured_stays_passed() {
            let d = tempfile::tempdir().unwrap();
            let ex = real(d.path());
            let row = decide(&tests_row("tests crates", "exit 0"), &ex, &test_subject());
            assert_eq!(row.kind(), Kind::Passed, "{}", row.reason());
            let other = Gate {
                heavy: false,
                ..gate("clippy crates", "test -z \"${PADDOCK_NOT_MEASURED_FILE:-}\"")
            };
            assert_eq!(
                decide(&other, &ex, &test_subject()).kind(),
                Kind::Passed,
                "a row that did not ask gets no file"
            );
        }

        /// A stale file from an earlier run never speaks for this one: the row clears it before the run.
        #[test]
        fn a_stale_not_measured_file_from_an_earlier_run_is_not_read() {
            let d = tempfile::tempdir().unwrap();
            let ex = real(d.path());
            let g = tests_row("tests crates", "exit 0");
            let stale = ex.not_measured_file(&g).expect("a tests row has a file");
            std::fs::create_dir_all(stale.parent().unwrap()).unwrap();
            std::fs::write(&stale, "{\"test\":\"old\",\"reason\":\"x\"}\n").unwrap();
            assert_eq!(decide(&g, &ex, &test_subject()).kind(), Kind::Passed);
        }

        /// A file that exists and cannot be read says nothing about the run: not measured, never a pass (ER-33).
        #[test]
        fn an_unreadable_not_measured_file_is_not_measured() {
            let d = tempfile::tempdir().unwrap();
            let ex = real(d.path());
            let cmd = format!("rm -f \"${v}\"; mkdir \"${v}\"", v = paddock_env::not_measured::VAR);
            let row = decide(&tests_row("tests crates", &cmd), &ex, &test_subject());
            assert_eq!(row.kind(), Kind::NotMeasured, "{}", row.reason());
            assert!(row.reason().contains("cannot be read"), "{}", row.reason());
        }

        /// A test that failed is a failure whatever else was recorded: the finding is never hidden behind "not measured".
        #[test]
        fn a_failed_tests_row_stays_failed_when_a_test_also_recorded_not_measured() {
            let d = tempfile::tempdir().unwrap();
            let ex = real(d.path());
            let cmd = format!("{}; exit 100", records("a::b").replace("; exit 0", ""));
            let row = decide(&tests_row("tests crates", &cmd), &ex, &test_subject());
            assert_eq!(row.kind(), Kind::Failed, "{}", row.reason());
        }

        /// Without its log nobody can say which tests failed: the row says that, and stays failed.
        #[test]
        fn a_failed_row_whose_log_cannot_be_read_says_so() {
            let d = tempfile::tempdir().unwrap();
            let ex = real(d.path());
            let cmd = format!("rm '{}'/*.log; exit 100", ex.logs.display());
            let g = Gate {
                heavy: false,
                ..gate("member-audits", &cmd)
            };
            let row = decide(&g, &ex, &test_subject());
            assert_eq!(row.kind(), Kind::Failed);
            assert!(row.reason().contains("its log cannot be read"), "{}", row.reason());
        }

        /// A `tests crates` row (a failed run: exit 100) whose output is `log`, graded against `reach` (user decision 292, ER-12).
        fn flaky_row(dir: &Path, log: &str, reach: Result<crate::ci_runs::green::Touched, String>) -> Row {
            let file = dir.join("nextest.log");
            std::fs::write(&file, log).unwrap();
            let ex = real(dir);
            let g = Gate {
                flaky: Some(Box::new(crate::pre_push::flaky::Grading {
                    workspace: "crates".into(),
                    reach,
                })),
                ..tests_row("tests crates", &format!("cat '{}' >&2; exit 100", file.display()))
            };
            decide(&g, &ex, &test_subject())
        }

        /// The `crates` workspace reached through Cargo alone at the packages `changed`.
        fn reached(changed: &[&str]) -> crate::ci_runs::green::Touched {
            crate::ci_runs::green::Touched {
                cargo_only: ["crates".to_string()].into(),
                packages: [("crates".to_string(), changed.iter().map(|p| p.to_string()).collect())].into(),
                members: [("crates".to_string(), ["paddock-core", "paddock-ipc"].map(String::from).into())].into(),
                ..Default::default()
            }
        }

        /// User decision 292 (ER-12): a test that failed once and passed its retry, in a package the change did not reach, does not block
        /// the host-test row; it is named in one line and kept out of the reuse store. Call site: `decide_with`, the `flaky_graded` call.
        #[test]
        fn a_flaky_test_outside_the_reach_passes_the_tests_row_with_its_line() {
            let d = tempfile::tempdir().unwrap();
            let log = crate::nextest_log::flaky_only_log("paddock-ipc::it", "peer::tests::a");
            let row = flaky_row(d.path(), &log, Ok(reached(&["paddock-core"])));
            assert_eq!(row.kind(), Kind::Passed, "{}", row.reason());
            assert_eq!(row.flaky_outside.len(), 1);
            assert!(!row.is_fresh_pass(), "a row that needed a retry is never stored for reuse");
            let r = crate::pre_push::render("h", &[("tests crates".to_string(), row)]);
            assert!(
                r.text.contains("FLAKY (outside this change): paddock-ipc::it peer::tests::a"),
                "{}",
                r.text
            );
            assert_eq!(
                r.data["gates"][0]["flaky_outside"][0]["test"], "paddock-ipc::it peer::tests::a",
                "{}",
                r.data
            );
            // The positive control (ER-33): the same output with no grading on the row is the failure it was.
            let ex = real(d.path());
            let plain = tests_row(
                "tests crates",
                &format!("cat '{}' >&2; exit 100", d.path().join("nextest.log").display()),
            );
            assert_eq!(decide(&plain, &ex, &test_subject()).kind(), Kind::Failed);
        }

        /// A FLAKY test inside the reach, one that failed both tries and a reach that cannot be told never pass the row.
        #[test]
        fn a_flaky_test_inside_the_reach_a_double_failure_and_an_unknown_reach_do_not_pass() {
            let d = tempfile::tempdir().unwrap();
            let log = crate::nextest_log::flaky_only_log("paddock-ipc::it", "peer::tests::a");
            let inside = flaky_row(d.path(), &log, Ok(reached(&["paddock-ipc"])));
            assert_eq!(inside.kind(), Kind::Failed);
            assert!(
                inside
                    .reason()
                    .contains("inside this change's reach: paddock-ipc::it peer::tests::a"),
                "{}",
                inside.reason()
            );
            assert!(inside.flaky_outside.is_empty());
            let twice = log.replace("TRY 2 PASS", "TRY 2 FAIL").replace("FLKY-FL 2/2", "TRY 2 FAIL");
            assert_ne!(twice, log);
            let both = flaky_row(d.path(), &twice, Ok(reached(&["paddock-core"])));
            assert_eq!(both.kind(), Kind::Failed, "{}", both.reason());
            assert!(both.flaky_outside.is_empty());
            let unknown = flaky_row(d.path(), &log, Err("the planner gave no per-workspace package list".into()));
            assert_eq!(unknown.kind(), Kind::NotMeasured, "{}", unknown.reason());
            assert!(unknown.reason().contains("cannot be told"), "{}", unknown.reason());
        }

        /// A row naming many workspaces has an id longer than a file name may be (255 bytes): the log still gets written under a short
        /// name, the full id is kept beside it, and two long ids that share a prefix do not share a log.
        #[test]
        fn a_gate_with_a_very_long_id_still_gets_a_log() {
            let d = tempfile::tempdir().unwrap();
            let ex = real(d.path());
            let ws = |tail: &str| {
                (0..40)
                    .map(|i| format!("apps/some-long-workspace-{i}"))
                    .chain([tail.to_string()])
                    .collect::<Vec<_>>()
                    .join(" + ")
            };
            let (a, b) = (format!("clippy-linux {}", ws("x")), format!("clippy-linux {}", ws("y")));
            assert!(a.len() > 255);
            let mut g = gate(&a, "echo from-a");
            g.heavy = false;
            let done = ex
                .run(
                    &g,
                    Limits {
                        stall: Duration::from_secs(30),
                    },
                )
                .expect("runs");
            let log = PathBuf::from(done.log.expect("a log path"));
            assert!(log.file_name().unwrap().len() <= 100, "{log:?}");
            assert!(std::fs::read_to_string(&log).unwrap().contains("from-a"));
            assert_eq!(std::fs::read_to_string(log.with_extension("id")).unwrap().trim(), a);
            assert_ne!(log_name(&a), log_name(&b));
            assert_eq!(
                log_name("clippy a"),
                "clippy-a-8985c681c020",
                "a pinned name: the hash is part of the contract"
            );
        }

        /// A heavy row gets no job, thread or worker number from us (user decisions 605 to 607, 652): its tools use their own defaults. A
        /// variable the caller set passes through as it is.
        #[test]
        fn a_heavy_row_gets_no_job_or_thread_number_and_the_callers_own_passes() {
            const SIZING: [&str; 4] = [
                "CARGO_BUILD_JOBS",
                "NEXTEST_TEST_THREADS",
                "RUST_TEST_THREADS",
                "VITEST_MAX_WORKERS",
            ];
            let d = tempfile::tempdir().unwrap();
            let mut ex = real(d.path());
            let mut g = gate("clippy a", "");
            g.program = "cargo".into();
            g.heavy = true;
            let plain = ex.call(&g).child_env(&ex.env);
            assert!(
                plain.iter().all(|(k, _)| !SIZING.contains(&k.as_str())),
                "a number of ours reached the row: {plain:?}"
            );
            ex.env.insert("CARGO_BUILD_JOBS".into(), "7".into());
            let own = ex.call(&g).child_env(&ex.env);
            assert!(
                own.contains(&("CARGO_BUILD_JOBS".into(), "7".into())),
                "the caller's own value passes: {own:?}"
            );
        }

        /// The build folder travels as cargo configuration: a `CARGO_TARGET_DIR` in the caller's environment never reaches the
        /// gate (sccache would hash it), and the wrapper's variables reach a compiling gate only when the wrapper is on.
        #[test]
        fn a_cargo_gate_never_gets_the_build_folder_as_a_variable_and_compiles_through_the_wrapper_when_there_is_one() {
            let d = tempfile::tempdir().unwrap();
            let mut ex = real(d.path());
            let var = "CARGO_TARGET_DIR";
            ex.env.insert(var.into(), "/mine".into());
            let mut g = gate("clippy a", "");
            g.program = "cargo".into();
            g.args = crate::cargo_target::with_target_dir(&["clippy".to_string()], "/t");
            let env_of = |ex: &RealExec| ex.call(&g).child_env(&ex.env);
            let plain = env_of(&ex);
            assert!(
                plain.iter().all(|(k, _)| k != "CARGO_TARGET_DIR" && k != "RUSTC_WRAPPER"),
                "{plain:?}"
            );
            ex.wrapper = crate::local_sccache::Lazy::ready(crate::local_sccache::Ready {
                bin: "/x/sccache".into(),
                vars: vec![("RUSTC_WRAPPER".into(), "/x/sccache".into())],
            });
            let wrapped = env_of(&ex);
            assert!(wrapped.contains(&("RUSTC_WRAPPER".into(), "/x/sccache".into())), "{wrapped:?}");
            assert!(wrapped.iter().all(|(k, _)| k != "CARGO_TARGET_DIR"), "{wrapped:?}");
            // A gate that is not cargo (conformance, a script) is never wrapped.
            let mut s = gate("conformance", "true");
            s.heavy = true;
            let sh = ex.call(&s).child_env(&ex.env);
            assert!(sh.iter().all(|(k, _)| k != "RUSTC_WRAPPER"), "{sh:?}");
            // In the kept folder of a row cargo marks what the row uses.
            let marks = |env: &[(String, String)]| env.iter().any(|(k, _)| k == devkit_build_sweep::marks::VARIABLE.0);
            assert!(marks(&plain) && marks(&wrapped) && !marks(&sh));
        }

        /// A long push's log folder is never pruned under it: a folder whose owner (the pid that made it, with the time of the record)
        /// still runs stays, whatever its age; one whose owner is gone, or that has no owner file, is pruned beyond the newest `keep`.
        #[test]
        fn a_run_folder_of_a_running_push_is_not_pruned_and_one_of_a_gone_push_is() {
            let d = tempfile::tempdir().unwrap();
            let root = d.path();
            let make = |name: &str, age: u64, owner: Option<u32>| {
                let dir = root.join(name);
                std::fs::create_dir(&dir).unwrap();
                if let Some(pid) = owner {
                    std::fs::write(dir.join("owner"), format!("{pid}\n")).unwrap();
                }
                let at = std::time::SystemTime::now() - Duration::from_secs(age);
                std::fs::File::open(&dir).unwrap().set_modified(at).unwrap();
            };
            make("running-old", 5000, Some(std::process::id()));
            make("gone-old", 4000, Some(4_000_000_000));
            make("unowned-old", 3000, None);
            make("new-1", 20, None);
            make("new-2", 10, None);
            prune_run_logs(root, 2);
            let mut left: Vec<String> = std::fs::read_dir(root)
                .unwrap()
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect();
            left.sort();
            assert_eq!(
                left,
                ["new-1", "new-2", "running-old"],
                "the running push's folder stays, the others beyond the newest two go"
            );
        }

        /// What the owner file says and what happens to a folder beyond the newest: one that cannot be read (a folder in its place, on every system)
        /// stays and is named, an empty one or one without a pid stays for a week, and none at all, or a pid that is gone, lets it go. One that
        /// stays never keeps the others.
        #[test]
        fn a_run_folder_whose_owner_cannot_be_read_stays_and_is_named() {
            let day = 24 * 3600;
            let now = std::time::SystemTime::now();
            let d = tempfile::tempdir().unwrap();
            let make = |name: &str, owner: Option<&str>, age: u64| {
                let dir = d.path().join(name);
                std::fs::create_dir(&dir).unwrap();
                let at = now - Duration::from_secs(age);
                match owner {
                    Some("<unread>") => std::fs::create_dir(dir.join("owner")).unwrap(),
                    Some(text) => {
                        std::fs::write(dir.join("owner"), text).unwrap();
                        let file = std::fs::File::options().write(true).open(dir.join("owner")).unwrap();
                        file.set_modified(at).unwrap();
                    }
                    None => {}
                }
                paddock_testkit::file_time::set_folder_time(&dir, at);
            };
            for (name, owner, age, _) in RUNS {
                make(name, owner, age * day);
            }
            make("newest", None, 0);
            let gone = |_: u32| paddock_proc::Presence::Gone;
            let mut said = Vec::new();
            let keep = Retention::newest_only(1);
            prune_run_logs_with(d.path(), &keep, &|_, _| paddock_proc::Presence::Gone, &gone, false, now, &mut |l| {
                said.push(l)
            });
            for (name, _, _, stays) in RUNS {
                assert_eq!(d.path().join(name).try_exists().unwrap(), stays, "{name}: {said:?}");
            }
            assert_eq!(said.len(), 1, "{said:?}");
            assert!(said[0].contains("unread") && said[0].contains("delete it by hand"), "{said:?}");
        }

        /// Name, owner file, age in days, and whether it stays.
        const RUNS: [(&str, Option<&str>, u64, bool); 9] = [
            ("unread", Some("<unread>"), 30, true),
            ("empty", Some(""), 6, true),
            ("no-pid", Some("x\n"), 6, true),
            ("empty-old", Some(""), 8, false),
            ("no-pid-old", Some("x\n"), 8, false),
            // Cut after two digits of a longer pid.
            ("cut", Some("42"), 6, true),
            ("cut-old", Some("42"), 8, false),
            ("missing", None, 6, false),
            ("gone", Some("4242\n"), 6, false),
        ];

        /// A run folder that can't be removed stays with its reason, and the next one goes.
        #[cfg(unix)]
        #[test]
        fn a_run_folder_that_cannot_be_removed_is_named() {
            if !paddock_testkit::file_rights_hold() {
                paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
            }
            let d = tempfile::tempdir().unwrap();
            for name in ["a", "b", "newest"] {
                std::fs::create_dir_all(d.path().join(name).join("in")).unwrap();
                std::fs::write(d.path().join(name).join("in/log"), "x").unwrap();
            }
            let now = std::time::SystemTime::now();
            for (name, days) in [("a", 30), ("b", 20)] {
                paddock_testkit::file_time::set_folder_time(&d.path().join(name), now - Duration::from_secs(days * 24 * 3600));
            }
            let shut = paddock_testkit::shut_folder(&d.path().join("a/in"), 0o555);
            let gone = |_: u32| paddock_proc::Presence::Gone;
            let mut said = Vec::new();
            let keep = Retention::newest_only(1);
            prune_run_logs_with(d.path(), &keep, &|_, _| paddock_proc::Presence::Gone, &gone, false, now, &mut |l| {
                said.push(l)
            });
            let left = ["a", "a.going/in/log", "b", "newest"].map(|p| d.path().join(p).try_exists().unwrap());
            drop(shut);
            assert!(said.len() == 1 && said[0].contains("a.going"), "{said:?}");
            assert_eq!(left, [false, true, false, true]);
            d.close().unwrap();
        }

        /// A run that cannot say that it uses its folder (a file in the folder's place) hears why.
        #[test]
        fn a_run_folder_that_cannot_be_claimed_is_an_error() {
            let d = tempfile::tempdir().unwrap();
            let dir = d.path().join("run_folder");
            claim(&dir).unwrap();
            assert_eq!(
                std::fs::read_to_string(dir.join("owner")).unwrap(),
                format!("{}\n", std::process::id())
            );
            std::fs::write(d.path().join("file"), "x").unwrap();
            assert!(claim(&d.path().join("file")).is_err());
            std::fs::create_dir_all(d.path().join("taken").join("owner")).unwrap();
            assert!(claim(&d.path().join("taken")).is_err(), "a folder in the place of the owner file");
        }

        /// A log folder that cannot be listed (a file in its place) is named; one that is not there is no news.
        #[test]
        fn a_folder_of_run_logs_that_cannot_be_listed_is_named() {
            let d = tempfile::tempdir().unwrap();
            std::fs::write(d.path().join("file"), "x").unwrap();
            let gone = |_: u32| paddock_proc::Presence::Gone;
            for (root, lines) in [("file", 1), ("none", 0)] {
                let mut said = Vec::new();
                let (root, now) = (d.path().join(root), std::time::SystemTime::now());
                let keep = Retention::newest_only(1);
                prune_run_logs_with(&root, &keep, &|_, _| paddock_proc::Presence::Gone, &gone, false, now, &mut |l| {
                    said.push(l)
                });
                assert_eq!(said.len(), lines, "{said:?}");
            }
        }

        /// P10 (ADR 0136, E17): a run folder whose owner's recorded start says gone while its pid runs is kept for a week and
        /// pruned over it, on Linux only. Injected: recorded says gone, the plain look says running.
        #[test]
        fn a_run_folder_whose_recorded_start_says_gone_while_the_pid_runs_is_pruned_only_over_a_week_on_linux() {
            let gone = |_: u32, _: i64| paddock_proc::Presence::Gone;
            let running = |_: u32| paddock_proc::Presence::Running;
            let day = 24 * 3600;
            let run = |age: u64, linux: bool, alive: &dyn Fn(u32) -> paddock_proc::Presence| {
                let d = tempfile::tempdir().unwrap();
                let old = d.path().join("old");
                std::fs::create_dir(&old).unwrap();
                std::fs::write(old.join("owner"), "4242\n").unwrap();
                let at = std::time::SystemTime::now() - Duration::from_secs(age);
                std::fs::File::open(&old).unwrap().set_modified(at).unwrap();
                std::fs::File::options()
                    .write(true)
                    .open(old.join("owner"))
                    .unwrap()
                    .set_modified(at)
                    .unwrap();
                let new = d.path().join("new");
                std::fs::create_dir(&new).unwrap();
                prune_run_logs_with(
                    d.path(),
                    &Retention::newest_only(1),
                    &gone,
                    alive,
                    linux,
                    std::time::SystemTime::now(),
                    &mut |l| panic!("{l}"),
                );
                old.try_exists().unwrap()
            };
            assert!(run(6 * day, true, &running), "Linux, under a week: kept");
            assert!(!run(8 * day, true, &running), "Linux, over a week: pruned");
            assert!(!run(6 * day, false, &running), "off Linux: the recorded start judges as before");
            assert!(
                !run(day, true, &|_| paddock_proc::Presence::Gone),
                "a pid really gone: pruned at once"
            );
        }

        /// The executor (`ci run`) starts cargo for a gate that is not cargo itself: when the gate hands it a build folder it compiles
        /// through the local sccache like a cargo gate does, and never gets the folder as a variable.
        #[test]
        fn a_gate_that_hands_the_executor_a_build_folder_compiles_through_the_wrapper() {
            let d = tempfile::tempdir().unwrap();
            let mut ex = real(d.path());
            ex.wrapper = crate::local_sccache::Lazy::ready(crate::local_sccache::Ready {
                bin: "/x/sccache".into(),
                vars: vec![("RUSTC_WRAPPER".into(), "/x/sccache".into())],
            });
            let mut g = gate("conformance-tests", "true");
            g.heavy = true;
            g.env.push(("PADDOCK_GATE_TARGET_DIR".into(), "/t/x".into()));
            let with = ex.call(&g).child_env(&ex.env);
            assert!(with.contains(&("RUSTC_WRAPPER".into(), "/x/sccache".into())), "{with:?}");
            g.env.clear();
            let without = ex.call(&g).child_env(&ex.env);
            assert!(
                without.iter().all(|(k, _)| k != "RUSTC_WRAPPER"),
                "a gate with no folder is never wrapped: {without:?}"
            );
        }

        /// The long rows get the hang limit of their kind, a short one keeps the one of its command; every row gets the row cap.
        #[test]
        fn a_rows_step_has_the_row_cap_and_the_hang_limit_of_its_kind() {
            for id in ["tests a", "clippy a", "clippy-windows a", "conformance-tests", "member-audits"] {
                let limit = step_opts(&gate(id, "")).stall;
                assert!(limit.is_some() && limit == hang_limit(first_word(id)), "{id}: {limit:?}");
            }
            let short = step_opts(&gate("fmt a", ""));
            assert_eq!((short.stall, short.run_max), (None, Some(ROW_CAP + CAP_GRACE)));
        }

        /// The row's step has them, not only the function that names them: `run` writes down what it was given.
        #[test]
        fn a_row_starts_with_its_limits() {
            let d = tempfile::tempdir().unwrap();
            let g = gate("tests a", "exit 0");
            assert_eq!(decide(&g, &real(d.path()), &test_subject()).kind(), Kind::Passed);
            let mut said = String::new();
            for file in std::fs::read_dir(d.path().join("run-state/logs")).unwrap().flatten() {
                said += &std::fs::read_to_string(file.path()).unwrap_or_default();
            }
            let start = said
                .lines()
                .find(|l| l.contains("LimitSeconds"))
                .expect("the start is written down");
            let start: serde_json::Value = serde_json::from_str(start).unwrap();
            let secs = |d: Option<Duration>| serde_json::json!(d.unwrap().as_secs());
            assert_eq!(start["LimitSeconds"], secs(step_opts(&g).run_max));
            assert_eq!(start["StillSeconds"], secs(step_opts(&g).stall));
        }

        /// A push that is stopped ends the row that runs, with all it started; it would sleep for two minutes else.
        #[test]
        fn a_stopped_push_ends_the_row_that_runs() {
            let d = tempfile::tempdir().unwrap();
            let ex = real(d.path());
            let g = Gate {
                heavy: false,
                ..gate("tests a", "echo > on; exec sleep 120")
            };
            let row = std::thread::scope(|s| {
                let row = s.spawn(|| decide(&g, &ex, &test_subject()));
                paddock_testkit::wait::wait_until("the row runs", || d.path().join("on").try_exists().unwrap());
                ex.stop.store(true, Ordering::SeqCst);
                row.join().unwrap()
            });
            assert_eq!(row.kind(), Kind::NotMeasured, "{row:?}");
            assert!(row.reason().contains("cancelled"), "{}", row.reason());
        }

        /// A row whose step was ended as hung or at its limit is not measured; one that ends by itself is judged by its own code, also by a
        /// code that `run` uses for such an end.
        #[test]
        fn a_hung_or_capped_row_is_told_from_one_that_ends_with_the_same_code() {
            let over = |exit: i32, by: Option<By>| Over {
                end: paddock_run::capture::RunEnd {
                    exit,
                    seconds: 910.0,
                    hung: by == Some(By::Still),
                    class: None,
                    quiet_max_secs: None,
                    held_secs: None,
                },
                by,
                why: "hung: no output for 900 s".into(),
                status: None,
                log: None,
                waited: Duration::ZERO,
            };
            let end = |exit, by| end_of(&over(exit, Some(by))).unwrap();
            assert_eq!(end(81, By::Still), ("hung: no output for 900 s".into(), Ending::Hung));
            let judged = By::Judge(paddock_run::launch::Finding {
                what: Ok(paddock_run::programs::Judged::Silence),
                after: Duration::from_secs(1800),
            });
            assert_eq!(end(81, judged).1, Ending::Hung);
            assert_eq!(end(80, By::Limit), ("timed out after 910 s of running".into(), Ending::RowCap));
            assert_eq!(end(143, By::Stop(15)), ("cancelled".into(), Ending::Cancelled));
            assert!(end_of(&over(127, None)).is_err(), "it never ran");
            let d = tempfile::tempdir().unwrap();
            let ex = real(d.path());
            assert_eq!(decide(&gate("tests a", "exit 0"), &ex, &test_subject()).kind(), Kind::Passed);
            for code in [80, 81] {
                let row = decide(&gate("tests a", &format!("exit {code}")), &ex, &test_subject());
                assert_eq!(row.kind(), Kind::Failed, "its own exit {code}");
            }
        }

        /// A stand-in step (paddock-testkit's `StandIn`: no shell fixture) that prints one line and then sleeps `sleep` seconds.
        fn quiet_step(dir: &Path, sleep: u64) -> Gate {
            let step = paddock_testkit::StandIn::new(dir, "quiet-step")
                .stdout("compiling x")
                .sleeps(Duration::from_secs(sleep))
                .install()
                .unwrap();
            Gate {
                program: step.program().to_string_lossy().to_string(),
                args: Vec::new(),
                heavy: false,
                ..gate("tests quiet", "")
            }
        }

        /// A watchdog for the tests: watches every step and ends it at its `after`-th look; records what it was shown.
        struct Fires {
            after: u32,
            seen: Arc<Mutex<Vec<(u64, String, bool)>>>,
        }

        struct FiresWatch {
            n: u32,
            after: u32,
            seen: Arc<Mutex<Vec<(u64, String, bool)>>>,
        }

        impl Watchdog for Fires {
            fn name(&self) -> &str {
                "fake"
            }
            fn watch(&self, _step: &StepInfo<'_>) -> Option<Box<dyn StepWatch>> {
                Some(Box::new(FiresWatch {
                    n: 0,
                    after: self.after,
                    seen: Arc::clone(&self.seen),
                }))
            }
        }

        impl StepWatch for FiresWatch {
            fn check(&mut self, o: &Observation<'_>) -> Option<Stuck> {
                self.seen
                    .lock()
                    .unwrap()
                    .push((o.log_len, o.last_line.to_string(), o.cpu.is_some()));
                self.n += 1;
                (self.n >= self.after).then(|| Stuck {
                    guard: "fake".into(),
                    reason: "the stand-in went quiet".into(),
                    quiet: Duration::from_secs(300),
                })
            }
        }

        /// The positive control of the watchdog plumbing (ER-33): a step its watch ends is stopped long before it would have ended,
        /// and its row is "not measured: stuck", never a pass, with the step, the last output line and the guard named.
        #[test]
        fn a_step_the_watchdog_ends_is_not_measured_stuck_and_the_guard_is_named() {
            let d = tempfile::tempdir().unwrap();
            let mut ex = real(d.path());
            let seen = Arc::new(Mutex::new(Vec::new()));
            ex.watchdog = Arc::new(Fires {
                after: 2,
                seen: Arc::clone(&seen),
            });
            let g = quiet_step(d.path(), 60);
            // No assertion on elapsed wall time (ER-12: a busy machine never fails a test): the step is a 60 s sleep that would pass, so
            // a row that is "not measured: stuck" with the guard named is the proof that the watchdog stopped it, not the step's end.
            let r = decide(&g, &ex, &test_subject());
            assert_eq!(
                r.kind(),
                Kind::NotMeasured,
                "the step was stopped by the watchdog, not waited for to a pass: {r:?}"
            );
            let why = r.reason();
            assert!(why.starts_with("stuck:") && why.contains("last output line: compiling x"), "{why}");
            assert!(why.contains("stuck (fake)") && why.contains("no progress for 300 s"), "{why}");
            assert_eq!(r.ended_by.as_deref(), Some("fake"));
            let seen = seen.lock().unwrap();
            assert!(
                seen.len() >= 2 && seen.iter().all(|(len, line, cpu)| *len > 0 && line == "compiling x" && *cpu),
                "{seen:?}"
            );
            let phases = std::fs::read_to_string(d.path().join("logs/phases.log")).unwrap();
            assert!(phases.contains("ended by guard: fake"), "{phases}");
        }

        /// The same step with a watch that never fires, and with no watchdog, runs to its end and passes: the guard ends nothing by
        /// itself, only what its watch says.
        #[test]
        fn a_step_whose_watch_stays_silent_runs_to_its_end_and_passes() {
            let d = tempfile::tempdir().unwrap();
            let mut ex = real(d.path());
            let g = quiet_step(d.path(), 2);
            let r = decide(&g, &ex, &test_subject());
            assert_eq!((r.kind(), r.ended_by.clone()), (Kind::Passed, None), "{r:?}");
            ex.watchdog = Arc::new(Fires {
                after: u32::MAX,
                seen: Arc::default(),
            });
            let r = decide(&g, &ex, &test_subject());
            assert_eq!((r.kind(), r.ended_by.clone()), (Kind::Passed, None), "{r:?}");
        }

        /// A stand-in step printing `lines` (each one output line), then sleeping `sleep` seconds, read as cargo's JSON progress.
        fn json_step(dir: &Path, lines: &[&str], sleep: u64) -> Gate {
            let mut step = paddock_testkit::StandIn::new(dir, "json-step");
            for l in lines {
                step = step.stdout(l);
            }
            let step = step.sleeps(Duration::from_secs(sleep)).install().unwrap();
            Gate {
                program: step.program().to_string_lossy().to_string(),
                args: Vec::new(),
                heavy: false,
                progress: crate::pre_push::progress::Progress::CargoJson,
                ..gate("tests json", "")
            }
        }

        const UNIT_LINE: &str = r#"{"reason":"compiler-artifact","package_id":"x 0.1.0","fresh":false}"#;

        fn stall_dog(mode: crate::pre_push::stall::Mode, gap: u64, history: Option<&Path>) -> Arc<dyn Watchdog> {
            Arc::new(crate::pre_push::stall::StallWatchdog::new(
                mode,
                Duration::from_secs(gap),
                history.map(|p| Arc::new(crate::pre_push::history::History::new(p))),
            ))
        }

        /// The positive control of the progress watchdog (ER-33, ER-41): a step that finished one unit and then shows nothing is
        /// stopped as stuck (enforcing), its stacks written, long before the step would have ended; the same step in report-only
        /// mode is left running and passes, with "would have stopped" in its phase line.
        #[test]
        fn a_step_that_shows_no_progress_for_the_gap_is_stuck_when_enforced_and_only_reported_otherwise() {
            use crate::pre_push::stall::Mode;
            let d = tempfile::tempdir().unwrap();
            let mut ex = real(d.path());
            ex.watchdog = stall_dog(Mode::Enforce, 3, None);
            let g = json_step(d.path(), &[UNIT_LINE], 60);
            // No wall-time assertion (ER-12): the 60 s step would pass, so "not measured: stuck" is the proof it was stopped.
            let r = decide(&g, &ex, &test_subject());
            assert_eq!(r.kind(), Kind::NotMeasured, "stopped, not waited for to a pass: {r:?}");
            assert!(
                r.reason().starts_with("stuck:") && r.reason().contains("progress watchdog"),
                "{}",
                r.reason()
            );
            assert!(r.ended_by.as_deref().is_some_and(|g| g.starts_with("progress watchdog")));
            // the report-only control: the same silence, a step that ends by itself after 8 s
            let d = tempfile::tempdir().unwrap();
            let mut ex = real(d.path());
            ex.watchdog = stall_dog(Mode::ReportOnly, 3, None);
            let g = json_step(d.path(), &[UNIT_LINE], 8);
            let r = decide(&g, &ex, &test_subject());
            assert_eq!(r.kind(), Kind::Passed, "report-only never ends a step: {r:?}");
            let phases = std::fs::read_to_string(d.path().join("logs/phases.log")).unwrap();
            assert!(phases.contains("watchdog: would have stopped"), "{phases}");
        }

        /// Cargo waiting for another cargo's file lock is a wait state, not a stall: the same silence that is stuck above is not
        /// stuck when the step's last line says it waits for a lock.
        #[test]
        fn a_step_waiting_for_a_file_lock_is_not_stuck() {
            use crate::pre_push::stall::Mode;
            let d = tempfile::tempdir().unwrap();
            let mut ex = real(d.path());
            ex.watchdog = stall_dog(Mode::Enforce, 3, None);
            let g = json_step(d.path(), &[UNIT_LINE, "    Blocking waiting for file lock on build directory"], 8);
            let r = decide(&g, &ex, &test_subject());
            assert_eq!((r.kind(), r.ended_by.clone()), (Kind::Passed, None), "{r:?}");
        }

        /// ER-33: a `./dev` child (`gen check`) that exits 6 says it did not look (a generator NOT MEASURED), which is not a finding in
        /// the change. The row reads not measured with the child's reason, never failed. Controls: exit 1 is still a failure, and a row
        /// that is not a `./dev` child keeps exit 6 as a failure (no such contract for other programs).
        #[test]
        fn a_dev_child_that_exits_6_is_not_measured_not_failed() {
            let d = tempfile::tempdir().unwrap();
            let ex = real(d.path());
            let said = "echo '::error::gen wire: NOT MEASURED: the build phase failed (link)' >&2";
            let child = |code: u8, queues: bool| Gate {
                heavy: false,
                child_builds: queues,
                ..gate("goldens", &format!("{said}; exit {code}"))
            };
            let r = decide(&child(6, true), &ex, &test_subject());
            assert_eq!(r.kind(), Kind::NotMeasured, "{r:?}");
            assert!(
                r.reason().contains("NOT MEASURED") && r.reason().contains("exit 6"),
                "{}",
                r.reason()
            );
            assert_eq!(
                decide(&child(1, true), &ex, &test_subject()).kind(),
                Kind::Failed,
                "exit 1 is a finding"
            );
            assert_eq!(
                decide(&child(6, false), &ex, &test_subject()).kind(),
                Kind::Failed,
                "another program's 6 is not the contract"
            );
        }

        /// A finished step is written to the history, cold or warm by its build folder.
        #[test]
        fn a_finished_step_is_recorded_in_the_history_cold_or_warm() {
            use crate::pre_push::stall::Mode;
            let d = tempfile::tempdir().unwrap();
            let mut ex = real(d.path());
            let h = d.path().join("step-history.jsonl");
            ex.watchdog = stall_dog(Mode::ReportOnly, 900, Some(&h));
            // a step shorter than one look (a second) is never watched and so leaves no record: this one lasts two
            let mut g = json_step(d.path(), &[UNIT_LINE, "error: the lint"], 2);
            g.id = "clippy crates".into();
            g.cwd = String::new();
            g.build_dir = Some("nothing-built-here".into());
            let r = decide(&g, &ex, &test_subject());
            assert_eq!(r.kind(), Kind::Passed, "the stand-in exits 0: {r:?}");
            let recs = crate::pre_push::history::History::new(&h).records();
            assert_eq!(recs.len(), 1, "{recs:?}");
            assert_eq!(
                (recs[0].kind.as_str(), recs[0].cold, recs[0].ok, recs[0].events),
                ("clippy", true, true, 1)
            );
        }

        /// With the build folder held by another run the step is not measured at the allowance (it never started), and once the folder is
        /// free the same step passes.
        #[test]
        fn a_row_waits_for_its_build_folder_before_it_starts() {
            let d = tempfile::tempdir().unwrap();
            let mut ex = real(d.path());
            ex.folder_limit = Duration::ZERO;
            let mut g = gate("clippy a", "true");
            g.build_dir = Some("tgt/a".into());
            let lock_path = ex.build_lock_path("tgt/a");
            std::fs::create_dir_all(lock_path.parent().unwrap()).unwrap();
            let other = std::fs::OpenOptions::new().create(true).append(true).open(&lock_path).unwrap();
            let other = paddock_env::held_lock::HeldLock::lock(other, paddock_env::held_lock::Mode::Exclusive).unwrap();
            let limits = Limits {
                stall: Duration::from_secs(2),
            };
            let r = decide_with(&g, &ex, limits, &test_subject(), &mut |_| {});
            assert_eq!(r.kind(), Kind::NotMeasured, "{r:?}");
            assert!(r.reason().contains("build folder is in use"), "{}", r.reason());
            drop(other);
            let r = decide_with(&g, &ex, limits, &test_subject(), &mut |_| {});
            assert_eq!(r.kind(), Kind::Passed, "the control: free folder, same step: {r:?}");
        }

        /// User decision 756b: two rows of one push that build in one folder take turns through the push's folder lock, and the
        /// second one's wait, longer than the stall window, is judged by its holder's progress (a row inside its cap), never as a
        /// hang. The planning side (every building row's key is the folder cargo builds in) is
        /// `tests::worktrees::every_building_row_locks_the_folder_cargo_builds_in`.
        #[test]
        fn two_rows_of_one_folder_take_turns_and_the_waiting_one_is_not_ended() {
            let d = tempfile::tempdir().unwrap();
            let ex = real(d.path());
            // Each row works (prints) for about 3 s, longer than the 2 s stall window, so whichever goes second waits that long.
            let working = "i=0; while [ $i -lt 3 ]; do echo step $i; sleep 1; i=$((i+1)); done";
            let mut first = gate("clippy a", working);
            first.build_dir = Some("tgt/shared".into());
            let mut second = gate("tests a", working);
            second.build_dir = Some("tgt/shared".into());
            let planned = vec![Planned::Run(first), Planned::Run(second)];
            let stop = AtomicBool::new(false);
            let opts = RunOpts {
                queue_stall: Duration::from_secs(2),
                stop: &stop,
                subject: &test_subject(),
                reuse: None,
            };
            let (rows, timings) = run_all_timed(&planned, &ex, &opts);
            for (id, row) in &rows {
                assert_eq!(row.kind(), Kind::Passed, "{id}: {row:?}");
            }
            // The control: the row that went second did wait for the folder, longer than the stall window.
            let queued = timings.values().map(|t| t.queued).fold(0.0, f64::max);
            assert!(queued >= 2.0, "the second row waited {queued} s for the folder: {timings:?}");
        }

        /// There is no total shared by the rows (2026-11-21): a 6 s step runs to its end and passes, heavy or not, and what ends a step is
        /// its own row cap.
        #[test]
        fn a_row_is_bounded_only_by_its_own_cap() {
            let d = tempfile::tempdir().unwrap();
            let ex = real(d.path());
            let g = quiet_step(d.path(), 6);
            let r = decide(&g, &ex, &test_subject());
            assert_eq!(r.kind(), Kind::Passed, "{r:?}");
            // a heavy row through another heavy (no way to split its queue from its run) is bounded by the row cap from its start
            let mut g = quiet_step(d.path(), 6);
            g.heavy = true;
            let r = decide(&g, &ex, &test_subject());
            assert_eq!(r.kind(), Kind::Passed, "{r:?}");
        }

        /// Review P2-1: every decision about an ending reads the type. A cut-short ending is exactly one that is not the run's own (the
        /// guards, the cap, the person, the output cap); the guard named is the watchdog's or the row cap.
        #[test]
        fn the_ending_type_answers_cut_short_and_guard_for_every_ending() {
            let stuck = Ending::Stuck {
                guard: "fake".into(),
                last_line: String::new(),
            };
            let all = [
                (Ending::Exited, false, None),
                (stuck, true, Some("fake")),
                (Ending::RowCap, true, Some("row cap")),
                (Ending::Cancelled, true, None),
                (Ending::FolderInUse, false, None),
                (Ending::OutputCap, true, None),
                (Ending::Hung, true, Some("hang detector")),
            ];
            for (e, cut, guard) in all {
                assert_eq!(e.cut_short(), cut, "{e:?}");
                assert_eq!(e.guard().as_deref(), guard, "{e:?}");
            }
            assert_eq!(Ending::from_how("timed out after 5 s"), Ending::RowCap);
            assert_eq!(Ending::from_how("cancelled"), Ending::Cancelled);
            assert_eq!(Ending::from_how("exit 101"), Ending::Exited);
        }

        /// Review P2-2: the lock files live under the state folder the caller gave, never beside the logs or in the temp folder.
        #[test]
        fn the_build_folder_locks_live_under_the_given_state_folder() {
            let d = tempfile::tempdir().unwrap();
            let ex = real(d.path());
            let p = ex.build_lock_path("tgt/a");
            assert!(p.starts_with(d.path().join("state").join("build-locks")), "{}", p.display());
            assert_ne!(p, ex.build_lock_path("tgt/b"), "one file per folder");
            assert_eq!(p, ex.build_lock_path("tgt/a"), "the same folder, the same file");
        }

        /// The row cap is the backstop: a step still running when it is spent is stopped (its stacks written first) and "not measured",
        /// never a pass, and the summary names the cap.
        #[test]
        fn a_step_still_running_at_the_row_cap_is_not_measured_and_names_it() {
            let d = tempfile::tempdir().unwrap();
            let mut ex = real(d.path());
            ex.row_cap = Duration::from_secs(2);
            let g = quiet_step(d.path(), 60);
            // No wall-time assertion (ER-12): the 60 s step would pass, so "not measured, ended by the row cap" is the proof.
            let r = decide(&g, &ex, &test_subject());
            assert_eq!(r.kind(), Kind::NotMeasured, "{r:?}");
            assert_eq!(r.ended_by.as_deref(), Some("row cap"));
            assert!(r.reason().contains("timed out"), "{}", r.reason());
            let stacks = std::fs::read_dir(d.path().join("logs"))
                .unwrap()
                .flatten()
                .any(|f| f.file_name().to_string_lossy().ends_with(".stacks.txt"));
            assert!(stacks, "the stacks were written before the tree was ended");
        }

        #[test]
        fn a_run_ended_at_its_limit_says_which_limit_ran_out() {
            let done = Done {
                success: false,
                how: "timed out after 700 s of running".into(),
                tail: String::new(),
                log: None,
                timing: Some(Timing { queued: 5.0, ran: 700.0 }),
                ending: Ending::RowCap,
            };
            assert_eq!(run_limit_note(&done), "; the row cap of 60 min spent after 700 s of run");
            let other = Done {
                how: "exit 1".into(),
                ending: Ending::Exited,
                ..done
            };
            assert_eq!(run_limit_note(&other), "", "any other ending says nothing");
        }

        #[test]
        fn the_grace_beyond_the_row_cap_outlasts_the_stack_capture() {
            assert!(
                CAP_GRACE >= crate::run_step::STACK_CAPTURE_LIMIT + Duration::from_secs(15),
                "{CAP_GRACE:?}"
            );
        }
    }
}
