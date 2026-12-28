# Amendment to ADR 0112 (2026-12-26): no unit keeps a list of programs to spare

- Status: Accepted (user, 28 December 2026). It writes down what decision 1715 of 24 December 2026 changed for ADR [0112](../0112-job-owns-its-processes.md): section B, the
  sentence that the slot holder "is spared, as today", and the words "spared identities" in the row of WP-1.
- Evidence (ADR 0091): `origin/main` d5ac22f513, read 2026-12-26; the change is `ccc476ecd5`. No claim here is about released code.

## What holds now

1. **`own::Unit` has no list of programs to spare.** `Unit::spare` is gone, because nothing used it. The compile cache's server starts before a step
   and outside its group, so the end of a step does not reach it (`tools/paddock-dev/tests/it/sccache_survives.rs`).
2. **`own::members` asks one question of the system.** When the table does not show a group's leader, it asks who has that number now. When that cannot be
   read, the group's processes are not chosen, and the answer (`Found`) names the group as not known.
3. **The slot holder is as before:** it leads a group of its own, so the end of a step does not end it (`tools/paddock-dev/src/slots.rs`).
4. **The job ledger (WP-3) is still not built.** Whoever builds it shows with a test that it leaves the slot holder alive, without a list of names.

Everything else in ADR 0112 stays.
