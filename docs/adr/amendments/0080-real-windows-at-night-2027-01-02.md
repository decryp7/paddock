# Amendment to ADR 0080 (2 January 2027): landings and trials have no Windows jobs

- Status: Accepted (user, 2 January 2027). The decision itself is the user's, of 2 January 2027 ("Yes, Windows every night", "Yes, after each landing", "Yes, it always runs"; roadmap 2144).
- Amends: section 1 of the [amendment of 2026-11-22](0080-os-scoped-placement-2026-11-22.md), which ran a test for one system on that system in every kind of run.

## What changes

| Run | Linux | macOS | Real Windows |
|---|---|---|---|
| a landing, a trial, a push to main, a run by hand without `os_full` | everything that the change reaches | what depends on the system | nothing (only a rerun with `since_run` that can't be narrowed has it, and no landing reads such a run) |
| the run after a landing (`windows-main.yml`) | nothing | nothing | what changed since its last green run: of a package only what depends on the system, and not the tests of the Windows set-up program |
| the nightly, a release, a tag, an app's own gates, a run by hand with `os_full` | everything | everything | everything |

One function decides it: `plan_ci::full_os`. By day Linux reads the code for Windows with Clippy, the look for dropped errors, and each program of an app alone
([amendment to ADR 0021](0021-windows-checks-on-ci-linux-2027-01-01.md)). Nothing runs under Wine: files, processes and handles behave differently there.

- **The nightly gives way to nobody.** It is the run that all of this leans on.
- **The run after a landing** tests everything since the last run that was green on real Windows. A red, a cancelled and an empty one are not taken for that.
  One goes at a time, and of the landings that wait only the newest starts one.
- **A red run after a landing holds nothing.** `./dev next` shows it. The nightly holds landings as before, and a fix that is on its way by then lifts that.
- **A tag** refuses a run without real Windows, as it refuses every run that left a system out.

## Why

In all 37 landings that were measured (runs 13017 to 15727) a Windows job ended last. Without them the middle landing takes 11 minutes and not 22.

## What it costs

A fault that only Windows shows reaches main. In 169 runs from 27 December to 2 January that was so 10 times for 9 faults, and 12 more times a test passed at its second try. Clippy on Linux
would have seen none of these. Most of such faults are in tests: 62 of the 89 that somebody counted in 55 days.

## Checks

`plan_ci::coverage_run_tests::only_a_full_run_has_windows` (every kind of run and its systems), `ci_runs::after_landing::tests` (what counts as green), `plan_graph_ci::a_whole_run_without_windows_is_complete_but_not_full_for_a_tag`,
`tree::every_scheduled_workflow_but_the_nightly_gives_way_to_a_landing_and_never_marks_a_skipped_run`.

## Way back

Revert the one commit of roadmap 2144 that gave `plan_ci` the function `legs_of_run`.
