//! A value of the agent, always together with how current it is.
//!
//! What the agent says leaves this module as an [`Answer`], which nobody can look into, or, for something that the person did, as an
//! [`Outcome`]. A page keeps an answer in a [`Live`], or has an [`Asked`](super::Asked) that asks and keeps. Both give the value only through
//! [`all`], with its state: an old one says so by itself as soon as the agent is away, another one has taken its place, or it is older than
//! it counts.

use super::{again, Asked, Question, Watched};
use crate::dto::CommandError;
use crate::link::AgentRun;
use crate::pages::trouble::trouble;
use crate::pages::words;
use dyno_core::metrics;
use gpui::number::Region;
use gpui::press::Still;
use gpui::theme::Theme;
use gpui::{
    div, px, AnyElement, App, ClickEvent, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, Subscription, Window,
};
use jiff::tz::TimeZone;
use jiff::Timestamp;
use paddock_desktop::state::{Reading, Trouble};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// A new agent begins its numbers and its lists again.
const ANOTHER: &str = "This is from before Dyno's agent was started again.";
/// Why something was not finished, when there is a connection again.
const LOST: &str = "Dyno's agent went away before this was finished. Try again.";
/// Why nothing can be done with a value that isn't there.
const NOT_YET: &str = "It is not known yet.";

/// How long an answer counts as what is so now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Counts {
    /// It is asked for again before so much time is over.
    For(Duration),
    /// Only for the moment when it was read. It is shown with its time.
    Once,
    /// Until the agent says that it changed. The page puts the change in, or asks again.
    Told,
}

impl Counts {
    /// For a question that is asked so often: until the third one had no answer.
    pub const fn each(often: Duration) -> Self {
        Counts::For(often.saturating_mul(3).saturating_add(Duration::from_secs(15)))
    }

    fn is_over(self, at: Timestamp, now: Timestamp) -> bool {
        match self {
            // A clock that was set back makes nothing newer.
            Counts::For(long) => now.duration_since(at).unsigned_abs() > long,
            Counts::Once => true,
            Counts::Told => false,
        }
    }
}

/// What the agent has of a measurement.
pub enum Taken<T> {
    /// The value.
    Is(T),
    /// The readings don't have it this time. When that goes on, the page says so.
    Missing,
    /// The agent looked, and says why there is none. That is so now, and no earlier value stands for it.
    None(String),
    /// The same for good, such as a fan that this computer doesn't have: nothing offers to try again. The page has to know that; the agent
    /// also gives a reason for what it has only not read yet.
    Never(String),
}

impl<T> From<Option<T>> for Taken<T> {
    fn from(value: Option<T>) -> Self {
        value.map_or(Taken::Missing, Taken::Is)
    }
}

impl<T> From<metrics::Reading<T>> for Taken<T> {
    fn from(value: metrics::Reading<T>) -> Self {
        match value {
            metrics::Reading::Available(value) => Taken::Is(value),
            metrics::Reading::Unavailable(why) => Taken::None(why),
        }
    }
}

/// How the agent stands now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Standing {
    /// The agent that the last connection led to.
    pub(super) agent: Option<AgentRun>,
    /// Why nobody answers now.
    pub(super) away: Option<SharedString>,
    pub(super) now: Timestamp,
}

impl Standing {
    /// Why nobody answers now, such as for a button that needs the agent. `None`: somebody does.
    pub fn away(&self) -> Option<&SharedString> {
        self.away.as_ref()
    }

    /// The time, for a sentence about now, such as "in 3 hours". It is asked for when the page is drawn: nothing else in the pages reads the
    /// clock, so no such sentence can be kept.
    pub fn time(&self) -> dyno_core::time::Timestamp {
        dyno_core::time::Timestamp(self.now.as_millisecond())
    }
}

/// What the agent said, and which agent. Only a [`Live`] can take it.
#[derive(Debug, Clone)]
#[must_use = "keep it in a Live"]
pub struct Answer<T> {
    said: Result<T, CommandError>,
    /// `None`: another agent came while it was asked, so nobody knows whose it is.
    from: Option<AgentRun>,
    at: Timestamp,
}

impl<T> Answer<T> {
    pub(super) fn new(said: Result<T, CommandError>, from: Option<AgentRun>) -> Self {
        Self {
            said,
            from,
            at: Timestamp::now(),
        }
    }

    pub(super) fn from(&self) -> Option<&AgentRun> {
        self.from.as_ref()
    }

    /// Why there is no value.
    pub fn problem(&self) -> Option<&CommandError> {
        self.said.as_ref().err()
    }

    /// The value is from an earlier time than the answer, such as a list that the agent kept.
    pub fn dated(self, at: dyno_core::time::Timestamp) -> Self {
        let at = Timestamp::from_millisecond(at.millis()).unwrap_or(self.at);
        Self { at, ..self }
    }

    pub(super) fn said(&self) -> Option<&T> {
        self.said.as_ref().ok()
    }

    /// Takes a part out of the value, or says why it has none. How current it is goes along.
    pub fn and_then<U>(self, take: impl FnOnce(T) -> Result<U, CommandError>) -> Answer<U> {
        let Self { said, from, at } = self;
        Answer {
            said: said.and_then(take),
            from,
            at,
        }
    }
}

/// What became of something that the person did: started, cancelled, opened, saved.
#[derive(Debug, Clone)]
#[must_use = "tell the person when it failed"]
pub struct Outcome<T>(pub(super) Answer<T>);

impl<T> Outcome<T> {
    /// What it brought, or why it didn't work. It belongs to the person from now on, or is used at once. To show it later as something
    /// that the agent knows, put it into a [`Live`] with [`Live::takes`].
    pub fn into_result(self) -> Result<T, CommandError> {
        self.0.said
    }

    /// Why it didn't work.
    pub fn problem(&self) -> Option<&CommandError> {
        self.0.said.as_ref().err()
    }
}

impl<T, B> Outcome<(T, B)> {
    /// What it brought, and what the asker wanted to know beside it.
    pub fn apart(self) -> (Outcome<T>, Option<B>) {
        let Answer { said, from, at } = self.0;
        let (said, beside) = match said {
            Ok((value, beside)) => (Ok(value), Some(beside)),
            Err(e) => (Err(e), None),
        };
        (Outcome(Answer { said, from, at }), beside)
    }
}

/// A number that the agent gave to something, together with that agent. The next agent gives the same number to something else.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Of<I> {
    agent: AgentRun,
    id: I,
}

impl<I> Of<I> {
    pub(super) fn new(agent: AgentRun, id: I) -> Self {
        Self { agent, id }
    }

    /// The number of a part of it.
    pub fn map<J>(&self, f: impl FnOnce(&I) -> J) -> Of<J> {
        Of::new(self.agent.clone(), f(&self.id))
    }

    /// An answer of that agent about it.
    pub(super) fn answers<T>(&self, said: Result<T, CommandError>) -> Answer<T> {
        Answer::new(said, Some(self.agent.clone()))
    }

    pub(super) fn apart(self) -> (AgentRun, I) {
        (self.agent, self.id)
    }
}

/// What is seen of a value.
#[derive(Debug, Clone, PartialEq)]
pub enum Shows<V> {
    /// Nobody has asked yet.
    Unasked,
    /// It is on its way.
    Waiting,
    /// Why it isn't known.
    Unknown(Trouble),
    /// The value, as it is now.
    Now(V),
    /// The value as it was when it was read, also while it is read again. Nobody knows of a newer one, and nothing went wrong.
    Then(V, Timestamp),
    /// The last value and from when it is, while a newer one is read.
    Renews(V, Timestamp),
    /// The last value, from when it is, and why there is no newer one.
    Old(V, Timestamp, Trouble),
    /// The answer to an earlier question than the chosen one.
    Earlier(V, Earlier),
}

/// Which question an answer belongs to that isn't the chosen one.
#[derive(Debug, Clone, PartialEq)]
pub struct Earlier {
    /// The question, in the words of [`Question::words`](super::Question::words).
    pub about: SharedString,
    /// From when the answer is.
    pub at: Timestamp,
    /// Why the chosen question has no answer. `None`: nobody has asked it, or it is on its way.
    pub why: Option<Trouble>,
}

/// The state of a value without the value, the best first.
#[derive(Debug, Clone, PartialEq)]
enum Age {
    Now,
    Then(Timestamp),
    Renews(Timestamp),
    Old(Timestamp, Trouble),
    Earlier(Earlier),
}

impl Age {
    fn of<V>(self, v: V) -> Shows<V> {
        match self {
            Age::Now => Shows::Now(v),
            Age::Then(at) => Shows::Then(v, at),
            Age::Renews(at) => Shows::Renews(v, at),
            Age::Old(at, why) => Shows::Old(v, at, why),
            Age::Earlier(earlier) => Shows::Earlier(v, earlier),
        }
    }

    fn rank(&self) -> u8 {
        match self {
            Age::Now => 0,
            Age::Then(_) => 1,
            Age::Renews(_) => 2,
            Age::Old(..) => 3,
            Age::Earlier(_) => 4,
        }
    }

    fn at(&mut self) -> Option<&mut Timestamp> {
        match self {
            Age::Now => None,
            Age::Then(at) | Age::Renews(at) | Age::Old(at, _) => Some(at),
            Age::Earlier(earlier) => Some(&mut earlier.at),
        }
    }

    /// The worse state of the two, and the older time.
    fn and(self, other: Age) -> Age {
        let (mut worse, mut better) = if other.rank() > self.rank() { (other, self) } else { (self, other) };
        let older = better.at().copied();
        if let (Some(at), Some(older)) = (worse.at(), older) {
            *at = older.min(*at);
        }
        worse
    }
}

impl<V> Shows<V> {
    /// The same with another view of the value.
    pub fn map<U>(self, f: impl FnOnce(V) -> U) -> Shows<U> {
        match self {
            Shows::Unasked => Shows::Unasked,
            Shows::Waiting => Shows::Waiting,
            Shows::Unknown(why) => Shows::Unknown(why),
            Shows::Now(v) => Shows::Now(f(v)),
            Shows::Then(v, at) => Shows::Then(f(v), at),
            Shows::Renews(v, at) => Shows::Renews(f(v), at),
            Shows::Old(v, at, why) => Shows::Old(f(v), at, why),
            Shows::Earlier(v, earlier) => Shows::Earlier(f(v), earlier),
        }
    }

    /// The value however old, and also when it answers an earlier question. Only for what decides nothing and says nothing about now, such as
    /// which row is chosen: for all else the state is what counts.
    pub fn however_old(self) -> Option<V> {
        self.apart().map(|(value, _)| value)
    }

    fn apart(self) -> Option<(V, Age)> {
        match self {
            Shows::Unasked | Shows::Waiting | Shows::Unknown(_) => None,
            Shows::Now(v) => Some((v, Age::Now)),
            Shows::Then(v, at) => Some((v, Age::Then(at))),
            Shows::Renews(v, at) => Some((v, Age::Renews(at))),
            Shows::Old(v, at, why) => Some((v, Age::Old(at, why))),
            Shows::Earlier(v, earlier) => Some((v, Age::Earlier(earlier))),
        }
    }

    /// Why there is no newest value.
    fn trouble(&self) -> Option<&Trouble> {
        match self {
            Shows::Unknown(why) | Shows::Old(_, _, why) => Some(why),
            Shows::Earlier(_, earlier) => earlier.why.as_ref(),
            Shows::Unasked | Shows::Waiting | Shows::Now(_) | Shows::Then(..) | Shows::Renews(..) => None,
        }
    }

    /// The words for the time, to stand before the value: "Now", "Last known at 09:21", "Read at 09:21", with the day when it isn't today.
    pub fn when(&self, standing: &Standing, zone: &TimeZone, region: &Region) -> String {
        let timed = |what: &str, at: &Timestamp| {
            let is_today = at.to_zoned(zone.clone()).date() == standing.now.to_zoned(zone.clone()).date();
            let at = words::moment(dyno_core::time::Timestamp(at.as_millisecond()), standing.time(), zone, region);
            format!("{what} {} {at}", if is_today { "at" } else { "on" })
        };
        match self {
            Shows::Unasked | Shows::Waiting | Shows::Unknown(_) => "Not known".into(),
            Shows::Now(_) => "Now".into(),
            Shows::Renews(_, at) | Shows::Old(_, at, _) => timed("Last known", at),
            Shows::Then(_, at) => timed("Read", at),
            Shows::Earlier(_, earlier) => timed("Read", &earlier.at),
        }
    }

    /// The value as the kit draws it, and what stands above it.
    fn reading(self, standing: &Standing, zone: &TimeZone, region: &Region) -> (Reading<V>, Option<String>) {
        let mut reading = Reading::default();
        let above = match &self {
            Shows::Then(..) => Some(format!("{}.", self.when(standing, zone, region))),
            Shows::Earlier(_, earlier) => {
                let when = self.when(standing, zone, region).replacen('R', "r", 1);
                Some(format!("This is the earlier result for {}, {when}.", earlier.about))
            }
            _ => None,
        };
        let here = |at: Timestamp| zone.to_datetime(at);
        match self {
            Shows::Unasked => {}
            Shows::Waiting => reading.asks(),
            Shows::Unknown(why) => reading.troubled(why),
            Shows::Now(v) | Shows::Then(v, _) => reading.came(v, here(standing.now)),
            Shows::Renews(v, at) => {
                reading.came(v, here(at));
                reading.asks();
            }
            Shows::Old(v, at, why) => {
                reading.came(v, here(at));
                reading.troubled(why);
            }
            Shows::Earlier(v, earlier) => {
                reading.came(v, here(earlier.at));
                if let Some(why) = earlier.why {
                    reading.troubled(why);
                }
            }
        }
        (reading, above)
    }
}

#[derive(Debug, Clone)]
struct Kept<T> {
    value: T,
    from: Option<AgentRun>,
    at: Timestamp,
}

/// Asks once more, because the person wants it.
pub(super) type Again = Rc<dyn Fn(&mut App)>;

/// A value that the agent knows, and how current it is. [`Live::new`] takes it out of the readings, an [`Asked`](super::Asked) asks for it,
/// and a model of its own puts its answers into a [`Live::counting`].
pub struct Live<T> {
    /// `None`: each change of it is told.
    counts: Counts,
    kept: Option<Kept<T>>,
    /// Why the newest try gave nothing.
    trouble: Option<Trouble>,
    /// It was asked for, and the page says that.
    asking: bool,
    /// It was asked for without a word.
    open: bool,
    /// The value answers this question, and another one is chosen now.
    pub(super) earlier: Option<SharedString>,
    pub(super) again: Option<Again>,
    /// Since when a reading is waited for while others come. `None`: the next one begins the wait.
    pub(super) since: Option<Instant>,
    pub(super) _watched: Option<Watched>,
    pub(super) _hears: Vec<Subscription>,
}

impl<T> Live<T> {
    /// Nothing is there yet. What comes counts so long as what is so now.
    pub fn counting(counts: Counts) -> Self {
        Self::made(counts)
    }

    /// Nothing is there yet. The agent tells each change of it, and the page puts that in ([`Live::changes`]).
    pub fn told() -> Self {
        Self::made(Counts::Told)
    }

    fn made(counts: Counts) -> Self {
        Self {
            counts,
            kept: None,
            trouble: None,
            asking: false,
            open: false,
            earlier: None,
            again: None,
            since: None,
            _watched: None,
            _hears: Vec::new(),
        }
    }

    /// It was asked for, and the page says that.
    pub fn asks(&mut self) {
        self.asking = true;
    }

    /// The same for a question that is asked every few seconds: only where nothing current is there the page says that it is on its way.
    pub fn asks_quietly(&mut self) {
        self.open = true;
    }

    /// Whether an answer is on its way.
    pub fn is_asking(&self) -> bool {
        self.asking || self.open
    }

    /// The answer. One without a value leaves the last value in sight, with the reason.
    pub fn came(&mut self, answer: Answer<T>) {
        match answer.said {
            Ok(value) => {
                self.kept = Some(Kept {
                    value,
                    from: answer.from,
                    at: answer.at,
                });
                self.ends(None);
            }
            Err(e) => self.troubled(trouble(&e)),
        }
    }

    /// The answer to something that can be missing on this computer. Then that is what is known, and no earlier value stays.
    pub fn came_or_not(&mut self, answer: Answer<impl Into<Taken<T>>>) {
        let mut none = None;
        let answer = answer.and_then(|taken| match taken.into() {
            Taken::Is(value) => Ok(value),
            Taken::Missing => Err(CommandError::internal("The agent's answer does not have it.")),
            Taken::None(why) => {
                none = Some(Trouble::Failed(why.clone().into()));
                Err(CommandError::internal(why))
            }
            Taken::Never(why) => {
                none = Some(Trouble::Never(why.clone().into()));
                Err(CommandError::internal(why))
            }
        });
        match none {
            Some(why) => self.is_none(why),
            None => self.came(answer),
        }
    }

    /// The agent says that there is none, and why.
    pub(super) fn is_none(&mut self, why: Trouble) {
        self.kept = None;
        self.troubled(why);
    }

    /// The person stopped the work that would have brought it.
    pub fn stopped(&mut self) {
        self.troubled(Trouble::Failed("It was stopped before it finished.".into()));
    }

    /// Somebody answers again, so "away" is no longer why there is none.
    pub(super) fn is_back(&mut self) {
        if matches!(self.trouble, Some(Trouble::Away(_))) {
            self.trouble = Some(Trouble::Failed(LOST.into()));
        }
    }

    pub(super) fn troubled(&mut self, why: Trouble) {
        self.ends(Some(why));
    }

    /// The one place where a question ends: answered, refused, stopped, or without a connection.
    fn ends(&mut self, trouble: Option<Trouble>) {
        (self.trouble, self.asking, self.open) = (trouble, false, false);
    }

    /// News, or a part more, that belongs into the value that is there. `change` puts it there, and may say what it means for the page.
    /// `None`: nothing of the same agent is there to put it into, or it is an error; then that is shown.
    /// What was read once stays as old as it was, because only a part of it is new.
    pub fn changes<U, R>(&mut self, answer: Answer<U>, change: impl FnOnce(&mut T, U) -> R) -> Option<R> {
        let new = match answer.said {
            Ok(new) => new,
            Err(e) => {
                self.troubled(trouble(&e));
                return None;
            }
        };
        let kept = self
            .kept
            .as_mut()
            .filter(|kept| answer.from.is_some() && kept.from == answer.from)?;
        if self.counts == Counts::Told {
            kept.at = answer.at;
        }
        Some(change(&mut kept.value, new))
    }

    /// The whole value, asked for, but something newer may be there already: `merge` joins the two. The first one is taken as it is.
    /// It is as new as this answer. A further page of a list is only a part: it goes through [`Self::changes`].
    pub fn merges(&mut self, answer: Answer<T>, merge: impl FnOnce(&mut T, T)) {
        let same = |kept: &Kept<T>| answer.from.is_some() && kept.from == answer.from;
        if answer.said.is_ok() && self.kept.as_ref().is_some_and(same) {
            let at = answer.at;
            self.changes(answer, merge);
            if let Some(kept) = &mut self.kept {
                kept.at = at;
            }
            self.ends(None);
        } else {
            self.came(answer);
        }
    }

    /// Something that the person did changed the value, such as a scan that they started. `None`: it didn't work (the page says why,
    /// [`Outcome::problem`]), or nothing is there to change.
    pub fn takes<U, R>(&mut self, outcome: Outcome<U>, change: impl FnOnce(&mut T, U) -> R) -> Option<R> {
        outcome.problem().is_none().then(|| self.changes(outcome.0, change)).flatten()
    }

    /// Nothing is known of it any more, such as when the page shows something else.
    pub fn forgets(&mut self) {
        (self.kept, self.earlier) = (None, None);
        self.ends(None);
    }

    fn is_of(&self, standing: &Standing) -> bool {
        self.kept
            .as_ref()
            .is_some_and(|kept| kept.from.is_some() && kept.from == standing.agent)
    }

    /// The last value, however old. Only for a model's decision, such as which row is chosen; what a person sees comes from [`all`].
    pub fn last_known(&self) -> Option<&T> {
        self.kept.as_ref().map(|kept| &kept.value)
    }

    /// What is seen of it now. A page gets it through [`all`].
    pub(super) fn shows(&self, standing: &Standing) -> Shows<&T> {
        let gone = standing.away.clone().map(Trouble::Away).or_else(|| self.trouble.clone());
        let Some(Kept { value, at, .. }) = &self.kept else {
            return match gone {
                Some(why) => Shows::Unknown(why),
                None if self.is_asking() => Shows::Waiting,
                None => Shows::Unasked,
            };
        };
        let at = *at;
        let age = match (&self.earlier, gone) {
            (Some(about), why) => Age::Earlier(Earlier {
                about: about.clone(),
                at,
                why,
            }),
            (None, Some(why)) => Age::Old(at, why),
            (None, None) => match (self.is_of(standing), self.counts.is_over(at, standing.now)) {
                // Its time stands above it anyway, and there it is said when it is read again.
                (true, true) => Age::Then(at),
                _ if self.asking => Age::Renews(at),
                // It is asked for because news may be missing, such as after the page was left.
                (true, false) if self.open && self.counts == Counts::Told => Age::Renews(at),
                (true, false) => Age::Now,
                (false, _) if self.open => Age::Renews(at),
                (false, _) => Age::Old(at, Trouble::Away(ANOTHER.into())),
            },
        };
        age.of(value)
    }

    /// Whether something can be done with it, for the button that needs it: it is of the agent that answers now. The number for that is
    /// [`Live::of`]. It is not the value itself, because that may be old.
    ///
    /// # Errors
    /// The value is of another agent or question, the newest try failed, or it is not there.
    pub fn current(&self, standing: &Standing) -> Result<(), SharedString> {
        match self.shows(standing) {
            Shows::Now(_) | Shows::Then(..) => Ok(()),
            Shows::Renews(..) if self.is_of(standing) => Ok(()),
            Shows::Renews(..) => Err(ANOTHER.into()),
            Shows::Unknown(why) | Shows::Old(_, _, why) => Err(reason(&why)),
            Shows::Earlier(_, earlier) => Err(earlier.why.as_ref().map_or(NOT_YET.into(), reason)),
            Shows::Unasked | Shows::Waiting => Err(NOT_YET.into()),
        }
    }

    /// The number of something in the value, with the agent it is from. It may be kept, and fits only that agent.
    pub fn of<I>(&self, id: impl FnOnce(&T) -> Option<I>) -> Option<Of<I>> {
        let kept = self.kept.as_ref()?;
        Some(Of::new(kept.from.clone()?, id(&kept.value)?))
    }

    /// Draws it: with its time where that isn't now, the reason where there is no newer one, and "Try again".
    pub fn draw<E: IntoElement>(&self, id: &'static str, draw: impl FnOnce(&T) -> E, cx: &App) -> AnyElement {
        all(self).draw(id, draw, cx)
    }

    /// The words for its time, to stand before the value: "Now", "Last known at 09:21", "Read at 09:21".
    pub fn when(&self, cx: &App) -> String {
        all(self).when(cx)
    }
}

/// Why, in the words that came with it.
pub fn reason(why: &Trouble) -> SharedString {
    let (Trouble::Failed(why) | Trouble::Away(why) | Trouble::Never(why)) = why;
    why.clone()
}

/// What [`all`] has to know of one value beside what is seen of it.
struct Facts {
    /// Whose the value is, when one is there.
    kept: Option<Option<AgentRun>>,
    trouble: Option<Trouble>,
    /// Asked for, and whether the page says that.
    asked: bool,
    loud: bool,
    /// See [`Joined::reads`].
    reads: bool,
    again: Option<Again>,
}

/// One value: a [`Live`] or an [`Asked`](super::Asked).
pub trait Part<'a>: sealed::Sealed<'a> {}

/// One value, or two to five.
pub trait Parts<'a>: sealed::Joins<'a> {}

mod sealed {
    use super::*;

    pub trait Sealed<'a> {
        type Kept: 'a;
        fn live(self) -> &'a Live<Self::Kept>;
    }

    pub trait Joins<'a> {
        type Value: Copy;
        fn joined(self, standing: &Standing) -> Joined<Self::Value>;
    }
}
use sealed::{Joins, Sealed};

/// What is seen of several values together.
pub struct Joined<V> {
    shows: Shows<V>,
    asks: bool,
    /// One of those with a time above is read again.
    reads: bool,
    /// Asks for each one again that needs it.
    again: Vec<Again>,
}

impl<'a, T> Sealed<'a> for &'a Live<T> {
    type Kept = T;
    fn live(self) -> &'a Live<T> {
        self
    }
}
impl<'a, T> Part<'a> for &'a Live<T> {}

impl<'a, Q: Question> Sealed<'a> for &'a Asked<Q> {
    type Kept = Q::Answer;
    fn live(self) -> &'a Live<Q::Answer> {
        Asked::live(self)
    }
}
impl<'a, Q: Question> Part<'a> for &'a Asked<Q> {}

impl<'a, P: Part<'a>> Parts<'a> for P {}
impl<'a, P: Part<'a>> Joins<'a> for P {
    type Value = &'a P::Kept;
    fn joined(self, standing: &Standing) -> Joined<Self::Value> {
        let live = self.live();
        let shows = live.shows(standing);
        Joined {
            asks: live.asking,
            reads: live.reads(&shows),
            shows,
            again: live.again.iter().cloned().collect(),
        }
    }
}

/// What a page shows that is made of these values: `all(&one)`, or `all((&a, &b))` for up to five. It is the only way to them.
pub fn all<'a, P: Parts<'a>>(parts: P) -> All<P> {
    All(parts)
}

/// See [`all`].
#[must_use]
pub struct All<P>(P);

impl<'a, P: Parts<'a>> All<P> {
    /// What is seen of them together: one that failed comes first, then that one is on its way, and only when all are there and of one agent
    /// the values, in the worst state of them.
    pub fn shows(self, standing: &Standing) -> Shows<P::Value> {
        self.0.joined(standing).shows
    }

    /// The values in the kit's own form, for a window of the kit that draws them, with their time and what went wrong.
    pub fn reading<U>(self, view: impl FnOnce(P::Value) -> U, cx: &App) -> Reading<U> {
        let standing = super::standing(cx);
        let joined = self.0.joined(&standing);
        // No line stands above it there, so the kit says that it is read again.
        let shows = match joined.shows {
            Shows::Then(value, at) if joined.reads => Shows::Renews(value, at),
            shows => shows,
        };
        shows.map(view).reading(&standing, &TimeZone::system(), Region::get(cx)).0
    }

    /// The words for the time of the oldest one, to stand before the values: "Now", "Last known at 09:21", "Read at 09:21".
    pub fn when(self, cx: &App) -> String {
        let standing = super::standing(cx);
        self.shows(&standing).when(&standing, &TimeZone::system(), Region::get(cx))
    }

    /// Draws them. "Try again" asks for exactly those that failed.
    pub fn draw<E: IntoElement>(self, id: &'static str, draw: impl FnOnce(P::Value) -> E, cx: &App) -> AnyElement {
        let joined = self.0.joined(&super::standing(cx));
        let asks = joined.again.clone();
        joined.draw(
            id,
            move |_, _, cx| {
                if asks.is_empty() || super::standing(cx).away.is_some() {
                    again(cx);
                }
                // Without a connection the question stays the person's wish, and is asked when there is one.
                asks.iter().for_each(|asks| asks(cx));
            },
            draw,
            cx,
        )
    }

    /// The same with another "Try again", for a model that asks by itself. Without a connection that makes a new one.
    pub fn draw_or<E: IntoElement>(
        self,
        id: &'static str,
        asks: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        draw: impl FnOnce(P::Value) -> E,
        cx: &App,
    ) -> AnyElement {
        let click = move |event: &ClickEvent, window: &mut Window, cx: &mut App| match super::standing(cx).away {
            Some(_) => again(cx),
            None => asks(event, window, cx),
        };
        self.0.joined(&super::standing(cx)).draw(id, click, draw, cx)
    }
}

impl<V: Copy> Joined<V> {
    fn draw<E: IntoElement>(
        self,
        id: &'static str,
        again: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        draw: impl FnOnce(V) -> E,
        cx: &App,
    ) -> AnyElement {
        let is_dated = matches!(self.shows, Shows::Then(..));
        let (mut reading, above) = self.shows.reading(&super::standing(cx), &TimeZone::system(), Region::get(cx));
        if self.asks && !is_dated {
            // Where the last try failed, its reason stays until the answer is there.
            reading.asks();
        }
        let drawn = reading.draw(id, again, None, |value| draw(*value), cx);
        let t = Theme::get(cx);
        let reads = (is_dated && self.reads).then(|| div().debug_selector(move || format!("{id}-reads")).child("Reading again..."));
        let line = above.map(|above| {
            div()
                .flex()
                .flex_wrap()
                .gap_x(t.space.s1)
                .debug_selector(move || format!("{id}-time"))
                .pb(t.space.s2)
                .text_size(t.text.label.size)
                .line_height(t.text.label.line)
                .text_color(t.colors.text_muted)
                .child(div().min_w(px(0.0)).child(SharedString::from(above)))
                .children(reads)
        });
        let whole = div()
            .size_full()
            .flex()
            .flex_col()
            .child(Still::new(format!("{id}-when"), div().flex_none().children(line)))
            .child(div().flex_1().min_h(px(0.0)).child(drawn));
        Still::new(format!("{id}-joined"), whole).into_any_element()
    }
}

/// Two of them are of different agents, or nobody knows whose one is: no picture is made of both.
fn is_split(facts: &[Facts]) -> bool {
    let mut kept = facts.iter().filter_map(|f| f.kept.as_ref());
    let first = kept.next();
    let is_one = first.is_none_or(|first| first.is_some() && kept.all(|other| other == first));
    !is_one
}

/// What is seen while no picture can be made of all of them.
fn without<V>(facts: &[Facts]) -> Shows<V> {
    let split = is_split(facts);
    let another = Trouble::Away(ANOTHER.into());
    let counts = |f: &&Facts| f.kept.is_none() || split;
    let failed = facts
        .iter()
        .filter(counts)
        .filter_map(|f| f.trouble.as_ref())
        .find(|why| **why != another);
    if let Some(why) = failed {
        return Shows::Unknown(why.clone());
    }
    if facts.iter().any(|f| f.asked) {
        return Shows::Waiting;
    }
    // The page has to ask for it; "Try again" could not.
    if facts.iter().any(|f| f.kept.is_none()) && !split {
        return Shows::Unasked;
    }
    let failed = facts.iter().find_map(|f| f.trouble.clone());
    Shows::Unknown(if split {
        another
    } else {
        failed.unwrap_or(Trouble::Failed(NOT_YET.into()))
    })
}

macro_rules! joins {
    ($($name:ident $part:ident $age:ident),+) => {
        impl<'a, $($name: Part<'a>),+> Parts<'a> for ($($name,)+) {}
        impl<'a, $($name: Part<'a>),+> Joins<'a> for ($($name,)+) {
            type Value = ($(&'a $name::Kept,)+);
            fn joined(self, standing: &Standing) -> Joined<Self::Value> {
                let ($($part,)+) = self;
                $(let $part = $part.live();)+
                $(let $age = $part.shows(standing);)+
                let facts = [$($part.facts(&$age)),+];
                let split = is_split(&facts);
                let whole = facts.iter().all(|f| f.trouble.is_none() && f.kept.is_some()) && !split;
                let again = facts.iter().filter(|f| whole || f.trouble.is_some() || f.kept.is_none());
                Joined {
                    again: again.filter_map(|f| f.again.clone()).collect(),
                    asks: facts.iter().any(|f| f.loud),
                    reads: facts.iter().any(|f| f.reads),
                    shows: match ($($age.apart(),)+) {
                        ($(Some(($part, $age)),)+) if !split => {
                            let worst = Age::Now;
                            $(let worst = worst.and($age);)+
                            worst.of(($($part,)+))
                        }
                        _ => without(&facts),
                    },
                }
            }
        }
    };
}
joins!(A a x, B b y);
joins!(A a x, B b y, C c z);
joins!(A a x, B b y, C c z, D d v);
joins!(A a x, B b y, C c z, D d v, E e w);

impl<T> Live<T> {
    fn facts(&self, shows: &Shows<&T>) -> Facts {
        Facts {
            kept: self.kept.as_ref().map(|k| k.from.clone()),
            trouble: shows.trouble().cloned(),
            asked: self.is_asking(),
            loud: self.asking,
            reads: self.reads(shows),
            again: self.again.clone(),
        }
    }

    fn reads(&self, shows: &Shows<&T>) -> bool {
        self.is_asking() && matches!(shows, Shows::Then(..))
    }
}

/// For tests of a model: answers of a first, a second agent, and how it stands with them.
#[cfg(test)]
pub(crate) mod made {
    use super::*;

    pub fn agent(n: u32) -> AgentRun {
        AgentRun::made(n)
    }

    pub fn answer<T>(n: u32, said: Result<T, CommandError>) -> Answer<T> {
        Answer::new(said, Some(agent(n)))
    }

    pub fn outcome<T>(n: u32, said: Result<T, CommandError>) -> Outcome<T> {
        Outcome(answer(n, said))
    }

    pub fn standing(n: u32) -> Standing {
        Standing {
            agent: Some(agent(n)),
            away: None,
            now: Timestamp::now(),
        }
    }

    pub fn later(n: u32, by: Duration) -> Standing {
        let mut standing = standing(n);
        standing.now = Timestamp::now().checked_add(by).unwrap();
        standing
    }

    pub fn away(n: u32, why: &'static str) -> Standing {
        Standing {
            away: Some(why.into()),
            ..standing(n)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::made::{answer, away, later, outcome, standing};
    use super::*;

    const GONE: &str = "The agent is away.";

    fn live<T>() -> Live<T> {
        Live::told()
    }

    fn old<V>(shows: &Shows<V>) -> Option<&str> {
        shows.trouble().map(|why| {
            let (Trouble::Failed(why) | Trouble::Away(why) | Trouble::Never(why)) = why;
            &**why
        })
    }

    fn word<V>(shows: &Shows<V>) -> &'static str {
        match shows {
            Shows::Unasked => "unasked",
            Shows::Waiting => "waiting",
            Shows::Unknown(_) => "unknown",
            Shows::Now(_) => "now",
            Shows::Then(..) => "then",
            Shows::Renews(..) => "renews",
            Shows::Old(..) => "old",
            Shows::Earlier(..) => "earlier",
        }
    }

    fn no<T>() -> Result<T, CommandError> {
        Err(CommandError::internal("no"))
    }

    /// Every state: which value is there, whether the newest try failed, whether it is asked for, and how the agent stands.
    #[test]
    fn a_value_never_looks_newer_than_it_is() {
        let here = standing(1);
        let gone = away(1, GONE);
        let another = standing(2);
        // value, failed, asked: with its agent there, with it away, with another one there
        let table = [
            ((false, false, false), ["unasked", "unknown", "unasked"]),
            ((false, false, true), ["waiting", "unknown", "waiting"]),
            ((false, true, false), ["unknown", "unknown", "unknown"]),
            ((false, true, true), ["unknown", "unknown", "unknown"]),
            ((true, false, false), ["now", "old", "old"]),
            ((true, false, true), ["renews", "old", "renews"]),
            ((true, true, false), ["old", "old", "old"]),
            ((true, true, true), ["old", "old", "old"]),
        ];
        for ((value, failed, asked), wants) in table {
            let mut live = live();
            if value {
                live.came(answer(1, Ok(7)));
            }
            if failed {
                live.came(answer(1, no()));
            }
            if asked {
                live.asks();
            }
            let shows = [&here, &gone, &another].map(|s| word(&live.shows(s)));
            assert_eq!(shows, wants, "value {value}, failed {failed}, asked {asked}");
            // Something can be done with it only when the agent that answers now said it, also while a newer one is read.
            let can = [&here, &gone, &another].map(|s| live.current(s).is_ok());
            assert_eq!(
                can,
                [value && !failed, false, false],
                "value {value}, failed {failed}, asked {asked}"
            );
        }
    }

    /// A question that is asked every few seconds changes nothing in sight as long as the value counts.
    #[test]
    fn a_quiet_question_is_told_only_where_nothing_counts() {
        let mut live = Live::counting(Counts::For(Duration::from_secs(30)));
        live.asks_quietly();
        assert_eq!(word(&live.shows(&standing(1))), "waiting");
        live.came(answer(1, Ok(7)));
        live.asks_quietly();
        assert_eq!(word(&live.shows(&standing(1))), "now");
        assert_eq!(word(&live.shows(&standing(2))), "renews");
        assert_eq!(
            word(&live.shows(&later(1, Duration::from_secs(31)))),
            "then",
            "its time stands above it"
        );
        live.came(answer(1, no()));
        assert!(!live.is_asking());
        assert_eq!(word(&live.shows(&standing(1))), "old");
    }

    #[test]
    fn a_value_counts_as_now_only_for_its_time() {
        let seconds = Duration::from_secs;
        let shows = |counts, by| {
            let mut live = Live::counting(counts);
            live.came(answer(1, Ok(7)));
            word(&live.shows(&later(1, by)))
        };
        assert_eq!(shows(Counts::For(seconds(30)), seconds(0)), "now");
        assert_eq!(shows(Counts::For(seconds(30)), seconds(29)), "now");
        assert_eq!(shows(Counts::For(seconds(30)), seconds(31)), "then");
        assert_eq!(shows(Counts::Once, seconds(0)), "then");
        let mut told = Live::told();
        told.came(answer(1, Ok(7)));
        assert_eq!(word(&told.shows(&later(1, seconds(86_400)))), "now");
        assert_eq!(Counts::each(seconds(10)), Counts::For(seconds(45)));
        // The clock was set back by an hour.
        let (now, then) = (Timestamp::now(), Timestamp::now() + seconds(3600));
        assert!(Counts::For(seconds(30)).is_over(then, now));
        // What the person can do with it doesn't depend on its age, only on the agent.
        let mut live = Live::counting(Counts::Once);
        live.came(answer(1, Ok(7)));
        assert_eq!(live.current(&standing(1)), Ok(()));
        assert!(live.current(&standing(2)).is_err());
    }

    #[test]
    fn a_value_with_a_time_of_its_own_is_as_old_as_that() {
        let mut live = Live::counting(Counts::For(Duration::from_secs(30)));
        live.came(answer(1, Ok(7)).dated(dyno_core::time::Timestamp(60_000)));
        let minute = Timestamp::from_second(60).unwrap();
        assert_eq!(live.shows(&standing(1)), Shows::Then(&7, minute));
    }

    #[test]
    fn what_this_computer_does_not_have_is_known_and_leaves_no_earlier_value() {
        let mut live = live::<u8>();
        live.came_or_not(answer(1, Ok(Some(7))));
        assert_eq!(live.shows(&standing(1)), Shows::Now(&7));
        live.came_or_not(answer(1, Ok(None)));
        assert_eq!(word(&live.shows(&standing(1))), "old", "it was only missing this time");
        // The agent says that also of what it has not read yet, so the person can try again.
        live.came_or_not(answer(1, Ok(metrics::Reading::Unavailable("Not read yet".into()))));
        assert_eq!(live.shows(&standing(1)), Shows::Unknown(Trouble::Failed("Not read yet".into())));
        live.came_or_not(answer(1, Ok(Taken::Never("No fan.".into()))));
        assert_eq!(live.shows(&standing(1)), Shows::Unknown(Trouble::Never("No fan.".into())));
        let when = live.shows(&standing(1)).when(&standing(1), &TimeZone::UTC, &region());
        assert_eq!(when, "Not known", "and not the last known");
        live.came_or_not(answer(1, Ok(metrics::Reading::Available(8))));
        assert_eq!(live.shows(&standing(1)), Shows::Now(&8));
    }

    fn region() -> Region {
        Region::new("en-GB").unwrap()
    }

    #[test]
    fn the_words_for_the_time_say_whether_it_is_now_and_name_another_day() {
        let at = |text: &str| text.parse::<Timestamp>().unwrap();
        let standing = Standing {
            now: at("2027-01-02T15:00:00Z"),
            ..standing(1)
        };
        let when = |shows: Shows<()>| shows.when(&standing, &TimeZone::UTC, &region());
        let (today, before) = (at("2027-01-02T09:21:00Z"), at("2027-01-01T09:21:00Z"));
        let why = || Trouble::Failed("no".into());
        assert_eq!(when(Shows::Now(())), "Now");
        assert_eq!(when(Shows::Then((), today)), "Read at 09:21");
        assert_eq!(when(Shows::Old((), today, why())), "Last known at 09:21");
        assert_eq!(when(Shows::Renews((), today)), "Last known at 09:21");
        let old = when(Shows::Then((), before));
        assert!(
            old.starts_with("Read on ") && old.contains("2027") && old.contains("09:21"),
            "{old}"
        );
        assert_eq!(when(Shows::Unknown(why())), "Not known");
        let earlier = Earlier {
            about: "A, both kinds".into(),
            at: today,
            why: None,
        };
        let above = |shows: Shows<()>| shows.reading(&standing, &TimeZone::UTC, &region()).1;
        let said = "This is the earlier result for A, both kinds, read at 09:21.";
        assert_eq!(above(Shows::Earlier((), earlier)).as_deref(), Some(said));
        assert_eq!(above(Shows::Then((), today)).as_deref(), Some("Read at 09:21."));
        assert_eq!(above(Shows::Now(())), None);
        assert_eq!(standing.time().millis(), standing.now.as_millisecond());
    }

    #[test]
    fn the_reason_is_that_of_the_agent_first_and_then_that_of_the_answer() {
        let mut live = live();
        live.came(answer(1, Ok(7)));
        assert_eq!(old(&live.shows(&standing(2))), Some(ANOTHER));
        assert_eq!(live.current(&standing(2)), Err(ANOTHER.into()));
        live.came(answer(1, no()));
        assert_eq!(old(&live.shows(&standing(1))), Some("no"));
        assert_eq!(old(&live.shows(&away(1, GONE))), Some(GONE));
        live.came(Answer::new(Ok(8), None));
        assert_eq!(old(&live.shows(&standing(1))), Some(ANOTHER), "nobody knows whose it is");
        live.stopped();
        assert_eq!(old(&live.shows(&standing(1))), Some("It was stopped before it finished."));
        live.forgets();
        assert_eq!(live.shows(&standing(1)), Shows::Unasked);
    }

    #[test]
    fn news_goes_only_into_what_the_same_agent_said() {
        let push = |all: &mut Vec<u8>, one: u8| {
            all.push(one);
            all.len()
        };
        let mut live = live();
        assert_eq!(live.changes(answer(1, Ok(1)), push), None, "nothing is there yet");
        live.came(answer(1, Ok(vec![1])));
        assert_eq!(live.changes(answer(1, Ok(2)), push), Some(2));
        assert_eq!(live.takes(outcome(1, Ok(3)), push), Some(3));
        assert_eq!(live.changes(answer(2, Ok(4)), push), None, "another agent counts anew");
        assert_eq!(live.takes(outcome(1, no()), push), None);
        assert_eq!(
            live.shows(&standing(1)),
            Shows::Now(&vec![1, 2, 3]),
            "what the person did failed, not the list"
        );
        // An answer that was on its way when the news came is joined with it; that of another agent is taken as it is.
        live.asks();
        live.merges(answer(1, Ok(vec![9])), |old, new| old.extend(new));
        assert_eq!(live.shows(&standing(1)), Shows::Now(&vec![1, 2, 3, 9]));
        live.merges(answer(2, Ok(vec![5])), |old, new| old.extend(new));
        assert_eq!(live.shows(&standing(2)), Shows::Now(&vec![5]));
        // Somebody left the page, and nobody heard the news meanwhile.
        live.asks_quietly();
        assert_eq!(word(&live.shows(&standing(2))), "renews");
    }

    /// The person removes one entry of a list from this morning. The others are still from this morning.
    #[test]
    fn a_small_change_makes_only_what_lives_from_news_newer() {
        let morning = dyno_core::time::Timestamp(60_000);
        let at = Timestamp::from_second(60).unwrap();
        let mut live = Live::counting(Counts::Once);
        live.came(answer(1, Ok(vec![1, 2])).dated(morning));
        live.takes(outcome(1, Ok(1)), |all, gone| all.retain(|one| *one != gone));
        assert_eq!(live.shows(&standing(1)), Shows::Then(&vec![2], at));
        live.changes(answer(1, Ok(3)), Vec::push);
        assert_eq!(live.shows(&standing(1)), Shows::Then(&vec![2, 3], at));
        // The whole list, read again at noon.
        let noon = Timestamp::from_second(120).unwrap();
        live.asks();
        live.merges(answer(1, Ok(vec![4])).dated(dyno_core::time::Timestamp(120_000)), |all, new| {
            *all = new
        });
        assert_eq!(live.shows(&standing(1)), Shows::Then(&vec![4], noon));
        let mut told = Live::told();
        told.came(answer(1, Ok(vec![1])).dated(morning));
        told.changes(answer(1, Ok(2)), Vec::push);
        let Shows::Old(_, at, _) = told.shows(&away(1, GONE)) else {
            panic!("away")
        };
        assert!(at.as_second() > 60);
    }

    /// Each state on both sides: a failure comes first, "waiting" stands only where something is asked, and the worst state counts.
    #[test]
    fn two_values_make_one_picture_only_when_both_are_there_and_of_one_agent() {
        let another = &Trouble::Away(ANOTHER.into());
        type Made = fn(&mut Live<u8>);
        let states: [(&str, Made); 9] = [
            ("nothing", |_| {}),
            ("asked", |live| live.asks_quietly()),
            ("failed", |live| live.came(answer(2, no()))),
            ("now", |live| live.came(answer(2, Ok(1)))),
            ("then", |live| live.came(answer(2, Ok(1)).dated(dyno_core::time::Timestamp(0)))),
            ("kept", |live| {
                live.came(answer(2, Ok(1)));
                live.came(answer(2, no()));
            }),
            ("before", |live| live.came(answer(1, Ok(1)))),
            ("before, asked", |live| {
                live.came(answer(1, Ok(1)));
                live.asks_quietly();
            }),
            ("before, failed", |live| {
                live.came(answer(1, Ok(1)));
                live.came(answer(2, no()));
            }),
        ];
        let make = |state: Made| {
            let mut live = Live::counting(Counts::For(Duration::from_secs(60)));
            state(&mut live);
            live
        };
        // The row and the column in the order above.
        let table = [
            "unasked waiting unknown unasked unasked unasked unasked waiting unasked",
            "waiting waiting unknown waiting waiting waiting waiting waiting waiting",
            "unknown unknown unknown unknown unknown unknown unknown unknown unknown",
            "unasked waiting unknown now then old unknown waiting unknown",
            "unasked waiting unknown then then old unknown waiting unknown",
            "unasked waiting unknown old old old unknown unknown unknown",
            "unasked waiting unknown unknown unknown unknown old old old",
            "waiting waiting unknown waiting waiting unknown old renews old",
            "unasked waiting unknown unknown unknown unknown old old old",
        ];
        for ((one, a), row) in states.iter().zip(table) {
            for ((other, b), wants) in states.iter().zip(row.split(' ')) {
                let (a, b) = (make(*a), make(*b));
                let shows = all((&a, &b)).shows(&standing(2));
                assert_eq!(word(&shows), wants, "{one} and {other}");
                let failed = [one, other].iter().any(|s| s.contains("failed"));
                if failed && wants == "unknown" {
                    assert_eq!(old(&shows), Some("no"), "{one} and {other}");
                }
                if (*one, *other) == ("now", "before") {
                    assert_eq!(shows.trouble(), Some(another));
                }
            }
        }
    }

    #[test]
    fn up_to_five_values_are_as_old_as_the_oldest() {
        let mut lives = [(); 5].map(|()| live());
        for (n, live) in lives.iter_mut().enumerate() {
            live.came(answer(1, Ok(n)).dated(dyno_core::time::Timestamp(1000 * (5 - n as i64))));
            live.asks();
        }
        let [a, b, c, d, e] = &lives;
        let at = |s| Timestamp::from_second(s).unwrap();
        assert_eq!(all((a, b, c, d, e)).shows(&standing(1)), Shows::Renews((&0, &1, &2, &3, &4), at(1)));
        assert_eq!(all((a, b, c)).shows(&standing(1)), Shows::Renews((&0, &1, &2), at(3)));
        assert_eq!(all((a, b, c, d)).shows(&away(1, GONE)), {
            let gone = Trouble::Away(GONE.into());
            Shows::Old((&0, &1, &2, &3), at(2), gone)
        });
    }

    #[test]
    fn a_number_belongs_to_the_agent_that_gave_it() {
        let of = |n| {
            let mut live = live();
            live.came(answer(n, Ok(7)));
            live.of(|id| Some(*id)).unwrap()
        };
        assert_eq!(of(1), of(1));
        assert_ne!(of(1), of(2));
        assert_eq!(of(1).map(|id| (*id, 2)).apart(), (made::agent(1), (7, 2)));
        assert_eq!(live::<u8>().of(|id| Some(*id)), None);
    }
}
