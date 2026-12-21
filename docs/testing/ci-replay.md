# CI reader replay suite

Real runs of the Gitea server, replayed through the readers that decide a landing (user decision 96, 2026-11-26).

**The class.** Defects in the CI verdict, reuse and fix-items readers showed up only at a train's landing: the expected map of run
9167, the 200-commit walk of run 9150, the first-parent line of run 9056. A narrowed trial never exercises those readers, and a unit
test feeds them invented runs. A replay feeds them what the server really answered.

## What is there

- `./dev ci record-fixture <run>... --name <shape>` records finished runs into `tools/paddock-dev/tests/fixtures/runs/<shape>/`: each
  run (`run-<id>.json`), its jobs (`jobs-<id>.json`, first page), the trimmed log of every job that ran (`log-<job>.txt`: the plan job's
  `plan scope:` and `plan verdict:` lines, the nextest and Playwright result lines), each earlier attempt of a rerun
  (`attempt-<run>-<n>.json`; the log of each failed job of an attempt too, which the verdict reads to tell a lost report from a failure, user decision 137), the parents of a trial's merge commit (`commit-<sha>.json`) and the list (`runs-1.json`). Names, e-mail
  addresses, avatars, runner names and home folders are replaced on capture (conformance C110). It is read-only on the server and needs
  `GITEA_TOKEN`. `--out <dir>` records elsewhere.
- `tools/paddock-dev/src/ci_runs/replay.rs` serves a shape as the server (`testutil::Fake`) and asks each reader: the verdict on the
  declared scope and on the old `plan verdict:` line, the landing verdict, the reuse decision of a push, the trial verdict of a member,
  and the fix items (`fix_items::lines`, `add_to_lessons`). The `SHAPES` table holds the answer of each, with a one-line reason.
- A job's own result record (user decision 172, `ci_runs/job_record.rs`) is a run artifact named `job-record-<job>-a<attempt>`. A shape
  that holds one has `artifacts-<run>.json` listing it and `artifact-<id>.zip.hex` (the zip with `record.json`); the replay serves each
  listed name, so the readers find the record the way they find it on the server. The synthetic shapes below are the 9502 recording with
  a record added: `record-fixture` records what the server answered, and no run of the server has uploaded a record yet.
- The recorder also keeps a run's artifacts when it has any (2026-11-27, the plan record's `plan-record` artifact): `artifacts-<run>.json` (the
  list as the API answers it), `artifact-<id>.redirect.txt` (where the download redirects, signature dropped) and `artifact-<id>.zip.hex`
  (the zip, as hex so a recording stays text). `ARTIFACT_SHAPES` in `replay.rs` replays them through `ci_runs::artifact::ArtifactStore`.
- `gate-rows-passed` (remote gate rows, run 10466): a passing gate job; the recorder keeps failed jobs' logs only, so `log-73893.txt` holds the one `gate-row-verdict` line captured by hand from the server. `replay.rs` reads it with the dispatch id; `pre_push::remote_phase` replays it through the driver and `settle`.
- `e2e-trace-artifact` (user decision 389, `ci_runs/trace.rs`, `./dev ci trace`) is the artifact list in Gitea's own shape for a run whose browser legs kept their results (`<app>-<leg>-results-<n>`, one expired) with invented zips: no run of the server has such an artifact in the retention window, so it was assembled from `plan-record-artifact`'s recorded list. Re-record it with `record-fixture` from the first run that has one (a failed browser leg) and keep the test titles.
- `FIRST_ERROR_SHAPES` in `replay.rs` replays a failed run through `rule54::read_run` and asserts the one-line first error of its failed job, which comes from the failed step's own part of the log (`ci_runs/step_log.rs`: the step list's times cut the log; the recorder keeps the line before a runner exit line for it).
- What a replay cannot hold is git. A shape declares what the change touched (`Touch`) and the first-parent line the reuse reader walks;
  the table says which.

## Add or update a shape

A reader change adds or updates a replay shape (AGENTS.md, "Testing and quality gates").

1. Pick the real run whose shape the change is about (a green, a red, a reused, a rerun, a nightly, a trial). Include the runs it
   depends on: a push that reuses needs the landing run it reuses and main's base run, and the run that base itself reused.
2. Record it: `./dev ci record-fixture 9170 9171 --name push-reused`. A name is lower-case words joined by `-`.
3. Add a `Shape` row to `SHAPES` in `replay.rs`: the workflow, the run asked, the asking run (a push), the `Touch`, the answer of each
   reader and one line of why. Run it once, read what the reader answers, and write down the answer you expect for that reason, not
   the one it printed. A wrong row is a finding, not something to loosen.
4. When a reader changes an answer, update the rows it flips in the same change and say why in the commit body. A shape the change
   does not flip stays as it is: that is what the suite is for.
5. `every_recorded_folder_has_a_shape_and_every_shape_a_folder` fails for a recording with no row.

Rows reflect the reader of their commit. Since job-model WP-2 (ADR 0123, main 696f472f4) the readers know scope line v3 and a v2 line is
never reused (D2): the v2 shapes say "not measured", expected and not a fault. Run 9167 has a v3 line from before the planner fix (its
expected map lists the e2e legs a train skips), so the reader refuses it as "declared scope not run"; run 9180 is the fixed shape.

## Shapes

| Shape | Runs | Is | Answers |
|---|---|---|---|
| `green-train` | 9170 | a train's landing run, v2 | not measured (D2) |
| `green-refused-by-old-reader` | 9167 | a green run, v3 line before the planner fix | red: declared e2e legs skipped |
| `red-one-flaky` | 9168 | red with one FLAKY test, v2 | not measured (D2); its log still grades as a fix item |
| `branch-landing` | 10791, 10800 | a branch landed without a train: its full dispatch on the branch ref, then the push to main (user decision 758) | green 10791; the push reuses it |
| `push-reused` | 9073, 9074, 9170, 9171 | a push over a v2 run | not reused (D2) |
| `failed-only-round` | 9146, 9147 | a failed round and its green rerun, v2 | not measured (D2) |
| `nightly` | 9103 | a scheduled nightly, red, v2; it declares ci.yml's scope | not measured (D2) |
| `member-trial` | 9163 | a member's trial, v2 | not measured (D2) |
| `green-full-v3` | 9180 | a full green train run, v3, clean shadow | green |
| `green-test-cache-not-held` | 9180 + a step | SYNTHETIC (user decision 287): run 9180 with a `Test cache not held (record)` step added to `crate (macos-latest)`, the step the workflow runs when a test-cache step wrote `held=false`; no recorded run has one yet | landing and scope green: the tests ran, so the grade is unchanged; one `::notice::` names the job (`a_green_run_whose_test_cache_was_not_held_...`) |
| `push-reused-v3` | 9180, 9181 | the push over it | skip, reusing 9180 |
| `member-trial-v3` | 9179 | a member's trial, v3, narrowed | green: its own scope line ran |
| `member-trial-prebuild` | 9484 | a member's trial whose run has the optional `dev-tool-prebuild` job, v3 | trial green: the job is no part of the scope line |
| `lost-report-rerun` | 9388 | train ad: the `ui` job's first attempt failed with every step success (the runner's report was lost), rerun, the run ended success | landing green with one `report lost` notice (decision 137); the full-run bases say landing run, as before |
| `checkout-lost-server` | 11269 | train run, in place rerun: the `ui` job's first attempt failed in `actions/checkout` (git's lazy blob fetch lost the server, no step of ours ran); the passed rerun settles it, a red test with the same text does not (`infra::rerun_accepts`) | landing green (held) for the real recording; red `after a rerun of failed jobs` when the failed step is a test step |
| `failing-step-rerun` | 9280 | a trial whose `crates` job was marked failed on attempt 1: its log ran clean to `Job succeeded`, and the server closed two steps (`Orphan guardian as a user`, `Dependency policy`) as failure six minutes later; rerun green | trial green: Gitea's state disagrees with the log (user decision 388 (2026-12-12) over 137, which had called it red), and the rerun in which that job passed decides, with one notice; no full run |
| `plan-record-artifact` | 9272 | a trial's plan job whose v4 upload `plan-record` the REST API lists; the zip download answers 302 to `/zip/raw` | read back to the run's record (`ARTIFACT_SHAPES`) |
| `flaky-noncargo-reach` | 9329 | train aa before its fix: a FLAKY paddock-throttle test while ci.yml's plan job and upload steps made the plan reach crates | landing green with one fix item (`FixItems`, nothing touched); the FLAKY grade on the planner's `packageGraded` reach is the test `a_flaky_test_on_train_aas_real_plan...`; the recorded plan is `plan-9329.json` |
| `flaky-ci-header-reach` | 9503 | train al: two FLAKY paddock-proc tests while ci.yml's header (a new env var) and a new job made the plan reach crates, and no file of paddock-proc changed | landing green with fix items (`FixItems`, nothing touched); the grade on the planner's `packageGraded` reach (user decision 173: CI plumbing is graded by package) is the test `a_flaky_test_on_train_als_real_plan...`; the recorded plan is `plan-9503.json`, made by `paddock-dev plan --root <checkout of dd33bb3b0> 09dd868dd dd33bb3b0` |
| `flaky-ci-header-reach` + a synthetic plan | 9503's log, a plan made up in the planner's shape for a change to one crate's test files only | SYNTHETIC plan (no recorded run has one: a commit that changes a crate's tests changes its code too), real log: `crates: true`, `packages: {}`, `cargoOnly: []`, the crate in `gradePackages` and in `graph.crates.targetPackages` (the shape `plan_graph::tests::a_test_only_change_names_its_package_in_the_graph_record` asserts) | the FLAKY paddock-proc tests block (the crate's tests changed), also on an older recording without `gradePackages`; the control with the change in another crate is a fix item (`a_flaky_test_in_the_crate_whose_tests_changed_blocks_on_a_test_only_plan_synthetic`); `the_grade_reads_every_recorded_plans_packages_as_it_did_before_the_accessor` pins the older-recording read of `plan-9329.json` and `plan-9503.json` |
| `lost-report-ui-failed` | 9501 | train al: the `ui` job had all 18 steps success and a log that ran to its clean-up, yet it was marked failed (the runner's report was lost); `paddock-dev (windows-latest)` failed for real (Tests). Recorded before any record was uploaded | red: the Windows failure is real; the `ui` job alone would be not measured (no record), asserted by the unit tests |
| `lost-log-quick-failed` | 9502 | train al: `quick checks` ended with every step failed in one second and the server had no log (`unable to open task logs`); every other job passed. Recorded before any record was uploaded | not measured: a failed job with no log and no record proves nothing (ER-33) |
| `lost-log-record-all-passed` | 9502 + a record | the same run with the job's result record: `quick checks`, run 9502, attempt 1, status success | landing green: a proven lost report, one `report lost` notice (decision 172) |
| `lost-log-record-step-failed` | 9502 + a record | the same run with a record whose status and step `audit` are failure | red: the record shows a failing step |
| `cut-log-success` | 9510 | train am: `crate (ubuntu-latest, 2/3)` marked success with a log cut at test 659 of 2691 (no nextest summary); recorded before any record existed | not measured, on the scope and for a landing (`landing-held` says not held): a cut log is complete only when the job's own record shows it finished (decision 172, ER-49) |
| `job-record-artifacts` | 9516 | the trial of this change (`ARTIFACT_SHAPES`): 18 `job-record-<job>-a1` artifacts next to `plan-record`, uploaded by the v4 fork; the steps context lists every step by number | read back by job name and attempt, every record green (`the_job_records_a_real_run_uploaded_are_read_back...`) |
| `job-record-cut-log` | 10523, 10524 | train bw's full run (job 74443's log stops at test 1411 of 1414, its result record shows it finished) and the push run 10524 over it | verdict, landing and `ci reuse` all green and skip: `reuse` reads the job through `job_record::finished` like the others (user decision 550) |
| `inactive-app-push-plan-only` | 9548 | debrief.yml on a push to main while Debrief was inactive (decision 193): Gitea says success, only the `plan` job ran, the scope line declares `ran` as nothing | verdict, old line and landing: red "only partial", never green; a positive control asserts the recording is a green-marked plan-only run; the flake history (`flakes::collect`) leaves it out of its run count with one job list (decision 198) |
| `inactive-app-schedule-plan-only` | 9525 | the daily scheduled debrief.yml of the same kind (the run the weekly schedule replaces) | the same answers, and the flake history's |
| `teardown-stall` | 9795, 9837 | two trials in which d-gtr9's act_runner stalled in a job's teardown (user decision 289): every step passed or was skipped, the log ends at `Cleaning up container for job`, the job was closed as failed minutes later; 9795 also has a real Windows test failure | `ci_runs::infra` calls the stalled job infra (rule54 reruns 9837's red once, never 9795's, which has a real failure; triage shows one INFRA row for 9837); trial: 9837 green (its job record proves a lost report), 9795 red |
| `runner-lost-disk-access` | 10366 | Debrief's rule 54 run on a throwaway ref whose `real-app smoke (macos-latest)` job failed at job start (user decision 421): the macOS runner had lost its disk access, so `job-isolation` could not read `kept-folders.txt` and act could not write `outputcmd.txt` (`Operation not permitted` under the runner's work root). The reader keys on an error line with EPERM about a file in act's own job folder (`<work root>/<job>/act/workflow/`), so the work root is read from the log, not from where the disk is mounted (ER-62). | the verdict readers: red (`infra: runner lost disk access`) on the scope, the old line and the landing. `ci rule54` reads the failed job as infra and reruns that job alone once (the one rerun path of decisions 388 and 393) |
| `runner-lost` | 10237 | a train's full run whose `app spotter (windows-latest)` job lost its runner mid-run (user decision 393): the log stops inside the test step with no end line, every later step is `failure`, no result record was uploaded. `runners.json` in the folder is the fake runners API (`GET /api/v1/admin/actions/runners`, names invented): it lists the runner offline, so the readers say `infra: runner <name> lost` (red) and `ci rule54` reruns the job once; without the file the same run is not measured. | the verdict readers: red (`infra: runner runner-3 lost`) on the scope and the landing; without `runners.json` not measured. `ci rule54` reads the failed job as infra and reruns it once |
| `gitea-state-log-succeeded` | 10149 | train bk's landing run: `crate (ubuntu-latest, 1/3)` ran every step and its log ends `Job succeeded`, yet the server closed the running step and three after it as failure 8.5 minutes later (user decision 388) | `ci_runs::infra` calls it infra ("infra: Gitea state disagrees with the log"; rule54 would rerun that job alone); its result record shows every step passed, so the landing reader counts it green (decision 172); the scope reader says only partial, a landing run |
| `gitea-state-no-log` | 10144 | a member's trial: `app dyno (ubuntu-latest, e2e-1)` marked failed with no log and every step "failed" in the same second, nothing ran, and no result record | not measured on every reader, naming the mismatch with one rerun of that job alone as the next step, never a pass; triage shows one INFRA row |
| `nightly-red-scheduled` | 10023 | the scheduled nightly of 2026-12-10 on main, red in five jobs (the escape monitor's token got a 403, a macOS paddock-dev test, WebKit's reference checks, `cargo deny` in two jobs) under the caller `everything` | `nightly_hold::latest` finds it as the newest scheduled nightly, one red job each with its failing step's first error and none for the caller; the hold holds until every job has a fix branch, and `fix-items --nightly` files five items once (`a_recorded_red_nightly_names_each_red_job_and_holds_the_landing`, user decision 359) |
| `first-error-cargo-deny` | 9969 | shell-demo-release (rule 54, 2026-12-09): `cargo deny` failed on the yanked serde 1.0.229 and printed no annotation; an earlier passing step had printed a negative control's `::error::svg-drift ... no-such-drawio` | the failed step's last output line and exit code, never the control (`FIRST_ERROR_SHAPES`, user decision 349) |
| `trial-flaky-dyno-windows` | 10218 | member m2's trial (decision 96, ER-12): four FLAKY dyno-platform tests on Windows, each failed once and passed its retry | the trial reader grades like the landing verdict: red when the plan reaches the code (`a job of the run failed (... a FLAKY test in touched code ...)`), green with fix items when it reaches nothing of dyno |
| `results-overwritten-flaky` | 10803 | the crate job ran nextest's `ci` profile five times in one workspace; each run wrote the same `junit.xml`, so the uploaded results held only the last run's 129 tests while the log names a FLAKY test of the first run (job 76051) | not measured on the scope and on landing (the results and the log disagree, ER-33); the old line says no full run. Fixed in ci.yml by `./dev ci test-results keep` between the runs |
| `trial-flaky-spotter-render` | 10216 | member m2's trial: one FLAKY spotter-render real_browser test on Windows | green with a fix item when the plan reaches nothing of spotter; not measured when what the plan reached cannot be read (ER-33) |
| `trial-playwright-flaky-e2e` | 10212 | member m2's trial: one dyno e2e Playwright test failed once and passed its retry (`1 flaky`) and one Windows paddock-dev test did too; the tool's own annotation reads `command failed (exit 1): ... npx playwright test` | green with fix items when the plan reaches neither test: the `command failed` annotation is a test runner like the shell action's `failed (exit N)` (one regex, `plan_since::failure_is_tests`), and the recording keeps the Playwright and vitest lines the readers use (`logfind::reads`) |
| `trial-plan-log-truncated` | 10253 | a green trial whose plan job's log the server kept only to the checkout step (7.8 KB) and whose plan record has no scope line | not measured: the scope line is read from the log, then from the plan record's artifact (`escape_ci::cmd::add_scope`); a run that has neither is never green (ER-33) |
| `trial-own-workflow-debrief` | 10255 + 10258 | a member needing debrief and six apps whose legs are ci.yml's: ci.yml trial 10255 has no debrief leg, debrief.yml trial 10258 of the same member is green | green: an app whose `workflow` in `apps/<app>/paddock.ci.json` is not ci.yml has its leg in that workflow's trial of the same member (`verdict::trial_with_own_workflows`) |
| `rule54-beside-train` | 10475 + 10478, 10479 | train bu's `ci.yml` run and the two release runs of its rule 54 throwaway, which waited for the train's last Windows job (ended 01:11:20Z; the first was created 01:11:32Z). Only the run list, runs and jobs are kept: the dispatcher reads no log or artifact | the runner reservation (`RESERVATION_SHAPE`, decision 509), the recording read as it stood at a moment by its own timestamps: the throwaway of the train's tip is dispatched beside `ci.yml` and the train beside its throwaway; another tip waits |
| `first-error-compile-error` | 9846 | pitcrew-release on train bb's throwaway ref: a Windows compile error in the app-gates step | the step's compiler line `error[E0433]: ...` (`FIRST_ERROR_SHAPES`) |
| `run-test-windows-green` | 10824 | the first live `./dev ci run-test` (user decision 753): one paddock-dev test, `--stress 3`, on the Windows runner | green, 3 of 3 passes, the `run-test-results` artifact listed; asked for 4 iterations it is not measured (`run_test::read`) |
| `run-test-new-windows-green` | 11241 | the first live `./dev ci run-test --new` (decision 832 of 2026-12-20): 11 new paddock-dev tests of this branch on the Windows runner, `--stress 1` | green; the artifact holds `junit.xml` and `nextest.log` (2 files); `read_ran` names all 11 tests, none with a `@stress-` suffix |
| `run-test-browser-green` | 11104 | the first live browser run of `./dev ci run-test`: one Dyno test (`e2e/flows.spec.ts:743`) in WebKit, 100 repeats, on the Linux runner | green, 100 of 100 passes, the `run-test-results` artifact listed; asked for 101 repeats it is not measured (`run_test::read`) |
| `run-test-counts-11224` | 11224 | a `--stress 20` run of 10 paddock-dev tests on the Linux runner (padded counters `[ 1/20]`; an earlier reader counted 11 of 20) | green; 20 passed, 0 not run for each of the 10 tests, counted from `junit.xml`, with no difference from the log (`run_test::reconcile`) |
| `run-test-new-stress20` | 11407, 11406 | `ci run-test --new` at its default of 20: one new test, `x20`, on Linux and on Windows | green; the results file lists the one test 20 times under one name (no stress suffix) and the log counts 20 passes of it |

## Test result files (user decision 398, 2026-12-13)

A graded job uploads `results.jsonl` as the artifact `test-results-<job>-a<attempt>`: versioned JSON Lines (`v`, one object a line)
with one line per test result, per CI step result and per plan record, written from each runner's native report by
`./dev ci test-results write` (`ci_runs/results.rs` defines the schema once, `results_adapt.rs` holds the adapters). The verdict, trial,
landing and fix-item readers read a job's tests through `results::read_job`: the file for each tool that has lines in it, the log for a
tool that has none, and every log reading prints `read from log: ...` (ER-33). `record-fixture` records every artifact of a run, so a
recording of a run that has one carries it and the replay serves it by name. Until a real run carries one, the replays
`a_trial_whose_log_lost_its_playwright_lines_is_read_from_the_results_file` and `a_results_file_cut_before_its_end_line_is_not_measured`
(in `ci_runs/replay.rs`) derive it from run 10212 (`trial-playwright-flaky-e2e`): its dyno e2e log without the Playwright lines plus a
`results.jsonl` served beside it.
