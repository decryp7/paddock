//! The ends of report-only things (decision 932 of 2026-12-23). A report-only check, step or mode carries a marker comment on the line above
//! it: `// report-only: by design -- <reason>` (a hint that waits for nothing) or `// report-only: since <day> until <day> -- <reason>` with an
//! end at most [`MAX_DAYS`] after its start. Three readers use it: the test that refuses a bad marker (`tests/it/report_only_ends.rs`), the
//! nightly (`ci fix-items --nightly` files every marker past its end as a fix item, [`overdue`], so nothing waits unseen) and the same test
//! against the merge base ([`moved`]: a `since` or an `until` cannot be moved later to buy time). Nothing here reads a clock: the day is
//! passed in.

use jiff::civil::Date;
use paddock_env::{There, there};
use std::path::Path;

/// The marker's prefix.
pub const MARKER: &str = "// report-only:";
/// The longest a report-only thing may wait.
pub const MAX_DAYS: i32 = 14;

/// The folders the markers are read in: the tool, the shared crates and the conformance checks.
pub const SCAN: [&str; 3] = ["tools/paddock-dev/src", "crates", "conformance/src/checks"];

/// How a marker ends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// A hint that waits for nothing.
    ByDesign,
    /// It must be on or deleted by `until`.
    Until {
        /// The day it started.
        since: Date,
        /// The day it ends.
        until: Date,
    },
}

/// One marker found in a file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Marker {
    /// The file, relative to the repository.
    pub file: String,
    /// The line (from 1).
    pub line: usize,
    /// How it ends.
    pub end: End,
    /// The reason after `--`.
    pub reason: String,
}

/// The marker on `line`, `None` when it is not one, or why it is not acceptable.
pub fn parse_line(line: &str) -> Option<Result<(End, String), String>> {
    let rest = line.trim_start().strip_prefix(MARKER)?.trim();
    if let Some(reason) = rest.strip_prefix("by design --") {
        let reason = reason.trim();
        return Some(if reason.is_empty() {
            Err("`by design` names no reason".into())
        } else {
            Ok((End::ByDesign, reason.into()))
        });
    }
    let words: Vec<&str> = rest.split_whitespace().collect();
    let day_after = |key: &str| words.iter().position(|w| *w == key).and_then(|i| words.get(i + 1)).copied();
    let (Some(since), Some(until)) = (day_after("since"), day_after("until")) else {
        return Some(Err(
            "it says neither `by design -- <reason>` nor `since <day> until <day> -- <reason>`".into(),
        ));
    };
    let (Ok(since), Ok(until)) = (since.parse::<Date>(), until.parse::<Date>()) else {
        return Some(Err("its days are not YYYY-MM-DD".into()));
    };
    let reason = rest.split("--").nth(1).map(str::trim).unwrap_or("");
    if reason.is_empty() {
        return Some(Err("it names no reason after `--`".into()));
    }
    let days = (until - since).get_days();
    if days <= 0 || days > MAX_DAYS {
        return Some(Err(format!("its end is {days} days after its start; it must be 1 to {MAX_DAYS}")));
    }
    Some(Ok((End::Until { since, until }, reason.into())))
}

/// The Rust and JavaScript files below `dir`; `unread`: what may hold one and cannot be read, with its cause.
fn files(dir: &Path, out: &mut Vec<std::path::PathBuf>, unread: &mut Vec<String>) {
    let read = std::fs::read_dir(dir).and_then(|rd| rd.map(|e| Ok(e?.path())).collect::<std::io::Result<Vec<_>>>());
    let paths = match there(read) {
        There::Yes(paths) => paths,
        There::No => return,
        There::NotKnown(e) => {
            unread.push(format!("{}: it cannot be read ({e})", dir.display()));
            return;
        }
    };
    for p in paths {
        let is_dir = match there(p.metadata()) {
            There::Yes(m) => m.is_dir(),
            There::No => continue,
            There::NotKnown(e) => {
                unread.push(format!("{}: it cannot be looked at ({e})", p.display()));
                continue;
            }
        };
        if is_dir {
            if !matches!(p.file_name().and_then(|n| n.to_str()), Some("target" | "node_modules")) {
                files(&p, out, unread);
            }
        } else if p.extension().is_some_and(|x| x == "rs" || x == "mjs") {
            out.push(p);
        }
    }
}

/// What [`scan`] read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scan {
    /// The markers.
    pub markers: Vec<Marker>,
    /// Each marker that is not acceptable, and each folder or file that could not be read: `file:line: why`. With one of these the markers are
    /// not all there are.
    pub bad: Vec<String>,
    /// How many files were looked at.
    pub files: usize,
}

/// Every marker under [`SCAN`] in the checkout at `root`.
pub fn scan(root: &Path) -> Scan {
    let (mut markers, mut bad) = (Vec::new(), Vec::new());
    let mut all = Vec::new();
    for d in SCAN {
        if matches!(there(root.join(d).metadata()), There::No) {
            bad.push(format!("{d}: there is no such folder below {}", root.display()));
        }
        files(&root.join(d), &mut all, &mut bad);
    }
    all.sort();
    let looked_at = all.len();
    for f in all {
        let rel = f.strip_prefix(root).unwrap_or(&f).to_string_lossy().replace('\\', "/");
        let text = match std::fs::read_to_string(&f) {
            Ok(text) => text,
            Err(e) => {
                bad.push(format!("{rel}: it cannot be read ({e})"));
                continue;
            }
        };
        for (i, l) in text.lines().enumerate() {
            match parse_line(l) {
                None => {}
                Some(Ok((end, reason))) => markers.push(Marker {
                    file: rel.clone(),
                    line: i + 1,
                    end,
                    reason,
                }),
                Some(Err(why)) => bad.push(format!("{rel}:{}: {why}", i + 1)),
            }
        }
    }
    Scan {
        markers,
        bad,
        files: looked_at,
    }
}

/// The markers whose end is before `today`.
pub fn overdue(markers: &[Marker], today: Date) -> Vec<&Marker> {
    markers
        .iter()
        .filter(|m| matches!(&m.end, End::Until { until, .. } if *until < today))
        .collect()
}

/// The markers of `now` whose `since` or `until` is later than the marker at the same place at the merge base: nobody buys time by editing
/// a date. A marker is the same one when it is the n-th marker of the same file (file and position, never its reason text, which an edit
/// could change to hide a move); a marker with no counterpart at the base is new and judged by [`parse_line`] alone.
pub fn moved(base: &[Marker], now: &[Marker]) -> Vec<String> {
    // Identical markers are the same marker whatever their place (a new marker above an old one moves every line below it), so they are
    // paired first; what is left pairs by position within its file, the base's leftovers in order with this tree's.
    let mut left: Vec<&Marker> = base.iter().collect();
    let mut rest: Vec<&Marker> = Vec::new();
    for m in now {
        match left.iter().position(|b| b.file == m.file && b.end == m.end && b.reason == m.reason) {
            Some(i) => {
                left.remove(i);
            }
            None => rest.push(m),
        }
    }
    let mut out = Vec::new();
    for m in rest {
        let Some(at) = left.iter().position(|b| b.file == m.file) else {
            continue;
        };
        let old = left.remove(at);
        if let (End::Until { since: s0, until: u0 }, End::Until { since: s1, until: u1 }) = (&old.end, &m.end)
            && (u1 > u0 || s1 > s0)
        {
            out.push(format!(
                "{}:{}: moved from {s0}..{u0} to {s1}..{u1}; a date is never moved later",
                m.file, m.line
            ));
        }
    }
    out
}

/// The markers under [`SCAN`] as they stand in commit `rev`, read with one `git ls-tree` and one `git cat-file --batch` (never one git start
/// per file). `Err` when git cannot read the commit: the caller reports it as not measured.
pub fn at_commit(root: &Path, rev: &str) -> Result<Vec<Marker>, String> {
    use crate::input_hash::{Exec, Real};
    let mut args = vec!["ls-tree", "-r", rev, "--"];
    args.extend(SCAN);
    let listed = Real.run("git", &args, root, None).map_err(|e| format!("git ls-tree {rev}: {e}"))?;
    let mut paths: Vec<(String, String)> = Vec::new();
    for l in listed.lines() {
        let Some((meta, path)) = l.split_once('\t') else { continue };
        let mut w = meta.split_whitespace();
        let (_, kind, sha) = (w.next(), w.next(), w.next());
        if kind == Some("blob")
            && (path.ends_with(".rs") || path.ends_with(".mjs"))
            && let Some(sha) = sha
        {
            paths.push((path.to_string(), sha.to_string()));
        }
    }
    let shas: Vec<String> = paths.iter().map(|(_, s)| s.clone()).collect();
    let refs: Vec<&String> = shas.iter().collect();
    let texts = crate::check_ids::read_blobs(&Real, root, &refs).map_err(|e| format!("git cat-file --batch: {e:?}"))?;
    let files: Vec<(String, String)> = paths
        .into_iter()
        .filter_map(|(p, sha)| texts.get(&sha).map(|t| (p, t.clone())))
        .collect();
    Ok(of_texts(&files))
}

/// The markers in `files` (`(path, text)`) as they stood at the merge base, read through git by the caller.
pub fn of_texts(files: &[(String, String)]) -> Vec<Marker> {
    let mut out = Vec::new();
    for (rel, text) in files {
        for (i, l) in text.lines().enumerate() {
            // conformance: dropped-error — a marker that is none there has no end, so the one that stands there today counts as new
            if let Some(Ok((end, reason))) = parse_line(l) {
                out.push(Marker {
                    file: rel.clone(),
                    line: i + 1,
                    end,
                    reason,
                });
            }
        }
    }
    out
}

/// The lessons bullet for the overdue markers: one fix item per marker.
pub fn lessons_entry(overdue: &[&Marker], today: Date) -> String {
    let mut out = format!("- **Report-only past its end ({today}):**\n");
    for m in overdue {
        if let End::Until { until, .. } = &m.end {
            out.push_str(&format!("  `{}:{}` ended {until}: {}.\n", m.file, m.line, m.reason));
        }
    }
    out.push_str("  Next: switch it on or delete it; its date does not move (tests/it/report_only_ends.rs).\n");
    out
}

/// The lessons text with the overdue markers added at the end, `None` when there are none or each is in it already.
pub fn add_to_lessons(text: &str, overdue: &[&Marker], today: Date) -> Option<String> {
    let new: Vec<&Marker> = overdue
        .iter()
        .copied()
        .filter(|m| !text.contains(&format!("`{}:{}` ended", m.file, m.line)))
        .collect();
    (!new.is_empty()).then(|| crate::registers::append_entry(text, &lessons_entry(&new, today)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(s: &str) -> Date {
        s.parse().unwrap()
    }

    #[test]
    fn a_marker_is_read_and_a_bad_one_says_why() {
        let ok = parse_line("    // report-only: since 2026-12-23 until 2027-01-06 -- x")
            .unwrap()
            .unwrap();
        assert_eq!(
            ok.0,
            End::Until {
                since: d("2026-12-23"),
                until: d("2027-01-06")
            }
        );
        assert_eq!(parse_line("// report-only: by design -- y").unwrap().unwrap().0, End::ByDesign);
        assert!(parse_line("let x = 1;").is_none());
        for (line, why) in [
            ("// report-only: since 2026-12-23 until 2027-01-07 -- x", "must be 1 to 14"),
            ("// report-only: by design --", "no reason"),
            ("// report-only: since 2026-12-23 until soon -- x", "YYYY-MM-DD"),
            ("// report-only: soon", "neither"),
            ("// report-only: since 2026-12-23 until 2027-01-06", "no reason"),
        ] {
            let e = parse_line(line).unwrap().unwrap_err();
            assert!(e.contains(why), "{line}: {e}");
        }
    }

    /// The nightly lists a marker past its end as a fix item, once; a marker on its last day is not yet late. Positive control: the
    /// same marker a day later is listed.
    #[test]
    fn a_marker_past_its_end_is_a_fix_item_filed_once() {
        let m = of_texts(&[("a.rs".into(), "x\n// report-only: since 2026-12-23 until 2027-01-06 -- r\n".into())]);
        assert!(overdue(&m, d("2027-01-06")).is_empty());
        let late = overdue(&m, d("2027-01-07"));
        assert_eq!(late.len(), 1);
        let text = add_to_lessons("# Lessons\n", &late, d("2027-01-07")).unwrap();
        assert!(text.contains("`a.rs:2` ended 2027-01-06"), "{text}");
        assert_eq!(add_to_lessons(&text, &late, d("2027-01-07")), None);
    }

    /// A date moved later against the merge base is refused; a marker kept or shortened is not; a new one has no base.
    #[test]
    fn a_date_cannot_be_moved_later_against_the_merge_base() {
        let base = of_texts(&[("a.rs".into(), "// report-only: since 2026-12-23 until 2027-01-02 -- r\n".into())]);
        let later = of_texts(&[("a.rs".into(), "// report-only: since 2026-12-23 until 2027-01-06 -- r\n".into())]);
        let reset = of_texts(&[("a.rs".into(), "// report-only: since 2027-01-05 until 2027-01-09 -- r\n".into())]);
        let same = of_texts(&[("a.rs".into(), "// report-only: since 2026-12-23 until 2027-01-02 -- r\n".into())]);
        let shorter = of_texts(&[("a.rs".into(), "// report-only: since 2026-12-23 until 2026-12-30 -- r\n".into())]);
        assert_eq!(moved(&base, &later).len(), 1);
        assert_eq!(moved(&base, &reset).len(), 1, "a new `since` is a moved one");
        assert!(moved(&base, &same).is_empty() && moved(&base, &shorter).is_empty());
        assert!(moved(&[], &later).is_empty());
        // The same place with its reason reworded is still the same marker (a reworded reason hides nothing).
        let reworded = of_texts(&[(
            "a.rs".into(),
            "// report-only: since 2026-12-23 until 2027-01-06 -- another reason\n".into(),
        )]);
        assert_eq!(moved(&base, &reworded).len(), 1);
        // The second marker of a file is compared with the second marker at the base.
        let two = |u2: &str| {
            of_texts(&[(
                "a.rs".into(),
                format!("// report-only: since 2026-12-23 until 2026-12-30 -- r\nx\n// report-only: since 2026-12-23 until {u2} -- s\n"),
            )])
        };
        assert_eq!(moved(&two("2026-12-31"), &two("2027-01-02")).len(), 1);
        assert!(moved(&two("2027-01-02"), &two("2026-12-31")).is_empty());
        // A new marker above an old one is not a move of the old one (identical markers pair first), and a real move below it is still found.
        let added_above = |u2: &str| {
            of_texts(&[(
                "a.rs".into(),
                format!(
                    "// report-only: since 2027-01-01 until 2027-01-05 -- brand new\n// report-only: since 2026-12-23 until 2026-12-30 -- r\nx\n// report-only: since 2026-12-23 until {u2} -- s\n"
                ),
            )])
        };
        assert!(
            moved(&two("2026-12-31"), &added_above("2026-12-31")).is_empty(),
            "a marker added above is no move"
        );
        assert_eq!(
            moved(&two("2026-12-31"), &added_above("2027-01-02")).len(),
            1,
            "a real move below it is found"
        );
    }

    /// The markers of a commit are read from git with the one batched reader, and a commit git cannot read is an error, never "no markers".
    #[test]
    fn the_markers_of_a_commit_are_read_in_one_batch_and_an_unreadable_commit_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| {
            let o = crate::git_env::git()
                .arg("-C")
                .arg(root)
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(o.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&o.stderr));
            String::from_utf8_lossy(&o.stdout).trim().to_string()
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(root.join("crates/c")).unwrap();
        std::fs::write(
            root.join("crates/c/a.rs"),
            "// report-only: since 2026-12-23 until 2027-01-02 -- r\n",
        )
        .unwrap();
        std::fs::write(root.join("crates/c/b.txt"), "// report-only: by design -- not a source file\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-qm", "base"]);
        let found = at_commit(root, "HEAD").unwrap();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!((found[0].file.as_str(), found[0].line), ("crates/c/a.rs", 1));
        assert!(at_commit(root, "no-such-rev").is_err());
    }
}
