//! What a run's page and its file for programs say, as facts: one type for each section. Whoever reads the server fills them in, whoever draws
//! or writes a file only takes from here, so the two can't differ. Nothing here reads, draws or judges a commit.
//!
//! - A value that could not be read is an error with its reason ([`Known`]), never 0, none or a pass (ER-33). `Known<Option<..>>` tells the
//!   two apart: `Ok(None)` is known not to be there.
//! - Every text is a [`Shown`]: anybody can open the page that lies with a run.
//! - A job is named in the other sections by its place in [`Report::jobs`]: [`JobAt`].
//! - How the run ended is not kept but worked out from the jobs, in [`Report::outcome`] alone.
//! - A new section is a new [`Known`] field of [`Report`], so that an older file reads as "not in this report"; the ones that are there keep
//!   their form.
//! - [`look`] holds the names of the page's look, so that no block writes one by hand.

use super::compare::Comparison;
use super::model::Micros;
use crate::ci_runs::role::Role;
use crate::shown::{Known, Shown, count, number};

/// One run, whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// Which run it is, and how it ended.
    pub run: Run,
    /// Every job of the run's newest try, by its start; those without one last. An earlier try's job that ran again is not among them, and
    /// neither is the job that makes the page. A list that could not be read makes no report: an empty one says that the run has no job.
    pub jobs: Vec<Job>,
    /// The jobs that decided when it ended.
    pub chain: Known<Chain>,
    /// What the time on the way to the end went into.
    pub time: Known<Time>,
    /// The jobs that failed. Empty is a claim: every job that ended was looked at.
    pub failures: Known<Vec<Failure>>,
    /// What nobody looked at or could read. An error when nobody looked for that.
    pub not_measured: Known<NotMeasured>,
    /// How busy the machines were, what the programs did, and the warnings.
    pub load: Known<Load>,
    /// What this machine did for the run.
    pub here: Here,
    /// What it takes to do the run again.
    pub repeat: Known<Repeat>,
    /// Its times beside those of earlier runs; an error is the reason why there is no fair comparison.
    pub beside: Known<Comparison>,
    /// What would have made it shorter, and what it did more than once.
    pub advice: Known<super::advice::Advice>,
}

/// How a run ended. Tests that could not look don't make it red, and it is no clean pass with them either; nor is it one with a job of which
/// nobody knows why it did not run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunOutcome {
    /// Every job is good, and nothing is left open.
    Passed,
    /// Every job that ran is good, and this stands beside it.
    PassedBut {
        /// The run was started for a part of the work: so many jobs passed, and so many were left out.
        part: Option<(usize, usize)>,
        /// This many tests could not look and are not known to have been so before.
        blind: usize,
        /// Why there may be more.
        maybe_more: Option<Shown>,
        /// This many jobs did not run, and why is not known.
        unexplained: usize,
    },
    /// Every other ending; never [`Outcome::Passed`].
    Other(Outcome),
}

impl RunOutcome {
    /// The words for it, which stand at the head of the page.
    pub fn words(&self) -> String {
        let (part, blind, maybe_more, unexplained) = match self {
            RunOutcome::Passed => return Outcome::Passed.word().into(),
            RunOutcome::Other(o) => return o.word().into(),
            RunOutcome::PassedBut {
                part,
                blind,
                maybe_more,
                unexplained,
            } => (*part, *blind, maybe_more.is_some(), *unexplained),
        };
        let blind = match (blind, maybe_more) {
            (0, false) => None,
            (0, true) => Some("whether every test could check what it is for is not known".into()),
            (_, false) => Some(could_not_check(blind)),
            (_, true) => Some(format!("at least {}", could_not_check(blind))),
        };
        // says-none: it counts jobs that the server lists as left out
        let left_out = (unexplained > 0).then(|| format!("why {} did not run is not known", count(unexplained, "job", "jobs")));
        let passed = part.map(|(passed, left_out)| {
            let were = if left_out == 1 { "was" } else { "were" };
            format!("{} passed, {} {were} left out", count(passed, "job", "jobs"), number(left_out))
        });
        let mut words = vec![passed.unwrap_or_else(|| Outcome::Passed.word().to_string())];
        words.extend(blind);
        words.extend(left_out);
        words.join(", ")
    }

    /// The colour of its mark.
    pub fn look(&self) -> &'static str {
        match self {
            RunOutcome::Passed => look::PASSED,
            RunOutcome::PassedBut { .. } => look::NOT_MEASURED,
            RunOutcome::Other(o) => o.look(),
        }
    }
}

/// That so many tests could not check what they are for.
pub fn could_not_check(tests: usize) -> String {
    let what = if tests == 1 { "it is" } else { "they are" };
    format!("{} could not check what {what} for", count(tests, "test", "tests"))
}

impl Report {
    /// How the run ended, from its jobs. It has passed only when every job is known to be good. A job that may fail makes no run red, but the
    /// run is not over before it.
    pub fn outcome(&self) -> RunOutcome {
        let other = RunOutcome::Other;
        let has = |is: fn(&Outcome) -> bool| self.jobs.iter().find(|j| j.optional != Ok(true) && is(&j.outcome));
        if self.jobs.is_empty() {
            // says-none: the list was read whole, or there would be no report
            return other(Outcome::NotKnown("the server lists no job of this run".into()));
        }
        let failed = |j: &&Job| j.outcome == Outcome::Failed;
        if self.jobs.iter().any(|j| j.optional == Ok(false) && failed(&j)) {
            return other(Outcome::Failed);
        }
        if self.jobs.iter().any(|j| j.outcome == Outcome::Open) {
            return other(Outcome::Open);
        }
        // Whether the run is red because of it is not known, so no other ending is either.
        if let Some(Job {
            name, optional: Err(why), ..
        }) = self.jobs.iter().filter(failed).find(|j| j.optional.is_err())
        {
            let parts = [name.clone(), " failed, and whether it may is not known: ".into(), why.clone()];
            return other(Outcome::NotKnown(parts.into()));
        }
        if let Some(Job {
            name,
            outcome: Outcome::NotKnown(why),
            ..
        }) = has(|o| matches!(o, Outcome::NotKnown(_)))
        {
            return other(Outcome::NotKnown([name.clone(), ": ".into(), why.clone()].into()));
        }
        for ending in [Outcome::Cancelled, Outcome::NotMeasured] {
            if self.jobs.iter().any(|j| j.optional != Ok(true) && j.outcome == ending) {
                return other(ending);
            }
        }
        // A job that only calls others did nothing itself.
        if !self.jobs.iter().any(|j| j.outcome == Outcome::Passed && !j.calls) {
            // says-none: every job of the list was looked at
            return other(Outcome::DidNotRun(Ok("none of its jobs ran".into())));
        }
        let (blind, maybe_more) = match &self.not_measured {
            Ok(looked) => looked.could_not_look(),
            Err(why) => (0, Some(why.clone())),
        };
        // conformance: dropped-error — the reason stands with the job itself; here they are counted
        let left_out = |j: &&Job| j.optional != Ok(true) && matches!(j.outcome, Outcome::DidNotRun(Err(_)));
        let unexplained = self.jobs.iter().filter(left_out).count();
        let real = |is: fn(&Outcome) -> bool| self.jobs.iter().filter(|j| !j.calls && is(&j.outcome)).count();
        let missing = real(|o| matches!(o, Outcome::DidNotRun(_)));
        let part = (self.run.asked != Asked::Whole && missing > 0).then(|| (real(|o| *o == Outcome::Passed), missing));
        match (part, blind, &maybe_more, unexplained) {
            (None, 0, None, 0) => RunOutcome::Passed,
            _ => RunOutcome::PassedBut {
                part,
                blind,
                maybe_more,
                unexplained,
            },
        }
    }

    /// Whether a job of it still goes, or waits for a machine.
    pub fn is_open(&self) -> bool {
        self.jobs.iter().any(|j| j.outcome == Outcome::Open)
    }

    /// When the last of its jobs ended. While one is open, or the end of one is missing, it is not known.
    pub fn ended(&self) -> Known<Micros> {
        let mut last = None;
        for j in &self.jobs {
            if j.outcome == Outcome::Open {
                return Err([j.name.clone(), " is not over yet".into()].into());
            }
            let ended = j.ended.clone().map_err(|why| Shown::from([j.name.clone(), ": ".into(), why]))?;
            last = last.max(ended);
        }
        last.ok_or_else(|| "none of its jobs ran".into())
    }

    /// When a machine could have taken the job: it was made, and what it needs had ended.
    pub fn ready(&self, job: &Job) -> Known<Micros> {
        let mut at = job.created.clone()?;
        for need in job.needs.as_ref().map_err(Clone::clone)? {
            let Some(need) = self.jobs.get(need.0) else { continue };
            if let Some(ended) = need.ended.clone()? {
                at = at.max(ended);
            }
        }
        Ok(at)
    }
}

/// A job, by its place in [`Report::jobs`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct JobAt(pub usize);

/// How a job, a step or a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The server calls it a success. Tests in it that could not look stand in [`NotMeasured::blind`].
    Passed,
    /// Something failed.
    Failed,
    /// Nothing failed, but it could not look.
    NotMeasured,
    /// How it ended is not known, and why.
    NotKnown(Shown),
    /// It was left out, and why.
    DidNotRun(Known<Shown>),
    /// Somebody or something ended it early.
    Cancelled,
    /// It waits or runs still.
    Open,
}

impl Outcome {
    /// The word for it.
    pub fn word(&self) -> &'static str {
        match self {
            Outcome::Passed => "Passed",
            Outcome::Failed => "Failed",
            Outcome::NotMeasured => "Not measured",
            Outcome::NotKnown(_) => "Not known",
            // says-none: the word for an ending that somebody else worked out
            Outcome::DidNotRun(_) => "Did not run",
            Outcome::Cancelled => "Cancelled",
            Outcome::Open => "Not over yet",
        }
    }

    /// The colour of its mark. The word stands beside it, always.
    pub fn look(&self) -> &'static str {
        match self {
            Outcome::Passed => look::PASSED,
            Outcome::Failed => look::FAILED,
            Outcome::NotMeasured => look::NOT_MEASURED,
            Outcome::NotKnown(_) => look::NOT_KNOWN,
            Outcome::DidNotRun(Ok(_)) => look::SKIPPED,
            // conformance: dropped-error — the reason stands on the page beside the mark; the mark says that nobody knows whether that is right
            Outcome::DidNotRun(Err(_)) => look::NOT_KNOWN,
            Outcome::Cancelled => look::CANCELLED,
            Outcome::Open => look::OPEN,
        }
    }
}

/// Which part of the work a run was started for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    /// All that its plan finds to do.
    Whole,
    /// Only what had failed in this run.
    FailedOf(u64),
    /// One part, for example one system's.
    Part,
}

/// Which run it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// Its id.
    pub id: u64,
    /// Which attempt of it this is.
    pub attempt: u64,
    /// Its page on the server.
    pub url: Shown,
    /// The file of its workflow (`ci.yml`).
    pub workflow: Shown,
    /// What it is for.
    pub role: Role,
    /// The first line of the commit.
    pub title: Known<Shown>,
    /// The commit.
    pub commit: Shown,
    /// The branch or the tag.
    pub git_ref: Known<Shown>,
    /// Which part of the work it was started for.
    pub asked: Asked,
    /// The commit that the plan compared it with; `None` when it was to run everything.
    pub compared_with: Known<Option<Shown>>,
    /// When it was made. Another try keeps the time of the first.
    pub created: Known<Micros>,
    /// When the server was asked.
    pub as_of: Micros,
}

/// One job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// Its id on the server.
    pub id: u64,
    /// Its name, as the server shows it.
    pub name: Shown,
    /// Its page on the server, where the log is.
    pub url: Shown,
    /// How it ended.
    pub outcome: Outcome,
    /// The run is not red because of it (`continue-on-error`).
    pub optional: Known<bool>,
    /// It has no steps and no machine: it calls another workflow, whose jobs stand beside it. It is in no sum of the jobs.
    pub calls: bool,
    /// The machine that took it; `None` when none did.
    pub machine: Known<Option<Machine>>,
    /// When it was queued.
    pub created: Known<Micros>,
    /// When it began; `None` when it did not.
    pub started: Known<Option<Micros>>,
    /// When it ended; `None` while it is open or when it never began.
    pub ended: Known<Option<Micros>>,
    /// The jobs that had to end before it could begin.
    pub needs: Known<Vec<JobAt>>,
    /// Its steps, in order.
    pub steps: Vec<Step>,
    /// The time in which it only waited for somebody else, as far as its log says.
    pub waits: Known<Vec<Wait>>,
    /// The last line of its log, which says how far it came when it was cut; `None` when it did not run.
    pub last_line: Known<Option<LastLine>>,
    /// How many tests it ran and left out, by the sums of its test runs; `None` when no test run has one.
    pub tests: Known<Option<Counted>>,
}

/// The last line of a log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LastLine {
    /// Its time.
    pub at: Known<Micros>,
    /// What it says.
    pub text: Shown,
    /// Why the log is not whole: a test runner began in it and did not end, or its counts name more tests than the log does. `None` when
    /// nothing in the log says so.
    pub cut: Option<Shown>,
}

/// A machine that takes jobs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    /// Its name on the server.
    pub name: Shown,
    /// What a job asks for to get it (`windows`).
    pub labels: Vec<Shown>,
}

/// A step of a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// Its name.
    pub name: Shown,
    /// How it ended.
    pub outcome: Outcome,
    /// When it began; `None` when it did not.
    pub started: Known<Option<Micros>>,
    /// When it ended; `None` while it runs or when it never began.
    pub ended: Known<Option<Micros>>,
}

/// A time in which a job waited while a machine had it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wait {
    /// When it began.
    pub from: Micros,
    /// When it was over. Where the log does not say it, the wait took at least until the job's next line.
    pub to: Known<Micros>,
    /// What for.
    pub on: WaitedFor,
}

/// What a job waited for while a machine had it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaitedFor {
    /// Room on the machine: its processors were in use, its memory was taken, or somebody else was to go first.
    Room,
    /// Another job.
    Other(OtherWork),
}

/// Work of another job that one waited for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherWork {
    /// What it did, in words that go on from "was": `building ...`.
    pub what: Shown,
    /// Which job it was.
    pub held_by: Known<Holder>,
}

/// Who kept a job waiting.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Holder {
    /// A job of this run.
    Job(JobAt),
    /// A job of another run.
    OtherRun {
        /// The run.
        run: u64,
        /// The job's name.
        job: Shown,
    },
}

/// The jobs that decided when the run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chain {
    /// From the first to the one that ended last; in a failed run to the first failure.
    pub links: Vec<Link>,
    /// How long the run went on after the end of the chain: only after a failure.
    pub ran_on: Micros,
}

/// One job of the chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    /// The job.
    pub job: JobAt,
    /// Why it did not begin earlier.
    pub cause: Cause,
}

/// Why a job of the chain did not begin earlier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cause {
    /// Nothing came before it.
    First,
    /// Somebody started it again, and what it needs had ended long before.
    StartedAgain,
    /// It can't be told, and why: only the first job of a chain has this, for the chain can't go on behind it.
    NotKnown(Shown),
    /// It began when this job, which it needs, had ended.
    Needed(JobAt),
    /// It waited this long for a place on its machine.
    Place {
        /// How long.
        waited: Micros,
        /// Who had the place until then.
        held_by: Known<Holder>,
    },
}

/// What the time from the run's beginning to the end of its chain went into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Time {
    /// The length that the parts are of.
    pub length: Micros,
    /// The parts, the largest first.
    pub parts: Vec<TimePart>,
}

impl Time {
    /// How much of the length no part explains; below zero when the parts are more than it. The page says it when it is not 0.
    pub fn left_over(&self) -> Micros {
        self.length - self.parts.iter().map(|p| p.took).sum::<Micros>()
    }
}

/// A part of the time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimePart {
    /// What was done.
    pub kind: Kind,
    /// How long, all together.
    pub took: Micros,
    /// The step that took most of it.
    pub longest_step: Option<Shown>,
    /// How much of it that step took.
    pub longest_took: Known<Option<Micros>>,
}

/// What a time went into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// Everything a job needs had ended, and no machine had taken it yet.
    WaitedForMachine,
    /// A job waited for what another one did.
    WaitedForJob,
    /// Until somebody started it again: an earlier try, and the time after it.
    EarlierTry,
    /// A kind of work of the settings (`docs/runs.toml`, `[phases]`), by its name there.
    Work(Shown),
    /// Work that no pattern of the settings knows.
    Other,
    /// Nobody could read what was done.
    NotKnown,
}

/// How busy the machines were, what the programs did, and the warnings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Load {
    /// The machines, in the order in which they took their first job.
    pub machines: Known<Vec<Curve>>,
    /// The jobs that keep a record.
    pub jobs: Vec<JobLoad>,
    /// What the jobs warned of, the helpers that did not work first.
    pub warnings: Vec<Warned>,
    /// How many more warnings are about a place in the code.
    pub in_code: usize,
    /// The jobs that gave them.
    pub in_code_by: Vec<JobAt>,
}

/// How many processors of a machine were busy, in hundredths of one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Curve {
    /// The machine.
    pub machine: Shown,
    /// The moment of the first value.
    pub from: Micros,
    /// The end of the last one, which can be shorter than the others.
    pub to: Micros,
    /// How much time one value stands for.
    pub every: Micros,
    /// The values, each an average; `None` where nobody looked.
    pub busy: Vec<Option<u64>>,
    /// The most that one reading said.
    pub most: u64,
    /// How many the machine has, times 100.
    pub all: Known<u64>,
}

/// What the programs of a job did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JobLoad {
    /// The job.
    pub job: JobAt,
    /// What they did, or why its record says nothing.
    pub did: Known<Used>,
}

/// What the programs of a job did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Used {
    /// The processors that they had busy, in hundredths of one, on average over the time of its steps; `None` when these took no time.
    pub own: Known<Option<u64>>,
    /// Those that everything on the machine had busy; `None` when no step took long enough to look.
    pub busy: Known<Option<BusyShare>>,
    /// The least memory that was free, in bytes; `None` as above.
    pub least_free: Known<Option<u64>>,
    /// The longest time in which nothing moved; `None` when no program ran.
    pub quiet: Known<Option<Quiet>>,
    /// Those with the most processor time, then those of which it is not known.
    pub programs: Known<Vec<Program>>,
    /// What was asked of the compile cache; `None` when the job did not use it.
    pub cache: Known<Option<CacheUse>>,
    /// That the system ended some of them because its memory was full.
    pub killed: Option<Shown>,
}

/// How many processors of a machine were busy, with whatever ran there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BusyShare {
    /// On average, in hundredths of one.
    pub all: u64,
    /// How much time was looked at.
    pub seen: Micros,
}

/// A time in which nothing moved: no output, no processor time, nothing read or written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Quiet {
    /// How long.
    pub long: Micros,
    /// In which step.
    pub step: Shown,
}

/// The programs of one name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Program {
    /// The name.
    pub name: Shown,
    /// How many ran.
    pub count: u64,
    /// Their processor time, with that of everything they started.
    pub took: Known<Micros>,
}

/// What a job asked its compile cache for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheUse {
    /// So many results came from it.
    pub hits: u64,
    /// So many it did not have.
    pub misses: u64,
    /// How often it was asked for something that can't be cached; `None` when nobody counted.
    pub refused: Option<u64>,
}

/// A warning.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Warned {
    /// Its text.
    pub text: Shown,
    /// How often it was said.
    pub times: usize,
    /// Not every time with the numbers in `text`.
    pub differs: bool,
    /// By which jobs.
    pub jobs: Vec<JobAt>,
    /// It says that a helper which makes the run fast did not work.
    pub helper: bool,
}

/// Why a job is red on the server. Its [`Outcome`] says whether it failed, could not look, or ended nobody knows how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// The job.
    pub job: JobAt,
    /// The step that ended it.
    pub step: Known<Shown>,
    /// Its first error.
    pub error: Known<Error>,
    /// Its tests; an error when its log could not be read.
    pub tests: Known<Tests>,
    /// Which round it failed in; `None` when its tests ran once.
    pub round: Known<Option<Round>>,
    /// Whether an earlier run failed the same way, in the sentence of the reader.
    pub seen_before: Known<Shown>,
    /// Its programs that did not end well, in lines.
    pub programs: Known<Vec<Shown>>,
    /// How the machines of the run were while its tests failed, moment by moment.
    pub machines: Known<Vec<Moment>>,
    /// The fault of the machines that its log shows; `None` when it was read and shows none, which does not say what the cause is.
    pub machine_fault: Known<Option<MachineFault>>,
    /// What else the run sent, by name, when the log of this job is cut or missing; empty when the log has all of it, or the run sent nothing.
    pub kept: Known<Vec<Shown>>,
    /// What to do about it.
    pub todo: ToDo,
}

/// A fault of the machines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MachineFault {
    /// What was seen.
    pub what: Shown,
    /// What to do about it.
    pub next: Shown,
}

/// The tests of a red job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tests {
    /// The failed ones, in the order of the log.
    pub failed: Vec<FailedTest>,
    /// The flaky ones, with what they said at the first try: a second one passed, and the job is red all the same.
    pub flaky: Vec<FailedTest>,
    /// Why more may have failed.
    pub more: Option<Shown>,
}

/// A round of tests that run several times.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Round {
    /// The number of this one, from 1.
    pub nth: u32,
    /// How many there are.
    pub of: u32,
}

/// How the machines were while tests failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moment {
    /// When it began.
    pub from: Micros,
    /// When it was over.
    pub to: Micros,
    /// The tests that ran then and failed.
    pub tests: Vec<Shown>,
    /// Each machine in one line, the job's own first.
    pub machines: Vec<Shown>,
    /// The jobs that ran then and of which nobody knows how their machine was, and why.
    pub not_known: Vec<Shown>,
    /// What the numbers say, when they say it.
    pub sentence: Option<Shown>,
}

/// The first error of a failed step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The line that says why.
    Why(Shown),
    /// A line that says only that something failed.
    Only(Shown),
}

/// A test that failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedTest {
    /// Its name.
    pub name: Shown,
    /// What it said as it panicked, by line; empty when its log has nothing.
    pub said: Vec<Shown>,
}

/// What kind of failure it is: each has one next step, in a fixed text. What went wrong only a person or an agent can say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToDo {
    /// A test failed.
    Test,
    /// It did not compile.
    Build,
    /// A check of the code found something.
    Lint,
    /// Nothing moved any more, or a limit was reached.
    Hung,
    /// Another server did not answer.
    Network,
    /// The machine was lost or full.
    Machine,
    /// None of these could be told.
    NotKnown,
}

/// What nobody looked at, and what could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotMeasured {
    /// The tests that could not look, by job. They count as passed in the job's own sum.
    pub blind: Vec<Blind>,
    /// The tests that a job left out, by job.
    pub left_out: Vec<LeftOut>,
    /// Everything else that is missing on the page.
    pub gaps: Vec<Gap>,
    /// How many of the jobs that ran have a log that was read.
    pub logs: Share,
    /// How many of the jobs that keep a record have one that was read.
    pub records: Share,
    /// The jobs that ran and keep none.
    pub unrecorded: Vec<JobAt>,
}

impl NotMeasured {
    /// The tests that could not look and are not known to have been so before.
    pub fn news(&self) -> impl Iterator<Item = &BlindTest> {
        let all = self.blind.iter().flat_map(|b| &b.tests);
        all.filter(|t| match t.before {
            Ok(Before::Also(_)) => false,
            // conformance: dropped-error — the head and "Not measured" show the reason
            Ok(Before::NotNamed(_) | Before::Better(_) | Before::OtherReason(_)) | Err(_) => true,
        })
    }

    /// How many tests could not look and are not known to have been so before, and why there may be more.
    pub fn could_not_look(&self) -> (usize, Option<Shown>) {
        let known = self.news().count();
        let cut = self.blind.iter().find_map(|b| b.maybe_more.first().cloned());
        let unread = || (self.logs.read < self.logs.of).then(|| "not every log could be read".into());
        (known, cut.or_else(unread))
    }
}

/// A job with tests that could not look.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blind {
    /// The job.
    pub job: JobAt,
    /// The tests.
    pub tests: Vec<BlindTest>,
    /// Why there may be more.
    pub maybe_more: Vec<Shown>,
}

/// A test that could not look.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlindTest {
    /// Its package and name.
    pub what: Shown,
    /// Why it could not.
    pub why: Shown,
    /// Where the run did it on this system, this place among them.
    pub places: Places,
    /// Whether it could in an earlier run.
    pub before: Known<Before>,
}

/// In how many places of one system a run did a test: a step of a job is a place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Places {
    /// There it could look.
    pub looked: usize,
    /// There it could not.
    pub blind: usize,
}

/// What the page of an earlier run says of a test that could not look.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Before {
    /// It could not look in this run either, for the same reason and in no fewer places.
    Also(u64),
    /// In this run it looked in more places of the system, or could not in fewer.
    Better((u64, Places)),
    /// In this run it could not look either, for this other reason.
    OtherReason((u64, Shown)),
    /// This run does not name it: it could look there, or it did not run there.
    NotNamed(u64),
}

/// How many tests a job ran and left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    /// The job.
    pub job: JobAt,
    /// How many.
    pub tests: Known<Counted>,
}

/// How many tests a job ran and left out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counted {
    /// It ran these.
    pub ran: u64,
    /// It has these too and did not run them.
    pub left_out: u64,
}

/// Something that is not known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gap {
    /// What.
    pub what: Shown,
    /// Why.
    pub why: Shown,
}

/// How many of the things that were to be read were read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Share {
    /// The read ones.
    pub read: usize,
    /// All of them.
    pub of: usize,
}

/// What this machine did for the run: checks before it, and putting it on main after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Here {
    /// The page was made by the run itself, which cannot see it.
    NotAsked,
    /// No landing on this machine waited for the run.
    NoLanding,
    /// One did.
    Landing {
        /// What became of it.
        end: LandingEnd,
        /// Its steps, by their start.
        steps: Vec<Step>,
        /// What of them could not be read.
        gaps: Vec<Gap>,
    },
    /// Whether one did is not known, and why.
    NotKnown(Shown),
}

/// What became of a landing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LandingEnd {
    /// Main moved then.
    Landed(Micros),
    /// It ended without it, and how.
    DidNotLand(Shown),
    /// It went on with this other run, which decided about it.
    WentOn(u64),
    /// It still works on it.
    Goes,
    /// That is not known, and why.
    NotKnown(Shown),
}

/// What it takes to do the run again, beside its commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repeat {
    /// The command.
    pub command: Known<Shown>,
    /// The programs that each machine worked with.
    pub tools: Known<Vec<Tools>>,
}

/// The programs of a machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tools {
    /// The machine.
    pub machine: Shown,
    /// Each program, and what it says of its version.
    pub versions: Vec<(Shown, Known<Shown>)>,
}

/// The names of the page's look (`page.css`). A block of the page takes them from here.
pub mod look {
    /// Good.
    pub const PASSED: &str = "c-passed";
    /// Failed.
    pub const FAILED: &str = "c-failed";
    /// It could not look.
    pub const NOT_MEASURED: &str = "c-notmeasured";
    /// How it ended is not known.
    pub const NOT_KNOWN: &str = "c-unknown";
    /// It was left out.
    pub const SKIPPED: &str = "c-skipped";
    /// Ended early.
    pub const CANCELLED: &str = "c-cancelled";
    /// Not over yet.
    pub const OPEN: &str = "c-running";

    /// A frame around something that stands apart.
    pub const BOX: &str = "box";
    /// The frame of a failure.
    pub const BOX_FAILED: &str = "box fail";
    /// The frame of what nobody knows.
    pub const BOX_NOT_KNOWN: &str = "box fail gaps";
    /// The frame of a list, each entry with its mark.
    pub const BOX_LIST: &str = "box list";
    /// The head line of a frame: the mark and the heading.
    pub const BOX_HEAD: &str = "hd";
    /// The head line of a section: the heading and a quiet word.
    pub const SECTION_HEAD: &str = "sh";
    /// The next step.
    pub const TO_DO: &str = "do";
    /// The line of links and buttons at the end of a frame.
    pub const ACTIONS: &str = "go";
    /// A link or a button that looks like one.
    pub const BUTTON: &str = "btn";
    /// Quiet text.
    pub const QUIET: &str = "mut";
    /// Text only for a reader of the screen.
    pub const FOR_READER: &str = "sr";
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two endings that look or read the same would hide one of them.
    #[test]
    fn every_ending_has_a_word_and_a_look_of_its_own() {
        let all = [
            Outcome::Passed,
            Outcome::Failed,
            Outcome::NotMeasured,
            Outcome::NotKnown(Shown::default()),
            Outcome::DidNotRun(Ok("left out".into())),
            Outcome::Cancelled,
            Outcome::Open,
        ];
        for of in [Outcome::word, Outcome::look] {
            let said: std::collections::BTreeSet<&str> = all.iter().map(of).collect();
            assert_eq!(said.len(), all.len(), "{said:?}");
        }
    }

    fn job(outcome: Outcome, optional: Known<bool>) -> Job {
        Job {
            id: 1,
            name: "a job".into(),
            url: Shown::default(),
            outcome,
            optional,
            calls: false,
            machine: Ok(None),
            created: Ok(1),
            started: Ok(Some(2)),
            ended: Ok(Some(9)),
            needs: Ok(Vec::new()),
            steps: Vec::new(),
            waits: Ok(Vec::new()),
            last_line: Ok(None),
            tests: Ok(None),
        }
    }

    fn report(jobs: Vec<Job>, blind: Vec<Blind>, logs: Share) -> Report {
        let no = || Shown::from("not asked for");
        Report {
            run: Run {
                id: 7,
                attempt: 1,
                url: Shown::default(),
                workflow: "w.yml".into(),
                role: Role::Other,
                title: Err(no()),
                commit: Shown::default(),
                git_ref: Err(no()),
                asked: Asked::Whole,
                compared_with: Err(no()),
                created: Ok(1),
                as_of: 10,
            },
            jobs,
            chain: Err(no()),
            time: Err(no()),
            failures: Err(no()),
            load: Err(no()),
            not_measured: Ok(NotMeasured {
                blind,
                left_out: Vec::new(),
                gaps: Vec::new(),
                logs,
                records: logs,
                unrecorded: Vec::new(),
            }),
            here: Here::NotAsked,
            repeat: Err(no()),
            beside: Err("not asked for".into()),
            advice: Err("not asked for".into()),
        }
    }

    const ALL: Share = Share { read: 1, of: 1 };

    /// A run that passed beside a job that did something else. Nothing but a known good end of all of it may read as a pass.
    #[test]
    fn a_run_has_passed_only_when_every_job_is_known_to_be_good() {
        use Outcome::{Cancelled, DidNotRun, Failed, NotKnown, NotMeasured, Open, Passed};
        let why = || Shown::from("no reason");
        let ends = |with: Vec<Job>| report(with, Vec::new(), ALL).outcome();
        for (outcome, must, may, unknown) in [
            (Passed, "Passed", "Passed", "Passed"),
            (Failed, "Failed", "Passed", "Not known"),
            (NotMeasured, "Not measured", "Passed", "Not measured"),
            (NotKnown(why()), "Not known", "Passed", "Not known"),
            (Cancelled, "Cancelled", "Passed", "Cancelled"),
            // It may still do anything, and the run is not over before it.
            (Open, "Not over yet", "Not over yet", "Not over yet"),
            (DidNotRun(Ok(why())), "Passed", "Passed", "Passed"),
            (
                DidNotRun(Err(why())),
                "Passed, why 1 job did not run is not known",
                "Passed",
                "Passed, why 1 job did not run is not known",
            ),
        ] {
            for (optional, expected) in [(Ok(false), must), (Ok(true), may), (Err(why()), unknown)] {
                let said = ends(vec![job(Passed, Ok(false)), job(outcome.clone(), optional.clone())]);
                assert_eq!(said.words(), expected, "{outcome:?}, optional {optional:?}");
                assert_eq!(said.look() == look::PASSED, expected == "Passed", "{outcome:?}");
            }
        }
        assert_eq!(ends(Vec::new()).words(), "Not known");
        assert_eq!(ends(vec![job(DidNotRun(Ok(why())), Ok(false))]).words(), "Did not run");
        // A job that called others passed, and all that it called was left out.
        let caller = Job {
            calls: true,
            ..job(Passed, Ok(false))
        };
        assert_eq!(ends(vec![caller, job(DidNotRun(Ok(why())), Ok(false))]).words(), "Did not run");
        // One failure decides it, whatever else is open or not known.
        let all = [Open, NotKnown(why()), Cancelled, Failed].map(|o| job(o, Ok(false)));
        assert_eq!(ends(all.into()).words(), "Failed");
    }

    #[test]
    fn tests_that_could_not_look_stand_beside_the_pass() {
        let gap = || BlindTest {
            what: "a test".into(),
            why: "no display".into(),
            places: Places { looked: 0, blind: 1 },
            before: Ok(Before::NotNamed(6)),
        };
        let blind = |n: usize, more: &[&'static str]| Blind {
            job: JobAt(0),
            tests: (0..n).map(|_| gap()).collect(),
            maybe_more: more.iter().map(|m| Shown::from(*m)).collect(),
        };
        const NOBODY_KNOWS: &str = "Passed, whether every test could check what it is for is not known";
        let one_lost = Share { read: 16, of: 17 };
        for (of, logs, words) in [
            (vec![], ALL, "Passed"),
            (vec![blind(17, &[])], ALL, "Passed, 17 tests could not check what they are for"),
            (
                vec![blind(1, &[]), blind(0, &[])],
                ALL,
                "Passed, 1 test could not check what it is for",
            ),
            (
                vec![blind(2, &[]), blind(1, &["cut"])],
                ALL,
                "Passed, at least 3 tests could not check what they are for",
            ),
            (vec![blind(0, &["cut"])], ALL, NOBODY_KNOWS),
            (vec![], one_lost, NOBODY_KNOWS),
            (
                vec![blind(2, &[])],
                one_lost,
                "Passed, at least 2 tests could not check what they are for",
            ),
        ] {
            let said = report(vec![job(Outcome::Passed, Ok(false))], of, logs).outcome();
            assert_eq!(said.words(), words);
            assert_eq!(said.look() == look::PASSED, words == "Passed", "{words}");
        }
        // What never could is no news, and one that is news stands alone.
        let with = |all: &[Known<Before>]| {
            let mut of = blind(all.len(), &[]);
            for (test, before) in of.tests.iter_mut().zip(all) {
                test.before = before.clone();
            }
            report(vec![job(Outcome::Passed, Ok(false))], vec![of], ALL).outcome()
        };
        let usual = || Ok(Before::Also(6));
        assert_eq!(with(&[usual(), usual(), usual()]), RunOutcome::Passed);
        let more = Places { looked: 1, blind: 1 };
        for news in [
            Ok(Before::NotNamed(6)),
            Ok(Before::Better((6, more))),
            Ok(Before::OtherReason((6, "no display".into()))),
            Err("no earlier run has a page yet".into()),
        ] {
            let ended = with(&[usual(), news, usual()]);
            assert_eq!(ended.words(), "Passed, 1 test could not check what it is for");
            assert_eq!(ended.look(), look::NOT_MEASURED);
        }
        // Nobody looked for such tests at all.
        let mut nobody = report(vec![job(Outcome::Passed, Ok(false))], Vec::new(), ALL);
        nobody.not_measured = Err("not read".into());
        assert_eq!(nobody.outcome().words(), NOBODY_KNOWS);
        nobody.jobs.push(job(Outcome::DidNotRun(Err("no reason".into())), Ok(false)));
        let both = nobody.outcome();
        assert_eq!(both.words(), format!("{NOBODY_KNOWS}, why 1 job did not run is not known"));
        assert_eq!(both.look(), look::NOT_MEASURED);
        let red = report(vec![job(Outcome::Failed, Ok(false))], vec![blind(3, &[])], ALL).outcome();
        assert_eq!(red, RunOutcome::Other(Outcome::Failed));
    }

    /// Run 12891: a round of the failed jobs, with 5 of 14 jobs.
    #[test]
    fn a_run_for_a_part_of_the_work_is_no_whole_pass() {
        let left_out = || job(Outcome::DidNotRun(Ok("left out".into())), Ok(false));
        let passed = || job(Outcome::Passed, Ok(false));
        let ended = |asked, jobs| {
            let mut r = report(jobs, Vec::new(), ALL);
            r.run.asked = asked;
            let ended = r.outcome();
            (ended.words(), ended.look() == look::PASSED)
        };
        for (asked, words, green) in [
            (Asked::Whole, "Passed", true),
            (Asked::FailedOf(6), "2 jobs passed, 1 was left out", false),
            (Asked::Part, "2 jobs passed, 1 was left out", false),
        ] {
            assert_eq!(
                ended(asked, vec![passed(), passed(), left_out()]),
                (words.into(), green),
                "{asked:?}"
            );
        }
        assert_eq!(ended(Asked::Part, vec![passed()]), ("Passed".into(), true), "it left nothing out");
    }

    #[test]
    fn a_run_has_ended_when_every_end_is_known() {
        let at = |ended: Known<Option<Micros>>, outcome| Job {
            ended,
            ..job(outcome, Ok(true))
        };
        let ended = |jobs| report(jobs, Vec::new(), ALL).ended().map_err(|why| why.to_string());
        let good = |t| at(Ok(Some(t)), Outcome::Passed);
        let skipped = || at(Ok(None), Outcome::DidNotRun(Ok("left out".into())));
        assert_eq!(ended(vec![good(5), good(8), skipped()]), Ok(8));
        assert_eq!(
            ended(vec![good(5), at(Ok(None), Outcome::Open)]),
            Err("a job is not over yet".into())
        );
        assert_eq!(
            ended(vec![good(5), at(Err("no time".into()), Outcome::Passed)]),
            Err("a job: no time".into())
        );
        assert_eq!(ended(vec![skipped()]), Err("none of its jobs ran".into()));
        assert_eq!(ended(Vec::new()), Err("none of its jobs ran".into()));
    }

    #[test]
    fn a_job_that_did_not_run_looks_unknown_when_nobody_knows_why() {
        assert_eq!(Outcome::DidNotRun(Ok("left out".into())).look(), look::SKIPPED);
        assert_eq!(Outcome::DidNotRun(Err("no reason".into())).look(), look::NOT_KNOWN);
    }

    #[test]
    fn time_that_no_part_explains_is_said() {
        let part = |took| TimePart {
            kind: Kind::Other,
            took,
            longest_step: None,
            longest_took: Ok(None),
        };
        let time = |parts| Time { length: 10, parts };
        assert_eq!(time(vec![part(7), part(3)]).left_over(), 0);
        assert_eq!(time(vec![part(7)]).left_over(), 3);
        assert_eq!(time(vec![part(7), part(5)]).left_over(), -2);
    }
}
