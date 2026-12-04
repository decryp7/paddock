# Tests that depend on the environment

A few tests cannot pass in every environment. They are not skipped: they run and fail loudly where their
precondition is missing, and they pass in CI.

- **Plugin and harness tests** (`debrief-plugin-test::harness`, `debrief-plugins`, `debrief-plugin-host::remote`,
  `debrief-store-worker` parity tests that read plugin-backed formats) start the plugins binary, which locks itself
  into an OS sandbox. Inside another sandbox (a coding agent's, for example) `sandbox_init` is refused and the plugin
  exits with status 71, so the tests fail locally there. On the Linux and Windows CI runners they pass (the `rust tests`
  job of the `build` workflow on `main`).
- **One command sets all three up: `./dev debrief test-setup`** (in your worktree, once, idempotent; the steps are in
  [docs/dev-setup.md](../../../../docs/dev-setup.md#tests)). It fetches the pinned libduckdb, builds the store worker and the plugins
  into the worktree's build folder and writes the git-ignored `.cargo/dev-test.toml` with `DUCKDB_LIB_DIR`, `DEBRIEF_PLUGINS` and the
  build folder, so a plain `cargo nextest run --workspace` finds them.
- **Plugins binary**: `cargo test -p <crate>` does not build `debrief-plugins`; a workspace test run does, and `test-setup` does
  (`DEBRIEF_PLUGINS` names it; a debug build only honours it). Tests that need it say so (`cargo build -p debrief-plugins`).
- **Store worker test**: `health::commands::tests::build_a_real_store_worker_...` needs the built worker and libduckdb. On a
  developer machine without them it prints `NOT MEASURED: ... Next: run ./dev debrief test-setup` and passes (not a pass of the
  supervisor: it measured nothing); CI sets `DEBRIEF_REQUIRE_STORE_WORKER=1`, where a missing libduckdb fails it and a missing
  worker is built by the test.
- **libduckdb**: workers find `libduckdb` through `DYLD_LIBRARY_PATH` (macOS) or `LD_LIBRARY_PATH` (Linux), set to the folder
  `DUCKDB_LIB_DIR` points at (cargo puts the folders inside the build folder on that path itself, which is why `test-setup` unpacks
  it there).
- **Memory budgets** (`debrief-store-worker/tests/it/worker.rs`): macOS reports a larger resident size than Linux for the
  same work, so the idle and query budget is higher there (see the constant's comment).
- **Time zones**: UI specs that assert wall-clock text pin the zone through the workspace setting; run `ng test` with
  `TZ=Pacific/Auckland` to check that none depends on the host zone.
