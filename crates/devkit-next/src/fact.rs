//! The facts, and the port they come through.

use crate::sign::{Run, Silence, signs};
use devkit_roadmap::{Entry, Roadmap, Settings, Stand};

/// One fact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fact<T> {
    /// It was read.
    Is(T),
    /// It could not be read. The reason is a text of our own code, so that no words of a server or a branch get to the reader this way.
    NotKnown(&'static str),
    /// The project says that it has no such thing ([`crate::Without`]). A read that failed is never this.
    HasNone,
}

impl<T> Fact<T> {
    /// The value, when it was read.
    pub fn is(&self) -> Option<&T> {
        match self {
            Fact::Is(value) => Some(value),
            Fact::NotKnown(_) | Fact::HasNone => None,
        }
    }

    /// The fact with another value.
    pub fn map<U>(self, value: impl FnOnce(T) -> U) -> Fact<U> {
        match self {
            Fact::Is(is) => Fact::Is(value(is)),
            Fact::NotKnown(why) => Fact::NotKnown(why),
            Fact::HasNone => Fact::HasNone,
        }
    }

    /// Why it could not be read.
    pub fn not_known(&self) -> Option<&'static str> {
        match self {
            Fact::NotKnown(why) => Some(why),
            Fact::Is(_) | Fact::HasNone => None,
        }
    }
}

/// Whether a landing runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Landing {
    /// None does.
    None,
    /// One does, with these branches; `None` when it doesn't say which.
    Runs(Option<Vec<String>>),
}

/// How the newest nightly stands to a landing. A red job of the whole project holds all, and one of an app only what changes that app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Nightly {
    /// It doesn't hold it.
    Clear,
    /// It is red and has jobs without a recorded fix that hold it.
    Holds {
        /// Its run.
        run: u64,
        /// How many such jobs.
        jobs: usize,
    },
}

/// What the run after a landing says, which tests on main what the landing itself left out. It holds nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AfterLanding {
    /// Nothing is red without a recorded fix.
    Clear,
    /// It is red.
    Red {
        /// The run.
        run: u64,
        /// How many of its jobs have no fix recorded.
        jobs: usize,
    },
}

/// How the CI server is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CiServer {
    /// Nothing is wrong that can be seen.
    Well,
    /// These parts of it fail, in words of our own code.
    Ill(Vec<&'static str>),
    /// These unfinished runs wait for jobs that it doesn't start.
    Forgot {
        /// Their numbers, the newest first and at least one.
        runs: Vec<u64>,
        /// Whether a later run has ended, and so the server starts waiting jobs again. `false`: that isn't known.
        works: bool,
    },
}

/// A red run on the newest commit of a branch, with no newer run of its workflow.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RedRun {
    /// Its number.
    pub run: u64,
    /// When it was made, in seconds since the Unix epoch.
    pub since: Option<i64>,
}

/// The eyes on the machine, the repository and the server.
pub trait Eyes {
    /// Whether a landing runs now.
    fn landing(&self) -> Fact<Landing>;
    /// Whether the newest nightly holds every landing.
    fn nightly(&self) -> Fact<Nightly>;
    /// Whether the newest nightly holds the landing of `commit`.
    fn night(&self, commit: &str) -> Fact<Nightly>;
    /// What the run after a landing says.
    fn after_landing(&self) -> Fact<AfterLanding>;
    /// Whether the CI server starts the jobs that wait.
    fn server(&self) -> Fact<CiServer>;
    /// Whether a review's clearance of `commit` still holds for `branch`.
    fn holds(&self, branch: &str, commit: &str) -> Fact<bool>;
    /// When the last landing of `branch` ended without landing it; `None` when none did since `since` (both in seconds).
    fn stopped(&self, branch: &str, since: i64) -> Fact<Option<i64>>;
    /// The red run on the newest commit of `branch`.
    fn red(&self, branch: &str) -> Fact<Option<RedRun>>;
    /// Whether a command runs, or waits with an end, in the checkout of `branch`.
    fn command(&self, branch: &str) -> Fact<bool>;
    /// When something changed last in the checkout of `branch`, in seconds; `None` when it is checked out nowhere.
    fn changed(&self, branch: &str) -> Fact<Option<i64>>;
    /// The newest CI runs of `branch`.
    fn runs(&self, branch: &str) -> Fact<Vec<Run>>;
    /// How many helpers work in the session that asks ([`crate::helpers`]).
    fn helpers(&self) -> Fact<usize>;
}

/// Everything that is judged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// When it was looked, in seconds since the Unix epoch.
    pub now: i64,
    /// How long an entry may show no sign of work.
    pub silence: Silence,
    /// What the roadmap says.
    pub work: Fact<Work>,
    /// Whether a landing runs.
    pub landing: Fact<Landing>,
    /// Whether the nightly holds every landing.
    pub nightly: Fact<Nightly>,
    /// What the run after a landing says.
    pub after_landing: Fact<AfterLanding>,
    /// How the CI server is.
    pub server: Fact<CiServer>,
    /// The helpers of the session that asks.
    pub helpers: Fact<usize>,
}

/// What the roadmap says of the work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Work {
    /// Whether the roadmap would let another entry begin.
    pub free: bool,
    /// How many entries could be.
    pub ready: usize,
    /// The entries that somebody has begun.
    pub active: Vec<Active>,
}

/// An entry that somebody has begun.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Active {
    /// Its number.
    pub id: u32,
    /// Its branches.
    pub branches: Vec<String>,
    /// How far it is.
    pub stage: Stage,
    /// When it got there, in seconds since the Unix epoch.
    pub since: Option<i64>,
    /// The red run on one of its branches.
    pub red: Fact<Option<RedRun>>,
    /// Every sign of work on them with its time: a command, the newest change and the newest CI run of each. `None`: there is no such sign.
    pub signs: Vec<Fact<Option<i64>>>,
}

/// How far an entry is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stage {
    /// Somebody builds it.
    Building,
    /// Somebody reviews it.
    Review,
    /// A review cleared it.
    Cleared(Clearance),
}

/// A review's clearance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clearance {
    /// The branch that is at the commit, else one that could be.
    pub branch: String,
    /// The commit.
    pub commit: String,
    /// Whether it still holds; `false`: the branch moved on.
    pub holds: Fact<bool>,
    /// When a landing ended without landing it.
    pub stopped: Fact<Option<i64>>,
    /// Whether the nightly holds this one. Asked only while the clearance holds.
    pub night: Fact<Nightly>,
}

impl Facts {
    /// Asks `eyes` about the work in `map` at `now`, in seconds. A roadmap that could not be read is a reason instead.
    pub fn read(
        map: Fact<(&Roadmap, &Settings)>,
        eyes: &dyn Eyes,
        now: i64,
        silence: Silence,
    ) -> Facts {
        Facts {
            now,
            silence,
            work: map.map(|(map, settings)| Work::read(map, settings, eyes, now)),
            landing: eyes.landing(),
            nightly: eyes.nightly(),
            after_landing: eyes.after_landing(),
            server: eyes.server(),
            helpers: eyes.helpers(),
        }
    }
}

impl Work {
    fn read(map: &Roadmap, settings: &Settings, eyes: &dyn Eyes, now: i64) -> Work {
        // per-item: a few questions for each entry that somebody has begun, a handful
        let active = map
            .open()
            .iter()
            .filter_map(|e| Active::read(map, e, eyes, now))
            .collect();
        Work {
            free: map.may_begin(&settings.limits).is_ok(),
            ready: map.ready_to_start().count(),
            active,
        }
    }
}

/// The answers for several branches as one: a "yes" of one is enough, a "no" needs each. The branch is the one that decided.
fn join<T>(
    branches: &[String],
    ask: impl Fn(&str) -> Fact<T>,
    yes: impl Fn(&T) -> bool,
) -> Option<(&String, Fact<T>)> {
    let mut answers: Vec<_> = branches.iter().map(|b| (b, ask(b))).collect();
    let decides = answers
        .iter()
        .position(|(_, a)| a.is().is_some_and(&yes))
        .or_else(|| answers.iter().position(|(_, a)| a.not_known().is_some()))
        .unwrap_or(0);
    (decides < answers.len()).then(|| answers.swap_remove(decides))
}

impl Active {
    /// `None` for an entry that nobody has begun, and for one without a branch: nothing can be seen of it.
    fn read(map: &Roadmap, e: &Entry, eyes: &dyn Eyes, now: i64) -> Option<Active> {
        let since = e.moved.as_ref().and_then(devkit_roadmap::moment);
        let (stage, since) = match map.stand(e) {
            Stand::Building => (Stage::Building, since),
            Stand::Review => (Stage::Review, since),
            Stand::Landing => {
                let cleared = e.cleared.as_ref()?;
                let commit = cleared.head.clone();
                let (branch, holds) = join(&e.branch, |b| eyes.holds(b, &commit), |holds| *holds)?;
                let at = devkit_roadmap::moment(&cleared.at);
                let stopped = match at {
                    Some(at) => eyes.stopped(branch, at),
                    None => Fact::NotKnown("the clearance has no time of day"),
                };
                let branch = branch.clone();
                let night = match holds {
                    Fact::Is(true) => eyes.night(&commit),
                    Fact::Is(false) | Fact::NotKnown(_) | Fact::HasNone => Fact::HasNone,
                };
                let clearance = Clearance {
                    branch,
                    commit,
                    holds,
                    stopped,
                    night,
                };
                (Stage::Cleared(clearance), at)
            }
            _ => return None,
        };
        let (_, red) = join(&e.branch, |b| eyes.red(b), Option::is_some)?;
        Some(Active {
            id: e.id,
            branches: e.branch.clone(),
            stage,
            since,
            red,
            signs: signs(eyes, &e.branch, now),
        })
    }
}
