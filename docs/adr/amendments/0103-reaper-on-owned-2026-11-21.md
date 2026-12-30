# Amendment to ADR 0103 (2026-11-21): the Reaper's group rule moves into `paddock_proc::own`

- Status: Accepted 2026-11-21 with ADR 0112. Built: ADR 0112 WP-1 and WP-2 (commit `d481d65d5`, on main: `crates/paddock-proc/src/owner.rs`).
- State on 28 December 2026: items 1 to 3 are built, except that a unit keeps no list of programs to spare any more
  ([0112-nobody-is-spared-2026-12-26.md](0112-nobody-is-spared-2026-12-26.md)). The job ledger of item 4 is not on main.
- Amends: ADR 0103 (`paddock_testkit_start::Reaper`): the rule that says which processes of a table belong to a test is no longer
  private to the Reaper.
- Related: ADR 0112, ER-51, rule 53 (act on a held identity).

## What changes

1. `paddock_proc::own::Owned` is the one small trait of an owner of started things: `wait(bound)` (ends at the bound with `Gone` or
   `Bound`, never blocks for ever), `result()` and `end()`.
2. `paddock_proc::own::Unit` holds what an owner knows by identity (`ProcessId`: pid plus start time): the roots it started, the
   descendants it saw, the process groups by their leader's identity, an environment marker, folders it made, when it began and the
   identities it spares. `own::members(table, unit)` is the pure rule (the old `choose`), tested on rows in
   `crates/paddock-proc/tests/it/owner.rs`.
3. The `Reaper` keeps a `Unit`, implements `Owned` and gives each reason its old words, so its callers and its integration tests are
   unchanged. Its sampler, its kill-on-close job (Windows) and the Linux child-subreaper stay in the Reaper.
4. The job ledger (`tools/paddock-dev/src/ci_isolation/ledger.rs`) builds a `Unit` from the groups `job-group.sh` recorded; the
   registered copies are in `docs/known-copies.toml` (`unit-owned-processes`).

Nothing about the Reaper's guarantees changes: it still acts only on processes it can prove its test created.
