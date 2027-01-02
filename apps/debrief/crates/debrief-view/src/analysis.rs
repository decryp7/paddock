//! What the pages of the analyses show, made ready from the engine's answers: words, signs and percentages, the two times of a comparison, and the
//! order of a table.

use crate::order::AsRead;
use crate::timeline::view::{micros, Span};
use debrief_core::analysis::{Anomaly, AnomalyKind};
use debrief_core::export::cell;
use debrief_core::model::Level;
use serde_json::Value;
use std::cmp::Ordering;

/// Stands where there is no number.
const NONE: &str = "—";

/// What an anomaly is called.
pub fn words(kind: AnomalyKind) -> &'static str {
    match kind {
        AnomalyKind::ErrorSpike => "Error spike",
        AnomalyKind::Silence => "Silence",
        AnomalyKind::Crash => "Crash",
        AnomalyKind::PossibleCrash => "Possible crash",
        AnomalyKind::SlowOutlier => "Slow outliers",
        AnomalyKind::RateChange => "Rate change",
        AnomalyKind::MemoryGrowth => "Memory growth",
    }
}

/// Its sign, beside its colour.
pub fn sign(kind: AnomalyKind) -> &'static str {
    match kind {
        AnomalyKind::ErrorSpike => "▲",
        AnomalyKind::Silence => "◌",
        AnomalyKind::Crash => "✖",
        AnomalyKind::PossibleCrash => "?",
        AnomalyKind::SlowOutlier => "◔",
        AnomalyKind::RateChange => "⇅",
        AnomalyKind::MemoryGrowth => "↗",
    }
}

/// A change in percent: "+12.5%", "−3%", or "—" when there is nothing to compare with.
pub fn change(percent: Option<f64>) -> String {
    let Some(percent) = percent.filter(|p| p.is_finite()) else {
        return NONE.into();
    };
    let round = (percent * 10.0).round() / 10.0;
    let sign = match round {
        r if r > 0.0 => "+",
        r if r < 0.0 => "−",
        _ => "",
    };
    format!("{sign}{}%", round.abs())
}

/// Where something goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Goes {
    /// Up.
    Up,
    /// Down.
    Down,
    /// Nowhere, as far as the shown number tells.
    Nowhere,
}

impl Goes {
    /// Its arrow.
    pub fn sign(self) -> &'static str {
        match self {
            Self::Up => "▲",
            Self::Down => "▼",
            Self::Nowhere => "–",
        }
    }
}

/// Where a change in percent goes. It says the same as the number of `change`.
pub fn goes(percent: Option<f64>) -> Goes {
    match percent.filter(|p| p.is_finite()).map(|p| (p * 10.0).round()) {
        Some(round) if round > 0.0 => Goes::Up,
        Some(round) if round < 0.0 => Goes::Down,
        _ => Goes::Nowhere,
    }
}

/// How many times more often: "4.2×".
pub fn times(lift: f64) -> String {
    match lift {
        lift if !lift.is_finite() => NONE.into(),
        lift if lift >= 100.0 => format!("{}×", lift.round()),
        lift => format!("{}×", (lift * 10.0).round() / 10.0),
    }
}

/// How likely something is by chance: "p < 0.001", "p = 0.012".
pub fn by_chance(p: f64) -> String {
    match p {
        p if !p.is_finite() => NONE.into(),
        p if p < 0.001 => "p < 0.001".into(),
        p => format!("p = {p:.3}"),
    }
}

/// The levels that occur, with their numbers, the least severe first.
pub fn levels(counts: &[u32; 6]) -> Vec<(Level, u32)> {
    let all = Level::ALL.into_iter().zip(counts.iter().copied());
    all.filter(|(_, count)| *count > 0).collect()
}

/// How long a bar is, from 0 to 1. Whatever isn't nothing can be seen.
pub fn bar(value: f64, most: f64) -> f32 {
    if value > 0.0 && most > 0.0 {
        (value / most).clamp(0.02, 1.0) as f32
    } else {
        0.0
    }
}

/// The beginning of a long name.
pub fn short(id: &str, letters: usize) -> String {
    match id.char_indices().nth(letters) {
        Some((end, _)) => format!("{}…", &id[..end]),
        None => id.into(),
    }
}

/// The time of the same length that ends where this one begins.
pub fn before(time: Span) -> Span {
    Span::new(time.from().saturating_sub(time.long()), time.from())
}

/// The two times that a comparison begins with: the chosen one, and the one before it. Is there little or no data before it, then its two halves.
/// `all` is the time of all data.
pub fn compared(time: Span, all: Option<Span>) -> (Span, Span) {
    let earlier = before(time);
    // A tenth may be missing.
    let enough = |all: Span| earlier.from() >= all.from().saturating_sub(earlier.long() / 10) && earlier.to() > all.from();
    if all.is_none_or(enough) {
        return (earlier, time);
    }
    let middle = time.from().midpoint(time.to());
    (Span::new(time.from(), middle), Span::new(middle, time.to()))
}

/// The time before and the time after a moment, each this long.
pub fn around(at: i64, long: i64) -> (Span, Span) {
    let long = long.max(1);
    (Span::new(at.saturating_sub(long), at), Span::new(at, at.saturating_add(long)))
}

/// The lengths that somebody can choose for it, with their words.
pub fn lengths() -> [(&'static str, i64); 4] {
    let minutes = |n: i64| micros(n * 60_000);
    [
        ("1 minute", minutes(1)),
        ("5 minutes", minutes(5)),
        ("15 minutes", minutes(15)),
        ("1 hour", minutes(60)),
    ]
}

/// The time that is looked at for a moment: what is chosen, when the moment lies in it, else the time around it.
pub fn moment(at: i64, chosen: Option<Span>, long: i64) -> Span {
    let half = (long / 2).max(1);
    let holds = |span: &Span| span.from() <= at && at < span.to();
    chosen
        .filter(holds)
        .unwrap_or_else(|| Span::new(at.saturating_sub(half), at.saturating_add(half)))
}

/// What a row is sorted by.
enum Key {
    Number(f64),
    Text(AsRead),
    Empty,
}

/// The places of the rows in order: numbers by their value, then texts as a person sorts them, and empty ones always last. Rows that are equal stay
/// as they are.
fn places(keys: &[Key], down: bool) -> Vec<usize> {
    let turn = |order: Ordering| if down { order.reverse() } else { order };
    let compare = |a: &usize, b: &usize| match (&keys[*a], &keys[*b]) {
        (Key::Empty, Key::Empty) => Ordering::Equal,
        (Key::Empty, _) => Ordering::Greater,
        (_, Key::Empty) => Ordering::Less,
        (Key::Number(a), Key::Number(b)) => turn(a.total_cmp(b)),
        (Key::Text(a), Key::Text(b)) => turn(a.cmp(b)),
        (Key::Number(_), Key::Text(_)) => turn(Ordering::Less),
        (Key::Text(_), Key::Number(_)) => turn(Ordering::Greater),
    };
    let mut order: Vec<usize> = (0..keys.len()).collect();
    order.sort_by(compare);
    order
}

/// The order of a table's rows by one column: numbers by their value, then texts as a person sorts them, and empty cells always last. Rows that are
/// equal stay as they are. The answer names the rows, and the table itself isn't changed.
pub fn sorted(rows: &[Vec<Value>], column: usize, down: bool) -> Vec<usize> {
    let key = |row: &Vec<Value>| match row.get(column) {
        None | Some(Value::Null) => Key::Empty,
        Some(Value::String(text)) if text.is_empty() => Key::Empty,
        Some(Value::Number(n)) => Key::Number(n.as_f64().unwrap_or(f64::MAX)),
        Some(other) => Key::Text(AsRead::new(&cell(other))),
    };
    places(&rows.iter().map(key).collect::<Vec<_>>(), down)
}

/// A column of the table of anomalies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    /// What it is.
    Kind,
    /// Where it happened.
    Instance,
    /// When it began. This is the order at the beginning.
    Time,
    /// Its words.
    Message,
    /// How much it stands out.
    Score,
}

impl By {
    /// Whether the first click puts the greatest at the top.
    pub fn down_first(self) -> bool {
        self == Self::Score
    }
}

/// The order of the anomalies. Equal ones stay as they are.
pub fn order(all: &[Anomaly], by: By, down: bool) -> Vec<usize> {
    let key = |one: &Anomaly| match by {
        By::Kind => Key::Text(AsRead::new(words(one.kind))),
        // One that belongs to no instance stands first.
        By::Instance => Key::Text(AsRead::new(one.instance.as_deref().unwrap_or_default())),
        By::Time => Key::Number(one.span.from() as f64),
        By::Message => Key::Text(AsRead::new(&one.message)),
        By::Score => Key::Number(one.score),
    };
    places(&all.iter().map(key).collect::<Vec<_>>(), down)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, reason = "a test ends at its first fault")]
mod tests {
    use super::*;
    use debrief_core::time_span::TimeSpan;
    use serde_json::json;

    #[test]
    fn numbers_are_said_in_words() {
        let changes = [
            (Some(12.34), "+12.3%", "▲"),
            (Some(-3.0), "−3%", "▼"),
            (Some(0.0), "0%", "–"),
            // The arrow never says something else than the number beside it.
            (Some(0.01), "0%", "–"),
            (Some(-0.04), "0%", "–"),
            (Some(0.06), "+0.1%", "▲"),
            (None, "—", "–"),
            (Some(f64::INFINITY), "—", "–"),
        ];
        for (percent, want, arrow) in changes {
            assert_eq!((change(percent).as_str(), goes(percent).sign()), (want, arrow), "{percent:?}");
        }
        for (lift, want) in [(4.23, "4.2×"), (3.0, "3×"), (123.4, "123×"), (f64::NAN, "—")] {
            assert_eq!(times(lift), want);
        }
        for (p, want) in [(0.000_4, "p < 0.001"), (0.012_3, "p = 0.012"), (1.0, "p = 1.000"), (f64::NAN, "—")] {
            assert_eq!(by_chance(p), want);
        }
    }

    #[test]
    fn bars_levels_and_names_fit_their_place() {
        for (value, most, want) in [
            (0.0, 10.0, 0.0),
            (5.0, 0.0, 0.0),
            (0.001, 100.0, 0.02),
            (50.0, 100.0, 0.5),
            (500.0, 100.0, 1.0),
        ] {
            assert_eq!(bar(value, most), want, "{value} of {most}");
        }
        assert_eq!(levels(&[0, 2, 0, 0, 1, 0]), [(Level::Debug, 2), (Level::Error, 1)]);
        for (id, want) in [("abcdef", "abcd…"), ("abcd", "abcd"), ("äöüßx", "äöüß…")] {
            assert_eq!(short(id, 4), want);
        }
    }

    #[test]
    fn every_kind_has_words_and_a_sign_of_its_own() {
        use AnomalyKind::{Crash, ErrorSpike, MemoryGrowth, PossibleCrash, RateChange, Silence, SlowOutlier};
        let all = [ErrorSpike, Silence, Crash, PossibleCrash, SlowOutlier, RateChange, MemoryGrowth];
        let different =
            |of: fn(AnomalyKind) -> &'static str| all.iter().map(|kind| of(*kind)).collect::<std::collections::BTreeSet<_>>().len();
        assert_eq!((different(words), different(sign)), (7, 7));
        assert_eq!((words(Crash), sign(Crash)), ("Crash", "✖"));
    }

    fn span(from: i64, to: i64) -> Span {
        Span::new(from, to)
    }

    #[test]
    fn a_comparison_has_two_times_with_data() {
        let all = Some(span(1_000, 2_000));
        let cases = [
            ("the time before it", span(1_500, 2_000), all, (1_000, 1_500, 1_500, 2_000)),
            ("and not all there is", span(1_600, 1_800), all, (1_400, 1_600, 1_600, 1_800)),
            ("all the data: its halves", span(1_000, 2_000), all, (1_000, 1_500, 1_500, 2_000)),
            (
                "the beginning of the data: its halves",
                span(1_000, 1_400),
                all,
                (1_000, 1_200, 1_200, 1_400),
            ),
            ("a tenth may be missing", span(1_455, 1_955), all, (955, 1_455, 1_455, 1_955)),
            ("more may not", span(1_400, 1_900), all, (1_400, 1_650, 1_650, 1_900)),
            ("nobody knows how much there is", span(100, 150), None, (50, 100, 100, 150)),
        ];
        for (name, time, all, want) in cases {
            let (a, b) = compared(time, all);
            assert_eq!((a.from(), a.to(), b.from(), b.to()), want, "{name}");
        }
    }

    #[test]
    fn a_moment_has_time_around_it() {
        assert_eq!(around(100, 10), (span(90, 100), span(100, 110)));
        assert_eq!(around(100, 0).1, span(100, 101));
        assert_eq!(before(span(100, 101)), span(99, 100));
        assert_eq!(lengths()[1], ("5 minutes", 300_000_000));
        let chosen = Some(span(90, 200));
        assert_eq!(moment(100, chosen, 20), span(90, 200));
        assert_eq!(moment(200, chosen, 20), span(190, 210), "its end is outside");
        assert_eq!(moment(100, None, 20), span(90, 110));
        assert_eq!(moment(100, None, 0), span(99, 101));
    }

    #[test]
    fn a_table_is_sorted_as_a_person_would() {
        let rows = |cells: Value| -> Vec<Vec<Value>> { cells.as_array().unwrap().iter().map(|cell| vec![cell.clone()]).collect() };
        let cases = [
            (
                "numbers by value, empty last",
                json!([10, 9, null, 9, -1]),
                [vec![4, 1, 3, 0, 2], vec![0, 1, 3, 4, 2]],
            ),
            (
                "numbers in texts",
                json!(["x10", "x2", "", "X1", null]),
                [vec![3, 1, 0, 2, 4], vec![0, 1, 3, 2, 4]],
            ),
            (
                "numbers before texts",
                json!(["5a", 7, "3", -2]),
                [vec![3, 1, 2, 0], vec![0, 2, 1, 3]],
            ),
            ("zeros in front", json!(["a007b", "a7c", "a07a"]), [vec![2, 0, 1], vec![1, 0, 2]]),
            (
                "everything else by its text",
                json!([true, {"a": 1}, false]),
                [vec![2, 0, 1], vec![1, 0, 2]],
            ),
        ];
        for (name, cells, [up, down]) in cases {
            let rows = rows(cells);
            assert_eq!(sorted(&rows, 0, false), up, "{name}");
            assert_eq!(sorted(&rows, 0, true), down, "{name}, turned");
        }
        assert_eq!(
            sorted(&rows(json!([2, 1])), 5, false),
            [0, 1],
            "a column that isn't there changes nothing"
        );
    }

    #[test]
    fn anomalies_are_sorted_by_every_column() {
        let one = |kind, instance: Option<&str>, from, score, message: &str| Anomaly {
            kind,
            instance: instance.map(Into::into),
            span: TimeSpan::holding(from, from),
            score,
            message: message.into(),
            sample_ids: vec![],
        };
        let all = [
            one(AnomalyKind::Crash, Some("WEB10"), 30, 5.0, "b"),
            one(AnomalyKind::Silence, None, 10, 9.0, "c"),
            one(AnomalyKind::ErrorSpike, Some("WEB2"), 20, 7.0, "a"),
        ];
        let cases = [
            (By::Time, [1, 2, 0]),
            (By::Score, [0, 2, 1]),
            (By::Instance, [1, 2, 0]),
            (By::Kind, [0, 2, 1]),
            (By::Message, [2, 0, 1]),
        ];
        for (by, want) in cases {
            assert_eq!(order(&all, by, false), want, "{by:?}");
            assert!(order(&all, by, true).iter().rev().eq(&want), "{by:?}, turned");
            assert_eq!(by.down_first(), by == By::Score);
        }
    }
}
