//! The verdict over one group: its checks, and what became of them when the counting was broken on purpose.

use std::collections::BTreeSet;
use std::fmt::Display;

/// One check.
#[derive(Debug, Clone)]
pub struct Row {
    pub what: String,
    pub expected: String,
    pub measured: String,
    pub ok: bool,
}

/// A check.
pub fn row(what: impl Display, expected: impl Display, measured: impl Display, ok: bool) -> Row {
    Row {
        what: what.to_string(),
        expected: expected.to_string(),
        measured: measured.to_string(),
        ok,
    }
}

/// A check for one exact number.
pub fn exactly<T: PartialEq + std::fmt::Debug>(what: impl Display, expected: T, measured: T) -> Row {
    let ok = expected == measured;
    row(what, format!("{expected:?}"), format!("{measured:?}"), ok)
}

/// The same group with the counting broken on purpose.
pub struct Control {
    pub broken: &'static str,
    /// The checks, or why there was nothing to look at.
    pub rows: Result<Vec<Row>, String>,
}

/// What is wrong; empty when the group is right and each of its checks has shown that it can go red.
pub fn faults(rows: &[Row], controls: &[Control]) -> Vec<String> {
    let mut faults: Vec<String> = Vec::new();
    if rows.is_empty() {
        faults.push("the group has no check".to_string());
    }
    for r in rows.iter().filter(|r| !r.ok) {
        faults.push(format!("WRONG: {}: expected {}, measured {}", r.what, r.expected, r.measured));
    }
    let mut went_red = BTreeSet::new();
    for c in controls {
        match &c.rows {
            Err(why) => faults.push(format!("NOT PROVED: with \"{}\" nobody could look: {why}", c.broken)),
            Ok(all) => {
                let red: Vec<&str> = all.iter().filter(|r| !r.ok).map(|r| r.what.as_str()).collect();
                if red.is_empty() {
                    faults.push(format!("NOT PROVED: with \"{}\" every check still passes", c.broken));
                }
                went_red.extend(red);
            }
        }
    }
    for r in rows.iter().filter(|r| !went_red.contains(r.what.as_str())) {
        faults.push(format!("NOT PROVED: nothing turned this check red: {}", r.what));
    }
    faults
}

#[test]
fn a_group_is_right_only_when_each_check_was_seen_red() {
    let r = |what: &str, ok| row(what, 1, 1, ok);
    let c = |rows| Control { broken: "x", rows };
    let count = |rows: &[Row], controls: &[Control]| faults(rows, controls).len();
    let good = [r("a", true), r("b", true)];
    assert_eq!(count(&good, &[c(Ok(vec![r("a", false), r("b", false)]))]), 0);
    assert_eq!(
        count(&good, &[c(Ok(vec![r("a", false)])), c(Ok(vec![r("b", false)]))]),
        0,
        "two controls may share the work"
    );
    assert_eq!(count(&good, &[c(Ok(vec![r("a", false), r("b", true)]))]), 1, "b was never red");
    assert_eq!(
        count(&good, &[c(Ok(vec![r("a", false), r("b", false)])), c(Ok(good.to_vec()))]),
        1,
        "one control stayed green"
    );
    assert_eq!(
        count(&good, &[c(Ok(vec![r("a", false), r("b", false)])), c(Err("no file".into()))]),
        1,
        "one control saw nothing"
    );
    assert_eq!(count(&[r("a", false)], &[c(Ok(vec![r("a", false)]))]), 1);
    assert_eq!(count(&good, &[]), 2);
    assert_eq!(count(&[], &[]), 1);
}
