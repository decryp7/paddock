# Debrief — engineering rules for coding agents and contributors

Debrief is an IDE for analysing logs and diagnostic files: a Rust engine (`crates/debrief-core`),
a Tauri 2 shell (`app/src-tauri`) and an Angular 22 UI (`app/src`). See README.md for
the architecture and user-facing behaviour.

## Paddock rules and the monorepo

Debrief lives in the Paddock monorepo (`paddock/apps/debrief`, ADR 0014). The family's binding rules are
[docs/rules.md](../../docs/rules.md) and the monorepo's working rules (worktrees, one npm workspace at the repo root,
affected tests, ownership) are the root [AGENTS.md](../../AGENTS.md); read both first. This file is Debrief's own part.
CI is `.gitea/workflows/debrief.yml` at the repo root (plus `debrief-bench`, `-corpus`, `-fuzz`, `-mutants`); it runs
when `./dev plan --ci --app debrief` says the change reaches Debrief.

<!-- paddock:block design-principles rev=7910d082 -->
## Design principles

Apply these deliberately. They are not decoration:

- **Single responsibility.** One reason to change per module, type and component. Split a file when it starts doing
  several jobs; keep request/response DTOs apart from the logic that produces them.
- **Open/closed.** Extend by adding, not editing: a new kind of thing is a new implementation of an existing trait or a
  new configuration entry, not a special case in shared code.
- **Liskov.** Every implementation of a trait or interface honours its documented contract: same error semantics, no
  surprising panics.
- **Interface segregation.** Keep traits and TypeScript interfaces small and purpose-built.
- **Dependency inversion / code against abstractions.** Tauri commands depend on traits (ports), never on a concrete
  store, pipe or OS API. Angular components never call Tauri `invoke` directly: they go through the backend injected by
  DI token (the real Tauri backend, or the mock for browser development and tests), and state lives in SignalStores.
- **Pure core, thin edges.** Parsing, rules, formatting, geometry and state machines are pure functions with time and
  I/O passed in; processes, files, network and the OS stay thin.
- **Ports and adapters.** The core never depends on an adapter (Tauri, a database, an OS API).
- **Parse, don't validate.** Convert untrusted input (file bytes, IPC JSON, config files, network replies) into typed
  values once, at the edge, and work with the types afterwards.
- **Make illegal states unrepresentable.** Prefer enums and newtypes over strings, flags and `Option` combinations that
  can disagree.
- **Command-query separation.** Queries have no side effects; only explicit commands mutate.
- Also: separation of concerns, high cohesion and low coupling, KISS, YAGNI, DRY with the rule of three before
  abstracting, composition over inheritance, Law of Demeter, least astonishment (sensible defaults, per-item overrides),
  fail fast with a message that tells the user what to fix, and leave touched code better than you found it.
<!-- /paddock:block design-principles -->

## Security and robustness

The app reads untrusted, possibly huge files and renders their content:

- Never trust the webview. Validate every IPC argument in Rust; open only paths the user
  chose (dialog, drag-and-drop, command line); canonicalize them.
- Tauri capabilities stay least-privilege: only the plugins and permissions the UI uses,
  no `fs`/`shell` wildcards, no remote content. Keep the CSP free of `unsafe-eval` and
  remote origins. Never bind log text with `[innerHTML]`.
- Parsers never panic on any input and enforce limits (`MAX_LINE_LEN`, user regexes via
  `user_regex::compile`, which caps pattern length and compiled size).
- No `unwrap()`/`expect()` on user data or I/O outside tests. Library errors are typed; the
  app edge converts them to messages for the UI.
- Long-running work runs off the UI thread; large results are paged or bucketed, never
  sent in one reply.
- Logs must not contain file contents by default; any crash reporting is opt-in.

## Languages

- All code that ships inside Debrief is Rust (engine, shell, plugins, workers, profiler agent) plus the
  Angular UI. Don't add C#, C++, Python or other runtimes to the app itself.
- Plugins are Rust only and always run out of process (docs/adr/0017): a plugin depends on `debrief-plugin-api`
  alone (never on `debrief-core`), is served by `debrief_plugin_api::serve`, and talks to Debrief over the one IPC
  (`debrief-ipc`: length-prefixed postcard frames on a private local stream). There are no SDKs for other languages,
  no gRPC and no in-process plugins. Code that several plugins or the agent share is a library crate, not a
  plugin service.

<!-- paddock:block where-logic-lives rev=aceff590 -->
## Where logic lives

- **The Rust core is the single source of truth** for data and behaviour: parsing, rules, state machines, configuration,
  analysis and exports. Results are computed in Rust and returned through ports and Tauri commands.
- **Angular is the presentation layer**: layout, interaction state (selection, zoom, open panels, unsaved form edits),
  rendering and formatting of what the engine returns. It must not re-implement domain rules. If the UI needs a
  computation (a preview, a validation, a count), add an engine operation and a command for it instead of writing it in
  TypeScript. Small purely visual transforms are fine.
- **The mock backend** exists for browser development and UI tests only. It mimics the contract with plausible data; it
  is never the reference for behaviour, and a feature is not "done" until it works against the real engine.
- Validation that matters is done in Rust; the UI may validate early for convenience, but the engine re-validates.
<!-- /paddock:block where-logic-lives -->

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

<!-- paddock:block working-in-parallel rev=509af0b8 -->
## Working in parallel (agents)

- Each task owns an explicit set of files; don't edit outside it. Shared integration points (`lib.rs` files, the
  workspace `Cargo.toml`, the wire types and DTOs) are changed by the integrating agent only, or by adding a single
  declared line.
- Don't run `cargo fmt --all` / `cargo clippy --fix` across the workspace while others are editing; format your own
  files (`rustfmt <files>`). Use a private build folder, passed as `--config build.target-dir=...` (never `CARGO_TARGET_DIR`).
- Before committing, check the subject: `./dev conformance commit-lint --subject "<subject>"` (at
  most 100 characters; detail goes in the body). A rejected commit commits nothing and leaves your staged files as they are:
  shorten the subject and commit again, never amend an earlier commit.
- Commit only complete, owned work. Never commit a workspace `Cargo.toml` listing crates whose sources aren't
  committed. After committing, verify the committed tree in isolation (`git archive HEAD`, then build and test) before
  pushing larger changes.
- Windows-only and macOS-only code is checked and tested on its own CI runner; code that needs no platform SDK must at
  least type-check for the other targets (`cargo check --target x86_64-pc-windows-msvc`).
<!-- /paddock:block working-in-parallel -->

## Contracts

- The UI ↔ backend wire contract is `app/src/app/core/api.types.ts` (camelCase JSON).
  Any change there must be mirrored in the Rust DTOs, and vice versa, in the same change.
- The profile schema is `crates/debrief-core/src/default_profile.toml`, which also serves as its
  documentation. Keep new keys optional (merged over defaults) and documented there.

## Testing and quality gates

- Every change ships with tests. Every bug fix starts with a failing regression test.
- Coverage targets: `debrief-core` ≥ 99% lines (`cargo llvm-cov -p debrief-core --summary-only`),
  Angular ≥ 80% lines overall and near 100% for stores, services and pure utilities.
- End-to-end engine behaviour is tested against `/samples` (`crates/debrief-core/tests`).
  Regenerate samples with `cargo xtask gen-samples`; don't hand-edit them.
- UI tests are layered: unit/component tests (Vitest + TestBed) for logic and components;
  Playwright end-to-end flows against the browser build with the mock backend (Chromium and
  WebKit); a few WebdriverIO + `tauri-driver` smoke tests of the real app (Windows/Linux only).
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
  (cd ../.. && npm ci)   # once: the monorepo's one npm workspace
  (cd app && npm audit --omit=dev --audit-level=high && npx ng build && npx ng test --watch=false)
  ```

## Dependencies and releases

- Prefer well-maintained, permissively licensed dependencies (`deny.toml` lists the allowed
  licences). Commit `Cargo.lock` and the root `package-lock.json`; install with `npm ci` at the repo root.
- Renovate (the repo root's `renovate.json`) updates dependencies and pins CI actions to commit digests. Gitea Actions
  needs the v3 artifact actions.
- Use Conventional Commits (`feat:`, `fix:`, `refactor:`, `test:`, `docs:`, `ci:`, `chore:`)
  so changelogs can be generated. Releases are `debrief-vX.Y.Z` tags following semver (ADR 0014 §4).
- Record significant architecture decisions as ADRs in `docs/adr/`.

<!-- paddock:block style rev=e5db9004 -->
## Style

- Match the surrounding code: naming, comment density (doc comments on public items, comments only where intent isn't
  obvious), idioms. Rust uses `rustfmt.toml` (max_width 140). Never run `prettier --write` on TypeScript.
- UI: standalone components, signals, OnPush, CSS custom properties for theme tokens (dark and light), accessible markup
  (real buttons, labels, aria-labels on icon buttons), sentence-case copy, verb plus object on buttons.
- UI building blocks: use **Angular CDK** for behaviour and accessibility (menus, overlays, dialogs, listbox, scrolling)
  instead of hand-rolling them, and **Angular Material first** (rule 47: use a Material component wherever one fits), themed through the
  `--pd-*` tokens. Icons are inline SVG registered with `MatIconRegistry`; no icon fonts and no icon URLs fetched at run time (the
  CSP forbids it).
- Status colours always come with words; validate colours for contrast and colour-vision deficiency.
<!-- /paddock:block style -->

<!-- paddock:block working-practices rev=937281fb -->
## Working practices

- Flaky or platform-dependent failures cite the vendor's documentation in the commit (ER-28; the bug-fix skill has the steps).
- Research official sources before choosing libraries or relying on another program's behaviour, and record what you
  found and when in the ADR or doc comment. Prefer well-maintained, permissively licensed dependencies.
- Navigate code with Serena's symbol tools (find symbol, references, overview) when they are available instead of
  reading whole files; it saves context and cost.
- Delegate mechanical or well-specified work (refactors with a precise spec, test scaffolding, docs) to cheaper models.
  Keep architecture and review on the main model.
- Share first (rule 42): check Paddock's crates and packages before writing anything an app copy would duplicate.
- Record every benchmark you quote (rule 48): first as a results block in the app's `docs/performance.md` (shared code:
  `docs/benchmarks.md`), then link it from the ADR, plan, CHANGELOG, commit or PR that quotes the number.
- Specs never wait a fixed number of event-loop turns and never leave a patch behind (rule 49): wait on the condition
  (Debrief's `openDialog()` in `testing/helpers.ts`), never let an optional chain perform a test's
  action, and patch a prototype only with `vi.spyOn` (restored after each test).
- Spend CI only on what a change needs (rule 50): one run per branch head, none while review fixes are pending or for a
  branch already merged elsewhere, none for docs-only changes; branches run the affected plan, full gates once on main.
- A change that touches an app's release path builds that app's installers before it lands on main (rule 54): the batch
  dispatches `<app>-release.yml` with gates on and the bundle built, once per train or batch that touches the release path;
  passing tests alone is not enough.
- One implementation per mechanism (rule 55): a mechanism listed in `docs/known-copies.toml` is fixed in its canonical
  implementation and every copy in the same change, each with a failing test first, or names the copy it skipped, and why, in the commit body; a freeze does not stop such a fix; a new copy needs its entry and a delete-by tag, an entry leaves
  with its files, and a date moves to a later release line only with the user's approval; a reached delete-by tag is a warning, not a tag block (user, 2026-11-11); no check enforces it, the reviewer and the steward check the register by hand (the `reland-rule` pair, merge_check::reland and commit-lint, and the register's shape are the only things tests read from it).
- Slow means two questions (rule 13, merged with 14, 15 and 51): can more threads or workers run it (bounded by the kind of work), and can it be made
  cheaper (less work per item, no repeats, a cheaper algorithm or format, caching, batching, skipping)? Measure both;
  thread counts are Settings with an "Auto" default; a long or bulk operation's design has a "Parallelism and cost" section.
- Never act on a reusable OS name read earlier (rule 53): hold it (handle, job, listener) or verify its identity (pid plus
  start time, `paddock_proc::ProcessId`) immediately before acting; kills go through `paddock_proc` (Clippy
  `disallowed-methods` and C53 check it, ADR 0033). A discovery file that names a pid or port (Dyno's `agent.json`) is
  only a hint: act on it after a held lock or a live connection proves the process is there, and remove it only if it is
  still the same file (same pid and start time).
- Work a person waits for never runs at an OS's starvable background level (rule 52: macOS QoS `BACKGROUND`,
  `PRIO_DARWIN_BG`, `taskpolicy -b`/`-c background`/`-c maintenance`/`-d throttle` and `IOPOL_THROTTLE`; Windows
  background modes, idle priorities and EcoQoS; Linux `SCHED_IDLE` and idle I/O; for a service, launchd `ProcessType`
  `Background` (or `Adaptive` without XPC) and `LowPriorityIO`, systemd `CPUSchedulingPolicy=idle` and
  `IOSchedulingClass=idle`): bulk work (long, with progress and Cancel: walks, scans, compaction, exports) uses
  `QOS_CLASS_UTILITY`, nice 10 or `THREAD_PRIORITY_BELOW_NORMAL`; live work (a person waits on it within a deadline or
  for a screen to fill: requests, probes, a sampler, a page refresh) may use the first two but stays at the normal level
  on Windows; a thread holding a lock that live work waits on is live, or must not hold the lock across slow work; a
  starvable level only for work nobody waits on, with a `conformance: background-qos — <why>` comment (C54).
<!-- /paddock:block working-practices -->

## Paddock rules (binding)

The family's binding rules are [docs/rules.md](../../docs/rules.md), the one source (ADR 0014 §9: included by link, never copied).
Read them, and the root [AGENTS.md](../../AGENTS.md), before any change. Where an older rule in this file disagrees, they win.
