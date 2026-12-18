# 0130. The installed dev kit owns shared machine state; branch code only uses it

- Status: **Accepted** (user, 2026-12-18, decisions 723 and 724; written for decision 760 (a)).
- Enforcing checks (ER-6):
  - not built yet: a check that flags a stop, restart, delete, clean or format change of shared machine state in code a branch runs
    (gates, checks, a worktree's `./dev`), with a positive control (724). Its branch is not named yet: the compile-cache branch for the
    cache server, the dev kit branches (DK1, DK3 of ADR 0129) for the rest; the coordinator names them;
  - not built yet: a test that a worktree's `./dev` meeting a cache server of another version or setup warns with the next step and never
    stops or restarts it (723; compile-cache branch).
- Upkeep: the Decision is not edited after acceptance; the status, pointer lines and Enforcing checks list are updated in place. A change
  of the decision comes as an amendment in [amendments/](amendments/) or a superseding ADR, in the same change (C198 checks it).
- Related: ADR [0111](0111-no-writable-folder-is-shared-between-concurrent-ci-lanes.md) (no shared writable folder between CI lanes),
  [0129](0129-dev-kit-settings-one-typed-reader-in-devkit-settings-and-a-devkit-folder.md) (the machine settings file),
  `docs/kept-folders.toml`, AGENTS.md "The disk cleans itself"; ER-14, ER-51.
- Evidence heads (ADR 0091), read 2026-12-18: `origin/main` = `3e847a782d86ec645d66bb1ac291f512bbb5b94a`. Incidents from the decision log
  (`memory/decisions-2026-11-25-redesigns.md`, 2026-12-18 00:55, 04:29, 08:53). No claim here is about released code.

## Context

One Mac runs many worktrees, each with its own `./dev` built from its own branch. They share one sccache server, the npm and test caches,
build folders, the throttle queue's locks and lines, and the disk self-clean. Today any of those `./dev` binaries may restart or clean them.

- 2026-12-18 00:55: the sccache server had been started by the `./dev` of the stale main checkout. The current `./dev` refused it and built
  without a cache.
- 2026-12-18 04:29 and 08:53: branch code restarted the live server in the middle of other builds, which failed with "Connection reset by
  peer" (six rows).

The same class shows for the disk clean: it should be run from a worktree at main, not from a stale checkout (decision log, 2026-12-18).

## Decision

1. **One owner** (723, 724): the installed dev kit owns every machine-wide thing: the compile-cache server, disk self-clean, shared caches
   (npm, test cache, build folders) and queue state (throttle locks and lines).
2. **Branch code only uses them** (724): gates, checks and a worktree's `./dev` may read and add an entry. They may start the cache server
   when it is absent. They never stop, restart, delete, clean or change a format.
3. **A mismatch is a warning** (723): a version or format the branch code does not expect is one warning line with the next step, never a
   restart.
4. **Explicit commands** (723, 724): restart, upgrade and clean run only through the installed dev kit's own commands (later
   `devkit setup`). A restart waits until the server is idle.
5. **CI** (723): each job starts its own server and ends it with the job (as ADR 0111 already keeps lanes apart).
6. **A check** (724) flags such calls in paths a branch runs.

## Alternatives

| Option | Cost | Why not |
|---|---|---|
| Today: any `./dev` restarts what it does not like | none | cut other builds twice in one day (04:29, 08:53) |
| One cache server per worktree | small | loses sharing across worktrees: AGENTS.md records about 82% hits across worktrees with one shared setup |
| Let a newer `./dev` win and restart older servers | small | still cuts running builds; an older `./dev` still fights back |
| Chosen: one owner, explicit commands, a check | not estimated in the decisions; open, the coordinator estimates it in the branch brief | |

## Common practice

From knowledge (not fetched):
- sccache: clients connect to a running server and start one when none is running. The server stops on `sccache --stop-server`, or
  by itself after `SCCACHE_IDLE_TIMEOUT` seconds without work; Paddock sets that to 0 (`crates/paddock-ci-config/src/settings/sccache.rs`,
  docs/dev-setup.md), so here only the explicit stop ends it.
- Gradle: a client that finds an incompatible daemon starts a separate one; it does not kill the running daemon.
- Cargo holds a lock on its package cache in `CARGO_HOME`; a second cargo waits ("Blocking waiting for file lock") instead of changing it.
- System services (systemd, launchd, OpenSSH's `sshd`) are restarted by an administrator's explicit command, not by a client.

## Consequences

- A branch under test can no longer cut another agent's build or empty a shared cache.
- A stale server is visible as a warning until someone runs the explicit command; builds may run without the cache meanwhile (slower,
  never wrong).
- The disk self-clean and cache eviction move into the installed kit; a worktree's `./dev` stops starting them.
- Until `devkit setup` exists, the user (or the coordinator under the user's yes) runs the restart by hand.

## Planned branches

1. Compile-cache branch: the cache server's ownership rules and the mismatch warning (723). Name not fixed.
2. Dev kit branches (ADR 0129: DK1 machine file, DK3 disk budgets and one kept-folders register) and `devkit setup` (722, 725): the disk
   clean, caches and queue state move to the installed kit (724).
3. The check of item 6, in the first of these branches that touches a shared-state call.
