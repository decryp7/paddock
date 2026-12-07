// ci-runs-reader: the fix items of a run that is green with fix items (ADR 0117 WP-4, ER-12)
//! The one accessor that records the fix items of a run that is green with fix items ([`super::green::GradedResult`]), and of a nightly
//! job that stays red ([`red_streaks`], user decision 302).
//!
//! ER-12: a FLAKY test of a crate or app the change did not reach lands, and is recorded with its log as a fix item for the next train.
//! Three places read what this module writes, and none formats it twice:
//! - the pull request comment the queue writes before it lands ([`lines`], read back by [`already_commented`], so a retried tick
//!   never writes it twice);
//! - the landing comment ([`lines`] again);
//! - the project's fix-item home, `docs/lessons.md` ([`record`]: the bullet of [`lessons_entry`], in the shape of the earlier ones,
//!   for example f707a4965, added once whatever the number of calls). The queue cannot commit, so a landing, the queue's or an
//!   integrator's by hand, records here with `./dev ci fix-items --workflow <file> --sha <sha>` on the landed commit.

use super::dispatch_guards::MainRun;
use super::green::FixItem;
use crate::registers::LESSONS;
use std::path::Path;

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

/// The lessons text with the entry added at the end, `None` when the run's items are already in it.
pub fn add_to_lessons(text: &str, workflow: &str, run: u64, sha: &str, items: &[FixItem]) -> Option<String> {
    if items.is_empty() || recorded(text, workflow, run, items) {
        return None;
    }
    let mut out = text.to_string();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    // After a paragraph the bullet needs a blank line; after another bullet it continues the list.
    let last = text.trim_end().lines().last().unwrap_or("");
    if !(last.starts_with("- ") || last.starts_with("  ")) {
        out.push('\n');
    }
    out.push_str(&lessons_entry(workflow, run, sha, items));
    Some(out)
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

/// How long a nightly job may stay red before it is a fix item: more than 2 days (user decision 302).
pub const RED_STREAK_MAX_MS: f64 = 2.0 * 24.0 * 3600.0 * 1000.0;

/// A nightly job that has failed in every nightly since `first_run`.
#[derive(Debug, Clone, PartialEq)]
pub struct RedStreak {
    /// The job's display name (a check's job).
    pub job: String,
    /// The oldest nightly of the streak the reader saw, which names the streak.
    pub first_run: u64,
    /// When it was created, milliseconds since the epoch.
    pub first_ms: f64,
    /// The newest nightly, in which the job is still red.
    pub latest_run: u64,
    /// Whether a nightly in which the job did not fail was seen before `first_run`: the streak's start is known. A window with no such
    /// night only says "red for at least this long"; its `first_run` slides forward as new nights arrive.
    pub bounded: bool,
}

/// The nightly jobs that have been red for more than [`RED_STREAK_MAX_MS`] at `now_ms`, from the finished nightlies that measured
/// something, newest first ([`super::dispatch_guards::read_nightlies`]). A job counts only while it is red in the newest nightly and in
/// every one back to the streak's first; a night in which it did not fail ends the streak. A cancelled job was not measured, so it is
/// neither red nor green. A streak whose first run has no time is not measured (ER-33), never "long enough".
pub fn red_streaks(nightlies: &[MainRun], now_ms: f64) -> Vec<RedStreak> {
    let Some((newest, older)) = nightlies.split_first() else {
        return Vec::new();
    };
    let red = |r: &MainRun, job: &str| r.failed.iter().any(|j| j == job);
    newest
        .failed
        .iter()
        .filter(|job| !job.contains("(cancelled: not measured)"))
        .filter_map(|job| {
            let mut first = newest;
            let mut bounded = false;
            for r in older {
                if red(r, job) {
                    first = r;
                } else {
                    bounded = true;
                    break;
                }
            }
            let first_ms = first.created_ms?;
            (now_ms - first_ms > RED_STREAK_MAX_MS).then(|| RedStreak {
                job: job.clone(),
                first_run: first.id,
                first_ms,
                latest_run: newest.id,
                bounded,
            })
        })
        .collect()
}

fn day_of(ms: f64) -> String {
    crate::check::civil_date((ms / 86_400_000.0).floor() as i64)
}

/// The lessons bullet for a streak, in the shape of the other fix items.
pub fn streak_entry(s: &RedStreak) -> String {
    format!(
        "- **Nightly job `{}` red since nightly run {} ({}), more than 2 days; latest run {} (filed once for this streak):**\n  Next: a failing reproduction first; fix the cause, never the check.\n",
        s.job,
        s.first_run,
        day_of(s.first_ms),
        s.latest_run
    )
}

/// The first runs of the streaks of `job` the text already holds.
fn filed_first_runs(text: &str, job: &str) -> Vec<u64> {
    let key = format!("`{job}` red since nightly run ");
    text.match_indices(&key)
        .filter_map(|(i, k)| {
            let digits: String = text[i + k.len()..].chars().take_while(char::is_ascii_digit).collect();
            digits.parse().ok()
        })
        .collect()
}

/// Whether the text holds this streak: its first run (a bounded streak), or, for one that no green night bounds, a streak of the job that
/// began at or before the oldest night the window holds (the same streak, seen through a window that has slid).
fn filed(text: &str, s: &RedStreak) -> bool {
    filed_first_runs(text, &s.job)
        .iter()
        .any(|&f| if s.bounded { f == s.first_run } else { f <= s.first_run })
}

/// The lessons text with the streaks not in it added, one bullet each, `None` when every streak is in it already.
pub fn add_streaks_to_lessons(text: &str, streaks: &[RedStreak]) -> Option<String> {
    let fresh: Vec<&RedStreak> = streaks.iter().filter(|s| !filed(text, s)).collect();
    if fresh.is_empty() {
        return None;
    }
    let mut out = text.to_string();
    if !out.ends_with('\n') {
        out.push('\n');
    }
    let last = text.trim_end().lines().last().unwrap_or("");
    if !(last.starts_with("- ") || last.starts_with("  ")) {
        out.push('\n');
    }
    for s in fresh {
        out.push_str(&streak_entry(s));
    }
    Some(out)
}

/// Records the streaks in the lessons file of the checkout at `root`, once each ([`Recorded::Already`] when all were in it).
pub fn record_streaks(root: &Path, streaks: &[RedStreak]) -> Result<Recorded, String> {
    let file = root.join(LESSONS);
    let text = std::fs::read_to_string(&file)
        .map_err(|e| format!("{} cannot be read ({e}): run it in a checkout of the repository", file.display()))?;
    match add_streaks_to_lessons(&text, streaks) {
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

    const DAY: f64 = 24.0 * 3600.0 * 1000.0;
    /// 2026-12-01T00:00:00Z.
    const T0: f64 = 1_796_083_200_000.0;

    /// A nightly `day` days after T0 (id 9000 + day) whose failed jobs are `failed`, newest last in the argument of [`nights`].
    fn night(day: u64, failed: &[&str]) -> MainRun {
        MainRun {
            id: 9000 + day,
            workflow: "nightly.yml".into(),
            sha: "0".repeat(40),
            failed: failed.iter().map(|j| j.to_string()).collect(),
            expected: crate::run_scope::ExpectedMap::new(),
            created_ms: Some(T0 + day as f64 * DAY + 3.0 * 3600.0 * 1000.0),
        }
    }

    /// The nightlies newest first, as the reader hands them over.
    fn nights(mut v: Vec<MainRun>) -> Vec<MainRun> {
        v.sort_by_key(|r| std::cmp::Reverse(r.id));
        v
    }

    const JOB: &str = "report-only checks (linux)";

    #[test]
    fn a_nightly_job_red_for_more_than_two_days_is_one_streak_and_a_shorter_one_is_none() {
        // Red on days 1 to 3, read at the end of day 3 (+8 h): 2 days and 5 h since the first red run.
        let runs = nights(vec![night(0, &[]), night(1, &[JOB]), night(2, &[JOB]), night(3, &[JOB])]);
        let now = T0 + 3.0 * DAY + 8.0 * 3600.0 * 1000.0;
        let s = red_streaks(&runs, now);
        assert_eq!(s.len(), 1, "{s:?}");
        assert_eq!(
            (s[0].job.as_str(), s[0].first_run, s[0].latest_run, s[0].bounded),
            (JOB, 9001, 9003, true)
        );
        // Two red nights read the next morning: 1 day and a few hours, not more than 2 days.
        let two = nights(vec![night(0, &[]), night(1, &[JOB]), night(2, &[JOB])]);
        assert_eq!(red_streaks(&two, T0 + 2.0 * DAY + 8.0 * 3600.0 * 1000.0), Vec::new());
    }

    #[test]
    fn a_green_night_ends_a_streak_and_an_older_red_run_does_not_count() {
        let runs = nights(vec![
            night(0, &[JOB]),
            night(1, &[JOB]),
            night(2, &[]),
            night(3, &[JOB]),
            night(4, &[JOB]),
        ]);
        assert_eq!(
            red_streaks(&runs, T0 + 5.0 * DAY),
            Vec::new(),
            "red only since the green night: 1 day"
        );
        // A job that is green in the newest night has no streak at all.
        let healed = nights(vec![night(0, &[JOB]), night(1, &[JOB]), night(2, &[JOB]), night(3, &[])]);
        assert_eq!(red_streaks(&healed, T0 + 4.0 * DAY), Vec::new());
    }

    #[test]
    fn a_run_without_a_time_cannot_make_a_streak() {
        let mut runs = nights(vec![night(0, &[]), night(1, &[JOB]), night(2, &[JOB]), night(3, &[JOB])]);
        runs[2].created_ms = None; // the oldest red run: when the streak began is not known
        assert_eq!(red_streaks(&runs, T0 + 9.0 * DAY), Vec::new(), "not measured is not red for 2 days");
    }

    #[test]
    fn the_streak_files_one_item_once_and_a_new_streak_of_the_same_job_files_another() {
        let runs = nights(vec![night(0, &[]), night(1, &[JOB]), night(2, &[JOB]), night(3, &[JOB])]);
        let streaks = red_streaks(&runs, T0 + 4.0 * DAY);
        let lessons = "# Lessons\n\n## A section\n- an earlier bullet.\n";
        let once = add_streaks_to_lessons(lessons, &streaks).expect("filed");
        assert_eq!(once.matches("red since nightly run 9001").count(), 1, "{once}");
        assert!(
            once.contains(&format!("`{JOB}` red since nightly run 9001 (2026-12-02)")) && once.contains("latest run 9003"),
            "{once}"
        );
        assert!(
            once.starts_with(lessons) && !once.contains("\n\n- **Nightly"),
            "it continues the list: {once}"
        );
        // The next night, the same streak (still red, one night longer): nothing is filed again.
        let longer = nights(vec![
            night(0, &[]),
            night(1, &[JOB]),
            night(2, &[JOB]),
            night(3, &[JOB]),
            night(4, &[JOB]),
        ]);
        assert_eq!(add_streaks_to_lessons(&once, &red_streaks(&longer, T0 + 5.0 * DAY)), None);
        // It heals and goes red again: a new streak, filed once more.
        let again = nights(vec![
            night(3, &[JOB]),
            night(4, &[]),
            night(5, &[JOB]),
            night(6, &[JOB]),
            night(7, &[JOB]),
        ]);
        let second = add_streaks_to_lessons(&once, &red_streaks(&again, T0 + 8.0 * DAY)).expect("a new streak");
        assert!(second.contains("red since nightly run 9005"), "{second}");
        assert_eq!(second.matches("red since nightly run").count(), 2);
    }

    #[test]
    fn a_streak_longer_than_the_window_is_filed_once_not_every_night() {
        // The window never shows a green night: the streak is not bounded, its first run is only the oldest the window holds.
        let first = nights((1..=4).map(|d| night(d, &[JOB])).collect());
        let streaks = red_streaks(&first, T0 + 5.0 * DAY);
        assert!(!streaks[0].bounded);
        let once = add_streaks_to_lessons("# L\n", &streaks).expect("filed");
        // A night later the window has slid: its oldest run is newer than the filed one, so it is the same streak.
        let slid = nights((2..=5).map(|d| night(d, &[JOB])).collect());
        assert_eq!(add_streaks_to_lessons(&once, &red_streaks(&slid, T0 + 6.0 * DAY)), None);
    }

    #[test]
    fn record_streaks_writes_the_file_once() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("docs")).unwrap();
        std::fs::write(dir.path().join(LESSONS), "# Lessons\n").unwrap();
        let runs = nights(vec![night(0, &[]), night(1, &[JOB]), night(2, &[JOB]), night(3, &[JOB])]);
        let s = red_streaks(&runs, T0 + 4.0 * DAY);
        assert_eq!(record_streaks(dir.path(), &s), Ok(Recorded::Added));
        assert_eq!(record_streaks(dir.path(), &s), Ok(Recorded::Already));
        assert_eq!(
            std::fs::read_to_string(dir.path().join(LESSONS))
                .unwrap()
                .matches("red since nightly run")
                .count(),
            1
        );
    }
}
