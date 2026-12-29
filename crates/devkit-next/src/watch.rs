//! What a watcher does next. It belongs to the end of one turn, and it ends as soon as another end of a turn, a pause or the end of the session
//! makes it useless: the next normal end of a turn begins a new one.

use crate::fact::Fact;
use crate::place::{Place, Process};

const MINUTE: i64 = 60;
/// The time between two looks.
const LOOK: i64 = 5 * MINUTE;
/// When a watcher wants to be renewed. The harness ends it without a word when the time in the settings is over.
const RENEW: i64 = 23 * 60 * MINUTE;
/// How long it tries that. It counts from the first try, not from its beginning: the machine may have slept for days.
const TRIES: i64 = 30 * MINUTE;
/// The most seconds that a watcher runs while the computer is awake. The time in the settings has to be longer.
pub const WATCH_LASTS: i64 = RENEW + LOOK + TRIES;

/// A watcher and what it did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Watcher {
    /// Its own process, as it stands in the place.
    pub process: Process,
    /// When it began, in seconds since the Unix epoch.
    pub began: i64,
    /// When it looked last.
    pub looked: Option<i64>,
    /// Since when it wants to be renewed.
    pub renewing: Option<i64>,
}

/// What it sees.
#[derive(Debug, Clone)]
pub struct Around {
    /// Whether the process of the session runs.
    pub session: Fact<bool>,
    /// Whether the program runs that would tell the session.
    pub hook: Fact<bool>,
    /// Who is watched; `None` in it: nobody.
    pub place: Fact<Option<Place>>,
}

/// What a watcher does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// Nothing for a moment.
    Wait,
    /// It looks what is due.
    Look,
    /// It wakes the session, so that a new watcher begins.
    Renew,
    /// It ends.
    End(End),
}

/// Why a watcher ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    /// The session is gone.
    Session,
    /// The harness ended the program that would tell the session.
    Hook,
    /// A newer watcher, or another session, has the place.
    Replaced,
    /// The session is paused until a turn of it ends normally.
    Paused,
    /// It ran for as long as it may.
    Over,
}

impl End {
    /// In words.
    pub fn words(self) -> &'static str {
        match self {
            End::Session => "the session is gone",
            End::Hook => "the harness ended the hook, so nobody would hear it",
            End::Replaced => "a newer watcher or another session has the place",
            End::Paused => "the session is paused until its next turn ends normally",
            End::Over => {
                "it ran for a day and tried for half an hour to wake the session to be renewed"
            }
        }
    }
}

impl Watcher {
    /// The watcher at `now`, which wants to be renewed when it ran for long enough.
    #[must_use]
    pub fn at(mut self, now: i64) -> Watcher {
        if now - self.began >= RENEW {
            self.renewing.get_or_insert(now);
        }
        self
    }

    /// What it does at `now`. It goes on without what isn't known, and whoever wakes the session then asks once more.
    pub fn next(&self, around: &Around, now: i64) -> Next {
        if around.session == Fact::Is(false) {
            return Next::End(End::Session);
        }
        if around.hook == Fact::Is(false) {
            return Next::End(End::Hook);
        }
        let place = match &around.place {
            Fact::Is(Some(place)) if place.watcher == Some(self.process) => Some(place),
            Fact::Is(_) | Fact::HasNone => return Next::End(End::Replaced),
            Fact::NotKnown(_) => None,
        };
        if place.is_some_and(|p| p.paused.is_some()) {
            return Next::End(End::Paused);
        }
        if self.renewing.is_some_and(|at| now - at >= TRIES) {
            return Next::End(End::Over);
        }
        // A look in the future: the clock was set back.
        let rested = self.looked.is_none_or(|at| at > now || now - at >= LOOK);
        match rested && place.is_some() {
            true if self.renewing.is_some() => Next::Renew,
            true => Next::Look,
            false => Next::Wait,
        }
    }
}
