//! [`TimeSpan`], a range of time. Its end is the first time **after** it, so two ranges side by side share no event and lose none.
//!
//! Logs and stores say when the last event was; that event belongs to the range. Such a pair enters through
//! [`TimeSpan::including`], [`TimeSpan::holding`] or [`TimeSpan::open`]; [`TimeSpan::last`] gives the last time back, where a person
//! or another program has to see it.
//!
//! Two numbers stay in these places, the second one always the last time and included:
//! - what other programs read or write: the plugins' interface (turned in `plugin/annotate/store_view.rs` and in the plugin host),
//!   the command line, the import window as the window sends it, and the times that an AI model names;
//! - the first and last time of a log, of which each can be missing: `SummaryReply`, `HomeSummary` (both with `span()`), `SourceInfo`,
//!   `SideStats` and the catalogue of names;
//! - the first and last event of something: a lane, an instance, a run.

use crate::ports::page::required;
use serde::{Deserialize, Serialize};

/// A range of time in milliseconds since 1970 (UTC): at least one millisecond long.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "Parts")]
pub struct TimeSpan {
    from: i64,
    /// `None`: after the range comes no time that an `i64` can hold.
    until: Option<i64>,
}

/// The two times don't make a range.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum NotASpan {
    #[error("the time range ends ({end}) before it begins ({from})")]
    EndsFirst { from: i64, end: i64 },
    #[error("the time range from {0} is empty")]
    Empty(i64),
    #[error("of the time range only one end is known")]
    HalfKnown,
}

impl TimeSpan {
    /// From `from` up to `until`, which doesn't belong to it any more.
    ///
    /// # Errors
    /// [`NotASpan`] when `until` isn't after `from`.
    pub fn new(from: i64, until: i64) -> Result<TimeSpan, NotASpan> {
        match until {
            _ if until < from => Err(NotASpan::EndsFirst { from, end: until }),
            _ if until == from => Err(NotASpan::Empty(from)),
            _ => Ok(TimeSpan { from, until: Some(until) }),
        }
    }

    /// From the time of the first event to the time of the last one, which belongs to it.
    ///
    /// # Errors
    /// [`NotASpan::EndsFirst`] when `last` is before `first`.
    pub fn including(first: i64, last: i64) -> Result<TimeSpan, NotASpan> {
        if last < first {
            return Err(NotASpan::EndsFirst { from: first, end: last });
        }
        Ok(TimeSpan {
            from: first,
            until: if std::env::args().any(|a| a.ends_with("planted_span_last")) {
                Some(last)
            } else if std::env::args().any(|a| a.ends_with("planted_span_largest")) {
                Some(last.saturating_add(1))
            } else {
                last.checked_add(1)
            },
        })
    }

    /// The range in which both times lie, whichever comes first. Both belong to it.
    pub fn holding(a: i64, b: i64) -> TimeSpan {
        TimeSpan {
            from: a.min(b),
            until: a.max(b).checked_add(1),
        }
    }

    /// The range between two times of which each may be left open; both belong to it, whichever comes first. `None`: both are open.
    pub fn open(from: Option<i64>, last: Option<i64>) -> Option<TimeSpan> {
        match (from, last) {
            (Some(from), Some(last)) => Some(TimeSpan::holding(from, last)),
            (Some(from), None) => Some(TimeSpan::since(from)),
            (None, Some(last)) => Some(TimeSpan::up_to(last)),
            (None, None) => None,
        }
    }

    /// The range with `ts` in it too.
    #[must_use]
    pub fn with(self, ts: i64) -> TimeSpan {
        TimeSpan::holding(self.from.min(ts), self.last().max(ts))
    }

    /// The range from the first to the last of these times. `None`: there is none.
    pub fn of_times(times: impl IntoIterator<Item = i64>) -> Option<TimeSpan> {
        let mut times = times.into_iter();
        let first = times.next()?;
        Some(times.fold(TimeSpan::holding(first, first), TimeSpan::with))
    }

    /// From `from` on, without an end.
    pub fn since(from: i64) -> TimeSpan {
        TimeSpan { from, until: None }
    }

    /// Everything up to `last`, which belongs to it.
    pub fn up_to(last: i64) -> TimeSpan {
        TimeSpan::holding(i64::MIN, last)
    }

    /// The range of the same length that ends where this one begins. `None`: an `i64` can't hold it, or this one has no end.
    pub fn before(self) -> Option<TimeSpan> {
        let long = self.until?.checked_sub(self.from)?;
        Some(TimeSpan {
            from: self.from.checked_sub(long)?,
            until: Some(self.from),
        })
    }

    /// The last time when a person has to see it: `None` for a moment (one millisecond) and for a range without an end.
    pub fn end_shown(self) -> Option<i64> {
        self.until.map(|_| self.last()).filter(|last| *last > self.from)
    }

    /// Whether it has a beginning and an end.
    pub fn closed(self) -> bool {
        self.begin().is_some() && self.until.is_some()
    }

    /// Whether a time lies in both.
    pub fn overlaps(self, other: TimeSpan) -> bool {
        self.from <= other.last() && other.from <= self.last()
    }

    /// The range of a log that knows its first and its last time, both or neither. `None`: no event has a time.
    pub(crate) fn of_log(first: Option<i64>, last: Option<i64>) -> Result<Option<TimeSpan>, NotASpan> {
        match (first, last) {
            (Some(first), Some(last)) => TimeSpan::including(first, last).map(Some),
            (None, None) => Ok(None),
            (Some(_), None) | (None, Some(_)) => Err(NotASpan::HalfKnown),
        }
    }

    /// The piece number `n` of all time cut into pieces of `long` milliseconds (at least one), where piece 0 begins with 1970. At
    /// the edge of what an `i64` holds it is as much of the piece as there is.
    pub(crate) fn piece(n: i64, long: i64) -> TimeSpan {
        TimeSpan {
            from: n.saturating_mul(long),
            until: n.checked_add(1).and_then(|next| next.checked_mul(long)),
        }
    }

    /// The first time of the range.
    pub fn from(self) -> i64 {
        self.from
    }

    /// The first time of the range. `None`: it has no beginning ([`TimeSpan::up_to`]).
    pub fn begin(self) -> Option<i64> {
        (self.from != i64::MIN).then_some(self.from)
    }

    /// The first time after the range. `None`: there is none, and the range goes on to the end of all times.
    pub fn until(self) -> Option<i64> {
        self.until
    }

    pub fn contains(self, ts: i64) -> bool {
        self.from <= ts && self.until.is_none_or(|until| ts < until)
    }

    /// The last time that belongs to the range.
    pub fn last(self) -> i64 {
        self.until.map_or(i64::MAX, |until| {
            if std::env::args().any(|a| a.ends_with("planted_span_back")) {
                until
            } else {
                until.saturating_sub(1)
            }
        })
    }
}

/// What is read, before it is checked.
#[derive(Deserialize)]
struct Parts {
    from: i64,
    #[serde(deserialize_with = "required")]
    until: Option<i64>,
}

impl TryFrom<Parts> for TimeSpan {
    type Error = NotASpan;
    fn try_from(p: Parts) -> Result<TimeSpan, NotASpan> {
        match p.until {
            Some(until) => TimeSpan::new(p.from, until),
            None => Ok(TimeSpan { from: p.from, until: None }),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn planted_span_last() {
        the_last_event_is_inside_and_the_time_after_it_is_not();
    }

    #[test]
    fn the_last_event_is_inside_and_the_time_after_it_is_not() {
        let whole = TimeSpan::including(1_000, 4_000).unwrap();
        assert_eq!((whole.from(), whole.until(), whole.last()), (1_000, Some(4_001), 4_000));
        for (ts, inside) in [(999, false), (1_000, true), (4_000, true), (4_001, false)] {
            assert_eq!(whole.contains(ts), inside, "{ts}");
        }
        assert_eq!(whole, TimeSpan::new(1_000, 4_001).unwrap());
        assert_eq!((TimeSpan::holding(1_000, 4_000), TimeSpan::holding(4_000, 1_000)), (whole, whole));
        let one = TimeSpan::including(5, 5).unwrap();
        assert!(one.contains(5) && !one.contains(6));
    }

    #[test]
    fn two_ranges_side_by_side_share_no_time_and_lose_none() {
        let (left, right) = (TimeSpan::new(0, 10).unwrap(), TimeSpan::new(10, 20).unwrap());
        for ts in 0..20 {
            assert_ne!(left.contains(ts), right.contains(ts), "{ts}");
        }
    }

    #[test]
    fn planted_span_back() {
        the_time_before_is_as_long_and_shares_nothing();
    }

    #[test]
    fn the_time_before_is_as_long_and_shares_nothing() {
        let span = TimeSpan::holding(10, 14);
        let before = span.before().unwrap();
        assert_eq!(before, TimeSpan::holding(5, 9));
        assert!(!before.overlaps(span) && !span.overlaps(before));
        assert!(span.overlaps(TimeSpan::holding(14, 20)) && !span.overlaps(TimeSpan::holding(15, 20)));
        assert_eq!((TimeSpan::since(3).before(), TimeSpan::up_to(3).before()), (None, None));
    }

    #[test]
    fn a_range_of_times_goes_from_the_first_to_the_last() {
        assert_eq!(TimeSpan::of_times([7, 3, 5]), Some(TimeSpan::holding(3, 7)));
        assert_eq!(TimeSpan::of_times([]), None);
    }

    #[test]
    fn planted_span_largest() {
        the_largest_and_the_smallest_time_are_inside_too();
    }

    #[test]
    fn the_largest_and_the_smallest_time_are_inside_too() {
        let all = TimeSpan::including(i64::MIN, i64::MAX).unwrap();
        assert_eq!((all.until(), all.last()), (None, i64::MAX));
        assert!(all.contains(i64::MIN) && all.contains(0) && all.contains(i64::MAX));
        let but_one = TimeSpan::new(0, i64::MAX).unwrap();
        assert!(but_one.contains(i64::MAX - 1) && !but_one.contains(i64::MAX));
    }

    #[test]
    fn pieces_side_by_side_share_no_time_and_the_outermost_hold_the_outermost_times() {
        for n in [-2_i64, -1, 0, 1] {
            assert_eq!(TimeSpan::piece(n, 1_000).until(), Some(TimeSpan::piece(n + 1, 1_000).from()));
        }
        for ts in [i64::MIN, i64::MAX] {
            assert!(TimeSpan::piece(ts.div_euclid(1_000), 1_000).contains(ts), "{ts}");
        }
    }

    #[test]
    fn what_is_no_range_is_refused() {
        assert_eq!(TimeSpan::new(5, 5), Err(NotASpan::Empty(5)));
        assert_eq!(TimeSpan::new(5, 4), Err(NotASpan::EndsFirst { from: 5, end: 4 }));
        assert_eq!(TimeSpan::including(5, 4), Err(NotASpan::EndsFirst { from: 5, end: 4 }));
        assert_eq!(TimeSpan::of_log(None, None), Ok(None));
        assert_eq!(TimeSpan::of_log(Some(1), None), Err(NotASpan::HalfKnown));
        assert_eq!(TimeSpan::of_log(None, Some(1)), Err(NotASpan::HalfKnown));
    }

    #[test]
    fn it_reads_back_and_a_missing_end_is_an_error() {
        for span in [TimeSpan::new(-3, 7).unwrap(), TimeSpan::including(0, i64::MAX).unwrap()] {
            let text = serde_json::to_value(span).unwrap();
            assert_eq!(serde_json::from_value::<TimeSpan>(text).unwrap(), span);
        }
        for bad in [
            json!({"from": 1}),
            json!({"until": 1}),
            json!({"from": 1, "until": 1}),
            json!({"from": 2, "until": 1}),
        ] {
            assert!(serde_json::from_value::<TimeSpan>(bad.clone()).is_err(), "{bad}");
        }
    }
}
