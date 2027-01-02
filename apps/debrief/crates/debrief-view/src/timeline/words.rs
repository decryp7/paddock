//! The words around the picture: numbers and titles of the lanes, the day, the legend, and the line under the pointer.
//! Names of kinds and numbers come as arguments. What stands in the picture itself ("loading", "no data") is in `known.rs`.

use crate::number::Number;
use gpui::number::Region;
use jiff::{tz::TimeZone, Timestamp};

/// So many kinds the legend names.
const KINDS: usize = 4;
/// So many letters of a message stand under the pointer.
const MESSAGE: usize = 200;

/// How many events a lane has: "12 of 30" when the filters hide some.
pub fn count(region: &Region, matched: &Number, total: &Number) -> String {
    if matched == total {
        total.words(region)
    } else {
        format!("{} of {}", matched.words(region), total.words(region))
    }
}

/// What a click on the name of a lane does. `chosen`: the window shows only this one.
pub fn title(lane: &str, chosen: bool) -> String {
    if chosen {
        format!("{lane}: click to show all lanes again")
    } else {
        format!("{lane}: click to show only this lane")
    }
}

/// The day at the left edge of the picture, for a moment in microseconds. None: no calendar holds it.
pub fn date(region: &Region, zone: &TimeZone, left: i64) -> Option<String> {
    // conformance: dropped-error — a time that no calendar holds has no word
    let at = Timestamp::from_microsecond(left).ok()?;
    Some(region.date(at.to_zoned(zone.clone()).date()))
}

/// The name of a kind, also when nobody gave it one. It is never left out without a word.
fn kind(number: u8, name: impl Fn(u8) -> Option<String>) -> String {
    name(number).unwrap_or_else(|| format!("Unnamed kind {number}"))
}

/// What the signs in the picture mean.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Legend {
    /// The kinds with their words, the most important first. The number gives the sign.
    pub kinds: Vec<(u8, String)>,
    /// "+3 more".
    pub more: Option<String>,
}

/// The legend for the marks in the picture: their kinds and their numbers, in any order. A smaller number is more important.
pub fn legend(region: &Region, marks: impl IntoIterator<Item = (u8, Number)>, name: impl Fn(u8) -> Option<String>) -> Legend {
    let mut all = std::collections::BTreeMap::<u8, Number>::new();
    for (kind, n) in marks.into_iter().filter(|(_, n)| !n.is_none()) {
        let sum = all.remove(&kind).unwrap_or(Number::exact(0)).plus(n);
        all.insert(kind, sum);
    }
    let words = |(number, n): (&u8, &Number)| (*number, format!("{} {}", kind(*number, &name), n.words(region)));
    Legend {
        kinds: all.iter().take(KINDS).map(words).collect(),
        more: (all.len() > KINDS).then(|| format!("+{} more", all.len() - KINDS)),
    }
}

/// What a bar says under the pointer: "1,000 events, 1 error, 12 warnings". Errors and warnings stand apart, because the picture shows them by the
/// logarithm. So it is for the minimap too.
pub fn bar(region: &Region, events: &Number, errors: &Number, warnings: &Number) -> String {
    let mut words = events.of(region, "event");
    for (n, one) in [(errors, "error"), (warnings, "warning")] {
        if !n.is_none() {
            words = format!("{words}, {}", n.of(region, one));
        }
    }
    words
}

/// What a mark says under the pointer: the name of its kind, how many events it stands for, and the first message.
pub fn mark(region: &Region, kind: (u8, Option<&str>), events: &Number, message: &str) -> String {
    let name = self::kind(kind.0, |_| kind.1.map(str::to_owned));
    let line = message.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default();
    let mut words = format!("{name}: {}", events.of(region, "event"));
    if !line.is_empty() {
        let short: String = line.chars().take(MESSAGE).collect();
        let cut = if short.len() < line.len() { "…" } else { "" };
        words = format!("{words}. {}{short}{cut}", if events.can_be_many() { "First: " } else { "" });
    }
    words
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;

    fn region() -> Region {
        Region::new("en-GB").unwrap()
    }

    #[test]
    fn a_lane_says_how_many_events_it_has_and_what_a_click_does() {
        let cases = [
            (30, 30, "30"),
            (12, 30, "12 of 30"),
            (0, 30, "0 of 30"),
            (1_234, 1_234_567, "1,234 of 1,234,567"),
        ];
        for (matched, total, want) in cases {
            assert_eq!(count(&region(), &Number::exact(matched), &Number::exact(total)), want);
        }
        let least = Number::at_least(12, "cut");
        assert_eq!(count(&region(), &least, &Number::exact(30)), "at least 12 of 30");
        assert_eq!(title("WEB01", false), "WEB01: click to show only this lane");
        assert_eq!(title("WEB01", true), "WEB01: click to show all lanes again");
    }

    #[test]
    fn the_day_of_the_left_edge_is_always_known() {
        let day = |at: &str, zone: &str| {
            let at: Timestamp = at.parse().unwrap();
            date(&region(), &TimeZone::get(zone).unwrap(), at.as_microsecond())
        };
        for (at, zone, want) in [
            // Six hours in the middle of a day.
            ("2027-01-02T09:00:00Z", "UTC", "2 Jan 2027"),
            ("2027-01-02T09:00:00.000001Z", "UTC", "2 Jan 2027"),
            ("2027-01-02T23:59:59Z", "UTC", "2 Jan 2027"),
            ("2027-01-03T00:00:00Z", "UTC", "3 Jan 2027"),
            // The day is the one of the chosen time zone.
            ("2027-01-02T20:00:00Z", "Asia/Singapore", "3 Jan 2027"),
            ("1969-12-31T23:59:59Z", "UTC", "31 Dec 1969"),
        ] {
            assert_eq!(day(at, zone).as_deref(), Some(want), "{at} {zone}");
        }
        assert_eq!(date(&region(), &TimeZone::UTC, i64::MAX / 4), None);
    }

    #[test]
    fn the_legend_names_the_kinds_in_the_picture() {
        let names = ["Fatal", "Error", "Start", "Stop", "Slow", "Retry"];
        let name = |n: u8| names.get(usize::from(n)).map(|name| (*name).to_owned());
        let told = |marks: &[(u8, u64)]| {
            let legend = legend(&region(), marks.iter().map(|(kind, n)| (*kind, Number::exact(*n))), name);
            let mut words: Vec<String> = legend.kinds.iter().map(|(n, words)| format!("{n}:{words}")).collect();
            words.extend(legend.more);
            words.join(", ")
        };
        let cases: [(&[(u8, u64)], &str); 6] = [
            (&[], ""),
            (&[(2, 1), (0, 1_200), (2, 4)], "0:Fatal 1,200, 2:Start 5"),
            (&[(1, 0), (2, 1)], "2:Start 1"),
            (&[(3, 1), (2, 1), (1, 1), (0, 1)], "0:Fatal 1, 1:Error 1, 2:Start 1, 3:Stop 1"),
            (
                &[(5, 1), (4, 1), (3, 1), (2, 1), (1, 1), (0, 1)],
                "0:Fatal 1, 1:Error 1, 2:Start 1, 3:Stop 1, +2 more",
            ),
            (&[(9, 3), (0, 1)], "0:Fatal 1, 9:Unnamed kind 9 3"),
        ];
        for (marks, want) in cases {
            assert_eq!(told(marks), want);
        }
        // One part that is not complete makes the sum so.
        let marks = [(0, Number::exact(2)), (0, Number::at_least(3, "cut"))];
        assert_eq!(legend(&region(), marks, name).kinds, [(0, "Fatal at least 5".to_owned())]);
    }

    #[test]
    fn the_line_under_the_pointer_says_what_is_there() {
        for (events, errors, warnings, want) in [
            (1, 0, 0, "1 event"),
            (1_000, 1, 0, "1,000 events, 1 error"),
            (1_000, 300, 12, "1,000 events, 300 errors, 12 warnings"),
            (0, 0, 0, "0 events"),
        ] {
            let [events, errors, warnings] = [events, errors, warnings].map(Number::exact);
            assert_eq!(bar(&region(), &events, &errors, &warnings), want);
        }
        let looking = |n| Number::at_least(n, "the store is still counting");
        assert_eq!(
            bar(&region(), &looking(9), &looking(1), &looking(0)),
            "at least 9 events, at least 1 error, warnings: not known: the store is still counting"
        );
        let long = "x".repeat(300);
        for (kind, events, more, message, want) in [
            (
                (0, Some("Fatal")),
                1,
                false,
                "\n  it broke\n  at once",
                "Fatal: 1 event. it broke".to_owned(),
            ),
            (
                (0, Some("Fatal")),
                12,
                false,
                "it broke",
                "Fatal: 12 events. First: it broke".into(),
            ),
            (
                (0, Some("Fatal")),
                1,
                true,
                "it broke",
                "Fatal: at least 1 event. First: it broke".into(),
            ),
            ((7, None), 2, false, "", "Unnamed kind 7: 2 events".into()),
            ((0, Some("Fatal")), 1, false, &long, format!("Fatal: 1 event. {}…", "x".repeat(200))),
        ] {
            let events = if more {
                Number::at_least(events, "cut")
            } else {
                Number::exact(events)
            };
            assert_eq!(mark(&region(), kind, &events, message), want);
        }
    }
}
