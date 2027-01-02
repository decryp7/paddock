# Pitwall — engineering rules for coding agents and contributors

Pitwall is the local LLM server and manager of the suite (Debrief, Pitcrew, Spotter, Dyno and any OpenAI, Anthropic or
Ollama compatible tool): a Rust core (`crates/pitwall-core`), the server (`crates/pitwall-server`) and
the part of the app that is not its window (`app/src-tauri`). The web window is gone (roadmap 1706): until the GPUI version there is no app
to start, and `app/src` is deleted with the other web folders. See README.md for what it does and `docs/adr/` for why
it is built this way.

## Paddock rules and the monorepo

The family's binding rules are [docs/rules.md](../../docs/rules.md), and the rules for all work in this repository are the root
[AGENTS.md](../../AGENTS.md); read both first. This file is Pitwall's own part. Where they disagree, the rules win, then the root's file, then this one.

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

## Security and robustness

Pitwall runs native engines on untrusted model files and answers requests from other programs:

- Never trust a request, the window, or an engine: validate every field in Rust at the edge. The API binds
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
- The app has only the rights that it needs, no wildcards, and shows no content from the internet. Text from outside is shown as text, never as
  markup, and is never run.
- Parsers never panic on any input and enforce limits (`MAX_EVENT_BYTES`, request body size, message/image/tool
  counts, GGUF header limits, archive entry and size caps, `MAX_SETTINGS_BYTES`).
- No `unwrap()`/`expect()` on user data or I/O outside tests (clippy warns on both). Library errors are typed; the
  edges convert them to the API family's error shape or a `CommandError` for the UI.
- Nothing runs elevated. Child processes always go through `pitwall_server::process` (no console window, bounded).
- Long-running work runs off the request and UI threads; listings are paged; streams are bounded.

## Languages

- All code that ships inside Pitwall is Rust (core, server, app). Don't add C#,
  C++, Python or other runtimes to the product. Engines are third-party binaries Pitwall downloads, not code it ships.
- There is no plugin system (ADR 0010). Engines are `Engine` trait adapters that run as separate processes managed by the
  server; no third-party code runs inside the Pitwall process.
- `unsafe` is denied workspace-wide. An OS integration that needs FFI gets one small module with
  `#![allow(unsafe_code)]` and a comment on every `unsafe` block, and tests on that platform's CI runner.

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

## Contracts

- The client contract apps code against is the standard APIs plus `/x/v1/…` (ADR 0003, ADR 0009), versioned by
  `pitwall_core::API_VERSION`. Within a version, changes are additive only.
- The types between the server, the app and the command line are `pitwall_core::mgmt` (camelCase JSON). Change both sides of a contract in the same commit.
- The settings schema is `pitwall_core::config` (with `SCHEMA_VERSION`). New keys are optional with defaults; a
  breaking change bumps the version and adds a migration with a test.

## Testing and quality gates

- Every change ships with tests. Every bug fix starts with a failing regression test.
- Coverage targets: `pitwall-core` ≥ 99% lines (`cargo llvm-cov -p pitwall-core --summary-only`).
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
  node --test scripts/ci/*.test.mjs
  node --test conformance/test/*.test.mjs   # (repo root) the shared scripts and checks
  ```

## Dependencies and releases

- Prefer well-maintained, permissively licensed (MIT/Apache-2.0) dependencies (`deny.toml` lists the allowed
  licences). Commit `Cargo.lock`.
- Renovate updates dependencies and pins CI actions to commit digests. Gitea Actions needs the v3 artifact actions.
- Updating the pinned llama.cpp release (`crates/pitwall-core/src/runtimes/llama-runtimes.json`) is a reviewed change
  that must pass the end-to-end test.
- Use Conventional Commits (`feat:`, `fix:`, `refactor:`, `test:`, `docs:`, `ci:`, `chore:`) so changelogs can be
  generated (`cliff.toml`); `./dev conformance commit-lint` checks them. Releases are `pitwall-v*` tags following semver
  (`docs/releasing.md`). Never add Co-Authored-By or AI attribution lines.
- Record significant architecture decisions as ADRs in `docs/adr/` (numbered, with status, context, decision,
  consequences).

## Lessons from the suite

Read [docs/suite-lessons.md](docs/suite-lessons.md) before changing build, bundle, window, service, test or CI code:
it lists the pitfalls Debrief and Pitcrew already hit (CSP and inline styles, macOS signing and drag regions,
launchd/systemd PATH, Remote Desktop sessions, conhost, Linux threads, test hygiene, release-build budgets).
