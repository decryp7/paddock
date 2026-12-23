# Amendment to ADR 0093 (2026-12-23): the demos' installers have a schedule and an owner

- Status: Proposed (decision 930 of 2026-12-23).
- Amends: ADR [0093](../0093-every-scheduled-check-has-an-owner.md) (every scheduled check has an owner); rule 54 (a6) of [docs/rules.md](../../rules.md), which
  replaces decision 784 (e) of 2026-12-19 (the demos' installers in the counting `ci.yml` run).
- Evidence heads (ADR 0091), read 2026-12-23: `origin/batch/2026-12-23-a` = `3d4a92827f`. No claim here is about released code.

## Decision

1. `.gitea/workflows/installers.yml` builds the demos' installers on a push to `main`, once a day at `43 23 * * *` UTC (07:43 local, after the nightly's
   longest end) and on a manual dispatch. It runs no installer on a branch or a tag; a tag builds through `<app>-release.yml` as before.
2. **Owner of the schedule: the installers hold** (`tools/paddock-dev/src/ci_runs/installers.rs`). The daily run exists so that an installer a push run
   gave way for (the run ends at once while a landing is in CI) is not owed for longer than a day; the hold says "still owed after the daily run" when it is.
   The daily run and a dispatch never give way; only a push does, and only the `plan` job asks.
3. The counting `ci.yml` run builds no installer, and the nightly no longer builds the demos' bundles. A red installer job is a red main (rule 63) held by
   the shared judge of the nightly's red (`ci_runs/nightly_hold.rs`), with a fix record by job.
4. One job per runner (`bundle (<os>)`) sets up once and builds each due app after the other, so no `max-parallel` is needed.

## Enforcing checks

`ci_runs/installers/tests.rs`, `tests/it/installers_workflow.rs` (the file's shape, the real shell of `settled` with every wrong shape of its inputs),
`tests/it/bundle_due.rs` (the graph reads `installers.yml`), `land/tests.rs` (a red installer stops the landing before any dispatch) and the conformance
`ci-actions` and `ci-action-env` tests.
