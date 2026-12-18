# 0132. Each check runs once per input: reuse by a strict key, in branch and landing runs only

- Status: **Accepted** (user, 2026-12-18, decisions 730, 731, 732, 733, 735 and 736; written for decision 760 (a)). 735 corrects 732: the
  nightly and tags run fresh. 736 (4) changes ADR 0125's D1 (see Consequences); this ADR supersedes that point, recorded as [an amendment to 0125](amendments/0125-paddock-dev-leaves-never-cached-once-tree-keyed-2026-12-18.md).
- Enforcing checks (ER-6):
  - built on main: test-cache tests `tags_releases_the_nightly_and_an_off_dispatch_read_nothing`,
    `never_cached_dirty_old_and_untrusted_records_run` and the trust tests in `tools/paddock-dev/src/test_cache/tests.rs` (the cache itself
    is in shadow mode: `docs/test-cache.toml` `green_runs = [9180]`);
  - held on branch `ci/installers-release-prep-only` (`c7407a3d94`, B1): an app outside the release-preparation list builds no
    installers, with a positive control (`ci_runs/rule54/tests_installers.rs`);
  - not built yet: a test that CI never reuses a local pass (B2 or B8);
  - not built yet: the app-gates key's positive and negative controls (a one-line change in `crates/paddock-proc` changes Pitwall's and
    Pitcrew's keys; a docs change changes none; an unhashable input is "not measured") (`feat/app-gates-key`, B4a);
  - not built yet: `landing-held` refuses a scope with neither a green leg nor a trusted reused record (`feat/rule54-legs-by-key`, B4b);
  - not built yet: a host fingerprint that differs makes a lookup "not measured" (`feat/host-fingerprint`, B8).
- Upkeep: the Decision is not edited after acceptance; the status, pointer lines and Enforcing checks list are updated in place. A change
  of the decision comes as an amendment in [amendments/](amendments/) or a superseding ADR, in the same change (C198 checks it).
- Related: ADR [0116](0116-a-test-target-whose-inputs-did-not-change-reuses-its-pass.md) (test-result cache),
  [0117](0117-the-repository-graph-is-the-one-model-and-every-plan-is-a-query.md) (node input hash),
  [0125](0125-paddock-devs-tests-always-run-and-the-crate-is-layered-before-any-split-by-area.md),
  [0128](0128-ci-is-a-dynamic-workflow-the-planner-decides-units-order-shards-and-stages.md); docs/rules.md rule 54; ER-8, ER-15, ER-33,
  ER-51, ER-64.
- Evidence heads (ADR 0091), read 2026-12-18: `origin/main` = `3e847a782d86ec645d66bb1ac291f512bbb5b94a`;
  `ci/installers-release-prep-only` = `c7407a3d94`. Design note `review/rule54-cheap-2026-12-18.md` (its tree `425601367f`; it read 600
  runs, 9908 to about 10795). No claim here is about released code.

## Context

The same check runs many times on the same inputs: in the push check, the trial, the landing run, rule 54, the push to main and the nightly.
Rule 54 dispatches each reached app's release workflow with installers, about 3 hours for a shared-crate change. Both of its catches
(runs 9765 and 9811) were failures of an app's own Rust tests; the installers were green in both. Paddock already has the key (the
repository graph's per-node input hash), the graph and a shared store, but the test cache runs in shadow mode.

## Decision

1. **Run once per input** (732): a check whose key has a trusted green result is not run again; the stored result is reused.
2. **The key is strict, never a false pass** (732): OS, architecture, toolchain, every input file and every setting. Anything that cannot
   be hashed is "not measured" and the check runs (ER-33).
3. **Where reuse applies** (735): branch and landing runs only. **The nightly and release tags run every check fresh.** They are the net that
   finds flaky tests and keys that miss an input; no release goes out on cached passes. The nightly still writes records.
4. **CI trusts only CI** (735): this Mac may reuse CI's results; CI never reuses a local pass. A start and an end event share one id, so a
   hung or killed job stays visible.
5. **Rule 54 by hash** (730): per landing, only the reached apps' release gates (tests and lint on their shipping OSes), only for apps
   whose build-input hash changed, skipped when that hash has a green gate run. No installers.
6. **Installers only where used** (731): built only for the app in release preparation (in its nightly) and on release tags. Which app
   that is, is one declared value. Today no app is in release preparation, so the nightly builds none.
7. **Remove redundant work first** (733): the builder's last trial is the landing run (it merges newest main first); the push to main
   reuses the landing verdict; reviewers read recorded results by commit and rerun only what they doubt or what has no record.
8. **The design** (736): switch the test-result cache on; fail-fast stages with the static stage skipped when the push check recorded a pass
   on the same commit (ADR 0128); a release-path edit does not build installers; `tools/paddock-dev` leaves the never-cached list once
   it has a tree key (a separate, larger item).
9. **Also decided** (732, 733, 730):
   - the local push check and CI share results per OS and toolchain, in the one direction of item 4 (732, 735);
   - one `./dev land` command, and no second local gate at landing when a pass record exists for that tree (732);
   - builders fix locally, push once and rerun only what failed (ER-10); the order after branch 3 is run-once first, then the
     2-minute push, then the cheap rule 54 if it is not already inside run-once (733);
   - a packaging-only break shows at the next nightly of the preparing app, which is then red and stops the line (730).

## Alternatives

| Option | Cost | Why not |
|---|---|---|
| Bazel or Buck2 (rules_rust, rules_js) | 30 to 60 agent-days (note's estimate) | rewrites every build; two build systems during the move |
| Nx or Turborepo beside `./dev plan` | 5 to 10 agent-days (note's estimate) | a second project graph (ER-22); Turborepo does not model Cargo |
| Reuse in the nightly and tags too (732 as first written) | none extra | removes the net for flakes and missed inputs; corrected by 735 |
| Keep rule 54 with installers | about 3 h per shared-crate landing | its catches were gate failures; packaging-only breaks show at the next nightly of the preparing app or its tag |
| Chosen: turn on what exists, add the app-gates key and host fingerprint | B1 to B8, about a day each (note) | |

## Common practice

- Bazel caches test results: "If set to `yes`, Bazel caches all test results except for tests marked as `external`" (`--cache_test_results`,
  [reference](https://bazel.build/reference/command-line-reference), read 2026-12-18). Its action key holds the command line,
  environment, input digests and platform (from knowledge).
- Nx hashes project files, dependencies' hashes, global inputs, external dependency versions, runtime values and flags
  (nx.dev "How caching works"; from knowledge, the page did not load on 2026-12-18). Turborepo keys on task inputs, declared env,
  lockfile entries and dependencies' hashes (from knowledge).
- Cargo's fingerprints are local and mtime-based, so they cannot be shared between machines (from knowledge).

## Consequences

- Saving per the note: 52 to 64 runner-minutes per landing and about 200 a night from installers (B1); 20 to 35 per landing run from the
  test cache (B2); rule 54 from about 3 hours to minutes (730).
- Risk: a key that misses an input gives a false pass. Mitigations: CI job text and host fingerprint in the key, blind or dirty inputs
  "not measured", and the fresh nightly and tags.
- A packaging-only break shows late: at the preparing app's nightly or its tag.
- Rule 54's dispatcher, throwaway refs and machine-local records (about 5,300 lines with tests) are deleted (B4c); docs/rules.md rule 54
  and AGENTS.md are rewritten in that branch.
- ADR 0125 D1 ("paddock-dev stays excluded from test-cache reuse permanently") changes: it leaves the list once tree-keyed (736 (4)).
- The switch-on is decided (736 (1)); B2 records the run ids of its clean shadow runs (ER-41).

## Planned branches

From the note, smallest first: `ci/installers-release-preparation` (B1, open as `ci/installers-release-prep-only`),
`chore/test-cache-switch-on` (B2), `ci/push-main-reuse-before-checkout` (B3), `feat/app-gates-key` (B4a), `feat/rule54-legs-by-key`
(B4b, with `plan.toml`), `chore/rule54-dispatcher-removal` (B4c), `feat/dev-land` (B7, moved forward by decision 758),
`feat/host-fingerprint` (B8). B5, B6 and B6b are replaced by ADR 0128's dynamic workflow (759).
