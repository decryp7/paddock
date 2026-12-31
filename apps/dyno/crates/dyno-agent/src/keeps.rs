//! The one place where the agent keeps a reading for a while. What comes out of it says when it was read, and one that is being read is
//! joined: whoever asks ten times gets one reading. What failed or says "try again" is not kept.

use crate::agent::{lock, now};
use dyno_core::read_at::{Newer, ReadAt, Wants};
use dyno_core::read_via::ReadVia;
use dyno_core::time::Timestamp;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// So long after a reading that nobody waited for to its end somebody may come and get its result, and so long a failure in the background
/// keeps the next question from reading again. Later it is somebody else, who wants to know what is there then.
const FETCHED: Duration = Duration::from_secs(60);

/// A reading that brought no value. The readers of the system have errors of their own, and this one stands for a reader that ended
/// without a word.
pub trait Failure: Clone + Send + 'static {
    /// The reader panicked.
    fn ended() -> Self;
    /// In words.
    fn words(&self) -> String;
}

/// What can be kept.
pub trait Readers {
    /// Who read its parts, where it says so.
    fn readers(&self) -> Vec<&ReadVia> {
        Vec::new()
    }
}

const ENDED: &str = "The reading ended without an answer. Try again.";

impl Failure for String {
    fn ended() -> Self {
        ENDED.into()
    }
    fn words(&self) -> String {
        self.clone()
    }
}

impl Failure for dyno_core::protocol::AgentError {
    fn ended() -> Self {
        dyno_core::protocol::AgentError::new(dyno_core::protocol::ErrorCode::Internal, ENDED)
    }
    fn words(&self) -> String {
        self.message.clone()
    }
}

struct Kept<T> {
    value: ReadAt<T>,
    /// `None`: it is only there while a newer one is read. An earlier run of the agent read it, or it isn't worth keeping.
    since: Option<Instant>,
}

struct Owed<T, E> {
    since: Instant,
    read: Result<ReadAt<T>, E>,
    /// [`State::gave_up`].
    gave_up: bool,
}

struct State<T, E> {
    kept: Option<Kept<T>>,
    /// How the reading ended that one waits for, by its number.
    ended: Option<(u64, Result<ReadAt<T>, E>)>,
    /// A reading that ended while nobody waited for it.
    owed: Option<Owed<T, E>>,
    /// [`FETCHED`]; a test waits less.
    fetched: Duration,
    reads: bool,
    /// What is being read was begun for somebody who wanted it anew.
    anew: bool,
    /// Somebody waited for what is being read, and it took too long for them. It is still theirs.
    gave_up: bool,
    turn: u64,
    /// [`Keeps::belongs_to`].
    epoch: Option<u64>,
}

impl<T, E> State<T, E> {
    /// That reading ended. One that was forgotten meanwhile doesn't end the newer one.
    fn end_with(&mut self, turn: u64, read: Result<ReadAt<T>, E>) {
        if turn == self.turn {
            self.reads = false;
        }
        if self.ended.as_ref().is_none_or(|(ended, _)| *ended < turn) {
            self.ended = Some((turn, read));
        }
    }
}

struct Inner<T, E> {
    state: Mutex<State<T, E>>,
    ends: Condvar,
}

/// Keeps the newest reading of one thing.
pub struct Keeps<T, E = dyno_core::protocol::AgentError> {
    counts: Duration,
    /// Whether it is worth keeping. A reading that says "not known" is better made again.
    is_known: fn(&T) -> bool,
    inner: Arc<Inner<T, E>>,
}

impl<T, E> Clone for Keeps<T, E> {
    fn clone(&self) -> Self {
        Keeps {
            counts: self.counts,
            is_known: self.is_known,
            inner: self.inner.clone(),
        }
    }
}

fn forget<T, E>(state: &mut State<T, E>) {
    state.kept = None;
    state.owed = None;
    if std::mem::take(&mut state.reads) {
        state.turn += 1;
    }
}

/// What somebody who asks has to do.
pub enum Turn<T, E: Failure> {
    /// Nothing: it was read a short while ago, or failed and nobody has heard of it.
    Have(Result<ReadAt<T>, E>),
    /// Read it, and say what came with [`Mine::ends`].
    Read(Mine<T, E>),
    /// Wait: somebody reads it already.
    Join(Joined<T, E>),
}

/// The right to read. Dropped, the reading has failed.
pub struct Mine<T, E: Failure> {
    inner: Arc<Inner<T, E>>,
    is_known: fn(&T) -> bool,
    turn: u64,
    began: Timestamp,
    said: bool,
    /// Nobody waits for it: whoever asks next gets what they can't see otherwise.
    unheard: bool,
}

/// A reading that somebody else does.
pub struct Joined<T, E> {
    inner: Arc<Inner<T, E>>,
    turn: u64,
}

impl<T: Clone + Readers, E: Failure> Mine<T, E> {
    /// When it began. A reader that saves what it read saves this time with it.
    pub fn began(&self) -> Timestamp {
        self.began
    }

    /// To wait for it as everybody else does.
    pub fn joined(&self) -> Joined<T, E> {
        Joined {
            inner: self.inner.clone(),
            turn: self.turn,
        }
    }

    /// The reading ended.
    pub fn ends(mut self, read: Result<T, E>) -> Result<ReadAt<T>, E> {
        self.said = true;
        let read = read.map(|value| ReadAt::new(value, self.began));
        let mut state = lock(&self.inner.state);
        if state.turn == self.turn {
            let since = Instant::now();
            // The one rule for all: a value that says "try again" is only there while the next one is read.
            let counts = |value: &T| (self.is_known)(value) && !value.readers().iter().any(|via| via.asks_to_retry());
            let gave_up = state.gave_up;
            state.owed = (gave_up || (self.unheard && read.is_err())).then(|| Owed {
                since,
                read: read.clone(),
                gave_up,
            });
            if let Ok(value) = &read {
                state.kept = Some(Kept {
                    since: counts(value.value()).then_some(since),
                    value: value.clone(),
                });
            }
        }
        state.end_with(self.turn, read.clone());
        drop(state);
        self.inner.ends.notify_all();
        read
    }
}

impl<T, E: Failure> Drop for Mine<T, E> {
    fn drop(&mut self) {
        if self.said {
            return;
        }
        let mut state = lock(&self.inner.state);
        if state.turn == self.turn && (self.unheard || state.gave_up) {
            state.owed = Some(Owed {
                since: Instant::now(),
                read: Err(E::ended()),
                gave_up: state.gave_up,
            });
        }
        state.end_with(self.turn, Err(E::ended()));
        drop(state);
        self.inner.ends.notify_all();
    }
}

impl<T: Clone, E: Failure> Joined<T, E> {
    /// What that reading brought, or `None` when it took longer than this. Then the next one who asks gets it.
    pub fn waits(self, longest: Duration) -> Option<Result<ReadAt<T>, E>> {
        let mine = |s: &State<T, E>| {
            s.ended
                .as_ref()
                .filter(|(turn, _)| *turn >= self.turn)
                .map(|(_, read)| read.clone())
        };
        let state = lock(&self.inner.state);
        let (mut state, _) = self
            .inner
            .ends
            .wait_timeout_while(state, longest, |s| mine(s).is_none())
            .unwrap_or_else(PoisonError::into_inner);
        let found = mine(&state);
        if found.is_none() && state.turn == self.turn {
            state.gave_up = true;
        }
        found
    }
}

impl<T: Clone + Readers + Send + 'static, E: Failure> Keeps<T, E> {
    /// Nothing is read yet. `counts`: so long a reading is good enough for somebody who takes what is kept.
    pub fn new(counts: Duration) -> Self {
        Keeps {
            counts,
            is_known: |_| true,
            inner: Arc::new(Inner {
                state: Mutex::new(State {
                    kept: None,
                    ended: None,
                    owed: None,
                    fetched: FETCHED,
                    reads: false,
                    anew: false,
                    gave_up: false,
                    turn: 0,
                    epoch: None,
                }),
                ends: Condvar::new(),
            }),
        }
    }

    /// The same, but only a value that `is_known` is kept.
    pub fn when(counts: Duration, is_known: fn(&T) -> bool) -> Self {
        Keeps {
            is_known,
            ..Self::new(counts)
        }
    }

    /// What an earlier run of the agent read. It is only handed out while a newer one is read.
    pub fn of_an_earlier_run(&self, value: ReadAt<T>) {
        lock(&self.inner.state).kept = Some(Kept { value, since: None });
    }

    /// Whether there is nothing, not even an old one.
    pub fn is_empty(&self) -> bool {
        lock(&self.inner.state).kept.is_none()
    }

    /// What was read is not true any more, and what is being read neither. Whoever waits for that still gets it.
    pub fn forget(&self) {
        forget(&mut lock(&self.inner.state));
    }

    /// What is asked for now belongs to this number, such as the one that grows when the helper comes or goes. What was read under another
    /// one is forgotten.
    pub fn belongs_to(&self, epoch: u64) {
        let mut state = lock(&self.inner.state);
        if state.epoch.replace(epoch).is_some_and(|before| before != epoch) {
            forget(&mut state);
        }
    }

    /// What there is to do for somebody who asks now. Who wants it anew gets no reading that began before, except the one that somebody
    /// waited for in vain: "try again" would never end where a reading takes longer than the wait.
    pub fn turn(&self, wants: Wants) -> Turn<T, E> {
        let mut state = lock(&self.inner.state);
        let longest = state.fetched;
        if state.owed.as_ref().is_some_and(|owed| owed.gave_up || wants == Wants::WhatIsKept) {
            if let Some(owed) = state.owed.take().filter(|owed| owed.since.elapsed() < longest) {
                let read = owed.read.clone();
                // What somebody waited for is said once. A failure in the background stands for a while: else each question would begin
                // the next reading, which fails too.
                state.owed = (!owed.gave_up).then_some(owed);
                return Turn::Have(read);
            }
        }
        let counts = |k: &&Kept<T>| k.since.is_some_and(|since| since.elapsed() < self.counts);
        if let (Wants::WhatIsKept, Some(kept)) = (wants, state.kept.as_ref().filter(counts)) {
            return Turn::Have(Ok(kept.value.clone()));
        }
        let inner = self.inner.clone();
        // One that began for somebody else goes on for them, and isn't kept.
        if state.reads && (wants == Wants::WhatIsKept || state.anew || state.gave_up) {
            return Turn::Join(Joined { inner, turn: state.turn });
        }
        state.reads = true;
        state.anew = wants == Wants::Anew;
        state.gave_up = false;
        state.turn += 1;
        Turn::Read(Mine {
            inner,
            is_known: self.is_known,
            turn: state.turn,
            began: now(),
            said: false,
            unheard: false,
        })
    }

    /// The kept one, or one that is read here and now. The reader is told when it began.
    ///
    /// # Errors
    /// It could not be read.
    pub fn get(&self, wants: Wants, read: impl FnOnce(Timestamp) -> Result<T, E>) -> Result<ReadAt<T>, E> {
        // A reader is ended by its own limit, so this wait has an end. The number only keeps it from being one without.
        const LONGEST: Duration = Duration::from_secs(600);
        match self.turn(wants) {
            Turn::Have(kept) => kept,
            Turn::Read(mine) => {
                let found = read(mine.began());
                mine.ends(found)
            }
            Turn::Join(joined) => joined.waits(LONGEST).unwrap_or_else(|| Err(E::ended())),
        }
    }

    /// The kept one at once, however old it is, and a newer one is read meanwhile.
    ///
    /// # Errors
    /// There is none yet, and what is known of the first.
    pub fn meanwhile(&self, name: &str, read: impl FnOnce(Timestamp) -> Result<T, E> + Send + 'static) -> Result<ReadAt<T>, Newer> {
        // The new one may be there before this returns, and that isn't an old one.
        let kept = lock(&self.inner.state).kept.as_ref().map(|k| k.value.clone());
        let old = |newer: Newer| kept.map(|kept| kept.with_newer(newer.clone())).ok_or(newer);
        match self.turn(Wants::WhatIsKept) {
            Turn::Have(Ok(kept)) => return Ok(kept),
            Turn::Have(Err(e)) => return old(Newer::Failed(e.words())),
            Turn::Join(_) => {}
            Turn::Read(mut mine) => {
                mine.unheard = true;
                // A person waits for it: live work (rule 52).
                let spawned = std::thread::Builder::new().name(name.into()).spawn(move || {
                    dyno_platform::priority::set_current_thread(dyno_platform::priority::ThreadRole::Live);
                    let found = read(mine.began());
                    drop(mine.ends(found));
                });
                if let Err(e) = spawned {
                    // The right to read was dropped with the closure, so everybody who waits has heard of it.
                    log::warn!("dyno-agent: {name} could not begin: {e}");
                    return old(Newer::Failed(format!("Dyno could not begin to read it: {e}")));
                }
            }
        }
        old(Newer::IsRead)
    }

    /// Tests: how long the reason of a failed reading waits for somebody who fetches it.
    pub fn remembers_failures_for(&self, longest: Duration) {
        lock(&self.inner.state).fetched = longest;
    }

    /// Tests: waits until nothing is being read.
    pub fn is_quiet(&self, longest: Duration) -> bool {
        let state = lock(&self.inner.state);
        let (state, _) = self
            .inner
            .ends
            .wait_timeout_while(state, longest, |s| s.reads)
            .unwrap_or_else(PoisonError::into_inner);
        !state.reads
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use Wants::{Anew, WhatIsKept};

    impl Readers for u32 {}

    /// A value that names its reader.
    #[derive(Debug, Clone, PartialEq)]
    struct From(u32, ReadVia);

    impl Readers for From {
        fn readers(&self) -> Vec<&ReadVia> {
            vec![&self.1]
        }
    }

    // clock: data — longer than any test runs
    const LONG: Duration = Duration::from_secs(3_600);

    fn keeps(counts: Duration) -> Keeps<u32, String> {
        Keeps::new(counts)
    }

    fn value(read: Result<ReadAt<u32>, String>) -> Result<u32, String> {
        read.map(ReadAt::into_value)
    }

    /// Who asks how, and what they get after a first reading of 1 while the system says 2 now.
    #[test]
    fn a_kept_one_is_for_who_takes_it_and_while_it_counts() {
        for (counts, wants, wanted) in [
            (LONG, WhatIsKept, 1),
            (LONG, Anew, 2),
            (Duration::ZERO, WhatIsKept, 2),
            (Duration::ZERO, Anew, 2),
        ] {
            let keeps = keeps(counts);
            assert_eq!(value(keeps.get(WhatIsKept, |_| Ok(1))), Ok(1));
            assert_eq!(value(keeps.get(wants, |_| Ok(2))), Ok(wanted), "{counts:?} {wants:?}");
        }
    }

    #[test]
    fn it_says_when_its_reading_began() {
        let keeps = keeps(LONG);
        let mut told = None;
        let read = keeps.get(WhatIsKept, |began| {
            told = Some(began);
            Ok(1)
        });
        assert_eq!(told, Some(read.unwrap().at()));
        let kept = keeps.get(WhatIsKept, |_| Err("not asked".into())).unwrap();
        assert_eq!(
            told,
            Some(kept.at()),
            "the kept one has the time of its reading, not of the question"
        );
    }

    #[test]
    fn a_failure_is_not_kept_and_takes_nothing_away() {
        let keeps = keeps(LONG);
        assert_eq!(value(keeps.get(WhatIsKept, |_| Err("no".into()))), Err("no".into()));
        assert_eq!(value(keeps.get(WhatIsKept, |_| Ok(1))), Ok(1), "the next one reads again");
        assert_eq!(value(keeps.get(Anew, |_| Err("no".into()))), Err("no".into()));
        assert_eq!(value(keeps.get(WhatIsKept, |_| Ok(3))), Ok(1), "the good one is still there");
    }

    #[test]
    fn what_is_not_known_is_handed_out_and_not_kept() {
        let keeps: Keeps<u32, String> = Keeps::when(LONG, |n| *n != 0);
        assert_eq!(value(keeps.get(WhatIsKept, |_| Ok(0))), Ok(0));
        assert_eq!(value(keeps.get(WhatIsKept, |_| Ok(1))), Ok(1));
    }

    #[test]
    fn what_says_try_again_is_only_there_while_the_next_one_is_read() {
        let retry = || Ok(From(1, ReadVia::retry("busy")));
        let good = |via| Ok(From(2, via));
        let keeps: Keeps<From, String> = Keeps::new(LONG);
        let ask = |read| keeps.get(WhatIsKept, |_| read).unwrap().into_value().0;
        assert_eq!(ask(retry()), 1);
        assert_eq!(ask(good(ReadVia::needs_admin("off"))), 2, "it was read again, and this one is kept");
        assert_eq!(ask(retry()), 2);
        let keeps: Keeps<From, String> = Keeps::new(LONG);
        let ask = |read| {
            let read = keeps.meanwhile("test-read", move |_| read);
            assert!(keeps.is_quiet(LONG));
            read.map(|read| read.into_value().0)
        };
        assert_eq!(ask(retry()), Err(Newer::IsRead));
        assert_eq!(ask(good(ReadVia::Helper)), Ok(1));
        assert_eq!(ask(retry()), Ok(2), "that one is kept");
    }

    /// A reading takes longer than anybody waits for it. Whoever tries again gets it, also anew, and only once.
    #[test]
    fn a_reading_that_was_waited_for_in_vain_is_for_the_next_who_asks() {
        for read in [Ok(1), Err("no".to_string())] {
            for (first, wants) in [(WhatIsKept, Anew), (Anew, Anew), (WhatIsKept, WhatIsKept)] {
                let keeps = keeps(LONG);
                let Turn::Read(mine) = keeps.turn(first) else { panic!("mine") };
                assert!(mine.joined().waits(Duration::ZERO).is_none());
                assert!(matches!(keeps.turn(Anew), Turn::Join(_)), "it still runs, and it is theirs");
                drop(mine.ends(read.clone()));
                let Turn::Have(had) = keeps.turn(wants) else {
                    panic!("it was read: {first:?} {wants:?}")
                };
                assert_eq!(value(had), read);
                assert!(matches!(keeps.turn(Anew), Turn::Read(_)), "said once");
            }
        }
        // Too late, and what was forgotten.
        for forgets in [false, true] {
            let keeps = keeps(LONG);
            let Turn::Read(mine) = keeps.turn(WhatIsKept) else { panic!("mine") };
            assert!(mine.joined().waits(Duration::ZERO).is_none());
            mine.ends(Ok(1)).unwrap();
            if forgets {
                keeps.forget();
            } else {
                keeps.remembers_failures_for(Duration::ZERO);
            }
            assert!(matches!(keeps.turn(Anew), Turn::Read(_)));
        }
    }

    /// A program was removed while the list was being read for something else. "Read again" must not bring it back.
    #[test]
    fn read_again_takes_no_reading_that_began_before() {
        let keeps = keeps(LONG);
        let Turn::Read(before) = keeps.turn(WhatIsKept) else {
            panic!("mine")
        };
        let waits_for_before = before.joined();
        let Turn::Read(anew) = keeps.turn(Anew) else {
            panic!("it began before the question")
        };
        assert!(matches!(keeps.turn(Anew), Turn::Join(_)), "two who want it anew share one");
        assert!(matches!(keeps.turn(WhatIsKept), Turn::Join(_)));
        before.ends(Ok(1)).unwrap();
        assert_eq!(waits_for_before.waits(LONG).map(value), Some(Ok(1)));
        assert!(matches!(keeps.turn(WhatIsKept), Turn::Join(_)), "the old one is not kept");
        anew.ends(Ok(2)).unwrap();
        assert_eq!(value(keeps.get(WhatIsKept, |_| Ok(3))), Ok(2));
        // What failed in the background isn't theirs either.
        let failing = self::keeps(Duration::ZERO);
        assert!(failing.meanwhile("test-read", |_| Err("no".into())).is_err());
        assert!(failing.is_quiet(LONG));
        assert_eq!(value(failing.get(Anew, |_| Ok(4))), Ok(4));
    }

    /// "Read again" ten times is one reading, and everybody has its result.
    #[test]
    fn ten_who_ask_at_once_get_one_reading() {
        let keeps = keeps(LONG);
        let Turn::Read(mine) = keeps.turn(Anew) else {
            panic!("the first one reads")
        };
        let others: Vec<_> = (0..10)
            .map(|_| match keeps.turn(Anew) {
                Turn::Join(joined) => joined,
                _ => panic!("a second reading began"),
            })
            .collect();
        mine.ends(Ok(7)).unwrap();
        for joined in others {
            assert_eq!(joined.waits(LONG).map(value), Some(Ok(7)));
        }
        assert!(matches!(keeps.turn(Anew), Turn::Read(_)), "after it ended a new one begins");
    }

    #[test]
    fn whoever_waits_hears_of_a_failure_and_of_a_reader_that_panicked() {
        for panics in [false, true] {
            let keeps = keeps(LONG);
            let (began, has_begun) = mpsc::channel();
            let (go, goes) = mpsc::channel::<()>();
            let reader = {
                let keeps = keeps.clone();
                std::thread::spawn(move || {
                    keeps.get(Anew, |_| {
                        began.send(()).unwrap();
                        goes.recv().unwrap();
                        assert!(!panics, "a made-up panic");
                        Err("no".into())
                    })
                })
            };
            has_begun.recv().unwrap();
            let Turn::Join(joined) = keeps.turn(Anew) else {
                panic!("it is being read")
            };
            go.send(()).unwrap();
            let heard = joined.waits(LONG).map(value);
            assert_eq!(reader.join().is_err(), panics);
            assert_eq!(heard, Some(Err(if panics { ENDED } else { "no" }.into())));
            assert_eq!(value(keeps.get(WhatIsKept, |_| Ok(1))), Ok(1), "the next one can read");
        }
    }

    #[test]
    fn who_waits_too_long_goes_on_without_an_answer() {
        let keeps = keeps(LONG);
        let Turn::Read(mine) = keeps.turn(WhatIsKept) else { panic!("mine") };
        let Turn::Join(joined) = keeps.turn(WhatIsKept) else {
            panic!("joined")
        };
        assert!(joined.waits(Duration::ZERO).is_none());
        drop(mine);
    }

    /// The helper came while the memory was being read without it. That reading answers whoever waits for it, and is not kept.
    #[test]
    fn what_was_forgotten_while_it_was_read_is_not_kept() {
        for by_epoch in [false, true] {
            let keeps = keeps(LONG);
            keeps.belongs_to(1);
            let Turn::Read(old) = keeps.turn(WhatIsKept) else { panic!("mine") };
            let waits = old.joined();
            if by_epoch {
                keeps.belongs_to(1);
                assert!(matches!(keeps.turn(WhatIsKept), Turn::Join(_)), "the same number changes nothing");
                keeps.belongs_to(2);
            } else {
                keeps.forget();
            }
            let Turn::Read(new) = keeps.turn(WhatIsKept) else {
                panic!("a new reading begins, it does not join the forgotten one")
            };
            let waits_for_new = new.joined();
            old.ends(Ok(1)).unwrap();
            assert_eq!(waits.waits(LONG).map(value), Some(Ok(1)));
            assert!(matches!(keeps.turn(WhatIsKept), Turn::Join(_)), "the new one still runs");
            new.ends(Ok(2)).unwrap();
            assert_eq!(waits_for_new.waits(LONG).map(value), Some(Ok(2)));
            assert_eq!(value(keeps.get(WhatIsKept, |_| Ok(3))), Ok(2));
        }
    }

    #[test]
    fn meanwhile_the_old_one_is_handed_out_and_a_failure_stands_for_a_while() {
        let keeps = keeps(Duration::ZERO);
        // A minute later.
        let later = || {
            keeps.remembers_failures_for(Duration::ZERO);
            assert!(matches!(keeps.turn(WhatIsKept), Turn::Read(_)));
            keeps.remembers_failures_for(LONG);
        };
        let ask = |answer: Result<u32, String>| {
            let read = keeps.meanwhile("test-read", move |_| answer);
            assert!(keeps.is_quiet(LONG));
            read.map(|read| (*read.value(), read.newer().clone()))
        };
        assert_eq!(ask(Err("no".into())), Err(Newer::IsRead), "nothing is there yet");
        for _ in 0..2 {
            assert_eq!(ask(Ok(1)), Err(Newer::Failed("no".into())), "said, and nothing begins");
        }
        later();
        assert_eq!(ask(Ok(1)), Err(Newer::IsRead));
        assert_eq!(ask(Err("no".into())), Ok((1, Newer::IsRead)));
        for _ in 0..2 {
            let failed = Ok((1, Newer::Failed("no".into())));
            assert_eq!(ask(Ok(2)), failed, "the old one stays, with the reason, and nothing begins");
        }
        assert_eq!(value(keeps.get(Anew, |_| Ok(2))), Ok(2), "who wants it anew does not wait for that");
        assert_eq!(ask(Ok(3)), Ok((2, Newer::IsRead)), "and the failure is over");
        // Nobody fetched it in time, so it is not said to somebody else.
        ask(Err("last night".into())).unwrap();
        keeps.remembers_failures_for(Duration::ZERO);
        assert_eq!(ask(Ok(5)), Ok((3, Newer::IsRead)));
    }

    #[test]
    fn one_of_an_earlier_run_is_only_there_until_a_new_one_is() {
        let keeps = keeps(LONG);
        assert!(keeps.is_empty());
        keeps.of_an_earlier_run(ReadAt::new(1, Timestamp(5)));
        assert!(!keeps.is_empty());
        let old = keeps.meanwhile("test-read", |_| Ok(2)).unwrap();
        assert_eq!((*old.value(), old.at(), old.newer()), (1, Timestamp(5), &Newer::IsRead));
        assert!(keeps.is_quiet(LONG));
        assert_eq!(value(keeps.get(WhatIsKept, |_| Ok(3))), Ok(2));
    }
}
