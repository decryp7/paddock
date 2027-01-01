//! When the newest line of each program arrived, and which lines of a log are new.
//!
//! How long a program is silent is measured on this computer alone: from the moment at which its newest line arrived. No time in a log
//! says it, because the clocks of two machines can be hours apart, and a log in UTC beside one in local time is an ordinary case.
//!
//! - A program is watched from the first line that arrives after live tail began. One that wrote just before, and then never again,
//!   isn't told: in an opened file nobody can tell it from one that ended long ago.
//! - Lines that are read in one go arrive at one moment. So a writer that writes its lines in blocks is silent between two blocks.
//! - After a pause in which nobody looked (the computer slept) the count begins anew.
//! - A line arrives when the program's newest time in a log moves on, or when the log holds more of its lines in the recent window.
//!   So a clock that is set back by more than the window hides the lines until its old time is reached.

use super::Moment;
use crate::api::SourceInfo;
use crate::query::MAX_QUERY_SOURCES;
use crate::time_span::TimeSpan;
use crate::workspace::group_of;
use std::collections::{BTreeMap, BTreeSet};

/// Programs that are remembered at most. When there are more, the half that was heard of least recently goes.
const MAX_PROGRAMS: usize = 10_000;
/// What is known of programs in logs, at most.
const MAX_SEEN: usize = 4 * MAX_PROGRAMS;
/// When nobody looked for longer than this, nobody knows what the programs did meanwhile (ms). Rounds come more often while
/// somebody is watched.
const REST: i64 = 30_000;
/// A program needs this many lines in the recent window before its silence says something.
const MIN_LINES: usize = 3;

/// A logical log. The times are those in the log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Log {
    newest: i64,
    /// How much the person moved the times of its newest source.
    offset: i64,
    events: usize,
    /// What is not newer than this was there before live tail began.
    begun: i64,
}

impl Log {
    /// The same log after the person set its clock: all its times move, and nothing in it is new by that.
    fn with_offset(self, offset: i64) -> Log {
        let by = offset.saturating_sub(self.offset);
        Log {
            newest: self.newest.saturating_add(by),
            begun: self.begun.saturating_add(by),
            offset,
            ..self
        }
    }
}

/// The logs as the last look saw them.
#[derive(Debug, Clone, Default)]
pub(super) struct Logs {
    logs: BTreeMap<String, Log>,
    /// The newest time of all when live tail began.
    begun: Option<i64>,
}

/// The logs that have new lines, each with the time from which on a look reads it.
pub(super) type Asked = BTreeMap<String, i64>;

/// Which lines to read: a range of time in the sources with these ids.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Question {
    pub span: TimeSpan,
    pub sources: Vec<u32>,
}

/// The name of a source's logical log: rolled files of one log are one log here.
pub(super) fn log_of(source: &SourceInfo) -> String {
    group_of(&source.path.replace('\\', "/"))
}

/// Each log, and the time of its first event.
fn read(sources: &[SourceInfo]) -> BTreeMap<String, (Log, i64)> {
    let mut logs: BTreeMap<String, (Log, i64)> = BTreeMap::new();
    for s in sources {
        let (Some(first), Some(newest)) = (s.from, s.to) else { continue };
        let of = Log {
            newest,
            offset: s.offset_ms,
            events: s.records,
            begun: newest,
        };
        logs.entry(log_of(s))
            .and_modify(|(log, begins)| {
                *begins = first.min(*begins);
                if newest > log.newest {
                    (log.newest, log.begun, log.offset) = (newest, newest, s.offset_ms);
                }
                log.events += s.records;
            })
            .or_insert((of, first));
    }
    logs
}

impl Logs {
    /// Live tail begins (again) with these sources.
    pub(super) fn begin(sources: &[SourceInfo]) -> Logs {
        let logs: BTreeMap<String, Log> = read(sources).into_iter().map(|(name, (log, _))| (name, log)).collect();
        Logs {
            begun: logs.values().map(|l| l.newest).max(),
            logs,
        }
    }

    /// The logs now, and which of them have something new. A look reaches back `reach` before the newest line of the last one.
    pub(super) fn go_on(&self, sources: &[SourceInfo], reach: i64) -> (Logs, Asked) {
        let (mut logs, mut asked) = (BTreeMap::new(), Asked::new());
        for (name, (log, first)) in read(sources) {
            let (begun, from) = match self.logs.get(&name).map(|before| before.with_offset(log.offset)) {
                Some(before) => {
                    let changed = log.newest != before.newest || log.events != before.events;
                    (before.begun, changed.then(|| before.newest.min(log.newest).saturating_sub(reach)))
                }
                // It can be an old one that somebody copied: then none of it is new.
                None => (self.begun.map_or(i64::MIN, |b| b.min(log.newest)), Some(first)),
            };
            if let Some(from) = from {
                asked.insert(name.clone(), from);
            }
            logs.insert(name, Log { begun, ..log });
        }
        let begun = self.begun;
        (Logs { logs, begun }, asked)
    }

    /// Only what came after live tail began.
    pub(super) fn after_begin(&self, asked: Asked) -> Asked {
        let after = |(name, from): (String, i64)| {
            let log = self.logs.get(&name)?;
            (log.newest > log.begun).then(|| (name, from.max(log.begun.saturating_add(1))))
        };
        asked.into_iter().filter_map(after).collect()
    }

    pub(super) fn holds(&self, log: &str) -> bool {
        self.logs.contains_key(log)
    }

    /// What to ask for the lines of a log, from a time on (none: from its beginning).
    pub(super) fn question(&self, log: &str, from: Option<i64>, sources: &[SourceInfo]) -> Question {
        let newest = self.logs.get(log).map_or(i64::MAX, |l| l.newest);
        let mut of: Vec<(i64, u32)> = sources
            .iter()
            .filter(|s| log_of(s) == log)
            .filter_map(|s| s.to.filter(|to| from.is_none_or(|from| *to >= from)).map(|to| (to, s.id)))
            .collect();
        // A question can't name more than that: then the newest ones.
        of.sort_unstable();
        let old = of.len().saturating_sub(MAX_QUERY_SOURCES);
        Question {
            span: from.map_or(TimeSpan::up_to(newest), |from| TimeSpan::holding(from, newest)),
            sources: of.split_off(old).into_iter().map(|(_, id)| id).collect(),
        }
    }
}

/// A program in the recent lines of a log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Lines {
    pub who: String,
    /// The time of its newest line.
    pub last: i64,
    pub total: usize,
}

/// What the store says of the recent lines of a log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Answer {
    pub log: String,
    pub programs: Vec<Lines>,
    /// How many programs more there are.
    pub left_out: usize,
}

/// What was known of a program in one log.
#[derive(Debug, Clone, Copy)]
struct Seen {
    /// The time of its newest line as it stands in the log, before the person moved the times.
    written: i64,
    total: usize,
}

#[derive(Debug, Clone)]
struct Program {
    /// When its newest line arrived, in any log.
    at: i64,
    /// The longest time between two arrivals.
    pause: i64,
    /// Its lines in the recent window of the log it wrote to last, and the newest of them as it stands there.
    total: usize,
    log: String,
    written: i64,
    /// Its silence is still to be told.
    watched: bool,
}

/// A program that no line came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Silent {
    pub who: String,
    /// When its last line arrived, and for how long none has.
    pub at: i64,
    pub quiet: i64,
    /// The time of its last line.
    pub last: i64,
}

/// What arrived since live tail began. All moments are those of [`Moment::steady`].
#[derive(Debug, Clone, Default)]
pub(super) struct Arrivals {
    pub(super) logs: Logs,
    /// What makes a program: the fields of its key.
    key: Vec<String>,
    /// By log and program.
    seen: BTreeMap<(String, String), Seen>,
    programs: BTreeMap<String, Program>,
    /// How many programs the store left out of its last answer for each log.
    left_out: BTreeMap<String, usize>,
    round: Option<Moment>,
    /// Since when somebody has looked without a rest.
    awake: i64,
}

impl Arrivals {
    /// Live tail begins (again).
    pub(super) fn begin(sources: &[SourceInfo], now: Moment) -> Arrivals {
        Arrivals {
            logs: Logs::begin(sources),
            round: Some(now),
            awake: now.steady,
            ..Arrivals::default()
        }
    }

    /// Takes in what the store says of the logs with new lines. `key`: what makes a program.
    pub(super) fn take(&mut self, now: Moment, key: &[String], logs: Logs, answers: Vec<Answer>) {
        let slept = |before: Moment| (now.steady - before.steady).max(now.wall - before.wall) > REST;
        if self.round.replace(now).is_some_and(slept) {
            self.awake = now.steady;
        }
        if self.key != key {
            // The same programs have other names now.
            self.key = key.to_vec();
            self.seen.clear();
            self.programs.clear();
        }
        self.logs = logs;
        for answer in answers {
            self.hear(now.steady, answer);
        }
        let logs = &self.logs;
        self.seen.retain(|(log, _), _| logs.holds(log));
        self.left_out.retain(|log, _| logs.holds(log));
        self.forget();
    }

    fn hear(&mut self, now: i64, answer: Answer) {
        let Answer { log, programs, left_out } = answer;
        let Some(of) = self.logs.logs.get(&log).copied() else { return };
        if left_out > 0 {
            // The answer isn't whole: nobody knows whether a line of the others arrived.
            let named: BTreeSet<&str> = programs.iter().map(|p| p.who.as_str()).collect();
            let of_log = |(who, p): &(&String, &mut Program)| p.log == log && !named.contains(who.as_str());
            self.programs.iter_mut().filter(of_log).for_each(|(_, p)| p.at = now);
            self.left_out.insert(log.clone(), left_out);
        } else {
            self.left_out.remove(&log);
        }
        for Lines { who, last, total } in programs {
            let written = last.saturating_sub(of.offset);
            let before = self.seen.insert((log.clone(), who.clone()), Seen { written, total });
            let arrived = match before {
                Some(before) => written > before.written || total > before.total,
                None => last > of.begun,
            };
            if !arrived {
                continue;
            }
            let pause = self.programs.get(&who).map_or(0, |p| p.pause.max(now - p.at.max(self.awake)));
            let program = Program {
                at: now,
                pause,
                total,
                log: log.clone(),
                written,
                watched: true,
            };
            self.programs.insert(who, program);
        }
    }

    /// Bounds the memory. Those that go count as left out as long as their log doesn't say otherwise.
    fn forget(&mut self) {
        if self.programs.len() > MAX_PROGRAMS {
            let mut times: Vec<(i64, String)> = self.programs.iter().map(|(who, p)| (p.at, who.clone())).collect();
            times.sort_unstable();
            times.truncate(self.programs.len() / 2);
            for (_, who) in times {
                let Some(gone) = self.programs.remove(&who) else { continue };
                *self.left_out.entry(gone.log).or_default() += usize::from(gone.watched);
            }
        }
        if self.seen.len() > MAX_SEEN {
            let programs = &self.programs;
            self.seen.retain(|(log, who), _| programs.get(who).is_some_and(|p| p.log == *log));
        }
    }

    /// The programs that no line came from for `after` by now, each once until one comes again.
    pub(super) fn silent(&mut self, now: i64, after: i64) -> Vec<Silent> {
        let mut silent = Vec::new();
        for (who, p) in self.programs.iter_mut().filter(|(_, p)| p.watched && p.total >= MIN_LINES) {
            let quiet = now - p.at.max(self.awake);
            if quiet < after {
                continue;
            }
            p.watched = false;
            silent.push(Silent {
                who: who.clone(),
                at: p.at,
                quiet,
                last: p.written.saturating_add(self.logs.logs.get(&p.log).map_or(0, |l| l.offset)),
            });
        }
        silent
    }

    /// Nobody's silence is to be told.
    pub(super) fn watch_nobody(&mut self) {
        self.programs.values_mut().for_each(|p| p.watched = false);
    }

    /// Whether a silence is still to be told.
    pub(super) fn watches(&self) -> bool {
        self.programs.values().any(|p| p.watched && p.total >= MIN_LINES)
    }

    /// How many programs are watched, and how many are not.
    pub(super) fn numbers(&self) -> (usize, usize) {
        (self.programs.values().filter(|p| p.watched).count(), self.left_out.values().sum())
    }

    /// When the newest line of a program arrived after live tail began, if one did.
    pub(super) fn at(&self, who: &str) -> Option<i64> {
        self.programs.get(who).map(|p| p.at)
    }

    /// The longest time between two arrivals of a program.
    pub(super) fn pause(&self, who: &str) -> i64 {
        self.programs.get(who).map_or(0, |p| p.pause)
    }

    /// Since when somebody has looked without a rest.
    pub(super) fn awake(&self) -> i64 {
        self.awake
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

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

    const REACH: i64 = 360_000;
    const HOUR: i64 = 3_600_000;
    const MINUTE: i64 = 60_000;

    fn moment(steady: i64) -> Moment {
        Moment { steady, wall: steady }
    }

    /// A line that a program writes into a log: the second in which it arrives, and how far the time on it is from that.
    struct Line {
        second: i64,
        log: &'static str,
        who: &'static str,
        clock: i64,
    }

    fn lines(seconds: impl Iterator<Item = i64>, log: &'static str, who: &'static str, clock: i64) -> Vec<Line> {
        let line = |second| Line { second, log, who, clock };
        seconds.map(line).collect()
    }

    /// Live tail begins at second 0 and looks each second in which `looks` says so; `after` is the limit of the alarm. What is told, as
    /// "second program".
    fn told(all: &[Line], until: i64, looks: impl Fn(i64) -> bool) -> Vec<String> {
        let read = |second: i64, log: &str, from: i64| -> Vec<(&'static str, i64)> {
            let of = all.iter().filter(|l| l.second <= second && l.log == log);
            of.map(|l| (l.who, l.second * 1_000 + l.clock))
                .filter(|(_, at)| *at >= from)
                .collect()
        };
        let mut logs: Vec<&'static str> = all.iter().map(|l| l.log).collect();
        logs.sort_unstable();
        logs.dedup();
        let sources_at = |second: i64| {
            let of = |log: &&'static str| {
                let times: Vec<i64> = read(second, log, i64::MIN).into_iter().map(|(_, at)| at).collect();
                Some((*log, *times.iter().min()?, *times.iter().max()?, times.len()))
            };
            let of: Vec<_> = logs.iter().filter_map(of).collect();
            let mut list = sources(&of.iter().map(|(log, first, newest, _)| (*log, *first, *newest)).collect::<Vec<_>>());
            list.iter_mut().zip(&of).for_each(|(s, (.., events))| s.records = *events);
            list
        };
        let mut arrivals = Arrivals::begin(&sources_at(0), moment(0));
        let mut told = Vec::new();
        for second in (1..=until).filter(|s| looks(*s)) {
            let (next, asked) = arrivals.logs.go_on(&sources_at(second), REACH);
            let answer = |(log, from): (String, i64)| {
                let mut of: BTreeMap<&str, (i64, usize)> = BTreeMap::new();
                for (who, at) in read(second, &log, from) {
                    let (last, total) = of.entry(who).or_insert((at, 0));
                    (*last, *total) = ((*last).max(at), *total + 1);
                }
                let lines = |(who, (last, total)): (&str, (i64, usize))| Lines {
                    who: who.into(),
                    last,
                    total,
                };
                Answer {
                    programs: of.into_iter().map(lines).collect(),
                    log,
                    left_out: 0,
                }
            };
            let answers = asked.into_iter().map(answer).collect();
            arrivals.take(moment(second * 1_000), &[], next, answers);
            let silent = arrivals.silent(second * 1_000, MINUTE).into_iter();
            told.extend(silent.map(|s| format!("{second} {}", s.who)));
        }
        told
    }

    /// Every case that somebody asked about (2355, 2365, 2371, 2374 to 2376): the limit is a minute, and the time is ten minutes.
    #[test]
    fn who_is_told_as_silent() {
        let every = |step: usize| (0..=600).step_by(step);
        // Its lines come late by turns, as when each look finds another part of them.
        let uneven = |n: i64| (0..=600).filter(move |s| (s * 7 + n * 3) % 5 < 2 + n % 2);
        let busy = || -> Vec<Line> {
            let logs = [("a.log", "A"), ("b.log", "B"), ("c.log", "C"), ("d.log", "D"), ("e.log", "E")];
            logs.iter()
                .zip(0..)
                .flat_map(|((log, who), n)| lines(uneven(n), log, who, 0))
                .collect()
        };
        let with = |more: Vec<Line>| busy().into_iter().chain(more).collect::<Vec<_>>();
        let always = |_| true;
        let cases: Vec<(&str, Vec<Line>, Vec<&str>)> = vec![
            ("five busy logs", busy(), vec![]),
            ("and one that stops", with(lines(0..=100, "f.log", "F", 0)), vec!["160 F"]),
            (
                "and comes again",
                with(lines((0..=100).chain(200..=210), "f.log", "F", 0)),
                vec!["160 F", "270 F"],
            ),
            (
                "hours ahead and quiet before",
                // Its last line before live tail is half an hour old.
                with(
                    [
                        lines([0].into_iter(), "f.log", "F", 3 * HOUR - 30 * MINUTE),
                        lines(50..=600, "f.log", "F", 3 * HOUR),
                    ]
                    .into_iter()
                    .flatten()
                    .collect(),
                ),
                vec![],
            ),
            ("six minutes behind", with(lines(every(1), "f.log", "F", -6 * MINUTE)), vec![]),
            ("behind in the same log", with(lines(every(1), "a.log", "F", -90_000)), vec![]),
            (
                "its clock is set back",
                with(
                    [lines(0..=100, "f.log", "F", 0), lines(101..=600, "f.log", "F", -5 * MINUTE)]
                        .into_iter()
                        .flatten()
                        .collect(),
                ),
                vec![],
            ),
            (
                "one program, two logs with other clocks",
                with(
                    [lines(0..=100, "f.log", "F", 0), lines(every(30), "g.log", "F", 5 * HOUR)]
                        .into_iter()
                        .flatten()
                        .collect(),
                ),
                vec![],
            ),
            ("nothing since live tail began", with(lines(-200..=0, "f.log", "F", 0)), vec![]),
            (
                "an old file is copied into the folder",
                with(
                    [lines([300; 5].into_iter(), "f.log", "F", -9 * HOUR)]
                        .into_iter()
                        .flatten()
                        .collect(),
                ),
                vec![],
            ),
            ("only one program, and it stops", lines(0..=30, "a.log", "A", 0), vec!["90 A"]),
            ("two lines are too few", lines([10, 11].into_iter(), "a.log", "A", 0), vec![]),
        ];
        for (name, all, expected) in &cases {
            assert_eq!(told(all, 600, always), *expected, "{name}");
        }
        assert!(cases.iter().any(|(.., told)| !told.is_empty()));
    }

    #[test]
    fn the_count_begins_anew_when_nobody_looked_for_a_while() {
        let all = [lines(0..=600, "a.log", "A", 0), lines(0..=100, "b.log", "B", 0)];
        let all: Vec<Line> = all.into_iter().flatten().collect();
        // The computer sleeps from 110 to 200.
        assert_eq!(told(&all, 600, |second| !(110..200).contains(&second)), ["260 B"]);
        // A look that comes late is no sleep.
        assert_eq!(told(&all, 600, |second| second % 30 == 0), ["180 B"]);
        // Where the steady clock stands still in sleep, the other one tells.
        let mut a = Arrivals::begin(&[], moment(0));
        let later = Moment { steady: 1_000, wall: HOUR };
        a.take(later, &[], Logs::default(), vec![]);
        assert_eq!(a.awake(), 1_000);
    }

    #[test]
    fn who_was_left_out_of_an_answer_is_not_called_silent_and_is_counted() {
        let of = sources(&[("a.log", 0, 1_000)]);
        let answer = |who: &[&str], last: i64, left_out: usize| Answer {
            log: "a.log".into(),
            programs: who
                .iter()
                .map(|w| Lines {
                    who: (*w).into(),
                    last,
                    total: 3,
                })
                .collect(),
            left_out,
        };
        let mut a = Arrivals::begin(&of, moment(0));
        a.take(moment(1_000), &[], a.logs.clone(), vec![answer(&["A", "B"], 2_000, 0)]);
        assert_eq!(a.numbers(), (2, 0));
        a.take(moment(20_000), &[], a.logs.clone(), vec![answer(&["A"], 3_000, 1)]);
        assert_eq!(a.numbers(), (2, 1));
        a.take(moment(30_000), &[], a.logs.clone(), vec![answer(&["A"], 3_000, 1)]);
        let silent: Vec<String> = a.silent(40_000, 20_000).into_iter().map(|s| s.who).collect();
        assert_eq!(silent, ["A"], "nobody knows whether a line of B came");
        assert_eq!(a.silent(50_000, 20_000).len(), 1);
        assert!(!a.watches(), "nobody is left to look for");
        // Another key gives the programs other names.
        a.take(moment(51_000), &["x".into()], a.logs.clone(), vec![]);
        assert_eq!(a.at("A"), None);
    }

    #[test]
    fn the_memory_has_an_end_and_who_goes_is_counted() {
        let of = sources(&[("a.log", 0, 1_000)]);
        let mut a = Arrivals::begin(&of, moment(0));
        let many = |from: usize, to: usize| Answer {
            log: "a.log".into(),
            programs: (from..to)
                .map(|n| Lines {
                    who: n.to_string(),
                    last: 2_000,
                    total: 3,
                })
                .collect(),
            left_out: 0,
        };
        a.take(moment(1_000), &[], a.logs.clone(), vec![many(0, MAX_PROGRAMS)]);
        a.take(moment(2_000), &[], a.logs.clone(), vec![many(MAX_PROGRAMS, MAX_PROGRAMS + 2)]);
        assert_eq!(a.numbers(), (MAX_PROGRAMS / 2 + 1, MAX_PROGRAMS / 2 + 1));
        assert_eq!(a.at(&MAX_PROGRAMS.to_string()), Some(2_000), "the newest stay");
    }

    /// What is new after live tail began with `start`, by log: from which time on.
    fn new_after(start: &[(&str, i64, i64)], later: &[(&str, i64, i64)], reach: i64) -> Vec<(String, i64)> {
        let (logs, asked) = Logs::begin(&sources(start)).go_on(&sources(later), reach);
        logs.after_begin(asked).into_iter().collect()
    }

    #[test]
    fn only_what_came_after_the_beginning_is_new() {
        let a = ("a.log", 0, 1_000);
        let of = |log: &str, from: i64| vec![(log.to_string(), from)];
        assert!(new_after(&[a], &[a], 100).is_empty());
        assert_eq!(new_after(&[a], &[("a.log", 0, 1_010)], 100), of("a.log", 1_001));
        // A new log, and an old one that somebody copied.
        assert_eq!(new_after(&[a], &[a, ("b.log", 900, 90_500)], 100), of("b.log", 1_001));
        assert!(new_after(&[a], &[a, ("b.log", 0, 900)], 100).is_empty());
        // Without anything at the beginning all of it is new.
        assert_eq!(new_after(&[], &[a], 100), of("a.log", 0));
    }

    #[test]
    fn a_late_line_is_looked_for_too_and_a_log_that_is_gone_is_not_asked() {
        let later = sources(&[("a.log", 0, 2_000)]);
        let (logs, _) = Logs::begin(&sources(&[("a.log", 0, 1_000)])).go_on(&later, 100);
        let mut more = later.clone();
        more[0].records += 1;
        let (next, asked) = logs.go_on(&more, 100);
        assert_eq!(asked, Asked::from([("a.log".to_string(), 1_900)]));
        assert_eq!(
            next.question("a.log", Some(1_900), &more),
            Question {
                span: TimeSpan::holding(1_900, 2_000),
                sources: vec![0]
            }
        );
        assert!(logs.go_on(&later, 100).1.is_empty());
        let (gone, asked) = logs.go_on(&[], 100);
        assert!(!gone.holds("a.log") && asked.is_empty());
    }

    #[test]
    fn a_clock_that_the_person_sets_makes_nothing_new() {
        let hours = 2 * HOUR;
        let start = sources(&[("a.log", 0, 1_000)]);
        let mut moved = sources(&[("a.log", hours, hours + 1_000)]);
        moved[0].offset_ms = hours;
        let (logs, asked) = Logs::begin(&start).go_on(&moved, 100);
        assert!(asked.is_empty(), "{asked:?}");
        // The next line is the only new one.
        moved[0].to = Some(hours + 1_050);
        let (logs, asked) = logs.go_on(&moved, 100);
        assert_eq!(logs.after_begin(asked), Asked::from([("a.log".to_string(), hours + 1_001)]));
        // And no line of a program arrives by it.
        let mut a = Arrivals::begin(&start, moment(0));
        let answer = |last| Answer {
            log: "a.log".into(),
            programs: vec![Lines {
                who: "A".into(),
                last,
                total: 3,
            }],
            left_out: 0,
        };
        a.take(moment(1_000), &[], a.logs.clone(), vec![answer(1_010)]);
        a.take(moment(2_000), &[], logs, vec![answer(hours + 1_010)]);
        assert_eq!(a.at("A"), Some(1_000));
    }
}
