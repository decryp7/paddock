# Amendment to ADR 0125 (2026-12-18): paddock-dev leaves the never-cached list once it is tree-keyed (decision 736 (4))

- Status: Accepted (user decision 736 (4), 2026-12-18). It is recorded with ADR [0132](../0132-each-check-runs-once-per-input-reuse-by-strict-key-in-branch-and-landing-runs-only.md),
  which carries the decision. D1's permanent exclusion is superseded; (e) and (a) stand.
- Related: ADR [0116](../0116-a-test-target-whose-inputs-did-not-change-reuses-its-pass.md) (the test-result cache),
  `review/rule54-cheap-2026-12-18.md` (its "Decisions for the user" item 5), `docs/test-cache.toml` (the never-cached list); ER-33, ER-41.

## What changes

0125's D1 says: paddock-dev stays excluded from test-cache reuse **permanently** (decision 113's exclusion stays).

Decision 736 (4) replaces that: `tools/paddock-dev` **leaves the never-cached list once it is tree-keyed**. This is a separate, larger item,
not part of the run-once branches B1 to B8.

Until that item lands, nothing changes in force: paddock-dev stays on the never-cached list and its tests always run.

## What does not change

- (e), the layer check, as low-priority code health, report-only first (D3).
- (a), the crate split, stays deferred.

## Open

- The tree-keyed target is not designed yet. 0125 rejected (d), a tree key, for three reasons (its §Decision). The design of this item
  must answer them. Who designs it and when: the coordinator schedules it; the user decides its cost if it goes over 1 agent-day beyond
  common practice (ER-37).
- Taking an entry off the never-cached list makes CI less strict, so the change itself still needs its own review when it is built.
