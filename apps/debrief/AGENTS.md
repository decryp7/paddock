# Debrief — engineering rules for coding agents and contributors

Debrief is an IDE for analysing logs and diagnostic files: a Rust engine (`crates/debrief-core`),
and the app's services (`app/src-tauri`, a library). The web window is gone (roadmap 1706): until the GPUI version there is
no app to start. See README.md for the architecture and user-facing behaviour.

## Paddock rules and the monorepo

Debrief lives in the Paddock monorepo (`paddock/apps/debrief`, ADR 0014). The family's binding rules are
[docs/rules.md](../../docs/rules.md) and the monorepo's working rules (worktrees, one npm workspace at the repo root,
affected tests, ownership) are the root [AGENTS.md](../../AGENTS.md); read both first. This file is Debrief's own part.
CI is the job `app debrief` of `.gitea/workflows/ci.yml` at the repo root, as its contract [paddock.ci.json](paddock.ci.json) says; it runs when the
change reaches Debrief. `debrief.yml` adds a daily run that no landing waits for, beside `debrief-bench`, `-corpus`, `-fuzz` and `-mutants`.

## Security and robustness

The app reads untrusted, possibly huge files and renders their content:

- Never trust the window. Validate every argument where it enters; open only paths the user
  chose (dialog, drag-and-drop, command line); canonicalize them.
- The app has only the rights that it needs, no wildcards, and shows no content from the internet. Text from outside is shown as text, never as
  markup, and is never run.
- Parsers never panic on any input and enforce limits (`MAX_LINE_LEN`, user regexes via
  `user_regex::compile`, which caps pattern length and compiled size).
- No `unwrap()`/`expect()` on user data or I/O outside tests. Library errors are typed; the
  app edge converts them to messages for the UI.
- Long-running work runs off the UI thread; large results are paged or bucketed, never
  sent in one reply.
- Logs must not contain file contents by default; any crash reporting is opt-in.

## Languages

- All code that ships inside Debrief is Rust (engine, app, plugins, workers, profiler agent). Don't add C#, C++, Python or other runtimes to the app itself.
- Plugins are Rust only and always run out of process (docs/adr/0017): a plugin depends on `debrief-plugin-api`
  alone (never on `debrief-core`), is served by `debrief_plugin_api::serve`, and talks to Debrief over the one IPC
  (`debrief-ipc`: length-prefixed postcard frames on a private local stream). There are no SDKs for other languages,
  no gRPC and no in-process plugins. Code that several plugins or the agent share is a library crate, not a
  plugin service.

## Robustness

- **Contain failures.** A bug in one file, plugin, panel or command must never take down the
  app or poison later work:
  - Plugin contributions are always registered through `PluginRegistry`, which wraps them in
    guarded adapters (`debrief_core::guard`): panics become errors attributed to the plugin, and
    repeat offenders are quarantined. Never call plugin code outside these adapters.
  - Per-file work (`import_file`) runs under `guard::catch`: one bad file is reported as
    unrecognised with a reason; the rest imports.
  - Shared state behind locks recovers from poisoning (`store_read`/`store_write`); never
    `unwrap()` a lock.
  - Each UI panel has an error boundary; a failed request shows an inline error with Retry.
- **Degrade, don't fail.** Missing paths, locked files, unavailable tools, missing rights and
  platform limits produce a clear message (and a next step: retry, elevate, convert) instead of
  an exception. External tools always run with timeouts.
- **Recoverable sessions.** Work in progress is autosaved (session file) and an unclean
  shutdown offers restore and safe mode. New persistent state must be versioned and must
  tolerate missing/corrupt files by falling back to defaults.
- **Bounded resources.** Respect the existing limits (line size, regex size, archive
  expansion, result caps) and add limits for any new unbounded input.
- **Every robustness behaviour has a test that triggers the failure** (crashing plugins,
  corrupt files, locked files, poisoned locks, missing tools).

## Contracts

- The types a window gets are the Rust DTOs (`crates/debrief-core/src/api.rs` and beside the services in `app/src-tauri`). Any change there
  must be mirrored on the other side, and vice versa, in the same change.
- The profile schema is `crates/debrief-core/src/default_profile.toml`, which also serves as its
  documentation. Keep new keys optional (merged over defaults) and documented there.

## Testing and quality gates

- Every change ships with tests. Every bug fix starts with a failing regression test.
- Coverage targets: `debrief-core` ≥ 99% lines (`cargo llvm-cov -p debrief-core --summary-only`).
- End-to-end engine behaviour is tested against `/samples` (`crates/debrief-core/tests`).
  Regenerate samples with `cargo xtask gen-samples`; don't hand-edit them.
- Coverage is necessary, not sufficient: assert behaviour, include edge cases and error
  paths. Planned next: proptest "never panics" properties and cargo-fuzz targets for every
  parser, and cargo-mutants to measure test strength.
- In a fresh worktree run `./dev debrief test-setup` first (pinned libduckdb, store worker, plugins, `DEBRIEF_PLUGINS`; idempotent;
  docs/dev-setup.md, "Tests"); without it the real store worker test reports NOT MEASURED.
- Before committing, all of these must pass:

  ```sh
  cargo fmt --all --check
  cargo clippy --workspace --all-targets -- -D warnings
  cargo nextest run --workspace && cargo test --workspace --doc
  cargo deny --workspace check
  ```

## Dependencies and releases

- Prefer well-maintained, permissively licensed dependencies (`deny.toml` lists the allowed
  licences). Commit `Cargo.lock`.
- Renovate (the repo root's `renovate.json`) updates dependencies and pins CI actions to commit digests. Gitea Actions
  needs the v3 artifact actions.
- Use Conventional Commits (`feat:`, `fix:`, `refactor:`, `test:`, `docs:`, `ci:`, `chore:`)
  so changelogs can be generated. Releases are `debrief-vX.Y.Z` tags following semver (ADR 0014 §4).
- Record significant architecture decisions as ADRs in `docs/adr/`.
