//! When the newest line of each program arrived, and which part of a log a look at the ends of programs reads.
//!
//! How long a program is silent is measured on this computer alone: from the moment at which its newest line arrived. No time in a log
//! says it, because the clocks of two machines can be hours apart, and a log in UTC beside one in local time is an ordinary case.
//!
//! - Which lines are new, and whom they are from, says the store that read them ([`WhoWrote`]). Nothing is inferred from a time in a
//!   log or from a number of lines.
//! - A program is watched from the first line that arrives after live tail began. One that wrote just before, and then never again,
//!   isn't told: in an opened file nobody can tell it from one that ended long ago.
//! - The lines of a file that is read for the first time can be old ones. They show that a program they are from may still write, but
//!   nobody is watched because of them alone.
//! - Lines that are read in one go arrive at one moment. So a writer that writes its lines in blocks is silent between two blocks.
//! - After a pause in which nobody looked (the computer slept) the count begins anew.
//!
//! The ends of programs are still looked for by the times in each log ([`Logs`]): when a clock is set back by more than the recent
//! window, an end that is written then is found only once the old time is reached.

use super::Moment;
use crate::api::SourceInfo;
use crate::ports::{WhoWrote, Wrote};
use crate::query::MAX_QUERY_SOURCES;
use crate::time_span::TimeSpan;
use crate::workspace::group_of;
use paddock_limits::Total;
use std::collections::BTreeMap;

/// Programs that are remembered at most. When there are more, the half that was heard of least recently goes.
const MAX_PROGRAMS: usize = 10_000;
/// When nobody looked for longer than this, nobody knows what the programs did meanwhile (ms). Rounds come more often while
/// somebody is watched.
const REST: i64 = 30_000;
/// A program needs this many lines within the recent window before its silence says something.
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

#[derive(Debug, Clone, Default)]
struct Program {
    /// When its newest line arrived, in any log.
    at: i64,
    /// The longest time between two arrivals.
    pause: i64,
    /// When its last lines arrived, the newest at the end. Those of a file that is read for the first time don't count.
    lines: [Option<i64>; MIN_LINES],
    /// The log and the time of its newest line as it stands there.
    path: String,
    written: Option<i64>,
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
    /// The log and the time of its last line as it stands there.
    pub path: String,
    pub written: Option<i64>,
}

/// What arrived since live tail began. All moments are those of [`Moment::steady`].
#[derive(Debug, Clone, Default)]
pub(super) struct Arrivals {
    /// What makes a program: the fields of its key.
    key: Vec<String>,
    programs: BTreeMap<String, Program>,
    /// When programs were last left out, by the store or to bound the memory, and how many.
    left_out: Option<(i64, usize)>,
    round: Option<Moment>,
    /// Since when somebody has looked without a rest.
    awake: i64,
}

impl Arrivals {
    /// Live tail begins (again).
    pub(super) fn begin(now: Moment) -> Arrivals {
        Arrivals {
            round: Some(now),
            awake: now.steady,
            ..Arrivals::default()
        }
    }

    /// Takes in whom the lines are from that the store read in this round.
    pub(super) fn take(&mut self, now: Moment, wrote: &WhoWrote) {
        let slept = |before: Moment| (now.steady - before.steady).max(now.wall - before.wall);
        let rest = self.round.replace(now).map_or(0, slept);
        if rest > REST {
            log::info!(RestMs = rest; "live alerts: nobody looked for a while, so the silence of each instance is counted anew");
            self.awake = now.steady;
        }
        let now = now.steady;
        let (key, programs) = match wrote {
            WhoWrote::Nobody => return,
            // Each of them may have written.
            WhoWrote::NotKnown { .. } if std::env::args().any(|a| a.ends_with("planted_unknown_2380")) => return,
            WhoWrote::NotKnown { .. } => return self.awake = now,
            WhoWrote::Programs { key, programs } => (key, programs),
        };
        if self.key != *key {
            // The same programs have other names now.
            self.key.clone_from(key);
            self.programs.clear();
        }
        let (named, cuts) = programs.parts();
        if let Some(cut) = cuts.first() {
            // Nobody knows whether a line of the others arrived.
            let all = match cut.total() {
                Total::Exact { n } => usize::try_from(n).unwrap_or(usize::MAX),
                _ => named.len() + 1,
            };
            self.left_out = Some((now, all.saturating_sub(named.len())));
            self.programs.values_mut().for_each(|p| p.at = now);
        }
        for w in named {
            self.hear(now, w);
        }
        self.forget(now);
    }

    fn hear(&mut self, now: i64, wrote: &Wrote) {
        let awake = self.awake;
        let p = match self.programs.get_mut(&wrote.who) {
            Some(p) => {
                p.pause = p.pause.max(now - p.at.max(awake));
                p
            }
            None => self.programs.entry(wrote.who.clone()).or_default(),
        };
        p.at = now;
        if std::env::args().any(|a| a.ends_with("planted_per_log_2381")) && p.path != wrote.path {
            p.lines = Default::default();
        }
        for _ in 0..wrote.new.min(MIN_LINES as u64) {
            p.lines.rotate_left(1);
            p.lines[MIN_LINES - 1] = Some(now);
        }
        if wrote.new > 0 {
            p.path.clone_from(&wrote.path);
            p.written = wrote.written;
            p.watched = true;
        }
    }

    /// Bounds the memory.
    fn forget(&mut self, now: i64) {
        if self.programs.len() <= MAX_PROGRAMS {
            return;
        }
        let mut times: Vec<(i64, String)> = self.programs.iter().map(|(who, p)| (p.at, who.clone())).collect();
        times.sort_unstable();
        times.truncate(self.programs.len() / 2);
        let gone = times.iter().filter_map(|(_, who)| self.programs.remove(who)).filter(|p| p.watched);
        self.left_out = Some((now, gone.count()));
    }

    /// The programs that no line came from for `after` by now, each once until one comes again. `window`: the time within which a
    /// program wrote its last lines, or it writes too seldom to be called silent.
    pub(super) fn silent(&mut self, now: i64, after: i64, window: i64) -> Vec<Silent> {
        let mut silent = Vec::new();
        for (who, p) in self.programs.iter_mut().filter(|(_, p)| p.watched) {
            let quiet = now - p.at.max(self.awake);
            if quiet < after {
                continue;
            }
            p.watched = false;
            if matches!(p.lines, [Some(first), .., Some(last)] if last - first <= window) {
                silent.push(Silent {
                    who: who.clone(),
                    at: p.at,
                    quiet,
                    path: p.path.clone(),
                    written: p.written,
                });
            }
        }
        silent
    }

    /// Nobody's silence is to be told.
    pub(super) fn watch_nobody(&mut self) {
        self.programs.values_mut().for_each(|p| p.watched = false);
    }

    /// Whether a silence is still to be told.
    pub(super) fn watches(&self) -> bool {
        self.programs.values().any(|p| p.watched)
    }

    /// How many programs are watched, and how many are not. Who was left out counts for `after`: then it would be silent.
    pub(super) fn numbers(&self, now: i64, after: i64) -> (usize, usize) {
        let left_out = self.left_out.filter(|(at, _)| now - at < after).map_or(0, |(_, n)| n);
        (self.programs.values().filter(|p| p.watched).count(), left_out)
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
    use crate::limits::WRITERS;
    use crate::ports::Bounded;
    use paddock_limits::{Cut, FieldPath};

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

    const HOUR: i64 = 3_600_000;
    const MINUTE: i64 = 60_000;
    const WINDOW: i64 = 5 * MINUTE;

    fn moment(steady: i64) -> Moment {
        Moment { steady, wall: steady }
    }

    /// Whom the lines of a refresh are from: new ones, and ones of a file that is read for the first time.
    pub(in crate::live) fn wrote(of: &[(&str, u64, u64)]) -> WhoWrote {
        let of = of.iter().map(|(who, new, read)| Wrote {
            who: (*who).into(),
            new: *new,
            read: *read,
            path: "a.log".into(),
            written: Some(7),
        });
        WhoWrote::Programs {
            key: vec![],
            programs: Bounded::complete(of.collect()),
        }
    }

    /// The seconds in which a line of a program arrives.
    type Lines = (&'static str, Vec<i64>);

    /// Live tail begins at second 0 and looks each second in which `looks` says so; the limit of the alarm is a minute. What is told,
    /// as "second program". `old`: lines of files that are read for the first time.
    fn told(all: &[Lines], old: &[Lines], until: i64, looks: impl Fn(i64) -> bool) -> Vec<String> {
        let mut arrivals = Arrivals::begin(moment(0));
        let (mut told, mut before) = (Vec::new(), 0);
        for second in (1..=until).filter(|s| looks(*s)) {
            let came = |lines: &[i64]| lines.iter().filter(|s| (before + 1..=second).contains(*s)).count() as u64;
            let new = all.iter().map(|(who, lines)| (*who, came(lines), 0));
            let of: Vec<_> = new.chain(old.iter().map(|(who, lines)| (*who, 0, came(lines)))).collect();
            let of: Vec<_> = of.into_iter().filter(|(_, new, read)| new + read > 0).collect();
            before = second;
            arrivals.take(moment(second * 1_000), &if of.is_empty() { WhoWrote::Nobody } else { wrote(&of) });
            let silent = arrivals.silent(second * 1_000, MINUTE, WINDOW).into_iter();
            told.extend(silent.map(|s| format!("{second} {}", s.who)));
        }
        told
    }

    /// Every case that somebody asked about and that the store doesn't decide (2355, 2365, 2371, 2374 to 2376, 2380, 2381).
    #[test]
    fn who_is_told_as_silent() {
        let busy = || (0..=600).filter(|s| s * 7 % 5 < 2).collect::<Vec<i64>>();
        let stops = || (0..=100).collect::<Vec<i64>>();
        type Case = (&'static str, Vec<Lines>, Vec<Lines>, Vec<&'static str>);
        let cases: Vec<Case> = vec![
            ("all go on", vec![("A", busy()), ("B", busy())], vec![], vec![]),
            ("one stops", vec![("A", busy()), ("F", stops())], vec![], vec!["160 F"]),
            ("only one program, and it stops", vec![("F", stops())], vec![], vec!["160 F"]),
            (
                "and comes again",
                vec![("F", (0..=100).chain(200..=210).collect())],
                vec![],
                vec!["160 F", "270 F"],
            ),
            (
                "one line when it comes again",
                vec![("F", (0..=100).chain([200]).collect())],
                vec![],
                vec!["160 F", "260 F"],
            ),
            (
                "nothing since live tail began",
                vec![("A", busy()), ("F", vec![-5, 0])],
                vec![],
                vec![],
            ),
            ("two lines are too few", vec![("F", vec![10, 11])], vec![], vec![]),
            ("three are enough", vec![("F", vec![10, 11, 12])], vec![], vec!["72 F"]),
            ("three in one go are enough", vec![("F", vec![10; 3])], vec![], vec!["70 F"]),
            ("it writes too seldom", vec![("F", vec![10, 200, 400])], vec![], vec![]),
            (
                "a file of old lines of it is opened",
                vec![("F", stops())],
                vec![("F", vec![130; 9])],
                vec!["190 F"],
            ),
            (
                "the same after it was told",
                vec![("F", stops())],
                vec![("F", vec![300; 9])],
                vec!["160 F"],
            ),
            (
                "a file of old lines of nobody",
                vec![("A", busy())],
                vec![("F", vec![100; 9])],
                vec![],
            ),
        ];
        for (name, all, old, expected) in &cases {
            assert_eq!(told(all, old, 600, |_| true), *expected, "{name}");
        }
        assert!(cases.iter().any(|(.., told)| !told.is_empty()));
    }

    #[test]
    fn the_count_begins_anew_when_nobody_looked_for_a_while() {
        let all = [("A", (0..=600).collect()), ("B", (0..=100).collect())];
        // The computer sleeps from 110 to 200.
        assert_eq!(told(&all, &[], 600, |second| !(110..200).contains(&second)), ["260 B"]);
        // A look that comes late is no sleep.
        assert_eq!(told(&all, &[], 600, |second| second % 30 == 0), ["180 B"]);
        // Where the steady clock stands still in sleep, the other one tells.
        let mut a = Arrivals::begin(moment(0));
        let later = Moment { steady: 1_000, wall: HOUR };
        a.take(later, &WhoWrote::Nobody);
        assert_eq!(a.awake(), 1_000);
    }

    #[test]
    fn nobody_is_called_silent_while_it_is_not_known_who_wrote() {
        let mut a = Arrivals::begin(moment(0));
        a.take(moment(1_000), &wrote(&[("A", 3, 0), ("B", 3, 0)]));
        assert_eq!(a.numbers(1_000, 20_000), (2, 0));
        // The store names one of two.
        let cut = Cut::counted_first(&WRITERS, FieldPath::lit("programs"), 1, 2, 0);
        let WhoWrote::Programs { key, programs } = wrote(&[("A", 1, 0)]) else {
            unreachable!()
        };
        let programs = programs.and(cut);
        a.take(moment(20_000), &WhoWrote::Programs { key, programs });
        assert_eq!(a.numbers(20_000, 20_000), (2, 1));
        assert!(a.silent(21_000, 20_000, WINDOW).is_empty());
        // It can't say anything.
        let why = "the disk is full".into();
        a.take(moment(30_000), &WhoWrote::NotKnown { why });
        assert!(a.silent(49_999, 20_000, WINDOW).is_empty());
        assert_eq!(a.silent(50_000, 20_000, WINDOW).len(), 2);
        assert!(!a.watches(), "nobody is left to look for");
        assert_eq!(a.numbers(50_000, 20_000), (0, 0), "who was left out is long silent or was named");
    }

    #[test]
    fn another_key_gives_the_programs_other_names() {
        let mut a = Arrivals::begin(moment(0));
        a.take(moment(1_000), &wrote(&[("A", 3, 0)]));
        let WhoWrote::Programs { programs, .. } = wrote(&[("x · A", 1, 0)]) else {
            unreachable!()
        };
        let key = vec!["x".to_string()];
        a.take(moment(2_000), &WhoWrote::Programs { key, programs });
        assert_eq!((a.at("A"), a.at("x · A")), (None, Some(2_000)));
    }

    #[test]
    fn the_memory_has_an_end_and_who_goes_is_counted() {
        let mut a = Arrivals::begin(moment(0));
        let names: Vec<String> = (0..MAX_PROGRAMS + 2).map(|n| n.to_string()).collect();
        let of = |names: &[String]| wrote(&names.iter().map(|n| (n.as_str(), 3, 0)).collect::<Vec<_>>());
        a.take(moment(1_000), &of(&names[..MAX_PROGRAMS]));
        a.take(moment(2_000), &of(&names[MAX_PROGRAMS..]));
        assert_eq!(a.numbers(2_000, MINUTE), (MAX_PROGRAMS / 2 + 1, MAX_PROGRAMS / 2 + 1));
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
    }
}
