# Amendment to ADR 0116 (2026-12-21): the switch counts green counting landing runs, not train runs

- Status: **Proposed** (decision 736 B2 of 2026-12-21). Amends ADR 0116 §8 and its "Shadow accounting" paragraph.
- Related: ER-8, ER-15, ER-41; docs/test-cache.toml (`[switch]`); `tools/paddock-dev/src/test_cache/config.rs`.

## What changed

ADR 0116 §8 turns reuse on after "the first two green train runs with zero soundness findings". Trains were abolished (decision 709), so no
train run could ever be recorded and the cache stayed in shadow mode: every landing reran every test. The mechanism had already moved: `ci test-cache
shadow-run` accepts a green `ci.yml` run whose role is `Landing` (the counting `./dev land` run of the exact merged commit), never a trial, a
rerun round or a narrowed run, and counts it clean when its record steps show findings 0 and matched targets above 0.

The switch is now two such runs, recorded by id in `docs/test-cache.toml`: landing runs 11340 and 11379 (matched 151 and 151, passed 151 and 151,
findings 0 and 0). The old entry 9180 came from a train run and is no longer counted. Once the list holds two ids the mode is on and stays on:
the switch flips once.

## Unchanged

Trust rules: CI reuses only results CI made, keyed by system, toolchain, inputs and settings; an input it cannot key runs the test; the nightly
and a tag run everything fresh; `no_test_cache` entries stay uncached. After this lands, the next landing shows cache hits (decision 845) in the line `test-cache lookup: reused R of N; ran because: ...` of
its plan job and record steps with R above 0, and in the Tests step's notice `nextest leaves out the packages with a reusable pass`. The
`test-cache shadow: matched M, passed P` line is no evidence of a hit: with reuse on, a reused target does not run, so P stays below M.

## Added with the review of the switch (2026-12-21)

- **The key carries the CI settings** (schema 3): the text of the `ci.yml` jobs that run for the workspace's project, the local actions they
  run and their files, the CI kit (`conformance/ci`) and the tool pins (`rust-toolchain.toml`, `.nvmrc`), by one function
  (`test_cache/settings.rs`) that the plan and the record side both call. Settings that cannot be read leave a target blind.
- **The host OS build is compared** (amends D5): a record counts only on the build of the runner that reads it. A runner reading its own class
  compares with its own `uname -sr`; a plan job reading another class compares with `runner_builds` of `docs/test-cache.toml`, and a class
  with no entry is undecided and runs. Until the macOS and Windows entries are declared from a record step's log line, only the Linux class is
  reused by the plan.
- **`shadow-run` reads red landing runs.** Recording a run lists the finished landing runs of `ci.yml` between the first recorded run and this
  one, red ones included, and refuses the switch when any shows a matched target that failed (ER-41, "no finding in between"). A red run with no
  shadow line is not measured.
