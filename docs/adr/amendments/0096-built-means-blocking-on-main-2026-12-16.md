# Amendment to ADR 0096 (2026-12-16): an ADR counts as built only when its check blocks on main, and C100 refuses a check that is neither built nor retired

- Status: Accepted (user decisions 442 and 448, 2026-12-16). Amends ADR 0096's table of status and what "built" means; ADR 0096's simplification of 2026-11-11
  (plain files and the index, no register, no `./dev adr status`) stands.
- Related: ADR 0060 (`docs/gates.toml` and C100), 0091, 0096; the ADR audit `/Volumes/vault-dev/dev-targets/review/adr-audit-2026-12-16.md` (not in git; ER-46 class (a)
  and (b) of its `Recurring:`); decisions 409, 433 and 447; ER-33, ER-41, ER-64.

## Decision 442 (2026-12-16): built means the enforcing check blocks on main

- An ADR counts as **built** only when its **enforcing check is blocking on main**. A check that is report-only, trimmed, retired, removed at landing or never
  written leaves the ADR **not built**. Decision 447 adds: a test that blocks only an inactive app's nightly and tag is BUILT(leg), which does **not** count.
- The worktree list and the coordinator's status **flag branches with commits that are not on origin and older than two days** (the audit's class (c): work
  left on a local branch or pulled from a train and never re-landed).
- The decision 409 foundation bar (ER-64) **counts unbuilt accepted ADRs** (the audit's list is the first count).

## Decision 448 (2026-12-16): C100 holds the line, and a register of pulled members is owed

- **C100 refuses** an accepted ADR **whose named check is neither built nor retired with the user's reason**, and refuses a `ReportOnly` constant, or a severity
  gated by an environment variable, **without a register entry** (the audit's class (b); about 1.5 to 2.5 agent-days with the rest of this item).
- **Dropped checks are restored fail-closed or the ADR is amended** (decision 433: required type, Clippy or ESLint ban, single entry point; shape matching only when
  none exists): restore C193 as a Clippy ban and 0099's `canonicalize` bans in the apps, or amend the ADR to say "review rule".
- **A register of pulled members** is owed: a train revert adds an entry; `./dev branches open` and the status show it; it is closed only by re-landing the
  member or by the user. `merge reland` (decision 407) exists, but nothing lists the pulls still owed.

Nothing of decision 448 is built at the date of this amendment (ADR audit, 2026-12-16).
