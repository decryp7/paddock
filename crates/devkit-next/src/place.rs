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
    /// When the last turn end or pause happened that the holder told, else when it took the place, in seconds since the Unix epoch.
    pub last: i64,
    /// The newest watcher. An older one ends when it sees another name here.
    pub watcher: Option<Process>,
    /// Set while nobody may be woken.
    pub paused: Option<Pause>,
    /// When a turn ended with an error or was stopped by a program, in seconds since the Unix epoch, until one ends normally. The harness begins
    /// no watcher at such an end.
    pub failed: Option<i64>,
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

/// Whether somebody watches.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Watching {
    /// The place is free, and was never held.
    Nobody,
    /// The session that was watched is gone.
    Gone,
    /// A watcher runs for it.
    Runs,
    /// The session is there, and no watcher runs.
    Idle(Idle),
    /// Why nobody knows.
    NotKnown(&'static str),
}

/// Why no watcher runs. The times are in seconds since the Unix epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Idle {
    /// Nobody may be woken since then.
    Paused(Pause, i64),
    /// A turn failed then.
    Failed(i64),
    /// The session was woken then, and no turn of it has ended since.
    Woken(i64),
    /// It ended for another reason, or none has begun yet.
    Ended,
}

/// Whether somebody watches the session that holds the place. Only the processes answer that: `holder` and `watcher` say whether they run. What
/// stands in the place is only the reason. `woken` is when the session was woken last.
pub fn watching(
    place: Option<&Place>,
    holder: Fact<bool>,
    watcher: Fact<bool>,
    woken: Option<i64>,
) -> Watching {
    let Some(place) = place else {
        return Watching::Nobody;
    };
    if holder == Fact::Is(false) {
        return Watching::Gone;
    }
    match watcher {
        Fact::Is(true) => return Watching::Runs,
        Fact::NotKnown(why) => return Watching::NotKnown(why),
        Fact::Is(false) | Fact::HasNone => {}
    }
    Watching::Idle(match (place.paused, place.failed, woken) {
        (Some(why), _, _) => Idle::Paused(why, place.last),
        (None, Some(at), _) => Idle::Failed(at),
        (None, None, Some(at)) if at >= place.last => Idle::Woken(at),
        (None, None, _) => Idle::Ended,
    })
}

/// A session that says something about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asker {
    /// Its number.
    pub session: String,
    /// Its process.
    pub process: Process,
    /// When it happened, in seconds since the Unix epoch. It is told later, and what happened after it can be told first. `None`: nobody knows,
    /// so it counts as told in time, and it makes nothing older than itself.
    pub at: Option<i64>,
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
    /// A turn of it ended with an error, or a program stopped it.
    Failed,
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
    /// Something newer was told already, so this changes nothing.
    Overtaken,
    /// Not known, and why. Then nothing changes.
    NotKnown(&'static str),
}

/// The place after `event` of `asker`. `runs` says whether the process that holds the place still runs, and `now` is in seconds since the
/// Unix epoch.
///
/// Known limit: what happens in a session that isn't watched is not kept. When the end of its first turn with a helper is told after the stop of
/// the turn behind it, the session gets the place without that pause, until its next turn ends or is stopped.
pub fn step(
    place: Option<Place>,
    runs: Fact<bool>,
    asker: &Asker,
    event: Event,
    now: i64,
) -> (Option<Place>, Answer) {
    let mine = place.as_ref().is_some_and(|p| p.process == asker.process);
    let answer = match &place {
        Some(held) if mine && overtaken(held, asker, now) => {
            // Whoever only asks hears whose it is, however late.
            return match event {
                Event::Asked | Event::Here => (place, Answer::Mine),
                // After a failed turn nobody else begins to watch.
                Event::TurnEnded { watcher, .. }
                    if held.failed.is_some() && held.paused.is_none() =>
                {
                    let watcher = Some(watcher);
                    (place.map(|p| Place { watcher, ..p }), Answer::Mine)
                }
                Event::TurnEnded { .. } | Event::Paused(_) | Event::Failed => {
                    (place, Answer::Overtaken)
                }
            };
        }
        Some(_) if mine => Answer::Mine,
        _ => may_take(place.as_ref(), runs, asker, &event, now),
    };
    if answer != Answer::Mine {
        return (place, answer);
    }
    let held = place.filter(|_| mine);
    let mut held = held.unwrap_or_else(|| Place {
        session: String::new(),
        process: asker.process,
        since: now,
        last: asker.at.unwrap_or(now),
        watcher: None,
        paused: None,
        failed: None,
        jobs: None,
    });
    held.session.clone_from(&asker.session);
    match event {
        Event::TurnEnded { watcher, jobs, .. } => {
            held.last = asker.at.unwrap_or(held.last);
            held.watcher = Some(watcher);
            held.jobs = jobs;
            held.failed = None;
            held.paused = None;
        }
        Event::Failed => {
            held.last = asker.at.unwrap_or(held.last);
            held.failed = Some(now);
        }
        Event::Paused(why) => {
            held.last = asker.at.unwrap_or(held.last);
            held.paused = Some(why);
        }
        Event::Asked | Event::Here => {}
    }
    (Some(held), Answer::Mine)
}

/// Whether the holder told something that happened later than this. In the same second the one that is told last holds. A last time after now
/// is none: the clock was wrong, and it would shut out everything until then.
fn overtaken(held: &Place, asker: &Asker, now: i64) -> bool {
    held.last <= now && asker.at.is_some_and(|at| at < held.last)
}

/// Whether `asker` gets a place that isn't its own.
fn may_take(
    place: Option<&Place>,
    runs: Fact<bool>,
    asker: &Asker,
    event: &Event,
    now: i64,
) -> Answer {
    if let Some(held) = place
        && runs != Fact::Is(false)
    {
        match (event, runs) {
            (Event::Here, _) if overtaken(held, asker, now) => return Answer::Overtaken,
            (Event::Here, _) => {}
            (_, Fact::NotKnown(why)) => return Answer::NotKnown(why),
            (_, Fact::HasNone) => {
                return Answer::NotKnown("nobody says whether its process runs");
            }
            (_, Fact::Is(_)) => return Answer::Others,
        }
    }
    let wants = match event {
        Event::Here | Event::Asked => Fact::Is(true),
        Event::Paused(_) | Event::Failed => Fact::Is(false),
        // A new process goes on with the session, or the session leads somebody. A window that works alone doesn't take the place.
        Event::TurnEnded { .. } if place.is_some_and(|p| p.session == asker.session) => {
            Fact::Is(true)
        }
        Event::TurnEnded { helpers, .. } => match helpers {
            Fact::Is(n) => Fact::Is(*n > 0),
            Fact::HasNone => Fact::Is(false),
            Fact::NotKnown(why) => Fact::NotKnown(why),
        },
    };
    match (wants, &asker.may) {
        (Fact::NotKnown(_), Fact::Is(false)) => Answer::MayNot,
        (Fact::NotKnown(why), _) => Answer::NotKnown(why),
        (Fact::Is(false) | Fact::HasNone, _) => Answer::Free,
        (_, Fact::Is(true)) => Answer::Mine,
        (_, Fact::Is(false)) => Answer::MayNot,
        (_, Fact::NotKnown(why)) => Answer::NotKnown(why),
        (_, Fact::HasNone) => Answer::NotKnown("nobody says what kind of session it is"),
    }
}
