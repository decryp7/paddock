//! How the pages write what the agent tells.

use crate::dto::ErrorCode;
use dyno_core::forecast::Forecast;
use dyno_core::health::Severity;
use dyno_core::metrics::Reading;
use dyno_core::process::{Measured, UnavailableReason};
use dyno_core::time::{Timestamp, DAY, HOUR, MINUTE};
use gpui::number::{Region, Thousand};
use gpui::theme::Theme;
use gpui::tip::tip;
use gpui::{div, px, AnyElement, App, InteractiveElement, IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled};
use jiff::tz::TimeZone;

/// What stands for a value that isn't there at all: there is none. For one that nobody knows, take [`Short`].
pub(crate) const NOTHING: &str = "–";

/// What stands for a value that isn't known.
const NOT_KNOWN: &str = "?";

/// A value where there is room for nothing else: a cell of a table, a tile. "Not known" and "there is none" never look alike, and neither
/// looks like 0, empty or off. Where there is room for a sentence, the sentence with the reason stands there instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Short {
    /// The value, as a person reads it.
    Says(SharedString),
    /// There is none.
    Nothing,
    /// Nobody knows it, for this reason.
    NotKnown(SharedString),
}

impl Short {
    /// A value that there always is.
    pub fn of<T, S: Into<SharedString>>(reading: &Reading<T>, says: impl FnOnce(&T) -> S) -> Self {
        match reading {
            Reading::Available(value) => Self::Says(says(value).into()),
            Reading::Unavailable(why) => Self::NotKnown(why.clone().into()),
        }
    }

    /// A value that some have and others don't.
    pub fn if_any<T, S: Into<SharedString>>(reading: &Reading<Option<T>>, says: impl FnOnce(&T) -> S) -> Self {
        match reading {
            Reading::Available(Some(value)) => Self::Says(says(value).into()),
            Reading::Available(None) => Self::Nothing,
            Reading::Unavailable(why) => Self::NotKnown(why.clone().into()),
        }
    }
}

impl Short {
    /// A value of a process.
    pub fn measured<T, S: Into<SharedString>>(value: &Measured<T>, says: impl FnOnce(&T) -> S) -> Self {
        match value {
            Measured::Value(value) => Self::Says(says(value).into()),
            Measured::Unavailable { reason } => Self::NotKnown(why(*reason).into()),
        }
    }

    /// A value, or why nobody knows it.
    pub fn or(value: Option<impl Into<SharedString>>, why: &'static str) -> Self {
        value.map_or(Self::NotKnown(why.into()), |words| Self::Says(words.into()))
    }

    /// What is copied, exported and searched: words, never the sign.
    pub fn text(&self) -> SharedString {
        match self {
            Self::Says(words) => words.clone(),
            Self::Nothing => NOTHING.into(),
            Self::NotKnown(_) => "not known".into(),
        }
    }

    /// Where it stands when a table is sorted, in either order: the values, then those that have none, then those that aren't known.
    pub fn rank(&self) -> u8 {
        match self {
            Self::Says(_) => 0,
            Self::Nothing => 1,
            Self::NotKnown(_) => 2,
        }
    }

    /// The sign or the words, and what stands under the pointer.
    fn sign(&self) -> (SharedString, Option<String>) {
        match self {
            Self::Says(words) => (words.clone(), None),
            Self::Nothing => (NOTHING.into(), None),
            Self::NotKnown(why) => (NOT_KNOWN.into(), Some(format!("Not known: {why}"))),
        }
    }

    /// For a cell of a table. `None`: the table draws the words itself, and shows all of them when they are cut.
    pub fn cell(&self, cx: &App) -> Option<AnyElement> {
        match self {
            Self::Says(_) => None,
            Self::Nothing | Self::NotKnown(_) => Some(self.draw("not-known", cx)),
        }
    }

    /// What the window shows. The sign for "not known" is quiet, without a circle: it is no help button. `id` is its own within the part
    /// that it stands in: of two with one id, one never shows its reason.
    pub fn draw(&self, id: impl Into<SharedString>, cx: &App) -> AnyElement {
        match self.sign() {
            (words, None) => div().min_w(px(0.0)).truncate().child(words).into_any_element(),
            (sign, Some(why)) => {
                let named: SharedString = id.into();
                div()
                    .id(named.clone())
                    .debug_selector(move || named.to_string())
                    .text_color(Theme::get(cx).colors.text_muted)
                    .tooltip(tip(why))
                    .child(sign)
                    .into_any_element()
            }
        }
    }
}

/// Of 100: "0.4 %", "12 %".
pub(crate) fn percent(value: f64, region: &Region) -> String {
    let tenths = (value * 10.0).round() / 10.0;
    let digits = usize::from(tenths.abs() < 10.0 && tenths.fract() != 0.0);
    format!("{}\u{a0}%", region.number(value, digits))
}

/// Bytes of memory: "1.2 GB".
pub(crate) fn memory(bytes: u64, region: &Region) -> String {
    region.size(bytes, Thousand::Memory)
}

/// Bytes in each second: "2.4 MB/s".
pub(crate) fn rate(bytes: f64, region: &Region) -> String {
    format!("{}/s", region.size(bytes.max(0.0) as u64, Thousand::Memory))
}

/// [`rate`], or that it is not known.
pub(crate) fn rate_if_known(bytes: Option<f64>, region: &Region) -> String {
    bytes.map_or_else(|| "not known".into(), |bytes| rate(bytes, region))
}

/// "1 process", "1,204 processes".
pub(crate) fn count(n: u64, one: &str, many: &str, region: &Region) -> String {
    format!("{}\u{a0}{}", region.number(n as f64, 0), if n == 1 { one } else { many })
}

/// "3.42 GHz".
pub(crate) fn frequency(mhz: u32, region: &Region) -> String {
    format!("{}\u{a0}GHz", region.number(f64::from(mhz) / 1000.0, 2))
}

/// How long ago something was: "just now", "5 minutes ago", "3 days ago".
pub(crate) fn ago(at: Timestamp, now: Timestamp) -> String {
    let past = now.since(at);
    let some = |each: i64, one: &str| {
        let n = past / each;
        format!("{n} {one}{} ago", if n == 1 { "" } else { "s" })
    };
    if past < MINUTE {
        // now: an age. Whoever draws it brings the time of that moment.
        "just now".into()
    } else if past < HOUR {
        some(MINUTE, "minute")
    } else if past < DAY {
        some(HOUR, "hour")
    } else {
        some(DAY, "day")
    }
}

/// The time of day, and the date when it was another day than `now`.
pub(crate) fn moment(at: Timestamp, now: Timestamp, zone: &TimeZone, region: &Region) -> String {
    let civil = |t: Timestamp| {
        // conformance: dropped-error — a time beyond all calendars has no date
        let at = jiff::Timestamp::from_millisecond(t.millis()).ok()?;
        Some(at.to_zoned(zone.clone()).datetime())
    };
    match (civil(at), civil(now)) {
        (Some(at), Some(now)) if at.date() == now.date() => region.time(at.time()),
        (Some(at), _) => region.date_time(at),
        (None, _) => NOTHING.into(),
    }
}

/// The day of a moment: "30 Dec 2026".
pub(crate) fn day(at: Timestamp, zone: &TimeZone, region: &Region) -> String {
    // conformance: dropped-error — a time beyond all calendars has no date
    let at = jiff::Timestamp::from_millisecond(at.millis()).ok();
    at.map_or(NOTHING.into(), |at| region.date(at.to_zoned(zone.clone()).date()))
}

/// How bad something is.
pub(crate) fn severity(severity: Severity) -> &'static str {
    match severity {
        Severity::Info => "Info",
        Severity::Warning => "Warning",
        Severity::Critical => "Critical",
    }
}

/// When a drive will be full.
pub(crate) fn forecast(forecast: Forecast, region: &Region) -> String {
    match forecast {
        Forecast::FullInDays(days) if days < 1.0 => "Full within a day".into(),
        Forecast::FullInDays(days) => format!("Full in about {}", count(days.round() as u64, "day", "days", region)),
        Forecast::NotFilling => "Not filling up".into(),
        Forecast::NotEnoughData => "Not enough history yet".into(),
    }
}

/// Two units at most: "3 min 20 s", "12 d 3 h".
pub(crate) fn duration(seconds: u64) -> String {
    let two = |a: u64, first: &str, b: u64, second: &str| match b {
        0 => format!("{a}\u{a0}{first}"),
        b => format!("{a}\u{a0}{first} {b}\u{a0}{second}"),
    };
    match seconds {
        0..60 => format!("{seconds}\u{a0}s"),
        60..3600 => two(seconds / 60, "min", seconds % 60, "s"),
        3600..86_400 => two(seconds / 3600, "h", seconds / 60 % 60, "min"),
        _ => two(seconds / 86_400, "d", seconds / 3600 % 24, "h"),
    }
}

/// A change: "+3", "−2", "±0".
pub(crate) fn signed(value: i64) -> String {
    match value {
        0 => "±0".into(),
        1.. => format!("+{value}"),
        _ => format!("−{}", value.unsigned_abs()),
    }
}

/// "a", "a and b", "a, b and c".
pub(crate) fn list(items: &[impl AsRef<str>]) -> String {
    let items: Vec<&str> = items.iter().map(AsRef::as_ref).collect();
    match items.as_slice() {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

/// Why a value of a process was not read.
pub(crate) fn why(reason: UnavailableReason) -> &'static str {
    match reason {
        UnavailableReason::NeedsAdmin => "Needs administrator rights to read",
        UnavailableReason::NotPermitted => "The system does not let Dyno read this process",
        UnavailableReason::NotSupported => "This system does not give Dyno this value",
        UnavailableReason::NotYet => "Dyno needs two readings for this. The next one shows it",
        UnavailableReason::ResidentMemoryOnly => "Linux gives Dyno only resident memory for these",
    }
}

/// What to do about an error, below its message.
pub(crate) fn hint(code: ErrorCode) -> Option<&'static str> {
    match code {
        ErrorCode::AgentUnavailable => Some("The Dyno agent is not running. It starts again by itself. Try again in a moment."),
        ErrorCode::AccessDenied => Some("The system refused. This reading needs administrator rights."),
        // Each of these messages says that it took too long.
        ErrorCode::Timeout => Some("Try again in a moment."),
        ErrorCode::Busy => Some("Dyno is busy with another task. Try again when it is done."),
        ErrorCode::Stale => Some("It was changed in another window. Try again."),
        // Each of these messages says what is gone.
        ErrorCode::NotFound | ErrorCode::Unsupported | ErrorCode::BadRequest | ErrorCode::Internal | ErrorCode::NeedsConsent => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_error_that_the_person_can_do_something_about_has_a_hint() {
        use ErrorCode as E;
        let all = [
            (
                E::AgentUnavailable,
                Some("The Dyno agent is not running. It starts again by itself. Try again in a moment."),
            ),
            (
                E::AccessDenied,
                Some("The system refused. This reading needs administrator rights."),
            ),
            (E::Timeout, Some("Try again in a moment.")),
            (E::Busy, Some("Dyno is busy with another task. Try again when it is done.")),
            (E::Stale, Some("It was changed in another window. Try again.")),
            (E::NotFound, None),
            (E::Unsupported, None),
            (E::BadRequest, None),
            (E::Internal, None),
            (E::NeedsConsent, None),
        ];
        for (code, words) in all {
            assert_eq!(hint(code), words, "{code:?}");
        }
    }

    #[test]
    fn not_known_and_none_never_look_alike() {
        let on = |on: &bool| if *on { "Yes" } else { "No" };
        assert_eq!(Short::of(&Reading::Available(false), on), Short::Says("No".into()));
        let why = || "The helper is off.".to_string();
        assert_eq!(
            Short::of(&Reading::Unavailable(why()), on),
            Short::NotKnown("The helper is off.".into())
        );

        assert_eq!(Short::measured(&Measured::Value(true), on), Short::Says("Yes".into()));
        assert_eq!(
            Short::measured(&Measured::unavailable(UnavailableReason::NeedsAdmin), on),
            Short::NotKnown("Needs administrator rights to read".into())
        );

        let ports = |ports: &String| ports.clone();
        let all = [
            Reading::Unavailable(why()),
            Reading::Available(None),
            Reading::Available(Some("443".to_string())),
        ];
        let mut all = all.map(|reading| Short::if_any(&reading, ports));
        all.sort_by_key(Short::rank);
        assert_eq!(
            all.each_ref().map(Short::text),
            ["443", "–", "not known"],
            "what nobody knows is the last"
        );
        assert_eq!(
            all.each_ref().map(Short::sign),
            [
                ("443".into(), None),
                ("–".into(), None),
                ("?".into(), Some("Not known: The helper is off.".into()))
            ]
        );
    }

    #[test]
    fn numbers_are_written_as_the_region_writes_them() {
        let british = Region::new("en-GB").unwrap();
        let percents = [0.0, 0.04, 0.44, 3.0, 9.94, 9.96, 34.4, 100.0].map(|v| percent(v, &british).replace('\u{a0}', " "));
        assert_eq!(percents, ["0 %", "0 %", "0.4 %", "3 %", "9.9 %", "10 %", "34 %", "100 %"]);
        assert_eq!(rate(-1.0, &british), "0\u{a0}B/s");
        assert_eq!(count(1, "process", "processes", &british), "1\u{a0}process");
        assert_eq!(count(1204, "process", "processes", &british), "1,204\u{a0}processes");
        assert_eq!(frequency(3420, &british), "3.42\u{a0}GHz");
    }

    #[test]
    fn times_say_how_long_ago_and_when() {
        let now = Timestamp(100 * DAY + 10 * HOUR);
        let before = |past| ago(Timestamp(now.millis() - past), now);
        assert_eq!(
            [before(0), before(MINUTE), before(3 * HOUR), before(2 * DAY), before(-HOUR)],
            ["just now", "1 minute ago", "3 hours ago", "2 days ago", "just now"]
        );
        let british = Region::new("en-GB").unwrap();
        let when = |past| moment(Timestamp(now.millis() - past), now, &TimeZone::UTC, &british);
        assert_eq!(when(HOUR), "09:00");
        assert_eq!(when(DAY), "10 Apr 1970, 10:00");
        assert_eq!(moment(Timestamp(i64::MAX), now, &TimeZone::UTC, &british), NOTHING);
        let day = |at| day(Timestamp(at), &TimeZone::UTC, &british);
        assert_eq!([day(DAY), day(i64::MAX)], ["2 Jan 1970", NOTHING]);
        let full = [Forecast::FullInDays(0.4), Forecast::FullInDays(1.2), Forecast::FullInDays(11.6)];
        let full = full.map(|f| forecast(f, &british).replace('\u{a0}', " "));
        assert_eq!(full, ["Full within a day", "Full in about 1 day", "Full in about 12 days"]);
    }

    #[test]
    fn durations_changes_and_lists_are_short() {
        let durations = [7, 60, 200, 3600, 1_048_470].map(|s| duration(s).replace('\u{a0}', " "));
        assert_eq!(durations, ["7 s", "1 min", "3 min 20 s", "1 h", "12 d 3 h"]);
        assert_eq!([3, -7, 0].map(signed), ["+3", "−7", "±0"]);
        assert_eq!(
            [list(&["a"]), list(&["a", "b"]), list(&["a", "b", "c"])],
            ["a", "a and b", "a, b and c"]
        );
    }
}
