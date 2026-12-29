//! The per-row timing table of a push run: for every row that ran a command, the seconds it waited for its build folder (held by
//! another run, never run time), the seconds it ran, and how many heavy steps of this push were in flight when it started.
//! Printed after the gate table, so a slow gate can be read as waiting or running. A row's own figures stand in its run log.
//!
//! Pure: the caller passes the rows, timings and concurrency and writes the text where it belongs.

use super::budget::Timing;
use super::exec::{Row, RunDetail};
use std::collections::BTreeMap;

/// One line of the table.
#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// The row id.
    pub id: String,
    /// Seconds waited for its build folder; `None` for a row that does not go through `run`.
    pub queued: Option<f64>,
    /// Seconds the row ran (its own run time; a heavy row's, as `heavy` measured it).
    pub ran: f64,
    /// Heavy steps of this push in flight when it started, itself included when it is heavy.
    pub concurrent: usize,
}

/// The lines of the rows that ran a command, in the planned order.
pub fn lines(detail: &RunDetail) -> Vec<Line> {
    lines_of(&detail.rows, &detail.timings, &detail.concurrency)
}

/// [`lines`] over the parts of a [`RunDetail`].
pub fn lines_of(rows: &[(String, Row)], timings: &BTreeMap<String, Timing>, concurrency: &BTreeMap<String, usize>) -> Vec<Line> {
    rows.iter()
        .filter_map(|(id, row)| {
            let concurrent = *concurrency.get(id)?;
            let t = timings.get(id);
            Some(Line {
                id: id.clone(),
                queued: t.map(|t| t.queued),
                ran: t.map_or(row.secs, |t| t.ran),
                concurrent,
            })
        })
        .collect()
}

/// The text printed after the gate table, or `None` when no row ran a command.
pub fn table(lines: &[Line]) -> Option<String> {
    if lines.is_empty() {
        return None;
    }
    let width = lines.iter().map(|l| l.id.len()).max().unwrap_or(0).max(3);
    let mut out = format!(
        "Row timings (seconds; queued = waiting for its build folder, never run time; concurrent = heavy steps of this push in flight when the row started; none is limited)\n{:<width$}  {:>8}  {:>8}  {:>10}\n",
        "row", "queued", "run", "concurrent"
    );
    for l in lines {
        let queued = l.queued.map_or("-".to_string(), |q| format!("{q:.1}"));
        out.push_str(&format!("{:<width$}  {queued:>8}  {:>8.1}  {:>10}\n", l.id, l.ran, l.concurrent));
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Vec<Line> {
        vec![
            Line {
                id: "fmt crates".into(),
                queued: None,
                ran: 2.2,
                concurrent: 0,
            },
            Line {
                id: "tests tools/paddock-dev".into(),
                queued: Some(297.7),
                ran: 340.4,
                concurrent: 1,
            },
        ]
    }

    #[test]
    fn the_table_names_queue_and_run_apart_and_states_that_none_is_limited() {
        let t = table(&sample()).expect("a table");
        assert!(
            t.contains("queued = waiting for its build folder") && t.contains("none is limited"),
            "{t}"
        );
        let heavy = t.lines().find(|l| l.starts_with("tests tools/paddock-dev")).expect("the heavy row");
        assert!(heavy.contains("297.7") && heavy.contains("340.4"), "{heavy}");
        let light = t.lines().find(|l| l.starts_with("fmt crates")).expect("the light row");
        assert!(
            light.contains(" -") && light.contains("2.2"),
            "a row outside `throttle` has no queue time: {light}"
        );
        assert_eq!(table(&[]), None, "no row ran a command: no table");
    }
}
