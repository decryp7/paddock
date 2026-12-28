//! Which session is watched. There is one place, and it belongs to a process: when that is gone, the place is free.

use crate::fact::Fact;
use crate::kept::{self, Unread};
use serde::{Deserialize, Serialize};

/// A process: its number, and when it started in microseconds since the Unix epoch, because the system gives a number out again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Process {
    /// Its number.
    pub pid: u32,
    /// When it started.
    pub started: u64,
}

/// Why nobody is woken until the next turn ends normally.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Pause {
    /// The person stopped the turn.
    Stopped,
    /// The plan's limit is used up.
    Limit,
}

/// The place of the one session that is watched.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    /// The session's number. It changes while the process stays, and a new process can go on with an old one.
    pub session: String,
    /// The process that holds the place.
    pub process: Process,
    /// Since when, in seconds since the Unix epoch.
    pub since: i64,
    /// The newest watcher. An older one ends when it sees another name here.
    pub watcher: Option<Process>,
    /// Set while nobody may be woken.
    pub paused: Option<Pause>,
    /// How many jobs the session had scheduled for itself at the end of its last turn. They may wake it too.
    pub jobs: Option<usize>,
}

impl Place {
    /// Reads what [`Place::render`] wrote.
    ///
    /// # Errors
    /// Why it can't be used.
    pub fn parse(text: &str) -> Result<Place, Unread> {
        kept::read(text)
    }

    /// The place as text.
    ///
    /// # Errors
    /// It can't become text.
    pub fn render(&self) -> Result<String, String> {
        kept::write(self)
    }
}

/// A session that says something about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asker {
    /// Its number.
    pub session: String,
    /// Its process.
    pub process: Process,
    /// Whether it may take a free place: only a session with a person before it, in the project's main checkout.
    pub may: Fact<bool>,
}

/// What it says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// A turn ended normally, with so many helpers at work, and `watcher` was started for it.
    TurnEnded {
        /// How many helpers.
        helpers: Fact<usize>,
        /// How many jobs the session has scheduled for itself; `None`: not known.
        jobs: Option<usize>,
        /// The process that watches from now on, if the session may be watched.
        watcher: Process,
    },
    /// Nobody may be woken now.
    Paused(Pause),
    /// Somebody in it asked what stands still.
    Asked,
    /// It wants the place, also when another session has it.
    Here,
}

/// What the event came to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answer {
    /// The place is this session's.
    Mine,
    /// Another session has it.
    Others,
    /// It is free, and this event doesn't take it.
    Free,
    /// This session may not have it.
    MayNot,
    /// Not known, and why. Then nothing changes.
    NotKnown(&'static str),
}

/// The place after `event` of `asker`. `runs` says whether the process that holds the place still runs.
pub fn step(
    place: Option<Place>,
    runs: Fact<bool>,
    asker: &Asker,
    event: Event,
    now: i64,
) -> (Option<Place>, Answer) {
    match place {
        Some(mut held) if held.process == asker.process => {
            held.session.clone_from(&asker.session);
            match event {
                Event::TurnEnded { watcher, jobs, .. } => {
                    held.watcher = Some(watcher);
                    held.jobs = jobs;
                    held.paused = None;
                }
                Event::Paused(why) => held.paused = Some(why),
                Event::Asked | Event::Here => {}
            }
            (Some(held), Answer::Mine)
        }
        place => match may_take(place.as_ref(), runs, asker, &event) {
            Answer::Mine => {
                let (watcher, jobs) = match event {
                    Event::TurnEnded { watcher, jobs, .. } => (Some(watcher), jobs),
                    _ => (None, None),
                };
                let mine = Place {
                    session: asker.session.clone(),
                    process: asker.process,
                    since: now,
                    watcher,
                    paused: None,
                    jobs,
                };
                (Some(mine), Answer::Mine)
            }
            other => (place, other),
        },
    }
}

/// Whether `asker` gets a place that isn't its own.
fn may_take(place: Option<&Place>, runs: Fact<bool>, asker: &Asker, event: &Event) -> Answer {
    if event != &Event::Here && place.is_some() {
        match runs {
            Fact::Is(false) => {}
            Fact::Is(true) => return Answer::Others,
            Fact::NotKnown(why) => return Answer::NotKnown(why),
            Fact::HasNone => return Answer::NotKnown("nobody says whether its process runs"),
        }
    }
    let wants = match event {
        Event::Here | Event::Asked => true,
        Event::Paused(_) => false,
        // A new process goes on with the session, or the session leads somebody. A window that works alone doesn't take the place.
        Event::TurnEnded { helpers, .. } => {
            place.is_some_and(|p| p.session == asker.session)
                || matches!(helpers, Fact::Is(n) if *n > 0)
        }
    };
    if !wants {
        return Answer::Free;
    }
    match asker.may {
        Fact::Is(true) => Answer::Mine,
        Fact::Is(false) => Answer::MayNot,
        Fact::NotKnown(why) => Answer::NotKnown(why),
        Fact::HasNone => Answer::NotKnown("nobody says what kind of session it is"),
    }
}
