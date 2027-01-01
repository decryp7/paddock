# Amendment to ADR 0062 section 3a (2026-12-28): one copy of the advisory list per audit, in place of `db-urls`

- Status: Accepted (user, 28 December 2026; roadmap 1815).
- Amends: section 3a, "RustSec advisory database (L1)", and that part of WP-1c. The rest of section 3a (npm audit records, the rules of a release run)
  is untouched and not built.

## Why

Section 3a wants `db-urls` in all twelve `deny.toml` files to point at a mirror on our own server. Each `cargo deny` would still fetch the list
itself: one try each, once per lockfile. An audit of ten lockfiles stays ten chances to fail. The merge base's files would keep the old address, and nothing would
say how old the list is.

## What changes

- `./dev audit nightly` and `./dev audit compare` copy the list once, with up to three tries, and give that copy to every `cargo deny` they start
  (`tools/paddock-dev/src/audit/list.rs`). git rewrites cargo-deny's own address for that child alone.
- The address is the repository variable `PADDOCK_ADVISORY_DB_URL`, one place in place of twelve. Not set, it is GitHub, and the log says so.
- No `deny.toml` names `db-urls` or `db-path`: cargo-deny would go past the copy.
- A list that could not be fetched, has no entry or is more than eight days old is not used. Every `Cargo.lock` is then not measured, which is red when enforced.
- Where that audit runs in the same run, the plain `cargo deny` steps of ci.yml check licences, bans and sources only.

## Proposed, 1 January 2027 (roadmap 2027): a hole is seen before the tag

The run of Dyno's tag (15266) was red for holes that had been published in the night. The rehearsal had not asked strictly, because ci.yml told only its job `plan`
that the run was a release, and nothing asked before the tag was made.

- Each job of ci.yml with a `cargo deny` gets `PLAN_RELEASE`, so a rehearsal is as strict as the tag's run.
- tag.yml asks `./dev audit nightly --only <the folder that is released> --enforce` before the tag is made. This one question goes to GitHub and not to our
  mirror, which can be a day behind. If GitHub can't be reached, no tag is made; the workflow is run again.
- A hole that is published while the tag's run goes on still needs the next version number.
- When the foundation phase ends, rule 54 will ask strictly in a landing too, because it starts the same release workflow. Who ends the phase decides whether
  a hole from outside may stop a landing on its first day (against roadmap 1857).

## What stays open

- A tag or release run still lets its strict `cargo deny` steps fetch the list from GitHub themselves.
- So do Debrief's own workflow and a rerun of failed jobs that doesn't name the job `quick`.
- The mirror's own last update is not asked for. A mirror that stands still is seen by the age of its newest commit, after eight days.

## Checks

`audit::list_tests` (one fetch, three tries, age, no list, and the real cargo-deny on an invented hole), `tests/it/deny_flags.rs` (no `deny.toml` names an address; each job with a deny knows a release; a
job leaves the advisories out exactly when the audit job runs) and `conformance/test/audit-enforce.test.mjs` (both workflows pass the address).
