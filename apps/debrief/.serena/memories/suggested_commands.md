# Commands (Windows dev machine; Git Bash and PowerShell both used)

## Rust
- `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace --no-fail-fast`, `cargo fmt --all --check`, `cargo deny --workspace check`.
- Memory-light local builds (32 GB machine, parallel agents): set `CARGO_PROFILE_DEV_DEBUG=line-tables-only`, and use a build folder of its own per worktree (`./dev worktree build-dir <workspace>`, given to cargo as `--config build.target-dir=...`).
- Format only touched files: `rustfmt --edition 2021 <files>` (don't run `cargo fmt --all` while others edit).
- Store crate tests: set `DUCKDB_LIB_DIR`/`DUCKDB_INCLUDE_DIR` and PATH to the fetched libduckdb folder.
- Samples: `cargo xtask gen-samples` (uses `python`, `python3` is a Store stub on this PC).
- Notices after dependency changes: `scripts/notices.sh debrief` (repo root).

## Windows quirks
- `!`-prefixed user commands run in Bash: wrap PowerShell cmdlets as `powershell.exe -NoProfile -Command "..."`.
- `git push` from Bash sometimes fails auth; retry from PowerShell.
- Elevated actions (Defender exclusions, runner config in C:\gitea-runner, minidumps) need the user via UAC.