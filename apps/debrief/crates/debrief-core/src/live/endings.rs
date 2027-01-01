//! Which ends of programs are still to be told, from round to round: the decision alone, without a store and without a clock.
//!
//! An end is told once, and what is said of it stays true whatever comes later ([`LastWords::finding`]); so nothing is followed after
//! that. It is known by what it is ([`End`]) and not by the store's number: a file that is read again in full gives its events new
//! numbers.
//!
//! What is new and how long a program is silent says the clock of its own log ([`Clocks`]).
//!
//! What can't be seen: a program that is started again within five seconds after an exception looks like one that went on. Two
//! programs that write the same message into one log in the same millisecond count as one end. In one log that holds the lines of
//! machines whose clocks are further apart than the recent window, the ends of those that are behind are not seen. Of a log that
//! comes while live tail runs, and whose lines are all older than those that were there when it began, only what comes later is new:
//! it may be an old one that somebody copied.

use super::clocks::{Asked, Clocks};
use crate::analysis::LastWords;
use crate::api::SourceInfo;
use crate::model::Level;
use std::collections::{BTreeMap, BTreeSet};

/// Ends that are remembered at most, settled and waiting each; the oldest ones go first.
const MAX_REMEMBERED: usize = 10_000;

/// What makes an end the same one. The oldest sorts first.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct End {
    /// As it stands in the log, before the person moved the times: so a clock that is set makes no other end.
    written: i64,
    /// The logical log: rolled files of one log share it.
    pub(super) log: Box<str>,
    level: Level,
    message: Box<str>,
}

impl End {
    /// `offset`: how much the person moved the times of its source.
    pub(super) fn of(words: &LastWords, log: &str, offset: i64) -> End {
        End {
            written: words.at.saturating_sub(offset),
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
    /// The time in its log when that was decided.
    pub now: i64,
}

#[derive(Debug, Clone, Default)]
pub(super) struct Endings {
    pub(super) clocks: Clocks,
    /// Told, or known to be none: the program went on.
    settled: BTreeSet<End>,
    /// Not silent for long enough yet.
    waiting: BTreeMap<End, LastWords>,
}

impl Endings {
    /// Live tail begins (again).
    pub(super) fn begin(&mut self, clocks: Clocks) {
        self.clocks = clocks;
        self.waiting.clear();
    }

    /// The clocks go on, and the ends that wait move with the clock of their source. The answer says which logs have something new.
    pub(super) fn go_on(&mut self, sources: &[SourceInfo], reach: i64) -> Asked {
        let (clocks, asked) = self.clocks.go_on(sources, reach);
        self.clocks = clocks;
        for (end, words) in &mut self.waiting {
            let Some(source) = sources.iter().find(|s| s.id == words.source.0) else {
                continue;
            };
            let by = end.written.saturating_add(source.offset_ms).saturating_sub(words.at);
            words.at = words.at.saturating_add(by);
            words.last = words.last.saturating_add(by);
            words.next = words.next.map(|next| next.saturating_add(by));
        }
        asked
    }

    /// Takes in what a look at the new lines of the logs `asked` found. Each keeps the longest silence that was seen before it. One
    /// that the look should have found and didn't is none: the program went on.
    pub(super) fn take(&mut self, asked: &Asked, found: Vec<(End, LastWords)>) {
        let looked_at = |end: &End, at: i64| asked.get(&*end.log).is_some_and(|from| at >= *from);
        let (mut known, others): (BTreeMap<_, _>, BTreeMap<_, _>) =
            std::mem::take(&mut self.waiting).into_iter().partition(|(e, w)| looked_at(e, w.at));
        self.waiting = others;
        for (end, mut words) in found {
            if !looked_at(&end, words.at) || self.settled.contains(&end) {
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
    pub(super) fn falling_silent(&self) -> Vec<(End, LastWords)> {
        let by_silence = self.waiting.iter().filter(|(_, w)| !w.crashed && w.level != Level::Fatal);
        let silent = by_silence.filter(|(e, w)| self.clocks.now(&e.log).is_some_and(|now| w.tells(now)));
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

    /// What is to be told after a look: one for each program and kind.
    pub(super) fn judge(&mut self) -> Vec<Told> {
        let mut told: BTreeMap<(String, bool), Told> = BTreeMap::new();
        for (end, words) in std::mem::take(&mut self.waiting) {
            // A log that is gone has no time, and nothing more comes of its ends.
            let now = self.clocks.now(&end.log);
            let tells = now.filter(|now| words.tells(*now));
            if now.is_some() && tells.is_none() && words.next.is_none() {
                self.waiting.insert(end, words);
                continue;
            }
            self.settled.insert(end);
            let Some(now) = tells else { continue };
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
                    now,
                },
            );
        }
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
    use crate::live::clocks::tests::sources;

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

    fn found(words: &[LastWords]) -> Vec<(End, LastWords)> {
        words.iter().map(|w| (End::of(w, "a.log", 0), w.clone())).collect()
    }

    fn all() -> Asked {
        Asked::from([("a.log".to_string(), 0)])
    }

    /// It is `now` in a.log.
    fn time(e: &mut Endings, now: i64) {
        (e.clocks, _) = e.clocks.go_on(&sources(&[("a.log", 0, now)]), 0);
    }

    /// Each that is told as "program at time xcount". A look reaches a minute back.
    fn look(e: &mut Endings, words: &[LastWords], now: i64) -> Vec<String> {
        time(e, now);
        e.take(&Asked::from([("a.log".to_string(), now - 60_000)]), found(words));
        let told = e.judge().into_iter();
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
            End::of(&w, "a.log", 0)
        };
        let this = other(|_| ());
        assert!(this != other(|w| w.at = 1_001) && this != other(|w| w.level = Level::Error) && this != other(|w| w.message = "y".into()));
        assert!(this != End::of(&words("A", 1, 1_000, Level::Fatal), "b.log", 0));
    }

    #[test]
    fn an_end_stays_the_same_one_when_the_person_sets_the_clock_of_its_log() {
        let hours = 7_200_000;
        let mut e = Endings::default();
        // Told before, and one that waits for its silence.
        let (fatal, error) = (words("A", 1, 1_000, Level::Fatal), words("B", 2, 1_000, Level::Error));
        assert_eq!(look(&mut e, &[fatal.clone(), error], 1_000), ["A at 1000 x1"]);
        let mut moved = sources(&[("a.log", hours, hours + 1_000)]);
        moved[0].offset_ms = hours;
        assert!(e.go_on(&moved, 0).is_empty(), "nothing new to read");
        assert_eq!(
            e.waiting.values().map(|w| (w.at, w.last)).collect::<Vec<_>>(),
            [(hours + 1_000, hours + 1_000)]
        );
        // A look finds the old one again, two hours later.
        let again = LastWords {
            at: hours + 1_000,
            ..fatal
        };
        e.take(&all(), vec![(End::of(&again, "a.log", hours), again)]);
        assert!(e.judge().is_empty());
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
        // Nor when the log goes back to where it was.
        assert!(look(&mut e, &[], 200_000).is_empty());
        assert!(look(&mut e, &[words("A", 1, 1_000, Level::Error)], 50_000).is_empty());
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
        e.take(&all(), found(&[error]));
        time(&mut e, 31_000);
        assert!(e.falling_silent().is_empty());
        time(&mut e, 31_001);
        assert_eq!(e.falling_silent().len(), 1);
        // Also when no look reaches it any more, or only another log has new lines.
        e.take(&Asked::from([("a.log".to_string(), 5_000), ("b.log".to_string(), 0)]), vec![]);
        assert_eq!(e.falling_silent().len(), 1);
    }

    #[test]
    fn the_whole_log_is_asked_once_when_it_says_that_the_program_went_on() {
        let mut e = Endings::default();
        let error = words("A", 1, 1_000, Level::Error);
        e.take(&all(), found(std::slice::from_ref(&error)));
        time(&mut e, 6_000);
        assert_eq!(e.falling_silent().len(), 1);
        for (end, _) in e.falling_silent() {
            e.answer(end, None);
        }
        assert!(e.judge().is_empty());
        e.take(&all(), found(&[error]));
        time(&mut e, 90_000);
        assert!(e.falling_silent().is_empty());
        assert!(e.judge().is_empty());
    }

    #[test]
    fn one_that_the_look_should_have_found_is_none() {
        let mut e = Endings::default();
        assert!(look(&mut e, &[words("A", 1, 1_000, Level::Error)], 2_000).is_empty());
        assert!(look(&mut e, &[], 3_000).is_empty());
        assert!(e.waiting.is_empty());
    }

    #[test]
    fn of_a_log_that_is_gone_nothing_is_told() {
        let mut e = Endings::default();
        assert!(look(&mut e, &[words("A", 1, 1_000, Level::Error)], 2_000).is_empty());
        (e.clocks, _) = e.clocks.go_on(&[], 0);
        assert!(e.falling_silent().is_empty() && e.judge().is_empty() && e.waiting.is_empty());
    }

    #[test]
    fn a_new_beginning_keeps_only_what_was_told() {
        let mut e = Endings::default();
        let fatal = words("B", 2, 1_000, Level::Fatal);
        assert_eq!(
            look(&mut e, &[words("A", 1, 1_000, Level::Error), fatal.clone()], 2_000),
            ["B at 1000 x1"]
        );
        e.begin(Clocks::default());
        assert!(e.waiting.is_empty());
        assert!(look(&mut e, &[fatal], 3_000).is_empty());
    }
}
