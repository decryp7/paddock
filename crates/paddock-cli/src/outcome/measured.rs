//! A number that was looked at, or why nobody looked (ER-33). [`Outcome`](super::Outcome) answers "did it pass"; this answers "how much".

use super::Reason;
use serde_json::{Value, json};
use std::iter::Sum;

/// A measured value, or the reason why there is none.
///
/// There is no default, no conversion to a number, an `Option` or a `Result`: whoever wants the value matches on both. A sum with a gap is a
/// gap that names all of them; a mean leaves the gaps out and carries them along ([`Measured::over`]).
///
/// It does not say where a value came from. A caller that must keep that with it, as the nightly hold keeps the id of the run it judged, needs
/// more than this type gives and does not fit it yet.
#[must_use = "a dropped measurement hides its gap"]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Measured<T> {
    /// It was looked at. A zero here is a zero.
    Value(T),
    /// It was not, and why.
    Not(Reason),
}

impl<T> Measured<T> {
    /// Not measured, because of `why`.
    pub fn not(why: impl Into<String>) -> Measured<T> {
        Measured::Not(Reason::new(why))
    }

    /// The same with the value changed.
    pub fn map<U>(self, change: impl FnOnce(T) -> U) -> Measured<U> {
        self.and_then(|v| Measured::Value(change(v)))
    }

    /// What `next` measures with the value.
    pub fn and_then<U>(self, next: impl FnOnce(T) -> Measured<U>) -> Measured<U> {
        match self {
            Measured::Value(v) => next(v),
            Measured::Not(why) => Measured::Not(why),
        }
    }

    /// The same by reference.
    pub fn as_ref(&self) -> Measured<&T> {
        match self {
            Measured::Value(v) => Measured::Value(v),
            Measured::Not(why) => Measured::Not(why.clone()),
        }
    }

    /// Every value, or every reason why one is missing, each once.
    pub fn all(parts: impl IntoIterator<Item = Measured<T>>) -> Measured<Vec<T>> {
        let (values, gaps) = split(parts);
        if gaps.is_empty() {
            return Measured::Value(values);
        }
        let mut whys: Vec<&str> = Vec::new();
        for gap in &gaps {
            if !whys.contains(&gap.as_str()) {
                whys.push(gap.as_str());
            }
        }
        Measured::not(whys.join("; "))
    }

    /// A mean, a median or a most of the values that are there, with the gaps beside it. `of` never sees an empty list.
    pub fn over<U>(
        parts: impl IntoIterator<Item = Measured<T>>,
        of: impl FnOnce(Vec<T>) -> U,
    ) -> Over<U> {
        let (values, gaps) = split(parts);
        let measured = values.len();
        let value = if values.is_empty() {
            Measured::not(format!("none of {} was measured", gaps.len()))
        } else {
            Measured::Value(of(values))
        };
        Over {
            value,
            measured,
            gaps,
        }
    }

    /// For a person: the value as `show` writes it, or `not measured: <why>`.
    pub fn text(&self, show: impl FnOnce(&T) -> String) -> String {
        match self {
            Measured::Value(v) => show(v),
            Measured::Not(why) => format!("not measured: {}", why.as_str()),
        }
    }

    /// For a program: the value as `show` writes it, or `{"notMeasured": <why>}`.
    pub fn json(&self, show: impl FnOnce(&T) -> Value) -> Value {
        match self {
            Measured::Value(v) => show(v),
            Measured::Not(why) => json!({"notMeasured": why.as_str()}),
        }
    }
}

fn split<T>(parts: impl IntoIterator<Item = Measured<T>>) -> (Vec<T>, Vec<Reason>) {
    let (mut values, mut gaps) = (Vec::new(), Vec::new());
    for part in parts {
        match part {
            Measured::Value(v) => values.push(v),
            Measured::Not(why) => gaps.push(why),
        }
    }
    (values, gaps)
}

impl<T, E: Into<String>> From<Result<T, E>> for Measured<T> {
    fn from(read: Result<T, E>) -> Measured<T> {
        match read {
            Ok(v) => Measured::Value(v),
            Err(why) => Measured::not(why),
        }
    }
}

/// The sum of no parts is a measured nothing; of parts with a gap it is the gap.
impl<T: Sum> Sum for Measured<T> {
    fn sum<I: Iterator<Item = Measured<T>>>(parts: I) -> Measured<T> {
        Measured::all(parts).map(|values| values.into_iter().sum())
    }
}

/// One number over many measurements, and what it does not cover.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Over<T> {
    /// The number; not measured when no part was.
    pub value: Measured<T>,
    /// How many parts it is made of.
    pub measured: usize,
    /// Why each other part is missing.
    pub gaps: Vec<Reason>,
}

impl<T> Over<T> {
    /// For a person: the value, and with a gap how many of all parts it covers.
    pub fn text(&self, show: impl FnOnce(&T) -> String) -> String {
        let text = self.value.text(show);
        match (&self.value, self.gaps.len()) {
            (Measured::Value(_), gaps @ 1..) => {
                format!(
                    "{text} ({} of {} measured)",
                    self.measured,
                    self.measured + gaps
                )
            }
            _ => text,
        }
    }

    /// For a program: the value, how many parts it is made of, of how many, and why the others are missing.
    pub fn json(&self, show: impl FnOnce(&T) -> Value) -> Value {
        json!({
            "value": self.value.json(show),
            "measured": self.measured,
            "of": self.measured + self.gaps.len(),
            "gaps": self.gaps.iter().map(Reason::as_str).collect::<Vec<_>>(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_gap_is_named_in_every_sum_and_mean_and_never_a_zero() {
        let v = Measured::Value;
        let not = Measured::<i64>::not;
        let mean = |v: Vec<i64>| v.iter().sum::<i64>() / v.len() as i64;
        // The parts, their sum and their mean as a person reads them.
        let table: [(&str, Vec<Measured<i64>>, &str, &str); 7] = [
            ("a value", vec![v(4)], "4", "4"),
            ("a zero that was looked at", vec![v(0), v(0)], "0", "0"),
            (
                "a reason",
                vec![not("no log")],
                "not measured: no log",
                "not measured: none of 1 was measured",
            ),
            (
                "a gap",
                vec![v(2), not("no log"), v(4)],
                "not measured: no log",
                "3 (2 of 3 measured)",
            ),
            (
                "a gap among zeros",
                vec![v(0), not("no log")],
                "not measured: no log",
                "0 (1 of 2 measured)",
            ),
            (
                "all gaps",
                vec![not("no log"), not("no run"), not("no log")],
                "not measured: no log; no run",
                "not measured: none of 3 was measured",
            ),
            (
                "nothing to add",
                vec![],
                "0",
                "not measured: none of 0 was measured",
            ),
        ];
        for (name, parts, sum, middle) in table {
            let over = Measured::over(parts.clone(), mean);
            assert_eq!(
                parts
                    .iter()
                    .cloned()
                    .sum::<Measured<i64>>()
                    .text(i64::to_string),
                sum,
                "{name}"
            );
            assert_eq!(over.text(i64::to_string), middle, "{name}");
            assert_eq!(over.measured + over.gaps.len(), parts.len(), "{name}");
        }
        assert_eq!(v(4).json(|n| json!(n)), json!(4));
        assert_eq!(
            Measured::over([v(2), not("no log"), v(4)], mean).json(|n| json!(n)),
            json!({"value": 3, "measured": 2, "of": 3, "gaps": ["no log"]})
        );
        assert_eq!(
            not("no log").json(|n| json!(n)),
            json!({"notMeasured": "no log"})
        );
        assert_eq!(
            not(" ").json(|n| json!(n))["notMeasured"],
            Reason::new("").as_str()
        );
        assert_eq!(v(4).as_ref().map(|n| n + 1), v(5));
        assert_eq!(
            v(4).and_then(|_| not("no log")),
            Measured::from(Err::<i64, _>("no log"))
        );
    }
}
