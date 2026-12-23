//! Decision 932 of 2026-12-23: a report-only thing has an end. Every `// report-only:` marker under the tool, the shared crates and the
//! conformance checks says `by design -- <reason>` or `since <day> until <day> -- <reason>` with an end at most 14 days after its start
//! (the reader is `ci_runs::report_only`, whose own tests hold the shapes), every report-only mode carries one, and no date is moved later
//! against the merge base. The test reads no clock (ER-12): the nightly files a marker past its end as a fix item (`ci fix-items --nightly`).
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::check::repo_root;
use paddock_dev::ci_runs::report_only::{self, MARKER, SCAN};

/// Lines that make something report-only: each needs a marker on the line above.
fn is_report_only_line(l: &str) -> bool {
    let t = l.trim();
    t == "Mode::ReportOnly"
        || l.contains("const MODE: Mode = Mode::ReportOnly;")
        || l.starts_with("pub const ENFORCED_PROFILES: &[&str] = &[];")
        || l.contains("Some(\"report\") => Ok(Mode::ReportOnly)")
        || t == "export const BLOCKING = false;"
        || l.contains("PRECONDITION_VERDICT: PreconditionVerdict = PreconditionVerdict::ReportOnly")
        || t == "mode: 'report-only',"
        || t == "Mode::Shadow"
}

/// Report-only things that leave with `chore/remove-browser-tests` (the browser tests and ESLint go; user, 23 December 2026), named here so
/// the scan above does not pretend they are covered: each is a file the scan does not read (`eslint/`, `.gitea/workflows/debrief.yml`).
/// The list only shrinks: a path that is gone from the tree must be deleted from it (the test below fails on it), and nothing is added.
const LEAVES_WITH_REMOVE_BROWSER_TESTS: &[(&str, &str)] = &[
    (
        "eslint/src/bulk.cjs",
        "the `paddock/no-backend-call-in-loop` switch (PADDOCK_BULK_LINT)",
    ),
    (
        "eslint/src/rules/no-navigator-platform.cjs",
        "`paddock/no-navigator-platform`, report-only like it",
    ),
    (
        "eslint/src/rules/e2e-transient-wait.cjs",
        "`paddock/e2e-transient-wait` (PADDOCK_E2E_TRANSIENT_LINT)",
    ),
    ("eslint/bin/lint-report.cjs", "the report step of those rules"),
    (
        ".gitea/workflows/debrief.yml",
        "Debrief's `npm run lint:report` step (DEBRIEF_LINT_REPORT=1)",
    ),
];

#[test]
fn the_report_only_things_that_leave_with_the_browser_tests_are_still_there_or_off_the_list() {
    let root = repo_root();
    let gone: Vec<String> = LEAVES_WITH_REMOVE_BROWSER_TESTS
        .iter()
        .filter(|(p, _)| !root.join(p).exists())
        .map(|(p, what)| format!("{p} ({what}) is gone: delete its line from LEAVES_WITH_REMOVE_BROWSER_TESTS"))
        .collect();
    assert!(gone.is_empty(), "{}", gone.join("\n"));
}

/// Every marker is acceptable, every report-only line has one above it, and the scan sees markers at all.
#[test]
fn every_report_only_thing_has_an_end_of_at_most_14_days_or_says_it_is_a_hint_by_design() {
    let root = repo_root();
    let (markers, mut bad) = report_only::scan(&root);
    for d in SCAN {
        let mut all = Vec::new();
        let mut stack = vec![root.join(d)];
        while let Some(p) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&p) else { continue };
            for e in rd.flatten() {
                let q = e.path();
                if q.is_dir() {
                    if !matches!(q.file_name().and_then(|n| n.to_str()), Some("target" | "node_modules")) {
                        stack.push(q);
                    }
                } else if q.extension().is_some_and(|x| x == "rs" || x == "mjs") {
                    all.push(q);
                }
            }
        }
        for f in all {
            let text = std::fs::read_to_string(&f).unwrap_or_default();
            let lines: Vec<&str> = text.lines().collect();
            for (i, l) in lines.iter().enumerate() {
                if is_report_only_line(l) && !(i > 0 && lines[i - 1].trim_start().starts_with(MARKER)) {
                    bad.push(format!(
                        "{}:{}: a report-only line with no `{MARKER}` marker above it",
                        f.display(),
                        i + 1
                    ));
                }
            }
        }
    }
    assert!(bad.is_empty(), "{}", bad.join("\n"));
    assert!(
        markers.len() >= 7,
        "the markers were not found ({}): the scan sees nothing",
        markers.len()
    );
}

/// No `since` or `until` is later than the marker at the same place (file and position) at the merge base with origin/main. A clone without
/// origin/main has nothing to compare: the test says `not measured` (ER-33) and does not pass silently.
#[test]
fn no_report_only_date_is_moved_later_against_the_merge_base() {
    let root = repo_root();
    let base = paddock_dev::git_env::git()
        .args(["merge-base", "HEAD", "origin/main"])
        .current_dir(&root)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());
    let Some(base) = base else {
        paddock_testkit::not_measured!("no merge base with origin/main in this clone", "git fetch origin");
    };
    let before = report_only::at_commit(&root, &base).unwrap();
    let (now, _) = report_only::scan(&root);
    let moved = report_only::moved(&before, &now);
    assert!(moved.is_empty(), "{}", moved.join("\n"));
}
