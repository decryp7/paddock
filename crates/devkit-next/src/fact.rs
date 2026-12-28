//! The facts, and the port they come through.

use devkit_roadmap::{Entry, Roadmap, Settings, Stand, State};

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

/// How the newest nightly stands to a landing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Nightly {
    /// It holds none.
    Clear,
    /// It is red and has jobs without a recorded fix, so nothing may land.
    Holds {
        /// Its run.
        run: u64,
        /// How many such jobs.
        jobs: usize,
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
    /// Whether the newest nightly holds landings.
    fn nightly(&self) -> Fact<Nightly>;
    /// Whether a review's clearance of `commit` still holds for `branch`.
    fn holds(&self, branch: &str, commit: &str) -> Fact<bool>;
    /// When the last landing of `branch` ended without landing it; `None` when none did since `since` (both in seconds).
    fn stopped(&self, branch: &str, since: i64) -> Fact<Option<i64>>;
    /// The red run on the newest commit of `branch`.
    fn red(&self, branch: &str) -> Fact<Option<RedRun>>;
    /// Whether a command runs, or waits with an end, in the checkout of `branch`.
    fn command(&self, branch: &str) -> Fact<bool>;
    /// How many helpers work in the session that asks.
    fn helpers(&self) -> Fact<usize>;
}

/// Everything that is judged.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    /// The moment, in seconds since the Unix epoch.
    pub now: i64,
    /// What the roadmap says.
    pub work: Fact<Work>,
    /// Whether a landing runs.
    pub landing: Fact<Landing>,
    /// Whether the nightly holds landings.
    pub nightly: Fact<Nightly>,
    /// The helpers of the session that asks.
    pub helpers: Fact<usize>,
}

/// What the roadmap says of the work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Work {
    /// Whether another entry may be begun.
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
    /// Its branch: the cleared one, else its first.
    pub branch: String,
    /// How far it is.
    pub stage: Stage,
    /// When it got there, in seconds since the Unix epoch.
    pub since: Option<i64>,
    /// The red run on its branch.
    pub red: Fact<Option<RedRun>>,
    /// Whether a command runs in its checkout.
    pub command: Fact<bool>,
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
    /// The commit.
    pub commit: String,
    /// Whether it still holds; `false`: the branch moved on.
    pub holds: Fact<bool>,
    /// When a landing ended without landing it.
    pub stopped: Fact<Option<i64>>,
}

impl Facts {
    /// Asks `eyes` about the work in `map`. A roadmap that could not be read is a reason instead.
    pub fn read(now: i64, map: Fact<(&Roadmap, &Settings)>, eyes: &dyn Eyes) -> Facts {
        Facts {
            now,
            work: match map {
                Fact::Is((map, settings)) => Fact::Is(Work::read(map, settings, eyes)),
                Fact::NotKnown(why) => Fact::NotKnown(why),
                Fact::HasNone => Fact::HasNone,
            },
            landing: eyes.landing(),
            nightly: eyes.nightly(),
            helpers: eyes.helpers(),
        }
    }
}

impl Work {
    fn read(map: &Roadmap, settings: &Settings, eyes: &dyn Eyes) -> Work {
        // per-item: a few questions for each entry that somebody has begun, a handful
        let active = map
            .open()
            .iter()
            .filter_map(|e| Active::read(map, e, eyes))
            .collect();
        Work {
            free: map.holding(State::Building).len() < settings.limits.building,
            ready: map.ready_to_start().count(),
            active,
        }
    }
}

impl Active {
    /// `None` for an entry that nobody has begun, and for one without a branch: nothing can be seen of it.
    fn read(map: &Roadmap, e: &Entry, eyes: &dyn Eyes) -> Option<Active> {
        let first = e.branch.first()?;
        let since = e.moved.as_ref().and_then(devkit_roadmap::moment);
        let (branch, stage, since) = match map.stand(e) {
            Stand::Building => (first, Stage::Building, since),
            Stand::Review => (first, Stage::Review, since),
            Stand::Landing => {
                let cleared = e.cleared.as_ref()?;
                let at = devkit_roadmap::moment(&cleared.at);
                let answers: Vec<_> = e
                    .branch
                    .iter()
                    .map(|b| (b, eyes.holds(b, &cleared.head)))
                    .collect();
                // One that holds is enough; "older" needs an answer for each.
                let (branch, holds) = answers
                    .iter()
                    .find(|(_, h)| *h == Fact::Is(true))
                    .or_else(|| answers.iter().find(|(_, h)| h.is().is_none()))
                    .or_else(|| answers.first())?;
                let stopped = eyes.stopped(branch, at.unwrap_or(i64::MIN));
                let stage = Stage::Cleared(Clearance {
                    commit: cleared.head.clone(),
                    holds: holds.clone(),
                    stopped,
                });
                (*branch, stage, at)
            }
            _ => return None,
        };
        Some(Active {
            id: e.id,
            branch: branch.clone(),
            stage,
            since,
            red: eyes.red(branch),
            command: eyes.command(branch),
        })
    }
}
