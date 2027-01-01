//! Which ends of programs are still to be told, from round to round: the decision alone, without a store and without a clock.
//!
//! An end is told once, and what is said of it stays true whatever comes later ([`LastWords::finding`]); so nothing is followed after
//! that. It is known by what it is ([`End`]) and not by the store's number: a file that is read again in full gives its events new
//! numbers.
//!
//! How long a program has been silent is counted from the moment at which its last line arrived ([`Arrivals`]), in whatever log: many
//! write their errors into a log of their own and go on in another. It has to be longer than it ever was before, as its log says and
//! as live tail saw it. When lines of both sides of a silence arrive in one go, the log alone says how long it was.
//!
//! What can't be seen: a program that is started again within five seconds after an exception looks like one that went on. Of one
//! that writes seldom into another log, nobody knows that in the first minutes of live tail, and it can be told too early. Two
//! programs that write the same message into one log in the same millisecond count as one end. In one log that holds the lines of
//! machines whose clocks are further apart than the recent window, the ends of those that are behind are not seen. Of a log that
//! comes while live tail runs, and whose lines are all older than those that were there when it began, only what comes later is new:
//! it may be an old one that somebody copied.

use super::arrivals::{Arrivals, Asked, Logs};
use crate::analysis::{LastWords, MIN_SILENCE, SAME_END};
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
}

/// An end that may still prove to be none.
#[derive(Debug, Clone)]
struct Waiting {
    words: LastWords,
    /// When the last line that belongs to it arrived.
    since: i64,
}

/// What became of the program after an end.
enum After {
    /// A line came too late to belong to the end.
    WentOn,
    SilentFor(i64),
}

impl Waiting {
    fn after(&self, arrivals: &Arrivals, now: i64) -> After {
        let heard = arrivals.at(&self.words.instance).unwrap_or(self.since);
        if heard >= self.since.saturating_add(SAME_END) {
            return After::WentOn;
        }
        After::SilentFor(now - heard.max(self.since).max(arrivals.awake()))
    }

    /// Whether it is to be told now.
    fn tells(&self, arrivals: &Arrivals, now: i64) -> bool {
        let w = &self.words;
        if w.crashed || w.level == Level::Fatal || w.next.is_some() {
            return w.tells(w.last);
        }
        let ever = MIN_SILENCE
            .max(w.longest_gap.saturating_add(1))
            .max(arrivals.pause(&w.instance) + 1);
        matches!(self.after(arrivals, now), After::SilentFor(quiet) if quiet >= ever)
    }

    /// Whether nothing is to come of it any more.
    fn is_none(&self, arrivals: &Arrivals, now: i64) -> bool {
        self.words.next.is_some() || matches!(self.after(arrivals, now), After::WentOn)
    }
}

#[derive(Debug, Clone, Default)]
pub(super) struct Endings {
    pub(super) logs: Logs,
    /// Told, or known to be none: the program went on.
    settled: BTreeSet<End>,
    /// Not silent for long enough yet.
    waiting: BTreeMap<End, Waiting>,
}

impl Endings {
    /// Live tail begins (again).
    pub(super) fn begin(&mut self, logs: Logs) {
        self.logs = logs;
        self.waiting.clear();
    }

    /// Whether an end still waits for its silence.
    pub(super) fn waits(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// The logs go on, and the ends that wait move with the clock of their source. The answer says which logs have something new.
    pub(super) fn go_on(&mut self, sources: &[SourceInfo], reach: i64) -> Asked {
        let (logs, asked) = self.logs.go_on(sources, reach);
        self.logs = logs;
        for (end, Waiting { words, .. }) in &mut self.waiting {
            let Some(source) = sources.iter().find(|s| s.id == words.source.0) else {
                continue;
            };
            let by = end.written.saturating_add(source.offset_ms).saturating_sub(words.at);
            words.at = words.at.saturating_add(by);
            words.last = words.last.saturating_add(by);
            words.next = words.next.map(|next| next.saturating_add(by));
        }
        self.logs.after_begin(asked)
    }

    /// Takes in what a look at the new lines of the logs `asked` found. Each keeps the longest silence that was seen before it. One
    /// that the look should have found and didn't is none: the program went on.
    pub(super) fn take(&mut self, now: i64, asked: &Asked, found: Vec<(End, LastWords)>) {
        let looked_at = |end: &End, at: i64| asked.get(&*end.log).is_some_and(|from| at >= *from);
        let (mut known, others): (BTreeMap<_, _>, BTreeMap<_, _>) = std::mem::take(&mut self.waiting)
            .into_iter()
            .partition(|(e, w)| looked_at(e, w.words.at));
        self.waiting = others;
        for (end, mut words) in found {
            if !looked_at(&end, words.at) || self.settled.contains(&end) {
                continue;
            }
            let mut since = now;
            if let Some(before) = known.remove(&end) {
                words.longest_gap = words.longest_gap.max(before.words.longest_gap);
                if words.last <= before.words.last {
                    since = before.since;
                }
            }
            self.waiting.insert(end, Waiting { words, since });
        }
    }

    /// Those that would be told of a silence now. A look sees only the recent lines, so the whole log of each has to be asked
    /// first, and [`Self::answer`] takes what it says.
    pub(super) fn falling_silent(&self, arrivals: &Arrivals, now: i64) -> Vec<(End, LastWords)> {
        let by_silence = |w: &Waiting| !w.words.crashed && w.words.level != Level::Fatal;
        let silent = self
            .waiting
            .iter()
            .filter(|(e, w)| by_silence(w) && self.logs.holds(&e.log) && w.tells(arrivals, now));
        silent.map(|(end, w)| (end.clone(), w.words.clone())).collect()
    }

    /// What the whole log says of an end. `None`: it isn't there, because the program went on.
    pub(super) fn answer(&mut self, end: End, words: Option<LastWords>) {
        match (words, self.waiting.get_mut(&end)) {
            (Some(words), Some(waiting)) => waiting.words = words,
            _ => {
                self.waiting.remove(&end);
                self.settled.insert(end);
            }
        }
    }

    /// What is to be told after a look: one for each program and kind.
    pub(super) fn judge(&mut self, arrivals: &Arrivals, now: i64) -> Vec<Told> {
        let mut told: BTreeMap<(String, bool), Told> = BTreeMap::new();
        for (end, waiting) in std::mem::take(&mut self.waiting) {
            // Of a log that is gone nothing more comes.
            let gone = !self.logs.holds(&end.log);
            let tells = !gone && waiting.tells(arrivals, now);
            if !gone && !tells && !waiting.is_none(arrivals, now) {
                self.waiting.insert(end, waiting);
                continue;
            }
            self.settled.insert(end);
            if !tells {
                continue;
            }
            let words = waiting.words;
            let key = (words.instance.clone(), words.crashed);
            // In the order of time: a later one replaces the one before.
            let (first, count) = match told.get(&key) {
                Some(before) => (before.first, before.count.saturating_add(1)),
                None => (words.at, 1),
            };
            let newest = words;
            told.insert(key, Told { newest, first, count });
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
    use crate::live::arrivals::tests::sources;
    use crate::live::arrivals::{Answer, Lines};
    use crate::live::Moment;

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

    /// What arrived by `now`, when that is when the newest lines of these programs did.
    fn heard(who: &[&str], now: i64) -> Arrivals {
        let of = sources(&[("a.log", 0, 1)]);
        let moment = |steady| Moment { steady, wall: steady };
        let mut arrivals = Arrivals::begin(&of, moment(now));
        let lines = |who: &&str| Lines {
            who: (*who).into(),
            last: 2,
            total: 1,
        };
        let answer = Answer {
            log: "a.log".into(),
            programs: who.iter().map(lines).collect(),
            left_out: 0,
        };
        let logs = arrivals.logs.clone();
        arrivals.take(moment(now), &[], logs, vec![answer]);
        arrivals
    }

    /// Nobody was heard of but in the ends themselves.
    fn nobody() -> Arrivals {
        Arrivals::default()
    }

    /// Each that is told as "program at time xcount". The newest line in a.log is from `now`, and arrives then. A look reaches a minute
    /// back.
    fn look(e: &mut Endings, words: &[LastWords], now: i64) -> Vec<String> {
        e.go_on(&sources(&[("a.log", 0, now)]), 0);
        e.take(now, &Asked::from([("a.log".to_string(), now - 60_000)]), found(words));
        let told = e.judge(&nobody(), now).into_iter();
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
            e.waiting.values().map(|w| (w.words.at, w.words.last)).collect::<Vec<_>>(),
            [(hours + 1_000, hours + 1_000)]
        );
        // A look finds the old one again, two hours later.
        let again = LastWords {
            at: hours + 1_000,
            ..fatal
        };
        e.take(1_000, &all(), vec![(End::of(&again, "a.log", hours), again)]);
        assert!(e.judge(&nobody(), 1_000).is_empty());
    }

    #[test]
    fn what_was_told_is_never_told_again_or_changed() {
        let mut e = Endings::default();
        let error = words("A", 1, 1_000, Level::Error);
        for now in [1_000, 5_999] {
            assert!(look(&mut e, std::slice::from_ref(&error), now).is_empty());
        }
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
        e.take(3_000, &all(), found(&[error]));
        assert!(e.falling_silent(&nobody(), 32_000).is_empty());
        assert_eq!(
            e.falling_silent(&nobody(), 32_001).len(),
            1,
            "from the moment at which its last line arrived"
        );
        // Also when no look reaches it any more, or only another log has new lines.
        e.take(
            33_000,
            &Asked::from([("a.log".to_string(), 5_000), ("b.log".to_string(), 0)]),
            vec![],
        );
        assert_eq!(e.falling_silent(&nobody(), 33_000).len(), 1);
    }

    #[test]
    fn the_whole_log_is_asked_once_when_it_says_that_the_program_went_on() {
        let mut e = Endings::default();
        let error = words("A", 1, 1_000, Level::Error);
        e.go_on(&sources(&[("a.log", 0, 1_000)]), 0);
        e.take(1_000, &all(), found(std::slice::from_ref(&error)));
        let silent = e.falling_silent(&nobody(), 6_000);
        assert_eq!(silent.len(), 1);
        for (end, _) in silent {
            e.answer(end, None);
        }
        assert!(e.judge(&nobody(), 6_000).is_empty());
        e.take(7_000, &all(), found(&[error]));
        assert!(e.falling_silent(&nobody(), 90_000).is_empty());
        assert!(e.judge(&nobody(), 90_000).is_empty());
    }

    /// The program writes its errors into a.log. When its newest line in any log arrived, and when somebody looks.
    #[test]
    fn a_program_that_goes_on_in_another_log_did_not_end() {
        let error = words("A", 1, 1_000, Level::Error);
        for (name, line, look_at, silent, waits) in [
            ("nothing came", None, 5_999, 0, true),
            ("nothing came for five seconds", None, 6_000, 1, false),
            ("a line belongs to the same end", Some(4_000), 8_000, 0, true),
            ("and then none came", Some(4_000), 9_000, 1, false),
            ("it went on", Some(6_000), 90_000, 0, false),
        ] {
            let mut e = Endings::default();
            e.go_on(&sources(&[("a.log", 0, 1_000)]), 0);
            e.take(1_000, &all(), found(std::slice::from_ref(&error)));
            let arrivals = line.map_or_else(nobody, |at| heard(&["A"], at));
            assert_eq!(e.judge(&arrivals, look_at).len(), silent, "{name}");
            assert_eq!(e.waits(), waits, "{name}");
        }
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
        e.go_on(&[], 0);
        assert!(e.falling_silent(&nobody(), 90_000).is_empty());
        assert!(e.judge(&nobody(), 90_000).is_empty() && !e.waits());
    }

    #[test]
    fn a_new_beginning_keeps_only_what_was_told() {
        let mut e = Endings::default();
        let fatal = words("B", 2, 1_000, Level::Fatal);
        assert_eq!(
            look(&mut e, &[words("A", 1, 1_000, Level::Error), fatal.clone()], 2_000),
            ["B at 1000 x1"]
        );
        e.begin(Logs::default());
        assert!(e.waiting.is_empty());
        assert!(look(&mut e, &[fatal], 3_000).is_empty());
    }
}
