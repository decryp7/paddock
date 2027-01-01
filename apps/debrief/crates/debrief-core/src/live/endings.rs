//! Which programs seem to have ended, from round to round: the decision alone, without a store and without a clock.
//!
//! A fatal event or an exception is followed by its own id, whatever its instance is called by then, so each is told once. What is
//! said of it is [`LastWords::finding`]'s. When that changes, because lines of the same instance come again, the same message says
//! so; nothing is taken back.
//!
//! What can't be seen: a program that is started again within five seconds after an exception looks like one that went on.

use crate::analysis::LastWords;
use crate::batch::EventId;
use crate::model::Level;
use crate::ports::EventView;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Events that are followed at most; the oldest ones go first.
const MAX_FOLLOWED: usize = 10_000;
/// Ends of one instance that one look tells by themselves; the newest ones.
const MAX_TOLD: usize = 3;
/// The fields that hold the number of the process.
const PROCESS_NUMBERS: [&str; 3] = ["ProcessId", "ProcId", "Pid"];

/// Who wrote a line, as far as the log shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Writer {
    ThisProcess,
    /// The number of the other process.
    Another(String),
    NotKnown,
}

/// Whether `line` is of the process that wrote `event`.
pub(super) fn writer(event: &EventView, line: &EventView) -> Writer {
    match (process_number(event), process_number(line)) {
        (Some(own), Some(other)) if own == other => Writer::ThisProcess,
        (Some(_), Some(other)) => Writer::Another(other),
        _ => Writer::NotKnown,
    }
}

fn process_number(event: &EventView) -> Option<String> {
    let is_one = |name: &str| PROCESS_NUMBERS.iter().any(|n| n.eq_ignore_ascii_case(name));
    match event.fields.iter().find(|(name, _)| is_one(name))?.1 {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

/// What a round tells of an event.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Change {
    pub words: LastWords,
    /// It was told before, and its message says more now.
    pub update: bool,
    /// Earlier ends of the same instance in this look, which are not told by themselves.
    pub older: usize,
}

/// What a message said.
#[derive(Debug, Clone, PartialEq)]
struct Told {
    /// The last line; the message of a crash doesn't name it.
    last: Option<i64>,
    again: Option<EventId>,
}

impl Told {
    fn of(words: &LastWords) -> Told {
        Told {
            last: (!words.crashed).then_some(words.last),
            again: words.again.as_ref().map(|a| a.event),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Said {
    Nothing,
    /// The message of a later end counts it.
    Counted,
    Told(Told),
}

#[derive(Debug, Clone, PartialEq)]
struct Followed {
    words: LastWords,
    said: Said,
    /// Earlier ends that its message counts.
    older: usize,
}

#[derive(Debug, Clone, Default)]
pub(super) struct Endings {
    looked: Option<i64>,
    known: BTreeMap<EventId, Followed>,
}

impl Endings {
    /// Live tail begins (again). Only what was told is followed on.
    pub(super) fn begin(&mut self) {
        self.looked = None;
        self.known.retain(|_, f| f.said != Said::Nothing);
    }

    /// The newest event's time at the last look.
    pub(super) fn looked(&self) -> Option<i64> {
        self.looked
    }

    pub(super) fn follows(&self, event: EventId) -> bool {
        self.known.contains_key(&event)
    }

    /// Those after which no line has come yet, and of which `found` holds no news: somebody has to look.
    pub(super) fn unanswered(&self, found: &[LastWords]) -> Vec<LastWords> {
        let found: BTreeSet<EventId> = found.iter().map(|w| w.event).collect();
        let open = self.known.values().map(|f| &f.words).filter(|w| w.again.is_none());
        open.filter(|w| !found.contains(&w.event)).cloned().collect()
    }

    /// Takes in what a look found. An event that is known keeps the longest silence that was seen before it.
    pub(super) fn take(&mut self, found: Vec<LastWords>) {
        for mut words in found {
            let (said, older) = match self.known.get(&words.event) {
                Some(f) => {
                    words.longest_gap = words.longest_gap.max(f.words.longest_gap);
                    (f.said.clone(), f.older)
                }
                None => (Said::Nothing, 0),
            };
            self.known.insert(words.event, Followed { words, said, older });
        }
    }

    /// The events are no longer in the store under this name: nothing can be said of them.
    pub(super) fn forget(&mut self, event: EventId) {
        self.known.remove(&event);
    }

    /// Those that would be told of a silence now. A look sees only the recent lines, so how long they were ever silent before has to
    /// be asked first.
    pub(super) fn falling_silent(&self, answered: i64) -> Vec<LastWords> {
        let new = self.known.values().filter(|f| f.said == Said::Nothing).map(|f| &f.words);
        let by_silence = new.filter(|w| !w.crashed && w.level != Level::Fatal);
        by_silence.filter(|w| w.tells(answered)).cloned().collect()
    }

    /// What is to be told after a look up to the event at `answered`. An event that is older than `keep` milliseconds, and after which
    /// lines came again, is let go: no look finds it any more.
    pub(super) fn judge(&mut self, answered: i64, keep: i64) -> Vec<Change> {
        self.looked = Some(answered);
        let mut changes = Vec::new();
        let mut new: BTreeMap<String, Vec<(i64, EventId)>> = BTreeMap::new();
        for (id, f) in &mut self.known {
            let says = Told::of(&f.words);
            match &f.said {
                Said::Told(told) if *told != says => {
                    f.said = Said::Told(says);
                    changes.push(Change {
                        words: f.words.clone(),
                        update: true,
                        older: f.older,
                    });
                }
                Said::Nothing if f.words.tells(answered) => new.entry(f.words.instance.clone()).or_default().push((f.words.at, *id)),
                _ => {}
            }
        }
        for mut ends in new.into_values() {
            ends.sort_unstable();
            let untold = ends.len().saturating_sub(MAX_TOLD);
            for (n, (_, id)) in ends.iter().enumerate() {
                let Some(f) = self.known.get_mut(id) else { continue };
                // The oldest one that is told speaks for those before it.
                if n < untold {
                    f.said = Said::Counted;
                    continue;
                }
                f.older = if n == untold { untold } else { 0 };
                f.said = Said::Told(Told::of(&f.words));
                changes.push(Change {
                    words: f.words.clone(),
                    update: false,
                    older: f.older,
                });
            }
        }
        changes.sort_by_key(|c| (c.words.at, c.words.event));
        let long_ago = answered.saturating_sub(keep);
        self.known.retain(|_, f| f.words.again.is_none() || f.words.at >= long_ago);
        while self.known.len() > MAX_FOLLOWED {
            let oldest = self.known.iter().min_by_key(|(_, f)| f.words.last).map(|(id, _)| *id);
            oldest.and_then(|id| self.known.remove(&id));
        }
        changes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::analysis::Again;

    fn words(who: &str, event: u64, at: i64, level: Level) -> LastWords {
        LastWords {
            instance: who.into(),
            event: EventId(event),
            at,
            level,
            message: "x".into(),
            last: at,
            crashed: false,
            again: None,
            longest_gap: 0,
            sample_ids: vec![],
        }
    }

    fn again(words: LastWords, since: i64) -> LastWords {
        LastWords {
            again: Some(Again {
                since,
                event: EventId(900 + since as u64),
                process: None,
            }),
            ..words
        }
    }

    /// Each change as the event's number, whether it is an update, and how many older ones.
    fn judge(e: &mut Endings, found: &[LastWords], answered: i64) -> Vec<String> {
        e.take(found.to_vec());
        let told = e.judge(answered, 60_000).into_iter();
        told.map(|c| format!("{}{} +{}", c.words.event, if c.update { " again" } else { "" }, c.older))
            .collect()
    }

    #[test]
    fn who_wrote_a_line_is_known_only_by_two_numbers() {
        let event = |fields: &[(&str, Value)]| EventView {
            id: EventId(0),
            ts: Some(0),
            ts_state: crate::batch::TsState::Parsed,
            level: Level::Error,
            message: "x".into(),
            template: None,
            exception: None,
            fields: fields.iter().map(|(name, v)| (name.to_string(), v.clone())).collect(),
            source: crate::batch::SourceId(0),
            source_name: String::new(),
            line: 0,
            ordinal: 0,
            byte_offset: 0,
            group: "A".into(),
            markers: vec![],
            search_match: None,
        };
        let (seven, eight, none) = (
            event(&[("ProcessId", 7.into())]),
            event(&[("pid", "8".into())]),
            event(&[("Thread", 7.into())]),
        );
        assert_eq!(writer(&seven, &event(&[("ProcId", "7".into())])), Writer::ThisProcess);
        assert_eq!(writer(&seven, &eight), Writer::Another("8".into()));
        for (a, b) in [(&seven, &none), (&none, &eight), (&none, &none)] {
            assert_eq!(writer(a, b), Writer::NotKnown);
        }
    }

    #[test]
    fn one_event_is_told_once_whatever_its_instance_is_called() {
        let mut e = Endings::default();
        let fatal = |who| words(who, 1, 1_000, Level::Fatal);
        assert_eq!(judge(&mut e, &[fatal("WEB01")], 1_000), ["1 +0"]);
        // The key that Debrief finds by itself changed: the same event, another name.
        assert!(judge(&mut e, &[fatal("WEB01 · 10")], 2_000).is_empty());
        assert!(judge(&mut e, &[fatal("WEB01")], 90_000).is_empty());
    }

    #[test]
    fn lines_that_come_again_change_the_message_once() {
        let mut e = Endings::default();
        let error = words("A", 1, 1_000, Level::Error);
        assert!(judge(&mut e, std::slice::from_ref(&error), 5_999).is_empty());
        assert_eq!(judge(&mut e, std::slice::from_ref(&error), 6_000), ["1 +0"]);
        assert!(judge(&mut e, std::slice::from_ref(&error), 9_000).is_empty());
        assert_eq!(judge(&mut e, &[again(error.clone(), 20_000)], 20_000), ["1 again +0"]);
        assert!(judge(&mut e, &[again(error.clone(), 20_000)], 61_000).is_empty());
        // No look finds it any more.
        assert!(judge(&mut e, &[], 61_001).is_empty());
        assert_eq!(e.known.len(), 0);
    }

    #[test]
    fn a_message_never_keeps_a_last_line_that_is_not_the_last() {
        let mut e = Endings::default();
        let fatal = words("A", 1, 1_000, Level::Fatal);
        assert_eq!(judge(&mut e, std::slice::from_ref(&fatal), 1_000), ["1 +0"]);
        let later = LastWords { last: 3_000, ..fatal };
        assert_eq!(judge(&mut e, &[later], 3_000), ["1 again +0"]);
    }

    #[test]
    fn of_many_ends_in_one_look_the_newest_are_told_and_the_others_counted() {
        let mut e = Endings::default();
        let many: Vec<LastWords> = (1..=5).map(|n| words("A", n, n as i64 * 1_000, Level::Fatal)).collect();
        assert_eq!(judge(&mut e, &many, 5_000), ["3 +2", "4 +0", "5 +0"]);
        // Lines come again after all of them: only a message that was told says so.
        let many: Vec<LastWords> = many.into_iter().map(|w| again(w, 20_000)).collect();
        assert_eq!(judge(&mut e, &many, 20_000), ["3 again +2", "4 again +0", "5 again +0"]);
    }

    #[test]
    fn a_longer_silence_seen_before_is_remembered() {
        let mut e = Endings::default();
        let error = words("A", 1, 1_000, Level::Error);
        let long = LastWords {
            longest_gap: 30_000,
            ..error.clone()
        };
        assert!(judge(&mut e, &[long], 2_000).is_empty());
        e.take(vec![error]);
        assert!(e.falling_silent(31_000).is_empty());
        assert_eq!(e.falling_silent(31_001).len(), 1);
        assert!(judge(&mut e, &[], 31_000).is_empty());
    }

    #[test]
    fn a_new_beginning_keeps_only_what_was_told() {
        let mut e = Endings::default();
        judge(
            &mut e,
            &[words("A", 1, 1_000, Level::Error), words("B", 2, 1_000, Level::Fatal)],
            2_000,
        );
        e.begin();
        assert_eq!((e.looked(), e.known.keys().copied().collect::<Vec<_>>()), (None, vec![EventId(2)]));
    }
}
