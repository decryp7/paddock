# 0133. paddock-dev's tests declare what they read through one function, and the test cache keys each test on what it declared

- Status: Proposed (decision 787 of 2026-12-19). Written to supersede ADR
  [0125](0125-paddock-devs-tests-always-run-and-the-crate-is-layered-before-any-split-by-area.md) D1 and D2 (the permanent exclusion and the
  rejected tree key); 0125's (e), the layer check, and (a), the crate split, stand. It carries out decision 736 (4) of ADR 0132 ("paddock-dev
  leaves the never-cached list once it is tree-keyed"), whose amendment to 0125 asks that "the design of this item must answer" 0125's three
  reasons. The user picks an option and a scope (§Questions); until then nothing changes and paddock-dev stays on `no_test_cache`.
- Enforcing checks (ER-6), all **not built yet**: the root-reader lint (WP-1, report-only first, ER-41); the Linux read fence and its
  positive control (WP-2); the per-test pass-set tests and the key controls (WP-3); the shadow switch of `docs/test-cache.toml` (WP-4, two
  clean shadow runs recorded by run id). Built on main and relied on: the reads extractor (`tools/paddock-dev/src/repo_model/reads.rs`),
  `./dev ci test-cache blind`, C179 (report-only), the test cache in shadow mode (`green_runs = [9180]`).
- Related: ADR [0116](0116-a-test-target-whose-inputs-did-not-change-reuses-its-pass.md) (the test cache),
  [0117](0117-the-repository-graph-is-the-one-model-and-every-plan-is-a-query.md) (node input hash),
  [0121](0121-whole-repository-tests-declare-a-cost-class-and-nextest-budgets-each-class-in-one-place.md) (the `graph_`, `tree_`, `live_`
  classes), 0125, 0132 (on branch `docs/adr-foundation-2026-12-18`, not on main when read: run once per input, host fingerprint B8);
  ER-8, ER-22, ER-33, ER-37, ER-41, ER-44, ER-21.
- Evidence heads (ADR 0091), read 2026-12-19: `origin/main` = `f34090ff7c69c0e6ecdd03976b4b7460997470f1`;
  `origin/docs/adr-foundation-2026-12-18` = `cf4abd2a8ff58c6d5d448acfd60b14302ab83bcc` (ADRs 0128 to 0132 and the 0125 amendment);
  `origin/docs/adr-foundation-2` = `f6d627c6de1ec8f7758cc0f74a311a38f434c407`. Decision 773 (declared text readers in all languages) was
  searched for in `docs/` of main and of every origin branch and not found; this ADR does not rely on it.
- Shipped code: none. `git tag --contains 2958e64c32` (the commit that added `test_cache/mod.rs`) is empty.
- Measurements: [docs/benchmarks.md](../benchmarks.md), "paddock-dev blind reads and how often a change reaches it without changing its code
  (2026-12-19)" (rule 48). Test times are 0125's (runs 9212 and 9180); none were re-read.

## Context

The test cache keys a target on its Cargo package's node hash (`test_cache/key.rs`: schema, epoch, runner class, profile, filter, target id,
node hash). A crate whose sources hold a read the extractor cannot resolve is blind and never reused (`Why::Blind`). paddock-dev is also on
`no_test_cache` (decision 113). Today `./dev ci test-cache blind --workspace tools/paddock-dev` reports **249 blind sites** in 177 files (C179's
first count was 143 on 2026-11-27): `current_dir` 57, `/../..` joins to the root 54, `CARGO_MANIFEST_DIR` outside a literal chain 37,
`.ancestors()` 36, `git ls-files` 31, non-literal joins 10, environment-built paths 8, `current_exe` 8, `home_dir` 4, others 4. 129 are in test
files and 120 in production code. **30 files define their own `fn repo_root`.** The class grows: that is a missing shared function (ER-21, ER-22).

ADR 0125 rejected a split by test name for three reasons. This design must answer each:

1. **Unprefixed tests read repository-wide files**, so a name proves nothing about what a test reads.
2. **The verdict is per package**, so one package's tests cannot be split into targets that pass or fail apart.
3. **A whole-tree key never hits**, because the tree id changes on every commit.

There is a fourth limit that 0125 did not state and that no design removes: **every test binary links all of `src`**, so every test's key must
hold the package's code. A change to paddock-dev's code reruns all of its tests. Since 2026-11-19, **81% of train members (320 of 395) and 79%
of train landings changed that code** or a path dependency. Of the other 75 members, the planner sent 25 to the paddock-dev job (workflow files
through the `ci-files-planner` input, `docs/gates.toml`, app manifests). So reuse is possible in about **7% of the runs that reach paddock-dev**
(25 of 345) until the crate is split (0125 (a)).

## Common practice (ER-37)

| Practice | Source | What it says for us |
|---|---|---|
| Bazel sandboxes each action so it sees only declared inputs: "This prevents the action from accidentally using any input files that are not declared." Strategies: `linux-sandbox` (namespaces), `darwin-sandbox`, `processwrapper-sandbox` | <https://bazel.build/docs/sandboxing> (read 2026-12-19) | enforcement by failure, not by review: an undeclared read breaks the test |
| Bazel declares a test's run-time files in `data` ("Files needed by this rule at runtime"); a test tagged `external` "will be unconditionally executed (regardless of `--cache_test_results` value)" | <https://bazel.build/reference/be/common-definitions> (read 2026-12-19) | per-test declared reads; an always-run set by a declared tag, not by a name |
| Buck2 treats local execution as "a special case of remote execution" and caches actions by digest; its pages read here say nothing on enforcing undeclared reads locally | <https://buck2.build/docs/about/why/>, <https://buck2.build/docs/concepts/glossary/> (read 2026-12-19) | hermeticity comes from remote execution; locally it is trusted, not checked |
| Pants runs each process in a temporary sandbox holding only its input digest and caches results by that digest | from knowledge; the Pants pages tried returned 404 on 2026-12-19 | the snapshot-sandbox option (C) |
| BuildXL observes file accesses (Detours on Windows, libc interposing and eBPF on Linux) to "block access to disallowed paths" and for "post-execution rule enforcement" | <https://github.com/microsoft/BuildXL/blob/main/Documentation/Specs/Sandboxing.md> (read 2026-12-19) | the tracing option (B) |
| Gradle: "A task can only be loaded from the cache if it has stable task inputs"; the key holds the task inputs' names and values | <https://docs.gradle.org/current/userguide/build_cache_concepts.html> (read 2026-12-19) | declare, then key; Gradle does not enforce |
| nextest runs "process-per-test" and has no result cache; cargo has none either (cargo issue 10673, ADR 0116) | <https://nexte.st/docs/design/why-process-per-test/> (read 2026-12-19) | a per-test fence can wrap each test process; a Rust project without our cache simply runs its tests |
| nextest wrapper scripts wrap each test command, chosen by filterset and platform; "Experimental", since 0.9.98, `experimental = ["wrapper-scripts"]` | <https://nexte.st/docs/configuration/wrapper-scripts/> (read 2026-12-19) | where the Linux fence is applied |
| Landlock lets "any process, including unprivileged ones, … securely restrict themselves"; Linux 5.13 and later, if enabled in the kernel | <https://docs.kernel.org/userspace-api/landlock.html> (read 2026-12-19) | an unprivileged read fence on the Linux runner, no container |

Common practice for a Rust crate is to run all its tests every time (no result cache). Everything below is cost beyond that, so the user
decides the cost (ER-37: over 1 agent-day).

## Options

Ranked. Gains are for paddock-dev's test step in runs that reach it, before the crate split; §Expected gain shows the arithmetic.

| | What | Answers 1, 2, 3 | Gain now | Cost (agent-days) | Holds for years? |
|---|---|---|---|---|---|
| **(A) Declared reads, a Linux read fence, per-test pass sets** (recommended) | one function reaches the repository and declares what a test reads; a lint makes it the only way; on Linux a Landlock wrapper denies every undeclared read under the root; the key per declaration group holds the declared files' blob ids; records are per-test pass sets | 1: the declaration, not the name, decides, and an undeclared read fails on Linux. 2: per-test verdicts. 3: no tree key; a test that reads the tree declares `Whole` and always runs | about 2 to 3% of Linux test time; about 0 on macOS and Windows | 6.5 to 9.5 | yes: the fence is kernel-enforced and the lint keeps new code on the one function |
| (B) as (A), with a tracer instead of the fence | same declarations; a nightly Linux run under `strace` or an `LD_PRELOAD` tracer compares opened paths with the declarations | 1 is answered a day late: an undeclared read is found by the nightly, after reuse may have used it | as (A) | 7.5 to 10.5 | yes, but detection lags reuse by up to a day |
| (C) snapshot sandbox (Pants-style) | the function copies the declared files into a fresh root (a git repository when git is declared) and the test runs there | 1 on every OS, by construction | as (A), plus macOS and Windows tests that read declared files | 12 to 18 | yes, but slower tests (copies, git fixtures) and a large migration |
| (D) keep always-run (0125 D1) | nothing changes | not needed | 0 | 0 | yes |
| (Q) the quick option: one crate-level `test-reads` (C179's existing path) with the whole-repository classes filtered out by name | **no**: reason 1 stands (a name proves nothing), and a glob list that covers `git ls-files` is `**`, which never hits | 0 sound | 0.5, then a rewrite into (A) or a false pass later | no |

**Recommended: (A), in two stages.** Stage 1 (WP-1, WP-2) makes reads declared and enforced. It is worth having on its own: it removes the 30
copies of `repo_root` and the growing blind class, and the same fence can check the 47 crates that declared `test-reads` by hand. Stage 2
(WP-3, WP-4) turns the cache on for paddock-dev in shadow mode and measures the real hit rate before the switch. **Fallback: (D).** If the user
does not want to pay for a 3% gain now, keep always-run, do Stage 1 when the crate split (0125 (a)) is scheduled, and Stage 2 with it: the split
is what makes the per-test key pay (0125's replay of (c): 7 to 13% of a train run, 16 to 27 points of a member run, possible only with sound
read declarations).

## Decision (proposed)

1. **One function reaches the repository from a test** (ER-22). `paddock_testkit::repo::root(Reads)` returns the repository root and records
   what the test reads: `Reads::Paths(&[globs])` (repository-relative, literal), `Reads::None` (the test only uses fixtures it makes), or
   `Reads::Whole` (it lists the tree, runs git or `cargo metadata` on the real repository, or runs the conformance line). It also sets
   `PADDOCK_TEST_READS` for child processes, so a test that starts `./dev` passes its declaration on. The 30 local `repo_root` copies go.
2. **A lint makes it the only way** (WP-1). The reads extractor already finds the 249 sites. In test code (`#[cfg(test)]` modules and
   `tests/`), every one of them becomes a finding unless it is the shared function; the declaration's globs must be literals (the extractor
   reads them, like `test-reads` today). Production code keeps its sites (it is given a root or finds one); what a test reaches through them is
   caught by item 3.
3. **On Linux, an undeclared read fails the test** (WP-2). A nextest wrapper script (Linux only) runs each test under a Landlock rule set that
   allows reads everywhere outside the repository root and, inside it, only the package folder (the test's working folder and its code, already
   in the key) and the files the test declared. The declaration is read before the test starts from a list the lint writes (test name to
   globs), so the fence does not trust the test's own code. `Whole` tests run unfenced. A read through production code (`current_dir`,
   `git rev-parse`, `ancestors`) that the test did not declare is denied and the test fails with the path named. A kernel without Landlock, or
   a fence that cannot be set up, makes every test of that run "not measured" for reuse (ER-33): they run and nothing is stored.
4. **Which tests always run** (Bazel's `external`). A test runs every time and is never stored when it: declares `Whole`; is a `live_` or
   `build_` test (network, compilers); reads a machine path (`home_dir`, an environment-built path), declared as `Whole`; or **does not run on
   Linux** (macOS-only and Windows-only tests: the fence is Linux-only, so their declarations are not enforced). Since decision 114 the macOS
   and Windows legs run mostly OS-specific tests, so those legs gain about nothing.
5. **The key per declaration group** (WP-3). Tests with the same declaration form a group. A group's key is
   `digest(schema, epoch, runner class, host fingerprint, profile, group id, package node hash, sorted (path, blob id) of the files its globs
   match at HEAD)`. The host fingerprint is ADR 0132's B8 (OS, architecture, `rustc -vV`, nextest and git versions, the CI image digest);
   it is a prerequisite and is not built twice. Blob ids come from one `git ls-tree` per run. A dirty declared file makes the group run and
   not be stored. No key holds the whole tree.
6. **Per-test verdicts, stored as pass sets** (WP-3). The judge reads each test's own line from the nextest log (one reader,
   `nextest_log`): only a first-try `PASS` counts; flaky, retried and not-seen tests are not passes. A record is the set of tests that passed
   under a group key in one run. A lookup unions the sets of trusted records for that key, so partitions (`hash:k/n`) and OS scoping each add
   their share and none credits another. The run's filterset is the selected tests minus the reused ones.
7. **Rollout through shadow mode** (WP-4). `crate:tools/paddock-dev` leaves `no_test_cache` in shadow only: every test still runs, and a
   reused-would-be test that then fails is a soundness finding. The switch is on after two clean train runs recorded by run id, as for every
   target. Removing the entry weakens CI, so that change needs the user's approval in it (the rule of `docs/test-cache.toml`). The nightly and
   tags run everything fresh (ADR 0132 item 3): they stay the net for a key that misses an input.

What this removes: 0125 D1's permanent exclusion; the 30 `repo_root` copies; the blind class in test code (the lint blocks new sites). What it
adds: one testkit module, one lint rule, one Linux wrapper, per-test records. One in, one out: the lint replaces C179's crate-level view for
paddock-dev (C179 keeps the other crates until they move to the function).

## Expected gain

Estimated from the churn above and 0125's times, not measured; WP-4's shadow runs measure it.

- **Runs where reuse can happen:** about 7% of member runs that reach paddock-dev (25 of 345); trains similar (79% change the code).
- **Share reusable in such a run (Linux):** at most the 44% of time outside the whole-repository classes, less the tests that read the changed
  file. Estimate 30 to 40%.
- **Net:** about 2 to 3% of paddock-dev's Linux test time across runs, roughly 6 to 9 s of a 300 s step on average. On macOS and Windows
  about 0 (item 4). This is small. The larger value is soundness and the crate split: with sound per-test reads, 0125 (a)'s per-crate code
  keys can reuse tests, which today they cannot.

## Work packages

| WP | What | Enforcing check | Size |
|---|---|---|---|
| WP-1 | `paddock_testkit::repo` (root, `Reads`, `PADDOCK_TEST_READS` for children); the 30 copies and the 129 test-file sites move to it; the lint over test code, with a positive control (a test with `CARGO_MANIFEST_DIR/../..` goes red); the test-to-globs list generated (ER-40) | the lint, report-only until its first green run, then blocking (ER-41) | 2.5 to 3.5 d |
| WP-2 | the Linux wrapper: a small binary that applies Landlock and runs the test; `experimental = ["wrapper-scripts"]` in `tools/paddock-dev/.config/nextest.toml`, Linux only; the fence's own positive control (a test that reads an undeclared file fails, one that declares it passes) | the positive control in CI's Linux leg; "not measured" when the kernel has no Landlock | 1.5 to 2 d |
| WP-3 | group keys over declared blob ids and the B8 fingerprint; per-test pass sets in the store; the per-test judge; the run filterset; the always-run set of item 4 | key controls: a change to a declared file changes only its group's key; a docs change outside every declaration changes none; an unhashable glob is not measured; a flaky test is never in a pass set | 2 to 3 d |
| WP-4 | shadow for paddock-dev; two clean train runs; the measured hit rate in docs/benchmarks.md; the switch | `docs/test-cache.toml` `green_runs` (C177) | 0.5 to 1 d |
| prerequisite | ADR 0132 B8, the host fingerprint (`feat/host-fingerprint`) | its own | not counted here |

**Total: 6.5 to 9.5 agent-days** (Stage 1: 4 to 5.5; Stage 2: 2.5 to 4). Each WP is its own branch (ER-56); WP-1's migration of test files is a
refactor and lands apart from the lint's switch to blocking.

## Risks

- **Undeclared state outside the repository** (`HOME`, git's global config, environment variables) is not fenced. Mitigation: the host
  fingerprint; tests that read such state declare `Whole`; the fresh nightly.
- **The fence's rule set** must allow the toolchain, the build folder and the temp folder, all outside the root on CI. A runner whose build
  folder sits inside the checkout would need it allowed by name.
- **nextest wrapper scripts are experimental.** A nextest upgrade may change them; the positive control shows it at once. Without the feature,
  the fence can be applied by the test harness of `paddock-testkit-start` instead (more code).
- **Long filtersets.** Thousands of `test(=name)` terms in one filterset are not measured; the fallback is grouping by test module and
  filtering by module path.
- **Small gain before the crate split**, said above.

## Questions for the user

1. Option: (A) in two stages, (A) Stage 1 only now and Stage 2 with the crate split, or (D) keep always-run?
2. The cost is 6.5 to 9.5 agent-days beyond common practice (Rust projects keep no test cache) for about 2 to 3% of paddock-dev's Linux test
   time now. Is that worth it before the crate split?
3. May macOS-only and Windows-only tests stay always-run (no fence there), or should option (C)'s snapshot sandbox cover them later?
4. Removing `crate:tools/paddock-dev` from `no_test_cache` (shadow first) weakens CI and needs your approval in that change: agree in
   principle now?

## Not checked

- Per-test times were not re-read; the 30 to 40% reusable share is an estimate from 0125's class shares.
- Whether the Linux runner's kernel has Landlock enabled, and the CI's pinned nextest version (local is 0.9.154).
- Which production sites tests actually reach: the fence finds them; no test was run under it.
- Long filtersets in nextest: not measured.
- A member's diff is its merge commit's diff to the train, not its trial's diff to main.
