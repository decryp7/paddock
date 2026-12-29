//! What a run's page and its file for programs say, as facts: one type for each section. Whoever reads the server fills them in, whoever draws
//! or writes a file only takes from here, so the two can't differ. Nothing here reads, draws or judges a commit.
//!
//! - A value that could not be read is an error with its reason ([`Known`]), never 0, none or a pass (ER-33).
//! - Every text is a [`Safe`]: anybody can open the page that lies with a run. [`crate::shown::safe`] makes them.
//! - A job is named in the other sections by its place in [`Report::jobs`]: [`JobAt`].
//! - A new section is a new field of [`Report`]; the ones that are there keep their form.
//! - [`look`] holds the names of the page's look, so that no block writes one by hand.

use super::model::Micros;
use crate::ci_runs::role::Role;
use crate::shown::Known;
use paddock_run::safe::Safe;

/// One run, whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    /// Which run it is, and how it ended.
    pub run: Run,
    /// Its jobs, by their start; those without one last. The job that makes the page is not among them.
    pub jobs: Vec<Job>,
    /// The jobs that decided when it ended.
    pub chain: Known<Chain>,
    /// What the time on the way to the end went into.
    pub time: Known<Time>,
    /// The jobs that failed. Empty is a claim: every job that ended was looked at.
    pub failures: Known<Vec<Failure>>,
    /// What nobody looked at or could read.
    pub not_measured: NotMeasured,
    /// What this machine did for the run.
    pub here: Here,
}

/// A job, by its place in [`Report::jobs`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct JobAt(pub usize);

/// How a job, a step or a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// All of it was looked at and is good.
    Passed,
    /// Something failed.
    Failed,
    /// Nothing failed, but it could not look.
    NotMeasured,
    /// How it ended is not known, and why.
    NotKnown(Safe),
    /// It was left out, and why.
    DidNotRun(Known<Safe>),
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
            Outcome::DidNotRun(_) => look::SKIPPED,
            Outcome::Cancelled => look::CANCELLED,
            Outcome::Open => look::OPEN,
        }
    }
}

/// Which run it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// Its id.
    pub id: u64,
    /// Which attempt of it this is.
    pub attempt: u64,
    /// Its page on the server.
    pub url: Safe,
    /// The file of its workflow (`ci.yml`).
    pub workflow: Safe,
    /// What it is for.
    pub role: Role,
    /// The first line of the commit.
    pub title: Known<Safe>,
    /// The commit.
    pub commit: Safe,
    /// The branch or the tag.
    pub git_ref: Safe,
    /// The commit that the plan compared it with.
    pub compared_with: Known<Safe>,
    /// How it ended: passed only when every job is known to be good.
    pub outcome: Outcome,
    /// When it was made.
    pub created: Known<Micros>,
    /// When the last of its jobs ended. While one is open it is not known.
    pub ended: Known<Micros>,
    /// When the server was asked.
    pub as_of: Micros,
}

/// One job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// Its id on the server.
    pub id: u64,
    /// Its name, as the server shows it.
    pub name: Safe,
    /// Its page on the server, where the log is.
    pub url: Safe,
    /// How it ended.
    pub outcome: Outcome,
    /// The run is not red because of it (`continue-on-error`).
    pub optional: Known<bool>,
    /// The machine that took it; `None` when none did.
    pub machine: Option<Machine>,
    /// When it was queued.
    pub created: Known<Micros>,
    /// When a machine took it; `None` when none did.
    pub started: Option<Micros>,
    /// When it ended; `None` while it is open or when it never began.
    pub ended: Option<Micros>,
    /// The jobs that had to end before it could begin.
    pub needs: Known<Vec<JobAt>>,
    /// Its steps, in order.
    pub steps: Vec<Step>,
    /// The time in which it only waited for somebody else, as far as its log says.
    pub waits: Known<Vec<Wait>>,
}

/// A machine that takes jobs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Machine {
    /// Its name on the server.
    pub name: Safe,
    /// What a job asks for to get it (`windows`).
    pub labels: Vec<Safe>,
}

/// A step of a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Step {
    /// Its name.
    pub name: Safe,
    /// How it ended.
    pub outcome: Outcome,
    /// When it began.
    pub started: Option<Micros>,
    /// When it ended.
    pub ended: Option<Micros>,
}

/// A time in which a job waited for somebody else.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wait {
    /// When it began.
    pub from: Micros,
    /// When it was over. Where the log does not say it, the wait took at least until the job's next line.
    pub to: Known<Micros>,
    /// What it waited for, in words that go on from "waited for".
    pub what: Safe,
    /// Who held it up.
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
        job: Safe,
    },
}

/// The jobs that decided when the run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chain {
    /// From the first to the one that ended last; in a failed run to the first failure.
    pub links: Vec<Link>,
    /// Why it is known only from its first link on.
    pub cut: Option<Safe>,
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
    /// The longest step in it.
    pub longest_step: Option<Safe>,
}

/// What a time went into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// Everything a job needs had ended, and no machine had taken it yet.
    WaitedForMachine,
    /// A job waited for what another one did.
    WaitedForJob,
    /// A kind of work of the settings (`docs/runs.toml`, `[phases]`), by its name there.
    Work(Safe),
    /// Work that no pattern of the settings knows.
    Other,
    /// Nobody could read what was done.
    NotKnown,
}

/// A job that failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// The job.
    pub job: JobAt,
    /// The step that failed.
    pub step: Known<Safe>,
    /// Its first error.
    pub error: Known<Error>,
    /// Its failed tests, in the order of the log.
    pub tests: Vec<FailedTest>,
    /// Its flaky tests: a second try passed, and the job is red all the same.
    pub flaky: Vec<Safe>,
    /// Why its tests are not known as a whole: more may have failed.
    pub tests_cut: Option<Safe>,
    /// Which round of how many it failed in; `None` when its tests ran once.
    pub round: Known<Option<(u32, u32)>>,
    /// Whether an earlier run failed the same way, in the sentence of the reader.
    pub seen_before: Known<Safe>,
    /// Its programs that did not end well, in lines.
    pub programs: Vec<Safe>,
    /// How each machine of the run was at that moment, in lines.
    pub machines: Known<Vec<Safe>>,
    /// The fault of the machines that its log shows; `None` when it was read and shows none, which does not say what the cause is.
    pub machine_fault: Known<Option<Safe>>,
    /// What to do about it.
    pub todo: ToDo,
}

/// The first error of a failed step.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The line that says why.
    Why(Safe),
    /// A line that says only that something failed.
    Only(Safe),
}

/// A test that failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FailedTest {
    /// Its name.
    pub name: Safe,
    /// What it said as it panicked, by line; empty when its log has nothing.
    pub said: Vec<Safe>,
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
    /// How many of them have a record that was read.
    pub records: Share,
}

/// A job with tests that could not look.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blind {
    /// The job.
    pub job: JobAt,
    /// Each test, and why.
    pub tests: Vec<Gap>,
    /// Why there may be more.
    pub maybe_more: Vec<Safe>,
}

/// How many tests a job ran and left out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LeftOut {
    /// The job.
    pub job: JobAt,
    /// It ran this many, and left this many out.
    pub ran_and_left: Known<(u64, u64)>,
}

/// Something that is not known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gap {
    /// What.
    pub what: Safe,
    /// Why.
    pub why: Safe,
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
        /// When main moved; `None` when it did not land.
        landed: Option<Micros>,
        /// Its steps, by their start.
        steps: Vec<Step>,
        /// What of them could not be read.
        gaps: Vec<Gap>,
    },
    /// Whether one did is not known, and why.
    NotKnown(Safe),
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
            Outcome::NotKnown(Safe::default()),
            Outcome::DidNotRun(Err("no reason".into())),
            Outcome::Cancelled,
            Outcome::Open,
        ];
        for of in [Outcome::word, Outcome::look] {
            let said: std::collections::BTreeSet<&str> = all.iter().map(of).collect();
            assert_eq!(said.len(), all.len(), "{said:?}");
        }
    }

    #[test]
    fn time_that_no_part_explains_is_said() {
        let part = |took| TimePart {
            kind: Kind::Other,
            took,
            longest_step: None,
        };
        let time = |parts| Time { length: 10, parts };
        assert_eq!(time(vec![part(7), part(3)]).left_over(), 0);
        assert_eq!(time(vec![part(7)]).left_over(), 3);
        assert_eq!(time(vec![part(7), part(5)]).left_over(), -2);
    }
}
