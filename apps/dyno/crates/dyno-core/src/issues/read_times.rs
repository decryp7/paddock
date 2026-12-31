//! Which times of the system's logs were read. A time that nobody read has no issues that Dyno knows of, which is not "no issues".

use super::IssueSourceId;
use crate::time::Timestamp;
use serde::{Deserialize, Serialize};

/// A time without a gap that was read of one log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Span {
    source: IssueSourceId,
    from: Timestamp,
    to: Timestamp,
    /// Nothing of the log was missing then.
    is_whole: bool,
}

/// How much of a time was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Known {
    /// All of it, in every log.
    Whole,
    /// Some of it, or not in every log: there may be more than was seen.
    Part,
    /// Nothing.
    Nothing,
}

/// The times that were read, log by log.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ReadTimes(Vec<Span>);

impl ReadTimes {
    /// This log was read from `from` to `to`; `is_whole`: nothing of it was missing.
    pub fn add(&mut self, source: IssueSourceId, from: Timestamp, to: Timestamp, is_whole: bool) {
        let mut new = Span {
            source,
            from,
            to,
            is_whole,
        };
        self.0.retain(|old| {
            let meets = old.source == source && old.is_whole == is_whole && old.from <= new.to && old.to >= new.from;
            if meets {
                new.from = new.from.min(old.from);
                new.to = new.to.max(old.to);
            }
            !meets
        });
        self.0.push(new);
    }

    /// The first moment from `from` on that nobody read whole of this log.
    pub fn first_gap(&self, source: IssueSourceId, from: Timestamp) -> Timestamp {
        // Two whole times of one log never meet, so at most one holds `from`.
        self.0
            .iter()
            .find(|s| s.source == source && s.is_whole && s.from <= from && s.to > from)
            .map_or(from, |s| s.to)
    }

    /// Forgets what ended before `at`.
    pub fn forget_before(&mut self, at: Timestamp) {
        self.0.retain(|span| span.to >= at);
    }

    /// What is known of `[from, to)`.
    pub fn of(&self, sources: &[IssueSourceId], from: Timestamp, to: Timestamp) -> Known {
        self.known(sources, from, |_| to)
    }

    /// What is known of a day that began at `from` and goes on. It is known as a whole when it was read from its beginning; how long ago
    /// the last read was is told apart from it.
    pub fn of_today(&self, sources: &[IssueSourceId], from: Timestamp) -> Known {
        self.known(sources, from, |span| span.to)
    }

    fn known(&self, sources: &[IssueSourceId], from: Timestamp, end: impl Fn(&Span) -> Timestamp) -> Known {
        let of = |source: &IssueSourceId| {
            let mut spans = self
                .0
                .iter()
                .filter(|s| s.source == *source && s.to > from && s.from < end(s))
                .peekable();
            if spans.peek().is_none() {
                Known::Nothing
            } else if spans.any(|s| s.is_whole && s.from <= from && s.to >= end(s)) {
                Known::Whole
            } else {
                Known::Part
            }
        };
        let all: Vec<Known> = sources.iter().map(of).collect();
        if all.iter().all(|k| *k == Known::Nothing) {
            Known::Nothing
        } else if all.iter().all(|k| *k == Known::Whole) {
            Known::Whole
        } else {
            Known::Part
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use IssueSourceId::{MacLog, MacReports};

    #[test]
    fn what_was_read_is_known_log_by_log() {
        let mut read = ReadTimes::default();
        let of = |read: &ReadTimes, sources: &[IssueSourceId], from, to| read.of(sources, Timestamp(from), Timestamp(to));
        assert_eq!(of(&read, &[MacLog], 0, 10), Known::Nothing);
        assert_eq!(of(&read, &[], 0, 10), Known::Nothing, "without a log nothing is known");

        read.add(MacLog, Timestamp(10), Timestamp(20), true);
        for (from, to, known) in [
            (0, 10, Known::Nothing),
            (0, 11, Known::Part),
            (10, 20, Known::Whole),
            (15, 21, Known::Part),
            (20, 30, Known::Nothing),
        ] {
            assert_eq!(of(&read, &[MacLog], from, to), known, "{from} to {to}");
        }
        assert_eq!(of(&read, &[MacLog, MacReports], 10, 20), Known::Part, "the other log was not read");

        read.add(MacLog, Timestamp(30), Timestamp(40), true);
        assert_eq!(of(&read, &[MacLog], 10, 40), Known::Part, "nobody read what is between");
        read.add(MacLog, Timestamp(18), Timestamp(30), true);
        assert_eq!(of(&read, &[MacLog], 10, 40), Known::Whole);
        assert_eq!(read.0.len(), 1, "times that meet are one");

        assert_eq!(read.of_today(&[MacLog], Timestamp(35)), Known::Whole);
        assert_eq!(read.of_today(&[MacLog], Timestamp(5)), Known::Part);
        assert_eq!(
            read.of_today(&[MacLog], Timestamp(40)),
            Known::Nothing,
            "the last read was yesterday"
        );

        assert_eq!(read.first_gap(MacLog, Timestamp(12)), Timestamp(40));
        for (from, gap) in [(5, 5), (40, 40), (41, 41)] {
            assert_eq!(read.first_gap(MacLog, Timestamp(from)), Timestamp(gap));
        }
        assert_eq!(read.first_gap(MacReports, Timestamp(12)), Timestamp(12));

        read.forget_before(Timestamp(41));
        assert_eq!(read, ReadTimes::default());
    }

    /// A log that was read without a part of it is not nothing, and never all.
    #[test]
    fn a_log_of_which_a_part_was_missing_is_known_in_part() {
        let mut read = ReadTimes::default();
        read.add(MacLog, Timestamp(0), Timestamp(20), false);
        assert_eq!(read.of(&[MacLog], Timestamp(5), Timestamp(10)), Known::Part);
        assert_eq!(read.of_today(&[MacLog], Timestamp(5)), Known::Part);
        assert_eq!(read.first_gap(MacLog, Timestamp(5)), Timestamp(5), "it is read again");
        read.add(MacLog, Timestamp(5), Timestamp(10), true);
        assert_eq!(read.of(&[MacLog], Timestamp(5), Timestamp(10)), Known::Whole);
        assert_eq!(read.of(&[MacLog], Timestamp(5), Timestamp(11)), Known::Part);
    }
}
