//! What a live alarm tells in a round, and up to when it has looked: the decision alone, without a store and without a clock.
//!
//! Each alert rule, the silence alarm and the detectors have a [`Watch`] of their own. A round asks the watch which time to look
//! at, looks there, and gives it what it [`Look`] saw. From that come four promises:
//!
//! - **No time is left out without a word.** A round that could not look is made up for by the next one. What is too much to make
//!   up for is named. A time without events has been looked at, and nobody missed anything in it.
//! - **Nothing is told twice.** A finding counts by the time of its event, not by the round that saw it.
//! - **The newest is told,** and how many came before it. A pause counts from the event that was told, and holds back only the
//!   same kind of the same instance (or rule).
//! - **What nobody sees in time counts later:** a crash, for example, is one only once its instance has been silent for a while.

use crate::time_span::TimeSpan;
use crate::workspace::NotJudged;
use std::collections::BTreeMap;

/// Windows that are looked at one after the other to make up for lost time; each holds half of the one before.
const MAX_WINDOWS: usize = 20;
/// Instances remembered by a watch before the oldest half goes.
const MAX_MARKS: usize = 10_000;

/// Something an alarm found.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Finding<T> {
    /// Its kind, and the instance. Each has a pause of its own.
    pub kind: &'static str,
    pub who: Option<String>,
    /// The time of its event.
    pub at: i64,
    /// From its first event to its last. Two findings with a time in common are one.
    pub span: TimeSpan,
    /// It can be seen only some time after its event, so it can be new though it is older than the last look.
    pub late: bool,
    /// For so long after the last alert of this kind for this instance nothing more is told.
    pub pause: i64,
    /// Each of them is an event of its own, so one that the pause holds back still counts in the message of the one before.
    pub counts_on: bool,
    pub muted: bool,
    pub what: T,
}

/// One look at the events.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Look<T> {
    /// The store gave no answer, and why.
    CouldNot(String),
    Saw {
        findings: Vec<Finding<T>>,
        /// The part that nobody could look at.
        unread: Option<TimeSpan>,
    },
}

impl<T> Look<T> {
    pub(super) fn saw(findings: Vec<Finding<T>>) -> Look<T> {
        Look::Saw { findings, unread: None }
    }
}

/// What a round tells.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Verdict<T> {
    /// Each with the number of older ones that are not told by themselves.
    pub tell: Vec<(T, usize)>,
    /// What a pause holds back and that counts on.
    pub count_on: Vec<T>,
    pub not_judged: Vec<NotJudged>,
}

/// Which time a round looks at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Reach {
    /// The newest window, and before it those since the last look, the newest first.
    pub windows: Vec<TimeSpan>,
    /// What lies before them and nobody has looked at.
    pub beyond: Option<TimeSpan>,
}

/// What a watch knows of one kind and instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Mark {
    /// The newest event that was judged, told or not.
    seen: i64,
    /// The event of the last alert.
    told: Option<i64>,
}

/// An alarm's memory from round to round.
#[derive(Debug, Clone)]
pub(super) struct Watch {
    /// How the alarm is called in [`NotJudged`].
    name: String,
    looked: i64,
    /// Rounds in a row that could not look.
    without: u32,
    marks: BTreeMap<(&'static str, Option<String>), Mark>,
}

impl Watch {
    /// An alarm that has looked at everything up to `looked`.
    pub(super) fn new(name: impl Into<String>, looked: i64) -> Watch {
        Watch {
            name: name.into(),
            looked,
            without: 0,
            marks: BTreeMap::new(),
        }
    }

    /// It begins again at `looked`. What was told before stays told.
    pub(super) fn begin(&mut self, looked: i64) {
        (self.looked, self.without) = (looked, 0);
    }

    pub(super) fn rename(&mut self, name: String) {
        self.name = name;
    }

    /// Up to when it has looked.
    pub(super) fn looked(&self) -> i64 {
        self.looked
    }

    /// Whether the last round could not look, so that the next one has to, though nothing new came.
    pub(super) fn owes(&self) -> bool {
        self.without > 0
    }

    /// Which time an alarm that judges windows of this length has to look at now.
    pub(super) fn reach(&self, now: i64, window: i64) -> Reach {
        let ending = |end: i64| TimeSpan::holding(end.saturating_sub(window), end);
        let mut windows = vec![ending(now)];
        let mut begin = windows[0].from();
        while begin > self.looked && windows.len() < MAX_WINDOWS {
            let next = ending(now.saturating_sub((window / 2).max(1).saturating_mul(windows.len() as i64)));
            begin = next.from();
            windows.push(next);
        }
        let beyond = TimeSpan::including(self.looked.saturating_add(1), begin.saturating_sub(1)).ok();
        Reach { windows, beyond }
    }

    /// Judges a look up to `now`. A mark is kept for `keep` milliseconds: the longest pause, and as far back as an alarm can find its
    /// event again.
    pub(super) fn judge<T>(&mut self, now: i64, keep: i64, look: Look<T>) -> Verdict<T> {
        let mut verdict = Verdict {
            tell: Vec::new(),
            count_on: Vec::new(),
            not_judged: Vec::new(),
        };
        let (findings, unread) = match look {
            Look::CouldNot(why) => {
                self.without = self.without.saturating_add(1);
                if self.without == 1 {
                    let what = self.name.clone();
                    verdict.not_judged.push(NotJudged::Began { what, why });
                }
                return verdict;
            }
            Look::Saw { findings, unread } => (findings, unread),
        };
        if self.owes() {
            let (what, rounds) = (self.name.clone(), std::mem::take(&mut self.without));
            verdict.not_judged.push(NotJudged::Ended { what, rounds });
        }
        if let Some(span) = unread {
            let what = self.name.clone();
            verdict.not_judged.push(NotJudged::Lost { what, span });
        }
        if now < self.looked {
            // The newest events went away (a file was removed): what comes now is new, whatever was told of those. Nobody knows when the
            // events that are left were last looked at, so all that an alarm can find again counts.
            self.marks.retain(|_, m| m.seen <= now);
            self.looked = now.saturating_sub(keep);
        }
        let mut groups: BTreeMap<(&'static str, Option<String>), Vec<Finding<T>>> = BTreeMap::new();
        for f in findings {
            groups.entry((f.kind, f.who.clone())).or_default().push(f);
        }
        for (key, mut found) in groups {
            let mark = self.marks.get(&key).copied();
            found.retain(|f| mark.is_none_or(|m| f.at > m.seen) && (f.late || f.at >= self.looked));
            found.sort_by_key(|f| std::cmp::Reverse(f.at));
            let mut found = found.into_iter();
            let Some(newest) = found.next() else { continue };
            let (mut older, mut last) = (0, newest.span);
            for f in found {
                if !f.span.overlaps(last) {
                    (older, last) = (older + 1, f.span);
                }
            }
            let told = mark.and_then(|m| m.told);
            let paused = told.is_some_and(|t| newest.at.saturating_sub(t) < newest.pause);
            let tell = !newest.muted && !paused;
            let told = if tell { Some(newest.at) } else { told };
            self.marks.insert(key, Mark { seen: newest.at, told });
            if tell {
                verdict.tell.push((newest.what, older));
            } else if newest.counts_on && !newest.muted {
                verdict.count_on.push(newest.what);
            }
        }
        self.looked = now;
        self.forget(now.saturating_sub(keep));
        verdict
    }

    /// Lets go of the marks from before `before`, and of the oldest half when there are too many.
    fn forget(&mut self, before: i64) {
        self.marks.retain(|_, m| m.seen >= before);
        if self.marks.len() > MAX_MARKS {
            let mut times: Vec<i64> = self.marks.values().map(|m| m.seen).collect();
            times.sort_unstable();
            let middle = times[times.len() / 2];
            self.marks.retain(|_, m| m.seen > middle);
        }
    }
}

/// Each time at which `threshold` events came within `window`, the newest first: how many, and from when to when. They have no
/// event in common. `newest_first` are the times of the events.
pub(super) fn reached(newest_first: &[i64], threshold: usize, window: i64) -> Vec<(usize, TimeSpan)> {
    let (mut found, mut newest, mut oldest) = (Vec::new(), 0, 0);
    while let Some(&end) = newest_first.get(newest) {
        oldest = oldest.max(newest);
        while newest_first.get(oldest).is_some_and(|ts| *ts >= end.saturating_sub(window)) {
            oldest += 1;
        }
        if oldest - newest >= threshold.max(1) {
            found.push((oldest - newest, TimeSpan::holding(newest_first[oldest - 1], end)));
            newest = oldest;
        } else {
            newest += 1;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    const COOLDOWN: i64 = 100;
    const WINDOW: i64 = 50;

    fn finding(at: i64, late: bool, muted: bool) -> Finding<i64> {
        Finding {
            kind: "crash",
            who: Some("WEB01".into()),
            at,
            span: TimeSpan::holding(at, at),
            late,
            pause: COOLDOWN,
            counts_on: false,
            muted,
            what: at,
        }
    }

    /// What happens in a round.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Round {
        /// An event just before the end of the round.
        Events,
        Empty,
        CouldNot,
        /// The rule was written in this round, or changed. There is an event of hours ago.
        New,
        /// An event, while the alarm is muted.
        Muted,
        /// A program died in the round before, and only now this can be seen.
        Late,
    }
    use Round::*;

    /// What a round told, by the time of the event, and what it said about itself.
    fn run(w: &mut Watch, round: Round, now: i64) -> (Vec<i64>, Vec<&'static str>) {
        if round == New {
            *w = Watch::new("the rule", now);
        }
        // As a session does it: only what lies in the time that the watch asks for is found.
        let from = w.reach(now, WINDOW).windows.last().unwrap().from();
        let events: Vec<Finding<i64>> = match round {
            Events => vec![finding(now - 1, false, false)],
            Muted => vec![finding(now - 1, false, true)],
            Late => vec![finding(now - 11, true, false)],
            New => vec![finding(now - 9_000, false, false)],
            Empty | CouldNot => vec![],
        };
        let look = match round {
            CouldNot => Look::CouldNot("busy".into()),
            _ => Look::saw(events.into_iter().filter(|f| f.at >= from).collect()),
        };
        let v = w.judge(now, COOLDOWN, look);
        let said = v.not_judged.iter().map(|n| match n {
            NotJudged::Began { .. } => "began",
            NotJudged::Ended { .. } => "ended",
            NotJudged::Lost { .. } => "lost",
        });
        (v.tell.into_iter().map(|(at, _)| at).collect(), said.collect())
    }

    /// The second round, what it tells, and what it says about itself.
    type Second = (Round, &'static [i64], &'static [&'static str]);

    /// Every order of two rounds, at 1,010 and 1,020. The pause is longer than the time between them.
    #[test]
    fn every_order_of_two_rounds() {
        // The event of the second round: 1,019; the one that is seen late: 1,009, in the first round 999.
        let none: &'static [i64] = &[];
        #[rustfmt::skip]
        let table: [(Round, &[Second]); 6] = [
            (Events, &[
                (Events, none, &[]), (Empty, none, &[]), (CouldNot, none, &["began"]), (New, none, &[]), (Muted, none, &[]),
                (Late, none, &[]),
            ]),
            (Empty, &[
                (Events, &[1_019], &[]), (Empty, none, &[]), (CouldNot, none, &["began"]), (New, none, &[]), (Muted, none, &[]),
                (Late, &[1_009], &[]),
            ]),
            (CouldNot, &[
                (Events, &[1_019], &["ended"]), (Empty, none, &["ended"]), (CouldNot, none, &[]), (New, none, &[]),
                (Muted, none, &["ended"]), (Late, &[1_009], &["ended"]),
            ]),
            (New, &[
                (Events, &[1_019], &[]), (Empty, none, &[]), (CouldNot, none, &["began"]), (New, none, &[]), (Muted, none, &[]),
                (Late, &[1_009], &[]),
            ]),
            (Muted, &[
                (Events, &[1_019], &[]), (Empty, none, &[]), (CouldNot, none, &["began"]), (New, none, &[]), (Muted, none, &[]),
                (Late, none, &[]),
            ]),
            (Late, &[
                (Events, none, &[]), (Empty, none, &[]), (CouldNot, none, &["began"]), (New, none, &[]), (Muted, none, &[]),
                (Late, none, &[]),
            ]),
        ];
        let mut pairs = 0;
        for (first, seconds) in table {
            for (second, told, said) in seconds {
                let mut w = Watch::new("the rule", 1_000);
                run(&mut w, first, 1_010);
                let got = run(&mut w, *second, 1_020);
                assert_eq!((got.0.as_slice(), got.1.as_slice()), (*told, *said), "{first:?}, then {second:?}");
                pairs += 1;
            }
        }
        assert_eq!(pairs, 36);
    }

    #[test]
    fn what_a_round_without_an_answer_missed_is_told_by_the_next_one() {
        let mut w = Watch::new("the rule", 1_000);
        w.judge::<i64>(1_010, COOLDOWN, Look::CouldNot("busy".into()));
        assert_eq!((w.looked(), w.owes()), (1_000, true));
        let v = w.judge(1_020, COOLDOWN, Look::saw(vec![finding(1_005, false, false)]));
        assert_eq!(v.tell, [(1_005, 0)]);
        assert_eq!((w.looked(), w.owes()), (1_020, false));
        // The same event again, in the next round's window.
        assert!(w
            .judge(1_030, COOLDOWN, Look::saw(vec![finding(1_005, false, false)]))
            .tell
            .is_empty());
    }

    #[test]
    fn the_newest_is_told_with_the_number_of_older_ones_and_the_pause_counts_from_its_event() {
        let mut w = Watch::new("the rule", 1_000);
        let all = [1_300, 1_100, 1_500].map(|at| finding(at, false, false)).to_vec();
        assert_eq!(w.judge(1_600, 1_000, Look::saw(all)).tell, [(1_500, 2)]);
        // 99 after the event that was told, and then 100 after it, though less than that after the round.
        assert!(w.judge(1_620, 1_000, Look::saw(vec![finding(1_599, true, false)])).tell.is_empty());
        assert_eq!(
            w.judge(1_640, 1_000, Look::saw(vec![finding(1_600, true, false)])).tell,
            [(1_600, 0)]
        );
    }

    #[test]
    fn a_finding_brings_its_own_pause() {
        let mut w = Watch::new("the live detectors", 1_000);
        let crash = |at| Finding {
            pause: 5,
            ..finding(at, true, false)
        };
        assert_eq!(w.judge(1_010, COOLDOWN, Look::saw(vec![crash(1_001)])).tell.len(), 1);
        assert!(w.judge(1_020, COOLDOWN, Look::saw(vec![crash(1_005)])).tell.is_empty());
        assert_eq!(w.judge(1_030, COOLDOWN, Look::saw(vec![crash(1_006)])).tell, [(1_006, 0)]);
    }

    /// 2382: F fell silent, came again and died within the pause.
    #[test]
    fn what_counts_on_is_not_lost_in_a_pause() {
        let mut w = Watch::new("silence", 1_000);
        let silence = |at, muted| Finding {
            counts_on: true,
            ..finding(at, true, muted)
        };
        let round = |w: &mut Watch, at, muted| {
            let v = w.judge(at, 1_000, Look::saw(vec![silence(at, muted)]));
            (v.tell.len(), v.count_on)
        };
        assert_eq!(round(&mut w, 1_010, false), (1, vec![]));
        assert_eq!(round(&mut w, 1_050, false), (0, vec![1_050]));
        assert_eq!(round(&mut w, 1_060, true), (0, vec![]), "muted");
        assert_eq!(
            round(&mut w, 1_110, false),
            (1, vec![]),
            "the pause counts from the one that was told"
        );
    }

    #[test]
    fn a_pause_holds_back_only_the_same_kind_of_the_same_instance() {
        let mut w = Watch::new("the live detectors", 1_000);
        let other = |kind, who: &str, at| Finding {
            kind,
            who: Some(who.into()),
            ..finding(at, false, false)
        };
        assert_eq!(
            w.judge(1_010, COOLDOWN, Look::saw(vec![finding(1_005, false, false)])).tell.len(),
            1
        );
        let next = vec![
            finding(1_015, false, false),
            other("errorSpike", "WEB01", 1_016),
            other("crash", "WEB02", 1_017),
        ];
        assert_eq!(w.judge(1_020, COOLDOWN, Look::saw(next)).tell, [(1_017, 0), (1_016, 0)]);
    }

    #[test]
    fn windows_side_by_side_that_show_the_same_thing_count_it_once() {
        let mut w = Watch::new("the live detectors", 1_000);
        let long = |from, to| Finding {
            span: TimeSpan::holding(from, to),
            ..finding(to, false, false)
        };
        let v = w.judge(
            1_300,
            400,
            Look::saw(vec![long(1_100, 1_200), long(1_150, 1_250), long(1_010, 1_020)]),
        );
        assert_eq!(v.tell, [(1_250, 1)]);
    }

    #[test]
    fn a_log_that_got_shorter_is_new_again() {
        let mut w = Watch::new("the rule", 1_000);
        assert_eq!(w.judge(1_500, 2_000, Look::saw(vec![finding(1_450, false, false)])).tell.len(), 1);
        assert_eq!(w.judge(100, 2_000, Look::saw(vec![finding(90, true, false)])).tell, [(90, 0)]);
    }

    #[test]
    fn a_round_looks_at_the_time_since_the_last_one_and_names_what_lies_beyond() {
        let w = Watch::new("the live detectors", 1_000);
        let reach = |now| {
            let r = w.reach(now, WINDOW);
            (r.windows.len(), r.windows.last().unwrap().from(), r.beyond)
        };
        assert_eq!(reach(1_010), (1, 960, None));
        assert_eq!(reach(1_050), (1, 1_000, None), "the window joins the last look");
        assert_eq!(reach(1_051), (2, 976, None), "the edge of one stands in the middle of another");
        assert_eq!(reach(1_525), (20, 1_000, None));
        assert_eq!(reach(2_000), (20, 1_475, Some(TimeSpan::including(1_001, 1_474).unwrap())));
        assert_eq!(reach(900), (1, 850, None), "the log got shorter");
    }

    #[test]
    fn the_number_of_instances_remembered_is_bounded() {
        let mut w = Watch::new("instances that fall silent", 0);
        let many = (0..=MAX_MARKS as i64).map(|i| Finding {
            who: Some(format!("M{i}")),
            ..finding(i, true, false)
        });
        assert_eq!(w.judge(20_000, 100_000, Look::saw(many.collect())).tell.len(), MAX_MARKS + 1);
        assert!(w.marks.len() <= MAX_MARKS / 2 + 1, "{}", w.marks.len());
        assert!(w.marks.contains_key(&("crash", Some(format!("M{MAX_MARKS}")))));
        w.judge::<i64>(500_000, 100, Look::saw(vec![]));
        assert!(w.marks.is_empty(), "nothing can find them again");
    }

    #[test]
    fn events_of_two_windows_are_not_added_up_and_none_counts_twice() {
        assert_eq!(reached(&[120, 110, 108, 101], 3, 10), [(3, TimeSpan::holding(101, 110))]);
        assert_eq!(reached(&[120, 109, 98, 87], 3, 10), [], "three events, never within one window");
        let both = [(3, TimeSpan::holding(115, 117)), (4, TimeSpan::holding(103, 106))];
        assert_eq!(reached(&[117, 116, 115, 106, 105, 104, 103], 3, 10), both);
        assert_eq!(reached(&[5, 5, 5], 0, 10), [(3, TimeSpan::holding(5, 5))]);
        assert_eq!(reached(&[], 1, 10), []);
    }
}
