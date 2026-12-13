# Sighter — engineering rules for coding agents and contributors

Sighter finds UI elements by sight: a recorder, a labelling and training studio, and a local locator server that tests
query. The stack follows the Paddock family: a Rust core, a Tauri 2 shell and an Angular UI. **No product code exists
yet**; the design is `docs/proposal.md` (open questions pending). Read it and `docs/suite-lessons.md` before building.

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

## Sighter-specific rules

- **Vision first.** Locating works from pixels alone. Accessibility trees (UIA, AX, AT-SPI, DOM) are an optional
  `LabelSource` that speeds up labelling; nothing at run time may depend on them.
- **Licences of models.** No AGPL, GPL or non-commercial models or weights: no Ultralytics YOLO (v5/v8/v11/v12), no
  YOLOv9/v10, no YOLO-NAS weights, no OmniParser `icon_detect`. Prefer Apache-2.0/MIT detectors (RT-DETR, D-FINE, DEIM,
  YOLOX, RF-DETR after verifying weights). Record every model's licence (including base weights) in the model card and
  verify it against the official repo before adopting.
- **Never click blindly.** Anything that acts on the UI acts on a located, scored element. Unreviewed elements block
  unattended runs; low confidence returns "needs labelling" rather than a guess.
- **Recordings may contain secrets.** Redaction is applied before anything is written, password fields pause capture,
  typed key text is not stored by default, run folders have retention caps, and recordings are never logged, uploaded or
  committed.
- **Tests never touch TCC-protected folders or real user data** (Desktop, Documents, Downloads, Photos, and similar),
  and never capture the developer's real screen content into fixtures. Use generated or synthetic fixtures; derive data
  folder, port and socket names from a test-specific folder, never the production names.
- **Pitwall is always optional.** Recording, labelling, training and locating work without it; Pitwall-assisted features
  (label suggestions, naming, grounding fallback, step descriptions) show a clear "Needs local AI" state instead of an
  error. Use the shared `paddock-pitwall` client, and send batch labelling at Pitwall's batch priority.

## Security and robustness

- Never trust the webview. Validate every IPC argument and every API request in Rust. The server binds loopback only,
  with bounded request sizes and image dimensions. Open only paths the user chose; canonicalize them.
- Tauri capabilities stay least-privilege: only the plugins and permissions the UI uses, no `fs`/`shell` wildcards, no
  remote content. Keep the CSP free of `unsafe-eval` and remote origins. Never bind untrusted text with `[innerHTML]`.
- Local only: no telemetry and no cloud. Crash reporting, if any, is opt-in. Logs contain no screenshots, OCR text or
  secrets by default.
- Parsers and decoders never panic on any input and enforce limits (image size, frame counts, project size). No
  `unwrap()`/`expect()` on user data or I/O outside tests. Library errors are typed; the app edge converts them to
  messages for the UI.
- Capture, inference and training run out of process or off the UI thread, with timeouts; a capture or model fault never
  takes down the studio or the server. Large results are paged.
- Contain failures, degrade with a clear next step, version and migrate persistent state, tolerate missing or corrupt
  files, and bound every unbounded input. Every robustness behaviour has a test that triggers the failure.
- Never await IPC before the first paint; put a plain splash in `index.html` (see `docs/suite-lessons.md`).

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

## Testing and quality gates

- Every change ships with tests; every bug fix starts with a failing regression test. Targets: core ≥ 99% lines,
  Angular ≥ 80% overall and near 100% for stores, services and pure utilities. Coverage is necessary, not sufficient.
- Before committing, once the code exists, these must pass:

  ```sh
  cargo fmt --all --check
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace
  cargo deny --workspace check
  node --test scripts/release/publish.test.mjs
  (cd app && npm audit --omit=dev --audit-level=high && npx ng lint && npx ng build && npx ng test --watch=false)
  ```

## Dependencies, commits and releases

- Prefer well-maintained, permissively licensed (MIT/Apache-2.0) dependencies; `deny.toml` lists the allowed licences.
  Commit `Cargo.lock` and `package-lock.json`; CI uses `npm ci`. Renovate updates dependencies.
- Use Conventional Commits (`feat:`, `fix:`, `refactor:`, `test:`, `docs:`, `ci:`, `chore:`). **Never add a
  Co-Authored-By trailer or any AI attribution** to commits or PRs.
- **Never run `npx prettier --write`**: the TypeScript is not prettier-formatted and it reformats whole files.
- Releases are `sighter-v*` tags following semver, published with `scripts/release/publish.mjs`. Never tag a `[skip ci]` commit;
  read the release lessons in `docs/suite-lessons.md`.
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
