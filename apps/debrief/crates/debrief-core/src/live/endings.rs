//! Which programs seem to have ended, from round to round: the decision alone, without a store and without a clock.
//!
//! An instance that logged a fatal event or an exception is followed until it writes again or its end is known. Each is in one
//! [`LifeState`], and only a change of it tells something, so no pause is needed. What was told of a silence is taken back when the
//! instance writes again.

use crate::analysis::{LastWords, LifeState, Restart};
use std::collections::BTreeMap;

/// Instances that are followed at most; the ones with the oldest events go first.
const MAX_FOLLOWED: usize = 10_000;

/// What came of an instance after the events that are known of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Later {
    Nothing,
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
    /// It writes again, so what was told no longer holds.
    WritesAgain { instance: String },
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
    pub(super) fn unanswered<'a>(&'a self, found: &'a [LastWords]) -> impl Iterator<Item = &'a LastWords> {
        self.known.values().map(|f| &f.words).filter(|w| !found.iter().any(|n| same(n, w)))
    }

    /// Those that would be called silent now and weren't before, unless this instance was silent for longer already.
    pub(super) fn falling_silent(&self, found: &[LastWords], answered: i64) -> Vec<LastWords> {
        let kept = self.unanswered(found).cloned();
        let all = found.iter().cloned().map(|n| self.with_known_gap(n)).chain(kept);
        all.filter(|w| w.state(0) == LifeState::Alive && w.state(answered - w.last) == LifeState::Silent)
            .filter(|w| {
                !self
                    .known
                    .get(&w.instance)
                    .is_some_and(|f| same(&f.words, w) && f.state == LifeState::Silent)
            })
            .collect()
    }

    fn with_known_gap(&self, mut words: LastWords) -> LastWords {
        if let Some(f) = self.known.get(&words.instance) {
            words.longest_gap = words.longest_gap.max(f.words.longest_gap);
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
                Later::Started(at) => {
                    if let Some(f) = self.known.get_mut(who).filter(|f| f.state != LifeState::Ended) {
                        f.words.restart = Some(Restart {
                            instance: who.clone(),
                            at: *at,
                        });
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
            if writes_again && f.state != LifeState::Alive && !f.words.named {
                changes.push(Change::WritesAgain { instance: who.clone() });
            }
        }
        let mut older: BTreeMap<String, usize> = BTreeMap::new();
        for words in found {
            let words = self.with_known_gap(words);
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
            Change::WritesAgain { instance } => format!("{instance} again"),
        };
        e.judge(found, &later, answered, 60_000).into_iter().map(tell).collect()
    }

    #[test]
    fn only_a_change_of_the_state_is_told() {
        let mut e = Endings::default();
        let error = || vec![words("A", 1_000, Level::Error)];
        assert!(judge(&mut e, error(), &[], 2_000).is_empty());
        assert_eq!(judge(&mut e, error(), &[], 6_000), ["A 1000 +0"]);
        assert!(judge(&mut e, error(), &[], 9_000).is_empty());
        assert!(judge(&mut e, vec![], &[("A", Later::Nothing)], 90_000).is_empty());
        assert_eq!(judge(&mut e, vec![], &[("A", Later::Wrote)], 91_000), ["A again"]);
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
