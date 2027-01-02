# Amendment to rule 54 and its foundation phase (2027-01-01): during development only the app in work is built

- Status: Proposed (roadmap 2060). The order itself, only the app in work during development and the others weekly, is recorded there; how it is done is proposed here.
- Amends: rule 54 (a4) and (a5) of `docs/rules.md` and [the amendment on the foundation phase](rule-54-foundation-phase-2026-12-16.md).
- Enforcing checks: `tools/paddock-dev/src/pre_push/tests/active_apps.rs` and `member_tests.rs` (no Clippy, format or test of a waiting app in a push, each named as inactive; the active
  app's rows run), `src/gate_rows.rs` (the table). For a landing: `tests/it/golden.rs` and `src/plan_cmd.rs` (the landing run switches on no waiting app).
- Evidence head (ADR 0091), read 2027-01-01: `feat/small-savings-join` = `8b19bf6061`. No claim here is about released code.

> Remark of 2 January 2027: a branch no longer needs a trial before its landing, only in the cases that rule 50 (a) names (decision 2100 of 2 January 2027). What a trial builds stays as written here.

## What holds

A change builds and tests the foundation and the apps that `docs/ci-active-apps.toml` names, shared code included. The night does the same, whole. A waiting app is built once a week, whole
(decision 892 of 2026-12-22 stays), and in full before the first change at its turn. In between not even its code is compiled.

| Decision | Before | Now |
|---|---|---|
| 306 (2026-12-07) | a branch's trial switched on each inactive app that it reached | replaced: the trial builds the foundation and the active apps; `--activate` is for an app whose turn comes |
| 218 (2026-12-02), 229 (2026-12-03) | a push ran both Clippys of an inactive app whose own files changed | replaced: the rows are named as inactive; `--all-apps` runs them by hand |
| 382 (2026-12-11) | a landing switched on each inactive app that it reached | replaced for waiting apps. Its code stays for now and is off while the foundation phase is set; it goes, in a change of its own, before the phase ends |
| 447 (2026-12-16) | an inactive app's security tests run in a push that changes what they read (roadmap 1899, never built) | dropped (decision of 1 January 2027, roadmap 1899): the weekly run tests them |
| 431, 508, 892, 907 | the foundation phase, the weekly run and what a red there means | unchanged |

What still runs for a waiting app in a push: `lockfile <app>` (2 to 3 s, compiles nothing, and the file stays current) and its declared `textAudits`.

## What it costs

A break that a shared change brings into a waiting app is seen in its next weekly run: a week later, two at most when a landing held one run back. Two of that kind are known: the start-time fix of paddock-proc broke the release gates of Pitwall
(run 9765) and Pitcrew (run 9811). To keep them few, whoever breaks a name or a shape in shared code searches the callers in the waiting apps, corrects them by reading, and says in the
hand-off: "N callers found in waiting apps, M changed, not compiled". A tag of any app still needs a full run of that app on the exact commit.

Added: this text and one line in a hand-off. Removed: up to two Clippy rows per waiting app and push, the app legs of a shared change's trial, and one function with its skip reason.
