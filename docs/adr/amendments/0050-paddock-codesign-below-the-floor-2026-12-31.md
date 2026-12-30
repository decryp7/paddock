# Amendment to ADR 0050 (2026-12-31): paddock-codesign may stay below the floor of 90 %

- Status: Decision 1966 of 31 December 2026.
- Amends: ADR [0050](../0050-per-crate-coverage-gate.md), point 3 of its decision (no library below 90 %), for this one library.
- Enforcing checks: none yet. `crates/coverage.toml` doesn't exist, and no check holds a single library. Roadmap entry 1212 builds both and carries
  this exception over into the register.

`paddock-codesign` may stay below the floor of 90 %. 70 % of its lines are tested. The 76 lines that are missing call Apple's own tools,
`codesign` and `security`; they run when an app is signed.

The exception holds for `paddock-codesign` only. Every other library keeps the floor.
