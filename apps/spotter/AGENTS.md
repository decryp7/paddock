# Spotter — engineering rules for coding agents and contributors

Spotter watches for new releases anywhere (folders and shares, HTTP listings, JSON APIs, forges, feeds, web pages
including JavaScript-rendered ones) and tells you the moment one appears: a Rust core (`crates/spotter-core`), source
adapters (`crates/spotter-sources`), the engine (`crates/spotter-engine`), the renderer (`crates/spotter-render`) and
the part of the app that is not its window (`app/src-tauri`: start, tray, notifications, jobs). The web window is gone (roadmap 1706):
until the GPUI version there is no program to start, and `app/src` is deleted with the other web folders. It is part of the Paddock suite and is local only: no
cloud, no telemetry. See README.md, `docs/adr/` and `docs/suite-lessons.md` (follow every lesson in it).

## Paddock rules and the monorepo

The family's binding rules are [docs/rules.md](../../docs/rules.md), and the rules for all work in this repository are the root
[AGENTS.md](../../AGENTS.md); read both first. This file is Spotter's own part. Where they disagree, the rules win, then the root's file, then this one.

## Security and robustness (untrusted pages and feeds)

- Never trust the window; validate every argument where it enters. Open only paths the user chose; canonicalize them.
- Everything fetched is untrusted: HTTPS preferred, redirects capped, bodies capped (`MAX_BODY`), timeouts on every
  request, and the per-site minimum interval and `ETag`/`Last-Modified` always honoured. No requests to the loopback or
  link-local ranges unless the watch is explicitly local. Never render fetched text as markup; fetched HTML is
  parsed, never executed, except inside the renderer.
- **Renderer rules (ADR 0002).** Pages run in a separate supervised Chromium process with a throwaway per-watch
  profile, hard caps on time and memory, no extensions, no stealth tricks. Readiness = load finished + element present
  + DOM quiet (not network idle). A challenge (login, captcha) is handed to the user as "Needs you", never solved.
  Tokens and cookies never leave the credential store/profile and are never logged.
- User regexes only through `user_regex::compile` (length and compiled-size caps). Parsers never panic and enforce
  limits. No `unwrap()`/`expect()` on user data or I/O outside tests. Library errors are typed.
- The app has only the rights that it needs, no wildcards. A fetched page runs only in the renderer, never in Spotter's own window. External tools and child
  processes run with timeouts and no console window on Windows. Logs contain no fetched content or secrets.
- Persistent state (config, SQLite) is versioned, written atomically and tolerates missing/corrupt files by falling
  back to defaults. Every robustness behaviour has a test that triggers the failure.

## Languages

All shipped code is Rust. `unsafe` is denied workspace-wide. No Python/C#/C++ in the product.

## Contracts

The types that a window gets are in `app/src-tauri/src/dto.rs`; change both sides in one commit. Config and state are versioned (`SCHEMA`), with migration and a test.

## Testing and quality gates

Every change ships with tests; every bug fix starts with a failing regression test. Targets: `spotter-core` >= 99%
lines. Before committing:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo deny --workspace check
(cd ../.. && node --test conformance/test/*.test.mjs)   # the shared scripts and checks
```

## Dependencies and releases

Permissive licences only (`deny.toml`). Commit `Cargo.lock`. Conventional Commits (no AI
attribution lines); releases are `spotter-v*` tags. Significant decisions are ADRs in `docs/adr/`.

<!-- paddock:block rules rev=00000000 -->
planted
<!-- /paddock:block rules -->
