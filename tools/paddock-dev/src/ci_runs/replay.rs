// ci-runs-reader: the replay suite, real runs through the verdict, reuse, fix-items and trial readers
//! Replays recorded runs of the real server through the readers that decide a landing, and asserts the answers written down in
//! [`SHAPES`] (user decision 96, 2026-11-26).
//!
//! The class: defects in the verdict, reuse and fix-items readers showed up only at a train's landing (the expected map of run 9167,
//! the 200-commit walk of 9150, the first-parent line of 9056), because a narrowed trial never exercises them and a unit test feeds
//! them invented runs. A shape is a folder of `tests/fixtures/runs/<shape>/` made by `./dev ci record-fixture <run>... --name <shape>`
//! (the run, its jobs, the trimmed job logs with the plan job's scope line, earlier attempts, a trial's merge commit); this module
//! serves it as the Gitea server ([`Fake`]) and asks each reader its question. How to add or update a shape: docs/testing/ci-replay.md.
//!
//! What a replay cannot hold is git: the readers take what a commit touched and main's first-parent line as inputs, so a shape
//! declares them ([`Shape::touched`]) and the answer is written down for each.

use super::client::Client;
use super::green::Touched;
use super::testutil::Fake;
use super::{fix_items, reuse, verdict};
use serde_json::{Value, json};
use std::path::PathBuf;

/// What a reader may be told about the change a run tested.
#[derive(Clone, Copy, Debug)]
enum Touch {
    /// No project reached: a FLAKY test anywhere is in untouched code.
    Nothing,
    /// The change cannot be bounded: every target counts as reached.
    Everything,
    /// The reader cannot tell what the change touched.
    Unread,
}

impl Touch {
    fn read(self) -> Option<Touched> {
        self.read_with(&crate::run_scope::ExpectedMap::new())
    }

    /// [`Touch::read`] with the expected map of the run's scope line, which places a job's project (a v3 line holds it).
    fn read_with(self, expected: &crate::run_scope::ExpectedMap) -> Option<Touched> {
        let base = Touched {
            expected: expected.clone(),
            ..Touched::default()
        };
        match self {
            Touch::Nothing => Some(base),
            Touch::Everything => Some(Touched { all: true, ..base }),
            Touch::Unread => None,
        }
    }
}

/// A verdict, as the table writes it. `Red` and `NotMeasured` carry a phrase their reason holds.
#[derive(Debug)]
enum V {
    Green(u64),
    /// Green with fix items: the run and a phrase the first fix item's test holds.
    FixItems(u64, &'static str),
    Red(Option<u64>, &'static str),
    NotMeasured(&'static str),
}

/// What a reuse decision is, as the table writes it.
#[derive(Debug)]
enum R {
    Skip(u64),
    Run(&'static str),
}

/// What the trial reader says, as the table writes it.
#[derive(Debug)]
enum T {
    Green,
    Red(&'static str),
    NotMeasured(&'static str),
}

/// The apps a shape's trial must have tested (`--needs-apps`), by shape name; a shape not listed needs none.
const TRIAL_NEEDS: &[(&str, &[&str])] = &[(
    "trial-own-workflow-debrief",
    &["debrief", "dyno", "pitcrew", "pitwall", "shell-demo", "spotter", "workbench-demo"],
)];

/// Which workflow an app had for itself on the day of the recorded trials: Debrief alone, `debrief.yml`. It is written down here and not
/// read from today's contract, because a recorded run keeps the jobs of its day while the contract goes on (roadmap 2043).
fn own_workflow_of_that_day(app: &str) -> Option<String> {
    (app == "debrief").then(|| "debrief.yml".to_string())
}

/// One recorded shape and what every reader must answer on it.
struct Shape {
    /// The folder below `tests/fixtures/runs`.
    name: &'static str,
    /// The workflow file whose runs are asked.
    workflow: &'static str,
    /// The run whose commit is asked about (its `head_sha` is read from the recording).
    run: u64,
    /// The run that asks, left out of the list (a push run asking whether an earlier run tested its commit).
    asking: Option<u64>,
    /// What the change touched, for the FLAKY grade.
    touched: Touch,
    /// The verdict on the declared scope.
    on_scope: V,
    /// The verdict a landing reads (`ci verdict --landing`): a run of its own diff's narrowed selection lands the train too.
    on_landing: V,
    /// The reuse decision for the asking push, `None` when the shape is no push.
    reuse: Option<R>,
    /// The member's trial verdict, `None` when the shape is no trial.
    trial: Option<T>,
    /// Why: one line.
    why: &'static str,
}

/// The shapes. Add one when a reader changes (docs/testing/ci-replay.md); each answer has its reason in `why`.
///
/// Recorded on origin/main 167e0473a (v2 scope lines, the rows marked D2) and 696f472f4 (v3, after job-model WP-2, ADR 0123): a v2 line
/// is never reused (D2), so the readers say "not measured" for it, expected and not a fault. The old-line column is the report-only
/// phase's basis and does not read the scope line.
const SHAPES: &[Shape] = &[
    Shape {
        name: APP_RELEASE_SHAPE,
        workflow: "dyno-release.yml",
        run: 15558,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Green(15558),
        on_landing: V::Green(15558),
        reuse: None,
        trial: None,
        why: "the release of Dyno 1.2.3, started by its tag: each job that its scope line names ran and is green. Its artifacts are left out",
    },
    Shape {
        name: "green-train",
        workflow: "ci.yml",
        run: 9170,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::NotMeasured("version 2"),
        on_landing: V::NotMeasured("version 2"),
        reuse: None,
        trial: None,
        why: "D2: a v2 line (a train landing run of its diff's selection, smoke icons) is not measured by the v3 readers; before WP-2 it landed the train",
    },
    Shape {
        name: "green-refused-by-old-reader",
        workflow: "ci.yml",
        run: 9167,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(Some(9167), "reference apps (shard 1/2)"),
        on_landing: V::Red(Some(9167), "reference apps (shard 1/2)"),
        reuse: None,
        trial: None,
        why: "v3 line from before the planner fix: its expected map lists the e2e legs a train skips, so the green run is refused as not run (the 9167 defect, now a planner-side fix; 9180 is the fixed shape)",
    },
    Shape {
        name: "red-one-flaky",
        workflow: "ci.yml",
        run: 9168,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::NotMeasured("version 2"),
        on_landing: V::NotMeasured("version 2"),
        reuse: None,
        trial: None,
        why: "D2: a v2 line, not measured; the FLAKY grade itself is replayed from this run's logs in the fix-items test below",
    },
    Shape {
        name: "push-reused",
        workflow: "ci.yml",
        run: 9170,
        asking: Some(9171),
        touched: Touch::Nothing,
        on_scope: V::NotMeasured("version 2"),
        on_landing: V::NotMeasured("version 2"),
        reuse: Some(R::Run("version 2")),
        trial: None,
        why: "D2: the push 9171 asks about a commit whose run has a v2 line, so it is not reused and the push runs in full (before WP-2 it skipped, 9170)",
    },
    Shape {
        name: "failed-only-round",
        workflow: "ci.yml",
        run: 9147,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::NotMeasured("version 2"),
        on_landing: V::NotMeasured("version 2"),
        reuse: None,
        trial: None,
        why: "D2: the green failed-only round (9147 reran the one job of 9146) has a v2 line: not measured; it proved nothing for the commit before either (ER-10)",
    },
    Shape {
        name: "failed-only-round",
        workflow: "ci.yml",
        run: 9146,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::NotMeasured("version 2"),
        on_landing: V::NotMeasured("version 2"),
        reuse: None,
        trial: None,
        why: "D2: the red failed-only round (a test failed both tries), a v2 line: not measured",
    },
    Shape {
        name: "nightly",
        workflow: "nightly.yml",
        run: 9103,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::NotMeasured("version 2"),
        on_landing: V::NotMeasured("version 2"),
        reuse: None,
        trial: None,
        why: "D2: a scheduled nightly (red, 6 jobs failed), a v2 line. The nightly declares ci.yml's scope, so it never decides a landing or a tag",
    },
    Shape {
        name: "member-trial",
        workflow: "ci.yml",
        run: 9163,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::NotMeasured("version 2"),
        on_landing: V::NotMeasured("version 2"),
        reuse: None,
        trial: Some(T::NotMeasured("version 2")),
        why: "D2: a member's trial with a v2 line: not measured, never green (a trial is no landing proof either)",
    },
    Shape {
        name: "green-full-v3",
        workflow: "ci.yml",
        run: 9180,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Green(9180),
        on_landing: V::Green(9180),
        reuse: None,
        trial: None,
        why: "a full green train run with a v3 line and a clean shadow: the newest full run decides, green",
    },
    Shape {
        name: "green-test-cache-not-held",
        workflow: "ci.yml",
        run: 9180,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Green(9180),
        on_landing: V::Green(9180),
        reuse: None,
        trial: None,
        why: "SYNTHETIC (user decision 287): run 9180 with a `Test cache not held (record)` step added to `crate (macos-latest)` (no recorded run has one yet; the step runs only when a test-cache step wrote `held=false`): still green and landable, because the tests ran; the verdict shows one notice naming the job",
    },
    Shape {
        name: "branch-landing",
        workflow: "ci.yml",
        run: 10791,
        asking: Some(10800),
        touched: Touch::Nothing,
        on_scope: V::Green(10791),
        on_landing: V::Green(10791),
        reuse: Some(R::Skip(10791)),
        trial: None,
        why: "a branch landed without a train (decisions 709, 758): the full dispatch 10791 on the branch ref is its counting run, and the fast-forward push 10800 to main skips and reuses it (ER-49)",
    },
    Shape {
        name: "push-reused-v3",
        workflow: "ci.yml",
        run: 9180,
        asking: Some(9181),
        touched: Touch::Nothing,
        on_scope: V::Green(9180),
        on_landing: V::Green(9180),
        reuse: Some(R::Skip(9180)),
        trial: None,
        why: "the push 9181 asks about the commit train run 9180 fully tested: it skips and reuses 9180 (ER-49)",
    },
    Shape {
        name: "flaky-noncargo-reach",
        workflow: "ci.yml",
        run: 9329,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(None, "only partial: 9329"),
        on_landing: V::FixItems(9329, "the_queue_model_has_no_wait_cycle"),
        reuse: None,
        trial: None,
        why: "train aa before its fix (landing run, smoke icons): a FLAKY paddock-throttle test; with nothing touched it is a fix item and the landing is green; the grade on a real plan is the test below",
    },
    Shape {
        name: "flaky-ci-header-reach",
        workflow: "ci.yml",
        run: 9503,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::FixItems(9503, "a_run_tells_its_caller_who_it_started"),
        on_landing: V::FixItems(9503, "a_run_tells_its_caller_who_it_started"),
        reuse: None,
        trial: None,
        why: "train al (full landing run): two FLAKY paddock-proc tests; with nothing touched they are fix items and the landing is green; the grade on the real plan is the test below (user decision 173)",
    },
    Shape {
        name: "landing-flaky-own-diff",
        workflow: "ci.yml",
        run: 11612,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(None, "only partial: 11612"),
        on_landing: V::FixItems(11612, "the_start_at_login_switch_also_switches_the_apps_own_login_item"),
        reuse: None,
        trial: None,
        why: "a lockfile-only landing (decision 863 of 2026-12-22): a FLAKY paddock-shell test on Windows; which commit its change is measured from is the test below, on the recorded plans of both ranges",
    },
    Shape {
        name: "stuck-landing-base",
        workflow: "ci.yml",
        run: 11526,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(None, "only partial: 11527"),
        on_landing: V::Green(11526),
        reuse: None,
        trial: None,
        why: "run 11526 of 2026-12-21 (decision 884 of 2026-12-22): shared CI actions changed, so the icons, tools and ui projects ran a smoke set; it lands, and it is the base of the next landing, which the old rule refused for 15 hours; the base search over the recorded runs is the test below",
    },
    Shape {
        name: "later-manual-run-same-commit",
        workflow: "ci.yml",
        run: 11652,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(None, "only partial: 11652"),
        on_landing: V::FixItems(11652, "a_change_the_result_already_has_is_no_whole_file_take"),
        reuse: None,
        trial: None,
        why: "main's f6d835f0d (2026-12-22): its landing run 11644 was green, then a manual whole-tree dispatch 11651 of the same commit went red on tests the landing never ran (dyno vitest, a Windows crate test); landings 11652 and 11655 were then graded from the wide base and stopped by paddock-dev FLAKY tests their own diffs do not reach (decision 884 follow-up); the base and the grade are the tests below",
    },
    Shape {
        name: "member-trial-v3",
        workflow: "ci.yml",
        run: 9179,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(None, ""),
        on_landing: V::Red(None, ""),
        reuse: None,
        trial: Some(T::Green),
        why: "a member's trial with a v3 line that ran only its affected jobs (eslint and icons not run): the trial reader grades a trial on its own scope line (every expected job ran and passed), so it is green; the full scope is the landing verdict's",
    },
    Shape {
        name: "member-trial-prebuild",
        workflow: "ci.yml",
        run: 9484,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(None, ""),
        on_landing: V::Red(None, ""),
        reuse: None,
        trial: Some(T::Green),
        why: "a member's trial (ADR 0126 WP-1, ci/dev-prebuild-job) whose run has the optional `dev-tool-prebuild (windows-latest)` job, which no scope line expects: the trial reader grades it on its own scope line, green; a prebuild that were skipped, cancelled or failed would leave it green too (the model's `optional` jobs are never expected: tests/it/dev_prebuild_job.rs)",
    },
    Shape {
        name: "lost-report-rerun",
        workflow: "ci.yml",
        run: 9388,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(None, "a landing run"),
        on_landing: V::Green(9388),
        reuse: None,
        trial: None,
        why: "train ad's run, in place rerun: the `ui` job failed on attempt 1 with all 18 steps success and a log that ran to its clean-up (the runner's final report was lost), so the rerun's green counts for the landing (user decision 137, 2026-11-28); it is a landing run, never a full one, so the full-run bases still say so",
    },
    Shape {
        name: "failing-step-rerun",
        workflow: "ci.yml",
        run: 9280,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(None, "no ci.yml run for"),
        on_landing: V::Red(None, "no ci.yml run for"),
        reuse: None,
        trial: Some(T::Green),
        why: "a trial whose `crates` job was marked failed on attempt 1: its log ran clean to `Job succeeded` at 15:31:19, and the server closed its steps (the orphan guardian, cargo deny) as `failure` six minutes later. User decision 388 (2026-12-12) over 137 (which had called it a real failure): Gitea's state disagrees with the log, so with no result record the first attempt proves nothing, and the rerun in which that job passed decides: green, one notice",
    },
    Shape {
        name: "trial-flaky-dyno-windows",
        workflow: "ci.yml",
        run: 10218,
        asking: None,
        touched: Touch::Everything,
        on_scope: V::Red(None, "no ci.yml run for"),
        on_landing: V::Red(None, "no ci.yml run for"),
        reuse: None,
        trial: Some(T::Red("a job of the run failed")),
        why: "member m2's trial, 4 FLAKY dyno-platform tests on Windows (each failed once, passed its retry): the plan reaches the code, so the trial is red (ER-12, decision 96)",
    },
    Shape {
        name: "trial-flaky-dyno-windows",
        workflow: "ci.yml",
        run: 10218,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(None, "no ci.yml run for"),
        on_landing: V::Red(None, "no ci.yml run for"),
        reuse: None,
        trial: Some(T::Green),
        why: "the same run when the plan reaches nothing of dyno: FLAKY tests in untouched code are fix items, the trial is green, not red as before",
    },
    Shape {
        name: "trial-playwright-flaky-e2e",
        workflow: "ci.yml",
        run: 10212,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(None, "no ci.yml run for"),
        on_landing: V::Red(None, "no ci.yml run for"),
        reuse: None,
        trial: Some(T::Green),
        why: "a trial whose dyno e2e job failed once in a Playwright test that passed its retry (`1 flaky`), and a Windows paddock-dev test that did too: both are test runners, the plan reaches neither test, so the trial is green; the tool's `command failed (exit N): ... npx playwright test` annotation was read as a step that is no test",
    },
    Shape {
        name: "trial-plan-log-truncated",
        workflow: "ci.yml",
        run: 10253,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(None, "no ci.yml run for"),
        on_landing: V::Red(None, "no ci.yml run for"),
        reuse: None,
        trial: Some(T::NotMeasured("logged no \"plan scope: \" line")),
        why: "a green trial whose plan job's log ended after the checkout step (the server kept 7.8 KB) and which saved no scope in its plan record: the scope cannot be read from either place, so not measured, never green (ER-33)",
    },
    Shape {
        name: "trial-own-workflow-debrief",
        workflow: "ci.yml",
        run: 10255,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(None, "no ci.yml run for"),
        on_landing: V::Red(None, "no ci.yml run for"),
        reuse: None,
        trial: Some(T::Green),
        why: "a member that reaches debrief and six apps whose legs are ci.yml's: debrief's leg is its own workflow (`workflow` in apps/debrief/paddock.ci.json), so the debrief.yml trial of the same member (run 10258, green) is that app's leg and the trial is green",
    },
    Shape {
        name: "trial-flaky-spotter-render",
        workflow: "ci.yml",
        run: 10216,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(None, "no ci.yml run for"),
        on_landing: V::Red(None, "no ci.yml run for"),
        reuse: None,
        trial: Some(T::Green),
        why: "member m2's trial, one FLAKY spotter-render real_browser test on Windows, the plan not reaching spotter: green with a fix item",
    },
    Shape {
        name: "trial-flaky-spotter-render",
        workflow: "ci.yml",
        run: 10216,
        asking: None,
        touched: Touch::Unread,
        on_scope: V::Red(None, "no ci.yml run for"),
        on_landing: V::Red(None, "no ci.yml run for"),
        reuse: None,
        trial: Some(T::NotMeasured("")),
        why: "the same run when the plan cannot be read: a FLAKY test is not measured, never untouched (ER-33)",
    },
    Shape {
        name: "results-overwritten-flaky",
        workflow: "ci.yml",
        run: 10803,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::NotMeasured("the nextest results show no failing or flaky test but the log names one"),
        on_landing: V::NotMeasured("the nextest results show no failing or flaky test but the log names one"),
        reuse: None,
        trial: None,
        why: "run 10803 (job 76051): the crate job ran nextest's ci profile five times and each run wrote the same junit.xml, so the uploaded results held only the last run's 129 tests; the first run's FLAKY test is in the log only, and the reader says not measured, never green (fixed in ci.yml by `ci test-results keep`)",
    },
    Shape {
        name: "lost-report-ui-failed",
        workflow: "ci.yml",
        run: 9501,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(Some(9501), "paddock-dev (windows-latest)"),
        on_landing: V::Red(Some(9501), "paddock-dev (windows-latest)"),
        reuse: None,
        trial: None,
        why: "train al, before any record existed: `ui` had all 18 steps success and a clean log yet was marked failed (a lost report), and `paddock-dev (windows-latest)` failed for real; the real failure is red (a complete run on the declared scope); with no record `ui` alone would be not measured (job_record tests)",
    },
    Shape {
        name: "lost-log-quick-failed",
        workflow: "ci.yml",
        run: 9502,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::NotMeasured("result record"),
        on_landing: V::NotMeasured("result record"),
        reuse: None,
        trial: None,
        why: "train al, before any record existed: `quick checks` ended with every step failed in one second and the server had no log; every other job passed. A failed job with no log and no record proves nothing: not measured, never green and never a guess (decision 172, ER-33)",
    },
    Shape {
        name: "lost-log-record-all-passed",
        workflow: "ci.yml",
        run: 9502,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Green(9502),
        on_landing: V::Green(9502),
        reuse: None,
        trial: None,
        why: "synthetic positive on run 9502: the job's own record (status success, no failing step) turns the missing log into a proven lost report, so the landing run is green with one notice; it is a complete run, so the full-run and the landing answers agree",
    },
    Shape {
        name: "lost-log-record-step-failed",
        workflow: "ci.yml",
        run: 9502,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(Some(9502), "audit"),
        on_landing: V::Red(Some(9502), "audit"),
        reuse: None,
        trial: None,
        why: "synthetic negative on run 9502: the job's own record shows its `audit` step failed, so the missing log does not make it a lost report: red",
    },
    Shape {
        name: "cut-log-success",
        workflow: "ci.yml",
        run: 9510,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::NotMeasured("summary"),
        on_landing: V::NotMeasured("summary"),
        reuse: None,
        trial: None,
        why: "train am, run 9510: `crate (ubuntu-latest, 2/3)` was marked success but the Linux runner cut its log at test 659 of 2691 (no nextest summary). The reuse reader already said not measured while the verdict and landing-held counted it complete (ER-49: one definition); both now read `job_record::finished`: a cut log is complete only when the job's own record shows it finished, so the landing is not held",
    },
    Shape {
        name: "job-record-cut-log",
        workflow: "ci.yml",
        run: 10523,
        asking: Some(10524),
        touched: Touch::Nothing,
        on_scope: V::Red(None, "a landing run"),
        on_landing: V::Green(10523),
        reuse: None,
        trial: None,
        why: "train bw's full run 10523: job 74443's log stops at test 1411 of 1414 but its own result record (decision 172) shows it finished and green. The verdict and landing-held counted it; `ci reuse` read the cut log alone and ran the push 10524 in full again (79 runner-minutes). All three now read `job_record::finished` (user decision 550, one reader of \"is this job green\"), so the push skips and reuses 10523 (the test `a_job_whose_log_is_cut_but_whose_record_is_green_is_reusable`; a replay holds no git, so the push's base is not asked here)",
    },
    Shape {
        name: "inactive-app-push-plan-only",
        workflow: "debrief.yml",
        run: 9548,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(None, "only partial: 9548"),
        on_landing: V::Red(None, "only partial: 9548"),
        reuse: None,
        trial: None,
        why: "debrief.yml on main while Debrief was inactive (docs/ci-active-apps.toml `active = []`, decision 193): Gitea marks the run success, but only its plan job ran and its scope line declares `ran` as nothing, so no reader counts it: not a full run, not a base, never green for Debrief (the push's reuse is not asked). The green mark is Gitea's alone",
    },
    Shape {
        name: "inactive-app-schedule-plan-only",
        workflow: "debrief.yml",
        run: 9525,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(None, "only partial: 9525"),
        on_landing: V::Red(None, "only partial: 9525"),
        reuse: None,
        trial: None,
        why: "the daily scheduled debrief.yml while Debrief was inactive: schedule-skip ended it, only the plan job ran and Gitea showed success (the run the weekly schedule replaces); no reader counts it, as for the push run",
    },
    Shape {
        name: "teardown-stall",
        workflow: "ci.yml",
        run: 9795,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(None, ""),
        on_landing: V::Red(None, ""),
        reuse: None,
        trial: Some(T::Red("a job of the run failed")),
        why: "a member's trial whose `paddock-dev (ubuntu-latest, 2/3)` job passed every step it ran and has a log that ends at the container clean-up, closed as failed four minutes later: the Linux runner's teardown stall (user decision 289), which rule54 and triage call infra (ci_runs::infra). Beside it `paddock-dev (windows-latest)` failed a test for real, so the trial is red and no rerun can make it green",
    },
    Shape {
        name: "teardown-stall",
        workflow: "ci.yml",
        run: 9837,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(None, ""),
        on_landing: V::Red(None, ""),
        reuse: None,
        trial: Some(T::Green),
        why: "the same stall in the `ui` job of fix/no-exec-via-shared-hard-link's trial (all 19 steps success, the log ends at the container clean-up, closed as failed 5.5 minutes later); its job record proves a lost report, so the trial is green",
    },
    Shape {
        name: "runner-lost-disk-access",
        workflow: "debrief.yml",
        run: 10366,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(Some(10366), "infra: runner lost disk access"),
        on_landing: V::Red(Some(10366), "infra: runner lost disk access"),
        reuse: None,
        trial: None,
        why: "Debrief's rule 54 run on a throwaway ref (user decision 421): the macOS runner lost its disk access, so job-isolation could not read kept-folders.txt and act could not write outputcmd.txt (`Operation not permitted` under the runner's work root). The one failed job is infra, rerun alone once; the verdict and release jobs were skipped",
    },
    Shape {
        name: "runner-lost",
        workflow: "ci.yml",
        run: 10237,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(Some(10237), "infra: runner runner-3 lost"),
        on_landing: V::Red(Some(10237), "infra: runner runner-3 lost"),
        reuse: None,
        trial: None,
        why: "a train's full run whose `app spotter (windows-latest)` job lost its runner mid-run (user decision 393): the log stops inside the test step, every later step is `failure`, no result record was uploaded, and the server lists the runner as offline; the red names the runner (`runners.json` is the fake runners API)",
    },
    Shape {
        name: "checkout-lost-server",
        workflow: "ci.yml",
        run: 11269,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(None, "only partial: 11269"),
        on_landing: V::Green(11269),
        reuse: None,
        trial: None,
        why: "a train's full run, in place rerun: the `ui` job's first attempt failed in `actions/checkout` after 2m14s (git's lazy fetch of the missing blobs lost the server: `RPC failed`, `early EOF`, `could not fetch ... from promisor remote`), no step of ours ran, and the rerun's attempt passed: the one table of infra shapes a passed rerun settles (`infra::rerun_accepts`), read by `land` (`classify`) and by the verdict readers",
    },
    Shape {
        name: "gitea-state-log-succeeded",
        workflow: "ci.yml",
        run: 10149,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(None, "only partial: 10149"),
        on_landing: V::Green(10149),
        reuse: None,
        trial: None,
        why: "train bk's full run: Gitea marked `crate (ubuntu-latest, 1/3)` failed while its steps all passed or were skipped and its log ends `Job succeeded` (user decision 388: Gitea's state disagrees with the log). Its own result record shows every step passed, so decision 172 proves it green with no rerun (rule54 and triage, which read no record, call it infra)",
    },
    Shape {
        name: "gitea-state-no-log",
        workflow: "ci.yml",
        run: 10144,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::NotMeasured("Gitea state disagrees with the log"),
        on_landing: V::NotMeasured("Gitea state disagrees with the log"),
        reuse: None,
        trial: Some(T::NotMeasured("Gitea state disagrees with the log")),
        why: "a member's trial whose `app dyno (ubuntu-latest, e2e-1)` Gitea marked failed with no log and every step 'failed' in the same second (nothing ran) and no result record (user decision 388): not measured, never a pass, the next step one rerun of that job alone",
    },
];

/// A recorded artifact reader shape: what the real server answered for a run's artifacts (the list, the redirect of the download, the
/// zip), replayed through the reader of the plan record (`ci_runs::artifact::scope_of_run`, ADR 0117 amendment D13).
struct ArtifactShape {
    /// The folder below `tests/fixtures/runs`.
    name: &'static str,
    /// The run whose `plan-record` artifact is read.
    run: u64,
    /// The artifact's id in the recording.
    artifact: u64,
    /// Why: one line.
    why: &'static str,
}

/// The artifact shapes. Add one when the reader of an Actions API endpoint other than runs and jobs changes.
const ARTIFACT_SHAPES: &[ArtifactShape] = &[
    ArtifactShape {
        name: "job-record-artifacts",
        run: 9516,
        artifact: 97285,
        why: "Gitea 28.4, the trial of feat/job-result-records: every graded job's last step uploaded `job-record-<job>-a1` through the v4 fork, next to the plan job's `plan-record`; the runner's `steps` context holds every step, numbered, with its outcome",
    },
    ArtifactShape {
        name: "plan-record-artifact",
        run: 9272,
        artifact: 94252,
        why: "Gitea 28.4, trial of fix/plan-records-artifact: the plan job's v4 upload is listed by the REST API and its zip download answers 302 to a signed /zip/raw URL (a v3 upload was not listed: docs/research/2026-11-ci-artifacts-v4.md)",
    },
];

/// A recorded failed run and the one-line first error `ci rule54` prints for its failed job (user decision 349, ER-21): read from the
/// failed step's own part of the log through the job's step list, never from text anywhere in the job.
struct FirstErrorShape {
    /// The folder below `tests/fixtures/runs`.
    name: &'static str,
    /// The run.
    run: u64,
    /// Its failed job.
    job: &'static str,
    /// The first error the reader prints for it.
    error: &'static str,
    /// A line of the recorded log that is NOT the answer (the trap the shape holds) and the reader must not print, when the recording
    /// keeps one.
    trap: Option<&'static str>,
    /// Why: one line.
    why: &'static str,
}

/// The first-error shapes. Add one when a first error named the wrong line.
const FIRST_ERROR_SHAPES: &[FirstErrorShape] = &[
    FirstErrorShape {
        name: "first-error-cargo-deny",
        run: 9969,
        job: "gates (version, icons, ui, app)",
        error: "no error found; it ended with: advisories FAILED, bans ok, licenses ok, sources ok (step \"App (fmt, clippy, tests on the mock runtime, advisories)\" exited with code 1)",
        trap: Some("no-such-drawio"),
        why: "shell-demo-release, rule 54 run on train bb's successor (2026-12-09): `cargo deny` failed on the yanked serde 1.0.229 and printed no annotation; the one line named a passing step's negative control (`svg-drift: draw.io ... no-such-drawio`, printed minutes before the failing step) instead",
    },
    FirstErrorShape {
        name: "first-error-compile-error",
        run: 9846,
        job: "app pitcrew (windows-latest)",
        error: "error[E0433]: cannot find type `CacheReason` in this scope",
        trap: None,
        why: "pitcrew-release on train bb's throwaway ref (2026-12-06): a Windows compile error, the first shape of the class (the first error was the script's own `echo \"::error::rustup ...\"` source line; the recorder keeps no such line, a_script_line_that_mentions_an_error_annotation_is_not_the_first_error holds it); the step's own compiler line wins over the `failed (exit 101)` wrapper",
    },
    FirstErrorShape {
        name: "first-error-passed-test",
        run: 12214,
        job: "run-test (windows-latest)",
        error: "error: test run failed (step \"Tests (stress)\" exited with code 100)",
        trap: Some("libduckdb are not ready"),
        why: "one of 4364 tests failed, and a passed test had printed an `::error::` (2026-12-25): nextest shows the output of passed tests in this workflow, and the runner writes such a line without its indent, so it looked like the step's own",
    },
    FirstErrorShape {
        name: "first-error-lint",
        run: 12445,
        job: "crate (ubuntu-latest)",
        error: "error: use of a disallowed method `paddock_proc::runstate::run_state` at paddock-proc/src/supervised.rs:1301:20",
        trap: Some("generated 1 warning"),
        why: "Clippy forbade a call, twice; cargo ended with a warning about its workspace, and that last line was shown as the error (2026-12-26, roadmap 1804)",
    },
];

pub(crate) fn dir_of(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runs").join(name)
}

/// The server of a shape: the recorded files plus the lists the readers ask for (`head_sha=`, `event=workflow_dispatch`).
fn serve(name: &str) -> Fake {
    serve_edited(name, &|_| {})
}

/// [`serve`] with the recorded run list changed by `edit` first (a run taken out, or set back to running).
fn serve_edited(name: &str, edit: &dyn Fn(&mut Vec<Value>)) -> Fake {
    let mut f = Fake::from_dir(&dir_of(name), "example/paddock");
    let api = "https://gitea.invalid/api/v1/repos/example/paddock/actions";
    let mut runs = f.take_runs();
    edit(&mut runs);
    let mut shas: Vec<String> = runs.iter().filter_map(|r| r["head_sha"].as_str().map(str::to_string)).collect();
    shas.sort();
    shas.dedup();
    for s in shas {
        let of: Vec<&Value> = runs.iter().filter(|r| r["head_sha"].as_str() == Some(&s)).collect();
        f.json(
            &format!("{api}/runs?head_sha={s}&limit=50&page=1"),
            json!({"total_count": of.len(), "workflow_runs": of}),
        );
    }
    let dispatched: Vec<&Value> = runs.iter().filter(|r| r["event"] == "workflow_dispatch").collect();
    f.json(
        &format!("{api}/runs?event=workflow_dispatch&limit=50&page=1"),
        json!({"total_count": dispatched.len(), "workflow_runs": dispatched}),
    );
    f
}

fn client(f: &mut Fake) -> Client<'_> {
    Client::new(f, "https://gitea.invalid", "example/paddock", "t")
}

fn run_json(name: &str, run: u64) -> Value {
    serde_json::from_slice(&std::fs::read(dir_of(name).join(format!("run-{run}.json"))).unwrap()).unwrap()
}

fn matches(got: &verdict::Verdict, want: &V) -> bool {
    use verdict::Verdict as G;
    match (got, want) {
        (G::Green { run }, V::Green(w)) => run == w,
        (G::GreenWithFixItems { run, items }, V::FixItems(w, phrase)) => run == w && items.iter().any(|i| i.test.contains(phrase)),
        (G::Red { run, reason }, V::Red(w, phrase)) => run == w && reason.contains(phrase),
        (G::NotMeasured(why), V::NotMeasured(phrase)) => why.contains(phrase),
        _ => false,
    }
}

fn landing_of(s: &Shape) -> verdict::Verdict {
    let sha = run_json(s.name, s.run)["head_sha"].as_str().unwrap().to_string();
    let mut f = serve(s.name);
    let touched = s.touched;
    verdict::landing_verdict_with(&mut client(&mut f), s.workflow, &sha, s.asking, &mut |_, _| touched.read()).0
}

fn verdict_of(s: &Shape, touched: Touch) -> verdict::Verdict {
    let sha = run_json(s.name, s.run)["head_sha"].as_str().unwrap().to_string();
    let mut f = serve(s.name);
    verdict::verdict_with_touched_for(
        &mut client(&mut f),
        s.workflow,
        &sha,
        s.asking,
        false,
        &mut |_| Vec::new(),
        &mut |_, _| touched.read(),
    )
}

/// What the trial of `s` says on the server `f`.
fn trial_of(s: &Shape, f: &mut Fake) -> verdict::Trial {
    let run = run_json(s.name, s.run);
    let branch = run["head_branch"].as_str().unwrap().strip_prefix("trial/").unwrap().to_string();
    let commit = std::fs::read(dir_of(s.name).join(format!("commit-{}.json", run["head_sha"].as_str().unwrap()))).unwrap();
    let commit: Value = serde_json::from_slice(&commit).unwrap();
    let member = commit["parents"][1]["sha"].as_str().unwrap().to_string();
    let needs: Vec<String> = TRIAL_NEEDS
        .iter()
        .find(|(n, _)| *n == s.name)
        .map(|(_, a)| a.iter().map(|a| a.to_string()).collect())
        .unwrap_or_default();
    verdict::trial_with_own_workflows(
        &mut client(f),
        s.workflow,
        &branch,
        &member,
        &needs,
        None,
        &own_workflow_of_that_day,
        &mut |_, _| s.touched.read(),
    )
}

#[test]
fn every_shape_is_answered_as_written_down() {
    assert!(!SHAPES.is_empty(), "the replay suite holds no shape");
    let mut wrong = Vec::new();
    for s in SHAPES {
        let a = verdict_of(s, s.touched);
        if !matches(&a, &s.on_scope) {
            wrong.push(format!("{}: on the scope {a:?}, wanted {:?} ({})", s.name, s.on_scope, s.why));
        }
        let c = landing_of(s);
        if !matches(&c, &s.on_landing) {
            wrong.push(format!("{}: on landing {c:?}, wanted {:?} ({})", s.name, s.on_landing, s.why));
        }
        if let Some(want) = &s.reuse {
            let sha = run_json(s.name, s.asking.unwrap())["head_sha"].as_str().unwrap().to_string();
            let mut f = serve(s.name);
            let got = reuse::decide_with_touched(
                &mut client(&mut f),
                s.workflow,
                &sha,
                s.asking,
                &mut |tips| tips.iter().filter(|t| **t != sha).cloned().collect(),
                &mut |_, _| s.touched.read(),
                &mut |_, _| false,
            );
            let ok = match (&got, want) {
                (reuse::Reuse::Skip { run, .. }, R::Skip(w)) => run == w,
                (reuse::Reuse::Run(why), R::Run(phrase)) => why.contains(phrase),
                _ => false,
            };
            if !ok {
                wrong.push(format!("{}: reuse {got:?}, wanted {want:?} ({})", s.name, s.why));
            }
        }
        if let Some(want) = &s.trial {
            let got = trial_of(s, &mut serve(s.name));
            let ok = match (&got, want) {
                (verdict::Trial::Green { run }, T::Green) => *run == s.run,
                (verdict::Trial::Red { run, reason }, T::Red(phrase)) => *run == s.run && reason.contains(phrase),
                (verdict::Trial::NotMeasured(why), T::NotMeasured(phrase)) => why.contains(phrase),
                _ => false,
            };
            if !ok {
                wrong.push(format!("{}: trial {got:?}, wanted {want:?} ({})", s.name, s.why));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A job list that the server gives without one of its jobs may have lost the red one: no reader takes it for a green run, and none reads it
/// as a run without that job.
#[test]
fn a_run_whose_job_list_is_not_whole_is_not_measured_by_any_reader() {
    let whole = |what: &str, why: &str| assert!(why.contains("never as a whole"), "{what}: {why}");
    let mut green = 0;
    for s in SHAPES {
        let cut = || {
            let mut f = serve(s.name);
            f.cut_jobs(s.run);
            f
        };
        let sha = run_json(s.name, s.run)["head_sha"].as_str().unwrap().to_string();
        green += usize::from(matches!(landing_of(s), verdict::Verdict::Green { run } if run == s.run));
        let landing = verdict::landing_verdict_with(&mut client(&mut cut()), s.workflow, &sha, s.asking, &mut |_, _| s.touched.read()).0;
        assert!(
            !matches!(&landing, verdict::Verdict::Green { run } | verdict::Verdict::GreenWithFixItems { run, .. } if *run == s.run),
            "{}: {landing:?}",
            s.name
        );
        whole(s.name, &reuse::clean_of_flaky(&mut client(&mut cut()), s.run).unwrap_err());
        whole(s.name, &super::rule54::read_run(&mut client(&mut cut()), s.run).unwrap_err());
        if s.trial.is_some() {
            let trial = trial_of(s, &mut cut());
            assert!(!matches!(trial, verdict::Trial::Green { .. }), "{}: {trial:?}", s.name);
        }
    }
    assert!(green > 0, "the control: a shape that is green with its whole list");
}

/// Decision 405: the trial of a branch that reaches only Debrief, whose CI is its own workflow, on the real runs of
/// `trial-own-workflow-debrief` with no `ci.yml` trial of the head made (only `debrief.yml` was dispatched for it).
/// `running` sets the debrief.yml run back to still running.
fn debrief_only_trial(running: bool) -> verdict::Trial {
    let name = "trial-own-workflow-debrief";
    let mut f = serve_edited(name, &|runs: &mut Vec<Value>| {
        runs.retain(|r| r["path"].as_str().is_some_and(|p| p.starts_with("debrief.yml@")));
        if running {
            for r in runs.iter_mut() {
                r["status"] = json!("running");
                r["conclusion"] = Value::Null;
            }
        }
    });
    let run = run_json(name, 10258);
    let branch = run["head_branch"].as_str().unwrap().strip_prefix("trial/").unwrap().to_string();
    let commit: Value =
        serde_json::from_slice(&std::fs::read(dir_of(name).join(format!("commit-{}.json", run["head_sha"].as_str().unwrap()))).unwrap())
            .unwrap();
    let member = commit["parents"][1]["sha"].as_str().unwrap().to_string();
    verdict::trial_with_own_workflows(
        &mut client(&mut f),
        "ci.yml",
        &branch,
        &member,
        &["debrief".to_string()],
        None,
        &own_workflow_of_that_day,
        &mut |_, _| Some(Touched::default()),
    )
}

/// A branch that needs only Debrief is answered by its debrief.yml trial: green when that run is green, though no `ci.yml` trial of
/// the head exists (it would have no Debrief leg); before decision 405 the missing `ci.yml` part made it "no trial run of this head".
#[test]
fn a_trial_needing_only_an_app_with_its_own_workflow_is_its_workflow_s_run() {
    assert_eq!(debrief_only_trial(false), verdict::Trial::Green { run: 10258 });
}

/// While that debrief.yml run is going, the trial says which run covers Debrief and that it is not measured yet, never "no trial run"
/// (decision 405); the wire state stays `running`, so a reader waits for run 10258.
#[test]
fn a_running_own_workflow_trial_names_the_run_that_covers_the_app() {
    let t = debrief_only_trial(true);
    assert_eq!(
        t,
        verdict::Trial::OwnLeg {
            apps: "debrief".into(),
            workflow: "debrief.yml".into(),
            run: Some(10258)
        }
    );
    let report = super::trial_report(&t, "chore/shared-vitest-limits");
    assert_eq!(report.data["state"], "running");
    assert_eq!(report.data["run"], 10258);
    assert!(
        report
            .text
            .contains("not measured: debrief has no ci.yml leg; covered by debrief.yml run 10258"),
        "{}",
        report.text
    );
    assert!(!report.text.contains("no trial run"), "{}", report.text);
}

/// Run 10212's trial with the log of its dyno e2e job (69281) cut to what a lost log leaves: no Playwright lines. `results` is the
/// job's `results.jsonl` (user decision 398), served as its artifact, or none.
fn trial_10212_with_cut_log(results: Option<&str>) -> verdict::Trial {
    let name = "trial-playwright-flaky-e2e";
    let s = SHAPES.iter().find(|s| s.name == name).unwrap();
    let mut f = serve(name);
    let api = "https://gitea.invalid/api/v1/repos/example/paddock/actions";
    let log = std::fs::read_to_string(dir_of(name).join("log-69281.txt")).unwrap();
    let kept: Vec<&str> = log
        .lines()
        .filter(|l| !super::logfind::reads(&super::super::log_text::plain(l)))
        .collect();
    assert!(kept.len() < log.lines().count(), "the cut log must have lost the Playwright lines");
    f.log(69281, &kept.join("\n"));
    if let Some(text) = results {
        super::testutil::serve_results(&mut f, api, 10212, "app dyno (ubuntu-latest, e2e-1)", 990_001, text);
    }
    let run = run_json(name, s.run);
    let branch = run["head_branch"].as_str().unwrap().strip_prefix("trial/").unwrap().to_string();
    let commit: Value =
        serde_json::from_slice(&std::fs::read(dir_of(name).join(format!("commit-{}.json", run["head_sha"].as_str().unwrap()))).unwrap())
            .unwrap();
    let member = commit["parents"][1]["sha"].as_str().unwrap().to_string();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    verdict::trial_with_own_workflows(
        &mut client(&mut f),
        s.workflow,
        &branch,
        &member,
        &[],
        None,
        &|app| verdict::own_workflow(&root, app),
        &mut |_, _| s.touched.read(),
    )
}

fn pw_lines(outcome: &str, end: bool) -> String {
    let mut t = format!(
        "{{\"v\":1,\"kind\":\"test\",\"tool\":\"playwright\",\"id\":\"[chromium] › e2e/layout.spec.ts:271:7 › no button label wraps\",\"outcome\":\"{outcome}\"}}\n"
    );
    if end {
        t.push_str("{\"v\":1,\"kind\":\"end\",\"tool\":\"playwright\",\"tests\":1}\n");
    }
    t
}

#[test]
fn a_trial_whose_log_lost_its_playwright_lines_is_read_from_the_results_file() {
    // Before the results files the cut log showed no flaky test, so the failed e2e step was "not a test" and the trial was red.
    assert!(matches!(
        trial_10212_with_cut_log(None),
        verdict::Trial::Red { .. } | verdict::Trial::NotMeasured(_)
    ));
    let green = trial_10212_with_cut_log(Some(&pw_lines("flaky", true)));
    assert!(matches!(green, verdict::Trial::Green { run: 10212 }), "{green:?}");
    let red = trial_10212_with_cut_log(Some(&pw_lines("failed", true)));
    assert!(
        matches!(&red, verdict::Trial::Red { reason, .. } if reason.contains("failed both tries")),
        "{red:?}"
    );
}

#[test]
fn a_results_file_cut_before_its_end_line_is_not_measured() {
    let cut = trial_10212_with_cut_log(Some(&pw_lines("flaky", false)));
    assert!(
        matches!(&cut, verdict::Trial::NotMeasured(why) if why.contains("incomplete")),
        "{cut:?}"
    );
}

/// Run 10523's job 74443 has a log cut at test 1411 of 1414 and a result record that shows it finished and green (decision 172): the
/// reuse reader reads every job through `job_record::finished` like the verdict, so it accepts the run. Before decision 550 it read the cut
/// log alone ("the test results cannot be read") and the push 10524 ran the whole suite again.
#[test]
fn a_job_whose_log_is_cut_but_whose_record_is_green_is_reusable() {
    let mut f = serve("job-record-cut-log");
    let mut c = Client::new(&mut f, "https://gitea.invalid", "example/paddock", "t");
    assert_eq!(super::reuse::clean_of_flaky(&mut c, 10523), Ok(21));
}

#[test]
fn every_recorded_folder_has_a_shape_and_every_shape_a_folder() {
    let mut folders: Vec<String> = std::fs::read_dir(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runs"))
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    folders.sort();
    let mut named: Vec<String> = SHAPES
        .iter()
        .map(|s| s.name.to_string())
        .chain(ARTIFACT_SHAPES.iter().map(|s| s.name.to_string()))
        .chain(FIRST_ERROR_SHAPES.iter().map(|s| s.name.to_string()))
        .chain([NIGHTLY_HOLD_SHAPE, NIGHTLY_GAVE_WAY_SHAPE].map(str::to_string))
        .chain(std::iter::once(TRACE_SHAPE.to_string()))
        .chain(crate::runs::PAGE_SHAPES.map(str::to_string))
        .chain(
            [
                RUN_TEST_SHAPE,
                RUN_TEST_BROWSER_SHAPE,
                RUN_TEST_NEW_SHAPE,
                RUN_TEST_COUNTS_SHAPE,
                RUN_TEST_NEW_STRESS20_SHAPE,
                RUN_TEST_MASKED_SHAPE,
                RUN_TEST_PAGE_SHAPE,
                RUN_TEST_RED_SHAPE,
                RUN_TEST_BLIND_SHAPE,
                RUN_TEST_CLIPPY_SHAPE,
                GREEN_BLIND_SHAPE,
            ]
            .map(str::to_string),
        )
        .chain(std::iter::once(RESERVATION_SHAPE.to_string()))
        .chain([AUDIT_SHAPE, CANCELLED_SHAPE].map(str::to_string))
        .chain(FIRST_RED_SHAPES.map(str::to_string))
        .chain(std::iter::once(FORGOTTEN_SHAPE.to_string()))
        .collect();
    named.sort();
    named.dedup();
    assert_eq!(
        folders, named,
        "a recording with no row in SHAPES is never replayed; a row with no recording replays nothing"
    );
}

/// Dyno 1.2.3 on its commit: run 15426, started by hand with the gates, which the tag rested on, and 15558, which the tag started.
const APP_RELEASE_SHAPE: &str = "release-of-an-app";

/// A tag of an app rests on a green run of the app's own release on that commit. Those runs had all their jobs in `dyno-release.yml`. Now the
/// file has two: the page, and `release`, which calls `app-release.yml` with everything else. So the new form is the old run with the scope line
/// that today's file gives, and with the calling job beside the others.
#[test]
fn a_tag_rests_on_the_release_run_of_its_app_in_the_old_and_in_the_new_form() {
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.gitea/workflows/dyno-release.yml");
    let expected = crate::run_scope::app_expected(&std::fs::read_to_string(file).unwrap(), &Default::default()).unwrap();
    assert_eq!(expected.keys().collect::<Vec<_>>(), ["release", "run page"]);
    let scope =
        |gates| crate::run_scope::app_scope("dyno-release.yml", "dyno", gates, true, false, false, &[]).with_expected(expected.clone());
    let url = |run: u64| format!("https://gitea.invalid/api/v1/repos/example/paddock/actions/runs/{run}/jobs?limit=50&page=1");
    for (run, plan) in [(15426, 102344), (15558, 102766)] {
        let sha = run_json(APP_RELEASE_SHAPE, run)["head_sha"].as_str().unwrap().to_string();
        let ask = |new: Option<crate::run_scope::Declared>| {
            let mut f = serve_edited(APP_RELEASE_SHAPE, &|runs| runs.retain(|r| r["id"] == run));
            if let Some(scope) = new {
                let of = std::fs::read(dir_of(APP_RELEASE_SHAPE).join(format!("jobs-{run}.json"))).unwrap();
                let mut jobs: Value = serde_json::from_slice(&of).unwrap();
                let list = jobs["jobs"].as_array_mut().unwrap();
                let mut calls = list.iter().find(|j| j["name"] == "gates").unwrap().clone();
                calls["id"] = json!(1);
                calls["name"] = json!("release");
                list.push(calls);
                jobs["total_count"] = json!(list.len());
                f.json(&url(run), jobs);
                f.log(plan, &format!("{}\n", scope.line()));
            }
            let asked = &mut client(&mut f);
            verdict::verdict_with_touched_for(asked, "dyno-release.yml", &sha, None, true, &mut |_| Vec::new(), &mut |_, _| {
                Touch::Nothing.read()
            })
        };
        for new in [None, Some(scope(true))] {
            let form = new.is_some();
            let got = ask(new);
            assert!(matches(&got, &V::Green(run)), "run {run}, new form {form}: {got:?}");
        }
        let without = ask(Some(scope(false)));
        assert!(
            matches(&without, &V::Red(None, "jobs gates")),
            "a run without the gates is no run for a tag: {without:?}"
        );
    }
}

/// The landing run 15278, whose last job the server never started (1 January 2027, roadmap 2039). `ci_runs/forgotten/tests.rs` and the tests of
/// `ci cancel --force` ask it, and no verdict does: it has none. The jobs are recorded; the run's own answer and the list of runs are put together
/// from what was read at the time, because nobody saved them.
pub(super) const FORGOTTEN_SHAPE: &str = "server-forgot-a-job";

/// Two trials that `ci_runs/first_red/tests.rs` plays back as they went (roadmap 1994): six real reds, and a server that was restarted. Then four
/// runs that were stopped: two had shown a real red before, one a flaky test, one nothing.
pub(super) const FIRST_RED_SHAPES: [&str; 6] = [
    "red-first-of-six",
    "red-server-restart",
    "landing-stopped-on-a-red",
    "landing-stopped-on-a-red-2",
    "trial-stopped-after-a-flaky-test",
    "stopped-without-a-red",
];

/// Train bu's `ci.yml` run (10475) and the two release runs of its rule 54 throwaway (10478, 10479), recorded after they finished. They
/// ran one after the other: the last Windows job of 10475 ended at 01:11:20Z and the first rule 54 run was created at 01:11:32Z.
const RESERVATION_SHAPE: &str = "rule54-beside-train";
const BU_TRAIN: &str = "train/2026-12-17-bu";
const BU_TIP: &str = "397be9cfa925bbedeaac15695e28f9aeada25e9a";
const BU_THROWAWAY: &str = "throwaway/rule54-2026-12-17-bu-397be9cfa-shell-demo_workbench-demo";
const BU_THROWAWAY_HEAD: &str = "c6d5523d36acfbd8da772e7004cd26c0eea7a560";

/// The recorded server as it stood at `at`, from the recording's own timestamps: a run created later is not listed yet, and a job is
/// queued, running or completed by when it started and ended. Run 10475 is read as its first attempt, the one that held the runners.
/// `branch` has the head `head`. Returns the unfinished runs too, so a test can show the moment really holds them.
fn server_at(at: &str, branch: &str, head: &str) -> (Fake, Vec<u64>) {
    let when = |v: &Value, k: &str| super::time::ts(v[k].as_str().unwrap_or_default()).unwrap_or(0.0);
    let now = super::time::ts(at).unwrap();
    let api = "https://gitea.invalid/api/v1/repos/example/paddock";
    let mut f = Fake::from_dir(&dir_of(RESERVATION_SHAPE), "example/paddock");
    let (mut listed, mut unfinished) = (Vec::new(), Vec::new());
    for mut run in f.take_runs().into_iter().filter(|r| when(r, "created_at") <= now) {
        let id = run["id"].as_u64().unwrap();
        let file = if id == 10475 {
            "attempt-10475-1.json".to_string()
        } else {
            format!("jobs-{id}.json")
        };
        let mut jobs: Value = serde_json::from_slice(&std::fs::read(dir_of(RESERVATION_SHAPE).join(file)).unwrap()).unwrap();
        let mut open = false;
        for job in jobs["jobs"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .filter(|j| j["conclusion"] != "skipped")
        {
            if when(job, "completed_at") > now {
                job["status"] = json!(if when(job, "started_at") <= now { "in_progress" } else { "queued" });
                job["conclusion"] = json!("");
                open = true;
            }
        }
        if open {
            run["status"] = json!("in_progress");
            run["conclusion"] = json!("");
            unfinished.push(id);
        }
        f.json(&format!("{api}/actions/runs/{id}/jobs?limit=50&page=1"), jobs);
        listed.push(run);
    }
    f.set_runs(listed);
    f.json(&format!("{api}/branches/{branch}"), json!({"commit": {"id": head}}));
    (f, unfinished)
}

/// `ci dispatch` of the repository's own `workflow` on `git_ref` against `f`, with a clock that only moves when it sleeps; `landing` declares it one.
fn dispatch_on(f: &mut Fake, workflow: &str, git_ref: &str, landing: bool) -> (super::dispatch::Dispatched, String) {
    struct Steps(std::time::Duration);
    impl crate::wait::Clock for Steps {
        fn elapsed(&self) -> std::time::Duration {
            self.0
        }
        fn sleep(&mut self, d: std::time::Duration) {
            self.0 += d;
        }
    }
    // The recorded demo workflows are no longer the repository's: read them where rule 54's tests keep them.
    let roots = [
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../.gitea/workflows"),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/rule54-demos/.gitea/workflows"),
    ];
    let read = |name: &str| roots.iter().find_map(|r| std::fs::read_to_string(r.join(name)).ok());
    let mut req =
        super::dispatch::parse_request(workflow, git_ref, &[], "10m", Some("15s"), super::dispatch::LocalLanding::none()).unwrap();
    req.landing = landing;
    let target = super::dispatch::Target {
        server: "https://gitea.invalid",
        repo: "example/paddock",
        token: "t",
    };
    let mut log = Vec::new();
    #[expect(clippy::disallowed_methods, reason = "the replay of the raw dispatch itself")]
    let r = super::dispatch::run(f, &target, &req, &read, &mut Steps(std::time::Duration::ZERO), &mut log, None);
    let log = String::from_utf8(log).unwrap();
    (r.unwrap_or_else(|e| panic!("{e}: {log}")), log)
}

/// User decision 509 on train bu's real runs: at 01:06Z its `ci.yml` run still had Windows jobs, and the dispatch of its rule 54 release
/// run goes at once, where the recorded one waited until they ended. Since decision 783 the throwaway of another tip of that train goes at once too.
#[test]
fn a_recorded_trains_rule54_is_dispatched_beside_its_ci_run_and_another_tips_is_too() {
    use super::dispatch::Dispatched;
    let at = "2026-12-17T01:06:00Z";
    let (mut f, unfinished) = server_at(at, BU_THROWAWAY, BU_THROWAWAY_HEAD);
    assert_eq!(unfinished, [10475], "the moment holds the train's run and no rule 54 run yet");
    let (r, log) = dispatch_on(&mut f, "shell-demo-release.yml", BU_THROWAWAY, false);
    assert!(
        matches!(r, Dispatched::Yes { waited, doubt: None } if waited.is_zero()),
        "{r:?}: {log}"
    );
    assert_eq!(f.posted().len(), 1, "one dispatch was sent");
    let other = BU_THROWAWAY.replace("397be9cfa", "8a44698a7");
    let (mut f, _) = server_at(at, &other, BU_THROWAWAY_HEAD);
    let (r, log) = dispatch_on(&mut f, "shell-demo-release.yml", &other, false);
    // Decision 783: the dispatcher waits for no run on a runner; it names the one in flight.
    assert!(
        matches!(r, Dispatched::Yes { waited, doubt: None } if waited.is_zero()),
        "another tip goes at once too: {r:?}: {log}"
    );
    assert!(
        log.contains("10475") && log.contains("not waiting"),
        "and the log names the run in flight: {log}"
    );
    assert_eq!(f.posted().len(), 1, "one dispatch was sent");
}

/// The other order on the same runs: at 01:26:30Z both release runs had bundle jobs on the Mac and Windows runners. A landing's dispatch is
/// sent at once whatever it meets (the server queues, user decisions 606 and 783).
#[test]
fn a_landing_is_dispatched_at_once_whatever_the_recorded_runners_run() {
    use super::dispatch::Dispatched;
    let at = "2026-12-17T01:26:30Z";
    for head in [BU_TIP, BU_THROWAWAY_HEAD] {
        let (mut f, unfinished) = server_at(at, BU_TRAIN, head);
        assert!(unfinished.contains(&10478) && unfinished.contains(&10479), "{unfinished:?}");
        let (r, log) = dispatch_on(&mut f, "ci.yml", BU_TRAIN, true);
        assert!(
            matches!(r, Dispatched::Yes { waited, doubt: None } if waited.is_zero()),
            "{head}: {r:?}: {log}"
        );
        assert_eq!(f.posted().len(), 1, "one dispatch was sent: {log}");
    }
}

/// The artifact list of a run whose browser legs kept their results (user decision 389): `ci trace` reads it through the one client. The
/// list is Gitea's own shape (copied from `plan-record-artifact`'s recording) with invented names and zips, because no run of the server
/// has such an artifact in the retention window yet; re-record it from the first real run that has one (docs/testing/ci-replay.md).
const TRACE_SHAPE: &str = "e2e-trace-artifact";

#[test]
fn the_trace_reader_finds_the_results_artifacts_in_the_servers_list_shape() {
    // No run list in this shape (the reader asks for one run's artifacts only), so not `serve`, which reads it.
    let mut f = Fake::from_dir(&dir_of(TRACE_SHAPE), "example/paddock");
    let list = client(&mut f).all_run_artifacts(9300).unwrap().unwrap();
    let names: Vec<(&str, bool)> = list.iter().map(|a| (a.name.as_str(), a.expired)).collect();
    assert!(names.contains(&("dyno-e2e-results-0", false)), "{names:?}");
    assert!(
        names.contains(&("dyno-e2e-results-1", true)),
        "an expired artifact is listed as expired: {names:?}"
    );
    let out = tempfile::tempdir().unwrap();
    let done = super::trace::fetch(
        &mut client(&mut f),
        9300,
        "the tray dropdown renders the chosen widgets",
        out.path(),
    )
    .unwrap();
    assert!(matches!(done, super::trace::Outcome::Fetched { .. }), "{done:?}");
}

/// The first live use of `ci run-test` (user decision 753, 2026-12-18): `--os windows --workspace tools/paddock-dev --filter
/// 'test(=ci_build_env::tests::the_utc_date_is_civil)' --stress 3` on `ci/run-one-test`, run 10824, green. The recorder's trimmed log keeps
/// the stress `PASS [..] [i/N]` lines and nextest's summary, so the replay reads what the command read from the server.
const RUN_TEST_SHAPE: &str = "run-test-windows-green";

#[test]
fn the_run_test_reader_reads_a_recorded_windows_stress_run_as_green_with_its_counts() {
    let mut f = Fake::from_dir(&dir_of(RUN_TEST_SHAPE), "example/paddock");
    let r = super::run_test::read(&mut client(&mut f), 10824, 3).unwrap();
    assert_eq!(r.verdict, super::run_test::Verdict::Green, "{}", r.text());
    let runs = &r.stress.tests[&("paddock-dev".to_string(), "ci_build_env::tests::the_utc_date_is_civil".to_string())];
    assert_eq!((runs.passed, runs.failures.len()), (3, 0));
    assert_eq!(r.stress.tests.len(), 1, "the filter selected one test");
    assert_eq!(r.artifact, Some(true), "the results artifact is listed");
    assert_eq!(r.job.as_deref(), Some("run-test (windows-latest)"));
    // Asked for more iterations than ran: never a pass (ER-33).
    let mut f = Fake::from_dir(&dir_of(RUN_TEST_SHAPE), "example/paddock");
    let r = super::run_test::read(&mut client(&mut f), 10824, 4).unwrap();
    assert!(matches!(r.verdict, super::run_test::Verdict::NotMeasured(_)), "{:?}", r.verdict);
}

/// `ci run-test --new` reads which tests ran from the JUnit of the results artifact. Run 10824 is the real shape of a host runner that
/// copied no report (the artifact holds only `nextest.log`): that is "no junit.xml", never an empty list that passes.
#[test]
fn the_ran_reader_says_so_when_a_recorded_windows_run_has_no_junit_and_reads_the_names_when_it_has_one() {
    let mut f = Fake::from_dir(&dir_of(RUN_TEST_SHAPE), "example/paddock");
    let r = super::run_test::read(&mut client(&mut f), 10824, 3).unwrap();
    let why = r.ran.clone().unwrap_err();
    assert!(why.contains("holds no junit.xml"), "{why}");
    // With no results file the counts come from the log, and the report says so.
    assert!(
        matches!(&r.counts, super::run_test::Counts::Log(w) if w.contains("holds no junit.xml")),
        "{:?}",
        r.counts
    );
    assert!(r.text().contains("counts: the job log (no results file: "), "{}", r.text());
    // Control: the same run with a report in the artifact. Names are `<binary id> <test>`, a stress suffix on the class is dropped, a
    // skipped test is not one that ran.
    let junit = r#"<testsuites tests="3"><testsuite name="paddock-dev">
        <testcase name="plan::tests::a" classname="paddock-dev"/>
        <testcase name="tree::graph_b" classname="paddock-dev::it@stress-1"/>
        <testcase name="x::ignored" classname="paddock-dev"><skipped/></testcase></testsuite></testsuites>"#;
    f.zip(
        "https://gitea.invalid/api/v1/repos/example/paddock/actions/artifacts/108982/zip",
        super::testutil::zip_of("junit.xml", junit.as_bytes(), true),
    );
    let ran = super::run_test::read_ran(&mut client(&mut f), 10824).unwrap();
    assert_eq!(ran, ["paddock-dev plan::tests::a", "paddock-dev::it tree::graph_b"]);
}

/// The first live `ci run-test --new` (run 11241, the Windows leg; run 11240 was the Linux leg): the Windows artifact holds the nextest
/// report, and the names read from it are the 11 tests the command asked for, in nextest's `<binary id> <test>` form without a stress suffix.
const RUN_TEST_NEW_SHAPE: &str = "run-test-new-windows-green";

#[test]
fn the_ran_reader_reads_the_names_of_a_recorded_windows_new_run_from_its_junit() {
    let mut f = Fake::from_dir(&dir_of(RUN_TEST_NEW_SHAPE), "example/paddock");
    let r = super::run_test::read(&mut client(&mut f), 11241, 1).unwrap();
    assert_eq!(r.verdict, super::run_test::Verdict::Green, "{}", r.text());
    let ran = r.ran.clone().unwrap_or_else(|e| panic!("the results file was not read: {e}"));
    assert_eq!(ran.len(), 11, "{ran:?}");
    assert!(
        ran.iter().all(|n| n.starts_with("paddock-dev") && !n.contains("@stress")),
        "{ran:?}"
    );
    // The log's own count agrees with the results file: the same 11 tests.
    assert_eq!(r.stress.tests.len(), 11);
    for (binary, test) in r.stress.tests.keys() {
        assert!(
            ran.iter()
                .any(|n| n.ends_with(&format!(" {test}")) && n.starts_with(binary.as_str())),
            "{binary} {test} is not in {ran:?}"
        );
    }
}

/// Two tests whose names hold a word that is a secret of the runner (run 12188, green): the log shows `***` in its place, the results file
/// the names. The reader took them for four tests and said not measured.
const RUN_TEST_MASKED_SHAPE: &str = "run-test-masked-names";

#[test]
fn a_recorded_run_whose_log_masks_the_names_of_its_tests_is_green() {
    let mut f = Fake::from_dir(&dir_of(RUN_TEST_MASKED_SHAPE), "example/paddock");
    let r = super::run_test::read(&mut client(&mut f), 12188, 1).unwrap();
    assert_eq!(r.verdict, super::run_test::Verdict::Green, "{}", r.text());
    assert_eq!(r.stress.tests.len(), 2, "{}", r.text());
    assert!(r.stress.tests.keys().all(|(_, test)| !test.contains("***")), "{}", r.text());
}

/// A run whose tests have ended while the job `run page` still works (run 15297, caught live on 1 January 2027, red): the test job's log and
/// its files are there, the run has no answer of its own yet. The server left `conclusion` out of the run and of the page's job.
const RUN_TEST_PAGE_SHAPE: &str = "run-test-page-to-come";

#[test]
fn a_recorded_run_whose_page_is_still_made_gives_the_answer_of_its_tests() {
    let mut f = Fake::from_dir(&dir_of(RUN_TEST_PAGE_SHAPE), "example/paddock");
    let r = super::run_test::read(&mut client(&mut f), 15297, 1).unwrap();
    assert_eq!(r.verdict, super::run_test::Verdict::Red, "{}", r.text());
    assert_eq!(
        r.job.as_deref(),
        Some("run-test (ubuntu-latest)"),
        "the tests' job, not the page's, which stands first"
    );
    assert!(r.page_to_come, "{}", r.text());
    assert!(matches!(r.counts, super::run_test::Counts::Results), "{:?}", r.counts);
    assert_eq!(r.stress.tests.len(), 1, "{}", r.text());
    let ((binary, test), runs) = r.stress.tests.first_key_value().unwrap();
    assert_eq!(
        (binary.as_str(), test.as_str()),
        (
            "paddock-service",
            "resume_tests::a_launchctl_that_gives_no_answer_is_not_known_and_never_no"
        )
    );
    assert_eq!((runs.passed, runs.failures.len()), (0, 1));
    assert!(
        r.text().contains("https://gitea.invalid/example/paddock/actions/runs/15297"),
        "{}",
        r.text()
    );
}

/// The live shape of `ci run-test --new --stress 20` (runs 11407 on Linux and 11406 on Windows, one new test each, `x20`): both
/// are green, the results file names the one test once per iteration, in the form without a stress suffix, and the log counts 20 passes of it.
const RUN_TEST_NEW_STRESS20_SHAPE: &str = "run-test-new-stress20";

#[test]
fn a_recorded_new_run_at_twenty_iterations_reads_one_test_with_twenty_passes_on_both_systems() {
    for run in [11407, 11406] {
        let mut f = Fake::from_dir(&dir_of(RUN_TEST_NEW_STRESS20_SHAPE), "example/paddock");
        let r = super::run_test::read(&mut client(&mut f), run, 20).unwrap();
        assert_eq!(r.verdict, super::run_test::Verdict::Green, "run {run}: {}", r.text());
        let ran = r
            .ran
            .clone()
            .unwrap_or_else(|e| panic!("run {run}: the results file was not read: {e}"));
        // the results file lists the test once per iteration, all under the one name: 20 entries, one distinct name (no stress suffix)
        let distinct: std::collections::BTreeSet<&String> = ran.iter().collect();
        assert_eq!((ran.len(), distinct.len()), (20, 1), "run {run}: {ran:?}");
        assert!(!ran[0].contains("@stress"), "run {run}: {ran:?}");
        assert_eq!(r.stress.tests.len(), 1, "run {run}");
        let t = r.stress.tests.values().next().unwrap();
        assert_eq!((t.passed, t.failed()), (20, 0), "run {run}");
    }
}

/// Run 12029 (`--stress 5` of 2 tests on the Linux runner, red): one test failed in the first iteration only, the other in the first and the
/// last. The reader of a plain run took no line with an iteration, so `./dev runs log 12029 --errors` named neither. The view on this
/// recording is asserted in `runs::log_tests`; the artifacts are left out.
pub(crate) const RUN_TEST_RED_SHAPE: &str = "run-test-red-in-some-iterations";

#[test]
fn a_recorded_red_stress_run_is_read_whole_by_the_reader_of_a_plain_run_too() {
    let log = std::fs::read_to_string(dir_of(RUN_TEST_RED_SHAPE).join("log-88757.txt")).unwrap();
    let test = |guarded: &str| format!("paddock-proc guardian::unix::tests::{guarded}_step_that_keeps_starting_programs_is_ended_whole");
    let found = super::logfind::read(&log);
    assert_eq!((found.broken.as_deref(), found.flaky.len()), (None, 0));
    assert_eq!(found.failed, [test("a_guarded"), test("an_unguarded")].into());
    // The recorder keeps the end of each iteration, by which the failures are counted.
    assert_eq!(crate::log_text::plain(&log).matches("iteration 1/5: ").count(), 1);
}

/// Run 15592, Clippy over the kit; `run_test/clippy/tests.rs` reads it.
pub(crate) const RUN_TEST_CLIPPY_SHAPE: &str = "run-test-clippy-green";

/// Run 12634 (Linux, 20 tests): nextest passed all of them, but two could not look, because root may read every folder. Before roadmap 1784
/// such a run was green.
pub(crate) const RUN_TEST_BLIND_SHAPE: &str = "run-test-could-not-look";
/// Run 12730: a landing's green run in which 17 tests of three jobs could not look. `runs log --errors` reads it (`runs::log_tests`).
pub(crate) const GREEN_BLIND_SHAPE: &str = "green-could-not-look";

#[test]
fn a_recorded_run_with_two_tests_that_could_not_look_names_them_and_is_not_green() {
    let mut f = Fake::from_dir(&dir_of(RUN_TEST_BLIND_SHAPE), "example/paddock");
    let r = super::run_test::read(&mut client(&mut f), 12634, 1).unwrap();
    assert_eq!(
        r.verdict,
        super::run_test::Verdict::NotMeasured(
            "18 passed, not measured: 2 tests (paddock-dev deps_cache::tests::an_entry_whose_files_cannot_be_counted_stays, \
             paddock-dev deps_cache::tests::eviction_passes_by_an_entry_that_cannot_be_removed)"
                .into()
        )
    );
}

/// Run 11224 (`--stress 20` of 10 tests on the Linux runner). The reader of an earlier build said "11 passed, 9 not run of 20" for tests
/// that passed 20 times: nextest pads its counters (`[ 1/20]`) and the pattern lost every iteration below 10 (the same cause as 4 of 13 in
/// runs 11234 and 11249). The recording holds the whole log (the recorder keeps padded counters) and the results file with all 200 cases:
/// the counts agree, from the results file, with no difference to report (ER-33).
const RUN_TEST_COUNTS_SHAPE: &str = "run-test-counts-11224";

#[test]
fn the_counts_of_a_recorded_stress_run_come_from_its_results_file_and_say_where_the_log_differs() {
    let mut f = Fake::from_dir(&dir_of(RUN_TEST_COUNTS_SHAPE), "example/paddock");
    let r = super::run_test::read(&mut client(&mut f), 11224, 20).unwrap();
    assert_eq!(r.verdict, super::run_test::Verdict::Green, "{}", r.text());
    assert_eq!(r.stress.tests.len(), 10, "{}", r.text());
    for ((bin, test), runs) in &r.stress.tests {
        assert_eq!(
            (runs.passed, runs.failed(), runs.not_run(20)),
            (20, 0, 0),
            "{bin} {test}\n{}",
            r.text()
        );
    }
    assert!(
        !r.text().contains("not run of 20\n") || r.text().matches(", 0 not run of 20\n").count() == 10,
        "{}",
        r.text()
    );
    assert_eq!(r.counts, super::run_test::Counts::Results);
    assert!(
        r.differences.is_empty(),
        "the log and the results file agree on every test: {:?}",
        r.differences
    );
    assert!(r.text().contains("counts: the results file"), "{}", r.text());
}

/// A results file with one case fewer than asked is a gap, never green (ER-33): run 11224's file with one case of one test taken out reads
/// "not measured", and the per-test count shows 19 of 20.
#[test]
fn a_results_file_with_one_case_fewer_than_asked_is_not_measured_not_green() {
    let mut f = Fake::from_dir(&dir_of(RUN_TEST_COUNTS_SHAPE), "example/paddock");
    let names: Vec<(String, String)> = super::run_test::read(&mut client(&mut f), 11224, 20)
        .unwrap()
        .stress
        .tests
        .keys()
        .cloned()
        .collect();
    assert_eq!(names.len(), 10);
    let mut cases = String::new();
    for (i, (bin, test)) in names.iter().enumerate() {
        let n = if i == 0 { 19 } else { 20 };
        for _ in 0..n {
            cases.push_str(&format!("<testcase name=\"{test}\" classname=\"{bin}\"/>"));
        }
    }
    let junit = format!("<testsuites><testsuite name=\"paddock-dev\">{cases}</testsuite></testsuites>");
    f.zip(
        "https://gitea.invalid/api/v1/repos/example/paddock/actions/artifacts/112540/zip",
        super::testutil::zip_of("junit.xml", junit.as_bytes(), true),
    );
    let r = super::run_test::read(&mut client(&mut f), 11224, 20).unwrap();
    assert!(
        matches!(&r.verdict, super::run_test::Verdict::NotMeasured(w) if w.contains("19 of 20 results")),
        "{:?}\n{}",
        r.verdict,
        r.text()
    );
    assert_eq!(r.stress.tests[&names[0]].passed, 19);
}

/// The first live browser run of `ci run-test`: `--os linux --app dyno --spec e2e/flows.spec.ts:743 --project webkit --repeat 100`, run
/// 11104, green. The repeat reporter prints nextest's stress lines, so the same reader counts the repeats.
const RUN_TEST_BROWSER_SHAPE: &str = "run-test-browser-green";

#[test]
fn the_run_test_reader_reads_a_recorded_browser_repeat_as_green_with_its_counts() {
    let read = |asked| {
        let mut f = Fake::from_dir(&dir_of(RUN_TEST_BROWSER_SHAPE), "example/paddock");
        super::run_test::read(&mut client(&mut f), 11104, asked).unwrap()
    };
    let r = read(100);
    assert_eq!(r.verdict, super::run_test::Verdict::Green, "{}", r.text());
    let test = "flows.spec.ts > startup filter > hides the system and signed entries, shows the counts and remembers the choice (line 743)";
    let runs = &r.stress.tests[&("webkit".to_string(), test.to_string())];
    assert_eq!((runs.passed, runs.failures.len()), (100, 0));
    assert_eq!(r.stress.tests.len(), 1, "the line names one test");
    assert_eq!(r.artifact, Some(true), "the results artifact is listed");
    assert_eq!(r.job.as_deref(), Some("run-test (ubuntu-latest)"));
    // Asked for more repeats than ran: never a pass (ER-33).
    let r = read(101);
    assert!(matches!(r.verdict, super::run_test::Verdict::NotMeasured(_)), "{:?}", r.verdict);
}

/// A log with no results file (the browser run 11104) that shows one repeat fewer than asked is a gap, never green, and says it came from
/// the job log (ER-33): the recorded log with one `PASS` line taken out, 100 asked.
#[test]
fn a_log_alone_with_one_result_fewer_than_asked_is_not_measured_and_names_the_log() {
    let dir = dir_of(RUN_TEST_BROWSER_SHAPE);
    let text = std::fs::read_to_string(dir.join("log-80141.txt")).unwrap();
    let mut dropped = false;
    let kept: Vec<&str> = text
        .lines()
        .filter(|l| {
            let hit = !dropped && crate::ci_runs::run_test::is_stress_status_line(&crate::log_text::plain(l));
            dropped |= hit;
            !hit
        })
        .collect();
    assert!(dropped, "the control: the recorded log has a status line to take out");
    let mut f = Fake::from_dir(&dir, "example/paddock");
    f.log(80141, &kept.join("\n"));
    let r = super::run_test::read(&mut client(&mut f), 11104, 100).unwrap();
    assert!(
        matches!(&r.verdict, super::run_test::Verdict::NotMeasured(w) if w.contains("99 of 100 results") && w.contains("the job log")),
        "{:?}\n{}",
        r.verdict,
        r.text()
    );
}

/// A recorded scheduled nightly whose gate gave way to a train: its gates, the installers' verdict, the audit and the temp sweep passed, every
/// test job was skipped and Gitea's conclusion is `success`.
const NIGHTLY_GAVE_WAY_SHAPE: &str = "nightly-gave-way";

/// Run 10165 (2026-12-12) tested nothing: asked by its id it is not measured, and as the newest night it is passed over, so the red night
/// before it (run 10023 of the shape below) still speaks for main, in the hold's reader.
#[test]
fn a_recorded_nightly_that_gave_way_is_not_measured_and_never_clears_the_red_night_before_it() {
    use super::nightly_hold;
    let api = "https://gitea.invalid/api/v1/repos/example/paddock/actions";
    let run = run_json(NIGHTLY_GAVE_WAY_SHAPE, 10165);
    assert_eq!(run["conclusion"], "success", "what Gitea says of it");
    let mut f = Fake::from_dir(&dir_of(NIGHTLY_HOLD_SHAPE), "example/paddock");
    let runs = [vec![run.clone()], f.take_runs()].concat();
    let jobs = std::fs::read(dir_of(NIGHTLY_GAVE_WAY_SHAPE).join("jobs-10165.json")).unwrap();
    f.json(
        &format!("{api}/runs/10165/jobs?limit=50&page=1"),
        serde_json::from_slice(&jobs).unwrap(),
    );
    f.json(&format!("{api}/runs/10165"), run);
    f.json(
        &format!("{api}/runs?branch=main&limit=50&page=1"),
        json!({"total_count": runs.len(), "workflow_runs": runs}),
    );
    let why = nightly_hold::read(&mut client(&mut f), 10165).unwrap_err();
    assert!(why.contains("ran no test job"), "{why}");
    let n = nightly_hold::latest(&mut client(&mut f)).unwrap().unwrap();
    assert_eq!((n.run, n.red.len()), (10023, NIGHTLY_RED.len()));
    let night = super::dispatch_guards::newest_night(&mut client(&mut f), false)
        .map_err(|u| u.why)
        .unwrap();
    assert_eq!(night.map(|(r, _)| r.id), Some(10023));
}

/// The same recorded night as the landing hold reads it (roadmap 2160): its app jobs are red for their apps only. A branch that changes Dyno is held
/// by the foundation's jobs and by Dyno's, and one that changes no app by the foundation's alone.
#[test]
fn a_recorded_red_nightly_gives_each_app_its_own_red_jobs() {
    use super::nightly_hold::{self, Hold};
    let mut f = serve(NIGHTLY_HOLD_SHAPE);
    let runs = f.take_runs();
    f.json(
        "https://gitea.invalid/api/v1/repos/example/paddock/actions/runs?branch=main&limit=50&page=1",
        json!({"total_count": runs.len(), "workflow_runs": runs}),
    );
    let apps = ["dyno", "pitcrew", "pitwall", "shell-demo", "spotter", "workbench-demo"];
    let at = nightly_hold::latest(&mut client(&mut f)).unwrap().unwrap().created_ms.unwrap();
    let n = nightly_hold::latest_for_hold(&mut client(&mut f), &apps.map(String::from).into(), at + 1)
        .unwrap()
        .unwrap();
    assert_eq!(n.app_red.keys().map(String::as_str).collect::<Vec<_>>(), apps);
    for (app, jobs) in &n.app_red {
        let names: Vec<&str> = jobs.iter().map(|j| j.job.as_str()).collect();
        assert_eq!(names, [format!("app {app} (ubuntu-latest)")]);
    }
    let held = |changed: &[&str]| {
        let hold = nightly_hold::judge(
            Ok(Some(n.clone())),
            &mut || Ok(changed.iter().map(ToString::to_string).collect()),
            &mut |_| Ok(true),
            &mut || Ok(std::collections::BTreeMap::new()),
            &mut |_, _| Ok(false),
            &mut || Ok(None),
        );
        let Hold::Held { jobs, .. } = hold else { panic!("{hold:?}") };
        jobs.into_iter().map(|j| j.job).filter(|j| j.contains("app ")).collect::<Vec<_>>()
    };
    assert_eq!(held(&["dyno"]), ["app dyno (ubuntu-latest)"]);
    assert_eq!(held(&[]), Vec::<String>::new());
}

/// A recorded red scheduled nightly through the nightly hold (user decision 359): the reader finds it as the newest scheduled nightly on
/// main, names each red job with its first error, and the hold holds until each has a fix branch.
const NIGHTLY_HOLD_SHAPE: &str = "nightly-red-scheduled";

#[test]
fn a_recorded_red_nightly_names_each_red_job_and_holds_the_landing() {
    use super::nightly_hold::{self, Hold};
    let mut f = serve(NIGHTLY_HOLD_SHAPE);
    let api = "https://gitea.invalid/api/v1/repos/example/paddock/actions";
    let runs = f.take_runs();
    f.json(
        &format!("{api}/runs?branch=main&limit=50&page=1"),
        json!({"total_count": runs.len(), "workflow_runs": runs}),
    );
    let n = nightly_hold::latest(&mut client(&mut f))
        .unwrap()
        .expect("the recorded run is a finished scheduled nightly on main");
    f.cut_jobs(n.run);
    let why = nightly_hold::read(&mut client(&mut f), n.run).unwrap_err();
    assert!(why.contains("never as a whole"), "a red job may be the one that is missing: {why}");
    let got: Vec<(&str, &str)> = n.red.iter().map(|j| (j.job.as_str(), j.error.as_str())).collect();
    assert_eq!(n.run, 10023);
    assert_eq!(n.sha, run_json(NIGHTLY_HOLD_SHAPE, 10023)["head_sha"].as_str().unwrap());
    assert_eq!(
        got, NIGHTLY_RED,
        "run 10023: one item per red job (the reusable workflow's caller `everything` spans its children and is no item of its own)"
    );
    // The hold: every red job open; recording all but one leaves that one; all of them, clear.
    let mut has_rule = |_: &str| Ok(true);
    match nightly_hold::judge(
        Ok(Some(n.clone())),
        &mut || Ok(std::collections::BTreeSet::new()),
        &mut has_rule,
        &mut || Ok(std::collections::BTreeMap::new()),
        &mut |_, _| Ok(false),
        &mut || Ok(None),
    ) {
        Hold::Held { run, jobs, .. } => assert_eq!((run, jobs.len()), (10023, NIGHTLY_RED.len())),
        other => panic!("{other:?}"),
    }
    let all: std::collections::BTreeMap<String, nightly_hold::Ack> = n
        .red
        .iter()
        .map(|j| {
            (
                j.job.clone(),
                nightly_hold::Ack {
                    run: Some(n.run),
                    ..nightly_hold::Ack::branch("fix/x")
                },
            )
        })
        .collect();
    assert!(matches!(
        nightly_hold::judge(
            Ok(Some(n.clone())),
            &mut || Ok(std::collections::BTreeSet::new()),
            &mut has_rule,
            &mut || Ok(all.clone()),
            &mut |_, _| Ok(false),
            &mut || Ok(None)
        ),
        Hold::Clear(_)
    ));
    // The fix items: one per red job, filed once.
    let text = nightly_hold::add_to_lessons("# Lessons\n", &n).unwrap();
    for (job, _) in NIGHTLY_RED {
        assert!(text.contains(&format!("`{job}` (nightly run 10023):")), "{text}");
    }
    assert_eq!(nightly_hold::add_to_lessons(&text, &n), None);
}

/// The recorded scheduled debrief.yml run of which only the plan job ran (Gitea's conclusion: success) through the fix-items reader: it
/// tested nothing, so it is not measured, never "green: no fix items" (ER-33).
#[test]
fn a_recorded_scheduled_run_with_only_its_plan_job_is_not_measured_by_the_fix_items_reader() {
    let shape = "inactive-app-schedule-plan-only";
    assert_eq!(
        run_json(shape, 9525)["conclusion"],
        "success",
        "the control: the recorded run's mark is green"
    );
    let mut f = serve(shape);
    let why = super::nightly_hold::read(&mut client(&mut f), 9525).unwrap_err();
    assert!(why.contains("debrief.yml ran no test job"), "{why}");
}

/// The red jobs of run 10023 and what the reader says of the first error of each, written down from the run's jobs and
/// logs: the escape monitor's token lacked a scope (403), a macOS paddock-dev test failed, WebKit's reference checks ended with exit 1
/// after 437 passed, and `cargo deny` failed on an advisory in two jobs. The other nine are red too (a test of the rerun's quiet window in two jobs, a test
/// that passed at its second try and counts as failed, `cargo deny` in six apps); the reader names them and says that it read the logs of the first five only.
const NIGHTLY_RED: &[(&str, &str)] = &[
    (
        "escapes (did a plan drop a target that fails tonight?)",
        "error: the nightly runs could not be read (curl exited with exit status: 22: curl: (22) The requested URL returned error: 403 {\"message\":\"token does not have at... (step \"Escape monitor\" exited with code 7)",
    ),
    (
        "paddock-dev (macos-latest)",
        "error: test run failed (step \"Tests\" exited with code 100)",
    ),
    (
        "reference apps in WebKit (Linux)",
        "no error found; it ended with: 437 passed (32.1m) (step \"Reference app checks in WebKit\" exited with code 1)",
    ),
    (
        "crates (fmt, workspace hack, unused deps, coverage, deny)",
        "command failed (exit 1): cargo deny check ${GITHUB_WORKSPACE:+$(\"${PADDOCK_DEV:-$GITHUB_WORKSPACE/dev}\" ci deny-flags)} (in crates) Next step: run `cargo deny c...",
    ),
    (
        "quick checks (C99, audit, heavy tool)",
        "no error found; it ended with: advisories FAILED, bans ok, licenses ok, sources ok (step \"heavy tool, deny\" exited with code 1)",
    ),
    ("paddock-dev (ubuntu-latest, 1/3)", LOG_NOT_READ),
    ("paddock-dev (windows-latest)", LOG_NOT_READ),
    ("crate (windows-latest)", LOG_NOT_READ),
    ("app shell-demo (ubuntu-latest)", LOG_NOT_READ),
    ("app workbench-demo (ubuntu-latest)", LOG_NOT_READ),
    ("app dyno (ubuntu-latest)", LOG_NOT_READ),
    ("app pitcrew (ubuntu-latest)", LOG_NOT_READ),
    ("app pitwall (ubuntu-latest)", LOG_NOT_READ),
    ("app spotter (ubuntu-latest)", LOG_NOT_READ),
];
const LOG_NOT_READ: &str = "its log was not read (only the first 5 failed jobs are)";

#[test]
fn a_recorded_red_prints_the_error_of_its_failed_step_and_no_other_line() {
    for shape in FIRST_ERROR_SHAPES {
        let mut f = serve(shape.name);
        let read = super::rule54::read_run(&mut client(&mut f), shape.run).unwrap();
        let job = read
            .failed
            .iter()
            .find(|j| j.name == shape.job)
            .unwrap_or_else(|| panic!("{}: no failed job {:?}", shape.name, shape.job));
        assert_eq!(job.error, shape.error, "{}: {}", shape.name, shape.why);
        if let Some(trap) = shape.trap {
            assert!(
                !job.error.contains(trap),
                "{}: the trap line was printed: {}",
                shape.name,
                job.error
            );
            // The trap is in the recorded log: the shape shows the reader skipped it, not that the recording lacks it.
            let id = failed_job_id(shape.name, shape.run, shape.job);
            let raw = std::fs::read_to_string(dir_of(shape.name).join(format!("log-{id}.txt"))).unwrap();
            assert!(raw.contains(trap), "{}: the recording no longer holds its trap line", shape.name);
        }
    }
}

/// Run 12482, a landing run: its job `quick` was red because one fetch of the advisory list from GitHub failed, and `land` stopped. The
/// recording keeps the log of that job only.
const AUDIT_SHAPE: &str = "audit-not-reached";

/// As it was recorded, the log says only that cargo-deny printed no summary: a real red, as on that day. With the line that `./dev audit` prints since
/// roadmap 1815 the same job is the network's fault, and it alone is rerun.
#[test]
fn an_audit_that_did_not_reach_its_server_is_rerun_alone_by_its_own_line() {
    let read = |f: &mut Fake| super::rule54::read_run(&mut client(f), 12482).unwrap();
    let mut f = serve(AUDIT_SHAPE);
    let recorded = read(&mut f);
    let [job] = recorded.failed.as_slice() else {
        panic!("one failed job: {:?}", recorded.failed)
    };
    assert_eq!(job.steps, [super::infra::AUDIT_STEP]);
    assert!(!job.fault.is_infra(), "{}", job.fault);

    let raw = std::fs::read_to_string(dir_of(AUDIT_SHAPE).join(format!("log-{}.txt", job.id))).unwrap();
    let end = "audit: 10 lockfile(s)";
    assert_eq!(raw.matches(end).count(), 1);
    // The lines that the audit itself makes from such a verdict, with the runner's timestamp before each.
    let away = crate::audit::Measure::NotMeasured(crate::audit::Unmeasured::not_reached("no answer"));
    let verdict = crate::audit::Verdict::nightly("cargo crates/Cargo.lock", &away);
    let line = crate::audit::lines(&verdict, crate::audit::Mode::Compare, true).join("\n2026-12-26T13:55:15.7006979Z ");
    let line = format!("{line}\n2026-12-26T13:55:15.7006979Z {end}");
    let mut f = serve(AUDIT_SHAPE);
    f.log(job.id, &raw.replace(end, &line));
    let today = read(&mut f);
    assert!(
        today.failed[0].fault.is_infra() && today.failed[0].fault.reruns_alone(),
        "{}",
        today.failed[0].fault
    );
}

const CANCELLED_SHAPE: &str = "cancelled-before-a-job-ran";

/// Run 15710, cancelled while it was queued: its one job never ran a step. Triage called that "0 failing", exit 0, and looked for the flake
/// history of an app "run" (roadmap 2133).
#[test]
fn a_run_cancelled_before_a_job_ran_is_not_measured_by_triage() {
    let mut f = serve(CANCELLED_SHAPE);
    let req = super::triage::Request {
        run: 15710,
        against: None,
        app: None,
        apps: Ok(["dyno".to_string()].into()),
        days: 14,
        history: true,
        repo: "example/paddock".into(),
        now_secs: 0,
    };
    let report = super::triage::collect(&mut client(&mut f), &req, &mut |_| {}).unwrap();
    assert!(report.rows.is_empty() && report.gaps.is_empty(), "{:?}", report.gaps);
    assert_eq!(report.exit(), paddock_cli::Exit::NotMeasured);
    assert_eq!(
        report.text(),
        "run 15710 run-test.yml@refs/heads/measure/kit-forward-red5 at 4f6429882: it ended as cancelled; NOT MEASURED: no job of it ran and failed, so there is no failure to compare\n\
         note: 1 job(s) never ran a step and are not listed\n"
    );
}

fn failed_job_id(name: &str, run: u64, job: &str) -> u64 {
    let jobs = std::fs::read_to_string(dir_of(name).join(format!("jobs-{run}.json"))).unwrap();
    let jobs: Value = serde_json::from_str(&jobs).unwrap();
    jobs["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["name"] == job)
        .and_then(|j| j["id"].as_u64())
        .unwrap()
}

/// A recorded run that sent no file has an empty list. One that the server doesn't have gets the same list from it (run 15574), and here it is
/// told apart. Job 1 of each is asked for as the readers do it.
#[test]
fn a_recorded_run_without_files_is_there_and_an_unknown_one_is_not() {
    use crate::ci_runs::job_record::{Found, fetch};
    let (sent_nothing, unknown) = (9180, 1);
    let mut f = serve("green-full-v3");
    assert_eq!(client(&mut f).all_run_artifacts(sent_nothing), Ok(Some(vec![])));
    assert_eq!(client(&mut f).all_run_artifacts(unknown), Ok(None));
    let mut why = |run| match fetch(&mut client(&mut f), run, 1, "plan") {
        Found::Missing(why) => why,
        other => panic!("run {run}: {other:?}"),
    };
    assert_eq!(why(sent_nothing), "run 9180 has no artifact job-record-plan-a1");
    assert_eq!(why(unknown), "the server has no run 1");
}

#[test]
fn a_recorded_plan_record_artifact_is_read_back() {
    use crate::ci_runs::artifact::{ARTIFACT_NAME, scope_of_run};
    for a in ARTIFACT_SHAPES {
        let mut f = serve(a.name);
        // The list the real server answered names the artifact the reader looks for, and it is not expired.
        let list = client(&mut f).run_artifacts(a.run, ARTIFACT_NAME).unwrap().unwrap();
        assert_eq!(
            list.iter().map(|x| (x.id, x.name.as_str(), x.expired)).collect::<Vec<_>>(),
            vec![(a.artifact, ARTIFACT_NAME, false)],
            "{}: {}",
            a.name,
            a.why
        );
        // The download answered a redirect to the same artifact's /zip/raw (the recorder keeps the path, not the signature).
        let redirect = std::fs::read_to_string(dir_of(a.name).join(format!("artifact-{}.redirect.txt", a.artifact))).unwrap();
        assert_eq!(
            redirect.trim(),
            format!(
                "https://gitea.invalid/api/v1/repos/example/paddock/actions/artifacts/{}/zip/raw",
                a.artifact
            ),
            "{}: the redirect the real server sent",
            a.name
        );
        // The reader takes the real zip apart: these two runs are from before the scope line was kept there, so there is none to find.
        assert_eq!(scope_of_run(&mut client(&mut f), a.run), Ok(None), "{}", a.name);
        // Control: the record is really read. A download that is no zip is an error, never "no line".
        f.zip(
            &format!(
                "https://gitea.invalid/api/v1/repos/example/paddock/actions/artifacts/{}/zip",
                a.artifact
            ),
            b"PK not really a zip".to_vec(),
        );
        assert!(scope_of_run(&mut client(&mut f), a.run).is_err(), "{}", a.name);
    }
}

/// Decision 863 of 2026-12-22, on the recorded case: run 11612 landed a lockfile change on main 000be3611, whose landing run 11594 was
/// green (11596 is the push that reused it). `plan-11612.json` is the plan of that diff, `plan-11612-wide.json` the plan from e0a7087c1,
/// main's last complete run then, which the grade used before.
#[test]
fn a_lockfile_landing_is_not_blocked_by_a_flaky_test_only_older_landings_reach() {
    use super::green::{LandingRepo, Runs, take_notices, touched_by_landing};
    const NAME: &str = "landing-flaky-own-diff";
    const MAIN: &str = "000be3611577f1dcdc416a109c14fd306d5fda52";
    let recorded = |file: &str| -> Value { serde_json::from_slice(&std::fs::read(dir_of(NAME).join(file)).unwrap()).unwrap() };
    struct Repo {
        own: Value,
    }
    impl LandingRepo for Repo {
        fn line(&self, sha: &str) -> Vec<String> {
            if sha == MAIN { Vec::new() } else { vec![MAIN.to_string()] }
        }
        fn is_ancestor(&self, base: &str, _: &str) -> Result<bool, String> {
            Ok(base == MAIN)
        }
        fn plan(&self, base: &str, _: &str) -> Option<Touched> {
            assert_eq!(base, MAIN, "the only range the landing needs");
            Some(graded(&self.own))
        }
    }
    fn graded(plan: &Value) -> Touched {
        let mut t = Touched::from_plan(plan);
        t.members = [("crates".to_string(), ["paddock-shell".to_string()].into())].into();
        t
    }
    let sha = run_json(NAME, 11612)["head_sha"].as_str().unwrap().to_string();
    let landing = |f: &mut Fake, touched: &mut dyn FnMut(&mut Client, &str) -> Option<Touched>| {
        verdict::landing_verdict_with(&mut client(f), "ci.yml", &sha, None, touched).0
    };
    let own = |f: &mut Fake, own: Value| {
        let repo = Repo { own };
        landing(f, &mut |c, s| {
            let runs = Runs::read(c, "ci.yml").ok()?;
            touched_by_landing(c, &runs, &repo, s)
        })
    };
    // The grade as it was: from the last complete run, the older landings' changes reach paddock-shell.
    let wide = recorded("plan-11612-wide.json");
    let before = landing(&mut serve(NAME), &mut |_, _| Some(graded(&wide)));
    assert!(
        matches!(&before, verdict::Verdict::Red { run: Some(11612), reason } if reason.contains("paddock-shell changed")),
        "{before:?}"
    );
    // Its own diff reaches no crate: a fix item, and the landing holds.
    let mut f = serve(NAME);
    let now = own(&mut f, recorded("plan-11612.json"));
    match &now {
        verdict::Verdict::GreenWithFixItems { run: 11612, items } => {
            assert_eq!(items.len(), 1, "{items:?}");
            assert!(
                items[0].measured.contains("000be3611") && items[0].measured.contains("run 11594 was green"),
                "{items:?}"
            );
        }
        other => panic!("{other:?}"),
    }
    // Control: the same landing with paddock-shell in its own diff blocks, and says what it was measured from.
    let mut touching = recorded("plan-11612.json");
    touching["crates"] = json!(true);
    touching["cargoOnly"] = json!(["crates"]);
    touching["packages"]["crates"] = json!(["paddock-shell"]);
    touching["gradePackages"]["crates"] = json!(["paddock-shell"]);
    let blocked = own(&mut serve(NAME), touching);
    assert!(
        matches!(&blocked, verdict::Verdict::Red { run: Some(11612), reason } if reason.contains("paddock-shell changed") && reason.contains("000be3611")),
        "{blocked:?}"
    );
    // Control: the same recording with main's landing run cancelled has no green base: today's base decides (none is recorded: all is reached).
    let mut f = serve(NAME);
    let mut runs = f.take_runs();
    for r in runs.iter_mut().filter(|r| r["id"] == 11594) {
        r["conclusion"] = json!("cancelled");
    }
    f.set_runs(runs);
    let refused = own(&mut f, recorded("plan-11612.json"));
    assert!(
        matches!(&refused, verdict::Verdict::Red { run: Some(11612), reason } if reason.contains("cannot be bounded") && reason.contains("no commit of main below it is a base")),
        "{refused:?}"
    );
    take_notices();
}

/// Decision 884 of 2026-12-22, on the real runs of the stuck base: landing 11526 (a smoke set for icons, tools and ui, base e0a7087c1)
/// and the landings after it. The old rule refused 11526 and every landing after it took e0a7087c1; the new one moves the base with each.
#[test]
fn a_recorded_landing_of_its_own_diff_is_the_base_of_the_next_landing_and_the_old_rule_warns() {
    use super::green::{BaseKind, Runs, find_landing_base_in};
    const NAME: &str = "stuck-landing-base";
    // Main's commits, newest first: the push runs of 11539, 11533, 11527 and 11517.
    let line = ["629164afca", "11535ff347", "50d38554da", "e0a7087c13"].map(|short| {
        let runs = serve(NAME).take_runs();
        runs.iter()
            .filter_map(|r| r["head_sha"].as_str())
            .find(|s| s.starts_with(short))
            .unwrap_or_else(|| panic!("no run of {short}"))
            .to_string()
    });
    let search = |from: usize, old: bool| {
        let mut f = serve(NAME);
        let mut c = client(&mut f);
        let runs = Runs::read(&mut c, "ci.yml").unwrap();
        let t = Touched::default();
        if old {
            super::green::complete_search(&mut c, &runs, &line[from..], false, &mut |_, _, _| Some(t.clone()))
        } else {
            find_landing_base_in(&mut c, &runs, &line[from..], &mut |_, _, _| Some(t.clone()))
        }
    };
    let short = |s: &Option<super::green::Base>| s.as_ref().map(|b| b.sha[..10].to_string());
    // The dispatch of 11526 lands on e0a7087c1 (a complete landing, run 11512): both rules take it.
    let (old, new) = (search(3, true), search(3, false));
    assert_eq!(
        (short(&old.base), short(&new.base)),
        (Some("e0a7087c13".into()), Some("e0a7087c13".into()))
    );
    assert!(old.stale_warning().is_none() && new.stale_warning().is_none());
    // The next landing lands on 50d38554d, whose landing run 11526 is green and ran its own diff.
    let (old, new) = (search(2, true), search(2, false));
    assert_eq!(short(&old.base).as_deref(), Some("e0a7087c13"), "the old rule skips it");
    let w = old
        .stale_warning()
        .expect("the old rule warns from the first landing on top of 11526");
    assert!(w.contains("1 landing old") && w.contains("11526") && w.contains("smoke set"), "{w}");
    let base = new.base.as_ref().expect("a base");
    assert_eq!((&base.sha[..10], base.run, base.kind()), ("50d38554da", 11526, BaseKind::Landing));
    assert!(new.stale_warning().is_none(), "{:?}", new.refused);
    // The landing after that is 11535ff34: its run 11530 failed and its push 11533 ran a narrowed set, no base. The new rule takes 50d38554d
    // and says so; the old rule takes e0a7087c1 and says that two landings are refused.
    let (old, new) = (search(1, true), search(1, false));
    assert_eq!(short(&old.base).as_deref(), Some("e0a7087c13"), "the old base never moves");
    assert!(old.stale_warning().expect("the old rule warns").contains("2 landings old"));
    assert_eq!(
        (short(&new.base).as_deref(), new.refused.len()),
        (Some("50d38554da"), 1),
        "{:?}",
        new.refused
    );
    assert!(new.stale_warning().expect("one landing old").contains("1 landing old"));
    // The newest landing, 629164afc (run 11536, the push 11539 reused it): the new base is its own commit, the old one is still e0a7087c1.
    let (old, new) = (search(0, true), search(0, false));
    assert_eq!(short(&old.base).as_deref(), Some("e0a7087c13"));
    assert!(old.stale_warning().expect("the old rule warns").contains("3 landings old"));
    assert_eq!(
        (short(&new.base).as_deref(), new.refused.len()),
        (Some("629164afca"), 0),
        "{:?}",
        new.refused
    );
    assert!(new.stale_warning().is_none());
}

/// The landing 11652 of 2026-12-22, on the real runs: main was at f6d835f0d, whose landing run 11644 was green (11647 reused it);
/// a manual whole-tree dispatch 11651 of the same commit, newer, was unfinished when 11652 was graded and then went red on tests the landing
/// never ran. The FLAKY grade of a landing takes its base through the planner's search (`green::find_landing_base_with`): an unfinished
/// manual dispatch is passed over while the landing run is green, a finished red one decides (the commit is no base). `plan-<run>.json` is the plan of the landing's own diff from
/// f6d835f0d, `plan-<run>-wide.json` the plan from e0a7087c1, which the grade used before.
#[test]
fn a_later_manual_run_of_the_landings_commit_does_not_hide_the_landing_run_from_the_grade() {
    use super::green::{LandingRepo, Runs, touched_by_landing};
    const NAME: &str = "later-manual-run-same-commit";
    let main = run_json(NAME, 11644)["head_sha"].as_str().unwrap().to_string();
    let recorded = |file: &str| -> Value { serde_json::from_slice(&std::fs::read(dir_of(NAME).join(file)).unwrap()).unwrap() };
    struct Repo {
        main: String,
        own: Value,
        wide: Value,
    }
    impl LandingRepo for Repo {
        fn line(&self, _: &str) -> Vec<String> {
            vec![self.main.clone()]
        }
        fn is_ancestor(&self, base: &str, _: &str) -> Result<bool, String> {
            Ok(base == self.main)
        }
        fn plan(&self, base: &str, _: &str) -> Option<Touched> {
            Some(Touched::from_plan(if base == self.main { &self.own } else { &self.wide }))
        }
    }
    for run in [11652u64] {
        let sha = run_json(NAME, run)["head_sha"].as_str().unwrap().to_string();
        let repo = Repo {
            main: main.clone(),
            own: recorded(&format!("plan-{run}.json")),
            wide: recorded(&format!("plan-{run}-wide.json")),
        };
        // 11651 as it was while 11652 was graded (still going): passed over, the landing run 11644 is the evidence.
        let mut f = serve(NAME);
        let mut listed = f.take_runs();
        for r in listed.iter_mut().filter(|r| r["id"] == 11651) {
            r["status"] = json!("in_progress");
            r["conclusion"] = json!("");
        }
        f.set_runs(listed);
        let grade = |f: &mut Fake| {
            verdict::landing_verdict_with(&mut client(f), "ci.yml", &sha, None, &mut |c, s| {
                let runs = Runs::read(c, "ci.yml").ok()?;
                touched_by_landing(c, &runs, &repo, s)
            })
            .0
        };
        match grade(&mut f) {
            verdict::Verdict::GreenWithFixItems { run: r, items } if r == run => {
                assert!(items.iter().all(|i| i.measured.contains("11644")), "run {run}: {items:?}");
            }
            other => panic!("run {run}, manual run going: {other:?}"),
        }
        // 11651 as it ended (red): a finished red decides whether the commit is a base, so main's commit is no base, the grade falls back to
        // the wide base and the FLAKY test of a touched package blocks. Nothing is hidden: the red run stays the decision of the commit.
        let got = grade(&mut serve(NAME));
        assert!(
            matches!(&got, verdict::Verdict::Red { run: Some(r), .. } if *r == run),
            "run {run}: {got:?}"
        );
        // A red the landing run does not hide: with the landing run 11644 itself red, nothing under it is a base, and the FLAKY test blocks.
        let mut f = serve(NAME);
        let mut listed = f.take_runs();
        for r in listed.iter_mut().filter(|r| r["id"] == 11644) {
            r["conclusion"] = json!("failure");
        }
        f.set_runs(listed);
        let got = verdict::landing_verdict_with(&mut client(&mut f), "ci.yml", &sha, None, &mut |c, s| {
            let runs = Runs::read(c, "ci.yml").ok()?;
            touched_by_landing(c, &runs, &repo, s)
        })
        .0;
        assert!(
            matches!(&got, verdict::Verdict::Red { run: Some(r), .. } if *r == run),
            "run {run}: {got:?}"
        );
    }
}

/// Positive control for the inactive-app shapes (decision 193, ER-33): the recordings really are the hidden case, a run Gitea marks success
/// whose only job that ran is `plan`, so the readers' `only partial` answers above are a refusal of a green mark, not of a red run. A
/// recording that lost this (a job ran, or the run was red) would make those rows prove nothing.
#[test]
fn the_inactive_app_recordings_are_green_marked_runs_in_which_only_the_plan_job_ran() {
    for (name, run) in [("inactive-app-push-plan-only", 9548_u64), ("inactive-app-schedule-plan-only", 9525)] {
        assert_eq!(run_json(name, run)["conclusion"], "success", "{name}: the run Gitea shows is green");
        let text = std::fs::read_to_string(dir_of(name).join(format!("jobs-{run}.json"))).unwrap();
        let jobs: Value = serde_json::from_str(&text).unwrap();
        let jobs = jobs["jobs"].as_array().unwrap();
        assert!(!jobs.is_empty(), "{name}: jobs recorded");
        for j in jobs {
            let want = if j["name"] == "plan" { "success" } else { "skipped" };
            assert_eq!(j["conclusion"], want, "{name}: job {}", j["name"]);
        }
    }
}

/// Decision 198: the flake history leaves a real plan-only run out of its count, and asks the server for one job list to know it. The same
/// two recordings as above (9548 a push, 9525 a schedule): Gitea shows success, only `plan` ran, so the run says nothing about a test.
#[test]
fn the_flake_history_does_not_count_the_real_plan_only_runs() {
    use super::flakes;
    for (name, run) in [("inactive-app-push-plan-only", 9548_u64), ("inactive-app-schedule-plan-only", 9525)] {
        let mut f = serve(name);
        let req = flakes::Request {
            app: "debrief".into(),
            days: 30,
            until: flakes::Until::Now,
            repo: "example/paddock".into(),
            now_secs: 1_796_126_400, // 2026-12-01T12:00:00Z
            preconditions: Vec::new(),
            config_source: "replay".into(),
        };
        let r = flakes::collect(&mut client(&mut f), &req, &mut |_| {}).unwrap();
        assert_eq!((r.plan_only, r.runs), (1, 0), "{name}: run {run} is not a run of the app");
        let lists = f.requested().iter().filter(|u| u.contains("/jobs?")).count();
        assert_eq!(lists, 1, "{name}: one job list for the one run, {:?}", f.requested());
    }
}

#[test]
fn a_checkout_that_lost_the_server_is_settled_by_its_passed_rerun_and_a_red_test_is_not() {
    let s = SHAPES.iter().find(|s| s.name == "checkout-lost-server").unwrap();
    let sha = run_json(s.name, s.run)["head_sha"].as_str().unwrap().to_string();
    let landing = |f: &mut Fake| verdict::landing_verdict_with(&mut client(f), s.workflow, &sha, None, &mut |_, _| None).0;
    assert!(
        matches!(landing(&mut serve(s.name)), verdict::Verdict::Green { run: 11269 }),
        "held as recorded"
    );
    // The same recording with the failed first-attempt step a step of ours (a test), whose log has the same text: refused.
    let mut f = serve(s.name);
    let url = "https://gitea.invalid/api/v1/repos/example/paddock/actions/runs/11269/attempts/1/jobs?limit=50&page=1";
    let mut jobs: Value = serde_json::from_slice(&std::fs::read(dir_of(s.name).join("attempt-11269-1.json")).unwrap()).unwrap();
    let mut renamed = 0;
    for step in jobs["jobs"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .flat_map(|j| j["steps"].as_array_mut().unwrap())
    {
        if step["conclusion"] == "failure" && step["name"].as_str().is_some_and(|n| n.contains("actions/checkout@")) {
            step["name"] = json!("Run ./dev ci run tests");
            renamed += 1;
        }
    }
    assert_eq!(renamed, 1, "one failed checkout step in the recording");
    f.json(url, jobs);
    match landing(&mut f) {
        verdict::Verdict::Red { reason, .. } => assert!(reason.contains("after a rerun of failed jobs"), "{reason}"),
        other => panic!("a red test must refuse the landing: {other:?}"),
    }
}

#[test]
fn a_wrong_answer_is_caught() {
    // The positive control (ER-33): the comparison goes red when the answer differs, so a table row cannot pass by accident.
    use verdict::Verdict as G;
    assert!(matches(&G::Green { run: 1 }, &V::Green(1)));
    assert!(!matches(&G::Green { run: 1 }, &V::Green(2)));
    assert!(!matches(&G::Green { run: 1 }, &V::Red(Some(1), "")));
    assert!(!matches(&G::NotMeasured("a b".into()), &V::NotMeasured("c")));
    assert!(!matches(
        &G::Red {
            run: None,
            reason: "x".into()
        },
        &V::Red(Some(1), "x")
    ));
}

#[test]
fn a_flaky_test_is_a_fix_item_in_untouched_code_and_red_in_reached_code_and_not_measured_unread() {
    // Run 9168 (red-one-flaky, a v2 line the verdict no longer reads, D2): its failed job's real log graded by ER-12's reader on all three
    // answers for what the change touched, then the fix items recorded as a landing writes them.
    use super::green::{FailedJob, GradedResult, grade_failures};
    let jobs: Value = serde_json::from_slice(&std::fs::read(dir_of("red-one-flaky").join("jobs-9168.json")).unwrap()).unwrap();
    let job = jobs["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["conclusion"] == "failure")
        .unwrap();
    let id = job["id"].as_u64().unwrap();
    let failed = FailedJob {
        name: job["name"].as_str().unwrap().to_string(),
        id,
        results: super::results::Fetched::Missing("this shape replays the log only".into()),
        url: job["html_url"].as_str().unwrap().to_string(),
        skipped_steps: Vec::new(),
        failed_steps: job["steps"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["conclusion"] == "failure")
            .map(|s| s["name"].as_str().unwrap().to_string())
            .collect(),
        log: Some(std::fs::read_to_string(dir_of("red-one-flaky").join(format!("log-{id}.txt"))).unwrap()),
    };
    // The job names come from the expected map of a v3 scope line: the plan job of run 9180 (green-full-v3), the same workflow.
    let plan = std::fs::read_dir(dir_of("green-full-v3"))
        .unwrap()
        .filter_map(|e| std::fs::read_to_string(e.unwrap().path()).ok())
        .find(|t| t.contains("plan scope: "))
        .unwrap();
    let expected = crate::run_scope::read(&plan).unwrap().unwrap().expected;
    let grade = |t: Touch| grade_failures("ci.yml", std::slice::from_ref(&failed), &expected, &mut || t.read_with(&expected));
    let r = grade(Touch::Nothing);
    let GradedResult::GreenWithFixItems(items) = r else {
        panic!("untouched is a fix item: {r:?}")
    };
    let lines: Vec<String> = items.iter().map(|i| i.line(9168)).collect();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("run 9168, job crate (windows-latest) (id 51509): paddock-proc usage::tests::the_os_source_lists"),
        "{lines:?}"
    );
    // The lessons entry is added once, and a second call adds nothing (a retried landing writes it once).
    let sha = run_json("red-one-flaky", 9168)["head_sha"].as_str().unwrap().to_string();
    let once = fix_items::add_to_lessons("# Lessons\n", "ci.yml", 9168, &sha, &items).expect("added");
    assert!(
        once.contains("full ci.yml run 9168 (167e0473a)") && once.contains("(job 51509, crate (windows-latest);"),
        "{once}"
    );
    assert_eq!(fix_items::add_to_lessons(&once, "ci.yml", 9168, &sha, &items), None);
    // Reached code: red, naming the test. Unread: not measured, never a pass.
    assert!(matches!(grade(Touch::Everything), GradedResult::Red(why) if why.contains("a FLAKY test")));
    assert!(matches!(grade(Touch::Unread), GradedResult::NotMeasured(why) if why.contains("cannot be read")));
    // A log cut after the tests' summary may have lost the line of a test that could not look.
    let mut cut = failed;
    let log = cut.log.as_mut().unwrap();
    log.truncate(log.find("##[error]Process completed").unwrap());
    let r = grade_failures("ci.yml", &[cut], &expected, &mut || Touch::Nothing.read_with(&expected));
    assert!(
        matches!(&r, GradedResult::NotMeasured(why) if why.contains("stops before the end")),
        "{r:?}"
    );
}

#[test]
fn a_flaky_test_on_train_aas_real_plan_is_a_fix_item_and_a_code_change_to_its_package_blocks() {
    // Run 9329 (train aa before its fix): the plan reached crates through ci.yml's plan job and artifact-upload steps, and the grade read
    // that as "every test of crates is touched" (a throttle test blocked a train no member of which changed throttle's code). Every
    // reason the planner gives now says whether it can alter a test (`Alters`); the grade reads that. The log is the real one.
    use super::green::{FailedJob, GradedResult, grade_failures};
    let dir = dir_of("flaky-noncargo-reach");
    let jobs: Value = serde_json::from_slice(&std::fs::read(dir.join("jobs-9329.json")).unwrap()).unwrap();
    let job = jobs["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["conclusion"] == "failure")
        .unwrap();
    let id = job["id"].as_u64().unwrap();
    let failed = FailedJob {
        name: job["name"].as_str().unwrap().to_string(),
        id,
        results: super::results::Fetched::Missing("this shape replays the log only".into()),
        url: job["html_url"].as_str().unwrap().to_string(),
        skipped_steps: Vec::new(),
        failed_steps: job["steps"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["conclusion"] == "failure")
            .map(|s| s["name"].as_str().unwrap().to_string())
            .collect(),
        log: Some(std::fs::read_to_string(dir.join(format!("log-{id}.txt"))).unwrap()),
    };
    let plan_log = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| std::fs::read_to_string(e.unwrap().path()).ok())
        .find(|t| t.contains("plan scope: "))
        .unwrap();
    let expected = crate::run_scope::read(&plan_log).unwrap().unwrap().expected;
    // The plan the planner makes for train aa's diff (`./dev plan e7e278361 f59145624`, recorded as plan-9329.json): crates is
    // `packageGraded` (ci.yml's plan job and upload steps), and `gradePackages` holds paddock-ci-config alone: the manifests that gained
    // `test-reads = []` (paddock-throttle's among them) changed metadata only.
    let recorded: Value = serde_json::from_slice(&std::fs::read(dir.join("plan-9329.json")).unwrap()).unwrap();
    assert_eq!(recorded["gradePackages"]["crates"], json!(["paddock-ci-config"]), "{recorded}");
    let members: std::collections::BTreeSet<String> = ["paddock-ci-config", "paddock-throttle", "paddock-slots"].map(String::from).into();
    let grade = |plan: Value| {
        let mut t = Touched::from_plan(&plan);
        t.members = [("crates".to_string(), members.clone())].into();
        t.expected = expected.clone();
        grade_failures("ci.yml", std::slice::from_ref(&failed), &expected, &mut || Some(t.clone()))
    };
    let with_crates = |changed: Value, key: &str| {
        let mut p = recorded.clone();
        p[key]["crates"] = changed;
        p
    };
    // Train aa's real plan: the throttle test does not block; it is a fix item and the train lands.
    let GradedResult::GreenWithFixItems(items) = grade(recorded.clone()) else {
        panic!("a fix item expected")
    };
    assert!(items[0].test.contains("the_queue_model_has_no_wait_cycle"), "{:?}", items[0]);
    // Control: a real change to paddock-throttle (code, so in `gradePackages`) still blocks.
    let r = grade(with_crates(json!(["paddock-ci-config", "paddock-throttle"]), "gradePackages"));
    assert!(matches!(&r, GradedResult::Red(why) if why.contains("touched code")), "{r:?}");
    // Control: the same plan read the old way (manifest-only crates in `packages`, as an older recording has no `gradePackages`) blocks.
    let mut old = with_crates(json!(["paddock-ci-config", "paddock-throttle"]), "packages");
    old.as_object_mut().unwrap().remove("gradePackages");
    let r = grade(old);
    assert!(matches!(&r, GradedResult::Red(why) if why.contains("touched code")), "{r:?}");
    // Control (decision 173): without `packageGraded` the reason beyond Cargo is not CI plumbing (a Rust build input, a UI file, a global
    // file) and every test of the project is touched.
    let mut whole = recorded.clone();
    whole.as_object_mut().unwrap().remove("packageGraded");
    let r = grade(whole);
    assert!(matches!(&r, GradedResult::Red(why) if why.contains("not a Cargo reach")), "{r:?}");
}

#[test]
fn a_flaky_test_on_train_als_real_plan_is_a_fix_item_and_a_change_to_its_package_blocks() {
    // Run 9503 (train al): the train changed no file of paddock-proc, but ci.yml's header (a new env var) and a new job (a Windows prebuild
    // of ./dev) reached crates for a reason beyond Cargo that the planner took to alter a test, so the grade read "every test of crates is
    // touched" and two paddock-proc tests that failed once and passed on the retry blocked the landing. Decision 95 (user, 2026-11-26): a
    // FLAKY test is judged by its Cargo package and the planner's Cargo graph, "and no stricter reading stands in for it"; user decision
    // 173 (2026-11-29): a workflow, action or CI script says how jobs run, never what a test exercises, so the planner declares it
    // `packageGraded` whenever it read the file's two revisions. The log is the real one; `plan-9503.json` is the plan of the train's
    // range made by this planner (`paddock-dev plan --root <checkout of dd33bb3b0> 09dd868dd dd33bb3b0`).
    use super::green::{FailedJob, GradedResult, grade_failures};
    let dir = dir_of("flaky-ci-header-reach");
    let jobs: Value = serde_json::from_slice(&std::fs::read(dir.join("jobs-9503.json")).unwrap()).unwrap();
    let job = jobs["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["conclusion"] == "failure")
        .unwrap();
    let id = job["id"].as_u64().unwrap();
    let failed = FailedJob {
        name: job["name"].as_str().unwrap().to_string(),
        id,
        results: super::results::Fetched::Missing("this shape replays the log only".into()),
        url: job["html_url"].as_str().unwrap().to_string(),
        skipped_steps: Vec::new(),
        failed_steps: job["steps"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["conclusion"] == "failure")
            .map(|s| s["name"].as_str().unwrap().to_string())
            .collect(),
        log: Some(std::fs::read_to_string(dir.join(format!("log-{id}.txt"))).unwrap()),
    };
    let plan_log = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| std::fs::read_to_string(e.unwrap().path()).ok())
        .find(|t| t.contains("plan scope: "))
        .unwrap();
    let expected = crate::run_scope::read(&plan_log).unwrap().unwrap().expected;
    let recorded: Value = serde_json::from_slice(&std::fs::read(dir.join("plan-9503.json")).unwrap()).unwrap();
    // The reason beyond Cargo is in the recording (crates runs whole, `cargoOnly` is empty) and the planner declared it CI plumbing
    // (user decision 173, 2026-11-29): `packageGraded` names the project, so the grade reads `gradePackages`.
    assert_eq!(recorded["cargoOnly"], json!([]), "{recorded}");
    assert!(
        recorded["packageGraded"].as_array().unwrap().contains(&json!("crates")),
        "{recorded}"
    );
    assert_eq!(recorded["gradePackages"]["crates"], json!(["paddock-ci-config"]), "{recorded}");
    let members: std::collections::BTreeSet<String> = ["paddock-ci-config", "paddock-proc"].map(String::from).into();
    let grade = |plan: Value| {
        let mut t = Touched::from_plan(&plan);
        t.members = [("crates".to_string(), members.clone())].into();
        t.expected = expected.clone();
        grade_failures("ci.yml", std::slice::from_ref(&failed), &expected, &mut || Some(t.clone()))
    };
    // Train al's real plan: both paddock-proc tests are fix items and the train lands.
    let GradedResult::GreenWithFixItems(items) = grade(recorded.clone()) else {
        panic!("two fix items expected")
    };
    let tests: Vec<&str> = items.iter().map(|i| i.test.as_str()).collect();
    assert!(
        tests.iter().any(|t| t.contains("a_run_tells_its_caller_who_it_started")),
        "{tests:?}"
    );
    assert!(
        tests.iter().any(|t| t.contains("an_endless_writer_without_stop_on_cap")),
        "{tests:?}"
    );
    // Control (ER-33): a change to paddock-proc itself, in the same plan, still blocks.
    let mut changed = recorded.clone();
    changed["gradePackages"]["crates"] = json!(["paddock-ci-config", "paddock-proc"]);
    let r = grade(changed);
    assert!(matches!(&r, GradedResult::Red(why) if why.contains("touched code")), "{r:?}");
    // Control: the same plan with its reason not declared (a Rust build input, a UI file: no `packageGraded`) touches every test of crates.
    let mut whole = recorded.clone();
    whole.as_object_mut().unwrap().remove("packageGraded");
    let r = grade(whole);
    assert!(matches!(&r, GradedResult::Red(why) if why.contains("not a Cargo reach")), "{r:?}");
    // Control: a change that cannot be bounded still blocks, and a workspace the graph did not read cannot place the test.
    let mut t = Touched::from_plan(&recorded);
    t.all = true;
    let r = grade_failures("ci.yml", std::slice::from_ref(&failed), &expected, &mut || Some(t.clone()));
    assert!(matches!(&r, GradedResult::Red(why) if why.contains("a FLAKY test")), "{r:?}");
    let unplaced = Touched::from_plan(&recorded);
    let r = grade_failures("ci.yml", std::slice::from_ref(&failed), &expected, &mut || Some(unplaced.clone()));
    assert!(matches!(&r, GradedResult::Red(why) if why.contains("cannot place")), "{r:?}");
}

/// The failed job of a recorded run with the log of its first failure, and the run's `expected` map (its scope line).
fn recorded_failed_job(shape: &str, run: u64) -> (super::green::FailedJob, crate::run_scope::ExpectedMap) {
    let dir = dir_of(shape);
    let jobs: Value = serde_json::from_slice(&std::fs::read(dir.join(format!("jobs-{run}.json"))).unwrap()).unwrap();
    let job = jobs["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["conclusion"] == "failure")
        .unwrap();
    let id = job["id"].as_u64().unwrap();
    let failed = super::green::FailedJob {
        name: job["name"].as_str().unwrap().to_string(),
        id,
        results: super::results::Fetched::Missing("this shape replays the log only".into()),
        url: job["html_url"].as_str().unwrap().to_string(),
        skipped_steps: Vec::new(),
        failed_steps: job["steps"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["conclusion"] == "failure")
            .map(|s| s["name"].as_str().unwrap().to_string())
            .collect(),
        log: Some(std::fs::read_to_string(dir.join(format!("log-{id}.txt"))).unwrap()),
    };
    let plan_log = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| std::fs::read_to_string(e.unwrap().path()).ok())
        .find(|t| t.contains("plan scope: "))
        .unwrap();
    (failed, crate::run_scope::read(&plan_log).unwrap().unwrap().expected)
}

/// SYNTHETIC plan, REAL log. No recorded run has a plan for a change to one crate's test files only (the commits that touch a crate's
/// tests also touch its code), so the plan is the one the planner emits for such a change (`plan_graph::tests::
/// a_test_only_change_names_its_package_in_the_graph_record` asserts that shape: `crates: true`, `packages: {}`, `cargoOnly: []`, the
/// crate in `gradePackages` and in `graph.crates.targetPackages`), and the log is run 9503's real one with its two FLAKY paddock-proc
/// tests. A FLAKY test of the crate whose tests changed must block (ER-12), and `plan::reached_workspaces` names the same crate.
#[test]
fn a_flaky_test_in_the_crate_whose_tests_changed_blocks_on_a_test_only_plan_synthetic() {
    use super::green::{GradedResult, grade_failures};
    let (failed, expected) = recorded_failed_job("flaky-ci-header-reach", 9503);
    let members: std::collections::BTreeSet<String> = ["paddock-ci-config", "paddock-proc"].map(String::from).into();
    let test_only = json!({"all": false, "crates": true, "ui": false, "apps": [], "packages": {}, "cargoOnly": [],
                           "gradePackages": {"crates": ["paddock-proc"]},
                           "graph": {"crates": {"targetPackages": {"crates": ["paddock-proc"]}}}});
    let grade = |plan: &Value| {
        let mut t = Touched::from_plan(plan);
        t.members = [("crates".to_string(), members.clone())].into();
        t.expected = expected.clone();
        grade_failures("ci.yml", std::slice::from_ref(&failed), &expected, &mut || Some(t.clone()))
    };
    // The accessor and the grade agree on the crate.
    let reach = crate::plan::reached_workspaces(&test_only);
    assert_eq!(
        reach.narrowed_names("crates"),
        Some(["paddock-proc".to_string()].into()),
        "{reach:?}"
    );
    // The FLAKY paddock-proc test blocks, as the plan came and as an older recording of it (no `gradePackages`, empty `packages`).
    let r = grade(&test_only);
    assert!(matches!(&r, GradedResult::Red(why) if why.contains("a FLAKY test")), "{r:?}");
    let mut older = test_only.clone();
    older.as_object_mut().unwrap().remove("gradePackages");
    let r = grade(&older);
    assert!(matches!(&r, GradedResult::Red(why) if why.contains("a FLAKY test")), "{r:?}");
    // Control: the grade can pass. The same crate reached through Cargo alone, with the change in another crate, is a fix item; so the
    // red above is the plan's doing and not a grade that blocks everything.
    let elsewhere = json!({"all": false, "crates": true, "apps": [], "packages": {"crates": ["paddock-ci-config"]},
                           "cargoOnly": ["crates"], "gradePackages": {"crates": ["paddock-ci-config"]}});
    assert!(matches!(grade(&elsewhere), GradedResult::GreenWithFixItems(_)));
}

/// `Touched::from_plan` reads the package lists of an older recording through `plan::recorded_packages` (the one reader of the plan's
/// `packages`, ER-21): for every recorded plan it holds what the direct read held before.
#[test]
fn the_grade_reads_every_recorded_plans_packages_as_it_did_before_the_accessor() {
    let mut seen = 0;
    for shape in ["flaky-ci-header-reach", "flaky-noncargo-reach"] {
        for e in std::fs::read_dir(dir_of(shape)).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !(name.starts_with("plan-") && name.ends_with(".json")) {
                continue;
            }
            let rec: Value = serde_json::from_slice(&std::fs::read(e.path()).unwrap()).unwrap();
            let strings = |v: &Value| -> std::collections::BTreeSet<String> {
                v.as_array()
                    .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
                    .unwrap_or_default()
            };
            // The oracle: the expression `from_plan` held before the accessor, spelled out (`rec`, not `plan`: the source audit that keeps
            // `plan["packages"]` out of readers does not apply to the test that pins the old reading).
            let before: std::collections::BTreeMap<String, std::collections::BTreeSet<String>> = rec
                .get("gradePackages")
                .filter(|v| v.is_object())
                .unwrap_or(&rec["packages"])
                .as_object()
                .map(|o| o.iter().map(|(w, l)| (w.clone(), strings(l))).collect())
                .unwrap_or_default();
            assert_eq!(Touched::from_plan(&rec).packages, before, "{name}");
            let mut old = rec.clone();
            old.as_object_mut().unwrap().remove("gradePackages");
            let before_old: std::collections::BTreeMap<_, _> = old["packages"]
                .as_object()
                .map(|o| o.iter().map(|(w, l)| (w.clone(), strings(l))).collect())
                .unwrap_or_default();
            assert_eq!(Touched::from_plan(&old).packages, before_old, "{name} without gradePackages");
            seen += 1;
        }
    }
    assert_eq!(seen, 2, "both recorded plans were read");
}

#[test]
fn controls_a_push_without_a_base_runs_and_another_members_trial_is_no_run() {
    // The same recordings with the signal hidden go the other way (ER-33): with the log of the landing run's plan job unreadable the
    // push cannot tell it was a full run, so it runs its own; a trial of another head of the branch is not this member's.
    let sha = run_json("push-reused-v3", 9181)["head_sha"].as_str().unwrap().to_string();
    let mut f = serve("push-reused-v3");
    let jobs: Value = serde_json::from_slice(&std::fs::read(dir_of("push-reused-v3").join("jobs-9180.json")).unwrap()).unwrap();
    let plan = jobs["jobs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|j| j["name"].as_str().unwrap().starts_with("plan"))
        .unwrap();
    f.fail(plan["id"].as_u64().unwrap(), "hidden by the control");
    let got = reuse::decide_with_touched(
        &mut client(&mut f),
        "ci.yml",
        &sha,
        Some(9181),
        &mut |_| Vec::new(),
        &mut |_, _| Some(Touched::default()),
        &mut |_, _| false,
    );
    assert!(
        matches!(&got, reuse::Reuse::Run(why) if why.contains("hidden by the control")),
        "{got:?}"
    );
    let run = run_json("member-trial", 9163);
    let branch = run["head_branch"].as_str().unwrap().strip_prefix("trial/").unwrap().to_string();
    let mut f = serve("member-trial");
    let other = verdict::trial(&mut client(&mut f), "ci.yml", &branch, &"0".repeat(40));
    assert_eq!(other, verdict::Trial::NoRun);
}

#[test]
fn the_job_records_a_real_run_uploaded_are_read_back_by_job_name_and_attempt() {
    use super::job_record::{Found, Proof, fetch};
    let mut f = serve("job-record-artifacts");
    for job in [
        "crate (ubuntu-latest, 2/3)",
        "plan (affected projects)",
        "quick checks (C99, audit, heavy tool)",
    ] {
        match fetch(&mut client(&mut f), 9516, 1, job) {
            Found::Record(r) => {
                assert_eq!((r.job.as_str(), r.run, r.attempt), (job, 9516, 1));
                assert_eq!(r.proof(), Proof::AllPassed, "{job}: the trial run was green: {r:?}");
            }
            other => panic!("{job}: {other:?}"),
        }
    }
    // Controls: another attempt, another job and another run have no record.
    assert!(matches!(
        fetch(&mut client(&mut f), 9516, 2, "crate (ubuntu-latest, 2/3)"),
        Found::Missing(_)
    ));
    assert!(matches!(fetch(&mut client(&mut f), 9516, 1, "no such job"), Found::Missing(_)));
}

/// User decision 287: a run whose job ran the `Test cache not held` step stays green and landable, and the verdict says which job did not
/// hold the cache; the same run without the step prints no such notice (the positive control, ER-33).
#[test]
fn a_green_run_whose_test_cache_was_not_held_stays_green_and_the_verdict_shows_the_job() {
    let shape = SHAPES.iter().find(|s| s.name == "green-test-cache-not-held").unwrap();
    let _ = super::green::take_notices();
    let v = landing_of(shape);
    assert!(matches!(&v, verdict::Verdict::Green { run: 9180 }), "{v:?}");
    let notices = super::green::take_notices();
    assert!(
        notices
            .iter()
            .any(|n| n.contains("test cache not held on job \"crate (macos-latest)\"") && n.contains("decision 287")),
        "{notices:?}"
    );
    let control = SHAPES.iter().find(|s| s.name == "green-full-v3").unwrap();
    let _ = super::green::take_notices();
    assert!(matches!(landing_of(control), verdict::Verdict::Green { run: 9180 }));
    assert!(
        super::green::take_notices().iter().all(|n| !n.contains("test cache not held")),
        "no step, no notice"
    );
}
