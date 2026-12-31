//! A value of the agent, always together with how current it is.
//!
//! What the agent says leaves this module as an [`Answer`], which nobody can look into, or, for something that the person did, as an
//! [`Outcome`]. A page keeps an answer in a [`Live`]. That one gives the value only with its state: an old one says so by itself as soon as
//! the agent is away or another one has taken its place.

use super::{again, Watched};
use crate::dto::CommandError;
use crate::link::AgentRun;
use crate::pages::trouble::trouble;
use gpui::{AnyElement, App, ClickEvent, IntoElement, SharedString, Subscription, Window};
use jiff::tz::TimeZone;
use jiff::Timestamp;
use paddock_desktop::state::{Reading, Trouble};
use std::rc::Rc;
use std::time::Instant;

/// A new agent begins its numbers and its lists again.
const ANOTHER: &str = "This is from before Dyno's agent was started again.";
/// Why nothing can be done with a value that isn't there.
const NOT_YET: &str = "It is not known yet.";

/// How the agent stands now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Standing {
    /// The agent that the last connection led to.
    pub(super) agent: Option<AgentRun>,
    /// Why nobody answers now.
    pub(super) away: Option<SharedString>,
}

impl Standing {
    /// Why nobody answers now, such as for a button that needs the agent. `None`: somebody does.
    pub fn away(&self) -> Option<&SharedString> {
        self.away.as_ref()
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
    /// The last value and from when it is, while a newer one is read.
    Renews(V, Timestamp),
    /// The last value, from when it is, and why there is no newer one.
    Old(V, Timestamp, Trouble),
}

impl<V> Shows<V> {
    /// The same with another view of the value.
    pub fn map<U>(self, f: impl FnOnce(V) -> U) -> Shows<U> {
        match self {
            Shows::Unasked => Shows::Unasked,
            Shows::Waiting => Shows::Waiting,
            Shows::Unknown(why) => Shows::Unknown(why),
            Shows::Now(v) => Shows::Now(f(v)),
            Shows::Renews(v, at) => Shows::Renews(f(v), at),
            Shows::Old(v, at, why) => Shows::Old(f(v), at, why),
        }
    }

    /// Both together, with the worse state of the two and the older time.
    fn and<U>(self, other: Shows<U>) -> Shows<(V, U)> {
        use Shows::{Now, Old, Renews, Unasked, Unknown, Waiting};
        match (self, other) {
            (Unknown(why), _) | (_, Unknown(why)) => Unknown(why),
            (Waiting, _) | (_, Waiting) => Waiting,
            (Unasked, _) | (_, Unasked) => Unasked,
            (Old(a, at, why), Old(b, to, _) | Renews(b, to)) | (Renews(a, at), Old(b, to, why)) => Old((a, b), at.min(to), why),
            (Old(a, at, why), Now(b)) | (Now(a), Old(b, at, why)) => Old((a, b), at, why),
            (Renews(a, at), Renews(b, to)) => Renews((a, b), at.min(to)),
            (Renews(a, at), Now(b)) | (Now(a), Renews(b, at)) => Renews((a, b), at),
            (Now(a), Now(b)) => Now((a, b)),
        }
    }

    fn reading(self) -> Reading<V> {
        let mut reading = Reading::default();
        let here = |at: Timestamp| TimeZone::system().to_datetime(at);
        match self {
            Shows::Unasked => {}
            Shows::Waiting => reading.asks(),
            Shows::Unknown(why) => reading.troubled(why),
            Shows::Now(v) => reading.came(v, here(Timestamp::now())),
            Shows::Renews(v, at) => {
                reading.came(v, here(at));
                reading.asks();
            }
            Shows::Old(v, at, why) => {
                reading.came(v, here(at));
                reading.troubled(why);
            }
        }
        reading
    }
}

/// Draws a value that belongs to more than one [`Live`]. "Try again" makes a new connection.
pub fn draw<V, E: IntoElement>(shows: Shows<V>, id: &'static str, draw: impl FnOnce(&V) -> E, cx: &App) -> AnyElement {
    shows.reading().draw(id, |_, _, cx| again(cx), None, draw, cx)
}

#[derive(Debug, Clone)]
struct Kept<T> {
    value: T,
    from: Option<AgentRun>,
    at: Timestamp,
}

/// Asks once more. `true`: the person wants it, so the page says that a newer one is read.
pub(super) type AsksAgain = Rc<dyn Fn(bool, &mut App)>;

/// A value that the agent knows, and how current it is. [`Live::new`] takes it out of the readings, [`Live::asked`] asks for it, and a model
/// of its own puts its answers into a `Live::default()`.
pub struct Live<T> {
    kept: Option<Kept<T>>,
    /// Why the newest try gave nothing.
    trouble: Option<Trouble>,
    asking: bool,
    /// Counts the questions of [`Live::asked`]: only the answer to the newest one counts.
    pub(super) question: u64,
    /// The newest of them has no answer yet.
    pub(super) open: bool,
    pub(super) asks_again: Option<AsksAgain>,
    /// Since when a reading is waited for while others come. `None`: the next one begins the wait.
    pub(super) since: Option<Instant>,
    pub(super) _watched: Option<Watched>,
    pub(super) _hears: Vec<Subscription>,
}

impl<T> Default for Live<T> {
    fn default() -> Self {
        Self {
            kept: None,
            trouble: None,
            asking: false,
            question: 0,
            open: false,
            asks_again: None,
            since: None,
            _watched: None,
            _hears: Vec::new(),
        }
    }
}

impl<T> Live<T> {
    /// It was asked for, and the page says that. A question that is asked every few seconds needs only [`Live::came`].
    pub fn asks(&mut self) {
        self.asking = true;
    }

    /// Whether the question of a [`Live::asked`] is on its way.
    pub fn is_open(&self) -> bool {
        self.open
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
                (self.trouble, self.asking) = (None, false);
            }
            Err(e) => self.troubled(trouble(&e)),
        }
    }

    /// The work that would have brought it did not begin.
    pub fn refused(&mut self, why: &CommandError) {
        self.troubled(trouble(why));
    }

    /// The person stopped the work that would have brought it.
    pub fn stopped(&mut self) {
        self.troubled(Trouble::Failed("It was stopped before it finished.".into()));
    }

    pub(super) fn troubled(&mut self, why: Trouble) {
        (self.trouble, self.asking) = (Some(why), false);
    }

    /// News, or a part more, that belongs into the value that is there. `change` puts it there, and may say what it means for the page.
    /// `None`: nothing of the same agent is there to put it into, or it is an error; then that is shown.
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
        kept.at = answer.at;
        Some(change(&mut kept.value, new))
    }

    /// The whole value, asked for, but something newer may be there already: `merge` joins the two. The first one is taken as it is.
    pub fn merges(&mut self, answer: Answer<T>, merge: impl FnOnce(&mut T, T)) {
        let same = |kept: &Kept<T>| answer.from.is_some() && kept.from == answer.from;
        if answer.said.is_ok() && self.kept.as_ref().is_some_and(same) {
            self.changes(answer, merge);
            (self.trouble, self.asking) = (None, false);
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
        (self.kept, self.trouble, self.asking) = (None, None, false);
    }

    /// What is seen of it now.
    pub fn shows(&self, standing: &Standing) -> Shows<&T> {
        let gone = standing.away.clone().map(Trouble::Away);
        let Some(Kept { value, from, at }) = &self.kept else {
            return match gone.or_else(|| self.trouble.clone()) {
                Some(why) => Shows::Unknown(why),
                None if self.asking => Shows::Waiting,
                None => Shows::Unasked,
            };
        };
        if let Some(why) = gone.or_else(|| self.trouble.clone()) {
            return Shows::Old(value, *at, why);
        }
        if self.asking {
            return Shows::Renews(value, *at);
        }
        if from.is_none() || *from != standing.agent {
            return Shows::Old(value, *at, Trouble::Away(ANOTHER.into()));
        }
        Shows::Now(value)
    }

    /// The value, when it is what the agent that answers now knows; else why not, for the button that needs it.
    ///
    /// # Errors
    /// The value is old, or not there.
    pub fn current(&self, standing: &Standing) -> Result<&T, SharedString> {
        let same = |kept: &&Kept<T>| kept.from.is_some() && kept.from == standing.agent;
        match self.shows(standing) {
            Shows::Now(value) => Ok(value),
            Shows::Renews(value, _) if self.kept.as_ref().filter(same).is_some() => Ok(value),
            Shows::Renews(..) => Err(ANOTHER.into()),
            Shows::Unknown(why) | Shows::Old(_, _, why) => Err(reason(&why)),
            Shows::Unasked | Shows::Waiting => Err(NOT_YET.into()),
        }
    }

    /// Both values as one, for a picture that is made of two answers. Two that are from different agents are none.
    pub fn with<'a, U>(&'a self, other: &'a Live<U>, standing: &Standing) -> Shows<(&'a T, &'a U)> {
        let agents = (self.kept.as_ref().map(|k| &k.from), other.kept.as_ref().map(|k| &k.from));
        match agents {
            (Some(a), Some(b)) if a.is_none() || a != b => Shows::Waiting,
            _ => self.shows(standing).and(other.shows(standing)),
        }
    }

    /// The number of something in the value, with the agent it is from. It may be kept, and fits only that agent.
    pub fn of<I>(&self, id: impl FnOnce(&T) -> Option<I>) -> Option<Of<I>> {
        let kept = self.kept.as_ref()?;
        Some(Of::new(kept.from.clone()?, id(&kept.value)?))
    }

    /// Asks once more, because the person wants it. Only for a [`Live::asked`]; one that waits for its answer isn't asked again.
    pub fn again(&self, cx: &mut App) {
        if let Some(asks) = &self.asks_again {
            asks(true, cx);
        }
    }

    /// The same without a word on the page: for a question that is asked every few seconds.
    pub fn again_quietly(&self, cx: &mut App) {
        if let Some(asks) = &self.asks_again {
            asks(false, cx);
        }
    }

    /// Draws it: old with its time and the reason, and "Try again" where nothing current is there.
    pub fn draw<E: IntoElement>(&self, id: &'static str, draw: impl FnOnce(&T) -> E, cx: &App) -> AnyElement {
        let asks = self.asks_again.clone();
        let click = move |_: &ClickEvent, _: &mut Window, cx: &mut App| match &asks {
            Some(asks) if super::standing(cx).away.is_none() => asks(true, cx),
            _ => again(cx),
        };
        self.draw_or(id, click, draw, cx)
    }

    /// The same with another "Try again", for a model that asks by itself.
    pub fn draw_or<E: IntoElement>(
        &self,
        id: &'static str,
        again: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
        draw: impl FnOnce(&T) -> E,
        cx: &App,
    ) -> AnyElement {
        let mut reading = self.shows(&super::standing(cx)).reading();
        if self.asking {
            // Where the last try failed, its reason stays until the answer is there.
            reading.asks();
        }
        reading.draw(id, again, None, |value| draw(value), cx)
    }
}

fn reason(why: &Trouble) -> SharedString {
    let (Trouble::Failed(why) | Trouble::Away(why) | Trouble::Never(why)) = why;
    why.clone()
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
        }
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
    use super::made::{answer, away, outcome, standing};
    use super::*;

    const GONE: &str = "The agent is away.";

    fn old<V>(shows: &Shows<V>) -> Option<&str> {
        match shows {
            Shows::Old(_, _, why) => {
                let (Trouble::Failed(why) | Trouble::Away(why) | Trouble::Never(why)) = why;
                Some(why)
            }
            _ => None,
        }
    }

    fn word<V>(shows: &Shows<V>) -> &'static str {
        match shows {
            Shows::Unasked => "unasked",
            Shows::Waiting => "waiting",
            Shows::Unknown(_) => "unknown",
            Shows::Now(_) => "now",
            Shows::Renews(..) => "renews",
            Shows::Old(..) => "old",
        }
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
            let mut live = Live::default();
            if value {
                live.came(answer(1, Ok(7)));
            }
            if failed {
                live.came(answer(1, Err(CommandError::internal("no"))));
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

    #[test]
    fn the_reason_is_that_of_the_agent_first_and_then_that_of_the_answer() {
        let mut live = Live::default();
        live.came(answer(1, Ok(7)));
        assert_eq!(old(&live.shows(&standing(2))), Some(ANOTHER));
        assert_eq!(live.current(&standing(2)), Err(ANOTHER.into()));
        live.came(answer(1, Err(CommandError::internal("no"))));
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
        let mut live = Live::default();
        assert_eq!(live.changes(answer(1, Ok(1)), push), None, "nothing is there yet");
        live.came(answer(1, Ok(vec![1])));
        assert_eq!(live.changes(answer(1, Ok(2)), push), Some(2));
        assert_eq!(live.takes(outcome(1, Ok(3)), push), Some(3));
        assert_eq!(live.changes(answer(2, Ok(4)), push), None, "another agent counts anew");
        assert_eq!(live.takes(outcome(1, Err(CommandError::internal("no"))), push), None);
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
    }

    #[test]
    fn two_values_make_one_picture_only_from_one_agent() {
        let (mut a, mut b) = (Live::default(), Live::default());
        a.came(answer(1, Ok('a')));
        assert_eq!(word(&a.with(&b, &standing(1))), "unasked");
        b.asks();
        assert_eq!(word(&a.with(&b, &standing(1))), "waiting");
        b.came(answer(2, Ok('b')));
        assert_eq!(word(&a.with(&b, &standing(2))), "waiting", "the first one is of the agent before");
        a.came(answer(2, Ok('a')));
        assert_eq!(a.with(&b, &standing(2)), Shows::Now((&'a', &'b')));
        b.came(answer(2, Err(CommandError::internal("no"))));
        assert_eq!(old(&a.with(&b, &standing(2))), Some("no"));
        assert_eq!(old(&b.with(&a, &standing(2))), Some("no"));
    }

    #[test]
    fn a_number_belongs_to_the_agent_that_gave_it() {
        let live = |n| {
            let mut live = Live::default();
            live.came(answer(n, Ok(7)));
            live.of(|id| Some(*id)).unwrap()
        };
        assert_eq!(live(1), live(1));
        assert_ne!(live(1), live(2));
        assert_eq!(live(1).map(|id| (*id, 2)).apart(), (made::agent(1), (7, 2)));
        assert_eq!(Live::<u8>::default().of(|id| Some(*id)), None);
    }
}
