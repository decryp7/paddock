# Development

The engineering rules are in [AGENTS.md](../AGENTS.md); lessons from the other suite apps are in
[suite-lessons.md](suite-lessons.md). This page is the practical side: layout, prerequisites, how to run things, the
quality gates and where to add code.

Machine setup shared by every Paddock app (tools, build cache, worktrees, test runs): [paddock/docs/dev-setup.md](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/dev-setup.md). This page adds only what is specific to this app.

## Layout

```
crates/pitwall-core      pure logic: API formats, scheduler, memory policy, selection, keys, settings, packs (no I/O)
crates/pitwall-loopback  HTTP client that can only reach 127.0.0.1 (used to talk to engine processes)
crates/pitwall-server    the windowless server: engines, library, serving, auth, HTTP APIs, management API
app/src-tauri            the app without its window: live feed, tray, popup, chat, jobs, quit (the web window is gone, roadmap 1706)
scripts/                 verify scripts for an installed copy, ci/ checks (privacy); commit lint, latest.json, publish and bundle verify are the shared kit
docs/adr/                architecture decisions (index in docs/adr/README.md)
docs/diagrams/           draw.io sources (.drawio) and exported SVGs; see design.md
docs/screenshots/        pictures of the web version (light and dark)
.gitea/workflows/        CI
```

## Prerequisites

- Rust stable 1.88 or newer (`rustup` with `clippy` and `rustfmt`).
- Node 24 (the repository's `.nvmrc`), for the scripts in `scripts/ci/` and the shared checks.
- On Windows the MSVC build tools; on macOS the Xcode command line tools.
- Optional: `cargo-deny` (licences and advisories), `cargo-llvm-cov` (coverage), `git-cliff` (changelog), `lefthook`
  (git hooks: `npx lefthook install`), draw.io desktop (diagrams).

Use a private build folder when several checkouts or agents build at once, for example
`CARGO_TARGET_DIR=~/.pitwall-target`. Do not run `cargo fmt --all` or `cargo clippy --fix` across the
workspace while others are editing; format your own files with `rustfmt <files>`.

## Run the server

```sh
# A scratch data folder, so nothing touches your real one (PITWALL_HOME works too):
cargo run -p pitwall-server -- --data-dir /tmp/pitwall-dev --port 11436
curl http://127.0.0.1:11436/x/v1/health
```

The server binds `127.0.0.1` only. With no `--port` it uses the port in `settings.toml` (11435 by default); with no
`--data-dir` it uses the per-OS data folder. The tests start `pitwall-fake-engine`, a tiny OpenAI-compatible
engine that is a test-only bin of the same package (`required-features = ["test-support"]`, ADR 0073); the shipped
server has no such flag.

The management API needs the admin key in `<data folder>/admin.key`:

```sh
KEY=$(cat /tmp/pitwall-dev/admin.key)
curl -s -X POST http://127.0.0.1:11436/mgmt/v1/rpc/overview -H "Authorization: Bearer $KEY"
```

## The window

The web window is gone (30 December 2026, roadmap 1706). Until the GPUI version there is no window to start; the server and the management API run
without one. The page's source is at commit `d4a3f7b985`.

## Quality gates

Before committing, all of these must pass (also in [AGENTS.md](../AGENTS.md)):

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny --workspace check
node --test scripts/ci/*.test.mjs
node --test conformance/test/*.test.mjs   # (repo root) the shared scripts: commit lint, latest.json, publish
```

Extra checks that CI runs:

- `scripts/ci/privacy-check.sh`: `reqwest` appears only in `crates/pitwall-server/src/egress.rs` and the server's
  manifest ([ADR 0001](adr/0001-local-only.md)). The Rust test `crates/pitwall-server/tests/it/privacy.rs` checks the same
  from inside the crate, plus that handlers cannot reach the network and that engines get a scrubbed environment.
- Coverage: `cargo llvm-cov -p pitwall-core --summary-only` (target 99 % lines).
- Cross-target type checks: `cargo clippy -p pitwall-core -p pitwall-server --target x86_64-pc-windows-msvc` and
  `--target x86_64-apple-darwin`.

Commit messages are Conventional Commits, checked by the shared `./dev conformance commit-lint` (the push gate, and C23 in `ci.yml`'s conformance job). Never add
Co-Authored-By or AI attribution lines.

## Tests

| Layer | Where | What it covers |
| --- | --- | --- |
| Core unit and property tests | `crates/pitwall-core/src/**` (`#[cfg(test)]`) | Every pure decision; API shapes pinned against the official SDKs; "never panics" properties for parsers |
| Server end-to-end | `crates/pitwall-server/tests/e2e.rs` | The real router and pipeline over a fake engine: keys, provenance, streaming in all three families, permissions and limits, Host/Origin refusal, pairing, engine failures, pause and release, the removed offline key, embeddings, an engine pack driving a real child process |
| Privacy | `crates/pitwall-server/tests/it/privacy.rs` | No outbound client outside egress; handlers cannot reach the network; scrubbed engine environment |
| Real engine | planned | A test that downloads the pinned CPU build and a tiny model (`PITWALL_LLAMA_E2E=1` in AGENTS.md); not implemented yet. The real-model smoke test is done by hand: [testing-manual.md](testing-manual.md) |

Tests never leave processes behind (children are killed on drop), never touch real user folders (temp dirs or
`PITWALL_HOME`), and are timezone independent.

## Diagrams

Diagram sources are draw.io files in `docs/diagrams/`; SVGs are generated.

```sh
bash ../../diagrams/scripts/export-diagrams.sh "$PWD/docs/diagrams"   # from apps/pitwall; needs draw.io desktop (DRAWIO=/path overrides discovery) and node
```

Follow [diagrams/STYLE.md](diagrams/STYLE.md), keep the `.drawio` uncompressed, update the footer date when a diagram
changes, and commit the `.drawio` and the regenerated SVG together. A diagram must match the code; when behaviour
changes, change the diagram in the same commit.

## Where to add things

| I want to... | Do this |
| --- | --- |
| Support another engine | Not a supported extension: llama.cpp is the only engine ([ADR 0020](adr/0020-llama-cpp-is-the-only-engine.md)); a new one is a new `Engine` implementation and a new ADR |
| Add a curated model list | A model catalog pack (`*.models.toml`), see [user-guide.md](user-guide.md#packs-add-a-model-list) |
| Add an engine with its own protocol | Implement `Engine` in `crates/pitwall-server/src/engines.rs` (or a new file), register it in `AppState::open`, add the pure parts to `pitwall-core`, an ADR, and tests with the fake engine |
| Add or change an endpoint | Parse and format in `pitwall_core::api::<family>` (pure, with a contract test), add the route and handler in `http.rs`, keep `/x/v1` changes additive ([ADR 0003](adr/0003-api-surface-and-compatibility.md)) |
| Add a management operation | DTO in `pitwall_core::mgmt`, a method in `mgmt.rs`'s `call` |
| Change a cache rule (keys, expiry, eviction, affinity) | `pitwall_core::cache` and `slots::affinity` (pure, failing test first); the stores and the sweep are in the server; update [ADR 0019](adr/0019-caching.md) |
| Change a memory or queue rule | `pitwall_core::memory` or `scheduler` with a failing test first; update [ADR 0006](adr/0006-memory-policy.md) or [0005](adr/0005-queue-and-scheduling.md) |
| Add a setting | `pitwall_core::config` (optional key with a default, validation), tests; a breaking change bumps `SCHEMA_VERSION` with a migration |
| Update the pinned llama.cpp release | Edit `crates/pitwall-core/src/runtimes/llama-runtimes.json` (URLs, sizes, SHA-256); a reviewed change, verify with the manual install flow |
| Add a download host | `pitwall_core::privacy::DOWNLOAD_HOSTS` with a reason, an ADR update and a test; every new host widens what Pitwall can contact |

## Working in parallel

Each task owns an explicit set of files. Shared integration points (the `lib.rs` files, the workspace `Cargo.toml`,
`pitwall_core::mgmt`, `app/src-tauri/src/commands.rs`) are changed by the integrating agent only, or by
adding a single declared line. Commit only complete, owned work, with `git add <paths>`; verify the committed tree in
isolation (`git archive HEAD`, build, test) before pushing larger changes.
