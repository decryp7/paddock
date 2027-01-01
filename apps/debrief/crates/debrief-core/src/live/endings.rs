//! Which programs seem to have ended, from round to round: the decision alone, without a store and without a clock.
//!
//! An instance that logged a fatal event or an exception is followed until it writes again or its end is known. Each is in one
//! [`LifeState`], and only a change of it tells something, so no pause is needed. What was told of a silence is taken back when the
//! instance writes again.
//!
//! Two limits: when one instance key stands for several programs, a start of one of them counts for the others; and a log that
//! shows neither a process number nor a start line can't show a new start.

use crate::analysis::anomaly::says_started;
use crate::analysis::{LastWords, LifeState};
use crate::ports::{EventView, StoreResult};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

/// Instances that are followed at most; the ones with the oldest events go first.
const MAX_FOLLOWED: usize = 10_000;
/// What a program writes so soon after the event belongs to its end (ms).
const SAME_END: i64 = 5_000;
/// How long a program that writes again may take until it says that it started (ms).
const STARTING: i64 = 30_000;
/// The fields that hold the number of the process.
const PROCESS_NUMBERS: [&str; 3] = ["ProcessId", "ProcId", "Pid"];

/// What came of an instance after the events that are known of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Later {
    Nothing,
    /// It writes again. Whether it started again shows in the next seconds.
    Unsettled,
    Wrote,
    /// It began again under the same key, at this time.
    Started(i64),
    /// Its events are no longer in the store.
    Gone,
}

/// What a round tells of an instance.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Change {
    Tell {
        words: LastWords,
        /// How long the log went on without a line of it.
        silent: i64,
        /// Earlier ends of it since the last look, which are not told by themselves.
        older: usize,
    },
    /// It writes again, so what was told of this silence no longer holds.
    WritesAgain { words: LastWords },
}

/// What `rows` say of an instance that had these last words. They are its events from that one on, in the order of the log, up to
/// `answered`; `more`: there are others behind them. `is_new` says that no event before the last words had this process number.
pub(super) fn what_came(
    words: &LastWords,
    rows: &[&EventView],
    more: bool,
    answered: i64,
    is_new: impl Fn(&str, &str) -> StoreResult<bool>,
) -> StoreResult<Later> {
    let Some(event) = rows.iter().position(|r| words.are_of(r)) else {
        return Ok(Later::Gone);
    };
    let own = process_number(rows[event]);
    let after = &rows[event + 1..];
    let resumed = after.iter().filter_map(|r| r.ts).find(|ts| ts - words.at > SAME_END);
    let settled = resumed.map_or(i64::MAX, |ts| ts.saturating_add(STARTING));
    for (i, row) in after.iter().enumerate() {
        let Some(at) = row.ts.filter(|ts| *ts <= settled) else { break };
        let other = process_number(row).filter(|n| own.as_ref().is_some_and(|own| own.1 != n.1));
        // Another process beside this one is no successor.
        if other.is_some() && after[i + 1..].iter().any(|r| process_number(r) == own) {
            continue;
        }
        let changed = match &other {
            Some((field, number)) => is_new(field, number)?,
            None => false,
        };
        if changed || says_started(&row.message) {
            return Ok(Later::Started(at));
        }
    }
    Ok(match resumed {
        None if more => Later::Wrote,
        None => Later::Nothing,
        Some(_) if answered <= settled => Later::Unsettled,
        Some(_) => Later::Wrote,
    })
}

/// The field with the number of the process that wrote an event, and the number.
fn process_number(event: &EventView) -> Option<(&str, String)> {
    let is_one = |name: &str| PROCESS_NUMBERS.iter().any(|n| n.eq_ignore_ascii_case(name));
    let (field, value) = event.fields.iter().find(|(name, _)| is_one(name))?;
    let number = match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        _ => return None,
    };
    Some((field, number))
}

#[derive(Debug, Clone, PartialEq)]
struct Followed {
    words: LastWords,
    state: LifeState,
}

#[derive(Debug, Clone, Default)]
pub(super) struct Endings {
    looked: Option<i64>,
    known: BTreeMap<String, Followed>,
}

impl Endings {
    /// Live tail begins (again). Only what was told is followed on.
    pub(super) fn begin(&mut self) {
        self.looked = None;
        self.known.retain(|_, f| f.state != LifeState::Alive);
    }

    /// The newest event's time at the last look.
    pub(super) fn looked(&self) -> Option<i64> {
        self.looked
    }

    /// Those of which `found` holds no news: somebody has to look what came of them.
    pub(super) fn unanswered<'a>(&'a self, found: impl Iterator<Item = &'a LastWords>) -> impl Iterator<Item = &'a LastWords> {
        let found: BTreeSet<(&str, i64)> = found.map(|n| (n.instance.as_str(), n.at)).collect();
        let followed = self.known.values().map(|f| &f.words);
        followed.filter(move |w| !found.contains(&(w.instance.as_str(), w.at)))
    }

    /// Whether nothing is new since these last words were judged.
    pub(super) fn has_judged(&self, words: &LastWords) -> bool {
        let known = self.known.get(&words.instance);
        known.is_some_and(|f| same(&f.words, words) && (f.words.last == words.last || f.state == LifeState::Ended))
    }

    /// Those that would be called silent now and weren't before, unless this instance was silent for longer already.
    pub(super) fn falling_silent(&self, found: &[LastWords], answered: i64) -> Vec<LastWords> {
        let kept = self.unanswered(found.iter()).cloned();
        let all = found.iter().cloned().map(|n| self.with_known(n)).chain(kept);
        all.filter(|w| w.state(0) == LifeState::Alive && w.state(answered - w.last) == LifeState::Silent)
            .filter(|w| {
                !self
                    .known
                    .get(&w.instance)
                    .is_some_and(|f| same(&f.words, w) && f.state == LifeState::Silent)
            })
            .collect()
    }

    /// With what an earlier look found out about the instance.
    fn with_known(&self, mut words: LastWords) -> LastWords {
        if let Some(f) = self.known.get(&words.instance) {
            words.longest_gap = words.longest_gap.max(f.words.longest_gap);
            if same(&f.words, &words) {
                words.restart = words.restart.or(f.words.restart);
            }
        }
        words
    }

    /// Judges a look up to the event at `answered`. `found` are the last words of each instance and its earlier ends, by time; `later`
    /// answers [`Self::unanswered`]. An instance that fell silent more than `keep` milliseconds ago and has ended is let go.
    pub(super) fn judge(&mut self, found: Vec<LastWords>, later: &BTreeMap<String, Later>, answered: i64, keep: i64) -> Vec<Change> {
        let mut changes = Vec::new();
        let looked = self.looked.replace(answered).unwrap_or(i64::MIN);
        for (who, later) in later {
            let writes_again = match later {
                Later::Nothing => continue,
                // News of it is a line of it.
                Later::Unsettled if found.iter().any(|n| n.instance == *who) => true,
                Later::Unsettled => continue,
                Later::Started(at) => {
                    if let Some(f) = self.known.get_mut(who).filter(|f| f.state != LifeState::Ended) {
                        f.words.restart = Some(*at);
                        changes.push(Change::Tell {
                            words: f.words.clone(),
                            silent: 0,
                            older: 0,
                        });
                    }
                    false
                }
                Later::Wrote => true,
                Later::Gone => false,
            };
            let Some(f) = self.known.remove(who) else { continue };
            if writes_again && f.state == LifeState::Silent {
                changes.push(Change::WritesAgain { words: f.words });
            }
        }
        let mut older: BTreeMap<String, usize> = BTreeMap::new();
        for words in found {
            let words = self.with_known(words);
            let held = self.known.get(&words.instance);
            let state = match held {
                Some(f) if same(&f.words, &words) => f.state,
                Some(f) => {
                    if f.words.at > looked {
                        *older.entry(words.instance.clone()).or_default() += 1;
                    }
                    LifeState::Alive
                }
                None => LifeState::Alive,
            };
            self.known.insert(words.instance.clone(), Followed { words, state });
        }
        for (who, f) in &mut self.known {
            if later.get(who) == Some(&Later::Unsettled) && f.words.at <= looked {
                continue;
            }
            let silent = answered.saturating_sub(f.words.last);
            let state = f.words.state(silent);
            if state > f.state {
                f.state = state;
                changes.push(Change::Tell {
                    words: f.words.clone(),
                    silent,
                    older: older.get(who).copied().unwrap_or(0),
                });
            }
        }
        let long_ago = answered.saturating_sub(keep);
        self.known.retain(|_, f| !(f.words.named && f.words.last < long_ago));
        while self.known.len() > MAX_FOLLOWED {
            let oldest = self.known.iter().min_by_key(|(_, f)| f.words.last).map(|(who, _)| who.clone());
            oldest.and_then(|who| self.known.remove(&who));
        }
        changes
    }
}

/// Whether both are about the same event of the same instance.
fn same(a: &LastWords, b: &LastWords) -> bool {
    a.instance == b.instance && a.at == b.at
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Level;

    fn words(who: &str, at: i64, level: Level) -> LastWords {
        LastWords {
            instance: who.into(),
            at,
            level,
            message: "x".into(),
            last: at,
            named: false,
            restart: None,
            longest_gap: 0,
            sample_ids: vec![],
        }
    }

    fn named(who: &str, at: i64) -> LastWords {
        LastWords {
            named: true,
            ..words(who, at, Level::Fatal)
        }
    }

    /// Each change as the instance, its event's time and how many older ones, or "again".
    fn judge(e: &mut Endings, found: Vec<LastWords>, later: &[(&str, Later)], answered: i64) -> Vec<String> {
        let later = later.iter().map(|(who, l)| (who.to_string(), *l)).collect();
        let tell = |c: Change| match c {
            Change::Tell { words, older, .. } => format!("{} {} +{older}", words.instance, words.at),
            Change::WritesAgain { words } => format!("{} {} again", words.instance, words.at),
        };
        e.judge(found, &later, answered, 60_000).into_iter().map(tell).collect()
    }

    fn event(ts: i64, message: &str, number: Option<u32>) -> EventView {
        let fields = number.map(|n| ("ProcessId".to_string(), Value::from(n))).into_iter().collect();
        EventView {
            id: crate::batch::EventId(0),
            ts: Some(ts),
            ts_state: crate::batch::TsState::Parsed,
            level: if message == "x" { Level::Error } else { Level::Information },
            message: message.into(),
            template: None,
            exception: None,
            fields,
            source: crate::batch::SourceId(0),
            source_name: String::new(),
            line: 0,
            ordinal: 0,
            byte_offset: 0,
            group: "A".into(),
            markers: vec![],
            search_match: None,
        }
    }

    #[test]
    fn what_came_after_the_last_words() {
        let start = |ts| (ts, "Application started", None);
        let tick = |ts| (ts, "tick", None);
        type Row = (i64, &'static str, Option<u32>);
        let of = |rows: Vec<Row>, more: bool, answered: i64, is_new: bool| {
            let rows: Vec<EventView> = rows.into_iter().map(|(ts, m, n)| event(ts, m, n)).collect();
            let rows: Vec<&EventView> = rows.iter().collect();
            what_came(&words("A", 1_000, Level::Error), &rows, more, answered, |_, _| Ok(is_new)).unwrap()
        };
        let error = (1_000, "x", None);
        for (rows, answered, expected) in [
            (vec![tick(1_000)], 9_000, Later::Gone),
            (vec![error], 9_000, Later::Nothing),
            (vec![error, tick(6_000)], 90_000, Later::Nothing),
            (vec![error, start(1_500), tick(1_600), tick(7_000)], 90_000, Later::Started(1_500)),
            (vec![error, tick(6_001)], 36_001, Later::Unsettled),
            (vec![error, tick(6_001)], 36_002, Later::Wrote),
            (vec![error, tick(6_001), start(36_001)], 36_001, Later::Started(36_001)),
            (vec![error, tick(6_001), start(36_002)], 90_000, Later::Wrote),
            // However long the silence was.
            (vec![error, start(9_000_000)], 9_000_000, Later::Started(9_000_000)),
        ] {
            assert_eq!(of(rows.clone(), false, answered, true), expected, "{rows:?} {answered}");
        }
        assert_eq!(of(vec![error, tick(2_000)], true, 9_000, true), Later::Wrote, "more than a page");

        let error = (1_000, "x", Some(10));
        let by = |ts, number| (ts, "tick", Some(number));
        assert_eq!(of(vec![error, by(2_000, 11)], false, 9_000, true), Later::Started(2_000));
        assert_eq!(
            of(vec![error, by(2_000, 11)], false, 9_000, false),
            Later::Nothing,
            "it was there before"
        );
        assert_eq!(
            of(vec![error, by(2_000, 11), by(3_000, 10)], false, 9_000, true),
            Later::Nothing,
            "side by side"
        );
        assert_eq!(of(vec![error, by(2_000, 10)], false, 9_000, true), Later::Nothing);
    }

    #[test]
    fn who_writes_again_is_neither_silent_nor_taken_back_until_it_is_settled() {
        let mut e = Endings::default();
        judge(&mut e, vec![words("A", 1_000, Level::Error)], &[], 2_000);
        assert!(judge(&mut e, vec![], &[("A", Later::Unsettled)], 9_000).is_empty());
        assert_eq!(judge(&mut e, vec![], &[("A", Later::Nothing)], 10_000), ["A 1000 +0"]);
        assert!(judge(&mut e, vec![], &[("A", Later::Unsettled)], 20_000).is_empty());
        let next = judge(&mut e, vec![words("A", 21_000, Level::Error)], &[("A", Later::Unsettled)], 21_000);
        assert_eq!(next, ["A 1000 again"]);
    }

    #[test]
    fn only_a_change_of_the_state_is_told() {
        let mut e = Endings::default();
        let error = || vec![words("A", 1_000, Level::Error)];
        assert!(judge(&mut e, error(), &[], 2_000).is_empty());
        assert_eq!(judge(&mut e, error(), &[], 6_000), ["A 1000 +0"]);
        assert!(judge(&mut e, error(), &[], 9_000).is_empty());
        assert!(judge(&mut e, vec![], &[("A", Later::Nothing)], 90_000).is_empty());
        assert_eq!(judge(&mut e, vec![], &[("A", Later::Wrote)], 91_000), ["A 1000 again"]);
        assert_eq!(e.known.len(), 0);
    }

    #[test]
    fn who_was_never_told_or_lost_its_events_is_not_taken_back() {
        for later in [Later::Wrote, Later::Gone] {
            let mut e = Endings::default();
            judge(&mut e, vec![words("A", 1_000, Level::Error)], &[], 2_000);
            assert!(judge(&mut e, vec![], &[("A", later)], 3_000).is_empty(), "{later:?}");
        }
        let mut e = Endings::default();
        judge(&mut e, vec![words("A", 1_000, Level::Fatal)], &[], 2_000);
        assert!(judge(&mut e, vec![], &[("A", Later::Gone)], 3_000).is_empty());
        judge(&mut e, vec![named("B", 4_000)], &[], 4_000);
        assert!(
            judge(&mut e, vec![], &[("B", Later::Wrote)], 5_000).is_empty(),
            "its log named the end"
        );
    }

    #[test]
    fn a_new_start_makes_a_silence_a_crash_once() {
        let mut e = Endings::default();
        assert_eq!(judge(&mut e, vec![words("A", 1_000, Level::Error)], &[], 9_000), ["A 1000 +0"]);
        assert_eq!(judge(&mut e, vec![], &[("A", Later::Started(10_000))], 10_000), ["A 1000 +0"]);
        assert!(judge(&mut e, vec![], &[], 20_000).is_empty());
    }

    #[test]
    fn earlier_ends_since_the_last_look_are_counted() {
        let mut e = Endings::default();
        judge(&mut e, vec![named("A", 1_000)], &[], 1_500);
        let found = vec![named("A", 1_000), named("A", 2_000), named("A", 3_000)];
        assert_eq!(judge(&mut e, found, &[], 3_000), ["A 3000 +1"]);
    }

    #[test]
    fn a_longer_silence_seen_before_is_remembered() {
        let mut e = Endings::default();
        let long = LastWords {
            longest_gap: 30_000,
            ..words("A", 1_000, Level::Error)
        };
        assert!(judge(&mut e, vec![long], &[], 2_000).is_empty());
        let short = vec![words("A", 1_000, Level::Error)];
        assert!(e.falling_silent(&short, 31_000).is_empty());
        assert_eq!(e.falling_silent(&short, 31_001).len(), 1);
        assert!(judge(&mut e, short, &[], 31_000).is_empty());
    }

    #[test]
    fn a_new_beginning_keeps_only_what_was_told() {
        let mut e = Endings::default();
        judge(
            &mut e,
            vec![words("A", 1_000, Level::Error), words("B", 1_000, Level::Fatal)],
            &[],
            2_000,
        );
        e.begin();
        assert_eq!(
            (e.looked(), e.known.keys().cloned().collect::<Vec<_>>()),
            (None, vec!["B".to_string()])
        );
    }
}
