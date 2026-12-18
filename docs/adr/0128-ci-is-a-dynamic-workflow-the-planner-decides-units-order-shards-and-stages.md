# 0128. CI is a dynamic workflow: the planner decides the units, their order, their shards and their stages

- Status: **Accepted** (user, 2026-12-18, decisions 734, 745, 748 A, 757 and 759; written for decision 760 (a)).
- Enforcing checks (ER-6: built only when its check blocks on main):
  - not built yet: the plan step writes `plan.toml` and a source test fails a job that recomputes a planned value (package B4b of the
    run-once plan);
  - not built yet: a replay of a red run gives `not measured: not started` for the later stages (planned branch `feat/ci-stages-fail-fast`, B5,
    or the dynamic-workflow branch that replaces it);
  - not built yet: a fixture history gives the expected order and shards, and a fixed shard count in a workflow fails a check
    (`feat/plan-orders-by-measured-time`, B6; `feat/measured-shards`, B6b; or their replacement);
  - on main, report-only (so not built under ER-6): the failed-first dispatch guard (`docs/ci-dispatch-guards.toml`, `train/*` refs only;
    `[first_green]` is empty).
- Upkeep: the Decision is not edited after acceptance; the status, pointer lines and Enforcing checks list are updated in place. A change
  of the decision comes as an amendment in [amendments/](amendments/) or a superseding ADR, in the same change (C198 checks it).
- Related: ADR [0113](0113-a-run-declares-its-scope-as-data-and-one-reader-decides-complete.md) (scope as data),
  [0116](0116-a-test-target-whose-inputs-did-not-change-reuses-its-pass.md) (test cache),
  [0117](0117-the-repository-graph-is-the-one-model-and-every-plan-is-a-query.md) (the graph and the planner),
  [0123](0123-the-ci-job-model-lives-in-one-pure-crate-and-every-reader-asks-it.md) (job model),
  [0129](0129-dev-kit-settings-one-typed-reader-in-devkit-settings-and-a-devkit-folder.md) (`devkit settings json`),
  [0132](0132-each-check-runs-once-per-input-reuse-by-strict-key-in-branch-and-landing-runs-only.md) (reuse); ER-8, ER-10, ER-22, ER-33.
- Evidence heads (ADR 0091), read 2026-12-18: `origin/main` = `3e847a782d86ec645d66bb1ac291f512bbb5b94a`. Design notes read:
  `review/rule54-cheap-2026-12-18.md` (its tree `425601367f`), `review/toml-inventory-2026-12-18.md` revision 2 (its tree `3e847a782d`).
  No claim here is about released code.

## Context

Today the plan job picks which jobs run, but each job is a fixed YAML job. Shard counts are constants (`plan_ci::LINUX_PARTITIONS = 3`,
`e2eShards: 2` in three contracts, Debrief's literal `/4`). Jobs start in workflow order, not by cost. After a first red, the rest of the
run goes on: about 10% of ci.yml runner minutes ran after the first red (rule-54 note, measured 2026-12-08 to 12-18). Values a job needs
are decided in more than one place; the double rule-54 pass came from two deciders (decision 745). A known failure shows late because it
runs among all the others (decision 757).

## Decision

1. **The planner decides each run** (759): which units run (the reach minus inputs already green, ADR 0132), their order, their split and
   their stage.
2. **Order** (757, 734): tests that failed or were FLAKY recently (flake records, last red runs of this branch and main) run first, as
   their own small step. Then the rest, longest first (critical path). Cheap checks (format, lint, static) first.
3. **Shards by measured time** (734): the planner splits a long job when the runner class has free capacity, within the fair share.
   The count comes from measurements, never a fixed number. With no history: one shard and "not measured: no timing history" (ER-33).
4. **Stages and fail fast** (734): jobs already running in a stage finish, so all reds of that stage come back together. Later stages do
   not start. A run stops only itself, never another run. An infrastructure red is rerun, not a stop.
5. **One plan file** (745 A): the plan job writes one `plan.toml` per run. Every job, `landing-held`, the verdict reader and the
   visibility page read it; nobody recomputes. `devkit settings json` turns it into the job outputs; a few generic matrix "slots" per
   stage and runner class run the units. Adding a check is a TOML line, not a YAML job. Same on Gitea and GitHub.
6. **After a red, failed only** (759): the next run is the failed units only, then the full set. The full green run before landing stays
   required (ER-8).
7. **Interim, now** (759): after a red run on any branch, the next CI run is a failed-only round through the existing `since_run`
   mechanism, with the guard opened beyond `train/*`; then the full run. `./dev land` and builder trials use it.

8. **Where it applies** (757): failed-first runs in every test run, the local push check and CI alike. The standing principles are
   "fail fast, log generously, move failed tests first".
9. **What `plan.toml` holds** (745 A, 748 A): the jobs, the reach, each job's share (697), cache keys (732), the stage order (734) and
   which apps' gates run (730), with a format version and a job-centred schema that names no CI provider.

Not decided now: a tracked branch-plan file (745 B) waits until a real merge conflict between the lines shows it is needed.

## Alternatives

| Option | Cost | Why not |
|---|---|---|
| Keep static YAML jobs; add stages, order and shards to each workflow (run-once B5, B6, B6b) | about 3 agent-days (note's estimates) | three branches of YAML edits; every new check stays a YAML job; replaced by 759 |
| The CI's own `fail-fast` (cancel the rest at the first red) | none | cancels running jobs, so one round shows one red; 734 wants the stage's reds together |
| Bazel or Buck2 as the build and test system | 30 to 60 agent-days (rule-54 note) | rewrites every Cargo and npm build; two build systems during the move |
| Chosen: a dynamic workflow from `plan.toml` | about 2 to 3 branches after `plan.toml` and `devkit-settings` (759) | |

## Common practice

- GitHub Actions builds a matrix from an earlier job's output with `fromJSON(needs.<job>.outputs.<name>)`; its `fail-fast` cancels jobs
  in progress or queued when one fails
  ([docs](https://docs.github.com/en/actions/writing-workflows/choosing-what-your-workflow-does/running-variations-of-jobs-in-a-workflow),
  read 2026-12-18). Whether Gitea indexes into one JSON output the same way is **open**; the first real run of B4b or of the dynamic-workflow branch settles it, with one output
  per job id as the fallback.
- Buildkite dynamic pipelines add steps at run time from a generator's output
  ([docs](https://buildkite.com/docs/pipelines/configure/dynamic-pipelines), read 2026-12-18).
- pytest `--ff` runs the last failures first, then the rest; `--lf` runs only the failures
  ([docs](https://docs.pytest.org/en/stable/how-to/cache.html), read 2026-12-18).
- Bazel, Nx and Turborepo select affected targets from a graph and reuse cached results (from knowledge; the rule-54 note's table).
  Longest-first packing (LPT) of shards is a standard scheduling rule (from knowledge).

## Consequences

- A known failure shows in minutes. A red stage costs no later stage.
- A green run may take about 1 to 5 more minutes of wall time for the stage boundaries (rule-54 note, estimate). The static stage is
  skipped when the push check recorded a pass on the same commit (736 (2)).
- `LINUX_PARTITIONS`, `e2eShards` and Debrief's `/4` are deleted. e2e gets an explicit file list per shard.
- A skipped later stage is reported `not measured`, never a pass and never its own failure.
- Open: Gitea's `success()` semantics with skipped `needs` (rule-54 note, unverified); the first real run of the stage branch settles it.

## Planned branches

1. The interim: `since_run` failed-only rounds for every branch (759). Branch not named yet; the coordinator names it.
2. `plan.toml` and its JSON outputs (B4b), after `crates/devkit-settings` (SR1) of ADR 0129.
3. About 2 to 3 dynamic-workflow branches (759), replacing B5, B6, B6b and the failed-first step.
