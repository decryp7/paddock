# 0131. Hangs are found by progress; no wall clock decides a result

- Status: **Accepted** (user, 2026-12-18, decisions 693, 699, 700, 707, 711, 742 and 743, and the clock split of the TOML plan review
  accepted in 748; written for decision 760 (a)). 711 replaces 707 (a).
- Enforcing checks (ER-6):
  - on main, interim: C114, one nextest guard for all tests (`period = "60s"`, `terminate-after = 15`, no override sets its own), landed
    with `ci/fair-share` as `8396815f15`. That is the 15-minute wall clock of 707 (a); it is replaced when the run-level test watcher
    (3b) lands;
  - not built yet: Decision 4, the run-level test watcher that judges each test by progress (branch 3b);
  - on main (3b-1, `test/one-wait-value`, landed as `d81b630e1b`; C71 runs in CI's conformance line and its errors block): the one in-test
    wait value `HANG_GUARD` (defined once in `paddock-env`) and C71's
    rule "one wait value": in `crates/` and `tools/`, any `Duration` literal given to a wait and any local timeout constant in test code is
    an error, with no baseline (`apps/` keeps C71's older budget rule until its sweep, branch 3b-2);
  - not built yet: a lint ban on bare `listen_any` plus `recv_timeout` (742 (b), branch 3b), and C71's ban on local test clocks in `apps/`
    (branch 3b-2);
  - not built yet: a step silent in output, CPU and disk for 5 minutes is stopped and a busy slow one is not (positive control: a sleeping
    child); a lock wait whose holder is alive but silent is not stopped by the watch and ends at its bound (package 3d).
- Upkeep: the Decision is not edited after acceptance; the status, pointer lines and Enforcing checks list are updated in place. A change
  of the decision comes as an amendment in [amendments/](amendments/) or a superseding ADR, in the same change (C198 checks it).
- Related: ADR [0031](0031-patience-not-wall-clocks.md) and its amendment
  [0031-patience-superseded-in-part-2026-12-16](amendments/0031-patience-superseded-in-part-2026-12-16.md),
  [0071](0071-ready-or-exit-never-a-fixed-start-budget.md), [0103](0103-tests-bound-each-step-on-progress-and-reap-every-process-they-start.md);
  ER-12, ER-27, ER-32, ER-33.
- Evidence heads (ADR 0091), read 2026-12-18: `origin/main` = `3e847a782d86ec645d66bb1ac291f512bbb5b94a`, then `8396815f15` (`ci/fair-share` landed),
  then `d81b630e1b` (`test/one-wait-value` landed). No claim here is about released code.

## Context

Tests and steps went red because a machine was slow, not because they hung. Debrief's WebKit live-tail tests were cut at about 1.2
minutes (run 10769, trigger of 711). With 16 test threads beside two other jobs on Windows, tests took 4 to 10 times longer and timed out
(runs 10759, 10762; decision 691). The TOML plan counted 83 clocks in tool code, about 127 literal waits in tests and 68 local timeout
constants (742). A clock is a guess about the slowest machine; progress is a fact.

## Decision

1. **Time limits are hang detectors only** (693). A 60 s SLOW note fails nothing. Every tighter limit goes.
2. **Progress** (699): new output, CPU time, or disk reads or writes anywhere in the process tree. One shared function, sysinfo on every OS.
   Memory is not progress.
3. **Hang** (699, 707, 711): no progress for 5 minutes. **Spin**: 15 minutes of CPU with no output and no disk. This applies to every
   test, outside program and CI step. Our runner watches the test processes, because nextest only knows wall time.
4. **No wall clock decides a test's result** (711). Waits inside tests (Playwright `expect` and test timeouts, our own wait helpers) can
   only measure time, so they use one wide value for all, far above the slowest run measured on the busiest machine. No test sets its own
   shorter value. One shared "settle the event queue" helper replaces waits on Tauri Rust listeners (742 (b)).
5. **Kinds of clocks** (748, TOML review finding 14): step and outside-program clocks become the progress watch. Waits on a lock, a server,
   the network or a process exit keep their bound, with its reason (ER-32). Input caps stay. The hang definitions fold into one constant.
6. **The job backstop stays** (707, 711): the CI job's own time limit remains the last net.
7. **Starting never fails for busy** (700): a job waits only while the machine is too busy (cores fully used, or free memory below the
   job's measured need). After the maximum wait it starts anyway with one thread and a warning naming what kept the machine busy, and the
   warning goes into the run's summary.
8. **A record for branch 3** (743): branch 3 landed only after every flake its full run showed was root-caused and fixed. ER-12 and the
   flake slot (744) stay the general rule.

## Alternatives

| Option | Cost | Why not |
|---|---|---|
| Per-test wall clock of 15 minutes (707 (a)) | none: nextest does it | a slow machine still turns a test red; replaced by 711 |
| Raise each failing limit | small each time | ER-12: no limit raised without a measured cause; the class keeps coming back |
| nextest `slow-timeout` alone | none | measures time only; cannot tell a busy test from a hung one |
| Chosen: progress watch, one in-test value, bounded waits kept | packages 3b, 3c-1, 3d of the TOML plan (3d about 1.25 agent-days; 3b has its own plan) | |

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

- A slow but working test or step is never cut. A real hang is stopped after 5 quiet minutes, which is later than some of today's clocks.
- About 127 literal waits and 68 local constants in tests become one value; 51 tool clocks become the watch; 20 bounded waits keep their
  bound with a reason (TOML plan, A.1).
- The progress probe must work on every OS; a reading that cannot be taken is "not measured", never "idle" (ER-33).
- A run on a saturated machine is slower but not red.

## Planned branches

`ci/fair-share` (branch 3: the hang guards, `hang.rs`, C114), `test/one-wait-value` (3b: the in-test wait value, the settle helper, the
lint bans, the run-level test watcher), 3c-1 (the start check and job share), 3d (step and outside-program clocks by progress).
