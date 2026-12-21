# Stress under full-run load (decisions 848, 851): design record

Status: Proposed, by builder `stress-load`, decisions 848 and 851. Reads: `.gitea/workflows/run-test.yml` and `tools/paddock-dev/src/ci_runs/run_test.rs` on origin/main 000be36115.

## Why a stress run passed 20 of 20 on a bug that a full run found
`cargo nextest run --stress-count N -E <filter>` repeats the selection one iteration after the other. A one-test selection therefore runs
alone on the runner: no other test competes for CPU, disk, process table or ports. The crate job of `ci.yml` runs the whole suite in
parallel, and five tests failed only there on 2026-12-22 (for example the ipc slow-start test on Windows, run 11582 job 84839:
`TRY 1 FAIL [17.885s] paddock-ipc::it child::a_child_that_works_past_the_start_limit_before_it_connects_is_waited_for`).

## What was built
`./dev ci stress-load --workspace <ws> --filter <f> --stress <n> --load <0..2> --output <dir>` is the test step of `run-test.yml`
(`tools/paddock-dev/src/ci_runs/stress_load.rs`, `cmd/ci/stress_load.rs`):
1. builds once (`nextest run --no-run`, with the workspace contract's build flags and config file, `stress_load::flags`);
2. starts `--load` copies of the rest of the suite (`not (<filter>)`, pass after pass, the workspace's `default` nextest profile: its hang
   guard, no JUnit file, so the stress run's results file is the only one the results step finds; tool-config profiles cannot inherit `ci`)
   into `<output>/stress-load/load-<k>.log`;
3. waits (bounded, 10 min) until every copy is running tests, then runs the stress selection exactly as the workflow did;
4. ends the load and writes `stress-load:` lines: the plan, the build, the host CPU busy share every 2 s (sysinfo; mean and p90), whether
   every copy was alive when the selection started and ended and in at least 80% of the samples, the passes started and completed, each test
   that failed in the load, and `load running: yes|no|none asked`.
The exit code is the stress run's own; a load that was asked and was not present is exit 6 (`not measured`), never a pass; a build failure
is the build's. `./dev ci run-test --load N` (default 1; 0 is the old shape; a browser test takes none) sends the input `load`. The reader
(`run_test::read_load`, `RunReport::require_load`) turns a green read without `load running: yes` into `not measured`, and lists the CPU
line, the passes and every test that failed in the load ("evidence of a flake") in the report and its JSON.

Yielding: the dispatch is `ci dispatch`'s (runner-busy guard, landing lock probe). While the run runs, `run-test` asks the landings again
every 30 s (`dispatch::landing_holds`, the same holders a dispatch waits behind). One that appears ends the run through its own cancel URL
and the report is `not measured: yielded to a landing`.

## Figures of a full crate job, read from run 11587 (full ci.yml run, all green), job logs through the API
| OS | job | tests | wall time | host at start |
| --- | --- | --- | --- | --- |
| macOS | `crate (macos-latest)` job 84889 | 5117 | 3 min 29 s (19:26:19Z to 19:29:48Z) | load 23.2 (1 min), 22.5 (5 min) on 14 cores; limit 20 |
| Windows | `crate (windows-latest)` job 84903 | 4771 | 9 min 53 s (19:26:22Z to 19:36:15Z) | no load average on this platform |
| Linux | `crate (ubuntu-latest, 1/3)` job 84900 | 1150 (a third) | about 3.5 min | no figure in the log |

The logs hold no CPU or disk figure, so the reference is measured by the same command: a reference run per OS with
`--filter 'all()' --stress 1 --load 0` runs the whole selection alone, sampled the same way. The load is accepted when the stress run's own
`cpu busy:` mean and p90 are within 20% of the reference.

## Positive controls (ER-33, ER-41)
Same ref and commit for both rows of an OS; only `--load` changes (ER-28, both ways).
| OS | test | `--load 0` | `--load 1` |
| --- | --- | --- | --- |
| macOS | `reap::tests::wait_ends_at_its_bound_while_a_child_runs_and_reports_gone_after_the_end` | green | red |
| Windows | `child::a_child_that_works_past_the_start_limit_before_it_connects_is_waited_for` (paddock-ipc) | green | red |

The test code is that of 885586f842, before the fixes. If a control stays green under load, raise the load once (`--load 2`) and measure
again; if it still does, or the `--load 0` row is red, stop and report. A limit is never lengthened. The ref is
`throwaway/stress-control-885586f842`; nothing else is pushed under `throwaway/`, and the user deletes it.

## Windows control: the scope ends what it started
Every run prints `stress-load: host: N nextest process(es) ...` before it starts anything and again after its scope ended (sysinfo's
process list; names holding `nextest`), and the scope's own `stress-load: scope: ...` line. In the Windows control one run is cancelled on
purpose (`./dev ci cancel` of that run only, while its stress step runs); the next run's first `host:` line must read 0, which shows from the
job log that the cancelled run left no `cargo-nextest` behind on the one-job-at-a-time Windows runner. The cancelled run itself prints no
closing line, since the job is ended. The result goes into the Results section.

## Cost
The runner is held for the build plus the longer of the stress iterations and one pass of the rest of the suite (about 3.5 min on macOS,
10 min on Windows, 4 min per part on Linux), then the load ends. It is a trial-class run and yields to landings.

## Round 1 review fixes (what the command checks before it calls a load present)
- A copy counts only once a pass has printed `Starting <n> tests` with n above 0. `Starting 0 tests` (a selection that covers the whole
  workspace leaves nothing to load) is `not measured: the rest of the suite is empty`, exit 6, and the stress step is not started.
- A load copy counts only if it finishes tests during the stress step: its own output must show result lines (`PASS`, `FAIL`, ...)
  between the step's start and end. Progress is a result, not CPU time: the real nextest uses a few ms of CPU every few seconds while a
  test hangs, so a CPU floor would count a hung copy (round 2 review). The tree's CPU time (`paddock_proc::tree_cpu_time`) is only reported.
- One finished test in a long step is not enough: the copy must also finish tests in at least 80% of the whole sample intervals of the step
  (the same rule as for being alive; the first and the last, cut intervals are not judged). After the step `measure` reads each copy's log
  once more itself (no pause).
- No CPU sample in a stress step of one interval (2 s) or more is `not measured`, with the reason in the `load running: no (...)` line; a
  shorter step is allowed no sample and says so.
- The build, the `nextest list` calls, the load and the stress run are children of one `paddock_proc::scope::Scope` (ADR 0119): the
  orphan guardian (adopted by `paddock-dev`'s `main`, C79) ends them when the command is killed. `tests/it/stress_load.rs` kills the command
  with SIGKILL and asserts the load and the stress run are gone, and that none of `JOB_ENV_DROPPED` reaches the build, load or stress.
- The load runs the `ci` profile's `default-filter` AND not the selection (the parked `queue` and `pr` tests of the dev tool stay out), read
  from the workspace's nextest config (`stress_load_config`).
- A test group (`test-group` overrides of the `default` and `ci` profiles) only excludes inside one nextest process, so the load must not
  run a member of a group the selection also reaches: for each group `nextest list -E '(selection) & (group filter)'` is asked and a group
  that shares a test (or whose list cannot be read) is left out of the load, with a line saying so. Only the list's standard output is read
  (cargo's `Finished` line is on standard error) and only lines of the shape `<binary-id> <test>` count.
- Each output reader is fed recorded real output of cargo-nextest 0.9.149 (`tests/fixtures/stress_load/`: list, run start, PASS/FAIL lines,
  an empty run), not only stand-in text (ER-33).
- Every run ends with `stress-load: scope: N processes started; ... ended by the scope ...; ... guarded`, so the job log of the Windows control
  run shows the scope (kill-on-close job) ending there; the SIGKILL test is Unix only.
- The logs of failing load passes are kept as `load-<k>-pass-<n>.log` (at most 5 a copy, 4 MiB each).
- `run-test`'s wait is a function (`run_test::watch`) with a scripted-server test: a landing ends the run through its own cancel URL and
  nothing else; no landing means the reader's verdict; a green read without its load is `not measured`.
- One default for the load (`run_test::DEFAULT_LOAD`; the workflow's input default is checked against it), the stale JUnit report is
  removed by the command, and the workflow's input check reads `LOAD`.

## Common practice and its cost (ER-37)
- stress-ng or similar beside the test: synthetic, not installed on the Windows runner (a pinned install and an image change, ER-14, ER-26),
  so not one way on every OS (ER-62).
- The rest of the suite as the load (this): real load with real process, file and port use, no new tool, the same on all three systems.
- Larger counts of the alone-run (before): cheap, and shown not to work five times in one day.
- ADR 0041 section 5 (the starved nightly run: a CPU quota, `docker run --cpus=1` on Linux, a job object CPU-rate cap on Windows, none on
  macOS): it starves the test of CPU, which is another fault than a busy runner (the five failures of 2026-12-22 needed other tests' real
  disk, process and port use, not less CPU), it needs a container or job per OS (macOS has none), and it is a nightly job, not a stress
  run of one branch. It stays the tool for the clock-starved class; this record does not replace it.
- `--stress-count` over the whole workspace (every test repeated N times, so each iteration runs beside the others): it multiplies a full
  suite by N (a 20-fold full run is hours), repeats the suite's passing tests too, and its parallelism is the selection's own, so a test
  that needs the load of the other tests would see it only by chance.
Not researched: other projects' practice beyond nextest's own `--stress-count`. The nightly 10x stress can reuse the same load step (ER-22).

## What this adds and removes
Adds: one command, one input, two reader fields. Removes: the inline shell of the workflow's test step (now Rust) and the workflow test's
YAML text check of the nextest flags (the command's own tests, with a fake `cargo`, check them).

## Results
To be filled in after the reference and control runs.
