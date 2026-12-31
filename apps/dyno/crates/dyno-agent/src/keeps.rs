//! The one place where the agent keeps a reading for a while. What comes out of it says when it was read, and one that is being read is
//! joined: whoever asks ten times gets one reading. A failure is not kept.

use crate::agent::{lock, now};
use dyno_core::read_at::{Newer, ReadAt, Wants};
use dyno_core::time::Timestamp;
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// So long after a reading in the background somebody who waits for it may come and get its result. Later it is somebody else, who
/// wants to know what is there then.
const FETCHED: Duration = Duration::from_secs(60);

/// A reading that brought no value. The readers of the system have errors of their own, and this one stands for a reader that ended
/// without a word.
pub trait Failure: Clone + Send + 'static {
    /// The reader panicked.
    fn ended() -> Self;
    /// In words.
    fn words(&self) -> String;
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
    /// `None`: an earlier run of the agent read it.
    since: Option<Instant>,
}

struct State<T, E> {
    kept: Option<Kept<T>>,
    /// How the reading ended that one waits for, by its number.
    ended: Option<(u64, Result<ReadAt<T>, E>)>,
    /// A reading in the background brought nothing, and nobody has heard of it yet.
    failed: Option<(Instant, String)>,
    /// [`FETCHED`]; a test waits less.
    fetched: Duration,
    reads: bool,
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
    if std::mem::take(&mut state.reads) {
        state.turn += 1;
    }
}

/// What somebody who asks has to do.
pub enum Turn<T, E: Failure> {
    /// Nothing: it was read a short while ago.
    Have(ReadAt<T>),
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
}

/// A reading that somebody else does.
pub struct Joined<T, E> {
    inner: Arc<Inner<T, E>>,
    turn: u64,
}

impl<T: Clone, E: Failure> Mine<T, E> {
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
    pub fn ends(self, read: Result<T, E>) -> Result<ReadAt<T>, E> {
        self.end_with(read, false)
    }

    /// The same where nobody waits for the answer: `unheard` keeps the reason for whoever asks next.
    fn end_with(mut self, read: Result<T, E>, unheard: bool) -> Result<ReadAt<T>, E> {
        self.said = true;
        let read = read.map(|value| ReadAt::new(value, self.began));
        let mut state = lock(&self.inner.state);
        let is_newest = state.turn == self.turn;
        if let Some(value) = read.as_ref().ok().filter(|read| is_newest && (self.is_known)(read.value())) {
            state.kept = Some(Kept {
                value: value.clone(),
                since: Some(Instant::now()),
            });
            state.failed = None;
        }
        if let (true, Err(e)) = (unheard && is_newest, &read) {
            state.failed = Some((Instant::now(), e.words()));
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
        state.failed = Some((Instant::now(), E::ended().words()));
        state.end_with(self.turn, Err(E::ended()));
        drop(state);
        self.inner.ends.notify_all();
    }
}

impl<T: Clone, E: Failure> Joined<T, E> {
    /// What that reading brought, or `None` when it took longer than this.
    pub fn waits(self, longest: Duration) -> Option<Result<ReadAt<T>, E>> {
        let mine = |s: &State<T, E>| {
            s.ended
                .as_ref()
                .filter(|(turn, _)| *turn >= self.turn)
                .map(|(_, read)| read.clone())
        };
        let state = lock(&self.inner.state);
        let (state, _) = self
            .inner
            .ends
            .wait_timeout_while(state, longest, |s| mine(s).is_none())
            .unwrap_or_else(PoisonError::into_inner);
        mine(&state)
    }
}

impl<T: Clone + Send + 'static, E: Failure> Keeps<T, E> {
    /// Nothing is read yet. `counts`: so long a reading is good enough for somebody who takes what is kept.
    pub fn new(counts: Duration) -> Self {
        Keeps {
            counts,
            is_known: |_| true,
            inner: Arc::new(Inner {
                state: Mutex::new(State {
                    kept: None,
                    ended: None,
                    failed: None,
                    fetched: FETCHED,
                    reads: false,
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

    /// What there is to do for somebody who asks now.
    pub fn turn(&self, wants: Wants) -> Turn<T, E> {
        let mut state = lock(&self.inner.state);
        let counts = |k: &&Kept<T>| k.since.is_some_and(|since| since.elapsed() < self.counts);
        if let (Wants::WhatIsKept, Some(kept)) = (wants, state.kept.as_ref().filter(counts)) {
            return Turn::Have(kept.value.clone());
        }
        let inner = self.inner.clone();
        if state.reads {
            return Turn::Join(Joined { inner, turn: state.turn });
        }
        state.reads = true;
        state.turn += 1;
        Turn::Read(Mine {
            inner,
            is_known: self.is_known,
            turn: state.turn,
            began: now(),
            said: false,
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
            Turn::Have(kept) => Ok(kept),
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
        let old = |newer: Newer| {
            let state = lock(&self.inner.state);
            let kept = state.kept.as_ref().map(|k| k.value.clone());
            kept.map(|kept| kept.with_newer(newer.clone())).ok_or(newer)
        };
        let failed = {
            let mut state = lock(&self.inner.state);
            let longest = state.fetched;
            state.failed.take().filter(|(since, _)| since.elapsed() < longest)
        };
        // It is said once. Whoever asks after that has it read again.
        if let Some((_, why)) = failed {
            return old(Newer::Failed(why));
        }
        match self.turn(Wants::WhatIsKept) {
            Turn::Have(kept) => return Ok(kept),
            Turn::Join(_) => {}
            Turn::Read(mine) => {
                // A person waits for it: live work (rule 52).
                let spawned = std::thread::Builder::new().name(name.into()).spawn(move || {
                    dyno_platform::priority::set_current_thread(dyno_platform::priority::ThreadRole::Live);
                    let found = read(mine.began());
                    drop(mine.end_with(found, true));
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
    fn meanwhile_the_old_one_is_handed_out_and_a_failure_is_said_once() {
        let keeps = keeps(Duration::ZERO);
        let ask = |answer: Result<u32, String>| {
            let read = keeps.meanwhile("test-read", move |_| answer);
            assert!(keeps.is_quiet(LONG));
            read.map(|read| (*read.value(), read.newer().clone()))
        };
        assert_eq!(ask(Err("no".into())), Err(Newer::IsRead), "nothing is there yet");
        assert_eq!(ask(Ok(1)), Err(Newer::Failed("no".into())), "said, and nothing begins");
        assert_eq!(ask(Ok(1)), Err(Newer::IsRead));
        assert_eq!(ask(Err("no".into())), Ok((1, Newer::IsRead)));
        assert_eq!(
            ask(Ok(2)),
            Ok((1, Newer::Failed("no".into()))),
            "the old one stays, with the reason"
        );
        assert_eq!(ask(Ok(2)), Ok((1, Newer::IsRead)));
        assert_eq!(ask(Ok(3)), Ok((2, Newer::IsRead)));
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
