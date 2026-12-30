# Done = these pass

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace --no-fail-fast
cargo deny --workspace check
```
Plus, as relevant:
- `scripts/notices.sh debrief` (repo root) after dependency changes (the licences CI job fails on stale notices).
- Store crates (outside the workspace until CI fetches libduckdb): `cargo clippy/test --manifest-path crates/debrief-store-duck/Cargo.toml` with DUCKDB_LIB_DIR set.
- Commit with Conventional Commits, no attribution trailers; worktree clean.
- Coverage targets: debrief-core ≥ 99 % lines.