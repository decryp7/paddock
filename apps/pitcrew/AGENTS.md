# Pitcrew — engineering rules for coding agents and contributors

Pitcrew is a runner manager for Gitea and Forgejo: a Rust core (`crates/pitcrew-core`), a background service
(`crates/pitcrew-service`) and the part of the app that is not its window (`app/src-tauri`: the feed from the service, tray, repair at
start, credentials, hand-off to Debrief). The web window is gone (roadmap 1706): until the GPUI version there is no app to start, and
`app/src` is deleted with the other web folders. See README.md for what it does and `docs/adr/` for why it is built this way.

## Paddock rules and the monorepo

The family's binding rules are [docs/rules.md](../../docs/rules.md), and the rules for all work in this repository are the root
[AGENTS.md](../../AGENTS.md); read both first. This file is Pitcrew's own part. Where they disagree, the rules win, then the root's file, then this one.

## Security and robustness

Pitcrew runs privileged (a Windows service as LocalSystem), downloads executables and runs them:

- Never trust the window, and never trust the app from the service: validate every IPC field in Rust, in the
  service, even if the app validated it already. The protocol is local only (named pipe / Unix socket), bounded
  (`MAX_FRAME`) and versioned.
- Never handle passwords. Elevation is the OS's own prompt (UAC, macOS authorization / `SMAppService` approval).
- **Never read, log, store or commit runner tokens or `.runner` files.** Pitcrew checks only that a registration
  exists. Registration tokens pass straight through to the runner's `register` command and are never written to
  Pitcrew's files or logs.
- Never install a binary that is not verified: HTTPS only, SHA-256 from the publisher (two hosts when the publisher
  offers no signature), signatures where they exist (ADR 0002).
- Never kill a running job for an update or a stall. Updates wait for idle runners and postpone otherwise.
- The app has only the rights that it needs, no wildcards, and shows no content from the internet. Text from outside is shown as text, never as
  markup, and is never run.
- Parsers never panic on any input and enforce limits (`MAX_LINE_LEN`, `MAX_CONFIG_BYTES`, `MAX_CHECKSUM_FILE`,
  `MAX_RELEASE_BODY`, label and runner counts). Log search is plain text, never a user pattern.
- No `unwrap()`/`expect()` on user data or I/O outside tests (clippy warns on both). Library errors are typed; the
  app edge converts them to messages for the UI.
- External tools and child processes always run with timeouts (`pitcrew_service::process`), and without a console
  window on Windows.
- Long-running work runs off the UI thread; logs are paged, never sent in one reply.
- Logs must not contain runner log contents or secrets by default; any crash reporting is opt-in.

## Languages

- All code that ships inside Pitcrew is Rust. Don't add C#, C++,
  Python, PowerShell or other runtimes to the product. (The PowerShell scripts Pitcrew replaces are not part of it.)
- `unsafe` is denied workspace-wide. The OS integrations that need FFI (Windows session APIs, console control
  events) get one small module each with a comment explaining every `unsafe` block, and tests on the platform's CI
  runner.

## Robustness

- **Contain failures.** One runner's failure (crash, stall, bad update, damaged folder) never affects another runner
  or the service. The app can crash or be closed without touching the runners.
- **Degrade, don't fail.** Missing binaries, unreachable servers, locked files, missing rights and unsupported
  platforms produce a clear message and a next step (retry, elevate, provide a binary) instead of an exception.
- **Recoverable state.** `pitcrew.toml` is versioned, migrated forward, written atomically with a backup, and loading
  tolerates damage (falls back to the backup, then the defaults; skips one bad entry). New persistent state must be
  versioned and must tolerate missing or corrupt files the same way.
- **Bounded resources.** Respect the existing limits and add limits for any new unbounded input.
- **Every robustness behaviour has a test that triggers the failure** (crashing or hanging runners, corrupt config,
  checksum mismatch, failed swap, failed roll-back, missing tools).

## Contracts

- The types that a window gets are in `app/src-tauri/src/dto.rs`. The app ↔ service contract is `pitcrew_core::protocol` (with
  `PROTOCOL_VERSION`). Change both sides of a contract in the same commit.
- The configuration schema is `pitcrew_core::config` (with `SCHEMA_VERSION`). New keys are optional with defaults; a
  breaking change bumps the version and adds a migration with a test.

## Testing and quality gates

- Every change ships with tests. Every bug fix starts with a failing regression test.
- Coverage targets: `pitcrew-core` ≥ 99% lines (`cargo llvm-cov -p pitcrew-core --summary-only`).
- Coverage is necessary, not sufficient: assert behaviour, include edge cases and error paths. Planned: proptest
  "never panics" properties for every parser (log lines, checksum files, config, frames), integration tests of the
  service with a fake runner binary.
- Before committing, all of these must pass:

  ```sh
  cargo fmt --all --check
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace
  cargo deny --workspace check
  node --test conformance/test/*.test.mjs   # (repo root) the shared scripts and checks
  ```

## Dependencies and releases

- Prefer well-maintained, permissively licensed (MIT/Apache-2.0) dependencies (`deny.toml` lists the allowed
  licences). Commit `Cargo.lock`.
- Renovate updates dependencies and pins CI actions to commit digests. Gitea Actions needs the v3 artifact actions.
- Use Conventional Commits (`feat:`, `fix:`, `refactor:`, `test:`, `docs:`, `ci:`, `chore:`) so changelogs can be
  generated (`cliff.toml`); `./dev conformance commit-lint` checks them. Releases are `pitcrew-v*` tags following semver
  (`docs/releasing.md`).
- Record significant architecture decisions as ADRs in `docs/adr/` (numbered, with status, context, decision,
  consequences).
