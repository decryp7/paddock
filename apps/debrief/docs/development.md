# Development

How to build, test and release Debrief, and where things live in the repository. Engineering rules for
contributors are in [AGENTS.md](../AGENTS.md); the design is in [architecture.md](architecture.md).

> **The web window is gone (30 December 2026, roadmap 1706).** Until the GPUI version there is no app to start and no installer to build. The engine, the plugins, the workers, the
> command lines and the app's services (`app/src-tauri`, a library) build and are tested. The page's source is at commit `d4a3f7b985`.

Machine setup shared by every Paddock app (tools, build cache, worktrees, test runs): [paddock/docs/dev-setup.md](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/dev-setup.md). This page adds only what is specific to this app.

- [Building from source](#building-from-source)
- [Testing and quality gates](#testing-and-quality-gates)
- [CI/CD](#cicd)
- [Project layout](#project-layout)

## Building from source

### Prerequisites

- **Rust** (stable) with `rustfmt` and `clippy`.
- **Node.js ≥ 24.15** (the repository's `.nvmrc`), for the scripts under `scripts/ci/` and the shared checks.
- **Platform dependencies:**
  - *Linux:* a C compiler and linker (`build-essential` on Debian and Ubuntu).
  - *macOS:* Xcode Command Line Tools.
  - *Windows:* Microsoft C++ Build Tools.
- **libduckdb 2.0.0** (the store, ADR 0014), the official prebuilt library, never compiled (the `bundled` feature
  needs several GB of RAM). The pins (version, assets, SHA-256) live in
  `crates/debrief-store-duck/scripts/fetch-libduckdb.sh`. Every cargo build of the workspace needs
  `DUCKDB_LIB_DIR`/`DUCKDB_INCLUDE_DIR`. In a Paddock worktree, once (and again after a version bump):

  ```sh
  ./dev worktree ready --needs libduckdb
  ```

  It runs `./dev debrief test-setup --lib-only` (the `libduckdb` entry of `docs/prerequisites.toml`): the pinned archive for the host
  is fetched by that same script (its SHA-256 per platform is checked before unpacking) into the worktree's build folder
  (`<build folder>/libduckdb/<version>/<asset>/`), and `DUCKDB_LIB_DIR` and `DUCKDB_INCLUDE_DIR` go into `.cargo/dev-test.toml`, which the
  committed `.cargo/config.toml` includes. That file is machine-local and git-ignored (it names the host's asset and an absolute path
  into the build folder), and `./dev debrief test-setup` is its one writer. Plain `cargo build` / `cargo test` / `cargo run` then work in
  any shell, and a `DUCKDB_LIB_DIR` set in the environment still wins (CI). Run time needs no `PATH` /
  `LD_LIBRARY_PATH` either: debrief-store-duck's build script stages the runtime library (`duckdb.dll`,
  `libduckdb.so`, `libduckdb.dylib`) into its `OUT_DIR` and names it as a search path, which Cargo puts on the
  library path of every test and binary it runs (it does so only for folders inside `target/<profile>/`, so the cache
  folder itself would not do). Delete `.cargo/dev-test.toml` to stop using it. `cargo xtask libduckdb` is gone (user decision 263,
  2026-12-04: one mechanism); outside a worktree run the pin script by hand, as CI does (below).

  `./dev debrief test-setup` (the `debrief-test-setup` entry) does this and the rest the host tests need: the store worker and the plugins
  built into the worktree's build folder, and `DEBRIEF_PLUGINS` in the same file (user decision 245; docs/dev-setup.md, "Tests").
  It is the way to make `cargo nextest run --workspace` pass in a worktree.

  Per shell instead (CI does this):

  ```sh
  eval "$(bash crates/debrief-store-duck/scripts/fetch-libduckdb.sh "$HOME/.cache/debrief-libduckdb")"   # sh, CI
  ```

  On Windows run it in Git Bash, or use `./dev debrief test-setup --lib-only`. On macOS and Linux the
  worker finds it by run path (`crates/debrief-store-worker/build/rpath.rs`), because a signed, notarized app ignores
  `DYLD_LIBRARY_PATH`: next to itself (`@executable_path`, `$ORIGIN`) and in the installed resource folder
  (`@executable_path/../Resources/lib` in `Debrief.app`, `$ORIGIN/../lib/Debrief/lib` from `/usr/bin` in the deb and rpm).
  The official `libduckdb.dylib` is installed as `@rpath/libduckdb.dylib` and `libduckdb.so` has the SONAME
  `libduckdb.so`, so no `install_name_tool` / `patchelf` step is needed. Debrief also passes the library folder in `PATH` / `LD_LIBRARY_PATH` / `DYLD_LIBRARY_PATH` as a fallback
  (the only way on Windows).

### Develop

```sh
cargo nextest run -p debrief-core        # engine tests, including end-to-end runs over /samples
```

Regenerate the samples with `cargo xtask gen-samples` (do not edit them by hand). It runs
`samples/generate.py` (with `python3`, `python` or `py -3`, whichever works) and then the Rust generators
of the profiler captures and the crash dump (`DEBRIEF_REGENERATE_SAMPLES=1` tests in `debrief-plugin-profiling`
and `debrief-plugin-windows`); the database library is a worktree prerequisite (above); `cargo xtask help` lists
the tasks.
[`samples/README.md`](../samples/README.md) lists every sample, its format and the views it shows.

### Visual Studio Code (Windows and macOS)

Open `apps/debrief` and accept the recommended extensions
(`.vscode/extensions.json`: rust-analyzer, C/C++ for debugging on Windows, CodeLLDB for
macOS and Linux, draw.io, ...).

1. Install the prerequisites above. On macOS: `xcode-select --install`, Rust from [rustup.rs](https://rustup.rs). On Windows: the
   Rust MSVC toolchain and the "Desktop development with C++" workload (Build Tools).
2. *Terminal ▸ Run Task…* runs the checks (`Rust: clippy`, `Rust: test workspace`, `Rust: cargo deny`, ...) or all of them in order
   (*Debrief: all quality gates*).
3. On macOS and Linux, **F5** with *Debug debrief-core tests (macOS / Linux)* debugs the engine's tests.

rust-analyzer checks into its own target folder, so it never blocks a build in the terminal.

### Third-party notices

`THIRD_PARTY_NOTICES.md` (shown in *About Debrief*) is generated, not edited by hand:

```sh
scripts/notices.sh debrief      # from the repo root; needs cargo, node and cargo-about; --check verifies
```

It collects the Rust crate licences with `cargo-about` and writes `app/src-tauri/resources/THIRD_PARTY_NOTICES.md`.
CI fails if the committed file is out of date.

### Screenshots

The README pictures show the web version. New ones come with the GPUI version. The marketing images (`docs/images/debrief-*.svg` and PNGs) are
finished files; the program that made them is gone (see Paddock's [ecosystem.md](../../../docs/ecosystem.md)).

### Diagrams and the changelog

Change a `.drawio` source in draw.io, then run `scripts/export-diagrams.sh` (draw.io desktop; on macOS it is found at
`/Applications/draw.io.app`) and commit the `.drawio` files and the SVGs in `docs/diagrams/svg/` together. The 2x PNGs it writes
under `docs/diagrams/png/` are git-ignored. `CHANGELOG.md` is curated by hand.

### App icon

The icon set is not drawn here. It comes from Paddock's `icons/debrief`, the family's isometric icon: `app/src-tauri/icons` (the app's icons and
the pictures that the tray code embeds) and `docs/images/debrief-icon.svg` for the README header. Never keep a local icon source: it would
revert the family icon. No icon can be made or changed until the tools exist in Rust: Paddock's [icons/README.md](../../../icons/README.md) says how they were made and at which commit the programs stand.

## Testing and quality gates

Every change ships with tests, and every bug fix starts with a failing regression test. Before
committing, all of these must pass:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace
cargo test --workspace --doc
cargo deny --workspace check
```

### Before a push to main or a tag: the local gate matches CI

CI runs on Linux (in the CI image, as root, without a display), on the macOS host with `DYLD_*` variables dropped
by the shell (SIP), and on Windows. The checks above do not cover those differences; before pushing a release commit
or a tag, also run:

```sh
# macOS, as the macOS CI job runs: no DYLD_LIBRARY_PATH (cargo/nextest put libduckdb on DYLD_FALLBACK_LIBRARY_PATH)
env -u DYLD_LIBRARY_PATH cargo nextest run --workspace --no-fail-fast
# the app library without test-only features (cargo test unifies them; a real build does not)
cargo check -p debrief-app --lib
# Linux: CI's Linux job on the Linux runner. Note 2026-11-26: scripts/ci/smoke-linux-docker.sh and e2e-linux-local.sh
# (a local container) are removed; no container or VM runs on this Mac (user decision, docs/rules.md rule 101).
```

The full suite runs once on the combined result before a build or tag (Paddock rule 3); in a
branch, only the affected tests. For a fast iterate loop on Linux use a native arm64 Ubuntu machine (OrbStack) with
the CI job's packages, and the x86 CI image only to confirm.

- **Coverage targets:** `debrief-core` ≥ 99% lines (`cargo llvm-cov -p debrief-core --summary-only`).
- **Engine end-to-end tests** run against [`samples/`](../samples/) (`crates/debrief-core/tests`).
- **Desktop rules the build enforces:** child processes start through `debrief_core::process::quiet_command`
  (no console window on Windows; `clippy.toml` disallows `Command::new`).
- **Commit messages** are checked against Conventional Commits by Paddock's shared lint (`./dev conformance commit-lint`: subject at most 100 characters, no co-author or AI attribution, a re-land names what it reverts). CI lints ranges through the root `commits` job and C23.
- Checks that need a real desktop are in [docs/testing-manual.md](testing-manual.md).
- **Snapshot tests (insta)** pin the records each importer produces for the sample files
  (`crates/debrief-core/tests/it/snapshots`).
- **Property tests (proptest)** assert that parsers never panic and that invariants hold;
  **fuzzers (cargo-fuzz)** cover every parser and run nightly in CI. See [docs/fuzzing.md](fuzzing.md).
- **Benchmarks (criterion)** for the engine live in `crates/debrief-core/benches` (`cargo bench -p debrief-core`);
  the plugin tests over the real IPC are in `crates/debrief-plugins/tests`.
- **Mutation testing (cargo-mutants)** measures how many injected bugs the engine tests catch.
- **Live search test** of AI research against the real engines: see below. Manual runs only; CI runs the same probe over
  recorded engine pages.

### Fast test runs

- **Rust tests run with cargo-nextest** (`.config/nextest.toml`): one test per core but one, a SLOW report after 30 s,
  the child-process tests serialised in their own group. `--profile ci` (CI) never retries a test (a flaky test is fixed,
  not retried) and writes `target/nextest/ci/junit.xml`. nextest skips doc tests: `cargo test --workspace --doc`. On a
  shared machine cap it: `cargo nextest run -j 6`.
- **One integration-test binary per crate:** `tests/it/main.rs` declares a module per file (`tests/it/<name>.rs`),
  shared helpers live in `tests/it/common/` (or `support/`). Linking a binary per file cost more than the tests took. A new
  test file is a new `mod` line in `main.rs`, never a new `tests/<name>.rs`. Run one file's tests with
  `cargo nextest run -p debrief-core -E 'test(/^samples::/)'` or `cargo test -p debrief-core --test it samples::`. Under
  `cargo test` all modules share one process, so a test that changes something process-wide serialises it
  (`common::quiet` for the panic hook) or runs in a child process of its own (`server_backend::ambient_llama_variables_*`
  re-runs itself with the variable set). The tests that measure the process itself keep their own binaries:
  debrief-store-duck's `memory`, `bench`, `bench_reads` and `analysis_memory` (mimalloc as global allocator, resident
  size).
- **sccache** caches dependency builds across worktrees (`RUSTC_WRAPPER=sccache`, cache on the big volume): see Paddock's
  [dev-setup.md](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/dev-setup.md).
- **Linux linker:** CI's Linux test and smoke jobs link with mold (`CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS`);
  on a Linux machine set it up as in Paddock's dev-setup.md. macOS keeps the default linker.

### Live search test

AI research reads the results page of the user's search engine in a real Chromium (ADR 0043). Search engines change
their pages without notice, so a live test searches once with every built-in engine (Google, DuckDuckGo, Bing) through
the real page scripts and the real Rust rules (`research::search`, `research::read_results`, `research::open_result`),
using the same `ChromiumPage` research uses. It is an ignored test of `debrief-app` (`app/src-tauri/src/browser/live.rs`)
and needs an installed Edge, Chrome or Chromium and the network. An engine passes with at least 3 result links and its
first result opening; a recognised consent, human-check or redirect page is a warning (the page comes to the front for
a user in the real app); anything else fails, with the page's host and path (never the query string), title,
readyState, DOM quiet time, link counts, whether the results region was found and a screenshot.

```sh
DEBRIEF_LIVE_SEARCH=1 DEBRIEF_E2E_LIVE_SEARCH_OUT=/tmp/live-search cargo test -p debrief-app --lib live_search -- --ignored --nocapture
```

The report (`live-search.json`) and screenshots land in the folder `DEBRIEF_E2E_LIVE_SEARCH_OUT` names.
`DEBRIEF_E2E_LIVE_SEARCH_QUERY` replaces the default query (`System.TimeoutException`) and `DEBRIEF_E2E_LIVE_SEARCH_ENGINES`
limits the engines (`google,bing`); use neutral text only, never anything from real logs. Engines rate-limit automated
traffic, so keep runs rare.

CI never runs it: tests do not depend on the real network. CI runs the same probe (steps, verdicts, report) over
recorded engine pages instead (`browser::live::tests`, fixtures in `app/src-tauri/src/browser/live_fixtures/`: what the
results-page collector returns on each engine's results page, with invented results) with a fake clock. When a live run
shows an engine changed its page, record the new shape there (invented results, never a real page's content).

### Allocator and memory budgets

The binaries that parse and analyse (the app, `debrief-store-worker`, `debrief-plugins`) use **mimalloc v3** through the
`debrief-alloc` crate: each declares `debrief_alloc::MiMalloc` as its global allocator and calls `debrief_alloc::tune()` first
thing in `main`. mimalloc v3 keeps freed memory for a second before returning it to the OS, which added 150-200 MB to
the worker's import peak, so `tune()` sets v2's purge timing (10 ms). The options are set in code because the
workers start with a cleared environment (no `MIMALLOC_*` variables). Measurements: ADR 0014's performance notes.
`debrief_alloc::release()` gives free but still resident memory back at once; the store calls it when an import, an index build or
an analysis ends, so the worker does not idle at the size of its last burst.

Budgets (ADR 0014; tests measure peak resident memory and fail above them): the app process stays flat, under
250 MB whatever the data size; the store worker stays under 300 MB idle or querying and under 768 MB while importing;
the store worker is stopped at a **2 GiB hard cap**. Plugin processes have a cap in their manifest (1 GiB by default,
at most 4 GiB). Every cap is enforced the same way on every platform: the host (`watch_memory` in
`crates/debrief-ipc/src/process.rs`) watches the child's resident memory and stops it over the limit with a message that
says so. There are no memory rlimits: they count address space that allocators reserve up front.

The query budget (300 MB) is measured on a release build, because unoptimised code keeps about 50 MB more resident: the
`analysis_memory` test skips itself in debug builds and CI runs it with `cargo test --release` on Linux.

### Error snapshot capture

Whoever shows the windows takes the picture of an error snapshot (ADR 0034). `app/src-tauri/src/window_capture/` bounds and encodes it on
a blocking worker (`window_capture::bound`, unit-tested on every OS): at most 1600 px wide and 3 MiB. A picture that can't be taken is not an
error: the snapshot is saved without one and says "No screenshot: …" with the reason. The part that asked the platform's webview went with the
web window; the GPUI version brings its own.

## CI/CD

Gitea Actions workflows live in [`.gitea/workflows/`](../.gitea/workflows/):

- **`ci.yml`**, job `app debrief` (Linux and macOS): the checks and tests of a branch, a landing and the nightly. What it runs stands in
  [paddock.ci.json](../paddock.ci.json): format, Clippy, the tests, each program built alone, the licences and the third-party notices.
- **`debrief.yml`** runs daily on Linux and by hand, always the whole of it (schedule table in [docs/ci-schedules.md](../../../docs/ci-schedules.md)):
  1. *rust-test*: the whole suite once more at the app's own thread counts, a look for temp folders left behind, and the memory budget of a release build.
  2. *plugin-sdk*: a new plugin project of every kind is built; one is tested, packed and signed.

  It repeats no part of a red run. For one red test: `./dev ci run-test`; else start it again.

  No installer is built and nothing is released until the GPUI version (roadmap 1706). How it was done: [docs/releasing.md](releasing.md).
- **`fuzz.yml`** fuzzes every parser nightly (and on demand) in five shards and uploads reproducers on failure.
- **`bench.yml`** runs the engine benchmarks on pushes to `main` that change `crates/debrief-core`, nightly and
  on demand, and uploads the criterion report.

Runners are expected to carry the labels `ubuntu-latest`, `windows-latest` and `macos-latest`. Creating
a release needs a repository secret **`RELEASE_TOKEN`** (a Gitea access token with `write:repository`
scope). Dependencies are updated by Renovate, which also pins CI actions to commit digests.

## Project layout

```text
.
├── AGENTS.md                      engineering rules for contributors and coding agents
├── app/
│   └── src-tauri/                 the app's services, a library without windows: operations, windows, jobs, tray,
│                                  notifications, lifecycle (safe mode, crash detection, sessions)
├── crates/
│   ├── debrief-core/                  engine: importers, profile, query/ql, ports (the Store traits), workspace (reference
│   │                              store), live, home, search_all, analysis, known issues, incident, playbooks, export,
│   │                              redaction, reports, dashboards, bundles, clock skew, config diff, templates,
│   │                              plugin runtime, event bus
│   ├── debrief-batch/                 the event batch: stable ids, the fixed Arrow schema, a validated builder
│   ├── debrief-alloc/                 the global allocator (mimalloc v3) and its start-up tuning
│   ├── debrief-store-duck/            the store (ADR 0014): Parquet segments, DuckDB catalog and SQL, Tantivy search
│   ├── debrief-store-client/          Debrief's side of the store worker: protocol, supervision, `RemoteStore` (no DuckDB),
│   │                              the port table (`port_table.rs`, ADR 0042)
│   ├── debrief-store-worker/          the store worker process hosting every window's store (`dispatch.rs`)
│   ├── debrief-ipc/                   the one IPC (ADR 0017): frames, supervisor, launcher, sandbox, memory watcher
│   ├── debrief-plugin-api/            the contract plugins build against (never `debrief-core`); the SDK crate
│   ├── debrief-plugin-host/           starts plugin processes and registers their contributions in the engine
│   ├── debrief-plugins/               the binary that serves every built-in plugin (`--plugin <id>`)
│   ├── debrief-plugin-package/        the signed `.debriefplugin` package format (ADR 0027)
│   ├── debrief-plugin-test/           test harness for plugin authors (the real launcher and sandbox)
│   ├── debrief-plugin-e2e/            end-to-end tests of a third-party plugin from package to import
│   ├── cargo-debrief-plugin/          `cargo debrief-plugin`: new, test, package, sign
│   ├── debrief-plugin-registry/       .reg importer
│   ├── debrief-plugin-windows/        .evtx, msinfo32 .nfo, Performance Monitor (.csv/.blg), Process Monitor CSV and
│   │                              minidump import, Event Log follower, Windows marker kinds and annotators
│   ├── debrief-plugin-tools/          tools plugin: Performance Monitor templates and logman control, process
│   │                              monitor, Event Log follower, diagnostics collector, elevation
│   ├── debrief-plugin-web/            IIS/W3C, Apache/Nginx, HAR
│   ├── debrief-plugin-formats/        log4j/log4net/NLog XML, SQL Server ERRORLOG, Docker json-file, Kubernetes CRI
│   ├── debrief-plugin-otel/           OpenTelemetry OTLP/JSON
│   ├── debrief-plugin-syslog/         syslog and journald
│   ├── debrief-profile/               profiling engine (pure): profile and heap model, every profiling view
│   ├── debrief-plugin-profiling/      capture importers: nettrace, perf script, folded, pprof, Chrome, speedscope,
│   │                              heapsnapshot
│   ├── debrief-plugin-dotnet/         .NET profiling by ETW and EventPipe (ADR 0019)
│   ├── debrief-plugin-native/         native profiling by ETW or suspend-and-sample (ADR 0022)
│   ├── debrief-exact/                 exact counts of calls and objects: the library that .NET loads, and the reader of its results
│   ├── debrief-nettrace-writer/       the NetTrace writer, nothing but the standard library (ADR 0019)
│   ├── debrief-etw/, debrief-symbols/     ETW decoders; PDBs by identity, symbol servers, cache (ADR 0036)
│   ├── debrief-video/                 video sources: FFmpeg runtime, sandboxed runs, frame selection, alignment (ADR 0033)
│   ├── debrief-dump/                  dump and UMDH engine (ADR 0023); `debrief-plugin-dumps` holds the readers
│   ├── debrief-notes/                 notes anchored to events, times, sources and image regions (ADR 0021)
│   ├── debrief-ai/, debrief-ai-worker/    local AI layer (assistant, browser rules, knowledge, vision) and its worker
│   ├── debrief-monitor/               process monitor with .NET runtime counters (library and `debrief-monitor` CLI)
│   ├── debrief-collect/               diagnostics collector (library and `debrief-collect` CLI)
│   ├── debrief-agent/                 headless scheduled/triggered collection (library, CLI and service)
│   └── debrief-pdf/                   PDF output of incident reports (pdf-writer + svg2pdf, embedded fonts)
├── examples/plugins/              one example plugin per kind (importer, transform, tool, collector, annotator)
├── xtask/                         `cargo xtask` (gen-samples and other tasks)
├── docs/                          architecture, roadmap, plugins, fuzzing, ADRs, draw.io diagrams, screenshots
├── fuzz/                          cargo-fuzz targets
├── samples/                       generated sample logs, profiler captures (profiling/) and an example profile
├── scripts/ci/                    checks of fixtures and leftovers, the libduckdb pins
└── .gitea/workflows/              CI (tests, fuzz, bench, mutants)
```
