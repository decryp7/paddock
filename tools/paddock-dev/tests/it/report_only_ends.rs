//! Decision 932 of 2026-12-23: a report-only thing has an end. Every `// report-only:` marker in the tool's source says either
//! `by design -- <reason>` (a hint that is not waiting for anything) or `since <day> until <day> -- <reason>` with an end at most 14 days
//! after its start, and every `const MODE: Mode = Mode::ReportOnly` and every `fn mode` that returns `Mode::ReportOnly` carries one. The test reads no clock (a test that ages is ER-12's
//! class): the span is checked here, and whoever reads the end date (the review, `./dev gates check`) acts on it.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::check::repo_root;
use jiff::civil::Date;
use std::path::Path;

const MARKER: &str = "// report-only:";
const MAX_DAYS: i32 = 14;

/// Why one marker line is not acceptable, or `None`.
fn problem(line: &str) -> Option<String> {
    let rest = line.trim_start().strip_prefix(MARKER)?.trim();
    if let Some(reason) = rest.strip_prefix("by design --") {
        return reason.trim().is_empty().then(|| "`by design` names no reason".to_string());
    }
    let words: Vec<&str> = rest.split_whitespace().collect();
    let day_after = |key: &str| words.iter().position(|w| *w == key).and_then(|i| words.get(i + 1)).copied();
    let (Some(since), Some(until)) = (day_after("since"), day_after("until")) else {
        return Some("it says neither `by design -- <reason>` nor `since <day> until <day> -- <reason>`".into());
    };
    let (Ok(since), Ok(until)) = (since.parse::<Date>(), until.parse::<Date>()) else {
        return Some("its days are not YYYY-MM-DD".into());
    };
    if !rest.split("--").nth(1).is_some_and(|r| !r.trim().is_empty()) {
        return Some("it names no reason after `--`".into());
    }
    let days = (until - since).get_days();
    if days <= 0 || days > MAX_DAYS {
        return Some(format!("its end is {days} days after its start; it must be 1 to {MAX_DAYS}"));
    }
    None
}

fn sources(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            sources(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

/// Every report-only mode constant has a well-formed marker above it, and every marker is well formed.
#[test]
fn every_report_only_thing_has_an_end_of_at_most_14_days_or_says_it_is_a_hint_by_design() {
    let mut files = Vec::new();
    sources(&repo_root().join("tools/paddock-dev/src"), &mut files);
    let mut bad = Vec::new();
    let mut markers = 0;
    for f in files {
        let text = std::fs::read_to_string(&f).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        for (i, l) in lines.iter().enumerate() {
            if l.trim_start().starts_with(MARKER) {
                markers += 1;
                if let Some(why) = problem(l) {
                    bad.push(format!("{}:{}: {why}", f.display(), i + 1));
                }
            }
            let reports_only = l.contains("const MODE: Mode = Mode::ReportOnly;")
                || l.trim() == "Mode::ReportOnly"
                || l.starts_with("pub const ENFORCED_PROFILES: &[&str] = &[];")
                || l.contains("Some(\"report\") => Ok(Mode::ReportOnly)");
            if reports_only && !lines[i.saturating_sub(1)].trim_start().starts_with(MARKER) {
                bad.push(format!(
                    "{}:{}: a report-only mode with no `{MARKER}` marker on the line above",
                    f.display(),
                    i + 1
                ));
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    assert!(markers >= 7, "the markers were not found ({markers}): the scan sees nothing");
}

/// The positive controls: a marker with a long span, no reason or a bad day is refused; the two good shapes pass.
#[test]
fn the_marker_check_refuses_a_long_span_a_missing_reason_and_a_bad_day() {
    assert!(problem("// report-only: by design -- x").is_none());
    assert!(problem("// report-only: since 2026-12-23 until 2027-01-06 -- x").is_none());
    assert!(
        problem("// report-only: since 2026-12-23 until 2027-01-07 -- x")
            .unwrap()
            .contains("must be 1 to 14")
    );
    assert!(problem("// report-only: by design --").unwrap().contains("no reason"));
    assert!(
        problem("// report-only: since 2026-12-23 until soon -- x")
            .unwrap()
            .contains("YYYY-MM-DD")
    );
    assert!(problem("// report-only: soon").unwrap().contains("neither"));
    assert!(
        problem("// report-only: since 2026-12-23 until 2027-01-06")
            .unwrap()
            .contains("no reason")
    );
}
