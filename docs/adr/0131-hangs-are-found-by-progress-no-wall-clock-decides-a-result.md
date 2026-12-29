# 0131. Hangs are found by progress; no other wall clock decides a result

- Status: Accepted (user, 28 December 2026; decisions 693, 699, 700, 707, 711, 742 and 743 of 2026-12-18, and the clock split of the TOML plan review in 748;
  written for decision 760 (a)). 711 replaces 707 (a). The silence limits of decision 3 are new here (2026-12-23) and accepted with it:
  30 minutes for a step and 15 for a test, where 699 said 5 for all.
  Changed by decision 1744 of 25 December 2026: the watcher around each test is not built. A single test keeps the 15 minutes of time of
  707 (a), which 711 had replaced.
  Amended by [0131-a-slow-machine-only-takes-longer-2026-12-27](amendments/0131-a-slow-machine-only-takes-longer-2026-12-27.md) (accepted 28 December 2026,
  roadmap 1807): the ends of a run without a time limit, and the one wait for the end of programs.
  A second amendment is proposed: [0131-a-clock-that-runs-out-is-no-answer-2026-12-29](amendments/0131-a-clock-that-runs-out-is-no-answer-2026-12-29.md) (roadmap 1855).
- Enforcing checks (ER-6):
  - on main: C114, one nextest guard for all tests (`period = "60s"`, `terminate-after = 15`, no override sets its own; benchmarks
    have 30 minutes in the profile `bench`), landed
    with `ci/fair-share` as `8396815f15`. That is the 15-minute wall clock of 707 (a), and it stays (decision 1744);
  - on main (3b-1, `test/one-wait-value`, landed as `d81b630e1b`; C71 runs in CI's conformance line and its errors block): the one in-test
    wait value `HANG_GUARD` (defined once in `paddock-env`) and C71's
    rule "one wait value": in `crates/` and `tools/`, any `Duration` literal given to a wait and any local timeout constant in test code is
    an error, with no baseline (`apps/` keeps C71's older budget rule until its sweep, branch 3b-2);
  - not built yet: a lint ban on bare `listen_any` plus `recv_timeout` (742 (b), branch 3b), and C71's ban on local test clocks in `apps/`
    (branch 3b-2);
  - on main: the hang detector itself, `HangWatch` in `crates/paddock-proc/src/hang.rs`, and `Limits::hang_guarded`, which ends a program
    our code started after 5 quiet minutes (`paddock_proc::STALL`) or 15 minutes of spin;
  - on main with this text: `docs/runs.toml` holds the limits, and its one reader refuses a missing or unknown key;
  - on main with `run` (`d5ac22f513`): the judge of a step, `crates/paddock-run/src/launch/judge.rs`. It reads every look
    the launcher takes for the record and reports silence, a spin, a wait for cargo's lock and a paused program; a look that could not read is `not measured`,
    never silence. With `mode = "end"` in `docs/runs.toml` silence ends the step, and so does a spin, but not on macOS; a wait for a lock
    or a pause never does. The one reader of that file refuses the mode while one of its four proofs, `[judge.proof.T4]` to `T7`, is
    missing or too small;
  - on main, older owners of the same numbers, which stay in force until the commit that sets `mode = "end"`, and go in or after it: the
    silence limit of `./dev run` (its value is `step_silence_min` with `run`; `DEFAULT_SECS` is gone), `paddock_proc::SPIN` (15 minutes) and
    the three callers in the developer tools that take the 5 minutes of `Limits::hang_guarded`: `release_isolation/config.rs`,
    `repo_model/code.rs` and `worktree/procs.rs`;
  - in the change that adds the amendment of 27 December 2026: `paddock_proc::waiting_lock`, the one wait for a lock (package 3d; the amendment to
    ADR 0118, step 11). It names the holder and ends when the same one has held the lock for 60 minutes.
- Upkeep: the Decision is not edited after acceptance; the status, pointer lines and Enforcing checks list are updated in place. A change
  of the decision comes as an amendment in [amendments/](amendments/) or a superseding ADR, in the same change (no check on main yet).
- Related: ADR [0031](0031-patience-not-wall-clocks.md) and its amendment
  [0031-patience-superseded-in-part-2026-12-16](amendments/0031-patience-superseded-in-part-2026-12-16.md) (withdrawn, decision 917),
  [0071](0071-ready-or-exit-never-a-fixed-start-budget.md), [0103](0103-tests-bound-each-step-on-progress-and-reap-every-process-they-start.md);
  [amendment to 0118](amendments/0118-visibility-first-2026-12-22.md) (the launcher that measures and judges); ER-12, ER-27, ER-32, ER-33.
- Evidence heads (ADR 0091), read 2026-12-18: `origin/main` = `3e847a782d86ec645d66bb1ac291f512bbb5b94a`, then `8396815f15` (`ci/fair-share` landed),
  then `d81b630e1b` (`test/one-wait-value` landed); read 2026-12-23 for the limits: `fec45d056d900523b1818da597fb2b308de15456`; read 2026-12-26 for decision 1744 and the judge: `d5ac22f513`.
  No claim here is about released code.

## Context

Tests and steps went red because a machine was slow, not because they hung. Debrief's WebKit live-tail tests were cut at about 1.2
minutes (run 10769, trigger of 711). With 16 test threads beside two other jobs on Windows, tests took 4 to 10 times longer and timed out
(runs 10759, 10762; decision 691). The TOML plan counted 83 clocks in tool code, about 127 literal waits in tests and 68 local timeout
constants (742). A clock is a guess about the slowest machine; progress is a fact.

## Decision

1. **Time limits are hang detectors only** (693). A 60 s SLOW note fails nothing. Every tighter limit goes.
2. **Progress** (699, and 839 of 2026-12-21): new output, CPU time, or any reading or writing, network and pipes included where the system
   counts them, anywhere in the process tree. One shared function on every OS. Memory is not progress.
3. **Hang** (699, 707, 711): no progress for 30 minutes in a CI step or in a program the developer tools start.
   The values are settings (`docs/runs.toml`) and come down only with a measured longest silence beside them. **Spin:** 15 minutes of CPU,
   not of time, with no output and no reading or writing; on macOS it is only reported. A program an app starts keeps the 5 minutes of
   `paddock_proc::STALL` until it is measured too. **A single test** is not watched for progress (1744): nextest
   ends it after 15 minutes of time. That limit is there for a test that hangs, never for speed: a healthy test that comes near it is made
   faster.
4. **No other wall clock decides a test's result** (711). Waits inside tests (Playwright `expect` and test timeouts, our own wait helpers) can
   only measure time, so they use one wide value for all, far above the slowest run measured on the busiest machine. No test sets its own
   shorter value. One shared "settle the event queue" helper replaces waits on Tauri Rust listeners (742 (b)).
5. **Kinds of clocks** (748, TOML review finding 14): step and outside-program clocks become the progress watch. Waits on a lock, a server,
   the network or a process exit keep their bound, with its reason (ER-32). Input caps stay. The hang definitions of steps and the
   developer tools' programs fold into the settings of `docs/runs.toml` (decision 3), read by one judge; `paddock_proc::STALL` and `SPIN` stay
   for the programs an app starts.
6. **The job backstop stays** (707, 711): the CI job's own time limit remains the last net.
7. **Starting never fails for busy** (700): a job waits only while the machine is too busy (cores fully used, or free memory below the
   job's measured need). After the maximum wait it starts anyway with one thread and a warning naming what kept the machine busy, and the
   warning goes into the run's summary.
8. **A record for branch 3** (743): branch 3 landed only after every flake its full run showed was root-caused and fixed. ER-12 and the
   flake slot (744) stay the general rule.

## Why 30 and 15 minutes

Measured 2026-12-23 from the end records `throttle` keeps of every heavy step on the development Mac (4,355 steps since 2026-12-15 with a
value; numbers only, no names; [benchmarks](../benchmarks.md#longest-silence-of-a-heavy-step-2026-12-23-featci-shim)):

| | |
|---|---|
| Silent for over 5 minutes and not ended | 17 steps; 15 of them ended well |
| Longest silence | 864 s (the step failed), 750 s (it ended well); in the `cargo-test` steps 513 s |
| Ended as hung at 901 s, all on 2026-12-18 | 3 steps. Two were cargo waiting for its build folder while others worked: most likely no hangs. The third printed nothing: not known |
| Longest since 2026-12-19 | 230 s |
| Cause, in the four that were read | cargo waited for its package cache or its build folder, which another cargo held |

5 minutes would have ended 15 good steps in eight days, and the machine was not to blame in any of the four. **The longest silence is not
known:** the limit was 15 minutes on that day, so 864 s is the longest that it let through, and two waits for a lock were cut at 901 s: what those needed is known only as more than 901 s. 30
minutes is twice the old limit; it is a start, not twice a measured maximum. A proven wait for a lock is judged `waiting`, not `silence`. The limits end nothing before they are proven:
the reader of `docs/runs.toml` refuses `mode = "end"` until then. In CI only silence in the output can be read so far: at most 411 s in three runs. A single test
keeps the 15 minutes of time that C114 gives it. The launcher records the longest silence of every step; a value comes down with that
number beside it.

**The number for a CI step is 30 minutes,** in place of the 5 of decision 699. Its source is question D1 of 28 December 2026
(`decision-records-for-the-user-2026-12-28.md`, in the review folder, not in git), which offered both numbers.

## Alternatives

| Option | Cost | Why not |
|---|---|---|
| A watcher around each test that judges by progress (711, 836) | 18 hours, and one more program started for every test | dropped by decision 1744. Counted on 25 December 2026 over the 1,154 CI runs since 18 December (logs of 78 long jobs read, 336,120 tests): the 15 minutes ended six tries. Two were a real hang, which a watcher with the same limit ends no sooner; four were slow healthy tests, and slow tests are made faster instead (`proposals-run-landing-scope-2026-12-25.md`, in the review folder, not in git) |
| Raise each failing limit | small each time | ER-12: no limit raised without a measured cause; the class keeps coming back |
| 5 minutes of silence for all (699, the first text of this ADR) | none | would have ended 15 good steps in eight days (above) |
| 60 minutes of output silence only, as GitLab does (from knowledge) | small | the fallback if the judge does not prove itself: it cannot tell a quiet compile from a hang, so it must be long |
| nextest `slow-timeout` alone | none | measures time only; cannot tell a busy test from a hung one |
| Chosen: progress watch for steps, nextest's 15 minutes for a test, one in-test value, bounded waits kept | packages 3b, 3c-1, 3d of the TOML plan (3d about 1.25 agent-days) | |

## Common practice

- nextest marks a test slow after `slow-timeout` and can end it after `terminate-after` periods; the page gives 30 s times 4 = 120 s
  ([docs](https://nexte.st/docs/features/slow-tests/), read 2026-12-18). It does not say whether the period is wall time; its output
  shows elapsed time (an inference).
- Bazel's `--test_timeout` overrides the per-size test timeouts in seconds
  ([reference](https://bazel.build/reference/command-line-reference), read 2026-12-18): a wall clock, like most runners.
- The nearest practice is a no-output rule: CircleCI's `no_output_timeout` ends a step that printed nothing for 10 minutes by
  default, and Travis CI ends a job with no log output for 10 minutes (both from knowledge). They watch output only.
- Watching a process tree's CPU and I/O for a stall is less common; build tools such as Gradle and most CI systems use wall-clock
  timeouts (from knowledge). This design goes beyond common practice on purpose (711: "test should not be red because of slow machines").

## Consequences

- A slow but working step does not count as hung. A slow test does after 15 minutes, on a slow machine too. A real hang costs up to 30
  minutes in a step and 15 in a test, which is later than some of today's clocks. The record names it while it runs, so a person can end it sooner.
- About 127 literal waits and 68 local constants in tests become one value; 51 tool clocks become the watch; 20 bounded waits keep their
  bound with a reason (TOML plan, A.1).
- The progress probe must work on every OS; a reading that cannot be taken is "not measured", never "idle" (ER-33).
- A run on a saturated machine is slower but not red.

## Planned branches

`ci/fair-share` (branch 3: the hang guards, `hang.rs`, C114), `test/one-wait-value` (3b: the in-test wait value, the settle helper, the
lint bans), 3c-1 (the start check and job share), 3d (step and outside-program clocks by progress), which is built with the launcher
(decisions 928 and 929). The test watcher that 3b also planned is not built (decision 1744).
