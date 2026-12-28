# 0118. One record per CI job, written by one wrapper and read by one accessor

- Status: Accepted (user, 2026-11-24), simplified the same day to **one folder per run**: the goal is troubleshooting, all of a
  run's files in one place. Kept: the wrapper (`ci step`, `ci run`), the record format, the one accessor and its readers,
  `ci watch`, precise reruns, budgets, the per-OS test-cost check (WP-16), masking and the 90-day expiry; the run details (WP-6)
  and local runs (WP-11) kept by the user the same day. Dropped the same day (a
  personal tool, ER-37), each "can be added later from the same folders": notifications (D4), Grafana (D5), a published or local
  search index (D6), the per-run collect job and its SQLite file (D7), `ci history`, Parquet and DuckDB (D3). The step migration
  (WP-5) folds into ADR 0112's job migration (its WP-9 to WP-11). History: the first part (a structured test-results file per test
  job, read by one accessor by the green verdict, the fix items and the escape monitor) was approved on 2026-11-23 and widened the
  same day; the growth went back to the user (ER-37) as D1.
- Amendment 2026-12-22 (accepted 28 December 2026, decision 908): one launcher records every program, visibility first, files as job artifacts: [amendments/0118-visibility-first-2026-12-22.md](amendments/0118-visibility-first-2026-12-22.md).
- Landed on main 2026-12-16 (ADR 0096: an accepted text lands on main), copied unchanged from `local feat/test-results-artifact` at `143585d7b7ecf453dc51a314d6ceeb83fd2d3964` (ADR 0091 evidence head); the evidence heads below are those of the text's own date.
- Date: 2026-11-23
- Related: ER-11, ER-12, ER-15, ER-20, ER-22, ER-27, ER-33, ER-37, ER-41, ER-42, ER-46, ER-51; ADR 0112 (every job is a fixture,
  one log bundle per job; accepted, not built), ADR 0113 (a run's declared scope), ADR 0115 (cache reports), ADR 0117 §6, §8, WP-4
  and WP-9 (the one definition of green; the escape monitor and D12).
- Number: 0118. On 2026-11-23 the highest ADR on any `origin` branch was 0117 (`git ls-tree` of every remote branch's `docs/adr/`).
- Evidence heads (ADR 0091), read 2026-11-23 and again before the commit: `origin/main` = `d04af7b46`,
  `origin/train/2026-11-23-graph` = `64e01dd84` (this branch's base; re-read 2026-11-24 at `727810fe9`, whose new commits touch none of the files this branch changes), `origin/docs/adr-job-owns-processes` = `4a06ef26b`,
  `origin/docs/adr-repo-graph-model` = `fc2c85f71`.

## Context: the class

Three readers decide from a run's job logs what its tests did, each by scraping text:

| Reader | Code (on the base) | What it guesses from log text |
| --- | --- | --- |
| The one definition of green (ADR 0117 WP-4) | `tools/paddock-dev/src/ci_runs/green.rs`, `grade_failures`: `logfind::read(log)` | FLAKY against failed-both-tries, per job |
| Fix items | `ci_runs/fix_items.rs`, fed by `grade_failures` | the FLAKY test names |
| `ci reuse` (ER-49) | `ci_runs/reuse.rs`, `clean_of_flaky`: `logfind::read(&log)` | "no FLAKY test in a green run" |
| The escape monitor (ADR 0117 WP-9) | `escape/cmd.rs`, `failures_of`: whole jobs only (`target: "*"`) | nothing per test: a failed job is one whole-job failure |

The scraper (`ci_runs/logfind.rs`, `nextest_log.rs`) reads nextest's `FLAKY`/`TRY n FAIL` lines, Playwright's `N flaky` lists and
Vitest's `Test Files` line. It has to guess when a runner did not finish (`broken`), cannot see a test's file, and cannot give the
escape monitor a target. The runners already write the data as files: nextest's JUnit (`[profile.ci.junit]` is configured in
`crates/`, `tools/paddock-dev`, `tools/wiki` and every app's `.config/nextest.toml`), Playwright's and Vitest's JSON reporters.

A related defect, found while wiring the monitor: `nightly.yml` passed `--run "${{ github.run_number }}"`, but the API reads runs
by id. Checked through the API on 2026-11-23: run id 8675 is run number 1756, so the monitor read another run. Fixed here (the
nightly passes `github.run_id`), with a test that reads the workflow through `gates::yaml` (ER-42).

## Decision

### 1. One record per job (built: WP-1)

`tools/paddock-dev/src/job_record.rs`. Version 1, JSON, one file per job (`job-record.json`):

| Field | What | Written by |
| --- | --- | --- |
| `job`, `os` | `GITHUB_JOB`, `linux`/`macos`/`windows` from `RUNNER_OS` | the first writer |
| `steps[]` | each step and contract command: `name`, `command` (300 characters, as written), `exit`, `duration_ms`, `error` = cause and next step (ER-27) | `./dev ci step` and `./dev ci run` |
| `reports[]` | each runner report the job added: `runner`, `path`, `tests`, and `missing` (why it was not read) | the wrapper, around a test runner |
| `tests[]` | per test: `runner` (`nextest`, `playwright`, `vitest`), `target` (nextest binary id, Playwright project, Vitest workspace), `file`, `name`, `id` (the name as the runner's log line shows it), `os`, `result` (`passed`, `failed`, `flaky`, `skipped`), `attempts`, `duration_ms` | parsed from nextest JUnit, Playwright JSON, Vitest JSON |
| `caches` | ADR 0115's cache reports; `null` = not recorded | the cache-report step (WP-6) |
| `processes` | what ADR 0112's clean-up ended (pid, start, command, how); `null` = not recorded | ADR 0112's clean-up (WP-7) |

`null` is "not recorded", never "none" (ER-33). Every value of 6 characters or more of an environment variable whose name holds a
secret is masked as `***` in the whole record before it is written, through the one masker `ci_tool::mask` (test:
`every_secret_value_of_the_environment_is_masked_in_the_whole_record`, with its control). Which names hold a secret is one rule,
`paddock_env::secret::is_secret_name`: moved there from `paddock-log` (whose `is_secret_key` now calls it), so the log's
redaction and the record answer alike (ER-22). `paddock-env` is already a dependency of both and needs nothing new.

The parsers were written against real output, captured on 2026-11-23 from scratch projects (provenance in
`src/job_record/tests.rs`; nextest 0.9.152, Playwright 1.64.1, Vitest 5.0.5; paths, dates and ids normalised, ER-46). Two controls
show the file and the old scraper name the same FLAKY and failed tests on the same run (nextest and Playwright).

### 2. One wrapper (built: WP-1; the migration is WP-5)

- `./dev ci step [--name N] [--runner R] -- <cmd>` runs one plain step's command and appends its step; a test runner (named, or
  read from the line: `cargo nextest run`, `cargo llvm-cov nextest`, `playwright test`) also gets its report added. For nextest the
  stale JUnit file is removed first and the path comes from `cargo metadata`'s `target_directory` (cargo-llvm-cov: its
  `llvm-cov-target`), never a guessed `target/`; Playwright and Vitest get a fresh `PADDOCK_TEST_REPORTS_DIR`.
- `./dev ci run` (the contract executor) records each command as a step and wraps a runner line the same way, in a CI job only.
- `./dev ci record finish` names the artifact (`job-record-<job>-<12 hex>`), prints one summary line
  (`paddock job-record: {...}`: digest, counts, failed and flaky tests, failed steps; at most 100 tests, else `truncated`) and writes
  `name` and `path` to `$GITHUB_OUTPUT` for `actions/upload-artifact` v3 (the version our Gitea runs).
- ADR 0112 is the frame: its job action's prepare sets the record's folder in the job's one folder (ER-51), its clean-up writes
  `processes`, finishes the record and uploads it with the job's bundle. Until 0112's WP-4 lands, a small `job-record` action does
  the finish and the upload as the job's last `if: !cancelled()` step (WP-4 here). The record is one file of 0112's bundle, not a
  second artifact.

### 3. One accessor (built: WP-2)

`job_record::read`: a job's tests come from its record's artifact (checked against the line's SHA-256); without the artifact, from
the summary line when it is not truncated (said in the answer); a job that has the record step but no line, two lines, a record
that does not match its digest or does not parse, or a runner report the job could not read is **not measured** (ER-33). Only a job
without the step, a run from before this ADR, is read by the old scraper, and every answer that quotes it says "old reader". The
run's artifacts are listed once for all its jobs (ER-20; a test counts the calls). Wired into:

- `green::grade_failures` (the verdict, the landing queue, the base): a both-tries failure in the record is red even when the log
  text shows only FLAKY (test `a_job_with_a_test_results_file_is_graded_from_the_file_not_from_its_log_text`, with its control);
- the fix items: each carries its tries and where it was read, and the lessons entry says so;
- `ci reuse`: a FLAKY test in the record refuses the reuse even when the log text shows none;
- the escape monitor: per-test failures (`nextest:<binary>`, or for Playwright and Vitest the graph target of the test's file
  through the model's `tests` edge), a FLAKY test is no failure of the nightly, a job whose tests are not measured is not measured;
  the bisect runs `./dev ci record bisect` (one nextest test at a commit, in a detached worktree removed on every exit; Playwright
  and Vitest are not measured until the UI build can be bisected); every judged nightly's row is saved under
  `refs/paddock/escape-register/<run>` and pushed (the automatic append), and `register::load` counts file rows and ref rows, so
  the D12 gate (five consecutive clean nightlies, `REQUIRED = 5`) is unchanged.

Still on the log text, next (WP-3): `ci triage` and `plan --since-run` (precise reruns of the failed tests from the record).

### 4. Storage: one folder per run (WP-4, WP-8)

Run records are immutable per-job files in one folder per run, kept 90 days in RustFS (the bucket's expiry, oldest first), with
no database and no merge step.

- **Each job writes its own subfolder.** At its end each job uploads its `job-record.json`, its raw test reports (the nextest JUnit,
  the Playwright and Vitest JSON the record was made from) and its log to `ci-records/paddock-ci/runs/<workflow>/<run>/<job>-<attempt>/`,
  and the same files as the job's artifact. Only that job writes its subfolder, so nothing contends and nothing is merged. The
  endpoint is read as `setup-rust` reads sccache's (`PADDOCK_SCCACHE_S3_ENDPOINT`, `ci_setup_rust.rs`), the bucket and the
  write-only key from `PADDOCK_RECORDS_S3_*` (User setup); keys are never printed.
- **The log.** A step cannot read its own job's finished log. The job's raw output comes from ADR 0112's tee (its WP-14) into the
  job folder and is uploaded with the rest; until that lands, `./dev ci show` reads the job's log through the Actions API after
  the job ended (complete then) and saves it in the local copy of the folder, marked "from the API".
- **Two constraints**, both read in `docs/dev-setup.md` ("Shared build cache"): the `sccache-paddock` bucket has a 14-day expiry
  rule, so records have their own bucket, `ci-records`; and conformance C141 lets the sccache key reach only the `setup-rust` step
  and keeps every key out of the release workflows. So the records key is its own, write-only on `paddock-ci/runs/*`, passed to the
  record's upload step only; C141 is widened by name for that step; a release or tag run writes nothing to S3 (its files stay
  artifacts).
- **`./dev ci show <run>` (WP-9).** Downloads the run's folder (the S3 prefix, else the jobs' artifacts) into a local cache folder,
  `<dev-targets>/ci-runs/<run>/` (owner `./dev ci show`, a size cap of 5 GiB, oldest runs removed first; declared with the other
  folders in `docs/dev-setup.md`, ER-51), prints a one-screen summary (failed steps and tests, each with its cause and next step,
  ER-27) and leaves the files for `rg` or an agent.
- **`./dev ci flakes <test>` (WP-10).** Cross-run history read from the recent runs' records directly: the existing `ci flakes`
  (`ci_runs/flakes.rs`, today a log reader through `logfind`) moves to the accessor and takes a test name.
- **CI's readers** (the verdict, fix items, reuse, the escape monitor) read the JSON record through the one accessor, as built;
  they never need the S3 copy.

### 5. Run details, local runs, control and test cost (WP-3, WP-6, WP-11, WP-12, WP-16)

- **Run details (WP-6, accepted 2026-11-24).** The record holds the graph's selection reason for the job (the run's `plan scope:`
  line and the escape selection record of the commit), per-step CPU, memory and disk I/O and wall time (the watchdog's
  `paddock_proc` readings), the tool and image versions (rustc, node, nextest, Playwright, the CI image digest, the runner host and
  lane), and the outputs the job produced with their hashes and where they were stored.
- **Local runs (WP-11, accepted 2026-11-24).** The pre-push gate and agents' test runs write the same record format, marked
  `local`, into `<dev-targets>/ci-runs/local/<id>/`, so `./dev ci show` reads them like a CI run (never uploaded to S3).
- **Control (WP-12, WP-3).** `./dev ci watch`: a live view from the job records as their jobs write them (progress, ETA, watchdog state).
  Per-step time and process budgets as data, enforced by the wrapper; every cancel is a step with its reason. Precise reruns:
  `plan --since-run` reads the failed tests from the record.
- **Notifications and dashboards: dropped (user, 2026-11-24); can be added later from the same folders.** Alerts come from the
  coordinator session's push notifications.
- **Test cost per OS (WP-16).** From the recent records, every test on every OS whose duration is over 50 % of its time cap (nextest
  `slow-timeout` period times `terminate-after`, read from the profile that ran it through nextest's own config; the Playwright or
  Vitest timeout from the runner's report) gets a `::warning::` and a fix item, so it is made cheaper before it flakes. Trigger: caps
  measured on the Mac that time out on Windows (the owner test in run 8694; git cost on train 14, ER-20). Positive control: a record
  with one test at 51 % of its cap is flagged, the same at 49 % is not, and a record with no cap read is `not measured`.

### 6. Checks (report-only first, ER-41)

- **Unwrapped step** (WP-5): every `run:` step of a Paddock workflow or composite action runs through `./dev ci step` or
  `./dev ci run`, or is on a shrink-only exceptions list (ER-46); read through the one workflow reader (`gates::yaml`), not by text.
  Positive control: a fixture workflow with a bare `run:` is red. Its id comes from `./dev check new-id --reserve`.
- **Record present** (WP-4): every test job's last step is the record's finish (or 0112's job action). Until it blocks, a job with no
  record step is read by the old reader and says so; once the check blocks, the old reader is deleted (WP-15).

## Common practice (ER-37)

Sources are the vendors' documentation as I know it; I did not re-fetch them for this draft (said so the reviewer can check).

- **GitLab** parses a job's JUnit file (`artifacts:reports:junit`) on the server and shows failed tests per pipeline; flaky handling
  is a paid feature. Docs: "Unit test reports" (docs.gitlab.com/ee/ci/testing/unit_test_reports.html).
- **Jenkins** stores JUnit per build (JUnit plugin) and charts history on the controller's disk.
- **GitHub Actions** has no built-in reader; teams upload JUnit as an artifact and use a reporter action (dorny/test-reporter).
- **Datadog CI Visibility, Buildkite Test Analytics, BuildBuddy** ingest JUnit or their own agents' events into a hosted database
  service and offer flaky-test detection, search and history.
- **Runners' own formats:** nextest documents JUnit with `flakyFailure`/`rerunFailure` (nexte.st, "JUnit support"); Playwright's
  `json` reporter and Vitest's `json` reporter are documented output formats.

So: per-job structured files read by one parser is the common practice (GitLab, Jenkins); a searchable history is what the hosted
services sell, on a database service. This design keeps one folder of files per run in the object store, read by `rg` or an agent,
with no index: the single-user form, no server to run, back up or reach from three hosts. The one-wrapper-per-step part
is beyond common practice: CI systems record steps themselves (the runner's step list), and no comparable tool wraps every step;
it is here because the runner's step list has no error cause, no per-command record and no link to tests or processes (ER-27).

## Work packages and cost

Agent-days. "Built" is on this branch (`feat/test-results-artifact`).

| WP | What | Days |
| --- | --- | --- |
| WP-1 | Record format, parsers (JUnit, Playwright, Vitest) with real fixtures, `ci step`, `ci run` steps, `ci record add/finish/bisect`, masking | built (about 1.2) |
| WP-2 | The accessor; green, fix items, reuse, escape (per test, bisect, register refs); nightly run-id fix | built (about 0.8) |
| WP-3 | `ci triage` and `plan --since-run` on the record; precise reruns of failed tests | 1.0 |
| WP-4 | The record upload step (the job's record, raw reports and log to its run folder and its artifact); `resultsReporter` in `@decryp7/paddock-e2e` and the Playwright configs; Vitest's JSON reporter through `ng test`; the record-present check | 1.0 |
| WP-5 | Migration: every step of ci.yml, app-gates, the app and release workflows through the wrapper, and the unwrapped-step check. Folded into ADR 0112's job migration (its WP-9 to WP-11, one edit per job, the same implementers): the days here are this ADR's share of those edits | 2.5 |
| WP-6 | Run details: the selection reason, per-step CPU, memory, disk I/O and wall time, tool and image versions, output hashes | 1.5 |
| WP-7 | `processes` from ADR 0112's clean-up | 0.25 (after 0112 WP-4) |
| WP-8 | The S3 write of the job folder, the key and C141's named widening; the escape monitor reads the run folder | 0.5 |
| WP-9 | `ci show <run>`: download to the owned, size-capped cache, the one-screen summary, the API log fallback | 0.75 |
| WP-10 | `ci flakes <test>` on the records through the accessor | 0.5 |
| WP-11 | Local runs: the pre-push gate and agents' test runs write the record format, marked `local`, readable by `ci show` | 0.5 |
| WP-12 | `ci watch`; per-step budgets as data, enforced, cancels recorded | 2.0 |
| WP-15 | Delete the old reader (`logfind` readers in green, reuse, escape, flakes) once the record-present check blocks | 0.25 |
| WP-16 | Per-OS test cost: warn and record a fix item for any test over 50 % of its time cap, with its positive control | 0.5 |
| | **Total** | **about 13.25** (2.0 built, 11.25 to go) |

The first part as approved (a test-results file, one accessor, three readers) was WP-1, WP-2, WP-4 and WP-15: about 3.0 days. The
widened scope reached about 15.5; the simplification to one folder per run removed the index, the rollup, the collect job,
notifications and dashboards, and leaves about 13.25 with the run details (WP-6) and local runs (WP-11), which the user kept.

## Decisions

- **D1. Scope.** *Chosen (user, 2026-11-24): (a), the full scope, then simplified the same day to one folder per run with the run
  details and local runs kept, about 13.25 days.* The options were (a) everything, 15.5 days; (b) common practice, the record, readers, upload and storage, about 7.0;
  (c) the first part only, 3.0.
- **D2. Storage.** *Chosen (user, 2026-11-24).* One folder per run in RustFS, each job writing its own subfolder, kept 90 days; no
  database, no merge.
- **D3. Ad hoc analysis (Parquet, DuckDB).** *Dropped (user, 2026-11-24): one folder per run; an index can be added later from the
  same folders.*
- **D4. Notification delivery.** *Dropped (user, 2026-11-24); can be added later from the same folders.*
- **D5. Grafana path.** *Dropped (user, 2026-11-24); can be added later from the same folders.*
- **D6. A search index (published or local, SQLite FTS5).** *Dropped (user, 2026-11-24): one folder per run; an index can be added
  later from the same folders.*
- **D7. One collect job per run.** *Dropped (user, 2026-11-24): one folder per run; an index can be added later from the same
  folders.*

## User setup

Done by the user on 2026-11-24 (ER-14: agents never configure shared infrastructure):

- The bucket `ci-records`: a 50 GiB quota and a 90-day expiry rule.
- The CI writer's key, in the Gitea secrets `PADDOCK_RECORDS_S3_ACCESS_KEY_ID` and `PADDOCK_RECORDS_S3_SECRET_ACCESS_KEY`, may
  `PutObject` under `ci-records/paddock-ci/runs/*` only (narrowed to that prefix on 2026-11-24). The Gitea variable
  `PADDOCK_RECORDS_S3_BUCKET` is `ci-records`; the endpoint is the existing `PADDOCK_SCCACHE_S3_ENDPOINT`.
- The local read key is in `~/.config/paddock/records-s3.env` (`AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, mode 600), for
  `./dev ci show` and `./dev ci flakes`.

WP-8 widens conformance C141 by name: the records key may reach only the record's upload step, never `setup-rust`, a gates job or
a release workflow (a tag or release run writes nothing to S3; its files stay artifacts).

## Consequences

- Until WP-4 and WP-5 land, no job writes a record: every reader answers from the old reader and says so, as today. Nothing is
  less safe than before; the verdict changes only for jobs that have the record step.
- A job with the step whose record is lost (no line, no artifact) is not measured, which blocks a landing until it is rerun.
- `zip` (MIT, deflate only) and `quick-xml` (MIT) join paddock-dev's lockfile. No SQLite, Parquet or DuckDB is used.
- The escape register's rows can now live in refs; a checkout that has not fetched `refs/paddock/escape-register/*` counts fewer
  rows, so the D12 gate only gets stricter there.

## Status of the mechanisms (ADR 0096)

| Mechanism | Where |
| --- | --- |
| nextest JUnit (`[profile.ci.junit]`) | `origin/main`: crates, tools/paddock-dev, tools/wiki and every app's `.config/nextest.toml` (not tools/heavy) |
| `actions/upload-artifact` v3 on our Gitea, the artifacts API (`/runs/<id>/artifacts`, `/artifacts/<id>/zip`) | `origin/main` workflows; the API checked on 2026-11-23 (Gitea 28.4.0: run 7318's `rust-tests-junit` downloaded as a zip through a signed redirect) |
| `ci_tool::mask`, `gates::yaml`, `paddock_proc`, `ci flakes` (a log reader today) | `origin/main` |
| The one definition of green (`green.rs`), the escape monitor (`escape/`) | `origin/train/2026-11-23-graph` (`64e01dd84`), not on main yet |
| ADR 0112's job action, ledger and bundle | not built (ADR 0112 WP-1 to WP-16); WP-7 here waits for it |
| The record, `ci step`, `ci record`, the accessor and its four readers, the nightly fix, `paddock_env::secret` | `feat/test-results-artifact` (this ADR's branch) |
| WP-3 to WP-16 | not built |

Recurring: the class is "a reader that guesses a run's facts from log text". Earlier instances: the three readers above; ADR 0113's
three shell lines that decided "complete" (fixed by a declared scope line); ADR 0115's cache steps that decided hit or miss from
log text (fixed by the cache action's outputs).
