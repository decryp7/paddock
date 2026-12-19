# 0133. paddock-dev's tests declare what they read through one function, and the test cache keys each test on what it declared

- Status: Proposed (decision 787 of 2026-12-19). Written to supersede ADR
  [0125](0125-paddock-devs-tests-always-run-and-the-crate-is-layered-before-any-split-by-area.md) D1 and D2 (the permanent exclusion and the
  rejected tree key); 0125's (e), the layer check, and (a), the crate split, stand. It carries out decision 736 (4) of ADR 0132 ("paddock-dev
  leaves the never-cached list once it is tree-keyed"), whose amendment to 0125 asks that "the design of this item must answer" 0125's three
  reasons. Revision 2: the coordinator relayed the choice "Stage 1 now, Stage 2 with the crate split", and that the proof must be the same on
  every OS ("Make it generic. Why is it linux only?", ER-62); revision 1's Linux-only Landlock fence is now an optional speed-up behind a port.
  Until Stage 2 lands, paddock-dev stays on `no_test_cache`.
- Enforcing checks (ER-6), all **not built yet**: the root-reader lint (WP-1, report-only first, ER-41); the snapshot check of declared reads
  and its positive control on macOS, Linux and Windows (WP-2); Stage 2's key controls and pass-set tests (WP-3); the shadow switch of
  `docs/test-cache.toml` (WP-4, two clean shadow runs recorded by run id). Built on main and relied on: the reads extractor
  (`tools/paddock-dev/src/repo_model/reads.rs`), `./dev ci test-cache blind`, C179 (report-only), the test cache in shadow mode
  (`green_runs = [9180]`), the test scratch root (`docs/adr/NEW-test-scratch-root.md`).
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
| Bazel sandboxes each action so it sees only declared inputs: "This prevents the action from accidentally using any input files that are not declared." Strategies: `linux-sandbox` (namespaces), `darwin-sandbox`, and `processwrapper-sandbox`, a generic one built from symlinks | <https://bazel.build/docs/sandboxing> (read 2026-12-19) | the generic strategy is a folder holding only the declared inputs; the OS ones are faster variants. Our snapshot check is the generic one |
| Bazel declares a test's run-time files in `data` ("Files needed by this rule at runtime"); a test tagged `external` "will be unconditionally executed (regardless of `--cache_test_results` value)" | <https://bazel.build/reference/be/common-definitions> (read 2026-12-19) | per-test declared reads; an always-run set by a declared tag, not by a name |
| Buck2 treats local execution as "a special case of remote execution" and caches actions by digest; the pages read say nothing on enforcing undeclared reads locally | <https://buck2.build/docs/about/why/>, <https://buck2.build/docs/concepts/glossary/> (read 2026-12-19) | hermeticity comes from remote workers that only receive the declared inputs: a snapshot, not a fence |
| Pants runs each process in a temporary sandbox folder holding only its input digest, and caches results by that digest | from knowledge; the Pants pages tried returned 404 on 2026-12-19 | the snapshot model, on every OS Pants supports |
| BuildXL observes file accesses (Detours on Windows, libc interposing and eBPF on Linux) to "block access to disallowed paths" and for "post-execution rule enforcement" | <https://github.com/microsoft/BuildXL/blob/main/Documentation/Specs/Sandboxing.md> (read 2026-12-19) | one tracer per OS is a large, separate engineering effort; the tracing option (B) |
| Gradle: "A task can only be loaded from the cache if it has stable task inputs"; the key holds the task inputs' names and values | <https://docs.gradle.org/current/userguide/build_cache_concepts.html> (read 2026-12-19) | declare, then key; Gradle does not enforce |
| nextest runs "process-per-test" and has no result cache; cargo has none either (cargo issue 10673, ADR 0116) | <https://nexte.st/docs/design/why-process-per-test/> (read 2026-12-19) | a Rust project without our cache simply runs its tests |
| Landlock lets "any process, including unprivileged ones, … securely restrict themselves"; Linux 5.13 and later, if enabled in the kernel | <https://docs.kernel.org/userspace-api/landlock.html> (read 2026-12-19) | an unprivileged read fence, Linux only |
| macOS: "The sandbox-exec command is DEPRECATED" (`man sandbox-exec`, macOS 27.2.1); its profile language is not documented by Apple | the local man page, read 2026-12-19 | a Seatbelt fence works today but rests on a deprecated, undocumented interface |
| Windows AppContainer: "Read-write access can be granted to specific persistent files … Read-only access is less restricted" | <https://learn.microsoft.com/en-us/windows/win32/secauthz/appcontainer-isolation> (read 2026-12-19) | AppContainer does not deny reads of one folder without changing its ACLs; a minifilter driver can, but it needs a signed kernel driver and elevation (ER-14) |

**Why revision 1's fence was Linux-only.** Landlock is a Linux security module. It is the one unprivileged, documented way to deny reads under
one folder to a process and its children. macOS has `sandbox-exec` (Seatbelt), which works but is deprecated and its profile language is
private. Windows has no unprivileged equivalent: AppContainer mainly limits writes and needs ACL changes on the files, and a filter driver needs
a signed kernel driver and elevation, which tests may not use (ER-14). So a fence is three different mechanisms of three different strengths,
and on Windows there is none. A proof that is the same on every OS cannot be a fence; it has to be a snapshot.

Common practice for a Rust crate is to run all its tests every time (no result cache). Everything below is cost beyond that, so the user
decides the cost (ER-37: over 1 agent-day).

## Options

Ranked. Gains are for paddock-dev's test step in runs that reach it, before the crate split; §Expected gain shows the arithmetic.

| | What | Answers 1, 2, 3 | Gain now | Cost (agent-days) | Same on every OS? |
|---|---|---|---|---|---|
| **(A) Declared reads, a snapshot proof, per-test pass sets** (recommended) | one function reaches the repository and declares what a test reads; a lint makes it the only way; a snapshot check runs each declared test in a scratch checkout that holds only its declared files and proves the declaration; in Stage 2, only snapshot runs write pass records, keyed per declaration group on the declared files' blob ids | 1: the declaration, not the name, decides, and a test that needs an undeclared file fails in its snapshot. 2: per-test verdicts. 3: no tree key; a test that reads the tree declares `Whole` and always runs | Stage 1: none (soundness only). Stage 2: about 2 to 3% of the test time on each OS | Stage 1: 5 to 7; Stage 2: 2.5 to 4 | yes |
| (A+F) as (A), plus OS read fences behind one port | Landlock on Linux, Seatbelt on macOS, none on Windows; a fenced run fails on the first undeclared read, in the normal test run | as (A); the fence only finds a missing declaration sooner | as (A) | (A) plus 1 to 1.5 for Linux, 1 to 2 for macOS | no, so never the proof: an optional speed-up |
| (B) as (A), with a read tracer instead of the snapshot | strace or eBPF on Linux, `fs_usage`/DTrace (root) on macOS, ETW on Windows | 1, on each OS with a tracer | as (A) | 10 to 15 | no: three tracers, two need elevation |
| (C) a full hermetic sandbox for every test run | every test run (not only the proof) happens in its snapshot | 1, by construction | as (A) | 12 to 18 | yes, but every run pays the copy |
| (D) keep always-run (0125 D1) | nothing changes | not needed | 0 | 0 | yes |
| (Q) the quick option | one crate-level `test-reads` (C179's existing path), the whole-repository classes filtered out by name | **no**: reason 1 stands (a name proves nothing), and a glob list that covers `git ls-files` is `**`, which never hits | 0 sound | 0.5, then a rewrite into (A) or a false pass later | yes, but unsound |

**Recommended: (A), in two stages** (the choice relayed in revision 2). Stage 1 (WP-1, WP-2) now: the function, the lint and the snapshot proof on all three OS. It
removes the 30 copies of `repo_root` and the growing blind class, and the same proof can check the 47 crates that declared `test-reads` by
hand. Stage 2 (WP-3, WP-4) with the crate split (0125 (a)): the split is what makes per-test keys pay (0125's replay of (c): 7 to 13% of a
train run, 16 to 27 points of a member run). **The fences (A+F) are optional**, built only if the snapshot check is too slow per change. **Fallback:
(D).**

## Decision (proposed)

1. **One function reaches the repository from a test** (ER-22). `paddock_testkit::repo::root(Reads)` returns the repository root and records
   what the test reads: `Reads::Paths(&[globs])` (repository-relative, literal), `Reads::None` (the test only uses fixtures it makes), or
   `Reads::Whole` (it lists the tree, runs git or `cargo metadata` on the real repository, or runs the conformance line). It sets
   `PADDOCK_TEST_READS` for child processes, so a test that starts `./dev` passes its declaration on. The 30 local `repo_root` copies go.
2. **A lint makes it the only way, on every OS** (WP-1). The reads extractor already finds the 249 sites. In test code (`#[cfg(test)]` modules
   and `tests/`) each becomes a finding unless it is the shared function; `env!("CARGO_MANIFEST_DIR")` in test code is allowed only inside it.
   The declaration's globs must be literals. The lint writes one generated list, test name to declaration (ER-40). This is the per-commit
   guarantee: it runs in the push gate and CI on every OS.
3. **A snapshot proves each declaration, the same way on every OS** (WP-2). `./dev ci test-reads prove` does, for one OS:
   - builds the test binaries once in a scratch checkout it owns (ER-51; under the test scratch root, never the author's worktree);
   - lists the tests once (`cargo nextest list --message-format json`) and groups them by declaration;
   - for each group: moves the scratch checkout aside (one rename), makes a folder at the same path holding only the group's declared files
     (from HEAD, one `git archive` or `git cat-file --batch`), the test's package folder (its working folder and its sources, already in the
     key) and the fixed list of what the test kit needs; runs the group's tests from their binaries (`--exact`, one process per binary and
     group) in that folder; then puts the checkout back;
   - a test that fails there and passes in the full tree is a finding: "it reads something it did not declare". A flaky test is FLAKY (ER-12),
     a group that could not be set up is not measured (ER-33), never a pass.
   Because the folder sits at the checkout's own path, paths compiled into the binaries (`env!("CARGO_MANIFEST_DIR")`) point into the snapshot
   too, so they cannot reach the full tree. `Whole` tests are not snapshotted: they always run.
4. **Where the proof runs.** Per change: the groups of the tests a change touched (a test file, or its declaration) on the OS legs that run
   them, beside the normal test step. Nightly: every group on every OS (the nightly runs fresh, ADR 0132 item 3). In Stage 2, **only a
   snapshot run writes a pass record**, so every reused pass was produced with only the declared files present.
5. **Optional fences behind one port.** A `ReadFence` port (Landlock on Linux, Seatbelt on macOS, no Windows adapter) may fail an undeclared
   read during the normal test run. It is a faster signal, never the proof: a run without a fence is not weaker, and no record depends on it.
6. **Which tests always run** (Bazel's `external`): `Whole`; `live_` and `build_` tests (network, compilers); a test that reads a machine path
   (`home_dir`, an environment-built path), which declares `Whole`. Every other test, on every OS, can be proven and, in Stage 2, reused.
7. **Stage 2, with the crate split** (WP-3, WP-4). A group's key is `digest(schema, epoch, runner class, host fingerprint, profile, group id,
   package node hash, sorted (path, blob id) of the files its globs match at HEAD)`. The host fingerprint is ADR 0132's B8 (a prerequisite,
   not built twice). The judge reads each test's own line (one reader, `nextest_log`): only a first-try `PASS` counts. A record is the set of
   tests that passed under a group key in one snapshot run; a lookup unions trusted records, so partitions and OS scoping each add their share.
   `crate:tools/paddock-dev` leaves `no_test_cache` in shadow first (a weakening: the user approves it in that change), and the switch comes
   after two clean train runs. The nightly and tags run everything fresh.

What this removes: 0125 D1's permanent exclusion; the 30 `repo_root` copies; the blind class in test code. What it adds: one testkit module,
one lint rule, one snapshot command. One in, one out: the lint replaces C179's crate-level view for paddock-dev, and the snapshot check can
replace the hand-written `test-reads` lists of the other crates once they move to the function.

## Expected gain

Stage 1 buys soundness, not time: the declarations are true on every OS, which is what the crate split needs before it can reuse anything.
Stage 2, estimated from the churn above and 0125's times (WP-4's shadow runs measure it):

- **Runs where reuse can happen:** about 7% of member runs that reach paddock-dev (25 of 345); trains similar (79% change the code).
- **Share reusable in such a run:** the tests outside `Whole`, `live_` and `build_`, less those reading the changed file. Linux: at most the
  44% of time outside the whole-repository classes, estimate 30 to 40%. macOS and Windows: their legs run mostly OS-specific tests, which
  are now provable too, estimate 50 to 70%.
- **Net before the split:** about 2 to 3% of the Linux step and 3 to 5% of the macOS and Windows steps. After the split, per 0125's replay.

## Cost of the generic proof

The snapshot check costs, per OS, one extra build of the test binaries in the scratch checkout (incremental and through sccache), one copy of
the declared files and the package folder per group, and the group's test time. A rough estimate, not measured: 30 to 60 groups, a few MB
each, under a minute of copying, plus about the normal test time of the proven tests. Per change only the touched groups run, usually one to
three. The nightly runs all groups on every OS. It needs no elevation, no kernel feature and no experimental nextest feature.

## Work packages

| WP | What | Enforcing check | Size |
|---|---|---|---|
| WP-1 (Stage 1) | `paddock_testkit::repo` (root, `Reads`, `PADDOCK_TEST_READS` for children); the 30 copies and the 129 test-file sites move to it (a refactor, its own branch, ER-56); the lint over test code, with a positive control (a test with `CARGO_MANIFEST_DIR/../..` goes red); the generated test-to-declaration list | the lint, report-only until its first green run, then blocking (ER-41) | 2.5 to 3.5 d |
| WP-2 (Stage 1) | `./dev ci test-reads prove` on macOS, Linux and Windows: the owned scratch checkout, the per-group snapshot at the checkout's own path, runs from the binaries, findings and not measured; per-change selection in the OS legs; every group in the nightly | its positive control on each OS: a test that reads an undeclared file fails in the snapshot and passes in the full tree; one that declares it passes in both; a budget test for the git and copy starts per group (rule 85) | 2.5 to 3.5 d |
| WP-2F (optional) | the `ReadFence` port, a Landlock adapter, then a Seatbelt adapter | each adapter's positive control; never a record | 1 to 1.5 d each |
| WP-3 (Stage 2) | group keys over declared blob ids and the B8 fingerprint; per-test pass sets written only by snapshot runs; the per-test judge; the run filterset | key controls: a change to a declared file changes only its group's key; a docs change outside every declaration changes none; an unhashable glob is not measured; a flaky test is never in a pass set | 2 to 3 d |
| WP-4 (Stage 2) | shadow for paddock-dev; two clean train runs; the measured hit rate in docs/benchmarks.md; the switch | `docs/test-cache.toml` `green_runs` (C177) | 0.5 to 1 d |
| prerequisite | ADR 0132 B8, the host fingerprint (`feat/host-fingerprint`) | its own | not counted here |

**Cost: Stage 1, 5 to 7 agent-days** (revision 1's Linux-only Stage 1 was 4 to 5.5: the generic proof adds about 1 to 1.5). **Stage 2, 2.5 to
4**, with the crate split. **Total 7.5 to 11**, plus 1 to 1.5 per optional fence.

## Risks

- **A test that passes without a file it reads** (it skips when the file is missing) passes its snapshot too. Mitigation: such a test must
  call `paddock_testkit::not_measured!` (rule 109), which the snapshot check reads as not measured, not a pass; C188 flags a bare skip.
- **State outside the repository** (`HOME`, git's global config, environment variables) is not in the snapshot. Mitigation: the host
  fingerprint; tests that read such state declare `Whole`; the fresh nightly.
- **Windows renames** fail while a process holds a file open. The check owns the scratch checkout and ends its processes before the rename
  (ER-51); a rename that fails makes the group not measured.
- **Long filtersets** in Stage 2 (thousands of `test(=name)` terms) are not measured; the fallback is grouping by test module.
- **Small time gain before the crate split**, said above.

## Questions for the user

1. The fences (WP-2F): build none until the snapshot check is measured too slow per change, as proposed, or build the Linux one now?
2. Stage 1's cost is 5 to 7 agent-days on all three OS: confirm, given revision 1's Linux-only 4 to 5.5.
3. Removing `crate:tools/paddock-dev` from `no_test_cache` (Stage 2, shadow first) weakens CI and needs your approval in that change.

## Not checked

- Per-test times were not re-read; the reusable shares are estimates from 0125's class shares.
- The snapshot check's cost is estimated, not measured; nothing was built.
- Whether libtest's `--exact` with several names per call, and the rename-aside step, behave the same on Windows.
- Which production read sites tests actually reach: the snapshot finds them; no test was run in one.
- Long filtersets in nextest: not measured.
- A member's diff is its merge commit's diff to the train, not its trial's diff to main.
