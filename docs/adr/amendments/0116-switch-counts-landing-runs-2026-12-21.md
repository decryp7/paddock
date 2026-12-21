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

"An input the key does not see" happened twice (the job text, then the header and the exported variables), so the class is removed, not
listed again by hand (ER-21).

- **The key carries the CI settings** (schema 3, kept in 4): the text of the `ci.yml` jobs that run for the workspace's project, the workflow's
  header (its own `env:`), the local actions they run and their files, the CI kit (`conformance/ci`) and the tool pins (`rust-toolchain.toml`,
  `.nvmrc`), by one function (`test_cache/settings.rs`) that the plan and the record side both call. A settings file that cannot be read is an
  error, and the target is then blind.
- **The key sees what the tests get** (schema 4; Bazel's action environment practice). The plan job is not the process that starts nextest, so
  it cannot hash the environment the tests start with. The leg's Tests step does, at the launch: `ci test-cache launch` digests its own
  environment less a short declared list of variables that differ in every run (`test_cache/launch_env.rs`: run id, SHA, attempt, tokens, temp
  paths, the slot's folders), writes the digest to a file for the record step, and leaves out only the packages whose record carries the same
  digest (`plan::kept`). One function makes the digest on both sides. It covers the header `env:`, a job's and a step's `env:`, every
  `GITHUB_ENV` export of an action, the image's and the runner's variables, and a change of the dev tool's own environment, in one place. A
  record or a reader with no digest is never reused. A variable that differs in every run and is missing from the list only costs reuse (the
  shadow line says `matched 0`); it is added to the list by a change that names the CI run and job it was read from (ER-62).
- **Host classes are not reused** (replaces the OS build comparison of D5 that an earlier commit of this branch added): only `Linux-X64`, whose
  tools the CI image pins, is planned and trusted. macOS and Windows are hosts whose OS build, compiler and SDK nobody pins; a `uname -sr`
  comparison would have looked like a guard and not been one. Host reuse would need the `sw_vers` build and the clang version on macOS, and
  the UBR plus the MSVC and SDK versions on Windows, each observed on the reading runner, in the key, with a positive control that a changed
  one misses. A leg with a package list (hostTests) is left alone: it cannot add back a package whose environment differs.
- **`shadow-run` reads the whole window.** Recording a run lists every run between the first recorded run and this one, whatever its
  workflow (the nightly has record steps too) and however it ended, and refuses the switch when any shows a matched target that failed
  (ER-41, "no finding in between"). One rule: every run in the window is fully read, or the window is not measured (ER-33). Not fully read
  means: a run not finished, a rerun (attempt above 1), a job list or log that cannot be read, a job with a record step that did not pass and
  printed no shadow line, and a `docs/test-cache.toml` that cannot be read. The run being recorded must not be a rerun either.

## Evidence read, and the status of what this relies on (ADR 0091, ADR 0096)

Heads read: origin/main `629164afca`; the branch `perf/test-cache-switch-on` at the commit that carries this file. Live evidence: landing runs
11340 and 11379 (matched 151 and 151 each, findings 0), read by `ci test-cache shadow-run`; the line of the run that this change's binary read
is in the body of the commit that records it, or the register is left unchanged.

| Relied on | Status |
| --- | --- |
| `ci test-cache shadow-run`, `plan`, `record`, the `Landing` role of `ci_runs::role` | built, on origin/main `629164afca` |
| `docs/test-cache.toml` `[switch]` rule (on at two distinct runs) and its test | held on `perf/test-cache-switch-on` |
| Settings digest (`settings.rs`), launch environment (`launch_env.rs`, `ci test-cache launch`), host-class rule, window rule | held on `perf/test-cache-switch-on` |
| The Tests steps' `launch` call and the record steps' `--launch-env-file` in `ci.yml` | held on `perf/test-cache-switch-on`; not yet run in CI |
| A live landing showing `reused R of N` with R above 0 (decision 845) | not built: measured on the first landing after this lands |

Status stays **Proposed**: the user decides, by his own script (decisions 767 and 768).
