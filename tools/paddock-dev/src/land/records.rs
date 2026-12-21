//! The record of each landing (decision 714): one JSON line per branch that ended, appended to `land-records.jsonl` in the repository's
//! state folder (beside `land/`, which is pruned; this file is the history). It keeps the hours from the branch's first commit to
//! landing and how many rounds and CI runs the landing took, so a branch's real cost is read from data. Review rounds are not counted
//! (nothing in the tool sees them). A record that cannot be written is a warning: it never stops a landing.

use super::{Ended, events::Events};
use serde_json::{Value, json};
use std::io::Write;
use std::path::Path;

/// The hours between two RFC 3339 times, to two decimals; `None` when either cannot be read or the end is before the start.
pub fn hours_between(first: &str, end: &str) -> Option<f64> {
    let a: jiff::Timestamp = first.parse().ok()?;
    let b: jiff::Timestamp = end.parse().ok()?;
    let secs = b.as_second().checked_sub(a.as_second())?;
    (secs >= 0).then(|| (secs as f64 / 36.0).round() / 100.0)
}

/// The record of one branch that ended: `None` for the ends that are no landing event (a dry run's plan, one already landed).
pub fn record_of(ev: &Events, branch: &str, head: &str, first_commit_at: Option<&str>, ended: &Ended) -> Option<Value> {
    let (outcome, run, head) = match ended {
        Ended::Landed { sha, run, .. } => ("landed", Some(*run), sha.as_str()),
        Ended::Skipped { .. } => ("skipped", None, head),
        Ended::Stopped { .. } => ("stopped", None, head),
        Ended::AlreadyLanded { .. } | Ended::Planned { .. } => return None,
    };
    let landed_at = paddock_throttle::timefmt::rfc3339_micros(ev.now_us());
    let (rounds, ci_runs) = ev.tally(branch);
    let hours = first_commit_at.and_then(|f| hours_between(f, &landed_at));
    Some(json!({
        "branch": branch,
        "head": head,
        "outcome": outcome,
        "run": run,
        "first_commit_at": first_commit_at,
        "landed_at": landed_at,
        "hours": hours,
        "rounds": rounds,
        "ci_runs": ci_runs,
        "land_run": ev.id(),
    }))
}

/// Appends `record` as one line to the file at `path`.
pub fn append(path: &Path, record: &Value) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{} cannot be made: {e}", dir.display()))?;
    }
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(|e| format!("{} cannot be opened: {e}", path.display()))?;
    // One write of the whole line, so two runs never interleave inside a line.
    f.write_all(format!("{record}\n").as_bytes())
        .map_err(|e| format!("{} cannot be written: {e}", path.display()))
}

/// Writes the record of `ended` when the run has a records file; a failure is a warning in the events.
pub fn write_end(ev: &mut Events, branch: &str, head: &str, first_commit_at: Option<&str>, ended: &Ended) {
    let Some(path) = ev.records_file() else { return };
    let Some(record) = record_of(ev, branch, head, first_commit_at, ended) else {
        return;
    };
    match append(&path, &record) {
        Ok(()) => ev.note(&format!(
            "record of {branch} ({}) written to {}",
            record["outcome"].as_str().unwrap_or("?"),
            path.display()
        )),
        Err(e) => ev.note(&format!("::warning::the landing record of {branch} was not written: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(now_us: u64) -> Events {
        Events::new("land-t".into(), Box::new(move || now_us), None, Box::new(|_| ()))
    }

    #[test]
    fn hours_run_from_the_first_commit_to_the_end() {
        assert_eq!(hours_between("2026-12-22T00:00:00Z", "2026-12-22T09:30:00Z"), Some(9.5));
        assert_eq!(hours_between("2026-12-22T10:00:00Z", "2026-12-22T09:00:00Z"), None);
        assert_eq!(hours_between("not a time", "2026-12-22T09:00:00Z"), None);
    }

    #[test]
    fn a_landing_leaves_a_record_with_its_rounds_and_runs() {
        let ev = events(1_797_897_600_000_000);
        ev.round("fix/x");
        ev.round("fix/x");
        ev.ci_run("fix/x");
        ev.ci_run("fix/x");
        ev.ci_run("fix/x");
        let ended = Ended::Landed {
            branch: "fix/x".into(),
            sha: "abc".into(),
            run: 42,
            merged: true,
            notes: vec![],
            leftovers: vec![],
        };
        let r = record_of(&ev, "fix/x", "old", Some("2026-12-22T00:00:00Z"), &ended).unwrap();
        assert_eq!(r["outcome"], "landed");
        assert_eq!(r["head"], "abc");
        assert_eq!(r["run"], 42);
        assert_eq!((r["rounds"].as_u64(), r["ci_runs"].as_u64()), (Some(2), Some(3)));
        assert!(r["hours"].as_f64().is_some());
    }

    #[test]
    fn a_skip_leaves_a_record_too_and_a_plan_or_an_earlier_landing_leaves_none() {
        let ev = events(1_797_897_600_000_000);
        let skipped = Ended::Skipped {
            branch: "b".into(),
            step: super::super::Step::MergeMain,
            why: "conflict".into(),
            next: "n".into(),
        };
        let r = record_of(&ev, "b", "h1", None, &skipped).unwrap();
        assert_eq!(
            (r["outcome"].as_str(), r["head"].as_str(), r["hours"].is_null()),
            (Some("skipped"), Some("h1"), true)
        );
        assert!(
            record_of(
                &ev,
                "b",
                "h",
                None,
                &Ended::AlreadyLanded {
                    branch: "b".into(),
                    sha: "s".into()
                }
            )
            .is_none()
        );
        assert!(
            record_of(
                &ev,
                "b",
                "h",
                None,
                &Ended::Planned {
                    branch: "b".into(),
                    lines: vec![]
                }
            )
            .is_none()
        );
    }

    #[test]
    fn write_end_appends_one_line_per_branch_to_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("land-records.jsonl");
        let mut ev = events(1_797_897_600_000_000).with_records(path.clone());
        let skipped = |b: &str| Ended::Skipped {
            branch: b.into(),
            step: super::super::Step::MergeMain,
            why: "conflict".into(),
            next: "n".into(),
        };
        write_end(&mut ev, "a", "h", None, &skipped("a"));
        write_end(&mut ev, "b", "h", None, &skipped("b"));
        let text = std::fs::read_to_string(&path).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[1].contains("\"branch\":\"b\""));
    }

    #[test]
    fn a_record_that_cannot_be_written_is_a_warning_not_a_stop() {
        let mut ev = events(1_797_897_600_000_000).with_records("/dev/null/x/land-records.jsonl".into());
        write_end(
            &mut ev,
            "a",
            "h",
            None,
            &Ended::Skipped {
                branch: "a".into(),
                step: super::super::Step::MergeMain,
                why: "w".into(),
                next: "n".into(),
            },
        );
        assert!(ev.lines().iter().any(|l| l.contains("was not written")));
    }
}
