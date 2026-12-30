//! The record of each landing (decision 714): one JSON line per branch that ended in `land_one_cleared` (landed, skipped or stopped),
//! appended to `land-records.jsonl` in the repository's state folder (beside `land/`, which is pruned; this file is the history). A
//! branch whose cleared head moved is never started and leaves no record; nor does a plan or a branch that
//! landed earlier. It keeps the hours from the branch's first commit (its author time, `%aI`) to `ended_at` (the end of this run's work
//! on it), and how many rounds and CI runs the landing took, so a branch's real cost is read from data. Review rounds are not counted
//! (nothing in the tool sees them). A record that cannot be written is a warning: it never stops a landing.

use super::{Ended, Step, events::Events};
use paddock_env::{There, there};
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
    let (run, head) = match ended {
        Ended::Landed { sha, run, .. } => (Some(*run), sha.as_str()),
        Ended::Skipped { .. } | Ended::Stopped { .. } => (None, head),
        Ended::AlreadyLanded { .. } | Ended::Planned { .. } => return None,
    };
    let step = match ended {
        Ended::Skipped { step, .. } | Ended::Stopped { step, .. } => Some(step.name()),
        Ended::Landed { .. } | Ended::AlreadyLanded { .. } | Ended::Planned { .. } => None,
    };
    let ended_at = paddock_run::timefmt::rfc3339_micros(ev.now_us());
    let (rounds, ci_runs) = ev.tally(branch);
    let hours = first_commit_at.and_then(|f| hours_between(f, &ended_at));
    Some(json!({
        "branch": branch,
        "head": head,
        "outcome": ended.word(),
        "step": step,
        "run": run,
        "first_commit_at": first_commit_at,
        "ended_at": ended_at,
        "hours": hours,
        "rounds": rounds,
        "ci_runs": ci_runs,
        "land_run": ev.id(),
    }))
}

/// The size past which the file keeps only its newest half (about 2,500 lines: years of landings), so it never grows without a limit
/// (ER-51; `docs/kept-folders.toml`, `pre-push-state`).
pub const CAP_BYTES: u64 = 1 << 20;

/// Cuts the file at `path` to its newest whole lines, about half of `cap`, when it is over `cap`; the file is replaced atomically.
fn trim(path: &Path, cap: u64) -> Result<(), String> {
    let meta = match there(std::fs::metadata(path)) {
        There::Yes(meta) => meta,
        There::No => return Ok(()),
        There::NotKnown(e) => return Err(format!("{} cannot be looked at: {e}", path.display())),
    };
    if meta.len() <= cap {
        return Ok(());
    }
    // Bytes, not text: the cut is a byte offset and may fall inside a multibyte character (a non-ASCII branch name).
    let bytes = std::fs::read(path).map_err(|e| format!("{} cannot be read: {e}", path.display()))?;
    let keep_from = bytes.len().saturating_sub((cap / 2) as usize);
    let start = bytes[keep_from..]
        .iter()
        .position(|&b| b == b'\n')
        .map_or(bytes.len(), |i| keep_from + i + 1);
    paddock_env::write_atomic(path, &bytes[start..], false).map_err(|e| format!("{} cannot be cut: {e}", path.display()))
}

/// Appends `record` as one line to the file at `path`, after cutting the file to its newest half when it is over [`CAP_BYTES`].
pub fn append(path: &Path, record: &Value) -> Result<(), String> {
    append_capped(path, record, CAP_BYTES)
}

fn append_capped(path: &Path, record: &Value, cap: u64) -> Result<(), String> {
    trim(path, cap)?;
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

/// The records file of the repository at `root`.
pub fn file_of(root: &Path) -> std::path::PathBuf {
    crate::git::state_dir(crate::kept_names::For::Kept(crate::kept_names::Kept::PrePushState), root).join("land-records.jsonl")
}

/// A branch that landed, as its record says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Landed {
    /// The branch.
    pub branch: String,
    /// The commit on main.
    pub head: String,
    /// The run that proved it.
    pub run: Option<u64>,
    /// When the landing ended, in seconds since the Unix epoch.
    pub ended: i64,
}

/// One recorded end of a landing, whatever it was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct End {
    /// The branch.
    pub branch: String,
    /// Its commit: the one on main when it landed.
    pub head: String,
    /// `landed`, `skipped` or `stopped`.
    pub outcome: String,
    /// The step where it stopped or was skipped; none when it landed, and in the records of before 29 December 2026.
    pub step: Option<String>,
    /// The run that proved it; a landing that did not get there has none.
    pub run: Option<u64>,
    /// When it ended, in seconds since the Unix epoch.
    pub ended: i64,
    /// The id of its `./dev land`, by which its events are found.
    pub land_run: Option<String>,
}

/// The recorded ends.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ends {
    /// The oldest first.
    pub ends: Vec<End>,
    /// The lines that could not be read, by number, and why; a landing is missing with each.
    pub unread: Vec<String>,
    /// For each of them, how many of `ends` stand before it.
    pub gaps: Vec<usize>,
}

impl Ends {
    /// The newest end of `branch` that is not older than `since` (seconds since the Unix epoch). One that only the red nightly turned away is
    /// passed over: it says nothing about the branch. An error when a line that could be a newer
    /// one can't be read: the lines are in the order of time, so what stands before an older end is older too.
    pub fn last_of(&self, branch: &str, since: i64) -> Result<Option<&End>, &str> {
        let found = self
            .ends
            .iter()
            .rposition(|e| e.branch == branch && e.ended >= since && e.step.as_deref() != Some(Step::NightlyHold.name()));
        let from = found
            .map_or_else(|| self.ends.iter().rposition(|e| e.ended < since), Some)
            .map_or(0, |n| n + 1);
        match self.gaps.iter().position(|gap| *gap >= from) {
            Some(n) => Err(&self.unread[n]),
            None => Ok(found.map(|n| &self.ends[n])),
        }
    }
}

/// Every end recorded in the file at `path`; none when there is no file yet.
pub fn ended(path: &Path) -> Result<Ends, String> {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Ends::default()),
        Err(e) => return Err(format!("{} cannot be read: {e}", path.display())),
    };
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let mut out = Ends::default();
    for (n, line) in String::from_utf8_lossy(&bytes).lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        match end_of(line) {
            Ok(end) => out.ends.push(end),
            Err(why) => {
                out.unread.push(format!("line {} of {name}: {why}", n + 1));
                out.gaps.push(out.ends.len());
            }
        }
    }
    Ok(out)
}

fn end_of(line: &str) -> Result<End, String> {
    let r: Value = serde_json::from_str(line).map_err(|e| format!("it is damaged: {e}"))?;
    let word = |key: &str| {
        let word = r[key].as_str().map(str::to_string);
        word.ok_or_else(|| format!("it does not say `{key}`"))
    };
    let at = word("ended_at")?;
    Ok(End {
        branch: word("branch")?,
        head: word("head")?,
        outcome: word("outcome")?,
        step: r["step"].as_str().map(str::to_string),
        run: r["run"].as_u64(),
        ended: at
            .parse::<jiff::Timestamp>()
            .map_err(|e| format!("its time {at:?} is none: {e}"))?
            .as_second(),
        land_run: r["land_run"].as_str().map(str::to_string),
    })
}

/// The landings recorded in the file at `path`, the oldest first; none when there is no file yet. A line that cannot be read is left
/// out: the file is written by several versions of this tool and cut at a size. [`ended`] names such a line.
pub fn landed(path: &Path) -> Result<Vec<Landed>, String> {
    let landed = |e: End| {
        (e.outcome == "landed").then_some(Landed {
            branch: e.branch,
            head: e.head,
            run: e.run,
            ended: e.ended,
        })
    };
    Ok(ended(path)?.ends.into_iter().filter_map(landed).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events(now_us: u64) -> Events {
        Events::new("land-t".into(), Box::new(move || now_us), None, Box::new(|_| ()))
    }

    #[test]
    fn a_file_that_cannot_be_looked_at_is_not_a_missing_one() {
        assert!(trim(Path::new("a\0b"), CAP_BYTES).unwrap_err().contains("cannot be looked at"));
        let d = tempfile::tempdir().unwrap();
        trim(&d.path().join("none"), CAP_BYTES).unwrap();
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
            onto: "old".into(),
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
        assert_eq!(r["step"], "merge-main");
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
    fn the_landings_are_read_back_and_a_bad_line_or_another_end_is_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("land-records.jsonl");
        assert_eq!(landed(&path), Ok(vec![]), "no file yet");
        let ev = events(1_797_897_600_000_000);
        let ended = Ended::Landed {
            branch: "fix/x".into(),
            sha: "abc".into(),
            onto: "old".into(),
            run: 42,
            merged: false,
            notes: vec![],
            leftovers: vec![],
        };
        append(
            &path,
            &json!({"branch": "fix/y", "outcome": "stopped", "head": "h", "ended_at": "2026-12-22T00:00:00Z"}),
        )
        .unwrap();
        append(&path, &json!({"branch": "fix/z", "outcome": "landed"})).unwrap();
        append(&path, &record_of(&ev, "fix/x", "old", None, &ended).unwrap()).unwrap();
        let want = Landed {
            branch: "fix/x".into(),
            head: "abc".into(),
            run: Some(42),
            ended: 1_797_897_600,
        };
        assert_eq!(landed(&path), Ok(vec![want]));
        assert!(landed(dir.path()).is_err(), "a folder is no file: said, never \"no landings\"");
    }

    #[test]
    fn every_end_is_read_back_and_a_damaged_line_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("land-records.jsonl");
        assert_eq!(ended(&path), Ok(Ends::default()), "no file yet");
        let whole = json!({"branch": "fix/y", "outcome": "stopped", "head": "h", "run": null, "ended_at": "2026-12-22T00:00:00Z", "land_run": "land-1"});
        append(&path, &whole).unwrap();
        append(&path, &json!({"branch": "fix/z", "outcome": "landed"})).unwrap();
        let mut text = std::fs::read(&path).unwrap();
        text.extend(b"\n{\"branch\": \"fix/cu\n");
        std::fs::write(&path, &text).unwrap();
        append(
            &path,
            &json!({"branch": "fix/x", "outcome": "landed", "head": "abc", "run": 42, "ended_at": "2026-12-22T00:00:01Z"}),
        )
        .unwrap();
        let read = ended(&path).unwrap();
        let of = |branch: &str, head: &str, outcome: &str, run, land_run: Option<&str>, ended| End {
            branch: branch.into(),
            head: head.into(),
            outcome: outcome.into(),
            step: None,
            run,
            ended,
            land_run: land_run.map(str::to_string),
        };
        let want = [
            of("fix/y", "h", "stopped", None, Some("land-1"), 1_797_897_600),
            of("fix/x", "abc", "landed", Some(42), None, 1_797_897_601),
        ];
        assert_eq!(read.ends, want);
        assert_eq!(read.unread.len(), 2, "an empty line is none: {:?}", read.unread);
        assert!(
            read.unread[0].starts_with("line 2 of land-records.jsonl: ") && read.unread[0].contains("ended_at"),
            "{:?}",
            read.unread
        );
        assert!(read.unread[1].starts_with("line 4 of land-records.jsonl: "), "{:?}", read.unread);
        assert!(ended(dir.path()).is_err());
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
        // A regular file where the folder should be: the folder cannot be made on any system.
        let d = tempfile::tempdir().unwrap();
        let not_a_folder = d.path().join("file");
        std::fs::write(&not_a_folder, b"x").unwrap();
        let mut ev = events(1_797_897_600_000_000).with_records(not_a_folder.join("land-records.jsonl"));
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

    /// A file over its cap is cut to its newest whole lines before the next line is added; one under it is only appended to.
    #[test]
    fn a_file_over_its_cap_keeps_its_newest_whole_lines() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("land-records.jsonl");
        for i in 0..40 {
            append_capped(&path, &serde_json::json!({"n": i}), 200).unwrap();
        }
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.len() < 400, "{} bytes", text.len());
        let ns: Vec<u64> = text
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap()["n"].as_u64().unwrap())
            .collect();
        assert_eq!(ns.last(), Some(&39), "the newest line is kept: {ns:?}");
        assert!(ns.windows(2).all(|w| w[1] == w[0] + 1), "whole lines, in order: {ns:?}");
        assert!(ns[0] > 0, "the oldest are gone: {ns:?}");
    }

    /// The cut is exact: ten 9-byte lines (90 bytes) over a cap of 60 keep the lines that lie wholly inside the last 30 bytes, the last 3.
    #[test]
    fn the_cut_keeps_exactly_the_whole_lines_of_the_newest_half_cap() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("r.jsonl");
        let text: String = (10..20).map(|n| format!("{{\"n\":{n}}}\n")).collect();
        assert_eq!(text.len(), 90);
        std::fs::write(&path, &text).unwrap();
        trim(&path, 60).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text[63..]);
        // At or under the cap nothing is cut.
        std::fs::write(&path, &text).unwrap();
        trim(&path, 90).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }

    /// A cut that falls inside a multibyte character (a non-ASCII branch name) keeps the next whole line and does not panic.
    #[test]
    fn a_cut_inside_a_multibyte_character_keeps_the_next_whole_line() {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join("r.jsonl");
        let first = format!("{{\"branch\":\"{}\"}}\n", "é".repeat(40));
        let second = "{\"n\":2}\n";
        std::fs::write(&path, format!("{first}{second}")).unwrap();
        // 94 + 8 = 102 bytes; half of 100 keeps from byte 52, inside an accented letter (they start at byte 11, two bytes each).
        let cap = 100;
        assert!(!first.is_char_boundary(52));
        trim(&path, cap).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), second);
    }

    /// `t` is an end of `b` at that time, `n` one where the red nightly turned it away, `x` one of another branch, `?` a line that can't be read.
    #[test]
    fn a_damaged_line_hides_only_what_could_be_newer() {
        let ends = |lines: &[(&str, i64)]| {
            let mut out = Ends::default();
            for (what, ended) in lines {
                if *what == "?" {
                    out.unread.push("damaged".into());
                    out.gaps.push(out.ends.len());
                    continue;
                }
                out.ends.push(End {
                    branch: if *what == "x" { "x" } else { "b" }.into(),
                    head: "1a2b3c4".into(),
                    outcome: "stopped".into(),
                    step: (*what == "n").then(|| "nightly-hold".into()),
                    run: None,
                    ended: *ended,
                    land_run: None,
                });
            }
            out
        };
        type Row<'a> = (&'a [(&'a str, i64)], Result<Option<i64>, &'a str>);
        let rows: [Row<'_>; 9] = [
            (&[], Ok(None)),
            (&[("t", 4), ("t", 9), ("x", 10)], Ok(Some(9))),
            (&[("t", 4)], Ok(None)),
            (&[("n", 9)], Ok(None)),
            (&[("t", 8), ("n", 9)], Ok(Some(8))),
            (&[("?", 0), ("x", 4)], Ok(None)),
            (&[("?", 0), ("t", 9)], Ok(Some(9))),
            (&[("x", 4), ("?", 0), ("x", 9)], Err("damaged")),
            (&[("t", 9), ("?", 0)], Err("damaged")),
        ];
        for (lines, expected) in rows {
            let read = ends(lines);
            let last = read.last_of("b", 5).map(|e| e.map(|e| e.ended));
            assert_eq!(last, expected, "{lines:?}");
        }
    }
}
