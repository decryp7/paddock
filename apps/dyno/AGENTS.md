# Dyno — engineering rules for coding agents and contributors

Dyno watches your PC and, when you ask, manages its power and nothing else ([ADR 0021](docs/adr/0021-monitoring-only.md), amended by [ADR 0032](docs/adr/0032-power-keep-awake-wake-on-lan-idle-actions-energy.md)): a pure Rust core (`crates/dyno-core`), OS adapters
(`crates/dyno-platform`), a background agent that samples, keeps history and raises alarms (`crates/dyno-agent`), one IPC (the family's `paddock-ipc`) shared with out-of-process plugins
(`crates/dyno-plugin-api`, `crates/dyno-plugin-host`), a Tauri 2 shell (`app/src-tauri`) and an Angular UI
(`app/src`). See README.md for what it does and `docs/adr/` for why it is built this way.

## Paddock rules (binding)

The family's binding rules are [docs/rules.md](../../docs/rules.md), the one source (ADR 0014 §9: included by link, never copied).
Read them, and the root [AGENTS.md](../../AGENTS.md), before any change. Where an older rule in this file disagrees, they win.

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

## Safety

Dyno only watches ([ADR 0021](docs/adr/0021-monitoring-only.md)), with these exceptions, all on the person's request: power state ([ADR 0032](docs/adr/0032-power-keep-awake-wake-on-lan-idle-actions-energy.md): keep awake, Wake-on-LAN, and sleep, hibernate or shut down by the normal path, never forced), and the optional helper's scheduled wakes and pinned disk-health tool install ([ADR 0027](docs/adr/0027-helper-for-1-1-0.md)). Therefore:

- **Never change the machine** (the exceptions above; tests never hold, sleep or wake a real machine: fakes behind `paddock_power::PowerOs`). No process action (end, suspend, cap, priority), no delete, move or restore of files, no
  setting or startup change, no tuning. Code that does any of this is removed, not hidden behind a flag. What Dyno writes is its
  own data: history, settings, alarm acknowledgements, mutes and notes, snapshots, baselines and the exports the user saves.
- **Reads are bounded.** External tools and OS calls run with timeouts; a missing tool or right is an unavailable reading with a
  reason, never an exception.
- **The privileged helper is optional** (ADR 0027). The app and the agent run with the user's rights and never elevate themselves; the helper, turned on in Settings, reads what needs administrator rights, sets Dyno's own scheduled wakes (macOS, Linux) and installs the pinned disk-health tool on request (Windows), with an audit log. Without it a reading the OS withholds is `Reading::Unavailable` with a plain reason, never 0; other accounts' processes are one "Other users" row. The helper validates every frame again and audits every call.
- **Plugins are sensors only.** There is no cleanup or action provider.
- **Tests act only on what they create.** Dummy processes the test spawns, temp folders it creates, registry keys
  under a test key it deletes afterwards. Never touch, kill or inspect anything else in a way that could change the
  developer's or CI machine (the macOS runner is a person's real Mac).

## Security and robustness

Dyno reads untrusted data (process names, command lines, file names, plugin output) and renders it:

- Never trust the webview: every request is parsed into `dyno_core::protocol::Request` and validated in Rust (the
  agent re-validates). Never trust another process: frames are bounded (`MAX_FRAME`) and authenticated with a
  per-launch token.
- Tauri capabilities stay least-privilege: only the plugins and permissions the UI uses, no `fs`/`shell` wildcards,
  no remote content. Keep the CSP free of `unsafe-eval` and remote origins. Never bind process or file names with
  `[innerHTML]`.
- Parsers never panic on any input and enforce limits (settings size, detail list
  caps, scan item caps, frame size).
- No `unwrap()`/`expect()` on user data or I/O outside tests (clippy warns on both). Library errors are typed; the
  app edge converts them to messages for the UI.
- External tools (`powercfg`, `lsof`, `codesign`, `docker`, `schtasks`) always run with timeouts through
  `dyno_platform::process` and without a console window on Windows.
- Long-running work (scans, details, facts) runs off the sampling thread and off the UI thread; results are paged or
  capped.
- Logs never contain file contents, command lines or secrets by default; any crash reporting is opt-in. Secrets
  (the local web API key) live only in the OS credential store; on macOS nothing of Dyno's reads the Keychain (a read waits behind a
  password dialog after every update of an ad-hoc signed build), so the Wake-on-LAN SecureOn passwords are owner-only files
  (`<data folder>/secrets`, out of backups) and the AI access key list is `mcp-keys.json`.

## Languages

- All code that ships inside Dyno is Rust (core, platform, agent, plugins, Tauri shell) plus the Angular UI.
  Don't add C#, C++, Python, PowerShell or other runtimes to the product.
- Plugins are Rust only and always run out of process: a plugin depends on `dyno-plugin-api` alone, is served by
  `dyno_plugin_api::serve`, and talks to Dyno over the one IPC (`paddock-ipc`: length-prefixed postcard frames on a
  private local stream).
- `unsafe` is denied workspace-wide. The OS integrations that need FFI get one small module each with
  `#[allow(unsafe_code)]` and a `// SAFETY:` comment on every `unsafe` block, and tests on that platform's CI runner.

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

- **Contain failures.** One bad process, file, plugin or sensor never takes down sampling or the app. Plugins run
  out of process with timeouts and memory caps and are quarantined after repeated failures. The agent is a separate
  process: if it dies the app shows it and restarts it; if the app dies the agent keeps measuring.
- **Degrade, don't fail.** Missing sensors, missing rights, locked files and unavailable tools produce a clear
  message (`Reading::Unavailable`, `PlatformError` with a next step) instead of an exception.
- **Recoverable state.** Settings and the alarm log are versioned, written atomically with a backup, and
  loading tolerates damage (falls back to the backup, then the defaults). The history database tolerates being
  deleted.
- **Bounded resources.** Respect the existing limits (history retention and downsampling, detail caps, scan caps,
  frame size, Dyno's own CPU budget of ~1 %) and add limits for any new unbounded input.
- **Every robustness behaviour has a test that triggers the failure** (crashing or hanging plugins, corrupt
  settings, a reused pid, a protected process, locked files, a stale scan, a missing sensor).
- **Newer-only state (ADR 0034).** State read under a lock and then stored, pushed or acted on after the lock was let go carries
  the generation it was read at (`dyno_core::newer`: a `Generation` and a `NewerSlot`), or the read and the act are one hold of the
  lock, or the check is made by the one thread that orders the work. A review asks it of every new read-then-act, and a new one has
  a seam test (`scan_with` style) that runs the other caller in between and fails without the fix.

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

- The UI ↔ app wire contract is `app/src/app/core/api.types.ts` (camelCase JSON), mirrored by `dyno_core`'s serde
  types (`protocol.rs` and the types it names). The app ↔ agent contract is `dyno_core::protocol` (with
  `PROTOCOL_VERSION`). The plugin contract is `dyno_plugin_api` (with its API version). Change both sides of a
  contract in the same commit.
- The settings schema is `dyno_core::settings` (with `SCHEMA_VERSION`). New keys are optional with defaults; a
  breaking change bumps the version and adds a migration with a test.

## Testing and quality gates

- Every change ships with tests. Every bug fix starts with a failing regression test.
- Coverage targets: `dyno-core` ≥ 99% lines (`cargo llvm-cov -p dyno-core --summary-only`), Angular ≥ 80% lines
  overall and near 100% for stores, services and pure utilities.
- Coverage is necessary, not sufficient: assert behaviour, include edge cases and error paths. Platform adapters are
  tested on their OS's CI runner against processes and files the tests create.
- UI tests are layered: Vitest + TestBed for stores, services and components; Playwright flows and screenshots
  against the browser build with the mock backend (Chromium and WebKit).
- Before committing, all of these must pass:

  ```sh
  cargo fmt --all --check
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace
  cargo deny --workspace check
  node --test scripts/check-capabilities.test.mjs
  node scripts/check-capabilities.mjs
  (cd app && npm audit --omit=dev --audit-level=high && npx ng lint && npx ng build && npx ng test --watch=false)
  ```

## Dependencies and releases

- Prefer well-maintained, permissively licensed (MIT/Apache-2.0) dependencies (`deny.toml` lists the allowed
  licences). Commit `Cargo.lock` and `package-lock.json`; install with `npm ci` in CI.
- Renovate updates dependencies and pins CI actions to commit digests. Gitea Actions needs the v3 artifact actions.
- Use Conventional Commits (`feat:`, `fix:`, `refactor:`, `test:`, `docs:`, `ci:`, `chore:`) so changelogs can be
  generated (`cliff.toml`); `./dev conformance commit-lint` checks them (the push gate, and C23 in CI's conformance job). Never add Co-Authored-By or AI attribution
  trailers. Releases are `dyno-v*` tags following semver (`docs/releasing.md`).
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
