//! What time it is in each log, from the times in the logs alone.
//!
//! The clocks of two machines can be hours apart, and one log in UTC beside one in local time is an ordinary case. So no time of one
//! log is held against another's. A log's clock stands at its newest line when that line comes. While the log is quiet, its clock
//! goes on by as much as the clocks of the others did. A log that is new says nothing of how much time passed.

use crate::api::SourceInfo;
use crate::query::MAX_QUERY_SOURCES;
use crate::time_span::TimeSpan;
use crate::workspace::group_of;
use std::collections::BTreeMap;

/// What the store knows of a logical log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Read {
    first: i64,
    newest: i64,
    /// How much the person moved the times of its newest source.
    offset: i64,
    events: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Log {
    newest: i64,
    offset: i64,
    events: usize,
    /// The time on its clock.
    now: i64,
    /// What is not newer than this was there before live tail began.
    begun: i64,
}

impl Log {
    /// The same log after the person set its clock: all its times move, and nothing in it is new by that.
    fn with_offset(self, offset: i64) -> Log {
        let by = offset.saturating_sub(self.offset);
        Log {
            newest: self.newest.saturating_add(by),
            offset,
            events: self.events,
            now: self.now.saturating_add(by),
            begun: self.begun.saturating_add(by),
        }
    }
}

/// The logs as the last look saw them.
#[derive(Debug, Clone, Default)]
pub(super) struct Clocks {
    logs: BTreeMap<String, Log>,
    /// The newest time of all when live tail began.
    begun: Option<i64>,
    /// How much time passed since then. It never goes back.
    passed: i64,
}

/// Logs with about the same clock.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Group {
    /// The ids of their sources (none: all sources).
    pub sources: Vec<u32>,
    /// The time on that clock.
    pub now: i64,
    /// The time on that clock when live tail began.
    pub begun: i64,
}

/// The logs that have new lines, each with the time from which on a look reads it.
pub(super) type Asked = BTreeMap<String, i64>;

/// Which lines to read: a range of time in the sources with these ids (none: in all of them).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Question {
    pub span: TimeSpan,
    pub sources: Vec<u32>,
}

/// The name of a source's logical log: rolled files of one log are one log here.
pub(super) fn log_of(source: &SourceInfo) -> String {
    group_of(&source.path.replace('\\', "/"))
}

fn read(sources: &[SourceInfo]) -> BTreeMap<String, Read> {
    let mut logs: BTreeMap<String, Read> = BTreeMap::new();
    for s in sources {
        let (Some(first), Some(newest)) = (s.from, s.to) else { continue };
        let of = Read {
            first,
            newest,
            offset: s.offset_ms,
            events: s.records,
        };
        logs.entry(log_of(s))
            .and_modify(|log| {
                log.first = log.first.min(first);
                if newest > log.newest {
                    (log.newest, log.offset) = (newest, s.offset_ms);
                }
                log.events += s.records;
            })
            .or_insert(of);
    }
    logs
}

impl Clocks {
    /// Live tail begins (again) with these sources.
    pub(super) fn begin(sources: &[SourceInfo]) -> Clocks {
        let logs = read(sources);
        let begun = logs.values().map(|l| l.newest).max();
        let log = |l: Read| Log {
            newest: l.newest,
            offset: l.offset,
            events: l.events,
            // Until a log writes, its clock is taken to be the one that is furthest: that says no silence too many.
            now: begun.unwrap_or(l.newest),
            begun: l.newest,
        };
        Clocks {
            logs: logs.into_iter().map(|(name, l)| (name, log(l))).collect(),
            begun,
            passed: 0,
        }
    }

    /// Only what comes after this moment is new.
    pub(super) fn begin_here(&mut self) {
        for log in self.logs.values_mut() {
            log.begun = log.now;
        }
        self.begun = self.logs.values().map(|l| l.now).max();
    }

    /// The clocks now, and which logs have something new. A look reaches back `reach` before the newest line of the last one.
    pub(super) fn go_on(&self, sources: &[SourceInfo], reach: i64) -> (Clocks, Asked) {
        let read = read(sources);
        let passed = read
            .iter()
            .filter_map(|(name, now)| self.logs.get(name).map(|before| (before.with_offset(now.offset), now)))
            .filter(|(before, now)| now.newest != before.newest)
            .map(|(before, now)| now.newest.saturating_sub(before.now))
            .fold(0, i64::max);
        let (mut logs, mut asked) = (BTreeMap::new(), Asked::new());
        for (name, l) in read {
            let (now, begun, from) = match self.logs.get(&name).map(|before| before.with_offset(l.offset)) {
                Some(before) => {
                    let quiet = l.newest == before.newest;
                    let now = if quiet { before.now.saturating_add(passed) } else { l.newest };
                    let changed = !quiet || l.events != before.events;
                    let from = changed.then(|| before.newest.min(l.newest).saturating_sub(reach));
                    // Its first line can show that its clock is behind what it was taken for.
                    let begun = match l.newest < before.begun {
                        true => before.begun.min(before.newest),
                        false => before.begun,
                    };
                    (now, begun, from)
                }
                None => {
                    let begun = self.begun.map_or(i64::MIN, |b| b.min(l.newest));
                    (l.newest, begun, Some(l.first))
                }
            };
            if let Some(from) = from.filter(|_| l.newest > begun) {
                asked.insert(name.clone(), from.max(begun.saturating_add(1)));
            }
            let Read {
                newest, offset, events, ..
            } = l;
            logs.insert(
                name,
                Log {
                    newest,
                    offset,
                    events,
                    now,
                    begun,
                },
            );
        }
        let clocks = Clocks {
            logs,
            begun: self.begun,
            passed: self.passed.saturating_add(passed),
        };
        (clocks, asked)
    }

    /// How much time passed since live tail began.
    pub(super) fn passed(&self) -> i64 {
        self.passed
    }

    /// All logs, those with about the same clock (within `reach`) together.
    pub(super) fn groups(&self, sources: &[SourceInfo], reach: i64) -> Vec<Group> {
        let mut logs: Vec<&Log> = self.logs.values().collect();
        logs.sort_unstable_by_key(|l| l.now);
        let mut groups: Vec<(i64, Group)> = Vec::new();
        for log in logs {
            match groups.last_mut() {
                Some((_, g)) if log.now.saturating_sub(g.now) <= reach => {
                    g.now = log.now;
                    g.begun = g.begun.max(log.begun);
                }
                _ => {
                    let of = Group {
                        sources: Vec::new(),
                        now: log.now,
                        begun: log.begun,
                    };
                    groups.push((log.now, of));
                }
            }
        }
        // Between two groups lies more than `reach`, so each is found by its own times.
        let with_sources = |(least, g): (i64, Group)| Group {
            sources: self.alike(sources, (least, g.now), 0),
            ..g
        };
        groups.into_iter().map(with_sources).collect()
    }

    /// The time in a log. `None`: the log is gone.
    pub(super) fn now(&self, log: &str) -> Option<i64> {
        self.logs.get(log).map(|l| l.now)
    }

    /// The ids of the sources whose logs are about as far as these times (within `reach`): only their lines can be put in one order.
    /// Empty: all of them, as a [`Query`](crate::query::Query) says it.
    fn alike(&self, sources: &[SourceInfo], (least, most): (i64, i64), reach: i64) -> Vec<u32> {
        let near = least.saturating_sub(reach)..=most.saturating_add(reach);
        let of = |s: &&SourceInfo| self.now(&log_of(s)).is_none_or(|now| near.contains(&now));
        let ids: Vec<u32> = sources.iter().filter(of).map(|s| s.id).collect();
        // A question can't name more than that; then it isn't narrowed.
        if ids.len() == sources.len() || ids.len() > MAX_QUERY_SOURCES {
            return Vec::new();
        }
        ids
    }

    /// What to ask for all that is new in the logs `asked`: one question for the logs with about the same clock. Each goes on for
    /// `reach` after the newest line, so that it also holds what the same program wrote into another log.
    pub(super) fn questions(&self, asked: &Asked, sources: &[SourceInfo], reach: i64) -> Vec<Question> {
        struct Together {
            least: i64,
            most: i64,
            from: i64,
            last: i64,
        }
        let of = |(name, from): (&String, &i64)| self.logs.get(name).map(|l| (l.now, *from, l.newest.saturating_add(reach)));
        let mut logs: Vec<(i64, i64, i64)> = asked.iter().filter_map(of).collect();
        logs.sort_unstable();
        let mut together: Vec<Together> = Vec::new();
        for (now, from, last) in logs {
            match together.last_mut() {
                Some(t) if now.saturating_sub(t.most) <= reach => {
                    t.most = now;
                    t.from = t.from.min(from);
                    t.last = t.last.max(last);
                }
                _ => together.push(Together {
                    least: now,
                    most: now,
                    from,
                    last,
                }),
            }
        }
        let question = |t: Together| Question {
            span: TimeSpan::holding(t.from, t.last),
            sources: self.alike(sources, (t.least, t.most), reach),
        };
        together.into_iter().map(question).collect()
    }

    /// What to ask for all that the logs with about the clock of `log` hold up to now.
    pub(super) fn whole(&self, log: &str, sources: &[SourceInfo], reach: i64) -> Question {
        let now = self.now(log).unwrap_or(i64::MAX);
        Question {
            span: TimeSpan::up_to(now.saturating_add(reach)),
            sources: self.alike(sources, (now, now), reach),
        }
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    const REACH: i64 = 100;

    /// Sources as the store lists them: name, first and newest time.
    pub(in crate::live) fn sources(of: &[(&str, i64, i64)]) -> Vec<SourceInfo> {
        let source = |(id, (name, first, newest)): (usize, &(&str, i64, i64))| SourceInfo {
            id: id as u32,
            path: (*name).into(),
            name: (*name).into(),
            group: (*name).into(),
            importer: String::new(),
            records: (newest - first) as usize,
            skipped: 0,
            split_events: 0,
            dropped: 0,
            step_stats: Vec::new(),
            error: None,
            from: Some(*first),
            to: Some(*newest),
            offset_ms: 0,
            file_kind: Default::default(),
            timestamp_issue: None,
            routed_from: None,
            problems: Vec::new(),
            identity: Vec::new(),
            parser: None,
            encoding: None,
        };
        of.iter().enumerate().map(source).collect()
    }

    /// A question: from when to when, and about which logs.
    type Span = (i64, i64, Vec<u32>);

    /// The clocks of a.log and b.log after each round, and what the last round asked for.
    fn rounds(start: &[(&str, i64, i64)], later: &[&[(&str, i64, i64)]]) -> (Vec<[Option<i64>; 2]>, Vec<Span>) {
        let mut clocks = Clocks::begin(&sources(start));
        let mut times = Vec::new();
        let mut questions = Vec::new();
        for round in later {
            let asked;
            (clocks, asked) = clocks.go_on(&sources(round), REACH);
            times.push([clocks.now("a.log"), clocks.now("b.log")]);
            questions = clocks.questions(&asked, &sources(round), REACH);
        }
        let of = |q: Question| (q.span.from(), q.span.last(), q.sources);
        (times, questions.into_iter().map(of).collect())
    }

    #[test]
    fn each_log_has_its_own_time_and_a_quiet_one_goes_on_with_the_others() {
        let (a, far) = (1_000, 50_000);
        for (name, b, ids) in [("one clock", a, vec![]), ("ahead", a + far, vec![1]), ("behind", a - far, vec![1])] {
            let start = [("a.log", 0, a), ("b.log", b - 1_000, b)];
            let (times, spans) = rounds(
                &start,
                &[
                    &[("a.log", 0, a + 10), ("b.log", b - 1_000, b + 10)],
                    // Only the other one writes, and a minute passes for both.
                    &[("a.log", 0, a + 10), ("b.log", b - 1_000, b + 70)],
                ],
            );
            assert_eq!(times[1], [Some(a + 70), Some(b + 70)], "{name}");
            assert_eq!(
                spans,
                [(b + 1, b + 70 + REACH, ids)],
                "{name}: what was there at the beginning isn't asked for"
            );
        }
    }

    #[test]
    fn a_log_that_was_quiet_for_long_does_not_make_the_others_silent() {
        let start = [("a.log", 0, 1_000), ("b.log", 0, 10)];
        let (times, _) = rounds(&start, &[&[("a.log", 0, 1_000), ("b.log", 0, 1_005)]]);
        assert_eq!(times, [[Some(1_005), Some(1_005)]]);
    }

    #[test]
    fn a_new_log_says_nothing_of_the_time_that_passed() {
        let a = ("a.log", 0, 1_000);
        let (times, spans) = rounds(&[a], &[&[a, ("b.log", 90_000, 90_500)], &[a, ("b.log", 90_000, 90_520)]]);
        assert_eq!(times, [[Some(1_000), Some(90_500)], [Some(1_020), Some(90_520)]]);
        assert_eq!(spans, [(90_400, 90_620, vec![1])]);
        // An old log that somebody copied into the folder holds nothing new.
        let (_, spans) = rounds(&[a], &[&[a, ("b.log", 0, 900)]]);
        assert!(spans.is_empty());
        // Without anything at the beginning all of it is new.
        let (_, spans) = rounds(&[], &[&[a]]);
        assert_eq!(spans, [(0, 1_100, vec![])]);
    }

    #[test]
    fn logs_with_one_clock_are_one_question_and_others_are_one_more() {
        let start = [("a.log", 0, 1_000), ("b.log", 0, 1_000), ("c.log", 0, 90_000)];
        let later: &[(&str, i64, i64)] = &[("a.log", 0, 1_500), ("b.log", 0, 1_600), ("c.log", 0, 90_010)];
        let (_, spans) = rounds(&start, &[later]);
        // What one program wrote into c.log doesn't say that it went on in a.log.
        assert_eq!(spans, [(1_001, 1_700, vec![0, 1]), (90_001, 90_110, vec![2])]);
    }

    #[test]
    fn logs_with_about_the_same_clock_are_one_group_and_time_passes_for_all() {
        let start = sources(&[("a.log", 0, 1_000), ("b.log", 0, 970), ("c.log", 0, 90_000)]);
        let (mut clocks, _) = Clocks::begin(&start).go_on(&start, REACH);
        clocks.begin_here();
        let later = sources(&[("a.log", 0, 1_010), ("b.log", 0, 980), ("c.log", 0, 90_000)]);
        let (clocks, _) = clocks.go_on(&later, REACH);
        // The first lines show that a.log and b.log are behind: of what was there only the newest line says when that was.
        let of = |sources: Vec<u32>, now, begun| Group { sources, now, begun };
        let groups = clocks.groups(&later, REACH);
        assert_eq!(groups, [of(vec![0, 1], 1_010, 1_000), of(vec![2], 90_000, 90_000)]);
        assert_eq!(clocks.passed(), 0);
        let latest = sources(&[("a.log", 0, 1_050), ("b.log", 0, 980), ("c.log", 0, 90_000)]);
        let (clocks, _) = clocks.go_on(&latest, REACH);
        let groups = clocks.groups(&latest, REACH);
        assert_eq!(groups, [of(vec![0, 1], 1_050, 1_000), of(vec![2], 90_040, 90_000)]);
        assert_eq!(clocks.passed(), 40);
    }

    #[test]
    fn a_clock_that_the_person_sets_makes_nothing_new_and_no_time_pass() {
        let start = sources(&[("a.log", 0, 1_000), ("b.log", 0, 1_000)]);
        let clocks = Clocks::begin(&start);
        let mut moved = sources(&[("a.log", 7_200_000, 7_201_000), ("b.log", 0, 1_000)]);
        moved[0].offset_ms = 7_200_000;
        let (clocks, asked) = clocks.go_on(&moved, REACH);
        assert!(asked.is_empty(), "{asked:?}");
        assert_eq!(
            (clocks.now("a.log"), clocks.now("b.log"), clocks.passed()),
            (Some(7_201_000), Some(1_000), 0)
        );
        // The next line is the only new one.
        moved[0].to = Some(7_201_050);
        let (clocks, asked) = clocks.go_on(&moved, REACH);
        assert_eq!(asked, Asked::from([("a.log".to_string(), 7_201_001)]));
        assert_eq!(clocks.passed(), 50);
    }

    #[test]
    fn a_late_line_is_new_too_and_a_log_that_is_gone_has_no_time() {
        let mut more = sources(&[("a.log", 0, 1_000)]);
        let mut clocks = Clocks::begin(&more);
        for log in clocks.logs.values_mut() {
            log.begun = 500;
        }
        more[0].records += 1;
        assert_eq!(clocks.go_on(&more, REACH).1, Asked::from([("a.log".to_string(), 900)]));
        assert!(clocks.go_on(&sources(&[("a.log", 0, 1_000)]), REACH).1.is_empty());
        let (gone, asked) = clocks.go_on(&[], REACH);
        assert!(gone.now("a.log").is_none() && asked.is_empty());
    }
}
