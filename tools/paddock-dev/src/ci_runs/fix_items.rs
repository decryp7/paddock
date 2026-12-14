// ci-runs-reader: the fix items of a run that is green with fix items (ADR 0117 WP-4, ER-12)
//! The one accessor that records the fix items of a run that is green with fix items ([`super::green::GradedResult`]).
//!
//! ER-12: a FLAKY test of a crate or app the change did not reach lands, and is recorded with its log as a fix item for the next train.
//! Three places read what this module writes, and none formats it twice:
//! - the pull request comment the queue writes before it lands ([`lines`], read back by [`already_commented`], so a retried tick
//!   never writes it twice);
//! - the landing comment ([`lines`] again);
//! - the project's fix-item home, `docs/lessons.md` ([`record`]: the bullet of [`lessons_entry`], in the shape of the earlier ones,
//!   for example f707a4965, added once whatever the number of calls). The queue cannot commit, so a landing, the queue's or an
//!   integrator's by hand, records here with `./dev ci fix-items --workflow <file> --sha <sha>` on the landed commit.

use super::green::FixItem;
use crate::gates::register::{self, Ahead, Date};
use crate::registers::LESSONS;
use std::path::Path;

pub(crate) const REGISTER: &str = "docs/gates.toml";

/// A register with one entry whose `review_by` is 2026-12-13: near from 2026-12-06 on (the fixture of the filing tests).
#[cfg(test)]
pub(crate) const NEAR_REGISTER: &str = "version = 1\n\n[[not_gated]]\nid = \"C06\"\nreason = \"r\"\nowner = \"o\"\nsince = 2026-11-25\nreview_by = 2026-12-13\napproved = \"user\"\n";

/// One line a comment gives for each item: workflow, run, job (with its id), test and the job's page.
pub fn lines(workflow: &str, run: u64, items: &[FixItem]) -> Vec<String> {
    items.iter().map(|i| format!("- {workflow}: {}", i.line(run))).collect()
}

/// Whether `existing` (the comments already on a pull request) holds exactly this comment: a retried tick writes nothing twice.
pub fn already_commented(existing: &[String], text: &str) -> bool {
    existing.iter().any(|c| c.trim() == text.trim())
}

fn short(sha: &str) -> &str {
    sha.get(..9).unwrap_or(sha)
}

/// The lessons bullet for the fix items of `workflow` run `run` on `sha`, in the shape of the earlier ones.
pub fn lessons_entry(workflow: &str, run: u64, sha: &str, items: &[FixItem]) -> String {
    let mut out = format!(
        "- **From the full {workflow} run {run} ({}), in crates and apps the change did not reach (each FLAKY: failed once, passed its retry):**\n",
        short(sha)
    );
    for i in items {
        out.push_str(&format!("  `{}` (job {}, {}; log {}).\n", i.test, i.job_id, i.job, i.url));
    }
    out.push_str("  Next: a failing reproduction for each first.\n");
    out
}

/// Whether the file already holds every item of the run: the run's name and each job id, as [`lessons_entry`] writes them.
fn recorded(text: &str, workflow: &str, run: u64, items: &[FixItem]) -> bool {
    text.contains(&format!("full {workflow} run {run} "))
        && items.iter().all(|i| text.contains(&format!("`{}` (job {},", i.test, i.job_id)))
}

/// `text` with `entry` added at the end: after a paragraph the bullet gets its blank line, after another bullet it continues the list.
pub(super) fn append_entry(text: &str, entry: &str) -> String {
    let mut out = text.to_string();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    let last = text.trim_end().lines().last().unwrap_or("");
    if !(last.starts_with("- ") || last.starts_with("  ")) {
        out.push('\n');
    }
    out.push_str(entry);
    out
}

/// The lessons text with the entry added at the end, `None` when the run's items are already in it.
pub fn add_to_lessons(text: &str, workflow: &str, run: u64, sha: &str, items: &[FixItem]) -> Option<String> {
    if items.is_empty() || recorded(text, workflow, run, items) {
        return None;
    }
    Some(append_entry(text, &lessons_entry(workflow, run, sha, items)))
}

/// A FLAKY test of a push or member gate's host-test row that sits outside the change's reach (user decision 292, ER-12): the one fix
/// item of the local gates, beside the CI run's [`FixItem`] and filed the same way, as a bullet of the lessons file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalItem {
    /// The row that saw it (`tests crates`, `overlap-tests apps/dyno/app/src-tauri`).
    pub row: String,
    /// The test as nextest names it: binary and test.
    pub test: String,
    /// The file that holds the row's whole output, when there is one.
    pub log: Option<String>,
}

/// The one line a FLAKY test outside the change's reach is reported with, by the local gates and by the readers of their answer.
pub fn flaky_outside_line(test: &str) -> String {
    format!("FLAKY (outside this change): {test}")
}

fn local_key(i: &LocalItem, sha: &str) -> String {
    format!("`{}` (gate row {}, commit {})", i.test, i.row, short(sha))
}

/// The lessons bullet for the FLAKY tests outside the reach that gate rows saw on `sha`.
pub fn local_entry(sha: &str, items: &[LocalItem]) -> String {
    let mut out = format!(
        "- **From the local gates on {}, in packages the change did not reach (each FLAKY: failed once, passed its retry):**\n",
        short(sha)
    );
    for i in items {
        out.push_str(&format!("  {}", local_key(i, sha)));
        if let Some(l) = &i.log {
            out.push_str(&format!("; log {l}"));
        }
        out.push_str(".\n");
    }
    out.push_str("  Next: a failing reproduction for each first.\n");
    out
}

/// The lessons text with the local entry added, `None` when every item is already in it for this commit.
pub fn add_local_to_lessons(text: &str, sha: &str, items: &[LocalItem]) -> Option<String> {
    let fresh: Vec<LocalItem> = items.iter().filter(|i| !text.contains(&local_key(i, sha))).cloned().collect();
    (!fresh.is_empty()).then(|| append_entry(text, &local_entry(sha, &fresh)))
}

/// Records the local items in the lessons file of the checkout at `root`, once per test and commit.
pub fn record_local(root: &Path, sha: &str, items: &[LocalItem]) -> Result<Recorded, String> {
    let file = root.join(LESSONS);
    let text = std::fs::read_to_string(&file)
        .map_err(|e| format!("{} cannot be read ({e}): run it in a checkout of the repository", file.display()))?;
    match add_local_to_lessons(&text, sha, items) {
        None => Ok(Recorded::Already),
        Some(next) => {
            std::fs::write(&file, next).map_err(|e| format!("{} cannot be written ({e})", file.display()))?;
            Ok(Recorded::Added)
        }
    }
}

/// How a review date near its end is named in the lessons bullet: the key that dedupes it (register id plus `review_by`, user decision 298).
fn review_key(a: &Ahead) -> String {
    format!("`[[{}]] {}` review_by {}", a.kind, a.id, a.review_by)
}

/// The lessons bullet for gates-register entries whose `review_by` is near (user decision 298; ER-41).
pub fn review_entry(items: &[&Ahead]) -> String {
    let mut out =
        "- **From the gates register (ER-41), entries whose review_by is within a week; they block the day after it:**\n".to_string();
    for a in items {
        out.push_str(&format!("  {}.\n", review_key(a)));
    }
    out.push_str("  Next: delete each entry, or move its date with a `Gates-date:` trailer and a user decision.\n");
    out
}

/// The lessons text with the entries of `items` it does not hold yet added in one bullet, `None` when it holds them all: an entry is
/// filed once per register id and `review_by`, not once per push.
pub fn add_review_to_lessons(text: &str, items: &[Ahead]) -> Option<String> {
    let new: Vec<&Ahead> = items.iter().filter(|a| !text.contains(&review_key(a))).collect();
    if new.is_empty() {
        return None;
    }
    Some(append_entry(text, &review_entry(&new)))
}

/// Files the register entries of the checkout at `root` whose review date is near `today` (the edge passes the clock in, ER-12) in the
/// lessons file; the number filed. A register that cannot be read or parsed is an error, never "nothing near" (ER-33).
pub fn record_review_ahead(root: &Path, today: Date) -> Result<usize, String> {
    let reg_file = root.join(REGISTER);
    let src = std::fs::read_to_string(&reg_file).map_err(|e| format!("{} cannot be read ({e})", reg_file.display()))?;
    let (reg, errs) = register::parse(&src);
    if let Some(e) = errs.first() {
        return Err(format!(
            "{} cannot be read whole ({e}), so its review dates are not measured",
            reg_file.display()
        ));
    }
    let ahead = register::review_ahead(&reg, today);
    let file = root.join(LESSONS);
    let text = std::fs::read_to_string(&file).map_err(|e| format!("{} cannot be read ({e})", file.display()))?;
    let Some(next) = add_review_to_lessons(&text, &ahead) else {
        return Ok(0);
    };
    let filed = ahead.iter().filter(|a| !text.contains(&review_key(a))).count();
    std::fs::write(&file, next).map_err(|e| format!("{} cannot be written ({e})", file.display()))?;
    Ok(filed)
}

/// What [`record`] did.
#[derive(Debug, PartialEq, Eq)]
pub enum Recorded {
    /// The entry was added to the lessons file.
    Added,
    /// Every item was in it already; nothing was written.
    Already,
}

/// Records the fix items in the lessons file of the checkout at `root`.
pub fn record(root: &Path, workflow: &str, run: u64, sha: &str, items: &[FixItem]) -> Result<Recorded, String> {
    let file = root.join(LESSONS);
    let text = std::fs::read_to_string(&file)
        .map_err(|e| format!("{} cannot be read ({e}): run it in a checkout of the repository", file.display()))?;
    match add_to_lessons(&text, workflow, run, sha, items) {
        None => Ok(Recorded::Already),
        Some(next) => {
            std::fs::write(&file, next).map_err(|e| format!("{} cannot be written ({e})", file.display()))?;
            Ok(Recorded::Added)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: u64, test: &str) -> FixItem {
        FixItem {
            job: "crate (windows-latest)".into(),
            job_id: id,
            test: test.into(),
            url: format!("https://gitea.invalid/example/paddock/actions/runs/8610/jobs/{id}"),
        }
    }

    const SHA: &str = "b3c254a2d50f1f21e4ce1be3721994e8070e6be5";

    #[test]
    fn the_entry_has_the_shape_of_the_earlier_fix_item_blocks_and_is_added_once() {
        let items = [
            item(44761, "paddock-chromium::it real_browser::a_test"),
            item(44768, "spotter-render::real_browser b_test"),
        ];
        // The end of a list: a bullet continues it, the file stays whole, and C145's rule (a blank line before a heading) holds.
        let lessons = "# Lessons\n\n## A section\n- **From train 18:** `x` (job 1).\n  Next: a failing reproduction for each first.\n";
        let once = add_to_lessons(lessons, "ci.yml", 8610, SHA, &items).expect("added");
        assert!(
            once.starts_with(lessons) && once.contains("- **From the full ci.yml run 8610 (b3c254a2d)"),
            "{once}"
        );
        assert!(
            once.contains("`paddock-chromium::it real_browser::a_test` (job 44761, crate (windows-latest); log https://gitea.invalid/")
        );
        assert!(once.ends_with("  Next: a failing reproduction for each first.\n"));
        assert!(!once.contains("\n\n- **From the full"), "it continues the list: {once}");
        assert!(crate::check::c145::lessons_sites(&once).iter().all(|s| s.kind != "glued"));
        // Idempotent: the same run again adds nothing; another run adds its own.
        assert_eq!(add_to_lessons(&once, "ci.yml", 8610, SHA, &items), None);
        assert!(add_to_lessons(&once, "ci.yml", 8611, SHA, &items).is_some());
        // After a paragraph the bullet gets its blank line.
        let para = add_to_lessons("# L\n\nA paragraph.\n", "ci.yml", 8610, SHA, &items[..1]).unwrap();
        assert!(para.contains("A paragraph.\n\n- **From the full"), "{para}");
    }

    #[test]
    fn record_writes_the_file_once_and_names_a_missing_one() {
        let dir = tempfile::tempdir().unwrap();
        let items = [item(44761, "t::a")];
        let e = record(dir.path(), "ci.yml", 8610, SHA, &items).unwrap_err();
        assert!(e.contains("cannot be read"), "{e}");
        std::fs::create_dir_all(dir.path().join("docs")).unwrap();
        std::fs::write(dir.path().join(LESSONS), "# Lessons\n").unwrap();
        assert_eq!(record(dir.path(), "ci.yml", 8610, SHA, &items), Ok(Recorded::Added));
        assert_eq!(record(dir.path(), "ci.yml", 8610, SHA, &items), Ok(Recorded::Already));
        let text = std::fs::read_to_string(dir.path().join(LESSONS)).unwrap();
        assert_eq!(text.matches("run 8610").count(), 1, "{text}");
    }

    #[test]
    fn a_comment_already_on_the_pull_request_is_not_written_again() {
        let text = format!("queue: x\n{}", lines("ci.yml", 8610, &[item(44761, "t::a")]).join("\n"));
        assert!(already_commented(&["other".into(), format!("{text}\n")], &text));
        assert!(!already_commented(&["other".into()], &text));
    }

    #[test]
    fn a_local_item_is_filed_once_per_test_and_commit_in_the_shape_of_the_earlier_blocks() {
        let items = [
            LocalItem {
                row: "tests crates".into(),
                test: "paddock-ipc::it peer::tests::a".into(),
                log: Some("/runs/x.log".into()),
            },
            LocalItem {
                row: "tests crates".into(),
                test: "paddock-chromium launch::tests::b".into(),
                log: None,
            },
        ];
        let lessons = "# Lessons\n\n## A section\n- **From train 18:** `x` (job 1).\n  Next: a failing reproduction for each first.\n";
        let once = add_local_to_lessons(lessons, SHA, &items).expect("added");
        assert!(
            once.starts_with(lessons) && once.contains("- **From the local gates on b3c254a2d"),
            "{once}"
        );
        assert!(
            once.contains("`paddock-ipc::it peer::tests::a` (gate row tests crates, commit b3c254a2d); log /runs/x.log.\n"),
            "{once}"
        );
        assert!(!once.contains("\n\n- **From the local"), "it continues the list: {once}");
        assert!(crate::check::c145::lessons_sites(&once).iter().all(|s| s.kind != "glued"));
        // Idempotent for the same commit; another commit files again; a partly filed run adds only the new test.
        assert_eq!(add_local_to_lessons(&once, SHA, &items), None);
        assert!(add_local_to_lessons(&once, "0123456789abcdef", &items).is_some());
        let more = [
            items[0].clone(),
            LocalItem {
                row: "tests crates".into(),
                test: "c d".into(),
                log: None,
            },
        ];
        let part = add_local_to_lessons(&once, SHA, &more).expect("the new test");
        assert_eq!(part.matches("`paddock-ipc::it peer::tests::a` (gate row").count(), 1, "{part}");
        assert!(part.contains("`c d` (gate row"));
        assert_eq!(add_local_to_lessons(lessons, SHA, &[]), None);
    }

    #[test]
    fn record_local_writes_the_file_once_and_names_a_missing_one() {
        let dir = tempfile::tempdir().unwrap();
        let items = [LocalItem {
            row: "tests crates".into(),
            test: "t a".into(),
            log: None,
        }];
        assert!(record_local(dir.path(), SHA, &items).unwrap_err().contains("cannot be read"));
        std::fs::create_dir_all(dir.path().join("docs")).unwrap();
        std::fs::write(dir.path().join(LESSONS), "# Lessons\n").unwrap();
        assert_eq!(record_local(dir.path(), SHA, &items), Ok(Recorded::Added));
        assert_eq!(record_local(dir.path(), SHA, &items), Ok(Recorded::Already));
    }

    #[test]
    fn a_near_review_date_is_filed_once_per_entry_and_date() {
        let ahead = |id: &str, by: &str| Ahead {
            kind: "not_gated",
            id: id.into(),
            review_by: Date::parse(by).unwrap(),
        };
        let lessons = "# Lessons\n\n## A section\nText.\n";
        let a = [ahead("C06", "2026-12-13"), ahead("C13", "2026-12-13")];
        let once = add_review_to_lessons(lessons, &a).expect("added");
        assert!(
            once.contains("`[[not_gated]] C06` review_by 2026-12-13") && once.contains("`[[not_gated]] C13` review_by 2026-12-13"),
            "{once}"
        );
        assert!(
            once.contains("Gates-date:") && once.contains("\n\n- **From the gates register"),
            "{once}"
        );
        // the next push or night files nothing again
        assert_eq!(add_review_to_lessons(&once, &a), None);
        // a new entry is filed alone; a moved date is a new item
        let more = add_review_to_lessons(
            &once,
            &[ahead("C13", "2026-12-13"), ahead("C20", "2026-12-14"), ahead("C06", "2026-12-20")],
        )
        .unwrap();
        assert_eq!(more.matches("review_by 2026-12-13").count(), 2, "{more}");
        assert!(more.contains("`[[not_gated]] C20` review_by 2026-12-14") && more.contains("`[[not_gated]] C06` review_by 2026-12-20"));
        assert!(crate::check::c145::lessons_sites(&more).iter().all(|s| s.kind != "glued"));
        assert_eq!(add_review_to_lessons(lessons, &[]), None);
    }

    #[test]
    fn the_filing_reads_the_register_with_an_injected_clock_and_an_unreadable_one_is_not_measured() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("docs")).unwrap();
        std::fs::write(dir.path().join(LESSONS), "# Lessons\n").unwrap();
        // no register: an error, never a pass
        assert!(record_review_ahead(dir.path(), Date::parse("2026-12-07").unwrap()).is_err());
        std::fs::write(dir.path().join(REGISTER), "not = toml = at all").unwrap();
        assert!(
            record_review_ahead(dir.path(), Date::parse("2026-12-07").unwrap())
                .unwrap_err()
                .contains("not measured")
        );
        std::fs::write(dir.path().join(REGISTER), NEAR_REGISTER).unwrap();
        assert_eq!(
            record_review_ahead(dir.path(), Date::parse("2026-12-05").unwrap()).unwrap(),
            0,
            "eight days ahead"
        );
        assert_eq!(record_review_ahead(dir.path(), Date::parse("2026-12-06").unwrap()).unwrap(), 1);
        assert_eq!(
            record_review_ahead(dir.path(), Date::parse("2026-12-07").unwrap()).unwrap(),
            0,
            "once, not per run"
        );
    }
}
