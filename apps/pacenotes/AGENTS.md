# Pacenotes — engineering rules for coding agents and contributors

Pacenotes understands code (main use case: understand any new codebase, in any language, in tiers: text, syntax, semantic): it indexes a repository, navigates and reviews it, draws and traces it, and serves all of
that to local AI over MCP. The stack follows the Paddock family: a Rust core and a window in GPUI.
**No product code exists yet**; the design is `docs/proposal.md` (open questions pending) and the structure is in
`docs/architecture-direction.md`. Read both and `docs/suite-lessons.md` before building.

## Paddock rules and the monorepo

The family's binding rules are [docs/rules.md](../../docs/rules.md), and the rules for all work in this repository are the root
[AGENTS.md](../../AGENTS.md); read both first. This file is Pacenotes's own part. Where they disagree, the rules win, then the root's file, then this one.

## Pacenotes-specific rules

- **Never execute repository code.** No build scripts, no tests, no language servers, no package managers, no
  generators against the analysed repository, unless the user explicitly opts in for that workspace. The only
  subprocesses are our own workers, git (in-process), the optional draw.io export (with a timeout), the user's editor and, only after "trust this repository", the supervised language
  server of a tier 3 language pack (proposal section 20.4).
  Decision 2026-10-23: "Trust this repository" is the only exception to this rule. It is off by default, per repository, set by an explicit user action
  (prompt, setting or CLI flag), local to this machine, revocable, and never inferred or shared. Untrusted repositories use a pre-built SCIP index or tiers 1-2.
- **Read-only towards repositories.** Pacenotes writes only inside its own data folder and to destinations the user
  picks (a diagram file, an export). Only workspaces on the user's allow-list are readable; paths are canonicalized and
  symlinks cannot escape the workspace. Tools that write are never exposed over MCP.
- **Secrets are redacted from tool output.** A secret denylist keeps files like `.env` and key material out of the
  index, and anything that looks like a credential is masked before it reaches an MCP reply, a log or the UI.
- **Local only.** No telemetry, no cloud. MCP is served over loopback (or stdio) with per-client keys, bounded request
  sizes and per-key grants and budgets. Logs contain no source text by default.
- **Vector search is for Pacenotes only, and hybrid.** Decision of 2026-10-23: Pacenotes keeps a local, per-repository, opt-in vector index for semantic code
  search, fused with text and structural search and behind a `VectorIndex` port; embeddings come from Pitwall, a small local model, or not at all. Debrief
  deliberately has no vector search. Everything stays local.
- **Plugin architecture.** The functions (Understand, Review, Diagrams, Requirements, Tests & coverage, Debrief bridge,
  language packs) are out-of-process Rust plugins that follow Debrief's ADR 0017 model: a plugin depends on the plugin
  API crate alone, talks to the core over the one versioned IPC (length-prefixed postcard frames on a private local
  stream), is guarded (timeouts, memory caps, panics become errors attributed to the plugin), is quarantined after
  repeated faults, and is signed. Plugins contribute declarative views that the core renders; **a plugin never supplies
  web code**. The shared plugin host and IPC are to be extracted into Paddock; copy Debrief's approach and do not depend
  on Debrief crates. No SDKs for other languages, no gRPC and no in-process plugins.
- **Licences of code and rules.** No GPL, AGPL, LGPL or source-available code or rule sets: no Semgrep rules, no
  SonarQube analyzers, no universal-ctags, no Doxygen, no Serena app (GPL), no Qodo Cover, no Doorstop, no PlantUML.
  drawio-desktop may only be launched as an external program, never linked or bundled. Record the licence of every
  dependency, grammar, rule pack and model, verified against the official repository, in the ADR that adopts it.
- **Diagram outputs preserve the user's manual edits.** Generated draw.io files are canonical and round-trip safe:
  regenerating merges with hand edits (positions, styles, added shapes) and never overwrites them; stale elements are
  flagged, not silently deleted.
- **Pitwall is optional.** Every function works without it, or says clearly that it needs local AI and links to setting
  up Pitwall. Use the shared Paddock Pitwall client. No LLM per item for bulk work (family rule 46): indexing is Model2Vec + BM25 on the CPU;
  Qwen only re-ranks a query's top hits and, as the opt-in per-repository "Deep index with Qwen" job, embeds a whole
  repository after a confirmation showing the time and size estimate (ADR 0001, amended 2026-10-28).
- **Boundary with Sighter.** Sighter owns UI test execution; Pacenotes owns requirements and traceability and may draft
  test plans for Sighter, never run them.

## Security and robustness

- Never trust the window. Validate every argument where it enters, and every API request. The server binds loopback only,
  with bounded request sizes and file sizes. Open only paths the user chose; canonicalize them.
- The app has only the rights that it needs, no wildcards, and shows no content from the internet. Text from outside is shown as text, never as
  markup, and is never run.
- Local only: no telemetry and no cloud. Crash reporting, if any, is opt-in. Logs contain no source text or
  secrets by default.
- Parsers and decoders never panic on any input and enforce limits (file size, document size, index size). No
  `unwrap()`/`expect()` on user data or I/O outside tests. Library errors are typed; the app edge converts them to
  messages for the UI.
- Parsing, indexing and AI calls run out of process or off the UI thread, with timeouts; a parser or plugin fault never
  takes down the app or the service. Large results are paged.
- Contain failures, degrade with a clear next step, version and migrate persistent state, tolerate missing or corrupt
  files, and bound every unbounded input. Every robustness behaviour has a test that triggers the failure.
- Never wait for another process before the window shows something.

## Testing and quality gates

- Every change ships with tests; every bug fix starts with a failing regression test. Targets: core ≥ 99% lines. Coverage is necessary, not sufficient.
- Before committing, once the code exists, these must pass:

  ```sh
  cargo fmt --all --check
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace
  cargo deny --workspace check
  node --test scripts/release/publish.test.mjs
  ```

## Dependencies, commits and releases

- Prefer well-maintained, permissively licensed (MIT/Apache-2.0) dependencies; `deny.toml` lists the allowed licences.
  Commit `Cargo.lock`. Renovate updates dependencies.
- Use Conventional Commits (`feat:`, `fix:`, `refactor:`, `test:`, `docs:`, `ci:`, `chore:`). **Never add a
  Co-Authored-By trailer or any AI attribution** to commits or PRs.
- Releases are `pacenotes-v*` tags following semver, published with `scripts/release/publish.mjs`. Never tag a `[skip ci]` commit;
  read the release lessons in `docs/suite-lessons.md`.
- Record significant architecture decisions as ADRs in `docs/adr/`.
