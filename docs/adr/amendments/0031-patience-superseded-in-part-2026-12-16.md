# Amendment to ADR 0031 (2026-12-16): superseded in part by the limits register (decision 424)

- Status: Withdrawn (decision 917 of 22 December 2026): the limits register was dropped the next day (decision 541), and `docs/limits.toml` was never built. ADR 0131 holds now. The text below is history. Before: Accepted (user decision 424, 2026-12-15, completed and revised through 2026-12-16; this note records the supersession). Supersedes the parts of ADR 0031
  named below; the rest of 0031 stands.
- Related: `docs/plans/limits-register.md` on `origin/feat/limits-register` at `368907b677` (revision 5, 2026-12-16; not yet on main); ADR 0041, 0103; ER-12.

## What decision 424 replaces

Decision 424 puts every hang detector, time limit and cap behind **named typed limits from one declared register** (`docs/limits.toml` by class, measured once;
the crate `paddock-bounds` with `HangLimit`, `ByteCap`, `CountCap` and `TestGuard`), enforced fail-closed by a Clippy `disallowed-methods` ban on `Duration` and
jiff constructors outside `paddock-bounds` (and an ESLint rule for TypeScript timers), with a shrink-only pending list per crate. The user's scope: Rust crates and apps,
TypeScript, time and size and count caps, with the cost the user approved on 2026-12-16 (A5, 31 to 41 agent-days, rev 5).

So, in 0031 (read from the decision's text, to be confirmed when the design lands):

- **Superseded in part:** where 0031 leaves the *value or the type* of a stall limit or wall-clock wait to the caller or to a per-policy constant, the limit now comes
  from the register's class.
- **Not touched by decision 424's text:** that stalls are judged on call progress, CPU time and run state in host ticks (starved and stopped are not stuck),
  the one injected `Patience` policy, and tests that wait on conditions. If the final design supersedes more, its own text says which sections.

The register is a design on a branch (review round 5 pending at the time of writing): until it lands, 0031 is unchanged in force.
