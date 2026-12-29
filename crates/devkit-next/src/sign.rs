//! Signs that somebody works: on an entry, and in a session.

use crate::fact::{Eyes, Fact};
use serde::{Deserialize, Serialize};

const MINUTE: i64 = 60;
/// How old the newest sign may be, in seconds, so that somebody works on the entry now.
const SIGN: i64 = 15 * MINUTE;
/// How long what a session said about its helpers holds. After that they may have hung.
const HELPERS: i64 = 30 * MINUTE;
/// How long after it was made a CI run that hasn't ended is a sign. An older one waits for a machine that is off, or hangs.
const RUN: i64 = 6 * 60 * MINUTE;
/// How far a time may lie after now: the look itself takes a moment.
const LOOK: i64 = MINUTE;

/// How long an entry may show no sign of work before that is said, also while a helper of the session works on something. In review it is
/// twice as long: whoever reads leaves no sign, and often works in a copy of the repository.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Silence(i64);

impl Default for Silence {
    fn default() -> Silence {
        Silence(30 * MINUTE)
    }
}

impl Silence {
    /// Reads the setting: a time from 15 minutes to 12 hours, such as `45m`.
    ///
    /// # Errors
    /// What is allowed.
    pub fn parse(text: &str) -> Result<Silence, &'static str> {
        crate::due::time(text, SIGN)
            .map(Silence)
            .ok_or("it can be a time from 15m to 12h, such as 45m")
    }

    /// The time in seconds for an entry in review, or in any other state.
    pub(crate) fn of(self, review: bool) -> i64 {
        if review { 2 * self.0 } else { self.0 }
    }
}

/// A CI run. Its times are seconds since the Unix epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    /// When it was made.
    pub made: i64,
    /// When it ended; `None`: it goes on or waits for a machine.
    pub ended: Option<i64>,
}

/// Every sign of work on `branches`, each with its time; `None`: there is no such sign. What goes on now has the time `now`.
pub(crate) fn signs(eyes: &dyn Eyes, branches: &[String], now: i64) -> Vec<Fact<Option<i64>>> {
    let of = |branch: &String| {
        let command = eyes.command(branch).map(|runs| runs.then_some(now));
        let ran = eyes.runs(branch).map(|runs| {
            let of = |run: &Run| match run.ended {
                None => (now - run.made <= RUN).then_some(now),
                ended => ended,
            };
            runs.iter().filter_map(of).max()
        });
        [command, eyes.changed(branch), ran].map(|sign| not_after(sign, now))
    };
    branches.iter().flat_map(of).collect()
}

fn not_after(sign: Fact<Option<i64>>, now: i64) -> Fact<Option<i64>> {
    match sign {
        Fact::Is(Some(at)) if at > now + LOOK => {
            Fact::NotKnown("a sign of work on it has a time after now")
        }
        other => other,
    }
}

/// Who works on an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Hands {
    /// Somebody does.
    Busy,
    /// Nobody, since this last sign.
    None(Option<i64>),
    /// Not known, for every one of these reasons.
    NotKnown(Vec<&'static str>),
}

/// Judges the signs of one entry. `moved` is when the roadmap says that it got to its stage: somebody was there then.
///
/// Only the entry's own signs say that somebody works on it. A helper of the session works on something, and nobody can say on what, so it
/// keeps "nobody" uncertain until the entry has been silent for too long.
pub(crate) fn hands(
    signs: &[Fact<Option<i64>>],
    moved: Option<i64>,
    helpers: &Fact<usize>,
    now: i64,
    silence: i64,
) -> Hands {
    let moved = moved.filter(|at| *at <= now + LOOK);
    let last = signs.iter().filter_map(|s| *s.is()?).chain(moved).max();
    if last.is_some_and(|at| now - at <= SIGN) {
        return Hands::Busy;
    }
    let mut why: Vec<&'static str> = Vec::new();
    let lost = signs.iter().filter_map(|s| s.not_known());
    lost.for_each(|reason| {
        if !why.contains(&reason) {
            why.push(reason);
        }
    });
    if !why.is_empty() {
        return Hands::NotKnown(why);
    }
    match helpers {
        Fact::Is(0) | Fact::HasNone => Hands::None(last),
        _ if last.is_some_and(|at| now - at >= silence) => Hands::None(last),
        Fact::Is(_) => Hands::NotKnown(vec![
            "a helper of the session works, and nobody can say on which entry",
        ]),
        Fact::NotKnown(reason) => Hands::NotKnown(vec![reason]),
    }
}

/// What a session of agents says about itself. Each harness has an adapter of its own, outside this crate.
pub trait Session {
    /// The end of its last turn.
    fn turn_end(&self) -> Fact<TurnEnd>;
    /// Whether a turn runs now. It is asked only when the last turn ended without helpers.
    fn turn_runs(&self) -> Fact<bool>;
}

/// The end of a turn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnEnd {
    /// When, in seconds since the Unix epoch.
    pub at: i64,
    /// How many helpers worked then.
    pub helpers: Fact<usize>,
}

/// How many helpers work in `session` now, for [`crate::Eyes::helpers`].
///
/// A helper that ends begins a new turn, so the number of the last turn's end holds until then. Helpers that nobody has heard of for too
/// long are not known; they are neither at work nor gone. None at the turn's end means none only while no turn runs, because a turn can
/// begin one.
pub fn helpers(session: &dyn Session, now: i64) -> Fact<usize> {
    let end = match session.turn_end() {
        Fact::Is(end) => end,
        Fact::NotKnown(why) => return Fact::NotKnown(why),
        Fact::HasNone => return Fact::HasNone,
    };
    if end.at > now + LOOK {
        return Fact::NotKnown("the session's last turn ended after now");
    }
    match end.helpers {
        Fact::Is(0) => match session.turn_runs() {
            Fact::Is(false) => Fact::Is(0),
            Fact::Is(true) => {
                Fact::NotKnown("a turn runs in the session and may have begun a helper")
            }
            Fact::NotKnown(why) => Fact::NotKnown(why),
            Fact::HasNone => Fact::NotKnown("the session can't say whether a turn runs"),
        },
        Fact::Is(_) if now - end.at > HELPERS => {
            Fact::NotKnown("nobody has heard of the session's helpers for over 30 min")
        }
        said => said,
    }
}
