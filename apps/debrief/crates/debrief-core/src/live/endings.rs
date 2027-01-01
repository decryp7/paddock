//! Which ends of programs are still to be told, from round to round: the decision alone, without a store and without a clock.
//!
//! An end is told once, and what is said of it stays true whatever comes later ([`LastWords::finding`]); so nothing is followed after
//! that. It is known by what it is ([`End`]) and not by the store's number: a file that is read again in full gives its events new
//! numbers.
//!
//! What can't be seen: a program that is started again within five seconds after an exception looks like one that went on. Two
//! programs that write the same message into one log in the same millisecond count as one end.

use crate::analysis::LastWords;
use crate::model::Level;
use std::collections::{BTreeMap, BTreeSet};

/// Ends that are remembered at most, settled and waiting each; the oldest ones go first.
const MAX_REMEMBERED: usize = 10_000;

/// What makes an end the same one. The oldest sorts first.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct End {
    at: i64,
    /// The logical log: rolled files of one log share it.
    log: Box<str>,
    level: Level,
    message: Box<str>,
}

impl End {
    pub(super) fn of(words: &LastWords, log: &str) -> End {
        End {
            at: words.at,
            log: log.into(),
            level: words.level,
            message: words.message.as_str().into(),
        }
    }
}

/// The new ends of one program of one kind.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Told {
    pub newest: LastWords,
    /// The time of the first of them.
    pub first: i64,
    pub count: u32,
}

#[derive(Debug, Clone, Default)]
pub(super) struct Endings {
    looked: Option<i64>,
    /// Told, or known to be none: the program went on.
    settled: BTreeSet<End>,
    /// Not silent for long enough yet.
    waiting: BTreeMap<End, LastWords>,
}

impl Endings {
    /// Live tail begins (again).
    pub(super) fn begin(&mut self) {
        self.looked = None;
        self.waiting.clear();
    }

    /// The newest event's time at the last look.
    pub(super) fn looked(&self) -> Option<i64> {
        self.looked
    }

    /// Takes in what a look at the lines since `from` found. Each keeps the longest silence that was seen before it. One that the
    /// look should have found and didn't is none: the program went on.
    pub(super) fn take(&mut self, from: i64, found: Vec<(End, LastWords)>) {
        let (older, mut known): (BTreeMap<_, _>, BTreeMap<_, _>) =
            std::mem::take(&mut self.waiting).into_iter().partition(|(e, _)| e.at < from);
        self.waiting = older;
        for (end, mut words) in found {
            if self.settled.contains(&end) {
                continue;
            }
            if let Some(before) = known.remove(&end) {
                words.longest_gap = words.longest_gap.max(before.longest_gap);
            }
            self.waiting.insert(end, words);
        }
    }

    /// Those that would be told of a silence now. A look sees only the recent lines, so the whole log of each has to be asked
    /// first, and [`Self::answer`] takes what it says.
    pub(super) fn falling_silent(&self, answered: i64) -> Vec<(End, LastWords)> {
        let by_silence = self.waiting.iter().filter(|(_, w)| !w.crashed && w.level != Level::Fatal);
        let silent = by_silence.filter(|(_, w)| w.tells(answered));
        silent.map(|(end, w)| (end.clone(), w.clone())).collect()
    }

    /// What the whole log says of an end. `None`: it isn't there, because the program went on.
    pub(super) fn answer(&mut self, end: End, words: Option<LastWords>) {
        match words {
            Some(words) => {
                self.waiting.insert(end, words);
            }
            None => {
                self.waiting.remove(&end);
                self.settled.insert(end);
            }
        }
    }

    /// What is to be told after a look from `from` up to the event at `answered`: one for each program and kind.
    pub(super) fn judge(&mut self, from: i64, answered: i64) -> Vec<Told> {
        self.looked = Some(answered);
        let mut told: BTreeMap<(String, bool), Told> = BTreeMap::new();
        for (end, words) in std::mem::take(&mut self.waiting) {
            if !words.tells(answered) && words.next.is_none() {
                self.waiting.insert(end, words);
                continue;
            }
            self.settled.insert(end);
            if !words.tells(answered) {
                continue;
            }
            // In the order of time: a later one replaces the one before.
            let (first, count) = match told.get(&(words.instance.clone(), words.crashed)) {
                Some(before) => (before.first, before.count.saturating_add(1)),
                None => (words.at, 1),
            };
            let key = (words.instance.clone(), words.crashed);
            told.insert(
                key,
                Told {
                    newest: words,
                    first,
                    count,
                },
            );
        }
        // No look finds these any more.
        self.settled.retain(|e| e.at >= from);
        while self.settled.len() > MAX_REMEMBERED {
            self.settled.pop_first();
        }
        while self.waiting.len() > MAX_REMEMBERED {
            self.waiting.pop_first();
        }
        let mut told: Vec<Told> = told.into_values().collect();
        told.sort_by_key(|t| t.newest.at);
        told
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::batch::{EventId, SourceId};

    fn words(who: &str, event: u64, at: i64, level: Level) -> LastWords {
        LastWords {
            instance: who.into(),
            event: EventId(event),
            source: SourceId(0),
            at,
            level,
            message: "x".into(),
            last: at,
            crashed: false,
            next: None,
            longest_gap: 0,
            sample_ids: vec![],
        }
    }

    /// Each that is told as "program at time xcount". A look reaches a minute back.
    fn look(e: &mut Endings, found: &[LastWords], answered: i64) -> Vec<String> {
        let from = answered - 60_000;
        e.take(from, found.iter().map(|w| (End::of(w, "a.log"), w.clone())).collect());
        let told = e.judge(from, answered).into_iter();
        told.map(|t| format!("{} at {} x{}", t.newest.instance, t.newest.at, t.count))
            .collect()
    }

    #[test]
    fn an_end_is_told_once_whatever_its_number_and_its_program_are_called() {
        let mut e = Endings::default();
        assert_eq!(look(&mut e, &[words("A", 1, 1_000, Level::Fatal)], 1_000), ["A at 1000 x1"]);
        assert!(look(&mut e, &[words("A · 10", 1, 1_000, Level::Fatal)], 2_000).is_empty());
        assert!(look(&mut e, &[words("A", 77, 1_000, Level::Fatal)], 61_000).is_empty());
        // Another log, time, level or text is another end.
        let other = |change: fn(&mut LastWords)| {
            let mut w = words("A", 1, 1_000, Level::Fatal);
            change(&mut w);
            End::of(&w, "a.log")
        };
        let this = other(|_| ());
        assert!(this != other(|w| w.at = 1_001) && this != other(|w| w.level = Level::Error) && this != other(|w| w.message = "y".into()));
        assert!(this != End::of(&words("A", 1, 1_000, Level::Fatal), "b.log"));
    }

    #[test]
    fn what_was_told_is_never_told_again_or_changed() {
        let mut e = Endings::default();
        let error = words("A", 1, 1_000, Level::Error);
        assert!(look(&mut e, std::slice::from_ref(&error), 5_999).is_empty());
        assert_eq!(look(&mut e, std::slice::from_ref(&error), 6_000), ["A at 1000 x1"]);
        let next = Some(20_000);
        assert!(look(&mut e, &[LastWords { next, ..error.clone() }], 20_000).is_empty());
        // The look doesn't find it for a while, and then it does.
        assert!(look(&mut e, &[], 30_000).is_empty());
        assert!(look(&mut e, &[error], 61_000).is_empty());
        // No look reaches it any more.
        assert!(look(&mut e, &[], 61_001).is_empty());
        assert!(e.settled.is_empty() && e.waiting.is_empty());
    }

    #[test]
    fn many_ends_of_a_program_are_one_message_of_each_kind() {
        let mut e = Endings::default();
        let mut many: Vec<LastWords> = (1..=5).map(|n| words("A", n, n as i64 * 1_000, Level::Fatal)).collect();
        many[1].crashed = true;
        many.push(words("B", 9, 2_500, Level::Fatal));
        assert_eq!(look(&mut e, &many, 5_000), ["A at 2000 x1", "B at 2500 x1", "A at 5000 x4"]);
        assert_eq!(look(&mut e, &[words("A", 10, 9_000, Level::Fatal)], 9_000), ["A at 9000 x1"]);
    }

    #[test]
    fn a_longer_silence_seen_before_is_remembered() {
        let mut e = Endings::default();
        let error = words("A", 1, 1_000, Level::Error);
        let longest_gap = 30_000;
        assert!(look(
            &mut e,
            &[LastWords {
                longest_gap,
                ..error.clone()
            }],
            2_000
        )
        .is_empty());
        e.take(0, vec![(End::of(&error, "a.log"), error)]);
        assert!(e.falling_silent(31_000).is_empty());
        assert_eq!(e.falling_silent(31_001).len(), 1);
        // Also when no look reaches it any more.
        e.take(5_000, vec![]);
        assert_eq!(e.falling_silent(31_001).len(), 1);
    }

    #[test]
    fn the_whole_log_is_asked_once_when_it_says_that_the_program_went_on() {
        let mut e = Endings::default();
        let error = words("A", 1, 1_000, Level::Error);
        let found = || vec![(End::of(&error, "a.log"), error.clone())];
        e.take(0, found());
        for (end, _) in e.falling_silent(6_000) {
            e.answer(end, None);
        }
        assert!(e.judge(0, 6_000).is_empty());
        e.take(0, found());
        assert!(e.falling_silent(90_000).is_empty());
        assert!(e.judge(0, 90_000).is_empty());
    }

    #[test]
    fn one_that_the_look_should_have_found_is_none() {
        let mut e = Endings::default();
        assert!(look(&mut e, &[words("A", 1, 1_000, Level::Error)], 2_000).is_empty());
        assert!(look(&mut e, &[], 3_000).is_empty());
        assert!(e.waiting.is_empty());
    }

    #[test]
    fn a_new_beginning_keeps_only_what_was_told() {
        let mut e = Endings::default();
        let fatal = words("B", 2, 1_000, Level::Fatal);
        assert_eq!(
            look(&mut e, &[words("A", 1, 1_000, Level::Error), fatal.clone()], 2_000),
            ["B at 1000 x1"]
        );
        e.begin();
        assert_eq!((e.looked(), e.waiting.len()), (None, 0));
        assert!(look(&mut e, &[fatal], 3_000).is_empty());
    }
}
