//! What `./dev overview` knows, between reading (`read.rs`) and showing (`page.rs`). Types only: nothing here reads, decides or writes.
//!
//! - Each source is a [`Known`]: a value, or the reason why it is not known. An empty list means "read, and there is nothing"; it never
//!   stands for a source that could not be read. What was read only in part keeps its value and names the rest in `unread`.
//! - Every text from outside is a [`Shown`]: masked, on one line, without colour codes and cut. A reason is one too, for it can quote a
//!   path or an answer of the server. A raw `String` has no place here, so an unmasked text does not compile.
//! - Every time is in microseconds since the Unix epoch, every length in microseconds.

use crate::runs::model::Micros;
use crate::shown::{Known, Shown};
use std::collections::BTreeMap;

/// Everything the page shows.
#[derive(Debug, Clone, PartialEq)]
pub struct Facts {
    /// When the page was made.
    pub now: Micros,
    /// Seconds the local time is ahead of UTC.
    pub offset: i64,
    /// Where the runs are: a run's link is made from this and its number, never from a text of the server.
    pub server: Server,
    /// When git last read the server: how old "is on main" and the branches are.
    pub fetched: Known<Micros>,
    /// Every CI run made in the days that are looked at, the newest first.
    pub runs: Known<Vec<Run>>,
    /// How long a run took from its start to its end, by its number: of the runs that are shown with a length. A run that is not in here was
    /// not asked for.
    pub lengths: BTreeMap<u64, Known<Micros>>,
    /// The CI runs that are not over.
    pub going: Known<Vec<Going>>,
    /// The commands that run on this machine now.
    pub commands: Known<Commands>,
    /// The landing that runs now; `None` when none does.
    pub landing: Known<Option<LandingNow>>,
    /// The landings that ended.
    pub landings: Known<Landings>,
    /// The newest nightly that measured something; `None` when none was found, which is not "green".
    pub nightly: Known<Option<Night>>,
    /// The commands of this machine since midnight.
    pub today: Known<Today>,
    /// Why a red run is red, by its number: of the open ones that were read. An open one that is not in here was over the limit.
    pub errors: BTreeMap<u64, Known<Errors>>,
    /// Where an open red run is mentioned, by its number.
    pub mentions: BTreeMap<u64, Mentions>,
    /// The flaky tests that landings noted; `None` when there is no note.
    pub flaky: Known<Option<Flaky>>,
    /// What waits.
    pub roadmap: Known<Waiting>,
}

/// The CI server and the repository on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Server {
    /// Its address, `https://...`.
    pub address: Shown,
    /// The repository, `owner/name`.
    pub repo: Shown,
}

/// A CI run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// Its number.
    pub id: u64,
    /// Its workflow file (`ci.yml`).
    pub workflow: Shown,
    /// Where it was made.
    pub place: Place,
    /// When it was made; the server's list has no other time of it.
    pub made: Micros,
    /// How it stands.
    pub state: RunState,
    /// How much it was asked to run.
    pub part: Part,
    /// What it was for.
    pub role: crate::ci_runs::role::Role,
    /// Whether the schedule started it.
    pub scheduled: bool,
    /// Whether its branch is only for a measurement and never lands.
    pub measurement: bool,
    /// `Ok` when nobody started it with an input that changes what a job does, beyond [`Run::part`]. Otherwise why that is not so or not
    /// known: the server keeps no inputs. Two runs are for the same thing only when both are `Ok`.
    pub plain: Known<()>,
    /// Its jobs that ended green or red, each name once. A job that is not in here was left out, cancelled or never started, or is not
    /// over. `Err` when they could not be read.
    pub jobs: Known<Vec<Job>>,
    /// Whether it ran everything that its plan asked for. Read only for the runs that `open.rs` asks it of.
    pub complete: Known<bool>,
}

/// Where a run was made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// On this branch.
    Branch(Shown),
    /// On the trial of this branch: `trial/feat/x` is the trial of `feat/x`.
    Trial(Shown),
    /// On this tag.
    Tag(Shown),
    /// Why it is not known.
    NotKnown(Shown),
}

/// The jobs of one name in a run's newest attempt. Several can have one name: each part of a workflow that calls another names its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    /// The name.
    pub name: Shown,
    /// How many ended green.
    pub green: usize,
    /// How many ended red.
    pub red: usize,
}

/// How a run stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunState {
    /// It is not over.
    Going,
    /// It is green.
    Green,
    /// It is red.
    Red,
    /// It was cancelled.
    Cancelled,
    /// Everything in it was left out.
    Skipped,
    /// It is over, with a word of the server that nobody here knows. It counts as red.
    Unknown(Shown),
}

/// How much a run was asked to run, as its title says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// All that its change needs; a run whose title says nothing (a push, a schedule) as well.
    Full,
    /// Only the jobs that failed in this earlier run.
    Since(u64),
    /// Only what changed since a commit that somebody named (`base`).
    Narrowed,
    /// Some tests or jobs that somebody named.
    Some,
}

/// A CI run that is not over.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Going {
    /// Its number.
    pub id: u64,
    /// Its workflow file.
    pub workflow: Shown,
    /// Where it was made.
    pub place: Place,
    /// Its jobs.
    pub jobs: Known<JobsNow>,
}

/// The jobs of a run that is not over.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct JobsNow {
    /// How many there are.
    pub all: usize,
    /// How many are over.
    pub over: usize,
    /// Those that are over and failed.
    pub red: Vec<Shown>,
    /// Those that a machine works on: name and start.
    pub running: Vec<(Shown, Known<Micros>)>,
    /// Those that no machine has taken yet.
    pub waiting: Vec<Shown>,
}

/// The commands that run on this machine.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Commands {
    /// Each one: who started it, what it is (when that is recorded) and its start.
    pub running: Vec<(Shown, Known<Shown>, Micros)>,
    /// The folders and logs that could not be read: a running command may be among them.
    pub unread: Vec<Shown>,
}

/// The landing that runs now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandingNow {
    /// Its id.
    pub id: Shown,
    /// The steps it is in: name, branch and start. Empty between two steps.
    pub steps: Vec<(Shown, Shown, Micros)>,
}

/// The landings that ended.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Landings {
    /// The newest first.
    pub ended: Vec<Landing>,
    /// The lines of the record and the event files that could not be read: a landing may be missing with them.
    pub unread: Vec<Shown>,
}

/// A landing that ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Landing {
    /// The branch.
    pub branch: Shown,
    /// When it ended.
    pub at: Micros,
    /// How.
    pub end: LandingEnd,
    /// From its first step to its last.
    pub whole: Known<Micros>,
    /// The CI run that counted for it; `None` when it came to none.
    pub ci: Known<Option<LandingCi>>,
}

/// How a landing ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LandingEnd {
    /// The branch is on main.
    Landed,
    /// It stopped, or the branch was left out.
    NotLanded {
        /// `stopped` or `skipped`, or a word of the record that nobody here knows.
        word: Shown,
        /// The step it ended in, and what that step said.
        why: Known<(Shown, Shown)>,
    },
}

/// The CI run of a landing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LandingCi {
    /// Its number.
    pub run: u64,
    /// From its start to its end. Asked only for the landings that are shown with a bar: the reason says so for the others.
    pub length: Known<Micros>,
    /// How many of its jobs ran, without those that were left out.
    pub jobs: Known<usize>,
}

/// The newest nightly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Night {
    /// Its run.
    pub run: u64,
    /// When it was made.
    pub made: Known<Micros>,
    /// Its red jobs: name and first error.
    pub red: Vec<(Shown, Shown)>,
    /// What it was meant to test and did not, with the reason. With one of these it is not green.
    pub not_tested: Vec<Shown>,
}

/// The commands of this machine since midnight, by how their logs end.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Today {
    /// Logs with an end.
    pub ended: usize,
    /// Of those, the ones that did not end with 0. Not a count of errors: tests start commands that must fail.
    pub not_zero: usize,
    /// Of those, the ones that were ended because nothing moved any more.
    pub hung: usize,
    /// Logs without an end whose command does not run any more.
    pub no_end: usize,
    /// The folders and logs that could not be read.
    pub unread: Vec<Shown>,
}

/// Why a run is red.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Errors {
    /// Its failed jobs. Empty when the server lists none, though the run is red.
    pub jobs: Vec<RedJob>,
    /// How many of its jobs were cancelled.
    pub cancelled: usize,
}

/// A failed job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedJob {
    /// Its name.
    pub name: Shown,
    /// The step that failed.
    pub step: Known<Shown>,
    /// Its first error.
    pub error: Known<Shown>,
    /// Its failed tests.
    pub failed: Vec<Shown>,
    /// Its flaky tests: a second try passed, and the job is red all the same.
    pub flaky: Vec<Shown>,
    /// Why its tests are not known as a whole: more may have failed.
    pub tests_cut: Option<Shown>,
    /// Whether an earlier run failed the same way, in the sentence of the reader, which also says when that is not known.
    pub seen_before: Known<Shown>,
    /// The cause.
    pub cause: Cause,
}

/// The cause of a failed job. 1704 adds the one that a person wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cause {
    /// A fault of the machines, not of the code, as the log shows it.
    Machine(Shown),
    /// The log was read whole and shows no fault of the machines. Nobody has said what the cause is.
    NoFaultFound,
    /// Whether it was the machines is not known, and why.
    NotKnown(Shown),
}

/// Where a run's number stands. That is all it says: not that someone works on it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Mentions {
    /// The entries of the roadmap.
    pub entries: Vec<u32>,
    /// The notes, by name.
    pub notes: Vec<Shown>,
    /// The commits: the short number and the subject.
    pub commits: Vec<(Shown, Shown)>,
    /// What could not be searched: it may be mentioned there.
    pub unread: Vec<Shown>,
}

/// The flaky tests that landings noted.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Flaky {
    /// Each test with the run it was seen in.
    pub tests: Vec<(Shown, u64)>,
    /// The lines of the note that could not be read.
    pub unread: Vec<Shown>,
}

/// What waits, from the roadmap.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Waiting {
    /// Why the files are broken; everything here is then from the last committed version.
    pub broken: Option<Shown>,
    /// What only the user can do or answer.
    pub for_you: Vec<Entry>,
    /// What is being built.
    pub building: Vec<Entry>,
    /// What is in review.
    pub review: Vec<Entry>,
    /// What is landing.
    pub landing: Vec<Entry>,
}

/// An entry of the roadmap.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// Its number.
    pub id: u32,
    /// Its title.
    pub title: Shown,
    /// The estimate in hours, when it has one.
    pub hours: Option<f64>,
    /// The next step, when one is written.
    pub note: Option<Shown>,
    /// Its branches.
    pub branches: Vec<EntryBranch>,
}

/// A branch of an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryBranch {
    /// Its name. The newest of [`Facts::runs`] with this branch is its last CI run.
    pub name: Shown,
    /// Its last commit that is not on the main branch; `None` when it has none. Of a branch of another repository it is not known.
    pub last: Known<Option<Micros>>,
    /// Whether it is a branch of another repository.
    pub elsewhere: bool,
}
