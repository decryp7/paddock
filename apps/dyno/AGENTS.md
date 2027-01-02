# Dyno — engineering rules for coding agents and contributors

Dyno watches your PC and, when you ask, manages its power and nothing else ([ADR 0021](docs/adr/0021-monitoring-only.md), amended by [ADR 0032](docs/adr/0032-power-keep-awake-wake-on-lan-idle-actions-energy.md)): a pure Rust core (`crates/dyno-core`), OS adapters
(`crates/dyno-platform`), a background agent that samples, keeps history and raises alarms (`crates/dyno-agent`), one IPC (the family's `paddock-ipc`) shared with out-of-process plugins
(`crates/dyno-plugin-api`, `crates/dyno-plugin-host`), and the app (`app/src-tauri`, crate `dyno-app`: the window and its pages, drawn with GPUI on
the family's kit in `kit/`, the link to the agent, tray, start at login, quit, commands). It has no web page inside.
See README.md for what it does and `docs/adr/` for why it is built this way.

## Paddock rules and the monorepo

The family's binding rules are [docs/rules.md](../../docs/rules.md), and the rules for all work in this repository are the root
[AGENTS.md](../../AGENTS.md); read both first. This file is Dyno's own part. Where they disagree, the rules win, then the root's file, then this one.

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

- Never trust the window: every request is parsed into `dyno_core::protocol::Request` and validated in Rust (the
  agent re-validates). Never trust another process: frames are bounded (`MAX_FRAME`) and authenticated with a
  per-launch token.
- The app has only the rights that it needs, no wildcards, and shows no content from the internet. Text from outside is shown as text, never as
  markup, and is never run.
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

- All code that ships inside Dyno is Rust (core, platform, agent, plugins, app).
  Don't add C#, C++, Python, PowerShell or other runtimes to the product.
- Plugins are Rust only and always run out of process: a plugin depends on `dyno-plugin-api` alone, is served by
  `dyno_plugin_api::serve`, and talks to Dyno over the one IPC (`paddock-ipc`: length-prefixed postcard frames on a
  private local stream).
- `unsafe` is denied workspace-wide. The OS integrations that need FFI get one small module each with
  `#[allow(unsafe_code)]` and a `// SAFETY:` comment on every `unsafe` block, and tests on that platform's CI runner.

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

## Contracts

- What a window gets are `dyno_core`'s own types (`protocol.rs` and the types it names); the recorded JSON of the wire types is in
  `contract/`. The app ↔ agent contract is `dyno_core::protocol` (with
  `PROTOCOL_VERSION`). The plugin contract is `dyno_plugin_api` (with its API version). Change both sides of a
  contract in the same commit.
- The settings schema is `dyno_core::settings` (with `SCHEMA_VERSION`). New keys are optional with defaults; a
  breaking change bumps the version and adds a migration with a test.

## Testing and quality gates

- Every change ships with tests. Every bug fix starts with a failing regression test.
- Coverage targets: `dyno-core` ≥ 99% lines (`cargo llvm-cov -p dyno-core --summary-only`).
- Coverage is necessary, not sufficient: assert behaviour, include edge cases and error paths. Platform adapters are
  tested on their OS's CI runner against processes and files the tests create.
- The window's port has a fake (`app/src-tauri/src/front.rs`): a test of the app says what a window was told, and opens none.
- Before committing, all of these must pass:

  ```sh
  cargo fmt --all --check
  cargo clippy --workspace --all-targets -- -D warnings
  cargo nextest run --workspace
  cargo deny --workspace check
  node --test scripts/check-wording.test.mjs scripts/check-shipped.test.mjs
  ```

## Dependencies and releases

- Prefer well-maintained, permissively licensed (MIT/Apache-2.0) dependencies (`deny.toml` lists the allowed
  licences). Commit `Cargo.lock`.
- Renovate updates dependencies and pins CI actions to commit digests. Gitea Actions needs the v3 artifact actions.
- Use Conventional Commits (`feat:`, `fix:`, `refactor:`, `test:`, `docs:`, `ci:`, `chore:`); `./dev conformance commit-lint` checks them (the push gate, and C23 in CI's conformance job). Never add Co-Authored-By or AI attribution
  trailers. Releases are `dyno-v*` tags following semver (`docs/releasing.md`).
- Record significant architecture decisions as ADRs in `docs/adr/` (numbered, with status, context, decision,
  consequences).

## Lessons from the suite

Read [docs/suite-lessons.md](docs/suite-lessons.md) before changing build, bundle, window, service, test or CI code:
it lists the pitfalls Debrief and Pitcrew already hit (macOS signing,
launchd/systemd PATH, Remote Desktop sessions, conhost, Linux threads, test hygiene, release-build budgets).
