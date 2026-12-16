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
    /// The verdict on the declared scope (the basis that decides once a producer is recorded, ER-41).
    on_scope: V,
    /// The verdict on the old `plan verdict: complete=` line (the report-only phase).
    on_line: V,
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
        name: "green-train",
        workflow: "ci.yml",
        run: 9170,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::NotMeasured("version 2"),
        on_line: V::Red(None, "plan verdict: complete="),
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
        on_line: V::Red(None, "plan verdict: complete="),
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
        on_line: V::Red(None, "plan verdict: complete="),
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
        on_line: V::Red(None, "plan verdict: complete="),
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
        on_line: V::Red(None, "plan verdict: complete="),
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
        on_line: V::Red(None, "plan verdict: complete="),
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
        on_line: V::Red(None, "plan verdict: complete="),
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
        on_line: V::Red(None, "plan verdict: complete="),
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
        on_line: V::Red(None, "plan verdict: complete="),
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
        on_line: V::Red(None, "plan verdict: complete="),
        on_landing: V::Green(9180),
        reuse: None,
        trial: None,
        why: "SYNTHETIC (user decision 287): run 9180 with a `Test cache not held (record)` step added to `crate (macos-latest)` (no recorded run has one yet; the step runs only when a test-cache step wrote `held=false`): still green and landable, because the tests ran; the verdict shows one notice naming the job",
    },
    Shape {
        name: "push-reused-v3",
        workflow: "ci.yml",
        run: 9180,
        asking: Some(9181),
        touched: Touch::Nothing,
        on_scope: V::Green(9180),
        on_line: V::Red(None, "plan verdict: complete="),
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
        on_line: V::Red(None, "plan verdict: complete="),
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
        on_line: V::Red(None, "plan verdict: complete="),
        on_landing: V::FixItems(9503, "a_run_tells_its_caller_who_it_started"),
        reuse: None,
        trial: None,
        why: "train al (full landing run): two FLAKY paddock-proc tests; with nothing touched they are fix items and the landing is green; the grade on the real plan is the test below (user decision 173)",
    },
    Shape {
        name: "member-trial-v3",
        workflow: "ci.yml",
        run: 9179,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(None, ""),
        on_line: V::Red(None, "plan verdict: complete="),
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
        on_line: V::Red(None, "plan verdict: complete="),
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
        on_line: V::Red(None, "a landing run"),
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
        on_line: V::Red(None, "no ci.yml run for"),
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
        on_line: V::Red(None, "no ci.yml run for"),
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
        on_line: V::Red(None, "no ci.yml run for"),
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
        on_line: V::Red(None, "no ci.yml run for"),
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
        on_line: V::Red(None, "no ci.yml run for"),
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
        on_line: V::Red(None, "no ci.yml run for"),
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
        on_line: V::Red(None, "no ci.yml run for"),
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
        on_line: V::Red(None, "no ci.yml run for"),
        on_landing: V::Red(None, "no ci.yml run for"),
        reuse: None,
        trial: Some(T::NotMeasured("")),
        why: "the same run when the plan cannot be read: a FLAKY test is not measured, never untouched (ER-33)",
    },
    Shape {
        name: "lost-report-ui-failed",
        workflow: "ci.yml",
        run: 9501,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(Some(9501), "paddock-dev (windows-latest)"),
        on_line: V::Red(None, "plan verdict: complete="),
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
        on_line: V::Red(None, "plan verdict: complete="),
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
        on_line: V::Red(None, "plan verdict: complete="),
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
        on_line: V::Red(None, "plan verdict: complete="),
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
        on_line: V::Red(None, "plan verdict: complete="),
        on_landing: V::NotMeasured("summary"),
        reuse: None,
        trial: None,
        why: "train am, run 9510: `crate (ubuntu-latest, 2/3)` was marked success but the Linux runner cut its log at test 659 of 2691 (no nextest summary). The reuse reader already said not measured while the verdict and landing-held counted it complete (ER-49: one definition); both now read `job_record::finished`: a cut log is complete only when the job's own record shows it finished, so the landing is not held",
    },
    Shape {
        name: "inactive-app-push-plan-only",
        workflow: "debrief.yml",
        run: 9548,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(None, "only partial: 9548"),
        on_line: V::Red(None, "only partial: 9548"),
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
        on_line: V::Red(None, "only partial: 9525"),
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
        on_line: V::Red(None, "plan verdict: complete="),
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
        on_line: V::Red(None, "plan verdict: complete="),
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
        on_line: V::Red(Some(10366), "infra: runner lost disk access"),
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
        on_line: V::Red(None, "plan verdict: complete="),
        on_landing: V::Red(Some(10237), "infra: runner runner-3 lost"),
        reuse: None,
        trial: None,
        why: "a train's full run whose `app spotter (windows-latest)` job lost its runner mid-run (user decision 393): the log stops inside the test step, every later step is `failure`, no result record was uploaded, and the server lists the runner as offline; the red names the runner (`runners.json` is the fake runners API)",
    },
    Shape {
        name: "gitea-state-log-succeeded",
        workflow: "ci.yml",
        run: 10149,
        asking: None,
        touched: Touch::Nothing,
        on_scope: V::Red(None, "only partial: 10149"),
        on_line: V::Red(None, "plan verdict: complete="),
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
        on_line: V::Red(None, "plan verdict: complete="),
        on_landing: V::NotMeasured("Gitea state disagrees with the log"),
        reuse: None,
        trial: Some(T::NotMeasured("Gitea state disagrees with the log")),
        why: "a member's trial whose `app dyno (ubuntu-latest, e2e-1)` Gitea marked failed with no log and every step 'failed' in the same second (nothing ran) and no result record (user decision 388): not measured, never a pass, the next step one rerun of that job alone",
    },
];

/// A recorded artifact reader shape: what the real server answered for a run's artifacts (the list, the redirect of the download, the
/// zip), replayed through the escape monitor's store (`escape_ci::artifact::ArtifactStore`, ADR 0117 amendment D13).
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
        error: "advisories FAILED, bans ok, licenses ok, sources ok (step \"App (fmt, clippy, tests on the mock runtime, advisories)\" exited with code 1)",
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
];

fn dir_of(name: &str) -> PathBuf {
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
    verdict::landing_verdict_with(&mut client(&mut f), s.workflow, &sha, s.asking, true, &mut |_, _| touched.read()).0
}

fn verdict_of(s: &Shape, scope: bool, touched: Touch) -> verdict::Verdict {
    let sha = run_json(s.name, s.run)["head_sha"].as_str().unwrap().to_string();
    let mut f = serve(s.name);
    verdict::verdict_with_touched_for(
        &mut client(&mut f),
        s.workflow,
        &sha,
        s.asking,
        scope,
        false,
        &mut |_| Vec::new(),
        &mut |_, _| touched.read(),
    )
}

#[test]
fn every_shape_is_answered_as_written_down() {
    assert!(!SHAPES.is_empty(), "the replay suite holds no shape");
    let mut wrong = Vec::new();
    for s in SHAPES {
        let (a, b) = (verdict_of(s, true, s.touched), verdict_of(s, false, s.touched));
        if !matches(&a, &s.on_scope) {
            wrong.push(format!("{}: on the scope {a:?}, wanted {:?} ({})", s.name, s.on_scope, s.why));
        }
        if !matches(&b, &s.on_line) {
            wrong.push(format!("{}: on the old line {b:?}, wanted {:?} ({})", s.name, s.on_line, s.why));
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
                true,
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
            let run = run_json(s.name, s.run);
            let branch = run["head_branch"].as_str().unwrap().strip_prefix("trial/").unwrap().to_string();
            let commit = std::fs::read(dir_of(s.name).join(format!("commit-{}.json", run["head_sha"].as_str().unwrap()))).unwrap();
            let commit: Value = serde_json::from_slice(&commit).unwrap();
            let member = commit["parents"][1]["sha"].as_str().unwrap().to_string();
            let mut f = serve(s.name);
            let needs: Vec<String> = TRIAL_NEEDS
                .iter()
                .find(|(n, _)| *n == s.name)
                .map(|(_, a)| a.iter().map(|a| a.to_string()).collect())
                .unwrap_or_default();
            let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            let got = verdict::trial_with_own_workflows(
                &mut client(&mut f),
                s.workflow,
                &branch,
                &member,
                &needs,
                None,
                &|app| verdict::own_workflow(&root, app),
                &mut |_, _| s.touched.read(),
            );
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

/// Decision 405: the trial of a branch that reaches only Debrief, whose CI is its own workflow, on the real runs of
/// `trial-own-workflow-debrief` with no `ci.yml` trial of the head made (`merge ready-check` dispatches only `debrief.yml` for it).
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
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    verdict::trial_with_own_workflows(
        &mut client(&mut f),
        "ci.yml",
        &branch,
        &member,
        &["debrief".to_string()],
        None,
        &|app| verdict::own_workflow(&root, app),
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
/// (decision 405); the wire state stays `running`, so `merge ready-check` says `waiting: trial 10258`.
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
        .chain(INFRA_SHAPES.iter().map(|s| s.name.to_string()))
        .chain(std::iter::once(NIGHTLY_HOLD_SHAPE.to_string()))
        .chain(std::iter::once(TRACE_SHAPE.to_string()))
        .collect();
    named.sort();
    named.dedup();
    assert_eq!(
        folders, named,
        "a recording with no row in SHAPES is never replayed; a row with no recording replays nothing"
    );
}

/// A recorded failed run whose failed jobs are all one infra fault of Gitea's own storage or state (ER-21, 2026-12-15 to 16): `ci rule54`
/// reads the run, names each failed job's fault, and reruns it once, never counting it as a pass.
struct InfraShape {
    /// The folder below `tests/fixtures/runs`.
    name: &'static str,
    /// The run.
    run: u64,
    /// The jobs the reader lists as failed (their names start with this) and what each one's fault reads.
    failed: &'static [(&'static str, &'static str)],
    /// Why: one line.
    why: &'static str,
}

/// The infra shapes. Add one when a new fault of the server is recognised in `ci_runs::infra`.
const INFRA_SHAPES: &[InfraShape] = &[
    InfraShape {
        name: "runner-lost",
        run: 10237,
        failed: &[("app spotter (windows-latest)", "infra: runner runner-3 lost")],
        why: "positive evidence (decisions 393 and 503): the log stops inside the test step with no failure line and `runners.json` lists the job's runner offline; with the runner online, unlisted or unreadable the same log is real (`a_cut_log_on_an_online_or_unknown_runner_is_real_never_rerun`)",
    },
    InfraShape {
        name: "teardown-stall",
        run: 9837,
        failed: &[("ui (", "real")],
        why: "decision 503 (revising 289 and 438): every step passed and the log ends at the container clean-up, but nothing in it is positive evidence of a server fault (the runner is not listed offline, no artifact-service error, the job started), so it stays real and is never rerun",
    },
    InfraShape {
        name: "gitea-state-log-succeeded",
        run: 10149,
        failed: &[("crate (ubuntu-latest, 1/3)", "real")],
        why: "decision 503: the log ran clean to `Job succeeded` and Gitea closed steps as failed minutes later; no positive evidence for the rule, so rule 54 does not rerun it (the verdict readers still prove it green from a result record, decision 388)",
    },
    InfraShape {
        name: "gitea-state-no-log",
        run: 10144,
        failed: &[("app dyno (ubuntu-latest, e2e-1)", "infra: the job never started")],
        why: "positive evidence (decision 503): no log and every step took no time, the job never started; rerun as the run's failed jobs",
    },
    InfraShape {
        name: "infra-storage-createartifact",
        run: 10398,
        failed: &[
            ("rust tests", "infra: the artifact service failed"),
            ("end-to-end (shard 3/4)", "real"),
        ],
        why: "debrief rule 54 on train bq (2026-12-15, NAS disk rebuild): `rust tests` passed its tests and failed only at `Test report (JUnit)`, whose action's CreateArtifact timed out five times (a step not named like an upload); beside it the e2e shard failed for real (the live-tail FLAKY), which no rerun of the storage fault explains",
    },
    InfraShape {
        name: "infra-exit-beside-upload-timeout",
        run: 10398,
        failed: &[("rust tests", "real")],
        why: "SYNTHETIC (review of feat/infra-server-family, P1-1; no recorded run has it): run 10398's `rust tests` log and steps with the runner's own exit line of a failed `Tests (workspace)` step added at 14:22:49 (a real `run:` step failure writes only `##[error]Process completed with exit code 1.`, no `Failure - Main` line) beside the real `Test report (JUnit)` CreateArtifact failure. The exit line belongs to the job's own step, so the job is real and no rerun is made",
    },
    InfraShape {
        name: "infra-matrix-outputs",
        run: 10400,
        failed: &[("app ${{ matrix.app }}", "infra: the plan's outputs are missing")],
        why: "pitwall-release's gates on train bq: the plan job succeeded at 15:14:19Z and the matrix job `app ${{ matrix.app }} (...)` failed at the same second with no runner, no step, no log and an epoch start (Gitea expanded the deferred matrix from outputs that were not all stored yet); `gates`, the caller, fails with it and is not a job of its own",
    },
];

/// Decisions 388 and 503: the verdict readers and rule 54 on the recorded shapes of Gitea's state against its log. Run 10149 (a log that ran
/// clean to `Job succeeded`) is real for rule 54, which asks for positive evidence, and the verdict reader proves it green from the job's own
/// result record (decision 172). Run 10144 (no log, nothing ran) never started: rule 54 reruns the failed jobs, and the verdict reader
/// reports the same job as not measured, never a pass, with a rerun as its next step.
#[test]
fn the_verdict_readers_and_rule_54_agree_on_each_recorded_state_mismatch() {
    use super::job_record::{Lost, lost_report};
    for (name, run, never_started) in [("gitea-state-log-succeeded", 10149u64, false), ("gitea-state-no-log", 10144, true)] {
        let mut f = serve(name);
        let read = super::rule54::read_run(&mut client(&mut f), run).unwrap();
        assert_eq!(read.failed.len(), 1, "{name}: {:?}", read.failed);
        let fault = read.failed[0].fault.to_string();
        assert_eq!(fault.starts_with("infra:"), never_started, "{name}: {fault}");
        let (info, job, log) = {
            let mut c = client(&mut f);
            let info = c.run(run).unwrap().unwrap();
            let job = c
                .timed_jobs(run)
                .unwrap()
                .unwrap()
                .into_iter()
                .find(|j| j.id == read.failed[0].id)
                .unwrap();
            let log = c.log(job.id).unwrap();
            (info, job, log)
        };
        let l = lost_report(&mut client(&mut f), &info, info.run_attempt.max(1), &job, log.as_deref());
        match (&l, never_started) {
            (Some(Lost::NotMeasured(w)), true) => assert!(w.contains("rerun"), "{name}: {w}"),
            (Some(Lost::Proven(note)), false) => assert!(note.contains("report lost"), "{name}: {note}"),
            other => panic!("{name}: {other:?}"),
        }
    }
}

#[test]
fn a_recorded_run_that_failed_for_the_servers_own_fault_names_it_infra_and_nothing_else() {
    for shape in INFRA_SHAPES {
        let mut f = serve(shape.name);
        let read = super::rule54::read_run(&mut client(&mut f), shape.run).unwrap();
        let got: Vec<(String, String)> = read.failed.iter().map(|j| (j.name.clone(), j.fault.to_string())).collect();
        assert_eq!(got.len(), shape.failed.len(), "{}: {got:?} ({})", shape.name, shape.why);
        for ((name, fault), (want_name, want_fault)) in got.iter().zip(shape.failed) {
            assert!(
                name.starts_with(want_name),
                "{}: {name:?} is not {want_name:?}: {}",
                shape.name,
                shape.why
            );
            assert!(
                fault.starts_with(want_fault),
                "{}: {name:?} reads {fault:?}: {}",
                shape.name,
                shape.why
            );
        }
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
        &mut has_rule,
        &mut |_| Ok(std::collections::BTreeMap::new()),
        &mut |_| Ok(false),
    ) {
        Hold::Held { run, jobs, .. } => assert_eq!((run, jobs.len()), (10023, NIGHTLY_RED.len())),
        other => panic!("{other:?}"),
    }
    let all: std::collections::BTreeMap<String, nightly_hold::Ack> =
        n.red.iter().map(|j| (j.job.clone(), nightly_hold::Ack::branch("fix/x"))).collect();
    assert!(matches!(
        nightly_hold::judge(Ok(Some(n.clone())), &mut has_rule, &mut |_| Ok(all.clone()), &mut |_| Ok(false)),
        Hold::Clear(_)
    ));
    // The fix items: one per red job, filed once.
    let text = nightly_hold::add_to_lessons("# Lessons\n", &n).unwrap();
    for (job, _) in NIGHTLY_RED {
        assert!(text.contains(&format!("`{job}` (nightly run 10023):")), "{text}");
    }
    assert_eq!(nightly_hold::add_to_lessons(&text, &n), None);
}

/// The red jobs of run 10023 and the first error the reader gives each (its failing step's own line), written down from the run's jobs and
/// logs: the escape monitor's token lacked a scope (403), a macOS paddock-dev test failed, WebKit's reference checks ended with exit 1
/// after 437 passed, and `cargo deny` failed on an advisory in two jobs.
const NIGHTLY_RED: &[(&str, &str)] = &[
    (
        "escapes (did a plan drop a target that fails tonight?)",
        "error: the nightly runs could not be read (curl exited with exit status: 22: curl: (22) The requested URL returned error: 403 {\"message\":\"token does not have at (step \"Escape monitor\" exited with code 7)",
    ),
    (
        "paddock-dev (macos-latest)",
        "error: test run failed (step \"Tests\" exited with code 100)",
    ),
    (
        "reference apps in WebKit (Linux)",
        "437 passed (32.1m) (step \"Reference app checks in WebKit\" exited with code 1)",
    ),
    (
        "crates (fmt, workspace hack, unused deps, coverage, deny)",
        "command failed (exit 1): cargo deny check ${GITHUB_WORKSPACE:+$(\"${PADDOCK_DEV:-$GITHUB_WORKSPACE/dev}\" ci deny-flags)} (in crates) Next step: run `cargo deny c",
    ),
    (
        "quick checks (C99, audit, heavy tool)",
        "advisories FAILED, bans ok, licenses ok, sources ok (step \"heavy tool, deny\" exited with code 1)",
    ),
];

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

#[test]
fn a_recorded_plan_record_artifact_is_read_back_through_the_store() {
    use crate::escape::{Load, Store};
    use crate::escape_ci::artifact::{ARTIFACT_NAME, ArtifactStore};
    for a in ARTIFACT_SHAPES {
        let head = run_json(a.name, a.run)["head_sha"].as_str().unwrap().to_string();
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
        // The store reads the real zip back to the record of that commit.
        let store = ArtifactStore::new(client(&mut f));
        match store.get(&head) {
            Load::Ok(r) => {
                assert_eq!(r.commit, head, "{}", a.name);
                assert!(!r.selected.is_empty() && !r.reach.is_empty(), "{}: a record of a real plan", a.name);
            }
            other => panic!("{}: {other:?}", a.name),
        }
        // Control: a commit the server has no run for is Missing, never a record.
        assert_eq!(store.get(&"0".repeat(40)), Load::Missing, "{}", a.name);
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
    let lines = fix_items::lines("ci.yml", 9168, &items);
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(
        lines[0].starts_with("- ci.yml: run 9168, job crate (windows-latest) (id 51509): paddock-proc usage::tests::the_os_source_lists"),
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
        true,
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

/// Review of feat/infra-server-family (P2-8): the one rule of `ci_runs::infra` over EVERY failed job of EVERY recorded run, so a change of
/// the rule that turns a real red into `infra: server` (a rerun that hides a failure) is a red test here, and so is a recording hidden from
/// the sweep. `(folder, run, job, fault)`: the fault reads `real` or starts with `infra:`. A folder with no row here either holds no failed
/// job or is not swept (the test says which).
const CLASSIFIED: &[(&str, u64, &str, &str)] = &[
    ("failed-only-round", 9146, "paddock-dev (windows-latest)", "real"),
    ("first-error-cargo-deny", 9969, "gates (version, icons, ui, app)", "real"),
    ("first-error-compile-error", 9846, "app pitcrew (windows-latest)", "real"),
    ("flaky-ci-header-reach", 9503, "crate (windows-latest)", "real"),
    ("flaky-noncargo-reach", 9329, "crate (windows-latest)", "real"),
    ("gitea-state-log-succeeded", 10149, "crate (ubuntu-latest, 1/3)", "real"),
    (
        "gitea-state-no-log",
        10144,
        "app dyno (ubuntu-latest, e2e-1)",
        "infra: the job never started",
    ),
    ("infra-exit-beside-upload-timeout", 10398, "rust tests", "real"),
    (
        "infra-matrix-outputs",
        10400,
        "app ${{ matrix.app }} (${{ matrix.os }}${{ matrix.e2e_leg != '' && format(', {0}', matrix.e2e_leg) || '' }})",
        "infra: the plan's outputs are missing",
    ),
    (
        "infra-storage-createartifact",
        10398,
        "rust tests",
        "infra: the artifact service failed",
    ),
    ("infra-storage-createartifact", 10398, "end-to-end (shard 3/4)", "real"),
    (
        "lost-log-quick-failed",
        9502,
        "quick checks (C99, audit, heavy tool)",
        "infra: the job never started",
    ),
    (
        "lost-log-record-all-passed",
        9502,
        "quick checks (C99, audit, heavy tool)",
        "infra: the job never started",
    ),
    (
        "lost-log-record-step-failed",
        9502,
        "quick checks (C99, audit, heavy tool)",
        "infra: the job never started",
    ),
    (
        "lost-report-ui-failed",
        9501,
        "ui (tokens, contrast, components, entry points, publish dry run, ESLint preset, icons)",
        "real",
    ),
    ("lost-report-ui-failed", 9501, "paddock-dev (windows-latest)", "real"),
    ("nightly", 9103, "installers verdict (the nightly built them, or it fails)", "real"),
    ("nightly", 9103, "reference apps in WebKit (Linux)", "real"),
    ("nightly", 9103, "app dyno (macos-latest)", "real"),
    ("nightly", 9103, "bundle (macos-latest)", "real"),
    (
        "nightly-red-scheduled",
        10023,
        "escapes (did a plan drop a target that fails tonight?)",
        "real",
    ),
    ("nightly-red-scheduled", 10023, "paddock-dev (macos-latest)", "real"),
    ("nightly-red-scheduled", 10023, "reference apps in WebKit (Linux)", "real"),
    (
        "nightly-red-scheduled",
        10023,
        "crates (fmt, workspace hack, unused deps, coverage, deny)",
        "real",
    ),
    ("nightly-red-scheduled", 10023, "quick checks (C99, audit, heavy tool)", "real"),
    ("red-one-flaky", 9168, "crate (windows-latest)", "real"),
    ("runner-lost", 10237, "app spotter (windows-latest)", "infra: runner runner-3 lost"),
    (
        "runner-lost-disk-access",
        10366,
        "real-app smoke (macos-latest)",
        "infra: runner lost disk access",
    ),
    ("teardown-stall", 9795, "paddock-dev (ubuntu-latest, 2/3)", "real"),
    ("teardown-stall", 9795, "paddock-dev (windows-latest)", "real"),
    (
        "teardown-stall",
        9837,
        "ui (tokens, contrast, components, entry points, publish dry run, ESLint preset, icons)",
        "real",
    ),
    ("trial-flaky-dyno-windows", 10218, "app dyno (windows-latest)", "real"),
    ("trial-flaky-spotter-render", 10216, "app spotter (windows-latest)", "real"),
    ("trial-playwright-flaky-e2e", 10212, "paddock-dev (windows-latest)", "real"),
    ("trial-playwright-flaky-e2e", 10212, "app dyno (ubuntu-latest, e2e-1)", "real"),
];

fn classified_failed_jobs() -> Vec<(String, u64, String, String)> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/runs");
    let mut folders: Vec<String> = std::fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    folders.sort();
    let mut out = Vec::new();
    for folder in folders {
        let mut runs: Vec<u64> = std::fs::read_dir(root.join(&folder))
            .unwrap()
            .filter_map(|e| {
                let n = e.ok()?.file_name().into_string().ok()?;
                n.strip_prefix("run-")?.strip_suffix(".json")?.parse().ok()
            })
            .collect();
        runs.sort();
        for run in runs {
            if !root.join(&folder).join(format!("jobs-{run}.json")).is_file() {
                continue;
            }
            let mut f = serve(&folder);
            let mut c = client(&mut f);
            let mut classifier = super::infra::Classifier::default();
            let Ok(Some(jobs)) = c.timed_jobs(run) else { continue };
            // per-item: one log per failed job of a recording (a test over fixtures, no server)
            for j in jobs
                .iter()
                .filter(|j| j.outcome == crate::job_outcome::JobOutcome::Failed && !j.is_caller())
            {
                let log = c.log(j.id).unwrap();
                let fault = classifier.classify(&mut c, j, log.as_deref()).to_string();
                let kind = fault.split(" (").next().unwrap_or_default().to_string();
                out.push((folder.clone(), run, j.name.clone(), kind));
            }
        }
    }
    out
}

#[test]
fn every_failed_job_of_every_recorded_run_is_classified_as_written_down() {
    let got = classified_failed_jobs();
    let want: Vec<(String, u64, String, String)> = CLASSIFIED
        .iter()
        .map(|(a, b, c, d)| (a.to_string(), *b, c.to_string(), d.to_string()))
        .collect();
    assert_eq!(
        got, want,
        "a failed job of a recording with no row, a row with no job, or a changed fault"
    );
}

/// The control (ER-33): the sweep sees the real reds. At least one recorded failed job reads `real` and at least one `infra:`, so a sweep
/// that found nothing (a folder layout change) cannot pass, and hiding a recording changes the sweep and fails the test above.
#[test]
fn the_sweep_over_the_recordings_sees_real_reds_and_infra_faults() {
    let got = classified_failed_jobs();
    assert!(got.iter().any(|g| g.3 == "real"), "no real red swept: {got:?}");
    assert!(got.iter().any(|g| g.3.starts_with("infra:")), "no infra fault swept");
    for known in [
        "runner-lost",
        "infra-storage-createartifact",
        "infra-exit-beside-upload-timeout",
        "teardown-stall",
    ] {
        assert!(got.iter().any(|g| g.0 == known), "{known} is not swept");
    }
}
