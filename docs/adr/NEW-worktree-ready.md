# NEW. A worktree is made ready in one step from one register of its prerequisites, and checks never prepare anything

- Status: **Accepted 2026-12-04 (user, in chat: option B, decision 263)**. The number is assigned at landing (the `NEW-` convention of
  AGENTS.md; the next free number on origin/main today is 0128). Option B is built on `feat/worktree-prerequisites`; see "As built".
- Related: ADR [0091](0091-design-documents-pin-their-evidence.md), ADR [0096](0096-accepted-decisions-land-and-their-work-is-tracked.md),
  [docs/generators.toml](../generators.toml), [docs/kept-folders.toml](../kept-folders.toml), [docs/dev-setup.md](../dev-setup.md#shared-npm-cache-dev-deps);
  ER-14, ER-21, ER-22, ER-33, ER-37, ER-44, ER-45, ER-51, ER-62; rule 42.
- Evidence heads (ADR 0091), read 2026-12-04: `origin/main` = `c4d4c92893c3bfa0f884c0e4e4c228695b85beaf` when this ADR was written,
  and `2daa9fbf8bd7ee75637e42290ce320b1d7180d09` when option B was built (every path without a branch name; the 50 commits between them
  changed only `worktree/build_dir.rs` and `docs/dev-setup.md` among the files read here, and added `./dev debrief test-setup`, the sixth
  place below); `origin/fix/sync-member-runs-generator-setup` = `6ca70bbdadfa4281962293f6ede2f1dbd529d9cd` (its `auto_setup` is dropped,
  user decision 264, and is not built on); `origin/feat/merge-ready-check` = `af99e3fbf559994fcd739160f77ab1b61068135c` (in train az, not on
  main when option B was built). No claim here is about a released app, so no `git tag --contains` applies.

## The class (ER-21)

A fresh worktree lacks something that only gets prepared by hand on one machine, so a check reports NOT MEASURED or red on a
tree that is fine. Instances, each a real failure:

| Where | What was missing | Evidence |
|---|---|---|
| Train 2026-11-25-a, gen row `notices-dyno` | `node_modules` | docs/lessons.md, "A fresh worktree lacks what the gates need (third instance, class)" (commit 0f370864c) |
| Train 2026-11-25-b, `ts-debrief-wire`; the graph train | `apps/debrief/.cargo/libduckdb.toml` (`ld: library 'duckdb' not found`) | same lesson; docs/lessons.md line "The train's worktree lacked `apps/debrief/.cargo/libduckdb.toml`" |
| Train 2026-11-25-b, `publish-dry-run` | `ui/dist/paddock-ui`, then `ui/dist/paddock-e2e` | same lesson |
| Trains ax and ay, sync worktrees, `ts-debrief-wire` | libduckdb; the integrator ran `cargo xtask libduckdb` by hand | commit 687e036e8 on `fix/sync-member-runs-generator-setup` |
| `merge ready-check` lanes | libduckdb (lanes reset with `git clean` of untracked files only; nothing prepares `libduckdb.toml`) | `tools/paddock-dev/src/merge_check/ready_check/scratch.rs` on `feat/merge-ready-check` (no setup step in the lane code) |

Before option B six places prepared a worktree, each its own way:

1. `./dev worktree add` clones a warm `node_modules` or runs `npm ci --ignore-scripts -w conformance` (`worktree/ops.rs`, `deps_note`).
2. `./dev sccache env` writes `<worktree>/.cargo/config.toml`, by hand "after a worktree is added" (AGENTS.md, "Build folders").
3. `docs/generators.toml` carries 8 `setup` strings (5 distinct), printed as the next step of a NOT MEASURED row; they say `npm ci`,
   not `./dev deps install`, so following them bypasses the shared npm cache.
4. `cargo xtask libduckdb` (apps/debrief/xtask/src/libduckdb.rs) downloads the pinned library into `apps/debrief/target/libduckdb/`
   and writes the git-ignored `apps/debrief/.cargo/libduckdb.toml`.
5. The pending fix adds `auto_setup = true`: `gen check` runs that entry's `setup` once per run under the heavy slot when a `requires`
   file is missing or the build fails (`generators/run.rs`, `Setups::ensure`). It opts out of ER-45 per entry.
6. `./dev debrief test-setup` (`debrief_test_setup.rs`, user decision 245, 2026-12-03, landed after this ADR was first read): fetches the
   same pinned libduckdb with `fetch-libduckdb.sh` into `<build folder>/libduckdb`, builds the store worker and plugins, and writes
   `apps/debrief/.cargo/dev-test.toml`. Two mechanisms for one library.

## Common practice (ER-37)

- **devcontainer:** `onCreateCommand` runs once after the container first starts, `updateContentCommand` "whenever new content is
  available in the source tree", and tools wait (`waitFor`) for the preparation before they connect
  ([containers.dev reference](https://containers.dev/implementors/json_reference/)). Preparation is one declared step, before any tool runs.
- **git:** `post-checkout` "is run after git-clone ... Likewise for git worktree add", but its exit status does not change the outcome
  of the add ([githooks](https://git-scm.com/docs/githooks)). It also runs on every `checkout` and `switch` and holds no lock.
- **mise tasks:** `sources`/`outputs` skip a task whose outputs are newer than its sources; `depends` runs a shared dependency once
  ([mise task configuration](https://mise.jdx.dev/tasks/task-configuration.html)).
- **Bazel repository rules:** fetched on demand when a target needs the repo, re-fetched only when its attributes, code, read
  environment or watched paths change ([bazel.build/external/repo](https://bazel.build/external/repo)). Checks never fetch themselves.
- **Cargo build scripts:** may write only inside `OUT_DIR` and link with `rustc-link-search`; the docs discourage making dynamic
  libraries in a build script ([build scripts](https://doc.rust-lang.org/cargo/reference/build-scripts.html)). A download in
  `build.rs` would fire inside every check that builds, the opposite of ER-45. The bundled DuckDB build is refused for its RAM
  (`apps/debrief/crates/debrief-store-duck/Cargo.toml`), so the prerequisite cannot simply be deleted (ER-44).
- **npm `prepare`:** "Runs on local `npm install` without any arguments" and after `npm ci`
  ([npm scripts](https://docs.npmjs.com/cli/v10/using-npm/scripts)): the package manager's own one-shot preparation, which
  `./dev deps install` already stands in for.

The common shape: one declared preparation step run by whatever makes the environment, keyed by content, before checks;
checks only read. Paddock already has the "whatever makes the environment" (`./dev worktree add`, rule 2) and content-keyed caches
(`./dev deps`); what it lacks is the declaration and the one caller.

## Options

- **A. Cheapest (about 1 agent-day).** No new register. Turn each generator's `setup` into a `needs = [...]` list over a small fixed
  set in code (`node-modules`, `ui-dist`, `libduckdb`), each mapped to one existing command (`./dev deps install`, `./dev deps ui`,
  `cargo xtask libduckdb`). Add `./dev worktree ready [--needs <plan>]`, which runs the needed ones once under one per-worktree lock,
  and call it from `merge sync-member` and the ready-check lanes after their merge. `worktree add` keeps its current step. Drop
  `auto_setup`. Machine tools (`cargo-about`) stay a printed next step.
- **B. The proposal (about 2.5 to 3.5 agent-days).** A, plus a register `docs/prerequisites.toml`: each entry gives `id`, `provides`
  (repo-relative paths), `check` (the files plus the content key where one exists), `setup` (a `./dev` command), `scope` (`worktree` or
  `machine-tool`), `cost`, `owner` and `lock`, read through one reader with an unknown-key check like `generators/registry.rs`.
  `worktree add` runs the cheap `worktree` entries eagerly (devcontainer `onCreateCommand`); sync-member and the lanes run what the
  plan reaches (Bazel's on-demand fetch); `sccache env` and the conformance install become entries. A test fails when a generator's
  `needs` names no entry, with a positive control (ER-33).
- **C. Keep the instance fix.** Land `auto_setup`, add it to more entries as they fail. Zero extra cost now; the class stays open, and
  each opted-in check has a side effect (ER-45).
- **D. A `post-checkout` hook.** Rejected: it runs on every checkout and switch, cannot fail the add, and has no lock.

Recommendation: **A now, B only if a fourth kind of prerequisite appears** (rule of three: A covers the three kinds seen). B costs
1.5 to 2.5 agent-days beyond A, which needs the user's yes (ER-37).

## What it adds and removes (one in, one out)

- **Adds:** `./dev worktree ready` (one function, one per-worktree lock under the worktree's own git dir, one log line per
  prerequisite with its duration, ER-27); the `needs` key; a test that each `needs` name is known; under B, the register and its reader.
- **Removes:** `auto_setup` and `Setups` with their tests (about 100 lines of code and 130 of tests on the branch): redundant once every
  caller that makes a tree prepares it. The 8 `setup` strings in `generators.toml` (the NOT MEASURED line says `run ./dev worktree
  ready` instead). The manual "run `cargo xtask libduckdb` first" step and, under B, the separate `deps_note` path in `worktree/ops.rs`
  and the hand-run `sccache env` after an add. **Kept:** the second commit of the pending fix (a `./dev` child's exit 6 reads as not
  measured, 6ca70bbda), which is right on its own and should land alone.
- **Checks:** `gen check` and the push rows never install, download or build a prerequisite (ER-45). A missing one stays NOT MEASURED
  with the next step, never a pass (ER-33).

## Caches, kept folders and machine paths

- **npm and `ui/dist`:** the step calls `./dev deps install` and `./dev deps ui`, never `npm ci`: their content keys, per-key file
  locks, staging and 10 GiB LRU cap stay as they are (docs/dev-setup.md, "Shared npm cache"). The step's own lock only stops two
  preparers of one worktree; it never holds a cache lock while waiting for another (ER-43).
- **libduckdb:** stays per worktree, in the worktree's recorded build folder (`<build folder>/libduckdb/<version>/<asset>/`, made by
  `./dev worktree build-dir debrief`, so `worktree drop` removes it; the folder is the `worktree-build` entry of docs/kept-folders.toml and
  nothing new). The fetch is the pin script `crates/debrief-store-duck/scripts/fetch-libduckdb.sh` that CI runs, with its SHA-256 per
  platform; the xtask copy (a second parser of the same pins, `apps/debrief/xtask/src/libduckdb.rs`) is gone. Its archive is about 20 to
  40 MB, downloaded once per worktree. A shared, content-keyed copy cloned in (like `./dev deps`) is a later option; it would need its own
  `docs/kept-folders.toml` entry, and the kept-folders test (`tools/paddock-dev/src/kept_folders/tests.rs`) fails on a new root without one
  (ER-51).
- **Writes:** only inside the worktree or into a cache that already has an entry. Nothing writes the user's toolchains: a
  `machine-tool` (cargo-about, the xwin target) is checked and named, never installed by the step (ER-14).
- **ER-62:** the declaration holds repo-relative paths and `./dev` commands only; the dev-targets folder comes from
  `git config paddock.worktreeRoot`; the only machine path is in the git-ignored `apps/debrief/.cargo/dev-test.toml`, whose one writer is
  `./dev debrief test-setup` (it replaced `.cargo/libduckdb.toml`).

## As built (option B, decision 263, 2026-12-04; branch `feat/worktree-prerequisites`)

Coordinator decisions inside option B, made when the build found the sixth place:

- **One libduckdb mechanism:** the pinned fetch script. The `libduckdb` entry's setup is `./dev debrief test-setup --lib-only` (step 1 of
  `test-setup`: the verified copy or the script's fetch, then the config without `DEBRIEF_PLUGINS`). `generators.toml`'s `ts-debrief-wire`
  `needs` it and `test-setup` requires it, so both read the one place; `cargo xtask libduckdb`, its `libduckdb.toml` and the xtask's
  download dependencies are deleted. Callers of the xtask before: `generators.toml` (`setup`), `generators/run.rs` (a message),
  `apps/debrief/docs/development.md` and two comments; none else.
- **`debrief-test-setup` is an `on-demand` entry** (`./dev debrief test-setup` as its setup, `requires = ["libduckdb"]`): it builds
  binaries, so `worktree add` never runs it; only the eager entries (`node-modules`, `sccache-config`) are made by `add`.
- **The register** `docs/prerequisites.toml` has `id`, `what`, `scope`, `when`, `cost`, `provides`, `keys`, `check` (`files`, `setup` or a
  command with `expect`), `requires`, `setup`, `lock`, `owner`; its reader refuses an unknown key, a machine path, an `npm ci` setup and
  a `requires` not declared earlier. `keys` hold the content key (a file's bytes, or a folder's committed tree id) that the last good setup saw,
  in `<git dir of the worktree>/paddock-ready/<id>.key`, under the `worktree-ready` kept-folders entry. A folder key does not see an
  uncommitted edit (the ui build guard still refuses a stale `ui/dist` at load).
- **Callers:** `worktree add` (eager entries, failures a warning), `merge sync-member` (eager entries plus what the due generators `need`,
  before its rows; a tree that is not ready ends it NOT MEASURED), `./dev worktree ready [--needs]`. `merge ready-check` lanes (WP-3)
  follow once `feat/merge-ready-check` is on main: they call `prerequisites::ready_in` after their reset and merge.
- **Removed:** the `deps_note` path and its `npm ci -w conformance` runner and tests (`worktree/ops.rs`), `deps_cache::warm_note`, the 8
  `setup` strings of `generators.toml` (replaced by `needs`), the hand-run `sccache env` step after an add, `cargo xtask libduckdb`
  (487 lines with tests, five dependencies, the `libduckdb.toml` include). `auto_setup` was never on main and is not built (decision 264).
- **Eager `add` now waits:** the old `warm_note` never waited and never built; `./dev deps install` may wait for a cache's per-key lock
  or run the one `npm ci` that fills a cold cache. That is the cost of one mechanism (the cache's own lock and bounds apply).

## Checks this relies on (ADR 0096)

- **Built on origin/main:** the generators registry's unknown-key check (`generators/registry.rs`); exit code 6 = not measured
  (`crates/paddock-cli/src/exit.rs`); the deps cache's per-key locks (`deps_cache.rs`); the worktree add deps step (`worktree/ops.rs`);
  the kept-folders register test (`kept_folders/tests.rs`).
- **Held on a named branch:** the push row reading a child's exit 6 as not measured, and `auto_setup` (to be dropped), on
  `fix/sync-member-runs-generator-setup` (6ca70bbda); the ready-check lanes on `feat/merge-ready-check` (af99e3fbf), which must land
  before WP-3.
- **Prerequisites (not built):** `./dev worktree ready` with a test that each prerequisite runs at most once under the lock, and a
  positive control in which a missing file makes the step act and a present one makes it skip; the `needs` validation test.

## Work packages (option A)

- **WP-1 (0.5 d):** `./dev worktree ready`, the `needs` key, the validation test; drop `auto_setup` (rebase the pending fix to its
  exit-6 commit only).
- **WP-2 (0.25 d):** `merge sync-member` calls it on the merged tree before its rows.
- **WP-3 (0.25 d):** the ready-check lanes call it after the reset and merge; after `feat/merge-ready-check` lands.
