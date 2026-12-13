# Pitwall — engineering rules for coding agents and contributors

Pitwall is the local LLM server and manager of the suite (Debrief, Pitcrew, Spotter, Dyno and any OpenAI, Anthropic or
Ollama compatible tool): a Rust core (`crates/pitwall-core`), the server (`crates/pitwall-server`), a
Tauri 2 tray app (`app/src-tauri`) and an Angular UI (`app/src`). See README.md for what it does and `docs/adr/` for why
it is built this way.

## Paddock rules (binding)

The family's binding rules are [docs/rules.md](../../docs/rules.md), the one source (ADR 0014 §9: included by link, never copied).
Read them, and the root [AGENTS.md](../../AGENTS.md), before any change. Where an older rule in this file disagrees, they win.

## Privacy: local only (non-negotiable)

This is the user's explicit requirement and overrides every other consideration (ADR 0001):

- **Nothing leaves the machine.** No cloud engines or backends, no telemetry, no analytics, no crash upload, no
  "phone home" update pings beyond the opt-in app updater. No prompt, response, file name, model name or usage number
  is ever sent anywhere.
- **The only outbound traffic** is downloading engines and models **the user asked for**, from the hosts in
  `pitwall_core::privacy::DOWNLOAD_HOSTS`, over HTTPS, shown in the UI with their host, plus, only once the user turned it
  on, the check-only model update queries (repository ids of models already downloaded, ADR 0017). There is no Offline mode (removed in 1.1).
- **The request path has no HTTP client.** Only `pitwall_server::egress` may build one (clippy's
  `disallowed-methods` enforces it; `egress.rs` is the single allowed place). Engines are reached only through
  `pitwall_server::loopback`, whose address type cannot hold anything but 127.0.0.1. The test
  `request_handlers_cannot_reach_the_network` fails if a route handler can open an outbound connection.
- Requests never cause fetching: images must be inline data, `previous_response_id` and remote URLs are refused,
  tools run locally.
- Logs never contain prompts, responses or secrets; request
  content is kept for the inspector only when the user turns it on, on this machine.
- A change that adds any outbound connection needs an ADR and the user's approval. When in doubt, don't.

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

Pitwall runs native engines on untrusted model files and answers requests from other programs:

- Never trust a request, the webview, or an engine: validate every field in Rust at the edge. The API binds
  127.0.0.1 only unless the user turns on LAN exposure (TLS, keys required; ADR 0007). `Host` and `Origin` headers are
  checked (DNS rebinding, cross-site requests).
- Per-app API keys: stored hashed (SHA-256 of a 256-bit secret), shown once, compared in constant time; the admin key
  the app uses lives in the OS credential store. Never log a key.
- Never run a binary that is not verified: engines come only from the pinned catalog
  (`pitwall_core::runtimes::catalog`), SHA-256 checked before unpacking, unpacked defensively, self-tested before
  use, with roll back.
- Engines run as child processes with an empty environment plus an allow-list, a random API key in the environment,
  `--offline`, no window, below-normal priority, tied to the server's lifetime, with timeouts, health checks and
  restart backoff.
- Tauri capabilities stay least-privilege: only the plugins and permissions the UI uses, no `fs`/`shell` wildcards, no
  remote content. Keep the CSP free of `unsafe-eval` and remote origins. Never bind model output with `[innerHTML]`.
- Parsers never panic on any input and enforce limits (`MAX_EVENT_BYTES`, request body size, message/image/tool
  counts, GGUF header limits, archive entry and size caps, `MAX_SETTINGS_BYTES`).
- No `unwrap()`/`expect()` on user data or I/O outside tests (clippy warns on both). Library errors are typed; the
  edges convert them to the API family's error shape or a `CommandError` for the UI.
- Nothing runs elevated. Child processes always go through `pitwall_server::process` (no console window, bounded).
- Long-running work runs off the request and UI threads; listings are paged; streams are bounded.

## Languages

- All code that ships inside Pitwall is Rust (core, server, Tauri shell) plus the Angular UI. Don't add C#,
  C++, Python or other runtimes to the product. Engines are third-party binaries Pitwall downloads, not code it ships.
- There is no plugin system (ADR 0010). Engines are `Engine` trait adapters that run as separate processes managed by the
  server; no third-party code runs inside the Pitwall process.
- `unsafe` is denied workspace-wide. An OS integration that needs FFI gets one small module with
  `#![allow(unsafe_code)]` and a comment on every `unsafe` block, and tests on that platform's CI runner.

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

- **Contain failures.** One engine's crash, one bad model file or one slow request never takes down the
  server or another model. The app can crash or close without stopping the server.
- **Degrade, don't fail.** No engine installed, no GPU, no network, a locked file, a gated model or a full disk
  produce a clear message and a next step instead of an exception. A request that does not fit in memory is queued or
  answered with the typed `insufficient_memory` error — never pushed into swap.
- **Never unload a busy model.** Memory release (idle, pressure, yield) never touches a model serving a request
  (`pitwall_core::memory`, with a test).
- **Recoverable state.** `settings.toml`, `apps.json`, the library index and metrics are versioned, written atomically
  with a backup, and loading tolerates damage (the backup, then the defaults). New persistent state must do the same.
- **Bounded resources.** Respect the existing limits and add limits for any new unbounded input.
- **Every robustness behaviour has a test that triggers the failure** (crashing or hanging engines, corrupt model or
  archive, checksum mismatch, failed self-test and roll back, damaged settings, full queue).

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

- The client contract apps code against is the standard APIs plus `/x/v1/…` (ADR 0003, ADR 0009), versioned by
  `pitwall_core::API_VERSION`. Within a version, changes are additive only.
- The UI ↔ app wire contract is `app/src/app/core/api.types.ts` (camelCase JSON), mirrored by `pitwall_core::mgmt`.
  Change both sides of a contract in the same commit.
- The settings schema is `pitwall_core::config` (with `SCHEMA_VERSION`). New keys are optional with defaults; a
  breaking change bumps the version and adds a migration with a test.

## Testing and quality gates

- Every change ships with tests. Every bug fix starts with a failing regression test.
- Coverage targets: `pitwall-core` ≥ 99% lines (`cargo llvm-cov -p pitwall-core --summary-only`), Angular ≥ 80% lines
  overall and near 100% for stores, services and pure utilities.
- API compatibility: the contract tests in `pitwall_core::api` and `crates/pitwall-server/tests` pin the request and
  response shapes of the official OpenAI, Anthropic and Ollama SDKs; the fake llama-server covers engine behaviour.
  A real end-to-end test downloads the pinned CPU build and a tiny model when `PITWALL_LLAMA_E2E=1`.
- Coverage is necessary, not sufficient: assert behaviour, include edge cases and error paths. Every parser has a
  proptest "never panics" property.
- Before committing, all of these must pass:

  ```sh
  cargo fmt --all --check
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace
  cargo deny --workspace check
  node --test scripts/ci/*.test.mjs docs/diagrams/src/*.test.mjs
  node --test conformance/test/*.test.mjs   # (repo root) the shared scripts: commit lint, latest.json, publish, check-index
  (cd app && npm audit --omit=dev --audit-level=high && npx ng lint && npx ng build && npx ng test --watch=false)
  ```

## Dependencies and releases

- Prefer well-maintained, permissively licensed (MIT/Apache-2.0) dependencies (`deny.toml` lists the allowed
  licences). Commit `Cargo.lock` and `package-lock.json`; install with `npm ci` in CI.
- Renovate updates dependencies and pins CI actions to commit digests. Gitea Actions needs the v3 artifact actions.
- Updating the pinned llama.cpp release (`crates/pitwall-core/src/runtimes/llama-runtimes.json`) is a reviewed change
  that must pass the end-to-end test.
- Use Conventional Commits (`feat:`, `fix:`, `refactor:`, `test:`, `docs:`, `ci:`, `chore:`) so changelogs can be
  generated (`cliff.toml`); the shared commit-lint checks them (`./dev conformance commit-lint`). Releases are `pitwall-v*` tags following semver
  (`docs/releasing.md`). Never add Co-Authored-By or AI attribution lines.
- Record significant architecture decisions as ADRs in `docs/adr/` (numbered, with status, context, decision,
  consequences).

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

## Lessons from the suite

Read [docs/suite-lessons.md](docs/suite-lessons.md) before changing build, bundle, window, service, test or CI code:
it lists the pitfalls Debrief and Pitcrew already hit (CSP and inline styles, macOS signing and drag regions,
launchd/systemd PATH, Remote Desktop sessions, conhost, Linux threads, test hygiene, release-build budgets).
