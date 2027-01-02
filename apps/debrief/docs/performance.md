# Performance record (benchmarks, budgets, results, bundle sizes and start-up)

The web window is gone (30 December 2026, roadmap 1706), and with it the bundle sizes and their budgets (rule 35). Their results stay below as history.

This file is Debrief's single record of benchmark runs. The family guide, [docs/benchmarks.md](../../../docs/benchmarks.md),
says how to run a benchmark reproducibly and gives the template every new result uses. The sections below are: the
benchmark list, the budgets, the history of engine/store/memory results (newest first), then the older bundle and
start-up sections. Some measurements are long tables in ADRs and research notes. For those, the history here keeps the
headline numbers and links to the source instead of copying the whole table.

## Benchmarks

All corpora are synthetic: the invented `/samples` repeated with shifted times, or the generators named below. Never use a
user's logs (Paddock ER-14, docs/lessons.md "pasted logs are confidential"). Commands run from `apps/debrief` with
libduckdb set up (`eval "$(bash crates/debrief-store-duck/scripts/fetch-libduckdb.sh ~/.cache/debrief-libduckdb)"`, see
[development.md](development.md)).

### Engine and store (Rust)

| Benchmark | Measures | Command and env vars | Corpus (generator) | Budget asserted | CI |
|---|---|---|---|---|---|
| [`debrief-core/benches/engine.rs`](../crates/debrief-core/benches/engine.rs) (criterion) | Import throughput of each built-in importer (MiB/s); paging, facets, timeline, chart bucketing, exceptions and patterns on a loaded in-memory workspace | `cargo bench -p debrief-core --bench engine [-- --quick]`; `DEBRIEF_BENCH_IMPORT_LINES` (default 250 000), `DEBRIEF_BENCH_WORKSPACE_LINES` (default 100 000) | `/samples`, one file per importer, scaled up in the bench | none (criterion shows the change against the last run) | `debrief-bench.yml` job `bench` (`--quick`): pushes to main that touch the engine or store crates, nightly at 22:03 local (UTC+8; see [docs/ci-schedules.md](../../../docs/ci-schedules.md)), dispatch. Artifact `criterion-report` |
| [`debrief-store-duck/tests/bench.rs`](../crates/debrief-store-duck/tests/bench.rs) | The whole pipeline at scale: corpus, import, index, reopen, then the interactive operations, each timed cold and warm, with the peak RSS of each phase | `DEBRIEF_BENCH_EVENTS=10000000 cargo nextest run --profile bench --release -p debrief-store-duck --test bench --no-capture`; `DEBRIEF_BENCH_DIR` (where the corpus is kept), `DEBRIEF_BENCH_STORE` (keep or reuse the store) | [`tests/common/corpus.rs`](../crates/debrief-store-duck/tests/common/corpus.rs): `/samples` written as CLEF and repeated, with shifted times and 20 renamed instances. 10M events is about 3.7 GB | **None.** 500 ms per operation is only printed (`INTERACTIVE_MS`). Import throughput is not checked | `debrief-bench.yml` job `store-bench`, 10M events, nightly and dispatch. Numbers only in the job log |
| [`debrief-store-duck/tests/bench_reads.rs`](../crates/debrief-store-duck/tests/bench_reads.rs) | Every `Query` and `Analysis` method on a large store, with the peak RSS while querying | `cargo nextest run --profile bench --release -p debrief-store-duck --test bench_reads --no-capture` with `DEBRIEF_BENCH_READS=<copies>` (28k events each; 360 is about 10M) or `DEBRIEF_BENCH_STORE=<folder>`; `DEBRIEF_BENCH_STRICT=1` fails over budget; `DEBRIEF_BENCH_ONLY=<a,b>` | `/samples` copies, or the store `bench.rs` kept | 0.5 s per interactive call and 300 MB query RSS, **only with `DEBRIEF_BENCH_STRICT=1`** | `store-bench`, reusing the 10M store, without `STRICT` (report only) |
| [`debrief-store-duck/tests/analysis_memory.rs`](../crates/debrief-store-duck/tests/analysis_memory.rs) | Memory added by anomalies, Moment and compare (RSS sampled every 20 ms) | `cargo nextest run --profile bench --release -p debrief-store-duck --test analysis_memory --no-capture`; `DEBRIEF_BENCH_EVENTS` (default 1M), `DEBRIEF_BENCH_STORE` | `tests/common/corpus.rs` | Growth of each analysis ≤ the DuckDB limit (64 MB) + 50 MB; no absolute RSS assertion (the allocator's retained pages after import vary from 200 to 290 MB between runners). Release builds only | `debrief.yml` job `rust-test`, step "Memory budget" (Linux, `continue-on-error` until Debrief 1.2 WP D-0) |
| [`debrief-store-duck/tests/memory.rs`](../crates/debrief-store-duck/tests/memory.rs) | Import peak RSS and ingest rate | `cargo test [--release] -p debrief-store-duck --test memory -- --nocapture`; `DEBRIEF_BENCH_COPIES=<n>` | `/samples` copies | Import ≤ 768 MB | `debrief.yml` `rust-test` and `rust-test-macos` (nextest, debug) |
| [`debrief-store-worker/tests/it/worker.rs`](../crates/debrief-store-worker/tests/it/worker.rs) | The shipped worker under the supervisor: import, idle and query memory; the app side stays flat | `cargo nextest run -p debrief-store-worker`; larger: `DEBRIEF_BENCH_COPIES=20 cargo test --release -p debrief-store-worker --test it worker:: -- --nocapture` | `/samples` copies | Import ≤ 768 MB (low memory ≤ 400); idle and query ≤ 320 MB (macOS 630); client growth ≤ 64 MB | `debrief.yml` `rust-test`, `rust-test-macos`; `debrief-bench.yml` `store-bench` with 20 copies, release |
| [`debrief-store-duck/tests/it/large_folder.rs`](../crates/debrief-store-duck/tests/it/large_folder.rs) | Live progress from the first moment, and per-phase timings of a very large folder | `cargo test -p debrief-store-duck --test it large_folder:: -- --nocapture`; `DEBRIEF_BENCH_FILES` (default 500; the timing run uses 100 000) | A tree of small files generated by the test | Progress is monotonic and the phases come in order (no time budget) | `debrief.yml` `rust-test` (default size) |
| [`debrief-store-duck/tests/it/layout_bakeoff.rs`](../crates/debrief-store-duck/tests/it/layout_bakeoff.rs) | Native DuckDB table against zstd Parquet segments (ADR 0014 R2b) | `DEBRIEF_BENCH_COPIES=20 cargo test --release -p debrief-store-duck --test it layout_bakeoff:: -- --ignored --nocapture` | `/samples` copies | none | no (ignored) |
| [`debrief-store-duck/tests/perf_idle.rs`](../crates/debrief-store-duck/tests/perf_idle.rs) | CPU and memory of the background phases and idle loops after an import. Prints `PHASE` lines for an outside sampler | `DEBRIEF_PERF_STORE=<store> cargo test --release -p debrief-store-duck --test perf_idle -- --ignored --nocapture`; `DEBRIEF_PERF_IDLE_S` (default 60) | A store imported from a large folder (see below) | none (the targets are in the research note's §4) | no. Its doc comment says the bench workflow runs it, but `debrief-bench.yml` does not |
| [`debrief-plugins/tests/it/perf_plugins.rs`](../crates/debrief-plugins/tests/it/perf_plugins.rs) | Idle cost of the built-in plugin processes | `cargo test --release -p debrief-plugins --test it perf_plugins:: -- --ignored --nocapture`, with a sampler beside it; `DEBRIEF_PERF_IDLE_S` | none | none | no (same mismatch as `perf_idle`) |
| [`debrief-plugins/tests/it/evtx_memory.rs`](../crates/debrief-plugins/tests/it/evtx_memory.rs) | Peak memory and import time of the Windows plugin on large `.evtx` files | `DEBRIEF_EVTX_MEASURE_MB=16,64,128 cargo test --release -p debrief-plugins --test it evtx_memory::measure -- --nocapture` | The MIT/Apache sample `security.evtx` chunk repeated to the size asked for | A 256 MB log within the 1024 MB plugin cap, peak < 512 MB. These two tests are `#[ignore]` ("fails today") | no |
| [`debrief-core/tests/it/stream_bench.rs`](../crates/debrief-core/tests/it/stream_bench.rs) | Time to first event: streaming import against listing everything first (ADR 0051) | `cargo test -p debrief-core --release --test it stream_bench:: -- --ignored --nocapture`; `DEBRIEF_BENCH_FILES` (default 100 000) | A generated tree | none | no |
| [`debrief-core/tests/it/names_perf.rs`](../crates/debrief-core/tests/it/names_perf.rs) | The name layers on 50 000 invented entities; `merge_scaling` | `cargo test -p debrief-core --release --test it names_perf:: -- --ignored --nocapture` | Invented names in the test | none | no |
| `debrief-core/src/spans/infer/tests.rs`, `evaluation_is_linear_and_skips_unrelated_events_cheaply` | Span-rule evaluation over many events | `DEBRIEF_BENCH_SPANS=1 cargo test --release -p debrief-core evaluation_is_linear` (10M events; otherwise 500k) | Generated in the test | < 120 s | `debrief.yml` `rust-test` (500k, debug) |
| [`debrief-profile/tests/it/perf.rs`](../crates/debrief-profile/tests/it/perf.rs) | The profile operations the UI calls most, on 1M samples over 50k functions | `cargo test --release -p debrief-profile --test it perf:: -- --nocapture` (debug: a fifth of the samples, budgets × 20) | Generated (seeded, skewed stacks) | Per operation, 100–2000 ms (see [profiling.md](profiling.md#performance)) | `debrief.yml` `rust-test` (debug) |
| [`debrief-view/examples/frames.rs`](../crates/debrief-view/examples/frames.rs) | A frame of the timeline while a hand drags, zooms, chooses and scrolls | `cargo run --release -p debrief-view --example frames` | A formula: 5,000 lanes, 50M events | < 8.3 ms for every frame (120 Hz), read by a person | no |
| [`debrief-view/examples/rows.rs`](../crates/debrief-view/examples/rows.rs) | A frame of the table of events while 1,000 rows a second come | `cargo run --release -p debrief-view --example rows` | A formula: 50M rows | < 8.3 ms for every frame (120 Hz), read by a person | no |
| `debrief-store-duck/src/fts_bench.rs` (branch `debrief/search-perf`, not on main) | Tantivy index build rate, footprint, segments and size; search p50/p95 | `DEBRIEF_FTS_BENCH_DOCS=2000000 DEBRIEF_FTS_BENCH_DIR=<disk> cargo test --release -p debrief-store-duck --lib fts::bench -- --ignored --nocapture`; `DEBRIEF_FTS_BENCH_HEAP_MB`, `_THREADS`, `_KEEP=1`, `_RUNS` (default 30) | Seeded log-like templates (600 templates, Zipf distributed, 3% stack traces) | none | no |

### Scripts that are gone

`scripts/perf/` (`gen_large.py`, `perf-import.sh`, `perf-post.sh`, `procsample.py`, `perfsum.py`) and `scripts/ci/startup-bench.mjs` with
`startup-budgets.json` went with the web app (roadmap 1706). Results below name them. Read one with `git show d4a3f7b985:apps/debrief/<path>`; each
says at its top how to run it.

Not benchmarks, though the names suggest it: `debrief-plugin-profiling/tests/it/properties_perf.rs` is a property test of
the `perf script` importer;
`debrief-ai/tests/it/worker_memory.rs` checks that the AI worker's memory cap is enforced.

## Budgets

| Budget | Value | Owner | Enforced by |
|---|---|---|---|
| App process, one window, 10M events | < 250 MB | [ADR 0014](adr/0014-database-first-engine.md) §2 | nothing (gap) |
| Store worker importing | ≤ 768 MB (hard cap 2 GB); low-memory mode about 400 MB | ADR 0014 §2, [ADR 0031](adr/0031-performance-settings.md) | `memory.rs`, `worker.rs` |
| Store worker idle and querying | ≤ 300 MB. The test allows 320 MB on Linux since the names catalogue, and 630 MB on macOS since 1.1.1 | ADR 0014 §2, [notes/release-1.1.1-open.md](notes/release-1.1.1-open.md) | `worker.rs`, `analysis_memory.rs`, `bench_reads.rs` (`STRICT` only) |
| Interactive operation | < 0.5 s cold | ADR 0010, ADR 0014 | `bench_reads.rs` (`STRICT` only); `bench.rs` prints it only |
| Import throughput | ≥ 3 × 72.7k = 218k events/s on the same machine class | ADR 0014 §2 | nothing (gap) |
| Plugin memory cap | 1024 MB default; import ≤ 512 MB (proposed) | ADR 0031; [plugins research](../../../docs/research/2026-10-plugins-memory-and-manager.md) | `evtx_memory.rs` (ignored, fails today) |
| CPU, memory and idle gates (D7): idle ≤ 0.5% of a core and ≤ 1 wake-up/s; catalogue ≤ 512 MB; import ≤ 6 s and ≤ 32 CPU-s per GB; post-import ≤ 20 CPU-s/GB; name rebuild ≤ 1 s at 50k groups | as listed | [research/2026-10-28-cpu-memory.md](research/2026-10-28-cpu-memory.md) §4 | nothing yet (`bench/budgets.toml` and `regress_1_2.rs` are planned, not written) |
| Profile operations | 100–2000 ms each | [profiling.md](profiling.md#performance) | `debrief-profile` `perf.rs` |
| Start-up marks (macOS) | `startup-budgets.json` at `d4a3f7b985` | Paddock rule 16, [ADR 0058](adr/0058-startup-contract-and-window-watchdog.md) | nothing since roadmap 1706 |

## Results history: engine, store and memory (newest first)

Machines: "Mac mini" is the M4 Pro, 14 cores, 64 GB, shared with other agents' builds. "Windows VM" is the shared
24-core development VM used until 2026-10-22. Every run below was on a shared, loaded machine unless it says otherwise.
Read the numbers as indications and compare only within one run's A/B. Results recorded before the template existed miss
some fields; "n/s" means the source does not state them.

### 2027-01-02, timeline and table of events under the hand (branch `feat/debrief-first-proof`, roadmap 1115, 2003 and 2025)

- **Result:** every frame stays below 8.3 ms, the time of a frame at 120 Hz. The slowest of 12,500 frames of the timeline took 5.06 ms, or 6.11 ms
  with all of GPUI's work. **It must run again with the real store:** the counts here are a formula, not read from a disk (roadmap 2003).
- **Commit:** `89e01db070`
- **Machine:** Mac mini M4 Pro, 14 cores, 64 GB; macOS 27.3.1; rustc 1.100.0
- **Load:** a quiet Mac, 00:30 to 00:32 at night; 1-minute load 2.0 to 3.3
- **Build:** release; windows in memory, 1,200 by 950 points (timeline) and 1,200 by 900 (table)
- **Corpus:** made up. Timeline: 5,000 lanes, 50 million events in a week, 50 lanes in view, 6 hours seen at the start. Table: 50 million rows, and
  1,000 new ones a second for 600 seconds.
- **Command:** `cargo run --release -p debrief-view --example frames` and `--example rows`; each twice, one after the other. Both runs count, and
  the tables hold the worse one.
- **Timeline** (clock time of the window's thread for a frame in ms, with the answers that came in). The hand drags, zooms, moves the minimap,
  chooses parts and scrolls, 250 frames each, so 1,250 frames for each line and run:

  | The store answers | Median of each hand | 99 of 100 | Slowest | The slowest drew | Slowest, all of GPUI | Budget | Verdict |
  |---|---|---|---|---|---|---|---|
  | after 50 ms | 0.37 to 1.81 | 2.01 | 2.21 | choosing: 15,003 rectangles, 705 signs | 2.87 | 8.3 | fits |
  | after 500 ms | 0.19 to 1.77 | 2.10 | 2.27 | the minimap: 14,932 rectangles, 706 signs | 2.69 | 8.3 | fits |
  | never | 0.19 to 1.76 | 2.01 | 3.26 | zooming: 5,919 rough rectangles, 316 signs | 3.83 | 8.3 | fits |
  | after 50 ms, full cache, new rows come | 0.17 to 0.43 | 0.52 | 0.55 | choosing: 4,717 rectangles | 0.56 | 8.3 | fits |
  | after 50 ms, errors and warnings in every bar | 0.47 to 2.64 | 3.52 | 5.06 | choosing: 28,193 rectangles, 705 signs | 6.11 | 8.3 | fits |

- **Another rule for the lanes, from a full cache** (roadmap 2025): 32,768 tiles go in one frame. That frame took 3.31 and 3.87 ms, 2.51 and 3.12 ms
  of it for letting them go. So it stays on the window's thread.
- **Rectangles:** at most 50,000 bars a frame are asked for. A bar with warnings or errors has up to two more rectangles, so a frame can have more:
  59,223 was the most seen, in 3.98 ms.
- **Table** (a whole frame of GPUI in ms; each frame shows rows that were never in view; 6,000 frames for each line and run):

  | Order | Median | 99 of 100 | Slowest | Budget | Verdict |
  |---|---|---|---|---|---|
  | Newest first | 1.13 | 1.31 | 2.62 | 8.3 | fits |
  | Oldest first | 1.13 | 1.28 | 1.59 | 8.3 | fits |

- **Memory measure:** the kept tiles only: at most 32,768 tiles and 60.1 MB. The whole process was not measured.
- **Not measured:** the real store; the work of the graphics card and a real window on a screen; Windows; a wider window; a loaded machine. On this
  Mac at a load of 27 to 50, trial runs of earlier commits
  had single frames of up to 170 ms.

### 2027-01-01, timeline: 50 lanes of 1,000 bars in one GPUI frame (branch `feat/debrief-first`, roadmap 1115 and 2072)

- **Commit:** the kit at fd9f46b34a; a measuring program outside the repository, kept with the notes of the branch
- **Machine:** Mac mini M4 Pro, 14 cores, 64 GB; rustc 1.100.0
- **Load:** 1-minute load 19 to 22 from other work on the Mac; so the processor time of the drawing thread is counted, not only the clock
- **Build:** release, thin LTO; a window in memory, 1,000 by 900 points
- **Corpus:** made up: bars of 1 to 15 points. Busy: each bar has a height of its own (chance makes 1 in 15 equal). Quiet: runs of ten.
  Every frame moves the picture on by three bars.
- **Command:** `LOOK=1 bars`; 1,000 frames for each line after 20 that don't count; one run
- **Numbers** (processor time for one frame in ms: median / 99 of 100 / slowest):

  | Way to draw | Quiet | Busy | Budget | Verdict |
  |---|---|---|---|---|
  | Nothing but the window | 0.01 / 0.02 / 0.03 | 0.01 / 0.01 / 0.03 | 8.3 (120 Hz) | — |
  | One rectangle for each bar | 1.77 / 2.07 / 2.32 | 1.75 / 2.06 / 2.12 | 8.3 | fits |
  | Neighbours of the same height as one rectangle | 0.20 / 0.24 / 0.25 | 1.72 / 2.07 / 2.24 | 8.3 | adopt |
  | One filled outline for each lane | 0.64 / 0.75 / 0.78 | 3.26 / 3.66 / 3.70 | 8.3 | reject |

- **With the graphics card, rough:** a picture draws three frames and copies one back. Less the empty window and divided by three, a busy frame
  takes about 5.1 ms with one rectangle for each bar or merged, 8.4 ms as outlines; a quiet one 0.6 ms merged.
- **Check:** the pictures of the three ways are the same in every one of 3.6 million pixels, quiet and busy.
- **Memory measure:** not measured
- **Not measured:** a real window on a screen, labels and text, the preparing of the bars from data, Windows, a wider window. 1,800 points would
  make 90,000 bars and by the rough numbers about 9 ms, so a lane needs a limit for its bars.

### 2026-11-10, store worker import peak at 20 copies: file order, freed pages and the chunk reader (branch `fix/debrief-import-memory`)

- **Commit:** `origin/train/2026-11-09-3` 67a633ef3; change on `fix/debrief-import-memory`
- **Why:** the nightly `store-bench` job failed `imports_and_queries_within_the_budgets` every night. It failed on the
  import budget (768 MB) in 4 of 16 scheduled runs since 10-25 and on the query or idle budget (320 MB) in the others. The
  import assertion comes first, so an import failure hides the query failure. Worker peaks per scheduled run, from the
  job logs (RSS until 10-27, PSS after 9d802de4c), as import / index / idle / query MB:

| Run (date, commit) | Import | Index | Idle | Query | Fails on |
|---|---|---|---|---|---|
| debrief 5976 (10-22, f826f4f4) | 593 | 261 | 196 | 303 | query (budget 300) |
| debrief 6161 (10-23, eba53424) | 650 | 258 | 199 | 300 | green |
| debrief 6233 (10-24, 9e4369c2) | 670 | 297 | 214 | 322 | query |
| debrief 6344 (10-25, e42bb85e, 1.1.1) | 732 | 527 | 321 | 430 | idle |
| debrief 6396, 6412 (10-26, 10-27, e42bb85e) | 778, 752 | 530, 509 | 298, 281 | 444, 424 | import, query |
| paddock 6451 to 7870 (10-27 to 11-10, 14 runs) | 586–778 | 433–527 | 240–322 | 382–441 | import in 7567, 7688, 7870; query in the rest |

  Runs 7815 and 7870 tested the same commit (b51c72509) and peaked at 679 and 776 MB: one commit moves about ±50 MB
  between nights. Every run used runner d-gtr9 (16 cores, 128 GB); the logs checked (6233, 6344, 7870) show the same
  image `garage:ubuntu-24.04-20261023-r5` and rustc 1.99.1. libduckdb was 1.5.6 up to run 7688 and 2.0.0 from run
  7815 on (559885b08 reached main between them); the peaks did not move with it.
- **Machine:** Mac mini, Linux arm64 container (`train3-linux-dev:1`, 6 CPUs, 24 GB), load 10–40 from other agents.
  Release builds with `CARGO_BUILD_JOBS=2`. The worker sizes its parse threads from the cores (cores − 1, at most 8): 5
  in the container, 8 on the CI runner, so the A/B runs set 8 through `StoreTuning::parse_threads`.
- **Command** (from `apps/debrief`, libduckdb set up as in [development.md](development.md)):
  `DEBRIEF_BENCH_COPIES=20 DEBRIEF_BENCH_PARSE_THREADS=8 cargo test --release -p debrief-store-worker --test it worker:: -- --nocapture`;
  the switch sets the parse threads in normal mode only (low memory mode keeps its cap of 4); add `DEBRIEF_BENCH_TRACE=1`
  for the memory per import phase. The A/B runs of the file order, freed pages and row groups
  used temporary switches that are not committed (described with each result).
- **Memory measure:** the worker process only, sampled every 20 ms. The bisect builds (10-23 to 10-25) measure RSS
  (sysinfo, the test of that time); the train and the fix measure PSS (`paddock_proc::process_memory`, since 9d802de4c).
  Compare within one block only.
- **Build:** release; allocator mimalloc v3 (crate 0.1.52) with `debrief_alloc::tune` (10 ms purge delay). libduckdb
  1.5.6 for the bisect builds (their `fetch-libduckdb.sh`), 2.0.0 for the train and the fix (`VERSION=2.0.0`, duckdb-rs
  1.20000.0).
- **Corpus:** `/samples` × 20 (585,800 events, 680 files), as the job.
- **Bisect** (first parent, default 5 parse threads, 3 runs each, import / index / idle / query MB):

| Commit | Import | Index | Idle | Query |
|---|---|---|---|---|
| d0f1be76c (good, 10-23) | 440–461 | 270–283 | 185–189 | 287–294 |
| b18719967 (entity catalogue) | 433–446 | 270–280 | 192–209 | 329–339 |
| a5322584c (long ops b: indexing pipeline) | 447–475 | 432–437 | 191–208 | 333–342 |
| 10a1df67d (human names) | 451–501 | 420–464 | 183–213 | 323–354 |
| 3fc2fd1f8 (long ops a: streaming import) | 558–611 | 484–513 | 259–260 | 397–412 |
| 245ff96af alone (its parent is d0f1be76c) | 554–611 | 300–315 | 219–221 | 339–353 |
| c3a37cc2f | 549–557 | 476–533 | 228–309 | 387–439 |
| e190e2f30 (bad, 10-25) | 534–577 | 475–482 | 231–249 | 376–395 |

  Three steps: the streaming import (245ff96af) raised the import peak and made the import 3–4 times slower; the
  indexing pipeline (a5322584c) raised the indexing peak by about 160 MB; the entity catalogue (b18719967) raised the
  query peak by about 40 MB.
- **The import step, measured:**
  - The peak grows with the parse threads, about 70 MB each (train, 2 runs each): 1 thread 246–276 MB, 2: 333–356,
    4: 491, 8: 776–797. At 8 threads, d0f1be76c peaked at 616–649 MB and 245ff96af at 724–736 MB (3 runs each).
  - File order (ER-28, removed and put back, interleaved in d0f1be76c at 8 threads, 3 runs each): the old import read the
    largest files first, 615–661 MB; the same code reading in path order, as the streaming import must, 745–767 MB.
  - Freed pages: mimalloc giving freed memory back at once (`debrief_alloc::purge_at_once`) took the train's peak at 8
    threads from 744–773 MB to 547–570 MB (2 runs each). About 200 MB of the peak is memory already freed but not yet
    returned (10 ms purge delay, 100 ms for arenas, `debrief_alloc::tune`).
  - The chunk reader: `ReaderChunks::fill` zero-filled a whole block (8 MB) before every read, so each of the 680 small
    files wrote 8 MB of memory (about 5.4 GB for 340 MB of logs), and freed it to the allocator's retained pages.
  - Refuted: in-flight files (the streaming gate at 1× instead of 2× the threads: 565–593 against 535–575 MB); row groups
    by size (`max_row_group_bytes` 8 MB: 751–769 against 751–757; 16k rows: 698–715); the real RAM probe (no product
    code reads `WorkKind::Memory` or `ram_mb`); DuckDB, the allocator crate and the samples (unchanged in the range).
- **Fix:** `fill` reads into the buffer as it grows (`take(block).read_to_end`), never a whole block of zeros. Regression
  test `a_small_input_never_holds_a_whole_block` (failed before: a 64-byte input held 1,048,576 bytes).
- **After the fix** (train at 8 parse threads, 8 interleaved pairs): import peak 658–712 MB (mean 688) against 746–776 MB
  (mean 760; 3 of 8 over 768). Idle and query about 15 MB lower (means 315 against 331 and 415 against 428). Parse
  phase 0.77–1.0 s against 0.68–1.07 s in 5 traced pairs (one fixed run took 2.4 s under load): no slowdown measured.

| Worker, 20 copies, 8 parse threads, PSS | Before (8 runs) | After (8 runs) | Budget | Verdict after |
|---|---|---|---|---|
| Import peak | 746–776 MB (mean 760) | 658–712 MB (mean 688) | 768 MB | pass |
| Idle | 317–345 MB (mean 331) | 292–334 MB (mean 315) | 320 MB | fail (2 of 8 over) |
| Query peak | 414–440 MB (mean 428) | 396–433 MB (mean 415) | 320 MB | fail |

- **Notes:** on a large file the new `fill` makes about 11× more read calls per 8 MB block (`read_to_end` grows the
  buffer step by step) and its first fill peaks about 2 MB higher per thread (estimates from the review, not measured
  here); no slowdown was measured on this corpus, whose files are small.
- **Check run with the command above** (fixed branch, load under 20, 2 runs): import 637 and 641 MB (pass), idle 290
  and 291 MB, query 383 and 388 MB (fail, as above); low memory mode imported at 307 MB (pass, budget 400).
- **Still over budget, not changed here:** the query peak (396–440 MB) and idle (292–345 MB) at 20 copies stay over
  320 MB (indexing pipeline, catalogue, path order). The import keeps about 200 MB of freed pages at its peak. Recording
  the file fingerprints commits once per file (`record_fingerprints`, 680 commits): about 4 s of the import's 5–7 s.
- **Budget:** unchanged (768 MB import, 320 MB query and idle).

### 2026-11-05, MEM-2: one memory budget for the open captures and documents (branch `debrief/p0-idle`)

- **Commit:** A/B: base 5342c93f1 (MEM-1: 32 captures per window, no total) against the MEM-2 change on top of it
- **Machine:** Mac mini M4 Pro, 14 cores, 64 GB, macOS 27.2
- **Load:** 1-minute load 6-10 during the runs; other agents running
- **Build:** release; the folded importer in this process (the profiling plugin's process is not involved)
- **Corpus:** 32 generated folded-stacks files of 24 MB each (the same invented stacks); synthetic
- **Command:** `DEBRIEF_CAPTURES=32 DEBRIEF_BUDGET_MB=128 cargo nextest run --profile bench -p debrief-plugins --release --no-capture --run-ignored only -E 'test(many_captures_without_a_budget)'`
  and the same with `many_captures_within_a_budget` (one process per test)
- **Runs:** one run per side
- **Numbers:**

  | Measure | Base | MEM-2 (128 MB budget) | Budget | Verdict |
  |---|---|---|---|---|
  | Memory the 32 open captures hold (the budget's own count; 256 MB budget: 249 MB) | not counted, about 390 MB | 124 MB | the setting | pass |
  | Peak resident memory of the process opening all 32 (10 MB before) | 394 MB | 336 MB | | smaller |
  | Time to open all 32 | 6.3 s | 6.3 s | no slower | pass |
  | The 33rd capture, and the 33rd dump | refused at 32 (count only, however large) | released and read again as needed; a dump or pasted capture that cannot fit is refused naming it | | |

- **Memory measure:** the budget's estimate (`Profile::approx_bytes`, sizes of the tables) and the process' peak resident set
- **Notes:** the process peak falls less than the held bytes because the allocator keeps pages it has freed (macOS) and
  the import itself needs the file and the builder at once; the held bytes are what grows with every capture left open. The
  budget counts profiles and heap snapshots by the sizes of their tables, and dumps by their encoded size times 3 (a
  decoded document takes about that many times its encoded size). Dumps are counted and never released (they are changed
  in place when symbols arrive); captures that have a file are released least recently used first and read again from the
  file when a view asks. The call trees built for views are not in the budget (a cache of 4 per window, rebuilt when
  asked); that is the next thing to count. Auto is a quarter of the computer's memory between 512 MB and 8 GB. Red runs: with
  `with_budget` made a no-op, the three tests (`captures_over_the_budget_release_the_oldest_and_read_it_again`,
  `a_capture_that_does_not_fit_says_which_one_and_what_to_close`, `documents_are_counted_in_the_memory_budget`) fail.

### 2026-11-05, MEM-1: opening a capture no longer holds the file in the app (branch `debrief/p0-idle`)

- **Commit:** A/B: base fb027b50d (the app reads the file, copies it for a helper thread and lends the copy) against the MEM-1 change on top of it
- **Machine:** Mac mini M4 Pro, 14 cores, 64 GB, macOS 27.2
- **Load:** 1-minute load 6-10 during the run; other agents running
- **Build:** release; the profiling plugin in its own process (the `debrief-plugins` binary), this test process standing in for the app
- **Corpus:** a generated folded-stacks file of 128 MB (invented stacks); synthetic
- **Command:** `cargo nextest run --profile bench -p debrief-plugins --release --no-capture --run-ignored only -E 'test(app_holds_the_file) or test(file_is_lent_by_ranges)'`
  (one process per test, so the peaks do not mix)
- **Runs:** one run per side
- **Numbers:**

  | Measure | Base | MEM-1 | Budget | Verdict |
  |---|---|---|---|---|
  | Peak resident memory of the app process opening a 128 MB capture (it was 13 MB before the open) | 395 MB | 140 MB | the file is not held | pass |
  | Time to open | 1.9 s | 1.9 s | no slower | pass |
  | The window's open captures during the import | locked for all of it | readable (`a_capture_is_imported_from_its_path_and_without_holding_the_store`) | readable | pass |

- **Memory measure:** peak resident set of the process (`ru_maxrss`), not footprint
- **Notes:** before, the app read the file (1 x), copied it to move it to a helper thread (2 x) and the plugin's process read
  it again over IPC; now the importer is given the path and the plugin's process reads it by ranges, so the app holds none
  of it (the 140 MB are the decoded capture and the baseline). The write lock of the window's captures was held for the
  whole import (minutes for a large file); the import now runs with no lock, and the capture is added under a short one.
  What stays: the plugin's own process still reads the file whole (the slice-based importers parse from a buffer; a streaming
  importer SDK is a larger change, `serve.rs` `ImportProfile`), under its memory cap. Red run of the lock test: with the old
  flow it fails ("the open captures were readable while the second one was imported").

### 2026-11-06, idle after an Event Viewer import: root cause per process (branch `debrief/p0-idle`)

- **Commit:** A/B: base 852b35ac0 (debrief/1.2-int) against ed8e6005a (debrief/p0-idle)
- **Machine:** Mac mini M4 Pro, 14 cores, 64 GB, macOS 27.2
- **Load:** 1-minute load 4-17 during the runs; other agents running (plock normal lane)
- **Build:** release; libduckdb 2.0.0; worker and plugin binaries from each side
- **Corpus:** 20 generated `.evtx` of 28 MB (560 MB, 1,164,800 events): the MIT/Apache-2.0 fixture chunk filled as in
  `evtx_memory.rs`, with SubjectUserName and one TargetUserName rewritten in place to invented names (20,000 `.exe`,
  4,000 `.dll`, Zipf-weighted, families of 3 look-alike spellings): 24,033 catalogue names, 23,224 groups; synthetic
- **Command:** example `idle_rca` (debrief-cli, not committed): real store worker and plugin processes with the app's
  launch values, files opened one after the other, then the app's name step (`watch` = base `watch_catalogue`,
  `job` = head `schedule_rebuild`, `none`), sampled every 2 s per process and thread (proc_pid_rusage, proc_pidinfo)
- **Runs:** base watch x2, base none, base split (phases timed), head job, head watch (old 500 ms pattern), head none
- **Numbers:**

  | Measure | Base | Head | Budget | Verdict |
  |---|---|---|---|---|
  | App process CPU after import end (name step) | 118.3 / 117.4 CPU-s, about 1 core for 2 min | 0.2 CPU-s (job), 0.1 (500 ms watch) | rebuild at most 1 s (D7) | base fails, head pass |
  | Name table rebuild, 23,224 groups | 123.6 / 119.8 s | 1.6 s (job), 1.4 s (watch) | 1 s | head close (not met) |
  | Of it: `merge_cooccurring` | 114.3 s, 0 merges | n/a | | cause |
  | Of it: look-alike reads (10 names, 300 rows) / grouping / vocabulary | 2.58 / 0.04 / 0.01 s | n/a | | |
  | App CPU with no name step | 0.0 CPU-s | 0.0 CPU-s | | removal check |
  | Store worker CPU after import end, no name step (catalogue and index, done by 20 s) | 32.0 CPU-s | 32.2 CPU-s | 20 CPU-s per GB (D7) | both fail (57 per GB) |
  | Store worker CPU added by the name step | 8.6-12.1 CPU-s | 9.4-9.6 CPU-s | | same |
  | Old 500 ms polling while the catalogue builds | app about 0.5 CPU-s, worker +2-3 CPU-s | worker +0 | | minor |
  | Any process, 22-600 s after import end | 0.000-0.001 cores | 0.000-0.001 cores | 0.5 % of a core | pass |
  | Plugin process after import end | 0.0-0.7 CPU-s | 0.5 CPU-s | | pass |

- **Memory measure:** not measured (physical footprint was sampled but not analysed)
- **Cause (ER-28):** base's `merge_cooccurring` compares every pair of groups (trigrams rebuilt per pair) on the app's
  name thread once the catalogue is built: removed (no name step) the app stays at 0.0 CPU-s, put back it is 117-118 CPU-s
  in two runs, split it is 114.3 of 123.6 s. Ruled out by measurement: the catalogue and index builds (over by 20 s), the
  500 ms watcher polling, head's 1 s status waits, idle store loops, the plugin process, DuckDB background work.
  Not measured: the webview. The fix is a35ef28c1's trigram-indexed merge; the watcher-to-job change is not what removed the CPU.
- **Notes:** opening the 20 files at once stops the plugin at its 1,024 MB cap (and ten 55 MB files at 4,096 MB),
  and the store worker at its 2,048 MB cap, on both sides (the whole-file EVTX importer); the files were opened one at a time.

### 2026-11-06, the name rebuild's look-alike reads on a 10-million-event store (branch `debrief/p0-idle`)

- **Commit:** measured on the working tree of `debrief/p0-idle` on top of ed8e6005a (the bench is `tests/bench_name_reads.rs`, the test `name_reads_by_how_often_the_name_occurs`; the reads are the ones in `names/build.rs`, before the time bound below was added to them)
- **Machine:** Mac mini M4 Pro, 14 cores, 64 GB, macOS 27.2
- **Load:** 1-minute load 8-24 during the runs (other agents' builds); the first run and the second differ only by that and by the file cache
- **Build:** release; libduckdb 2.0.0; the store worker's allocator (mimalloc)
- **Corpus:** 10,033,335 events: the samples repeated to 10 M (`corpus()`, 360 copies, as `bench_reads`), imported in 21.9 s, with invented names of 5, 30, 300, 3,000 and 30,000 events spread evenly over the copies, one name of 5 events within a 4-minute window, and the full-text index built; synthetic
- **Command:** `DEBRIEF_NAME_BENCH_EVENTS=10000000 DEBRIEF_NAME_BENCH_STORE=<folder> cargo test --release -p debrief-store-duck --test bench_name_reads -- --ignored --nocapture`
- **Runs:** two (a third run of each read inside each); the figures are the runs' range
- **Numbers:** one read is the first 30 events that hold a name:

  | Events holding the name | Substring search | Phrase search through the index | Verdict |
  |---|---|---|---|
  | 5 (a scan of every event: 30 hits are never reached) | 303-415 ms | 576-638 ms | substring is cheaper |
  | 30 | 627-645 ms | 873-889 ms | substring is cheaper |
  | 300 | 458-470 ms | 679-779 ms | substring is cheaper |
  | 3,000 | 333-747 ms | 552-943 ms | substring is cheaper |
  | 30,000 | 313-403 ms | 583-710 ms | substring is cheaper |
  | 5, all within 4 minutes: unbounded / bounded to the name's time range | 303-415 ms / 87-90 ms | | the bound is 3.4 times cheaper |

  | Side by side (16 reads of the 3,000-event name) | Wall | Failed reads |
  |---|---|---|
  | 1 thread | 5.3-7.2 s | 0 |
  | 2 threads | 3.9-4.6 s | 0 |
  | 4 threads | 2.9-4.2 s | 0 |
  | 8 threads | 2.7 s | 7 of 16: "Out of Memory Error: failed to allocate data of size 1.0 MiB (182.1 MiB/183.1 MiB used)" |

- **Memory measure:** not measured (the failure above is the store's query memory budget, about 183 MiB)
- **Notes:** the two questions of rule 51, answered for a rare name. Cheaper: the index does not help a rare name here. The phrase search through the index was slower than the substring search for every frequency from 5 to 30,000 events, so a rare name is not routed to it. A name with fewer than thirty events costs a scan of every event, 0.3-0.4 s per 10 million events (about 36 ns an event), which is why the scan is now bounded by the time range the catalogue saw the group in (`first_ts` and `last_ts`): a name seen in four minutes took 88 ms instead of 303 ms. A name spread over all the time (as these are) has no gain from it. At the 1 billion events the roadmap names, an unbounded scan would be 30-40 s a read: the next step for it is one scan for all the rare names together (an OR of their texts; the first scan reads everything anyway), not measured here. More threads: 4 side by side cut the 16 reads to 41 % (first run) and 80 % (second run, load 20) of one thread; 8 fail on the store's query memory budget, so the bound of 4 (`MAX_READ_THREADS`) is that budget's, and a read that fails ends the best-effort join. The bound of the time range excludes events without a time from the read (the catalogue's range comes from timed events only); a name that appears only in untimed events has no range and is read as before.

### 2026-11-05, rule 51 for the name rebuild: side-by-side reads of cheaper searches (branch `debrief/p0-idle`)

- **Commit:** A/B: base 7b0c2421e (NR1, one phrase search per look-alike name, one after the other) against the change on top of it
- **Machine:** Mac mini M4 Pro, 14 cores, 64 GB, macOS 27.2
- **Load:** 1-minute load 6-10 during the runs; other agents running
- **Build:** release; libduckdb 2.0.0; the test processes' system allocator
- **Corpus:** a generated 64 MB `.evtx` (133,120 events, 38 catalogue names, 30 groups), imported through the Windows plugin
  into the store the app ships; synthetic (see the NR1 block)
- **Command:** `DEBRIEF_EVTX_IDLE_S=20 cargo nextest run --profile bench -p debrief-plugins --release --no-capture --run-ignored only -E 'test(idle_after_an_event_log_import)'`
- **Runs:** the base side is the NR1 runs (2.81, 2.85, 2.90, 2.95 s); the change side one run; the READ lines are the mean of 3 reads, the same in both of the last two runs (19 and 20 ms)
- **Numbers:**

  | Measure | Base | Change | Budget | Verdict |
  |---|---|---|---|---|
  | Name table rebuild, 2 look-alike reads (`Names::refresh`) | 2.81-2.95 s wall, 3.1-3.3 CPU-s | 0.08 s wall, 0.32 CPU-s | at most 1 s (D7) | pass |
  | One look-alike read, phrase search through the full-text index | 1,074-1,075 ms | not used any more | | |
  | One look-alike read, substring search | | 19-20 ms | | |

- **Memory measure:** not measured
- **Notes:** the two questions of rule 51, answered. Cheaper: the rebuild read the first 30 events of each look-alike name
  with a phrase search, which the store answers from the full-text index and then checks every candidate event for the
  phrase (133,120 here, since every event holds the names), about 1.07 s a read; a substring search stops at the thirtieth
  hit and costs 20 ms, a factor 53, and it also found events for a name the phrase search found none for (60 rows in 3
  reads against 30). It matches the group's most frequent spelling as written, not the other separator variants of the
  phrase search; the join counts events by the spellings in them, so a group is judged on the events of its own spelling.
  More threads: the reads now run side by side (at most 4, never more than the cores minus one), which helps when there
  are many look-alikes; on this sample there are two, so the gain shown is all from the cheaper search. Names whose
  look-alikes cannot appear in the same event (no source in common when both lists of sources are complete, or time
  ranges that do not meet) are not read at all (`joinable_look_alikes`; tested; the sample is one source, so it shows
  nothing here). Not measured: a real export with thousands of names; the reads there are many and the search is
  cheap, so the parallel part is what the next measurement should look at.

### 2026-11-05, NR1: the name join and the name watcher; idle after an event-log import (branch `debrief/p0-idle`)

- **Commit:** A/B: base 919661e7f (N2 P2s, after P3) against the NR1 change on top of it
- **Machine:** Mac mini M4 Pro, 14 cores, 64 GB, macOS 27.2
- **Load:** 1-minute load 6-13 during the runs; Dyno release jobs and other agents running (the runs queued behind them)
- **Build:** release; libduckdb 2.0.0; the test processes' system allocator
- **Corpus:** `merge_scaling`: 50,000 invented executable names, the first 8,000 groups, 200 of them in the events;
  `idle_after_an_event_log_import`: a generated 64 MB `.evtx` (133,120 events: the MIT/Apache-2.0 sample chunk repeated,
  see `evtx_memory.rs`), imported through the Windows plugin into the store the app ships; synthetic
- **Command:** `cargo nextest run --profile bench -p debrief-core --release --no-capture -E 'test(merge_scaling)'` and
  `cargo nextest run --profile bench -p debrief-plugins --release --no-capture --run-ignored only -E 'test(idle_after_an_event_log_import)'`
  (`DEBRIEF_EVTX_IDLE_MB` 64, `DEBRIEF_EVTX_IDLE_S` 60)
- **Runs:** one run per side
- **Numbers:**

  | Measure | Base | NR1 | Budget | Verdict |
  |---|---|---|---|---|
  | `merge_cooccurring` over 500 / 1,000 / 2,000 / 4,000 / 8,000 groups | 0.17 / 0.65 / 2.6 / 10.5 / 43.5 s | 6.8 / 6.7 / 7.0 / 7.2 / 7.5 ms | 8,000 groups under 0.5 s | pass |
  | Event-log import, in-process CPU (the plugin's process not counted) | 1.16 CPU-s in 2.2 s | 1.19 CPU-s in 2.3 s | n/a | same |
  | Catalogue and index built | 6.65 CPU-s in 2.7 s | 6.86 CPU-s in 2.9 s | n/a | same |
  | Name table rebuild (`Names::refresh`, 38 catalogue names, 30 groups) | 3.16 CPU-s in 2.95 s | 3.16 CPU-s in 2.94 s | rebuild at most 1 s (D7) | not met, see notes |
  | Idle store, 60 s after all of the above: statements | 0 | 0 | 0 | pass |
  | Idle store, 60 s: CPU time of the process | 0.010 s (0.017 % of a core) | 0.012 s (0.020 % of a core) | at most 0.5 % of a core | pass |

- **Memory measure:** not measured
- **Notes:** the generated log has only 38 distinct names (one chunk repeated), so the sample cannot show what a real
  550 MB Event Viewer export does to the name table; the 8,000-group row is the measurement of that part, and on the
  sample the two sides are equal because there is nothing to join. What the user saw (1-2 cores for
  minutes after the import) was the quadratic join, not the watcher: measured per process on 2026-11-06 (see the
  "idle after an Event Viewer import" block above), base's `merge_cooccurring` took 114 s of a 124 s rebuild on 23,224
  groups, while the 500 ms watcher cost about 0.5 app CPU-s (earlier note: the watcher read the whole catalogue every 500 ms
  while it was built, P3's test: 20 whole reads in 20 refreshes, now 0). The watcher is now a quiet job ("Updating
  names") that blocks inside the store on `catalogue_status` until the catalogue commits (still right for ER-17 and
  ER-18); it asks again every 10 s (one status statement) to notice a cancel, a closed window or a replaced store. It is
  covered by app tests with a store double (one wait, woken once, never reading names while unbuilt), not by this
  engine-level run, which does not start the app. The 3.1 CPU-s the rebuild takes on 30 groups is the
  "Comparing look-alike names" phase: 2.89 of its 2.90 s is the page query that reads the events of each look-alike
  name (full-text search over 133,120 events; the join itself compares 0 pairs). It is the same on both sides. Rule 51's two
  questions are open for it (queries in parallel, and fewer or cheaper ones: for example one batched read, or none for a
  name whose look-alikes cannot join); the D7 budget of 1 s is not met on this sample until then. A second run of the
  scenario with the phases printed (20 s idle window): import 1.19 CPU-s, catalogue and index 6.66, rebuild 3.11, idle 0 statements and 0.004 CPU-s.
  The 60 s idle window shows the store itself is quiet after an import; the 60 s base wait of the loops did not hide a
  burn at the store level (0.010 s CPU, 0 statements in the base), so the idle cost the user saw was in the app (the join, per the 2026-11-06 block).

### 2026-11-05, P3: bounded catalogue read and catalogue status (branch `debrief/p0-idle`)

- **Commit:** A/B: base ee2a13899 (D-0) against the P3 change on top of it
- **Machine:** Mac mini M4 Pro, 14 cores, 64 GB, macOS 27.2
- **Load:** 1-minute load 9-10 during the run; other agents running
- **Build:** release; libduckdb 2.0.0; the store's default 192 MB memory limit
- **Corpus:** `/samples` imported (38 sources), then its catalogue replaced by 1,600,000 invented rows (42,105 path-like
  names over the 38 sources); synthetic
- **Command:** `cargo nextest run --profile bench -p debrief-store-duck --release --test it --no-capture -E 'test(regress_1_2::a_1_6_million_row_catalogue)'`
- **Runs:** one run per side (the base failure was recorded with the P0 tests, debug build, the same message in a debug run)
- **Numbers:**

  | Measure | Base | P3 | Budget | Verdict |
  |---|---|---|---|---|
  | `catalogue(all)` over 1.6 M rows at the 192 MB limit | Out of Memory (183.0/183.1 MiB used) | 42,106 names in 0.88 s | answers within the limit | pass |
  | Reads of the whole catalogue in 20 refreshes while it is not built | 20 | 0 | 0 | pass |
  | A status call with `after` set, with the catalogue being built again | n/a (new) | returns at the first commit, in under 10 s of a 10 s wait | wakes on commit | pass |

- **Memory measure:** DuckDB's own limit (the query fails or not); RSS not measured
- **Notes:** the query now totals every name with sums and a time range only, keeps the top 50,000, and lists each
  kept name's sources from the same rows afterwards, so no hash table holds a source list per name. The research's
  estimate of a stored per-source `catalogue_totals` table was not needed for this size; at much larger catalogues the
  hash table of the totals would grow again (it holds about 100 bytes per name) and that table is the next step. The
  base of the status call is `Names::refresh`, which asks `catalogue_status` before it reads the names, so the
  watcher's 500 ms ticks are one small statement while an import is catalogued. The watcher itself (`names.rs`) still
  ticks every 500 ms; making it block on the status call belongs to NR1, which owns that file.

### 2026-11-05, D-0: the catalogue's unsaved rows (branch `debrief/p0-idle`)

- **Commit:** A/B: base c0642f80c (P2) against the D-0 change on top of it
- **Machine:** Mac mini M4 Pro, 14 cores, 64 GB, macOS 27.2
- **Load:** 1-minute load 5-13 during the runs; other agents running
- **Build:** release; libduckdb 2.0.0; DuckDB's allocator (no mimalloc in the test process)
- **Corpus:** `common::corpus` of 300,000 events (346 sources), generated from the invented samples; synthetic
- **Command:** `cargo nextest run --profile bench -p debrief-store-duck --release --test it --no-capture -E 'test(regress_1_2::building_the_catalogue)'`
  (polls `duckdb_memory()` for the `IN_MEMORY_TABLE` tag every few ms while the catalogue builds, in steps of 4 MB)
- **Runs:** one run per side
- **Numbers:**

  | Measure | Base | D-0 | Budget | Verdict |
  |---|---|---|---|---|
  | Most memory held by committed, not yet checkpointed catalogue rows while the catalogue builds | 56 MB | 8 MB | 16 MB | pass |

- **Memory measure:** DuckDB's own accounting (`duckdb_memory()`, tag `IN_MEMORY_TABLE`), not RSS
- **Cause (ER-28):** the store sets `checkpoint_threshold` to 1 GB (`open_db`), and the catalogue loop checkpointed only
  once it ran out of sources, so each commit's rows (about 60 bytes per name or trigram row) stayed in memory, counted
  against the 192 MB limit (64 MB in `analysis_memory`), until the whole build ended. The 1M-event corpus of
  `analysis_memory` has 1,137 sources; at the point of its measurements the catalogue had written 153 of them and held
  25 MB (`IN_MEMORY_TABLE`, measured with the D-0 probe of `wt/debrief-d0-catalogue`) beside 61 MB of limit. The fix checkpoints
  after 100,000 rows. With it removed the red test fails again (56 MB); with it, 8 MB.
- **Not measured:** the Linux CI numbers the plan quotes (338 MB against 315, and `compare` out of memory at 64 MB):
  `analysis_memory` passes on this Mac (anomalies +79 MB, moment +3 MB, compare +7 MB) before and after, so the
  step's `continue-on-error` (`debrief.yml:228`) stays until a Linux run (CI or a local container) shows it passing. The 7.6 GB
  catalogue itself is not measured.

### 2026-11-05, P2: store loops without polling (branch `debrief/p0-idle`)

- **Commit:** A/B: base 9a444d0a6 (the P0 tests on `debrief/1.2-int` 852b35ac0) against the P2 change on top of it
- **Machine:** Mac mini M4 Pro, 14 cores, 64 GB, macOS 27.2
- **Load:** 1-minute load 12-17 during the runs; Dyno release jobs and other agents running
- **Build:** release; mimalloc not set in the test (the test process's system allocator); libduckdb 2.0.0
- **Corpus:** the invented `/samples` log folders (about 38 sources), imported once; catalogue and index built
- **Command:** `cargo nextest run --profile bench -p debrief-store-duck --release --test it --run-ignored only --no-capture -E 'test(regress_1_2::an_idle_store)'`
  (`an_idle_store_statements_and_cpu`; `DEBRIEF_IDLE_S` = 130 s, two turns of the loops' 60 s backstop)
- **Runs:** one run per side (A then B); the 100-turn counts below are deterministic
- **Numbers:**

  | Measure | Base | P2 | Budget | Verdict |
  |---|---|---|---|---|
  | Statements in 130 s of an idle store (DuckDB QueryLog, all connections) | 18 | 0 | 0 | pass |
  | CPU time of the process in those 130 s | 0.009 s | under 0.001 s | idle at most 0.5 % of a core | pass (both) |
  | Statements in 100 idle catalogue turns (`catalogue::tests::a_hundred_idle_turns_run_no_statement`) | 500 | 0 | 0 | pass |
  | Statements in 100 idle index turns (`fts::tests::a_hundred_idle_turns_run_no_statement`) | 400 | 0 | 0 | pass |

- **Memory measure:** not measured (not the question)
- **Notes:** the base already waits 60 s between idle turns (the `wip/debrief-1.2-lean-2026-11-04` loops), so the CPU
  difference is small: what P2 removes is the last statement run on a timer, three deletes and a query in the
  catalogue loop and one in the index loop, every minute. Both loops now look at the database only after a wake-up,
  or after the store's generation moved (every import, removal, refresh and live-follow step bumps it), or when a
  turn has to be tried again. The 1.1.1 figure of 500 ms polling is not re-measured here. The names watcher (H2) and
  the per-pid memory probes (H1, `paddock-proc`) are other idle costs, in P3 and P1.

### 2026-11-05, Debrief 1.2 wave 0: the failing performance and memory tests (branch `debrief/p0-idle`)

- **Commit:** base `debrief/1.2-int` 852b35ac0; the tests are the P0 and 0.3 commit of `debrief/p0-idle`
- **Machine:** Mac mini M4 Pro, 14 cores, 64 GB, macOS 27.2
- **Load:** 1-minute load 12-17 during the runs (shared with the Dyno release and other agents)
- **Build:** release for `merge_scaling`, the CSV, the `.gz`, the exception groups and the `.evtx` runs; debug for the idle
  turns, the catalogue read and the jobs test (their numbers are counts and errors, not timings); libduckdb 2.0.0
- **Corpus:** all generated by the tests into a temp folder (invented rows): a 3 GiB CSV, a `.gz` of 1.5 GB
  uncompressed (17,960,344 lines), 50,000 exception types, a catalogue of 1,600,000 rows over the 38 sources of
  `/samples`, the repeated sample `.evtx` chunk
- **Command:** `cargo nextest run --profile bench -p <crate> [--release] --run-ignored only --no-capture -E 'test(<name>)'`, one test per run
- **Runs:** single; each test fails today, which is the point (ER-11)
- **Numbers:**

  | Test (package that fixes it) | Measure | Today | Required |
  |---|---|---|---|
  | `catalogue::tests::a_hundred_idle_turns_run_no_statement` (P2) | statements in 100 idle catalogue turns | 500 | 0 |
  | `fts::tests::a_hundred_idle_turns_run_no_statement` (P2) | statements in 100 idle index turns | 400 | 0 |
  | `names_perf::merge_scaling` (NR1) | `merge_cooccurring` over 8,000 groups (500 / 1,000 / 2,000 / 4,000 groups: 0.17 / 0.65 / 2.6 / 10.5 s) | 43.5 s | under 0.5 s |
  | `names_perf::a_refresh_while_the_catalogue_is_not_built_reads_no_names` (P3) | reads of the whole catalogue in 20 refreshes of an unbuilt one | 20 | 0 |
  | `regress_1_2::a_1_6_million_row_catalogue_is_read_within_the_query_budget` (P3) | `catalogue(all)` over 1.6 M rows | Out of Memory at 183.0/183.1 MiB | answers within 192 MB |
  | `jobs::tests::two_identical_requests_give_one_job` (J1, AI part: fixed; imports and exports stay open) | job ids for two identical submits | 2 | 1 |
  | `regress_1_2::a_3_gib_csv_imports_under_the_worker_cap` (3.5) | peak RSS importing a 3 GiB CSV | 17,399 MB | 768 MB |
  | `regress_1_2::a_gz_of_1_5_gb_uncompressed_imports_under_the_import_budget` (3.5) | lines imported from the `.gz` | 0 of 17,960,344 | all, under 768 MB |
  | `regress_1_2::an_exceptions_view_with_50_000_groups_...` (4.2) | groups returned | 50,000 | at most 5,000, with `truncated` |
  | `evtx_memory::a_256_mb_event_log_imports_within_the_default_plugin_cap` (PH4) | plugin peak against the 1,024 MB cap | stopped at the cap (peak 1,062-1,079 MB) | imports within it |
  | `evtx_memory::a_plugin_stopped_at_its_cap_says_so_instead_of_crashed` (PH2b) | error text of a cap stop | "crashed ... closed the connection" | names the cap |

- **Memory measure:** RSS (sampled in the test process; the plugin's peak is its own process)
- **Notes:** each test is `#[ignore]`d with its failure text until its package removes the marker. The CSV run took 88 s
  and 17 GB of RAM: do not repeat it casually on a shared machine. The `.evtx` runs retry once under nextest and fail
  both times. The 1.6 M-row catalogue is invented, spread over the samples' 38 sources with path-like names; the
  research's 7.6 GB figure (1.58 M rows) is the shape, not a measurement of the same data.

### 2026-10-31, store worker memory at 20 copies: the names catalogue (branch `fix/debrief-bench-query-rss`)

- **Commit:** main 09293bcde; change on `fix/debrief-bench-query-rss`
- **Why:** the nightly `store-bench` job (`debrief-bench.yml`, `worker::` with `DEBRIEF_BENCH_COPIES=20`, release) failed
  `imports_and_queries_within_the_budgets` on every scheduled run since it moved into Paddock; the push runs skip that job,
  so it had never passed. Querying 382–402 MB (PSS) against 320 MB:

| Run (date, commit) | Measure | Idle MB | Querying MB | Result |
|---|---|---|---|---|
| debrief 5976 (10-22, f826f4f4) | RSS | 196 | 303 | fail (budget 300) |
| debrief 6161 (10-23, eba53424) | RSS | 199 | 300 | pass |
| debrief 6233 (10-24, 9e4369c2, 1.0.2 head) | RSS | 214 | 322 | fail |
| debrief 6344 (10-25, e42bb85e, 1.1.1) | RSS | 321 | 430 | fail (idle) |
| debrief 6396 (10-26, e42bb85e) | RSS | 298 | 444 | fail (import 778) |
| debrief 6412 (10-27, e42bb85e) | RSS | 281 | 424 | fail |
| paddock 6451 (10-27, 2d3476a1, dispatch) | PSS | 264 | 400 | fail |
| paddock 6954 (10-29, 283e5067) | PSS | 294 | 382 | fail |
| paddock 7172 (10-30, dfc9cdc9) | PSS | 284 | 402 | fail |
| paddock 7260 (10-31, 09293bcd) | PSS | 245 | 399 | fail |

  The step to about +110 MB came with 1.1 (the names catalogue) and stayed; the switch from RSS to PSS (9d802de4c,
  10-27) took about 25 MB off. Not noise and not a regression since the move: the same failure each night.
- **Machine:** Mac mini, Linux amd64 container (`paddock-ci:v2` under Rosetta, 4 CPUs); 1-minute load 30–50 from other
  agents (the brief's load < 10 never came); every comparison interleaved in one container session.
- **Build:** release, libduckdb 1.5.6; temporary per-step tracing (`/proc/<pid>/smaps_rollup`, the catalogue's pending
  sources, `duckdb_memory()`) in `worker.rs`, not committed.
- **Corpus:** `/samples` × 20 (585,800 events), as the job.
- **Findings:**
  - The test measured "idle" and "querying" while the catalogue was still being built in the background: 600–760 of
    its sources pending at "idle"; it takes 85–120 s more for 20 copies. Idle and the query peak were a snapshot of
    how far it had got: idle 245–288 MB, query peak 351–407 MB, as on CI.
  - Waiting for the catalogue first: idle 397–458 MB, query peak 528–562 MB. A worker reopened on that store: idle
    132 MB, query peak 246–265 MB. So the queries themselves cost about 115–130 MB over idle; the rest is what the
    catalogue build leaves behind: DuckDB held 145 MB of committed catalogue rows (`duckdb_memory()`), never
    checkpointed because the store's `checkpoint_threshold` is 1 GB and only imports checkpoint.
  - `debrief_alloc::release()` on the catalogue thread alone changed nothing (idle 397 vs 442 MB, within noise).
  - By copies (worker after import, catalogue still running; reopened worker): 1 copy idle 205 / 120 MB, query peak
    263 / 186 MB; 5 copies 238 / 123, 346 / 216; 10 copies 274 / 136, 378 / 261; 20 copies 245–247 / 132,
    372–375 / 246–265.
- **Fix:** the catalogue checkpoints and releases freed pages when a run of builds ends, and reports itself built only
  after that; the worker test waits for the catalogue before it measures idle (a condition, bounded at 600 s).
- **After the fix:** not measured yet (Debrief paused for the Dyno, Spotter and Pitwall tags). The regression test
  `a_built_catalogue_is_saved_into_the_database_file` and the A/B at 20 copies (and copies=1) are still to
  run before this branch merges.
- **Budget:** unchanged (Linux 320 MB, macOS 630 MB).

### 2026-10-30, `debrief report` under CPU contention: QoS background against utility (branch `fix/debrief-cli-report-hang`)

- **Commit:** A/B: base dfc9cdc94 (mining and full-text pools in QoS `BACKGROUND`) → change 1c2567566 (`UTILITY`)
- **Machine:** Mac mini M4 Pro, 14 cores (10 performance, 4 efficiency), 64 GB, macOS 27.2
- **Load:** 1-minute load about 20 before each run; 14 added `nice -n 20` CPU-bound processes (Perl busy loops, 150 s
  each) during the contended runs, which normal-priority threads preempt; other agents' builds ran too
- **Build:** debug (`cargo nextest run --no-run`), libduckdb 1.5.6; temporary per-phase `eprintln!` timing in
  `debrief-cli`'s `run.rs` and `tests/it/cli.rs` (not committed)
- **Corpus:** the test's own synthetic log (`write_log` in `crates/debrief-cli/tests/it/cli.rs`): 240 events, Serilog text
- **Command:** `TMPDIR=<53-character folder> PADDOCK_SOCKET_BASE=<folder> DYLD_LIBRARY_PATH=<libduckdb> target/debug/deps/it-<hash> --exact cli::the_report_is_written_as_html_and_never_overwritten_silently --nocapture`
- **Runs:** base 3 runs idle and 5 contended; change 3 contended; each run times 3 `report` executions (the fourth,
  refused, takes microseconds); ranges reported
- **Numbers:**

  | Measure | Base (`BACKGROUND`) | Change (`UTILITY`) | Budget | Verdict |
  |---|---|---|---|---|
  | Report build, idle | 0.16 s | not measured | none | — |
  | Report build, contended | 0.09–12.7 s | 0.09–0.33 s | none | contention no longer stretches it |
  | Import, contended | 0.23–0.35 s | 0.30–0.94 s | none | normal priority, not affected by the class |
  | Whole test, contended | 4.8–20.6 s | 1.5–2.7 s | nextest CI timeout 90 s | pass |

- **Memory measure:** not measured
- **Notes:** a timing on a shared, loaded machine: compare only within this A/B. CI history of the same test (macOS
  runner, jobs 21203, 21682, 21861, 22060): usually 3–9 s, 36 s, 63 s, then timeouts at 102 s and 90 s on busy runs;
  Linux always under 10 s. Raw output was not kept. Rule 52 and the lessons entry of 2026-10-30 quote these numbers.

### 2026-10-28, DuckDB server mode (Quack), research in progress

- Date, commit: 2026-10-28; branch `docs/research-duckdb-server-mode`, **uncommitted** in its worktree (`research/2026-10-28-duckdb-server-mode.md` and `harness/`).
- Machine, load: Mac mini, load 18–36 (each run waited for load < 40).
- Build: release, duckdb-rs 1.20000.0 / libduckdb 2.0.0; memory_limit 192 MB, 4 threads.
- Corpus: `tests/bench.rs` corpus, 3,000,000 events (1,095 MB CLEF), as Arrow IPC.
- Method: 3 interleaved rounds, medians.
- Numbers:
  - Write path: Parquet with 8 writers 4.38M events/s (footprint 734–814 MB); DuckDB table with 1 appender 200k/s; Quack with 4 writers and a 1 GB server 416k/s (client 2.5 GB + server 2.0 GB).
  - Queries are the same in process, over Quack and over the IPC model (for example facet 110 ms everywhere), except a bulk fetch of 100k rows: 94 / 128 / 220 ms cold.
- Notes: §3.3, §3.4 and the summary are unfilled placeholders. The prose and the bulk-fetch table disagree. Only macOS was measured.

### 2026-10-28, full-text search and Model2Vec (branch `debrief/search-perf`, eb8b0acb7)

- Machine, load: Mac mini, load 14–220; the note marks every number "indications only".
- Build: release, mimalloc. Bench: `fts_bench.rs`.
- Baseline:

| Docs | Build rate | Peak footprint | Index size |
|---|---|---|---|
| 200k (load 19) | 65k docs/s | 111 MB | 60 B/doc |
| 1M (load 31) | 50k docs/s | 137 MB | 56 B/doc |

- Search, p50 at 200k docs: terms 0.01–0.35 ms; prefix `t` 1.49 ms.
- The tokenizer takes 71% of the build samples.
- Model2Vec, potion-code-16M-v2: int8 is 16 MB with the same hit@5 as f32 (0.600; 0.700 with RRF).
- **Pending:** every per-change A/B row, the 10M runs, the writer thread/heap grid, the 2M end-to-end run and the Model2Vec throughput. Plan: `/Volumes/d7sst7/dev-targets/handoff/search-perf-bench.md`.
- Source: `research/2026-10-28-search-performance.md` on that branch.

### 2026-10-28, DuckDB 2.0 against 1.5.6 (branch `debrief/duckdb-2`, 08cf9f036, ADR 0014 amendment)

- Machine, load: Mac mini, load 33–65.
- Build: release CLI and worker.
- Corpus: `gen_large.py` scale 0.3, 16,847,461 events, 2.42 GB.
- Method: 3 interleaved pairs.
- Import:

| Version | Events/s | CPU (s) | Worker peak footprint |
|---|---|---|---|
| 1.5.6 | 687k–855k | 91.5–94.2 | 932–979 MB |
| 2.0 | 685k–991k | 79.1–81.2 | 905–945 MB |

- 2.0 uses about 13% less CPU. Both versions are **over** the 768 MB import budget. The footprint at the end of the import is about 190 MB higher on 2.0 (unexplained).
- Query settings (3M events, nine queries): 2.0 with `async_threads` 4 takes 0.56–0.66 s wall against 0.76–1.09 s on 1.5.6.
- `analysis_memory` on macOS, 2.0, 1M events: growth +48 / +6 / +14 MB (pass). The absolute 300 MB is a Linux budget: macOS starts at about 1,026 MB RSS.
- Worker (debug): import 356, query 219, low memory 268 MB (all pass).
- Notes: the "Query performance" section the branch adds to this file holds its details. The idle figure after a large import needs its own measurement.

### 2026-10-28, CPU and memory baseline (main 9b14d621e)

- Machine, load: Mac mini, load 3–25, ±30%.
- Build: release, libduckdb 1.5.6. Memory is physical footprint (`procsample.py`).
- Corpus: `gen_large.py`, scale 0.072 (581 MB, 4.04M events) and scale 1.0 (8.07 GB, 56.2M events).
- Import: 3.1 s and 43.4 s, 5.3–5.4 s/GB, 26.5–29.6 CPU-s/GB (**pass** against ≤ 6 s and ≤ 32 CPU-s per GB).
- Worker peak footprint: 805 / 1,268 MB (**fail**, budget 768).
- Catalogue and index after the import: 20 s / 297 s, peak 390 / 911 MB (**fail** at 8 GB, budget 512).
- Idle: the app stand-in with 12 plugins takes 116% of a core; the store takes 5.8–11.7% (**fail**, budget 0.5%).
- `merge_cooccurring` is quadratic: 8,000 groups take 44 s, so about 29 min at the 50k cap (**fail**, budget 1 s).
- Source: [research/2026-10-28-cpu-memory.md](research/2026-10-28-cpu-memory.md) (raw data outside the repo, in `research-data/results/perf-2026-10-28/`).

### 2026-10-27, very large import and DuckDB 2.0 CLI comparison

- Machine, load: Mac mini, load 20–90, wall times up to 2×.
- Build: release CLI and worker, libduckdb 1.5.6.
- Corpus: `gen_large.py`, 8.07 GB (56M events).
- Import: default settings 36–56 s (1.0–1.55M events/s), worker peak RSS 1,965–2,045 MB (3 MB under the 2 GB cap). Low-memory mode 66 s at 1,556 MB.
- Measured as footprint, the worker peaked at 0.9–1.05 GB against the 768 MB budget (**fail**). This led to the watcher switching to footprint (9d802de4c).
- DuckDB CLI 1.5.6 against 2.0.0 on the 56M store: ILIKE 3.5–4.2 s → 1.6–2.6 s; peak RSS 551 → 418 MB. Extra-key facets, ILIKE, regex and deep pages are over 0.5 s on both.
- Source: [docs/research/2026-10-duckdb-2-and-large-data.md](../../../docs/research/2026-10-duckdb-2-and-large-data.md) §2.4, §4, §5.

### 2026-10-27, plugin memory on large `.evtx`

- Bench: `evtx_memory.rs`; macOS, release (rows without a time are debug); machine n/s.
- The plugin peak grows about 11.3 MB per MB of log: 64 MB of log reaches 749–761 MB in 2.0 s; 256 MB reaches 2,892 MB in 7.7 s and is stopped at the 1024 MB cap.
- An idle plugin holds 11.3–11.5 MB resident.
- Source: [docs/research/2026-10-plugins-memory-and-manager.md](../../../docs/research/2026-10-plugins-memory-and-manager.md) §2–3.

### 2026-10-27, analysis memory over budget (plan D-0)

- `analyses_stay_within_the_query_budget` peaks at about 338 MB against 315, and `compare` runs out of DuckDB memory at 64 MB. Bisected to the entity catalogue (c299d685).
- Machine n/s.
- Source: [docs/plans/debrief-1-2.md](../../../docs/plans/debrief-1-2.md). The CI step is non-blocking until D-0 lands.

### 2026-10-24, 1.1.1 worker query memory on macOS

- Bench: `worker.rs` `imports_and_queries_within_the_budgets`, interleaved builds on the Mac mini.
- Query peak: v1.0.1 451–482 MB; 1.1.1 HEAD 503–533 MB. On the CI macOS host under load: 570 MB.
- Load moves the numbers by ±30 MB, and only one sample set was taken.
- The macOS budget became 630 MB. Linux arm64: 266–288 → 295–307 MB after the names catalogue, so Linux allows 320 MB.
- Source: [notes/release-1.1.1-open.md](notes/release-1.1.1-open.md).

### 2026-10-22, store memory (perf/store-memory)

- Machine, build: Windows VM, release.
- Corpus: 10,137,960 events (360 copies of `/samples`).
- Before → after: anomalies 65.7 s / 411 MB → 27–38 s / 257–291 MB; Moment 40.4 → 6.8 s; timeline with instance lanes 5.0 s → 71 ms.
- Low-memory import: 189–211 MB at 69–78k events/s.
- Source: [ADR 0014](adr/0014-database-first-engine.md), "Performance notes (perf/store-memory)".

### 2026-10-22, window capture

- Machine: Mac mini, 1440×900 pt, about 59,000 events; build n/s.
- The main thread blocks for about 5 ms; the whole command takes 0.2–0.9 s (it used to freeze the window for 3–8 s).
- Source: [ADR 0034](adr/0034-native-window-capture.md).

### 2026-10-21, allocator and parser (perf/rust)

- Machine: Windows VM, 24 cores, interleaved A/B, at least 2 runs each.
- mimalloc v3 with a 10 ms purge (shipped): 10M import in process 151–207k events/s against 28–79k with the system allocator.
- The parsed-map change raised 10M CLEF to 279–291k events/s in quiet pairs, which **meets** the 218k target in process. The 20-copy worker run stays at 52–60k events/s.
- `engine.rs` import, mimalloc against the system allocator: +60% to +175%.
- Source: ADR 0014, "Performance notes (perf/rust)".

### 2026-10-21, reads at 10M (6c)

- Machine, load: Windows VM, load about 80%, times vary up to 3×.
- Bench: `bench_reads.rs`, 10,137,960 events.
- Import 113 s (90k events/s) plus 73 s for the index.
- Under 0.5 s: summary, unfiltered pages, level and source facets, QL stats.
- Over 0.5 s: text search 1.1–1.5 s, timelines 3.4–4.3 s, field stats 2.8 s, Moment 23 s.
- Memory: 75–230 MB, except compare 309, Moment 316 and anomalies 424 MB.
- Source: ADR 0014, "Measured (6c …)".

### 2026-10-20, store bake-off and R2a/R2b/R2c

- Machine: Windows VM, release, ±30%.
- 20 copies (563,220 events): zstd Parquet segments write 261–409k events/s with 1 writer and 0.97–1.7M with 8, against 36.5k for the native table. This chose the layout.
- 10M (`bench.rs`): import 81 s (123k events/s), peak RSS 415 MB; store 787 MB; write-side reads under 0.5 s.
- Source: ADR 0014, sections R2a, R2b and R2c; bench `layout_bakeoff.rs`.
- See also: [research/2026-10-29-duckdb-write-paths.md](research/2026-10-29-duckdb-write-paths.md), the write paths compared again on DuckDB 2.0 and the Mac mini.

### 2026-10-20/22, mixed-source importers

- Bench: `engine.rs -- import`, 250k lines, Windows VM.
- Serilog text 32.2 → 28.6–29.2 MiB/s; log4net 28.3 → 25.5–29.6 MiB/s. Criterion calls both noise.
- Source: [ADR 0020](adr/0020-mixed-sources.md).

### 2026-10-18, store spike at 10M events (DuckDB against DataFusion)

- Machine n/s; corpus `/samples` scaled to 10M events (3.1 GB).
- DuckDB: ingest 72.7k events/s, reopen 23 ms, filtered page 88–127 ms, peak RSS 3.0 GB importing / 320 MB querying.
- The in-memory workspace needed about 1.9 KB per event.
- Source: [ADR 0010](adr/0010-persistent-store.md).

### 2026-10-17, process isolation and profile engine

- Out-of-process import: +14–16%; 1M access-log lines, loaded machine ([ADR 0002](adr/0002-microkernel-and-process-isolation.md)).
- Profile engine, release, Apple silicon, 1M samples: every operation within its budget, for example the flame layout in 40 ms against 300 ms ([profiling.md](profiling.md#performance)).

### Undated

- ADR 0051: time to first event on 100,000 files went from about 3.5 s to under 10 ms (`stream_bench.rs`; machine and build n/s).
- ADR 0050: rendering a dialog window went from about 345 to about 320 ms (production build in Chromium, median of 5, 2026-10-23).

## Results history: build and link times (newest first)

### 2027-01-01, a second build of the app without a change (branch `feat/debrief-first`, roadmap 1115)

- **Cause:** `app/src-tauri/build.rs` named `../../.git/HEAD`, a file that is missing since the monorepo, so Cargo ran the script and compiled
  the app again at every build. It also put the short commit into the compile key. The script is gone; a release gives its commit in
  `PADDOCK_BUILD_COMMIT`, as for Dyno, and every other build says "development build".
- **Commit:** 67100f79fd with the old script; the same with the repair. "After a commit" is 7eb8fa441f, which changes no file of Debrief.
- **Machine:** Mac mini M4 Pro, 14 cores, 64 GB; rustc 1.100.0
- **Load:** 1-minute load 11 to 31, from other work on the Mac; each number is one build or two, so read them as sizes
- **Build:** debug (`dev`), incremental, one build folder, the dependencies built before
- **Command:** in `apps/debrief`: `../../dev run -- cargo build --config "build.target-dir='<folder>'" --locked -p debrief-app`, several times in a row
- **Numbers** (Cargo's own "Finished" time):

  | Measure | Old script | Repair | Budget | Verdict |
  |---|---|---|---|---|
  | Build again, nothing changed | 1.87 s, 1.83 s; 1 package compiled | 0.19 s, 0.17 s; none compiled | none | adopt |
  | Build after a commit that changes nothing of Debrief | 2.04 s; 1 package compiled | 0.17 s; none compiled (after the commit of the repair itself) | none | adopt |

- **Memory measure:** not measured (build time only)
- **Not measured:** the gain in CI, where nothing is incremental and the shared cache can answer for the app's package now.

### 2026-10-29, incremental rebuild and link time (docs/link-time)

- **Commit:** cae1649f9 (origin/main) plus local, uncommitted experiment edits (crate type, a dev `dylib` crate); research
  note [2026-10-29-link-time.md](../../../docs/research/2026-10-29-link-time.md)
- **Machine:** Mac mini M4 Pro (Mac16,11), 14 cores, 64 GB, macOS 27.2, Xcode 27.1 (`ld-27037.1`); rustc 1.99.1 (LLVM 23.1.1)
- **Load:** 1-minute load 3.6-6.6 during the measured builds; other agents mostly idle; no other job of mine running
- **Build:** debug (`dev`: deps opt-level 2, `debug = "line-tables-only"`, `split-debuginfo = "unpacked"`), default features
- **Corpus:** none (the compiler is measured); synthetic one-line change in the app crate
- **Command:** Probe build: `perl` replaces `pub fn __link_probe() -> u32 { N }` at the end of `app/src-tauri/src/lib.rs`, then `CARGO_BUILD_JOBS=2 CARGO_TARGET_DIR=<private> CARGO_TARGET_AARCH64_APPLE_DARWIN_LINKER=cc-timed.sh LINKMODE=ld|lld cargo build -p debrief-app [--features dynamic_linking] [--config 'profile.dev.package.debrief-app.debug=false|"full"']`; crate type switched by editing `[lib] crate-type`. [`cc-timed.sh`](../../../scripts/perf/link-time/cc-timed.sh) runs `cc` (with `--ld-path=<toolchain>/gcc-ld/ld64.lld` and `SDKROOT=MacOSX26.5.sdk` for lld) and logs each link's duration. Phase split: the same with `--timings`. The probe loop and round driver were throw-away shell scripts in `/Volumes/d7sst7/dev-targets/target/link-time-tools/` (machine-local); the linker wrapper is committed.
- **Runs:** 3 rounds, interleaved (every configuration once per round, each after an uncounted warm-up build); median (range) of wall time; link = median duration of the linker call
- **Numbers:**

  | Measure | Base (today: staticlib + cdylib + rlib, Apple ld) | Change | Budget | Verdict |
  |---|---|---|---|---|
  | Incremental rebuild, crate type rlib only | 5.88 s (5.83-6.19) | 4.40 s (4.13-4.66), -25% | none | adopt |
  | Incremental rebuild, dev `dylib` (option a), rlib only | 5.88 s | 3.99 s (3.79-3.99), -32% | none | not worth the hazards |
  | Incremental rebuild, lld (today's crate types) | 5.88 s | 6.68 s (6.41-6.69), +14% | none | reject |
  | Incremental rebuild, lld, rlib only / dylib | 4.40 / 3.99 s (ld) | 4.78 / 4.20 s | none | reject |
  | Incremental rebuild, app crate `debug = false` / `"full"` | 5.88 s | 5.60 s (-5%) / 6.55 s (+11%) | none | keep line-tables-only |
  | Binary link (`ld`) | 0.61 s (0.59-0.63) | rlib 0.64 s, dylib 0.30 s, lld 1.04 s | none | — |
  | cdylib link (`ld`) | 0.24 s (0.23-0.25) | gone with rlib only; lld 0.52 s | none | — |
  | App library unit (`--timings`, 2 runs) | 4.64-4.73 s | 3.05-3.35 s (rlib only) | none | — |
  | App binary unit (`--timings`, 2 runs) | 0.82-0.85 s | 0.85-0.87 s (rlib only) | none | — |
  | `libdebrief_app_lib.a` written per build | 1.0 GB | none (rlib only) | none | — |

- **Memory measure:** not measured (build time only)
- **Notes:** Cold build of the app with its dependencies: 7 min 45 s (465 s, `heavy.sh`, load 5-15). The lld runs used the MacOSX26.5 SDK because LLD 23 cannot read the macOS 27 SDK's `libSystem.tbd`. In the dylib configuration `debrief-alloc` stays out of the dylib (mimalloc's C symbols are not exported from a Rust dylib); the global allocator then does not cover the dylib's code (see the research note). Raw CSV and link logs: `/Volumes/d7sst7/dev-targets/target/link-time-tools/` (machine-local).

## Bundle size and start-up records (newest last)

## 2026-10-23, baseline before the Angular phase-1 migration (main at 67a51214)

| Measure | Value |
|---|---|
| Initial chunks (what `ng build` budgets) | 171.76 kB raw (styles 164.42 kB, `main` 6.80 kB, polyfills 0.5 kB); 15.77 kB transfer |
| Why so small | `main.ts` loads translations, then lazily imports `bootstrap`; the real startup cost is the lazy `bootstrap` chunk graph |
| `bootstrap` chunk (static closure, 122 chunks) | 1.52 MB raw |
| Largest single chunks | notices-generated 766 kB, a shared vendor chunk 678 kB, messages-pseudo-json 563 kB (only for the pseudo locale), bootstrap 466 kB |
| Browser startup (mock backend, to `networkidle`, 5 runs) | about 1.1 s, 170 requests, 3.69 MB raw (2.5 MB of it is the closure of the mock-backends chunk, browser only) |
| Total chunks | 3 initial + 285 lazy |

Budgets set from this: `initial` warn 190 kB / error 210 kB (measured + 10%, was 1.5 MB / 3 MB); `anyScript` warn 845 kB
(largest chunk + 10%) / error 1 MB.

## 2026-10-23, after Angular phase 1 (lazy Settings screen and diagnostics collector)

| Measure | Before | After |
|---|---|---|
| Initial chunks (budgeted) | 171.76 kB | 171.76 kB (unchanged: `main` only loads translations, then `bootstrap`) |
| Startup JS in the `bootstrap` static closure, raw | 2.08 MB (123 files, incl. 563 kB pseudo-locale messages loaded only for pseudo) | 1.87 MB (115 files) |
| Same, gzip | 602 kB | 544 kB |
| Browser startup bytes (mock backend, networkidle) | 3.69 MB, 170 requests, about 1.1 s | 3.52 MB, 169 requests, about 1.1 s |

The Settings screen (with its Storage, Parsers, Keyboard and other tabs) and the diagnostics collector dialog were
imported statically by the services that open them; their `open()` now loads them on first use. Views registered through
`component: () => import(...)` were already lazy. Largest remaining startup weight (stats-json, bytes in output):
dockview-core 479 kB, the mock backends 248 kB (browser only), Angular core 158 kB, echarts about 200 kB (pulled in by
chart cards and the Home view), the share/report, tools and AI folder-setup modules (statically imported by commands).
Next candidates: lazy dialog services for share/report, the format wizard and folder setup, and an `@defer` around echarts
consumers. How to measure: `npx ng build --stats-json`, then group `dist/app/browser-stats.json` outputs by input.

## 2026-10-24, what the main window loads before first paint (branch perf/startup-bundle)

`ng build`'s `initial` budget only sees `main`, polyfills and styles, because `main.ts` imports `bootstrap` dynamically and
`bootstrap` imports `app` and `app.config` dynamically. The real first-paint set is the static-import closure of the
chunks for `src/main.ts`, `src/bootstrap.ts`, `src/app/app.ts` and `src/app/app.config.ts` (for a pop-out `popout-shell.ts`
replaces `app.ts`; for a dialog window the dialog shell, its bootstrap and its content). `paddock-conformance window-weight`
measures it from `dist/app/browser-stats.json` (`npx ng build --stats-json`, then `npm run check:window-weight`,
which does both) and prints the heaviest chunks and packages. The page, its budgets and this program are gone since 30 December 2026 (roadmap 1706); the numbers below are history.

| Measure | Before | After | Budget (measured + 10%) |
|---|---|---|---|
| Main window first-paint JS (static closure) | 1710.5 kB, 186 chunks | 1231.3 kB, 147 chunks | CI fails over 1355 kB |
| Pop-out window (reported, not enforced) | 1460.3 kB, 163 chunks | 1170.0 kB, 148 chunks | none (boots the whole `app.config`) |
| About dialog window | 441.2 kB, 30 chunks | 442.1 kB, 30 chunks | CI fails over 480 kB |
| Initial chunks (`ng build` budget) | 173.81 kB (styles 165.56, `main` 7.72, polyfills 0.5) | 173.81 kB | warn 185 kB, error 192 kB (was 190/210) |

What moved out of the first-paint set (all load when used, with the same behaviour): the dialogs, wizards and editors that
commands and services imported statically (format wizard, folder setup, report export, incident summary, redaction,
export, import range, add-tile, clock, updates, parser editor and import confirm, mark/marker editor, infer/extract/mask/drop,
note editor, knowledge editor, package review, layout dialogs, About) through
`DialogService.openLazy(() => import(...), options)`; What's new (now a document of the dock) and its generated changelog load with the view; the search-everything palette (fetched on first open); and, with
`@defer`, the filter bar (and the query field), side bar, command palette, import toast, partial-import banner and tour
overlay. Dialog windows no longer create the workspace facade, time cursor, live follow or live tail: `sharedUiState`
takes a scope (`display`, `summary`, `full`) and a dialog window asks for the narrowest one its backends allow.

What is left (about 780 kB of the 1231 kB is `src/app`, about 500 kB Angular, CDK and RxJS): the `provide*()` of about 50
features in `app.config.ts`, each of which statically pulls its stores, commands and start-up work (share 54 kB, popout 37,
profiling 30, AI 28, video 18, notes 15, dumps 11, playbooks 11 ...), the four built-in themes (27 kB, needed for the first
paint), and the dialog registry (17 kB). Getting a pop-out or the main window much lower needs lazy feature registration (a
manifest of command and view stubs per feature, the feature's code loaded on first use) and per-view provider sets for
pop-outs; that is a design change, proposed as an ADR rather than done here.

## 2026-11-12, M1 part 2: lazy commands, status items and the light registry entry (branch feat/debrief-m1-contributions-2)

M1's second part: Debrief's registry imports come from `@decryp7/paddock-ui/shell/contributions` (the registry without
the `@decryp7/paddock-ui` root or Angular Material, merged from `fix/paddock-ui-light-shell-entry` 6fac8b31e), 32 more
command registrations load their code when the window is idle or a command runs (`lazyCommands` /
`lazyCommandFactory`; 42 lazy sets in all; `BuiltinCommands` and `UndoCommands` stay eager, see
`extensions/lazy-commands.spec.ts`), and the status bar's items are `statusItems` contributions whose components load
after the first paint. Measured with `npx ng build --stats-json`, then `paddock-conformance window-weight --app debrief --root .. <window>`
(production build, Mac mini, CI runners sharing the machine). "Part 1" is the block below (0c52ca0c1); "light entry" is that tree with the
shared fix merged and the six registry imports switched (5ccee1542 plus the import switch); "after" is this branch's
head.

| Window (static closure before first paint) | Part 1 | Light entry | After | Budget |
|---|---|---|---|---|
| Main | 1242.5 kB, 136 chunks | 1189.3 kB, 146 chunks | 1136.7 kB, 144 chunks | 1355 kB (unchanged) |
| Pop-out | 1154.4 kB, 128 chunks | 1113.4 kB, 141 chunks | 1101.4 kB, 140 chunks | reported |
| About dialog | 442.8 kB, 31 chunks | 442.8 kB, 31 chunks | 456.0 kB, 31 chunks | 480 kB |

Main window, light entry to after, by source package (bytes in output, changes of at least 1.5 kB): import −14.6 kB (the
import status item), browser −8.3, health −7.1 (the service chip), projects −6.7, windowing −5.4, jobs −5.3, profiling
−3.7, shared −3.6, problems −1.9, investigate −1.8, shell −1.7, ai −1.5, lifecycle −1.5. Net −52.6 kB. Most command
classes are still reached from the first paint by other imports (stores, `app.ts`, the title bar), so making their
registration lazy moves little code; the status items moved more. The about dialog grew 13.2 kB because every dialog
window now registers the theme packs, which brings Debrief's contribution kinds (`extensions/contributions.ts`) into
its bootstrap.

M1's acceptance ("well below 1233 kB") is met at 1136.7 kB (−96 kB); the API design's target of at most 500 kB is not:
what remains is the window's own chrome (dock 132 kB, core 82, shell 66), Angular and the CDK (414 kB) and the stores
that `app.ts` and the title bar import, which M3 moves behind the workbench.

Review fixes, re-measured the same way on the fix head: main 1139.5 kB in 146 chunks (+2.8 kB), pop-out 1102.7 kB,
about dialog 456.3 kB. The increase is the status bar's Retry slot for an item whose code failed to load (`src/app/shell`
+2.0 kB) and the `gated` flags of 80 command stubs (spread over the registration files).

## 2026-11-12, contributions in the shell's registry (Debrief 1.2 M1, branch feat/debrief-m1-contributions)

M1 moves every Debrief contribution (commands and their keys, views, activity items, inspector sections, field
formatters) from Debrief's own `DEBRIEF_*` multi-provider tokens into the shell's one registry (`SHELL_CONTRIBUTIONS`
of `@decryp7/paddock-ui/shell`), and starts lazy registration: a `*.contributions.ts` file lists command stubs and the
commands' class loads when the window is idle or a command runs (`extensions/lazy-registration.ts`). Converted: the six
share command classes, search everything, the analysis commands and the Store pane's commands. Measured with
`npx ng build --stats-json`, then `paddock-conformance window-weight --app debrief --root .. <window>` (production build, Mac mini, same tree before
and after; base 38f735ce3).

| Window (static closure before first paint) | Before | After | Budget |
|---|---|---|---|
| Main | 1235.2 kB, 146 chunks | 1242.5 kB, 136 chunks | 1355 kB (unchanged) |
| Pop-out | 1173.5 kB, 147 chunks | 1154.4 kB, 128 chunks | reported |
| About dialog | 442.8 kB, 31 chunks | 442.8 kB, 31 chunks | 480 kB |

Where the main window's change comes from (bytes in output by package, after minus before): `@decryp7/paddock-ui`
+19.8 kB (the shell's module 18.8) and Angular Material +41.9 kB (its menu and ripple code: the shell's module imports
`@decryp7/paddock-ui`'s root, which imports `@angular/material/menu`, and esbuild now puts that module, already used by
lazy views, in a chunk the first paint loads); Debrief's own `extensions` +5.2 kB. Against that, the lazy registrations:
share −24.3 kB, analysis −11.8 kB, timeline −7.4 kB, Store pane −3.6 kB, search everything −1.1 kB, and the CDK −7.2 kB
(`@angular/cdk/dialog` is no longer reachable from the first paint: only the search everything launcher imported it).
Net +7.3 kB on the main window, −19.1 kB on a pop-out.

What M1's target needs that this branch does not do: the target in debrief-1-2-api.md §14.3 is at most 500 kB. With every
`provide*()` of `app.config.ts` lazy, the closure would lose about 376 kB of input bytes (measured on this build by
dropping each import of `app.config.ts` from the static graph); the rest is the window's own chrome in `app.ts` (dock
130 kB, title bar and menus, status bar, theme packs 27 kB, Angular core 222 kB). So 500 kB needs the dock and chrome
to load after the first paint as well (M3), and the shell's registry in a module that does not import
`@decryp7/paddock-ui`'s root (a shared change, about +60 kB today for every app that registers contributions without the
shell's frame).

## 2026-10-24, start-up timings (branch perf/startup)

Every start logs one structured `Startup timings` line (`app/src-tauri/src/startup_timings.rs`): milliseconds since
the process start for `windowCreated`, `setupDone`, `pageLoad`, `firstPaint` (the page's first contentful paint),
`windowReady` (ADR 0058), `workspaceLoaded` and `firstInteractive` (the first frame after the load), plus `setup`'s
steps slowest first (`Steps`). The `startup_timings` command returns the same. The nightly `build` run starts the
debug app five times after a first run (`scripts/ci/startup-bench.mjs`) and checks the medians against
`scripts/ci/startup-budgets.json` (macOS; Linux reports only until its numbers are recorded).

Debug app on the Mac mini, empty data folder, median of 15 everyday starts, before → after this branch (interleaved
runs, load average 9–13 from other builds, so ±30 ms):

| Mark | Before (ms) | After (ms) |
|---|---|---|
| windowCreated | 217 | 215 |
| setupDone | 282 | 264 |
| pageLoad | 530 | 524 |
| firstPaint | 636 | 610 |
| windowReady | 637 | 611 |
| workspaceLoaded | 648 | 619 |
| firstInteractive | 653 | 624 |

Steps that left the main thread: stored settings (11–250 ms under load: applying a plugin's section starts its
process) and the tray icon (9–13 ms, now after the first paint); the store worker starts after the first paint
(about 0.5 s of background work the first query no longer waits for); the AI start-up log line no longer scans every
process. What remains before the first paint is the Tauri builder (`before setup`, ~115 ms in a debug build), creating
the main window's webview (~100 ms) and WebKit starting its content process after `setup` (~260 ms between
`setupDone` and `pageLoad`, outside Debrief's code). The native menu bar is built twice per start (the standard menus,
then the UI's once the workspace loaded), was 3–4 times.

The 1.4 s the user's 1.0.2 log showed between the window and the AI line was not reproduced with an empty data
folder (30 ms here); it depends on that Mac's state (stored settings with plugin sections, an AI model loading). The
`Steps` field of the next start's line names the step.

## 2026-11-15, start-up bench over budget in CI: main against train 11, and the runner's launchd class (branch docs/debrief-startup-ab)

Trigger: debrief.yml run 8126 (train 11, 381e4758a), job 38999 (real-app smoke, runner d7-mac-mini-2): `setupDone` median
409 ms against the 400 ms budget. Per start 409, 366, 384, 420, 413; first start 238. `app state` 106-173 ms in the counted
starts, 77 in the first; `before setup` 123-153, 61 in the first. The same shape in run 8091 (job 38120, median 388,
`app state` 30-172) and run 8033 (job 37228, median 417, `app state` 30-94, `before setup` 195-238). Run 8126 listed no
artifacts through the API; the numbers are from the job log. No other macOS CI job ran on the host during the bench.

Heads read: origin/main 3a342cb42 (A), origin/train/2026-11-14-11 381e4758a (B). Debug `.app` of each, built as the
macOS smoke job builds it (`npx tauri build --debug --bundles app --config src-tauri/tauri.sidecars.conf.json`, own
worktree and build folder on vault-dev). Harness: `startup-bench.mjs`'s own `runOnce`, one throw-away data folder per
series (a first start, then five counted ones), A and B interleaved (ABBA), 6 blocks of each variant, 5 s between
series. Mac mini M4 Pro, 14 cores. 5-minute load before each block 3.6-5.6 (other agents held quiet); the 1-minute load
rises to 10-13 during the fresh-profile series from the bench's own starts. Data: invented, empty data folders only.

Counted starts (30 per row), median (min-max), ms:

| Context and variant | Build | `setupDone` | block medians | `app state` | `before setup` |
|---|---|---|---|---|---|
| terminal, back to back (the bench) | A | 238 (226-259) | 232-240 | 24 (22-25) | 102 (93-117) |
| terminal, back to back (the bench) | B | 237 (226-259) | 234-244 | 24 (22-25) | 102 (89-120) |
| terminal, 5 s between starts | A | 218 (210-233) | 213-222 | 24 (22-25) | 87 (81-108) |
| terminal, 5 s between starts | B | 216 (210-236) | 215-219 | 24 (22-25) | 86 (82-103) |
| terminal, fresh data folder each start | A | 277 (264-303) | 268-285 | 64 (61-87) | 100 (90-118) |
| terminal, fresh data folder each start | B | 280 (261-303) | 276-287 | 64 (60-75) | 104 (90-119) |
| launchd job, no `ProcessType` (as the runners) | A | 298 (229-333) | 282-314 | 90 (23-98) | 96 (87-130) |
| launchd job, no `ProcessType` (as the runners) | B | 288 (223-327) | 267-300 | 80 (23-98) | 96 (83-129) |
| launchd job, no `ProcessType`, + CI's `DYLD_LIBRARY_PATH` | A | 295 (229-336) | 277-300 | 84 (25-98) | 95 (81-126) |
| launchd job, `ProcessType` Interactive | A | 229 (220-279) | 226-251 | 24 (22-30) | 92 (84-132) |
| launchd job, `ProcessType` Interactive | B | 231 (218-273) | 224-261 | 25 (23-33) | 92 (82-127) |

The part of `app state` that moves, measured apart (`load_manifests`, debrief-plugin-host `builtins.rs`: it starts
`debrief-plugins --manifests` and polls `try_wait` with 20 ms sleeps); Python probe, 30 sleeps and 20 runs each, median (min-max), ms:

| Context | `sleep(20 ms)` takes | `--manifests`, blocking wait | `--manifests`, 20 ms poll |
|---|---|---|---|
| terminal | 23.3 (20.0-25.0) | 6.9 (6.0-14.9) | 23.1 (21.3-26.3) |
| launchd job, no `ProcessType` | 93.2 (20.1-95.0) | 22.5 (16.0-25.9) | 94.5 (48.5-98.8) |
| launchd job, `ProcessType` Interactive | 28.6 (20.3-30.0) | 6.9 (6.3-22.4) | 22.0 (21.3-31.6) |

Findings:

- **Train 11 is not the cause.** A and B agree within 2-10 ms in every context; block medians overlap.
- **State does not grow per start.** A reused data folder makes `app state` faster (24 ms) than a fresh one (64 ms: the
  first run's performance probe and saved suggestion); the bench's reuse is the everyday start it means to measure.
- **Cause of the `app state` growth in CI: the runner's launchd class.** The Gitea runners' LaunchAgents
  (`~/Library/LaunchAgents/net.decryptology.gitea-runner.*.plist`) set no `ProcessType`; `launchctl print` shows
  `spawn type = daemon (3)` for them, against `app (1)` for a terminal. launchd.plist(5): "If left unspecified, the system
  will apply light resource limits to the job, throttling its CPU usage and I/O bandwidth". Under it a 20 ms sleep takes
  about 93 ms, so the manifests poll takes about 95 ms instead of 22 and `app state` swings between 23 and 98 ms.
  Confirmed both ways in the same launchd setup: without `ProcessType` 80-90 ms median, with `Interactive` 24-25 ms; `setupDone` 288-298 against 229-231.
- `DYLD_LIBRARY_PATH` (set by `libduckdb-env.sh` in CI) changes nothing measurable.
- Back-to-back starts cost about 15-20 ms against 5 s apart (`before setup` 102 against 87: the previous start's
  teardown overlaps). Not a defect; it is part of the everyday start the budget was set on.
- **Not reproduced: the rest of CI's excess.** Locally the runner's class gives a median of about 290 ms; CI reads
  366-420, with `before setup` 123-238 and `app state` up to 173 ms (above the 98 ms local ceiling), and a first start
  faster than the counted ones. That part is not explained by these measurements (not measured inside a runner job).

Comparable practice: GitHub's runner installs its macOS LaunchAgent with `ProcessType` `Interactive`
(https://raw.githubusercontent.com/actions/runner/main/src/Misc/layoutbin/actions.runner.plist.template, read
2026-11-15). GitLab Runner also runs as a per-user LaunchAgent (https://gitlab.com/gitlab-org/gitlab-runner/-/raw/main/docs/install/osx.md, read 2026-11-15); its page
says nothing about `ProcessType`.

## 2026-11-15, plugin manifests waited for on exit, not polled (branch fix/debrief-manifests-wait)

Change: `load_manifests` (debrief-plugin-host `builtins.rs`) ran `debrief-plugins --manifests` and looked for its exit with
`try_wait` every 20 ms; it now runs it through `paddock_proc::run_bounded`, which returns on the exit and output events
(same 30 s bound, the tree ended by identity at the bound). Cause measured in the start-up A/B of branch
docs/debrief-startup-ab (76659505a): the poll costs about 16 ms in a terminal and about 70 ms under the runners' launchd class.

Debug `.app` of train 11 (381e4758a) against the same tree with the fix, built as the macOS smoke job builds it, each
benched once with `scripts/ci/startup-bench.mjs --runs 5 --os macos` from a terminal, before then after. Mac mini M4 Pro,
14 cores; 1-minute load 6.2-7.8 during both runs (other agents' builds). Empty, throw-away data folders only.

| Build | `setupDone` median (per start) | `app state` per counted start | `app state`, first start |
|---|---|---|---|
| before (poll) | 260 ms (259, 278, 255, 260, 285) | 23-24 ms | 71 ms |
| after (waited on exit) | 256 ms (254, 256, 257, 230, 270) | 8-10 ms | 60 ms |

`app state` drops by about 14 ms per start, as the A/B predicted for a terminal; the `setupDone` median moves less (4 ms)
because `before setup` varied by 109-147 ms across both series under this load. Under the launchd class without
`ProcessType` the poll's sleeps stretched to about 93 ms (A/B above), so the CI saving should be larger; not measured here.
Measured apart with the test fake (debrief-plugin-host's `debrief-plugin-host-fake --manifests`, 10 calls against 10 blocking
runs of the binary, interleaved, load about 40): before the fix the fastest call took 21.6 ms against 3.5 ms for the
binary's own run. This is a benchmark, not a test: the tests (`tests/it/manifests.rs`) cover the bound, the output cap,
a crash and malformed output. Over the 4 MiB cap the old code stopped reading, so the real plugins binary's next write
failed (EPIPE) and it exited 101 ("could not describe themselves"); now the cap ends the run at once with "the plugins
wrote more than 4 MiB".

## Query and import performance, DuckDB 1.5.6 against 2.0 (2026-10-28 and 29)

Every block says what it measured: machine (Apple M4 Pro, 14 cores, macOS), the load average when it ran (load over 10 is marked and
was not used for conclusions), the corpus (invented, same shape as the samples; never user logs), the command, and the build (release).
Reproduce with `/Volumes/d7sst7/dev-targets/duck2-bench` (`ab.sh`, `imem.sh`, `reads.sh`, `fmt/suite.py`); the decisions are in
ADR 0014's DuckDB 2.0 amendment.

### Real import pipeline, 1.5.6 against 2.0 (`ab.sh`)

Release CLI plus store worker, 16,847,461 events (2.42 GB: CLEF, log4net text, compressed), three interleaved pairs, load 33 to 65
(over 10: the speeds are lower bounds). Events per second 1.5.6 / 2.0: 707k / 685k, 687k / 738k, 855k / 991k. Worker CPU 91 to 94 s
against 79 to 81 s. Peak physical footprint 932 to 979 MB against 905 to 945 MB (both above the 768 MB budget; not new). End-of-import
footprint 319 to 344 MB against 452 to 536 MB (explained next).

### Memory after an import, and a bigger limit during it (`imem.sh`)

In-process import of 3,000,000 CLEF events (release, corpus cached, load 3 to 7), then 30 s idle, three runs per variant.

| Variant | Import | Peak footprint | DuckDB's own use right after | 30 s later | RSS 30 s later |
|---|---|---|---|---|---|
| A: shipped 192 MB limit | 4.2 to 5.3 s (570k to 717k events/s) | 756 to 816 MB | 10 to 12 MB | 172 to 176 MB | 1,092 to 1,133 MB |
| B: 512 MB during the import, 192 MB after | 4.2 to 4.3 s | 783 to 815 MB | 14 to 15 MB | 171 to 175 MB | 1,115 to 1,150 MB |
| C: 512 MB throughout | 4.1 to 4.3 s | 785 to 829 MB | 14 to 15 MB | 205 to 211 MB | 1,126 to 1,183 MB |
| D: 64 MB set after the import | 4.2 to 4.4 s | not sampled | 11 MB | 56 to 59 MB | 1,078 to 1,132 MB |
| E: 32 MB set after the import | 4.2 to 4.3 s | not sampled | 11 to 12 MB | 25 to 30 MB | 1,057 to 1,096 MB |

Explanation of the extra memory after an import: it is DuckDB's buffer pool. The import itself uses 10 to 15 MB of DuckDB memory (events go
to Parquet through arrow-rs, not through DuckDB); the background full-text index and catalogue builds then read the segments through DuckDB
and fill its pool up to `memory_limit` within 30 s (172 MB at the 192 MB limit, 205 to 211 MB at 512 MB). It is a cache bounded by the
limit, not a leak. A higher limit during the import gains nothing (A against B and C: same time, same peak). Setting a lower limit after
the import caps it (D, E): 115 to 145 MB less DuckDB memory; RSS moves little in this process because it also holds the allocator's
pages (RSS is not the right gauge; rule 26). Recommendation: do not raise the limit for imports; lower it to about 64 MB while the store
is idle after an import and restore 192 MB on the first query, if the idle budget needs the memory.

### Write stage against the number of writers (`layout_bakeoff`, 60 copies of the samples, 1.68M events, load 2.6 to 3.6)

| Writers | Events/s | Against one writer | Peak over baseline |
|---|---|---|---|
| 1 | 1.15M | 1.0x | 0 to 6 MB |
| 2 | 2.28M to 2.29M | 2.0x | 0 to 4 MB |
| 4 | 4.39M to 4.45M | 3.8x | 2 to 3 MB |
| 8 | 7.8M to 8.2M | 7.0x | 12 to 51 MB |
| 12 | 10.5M to 10.7M | 9.2x | 52 to 61 MB |
| Arrow appender into one native table | 737k to 745k | 0.64x | +175 to +470 MB |

Verdict: the write stage scales linearly with writers up to the core count (14 cores; the pipeline's real ceiling is parsing, 0.7 to
1.0M events/s in the pair table above, so writers beyond about the parse rate buy nothing). A single appender is one writer and tops out
at 0.74M events/s, below one Parquet writer. Appender with two writers was not measured (a native table has one appender per connection;
the test has no such variant).

### Query formats on the same 3M events (`fmt/suite.py`, load 3 to 5, 2 rounds of 7 repetitions, 192 MB limit, 4 threads)

p50 / p95 over the 14 repetitions of each query. File sizes: Parquet segments 165 MB; native table 1,681 MB (storage v2.0.0, 2.8 s to
create from the view) and 1,675 MB (v1.5.0, 4.0 s); Vortex 388 MB (13.4 s; `extra`, a MAP, is not supported and was written as JSON text).

| Query | Parquet + view | native v2.0.0 | native v1.5.0 | Vortex |
|---|---|---|---|---|
| count | 5 / 8 ms | 0 / 0 | 0 / 0 | 0 / 1 |
| level facet | 8 / 8 | 2 / 2 | 2 / 2 | 2 / 2 |
| minute x level | 18 / 19 | 7 / 9 | 7 / 7 | 7 / 8 |
| first page | 23 / 24 | 4 / 4 | 3 / 4 | 5 / 5 |
| extra facet | 119 / 120 | 59 / 64 | 57 / 62 | 87 / 98 |
| ILIKE | 40 / 41 | 45 / 46 | 43 / 44 | 23 / 23 |
| regex | 44 / 45 | 33 / 33 | 33 / 34 | 34 / 34 |
| by id | 2 / 3 | 0 / 1 | 0 / 1 | 1 / 1 |
| deep page | 77 / 80 | 57 / 58 | 56 / 57 | 57 / 58 |
| peak RSS | 125 to 132 MB | 294 to 326 MB | 302 to 304 MB | 898 to 930 MB |

The corpus is 20 shifted copies of the samples, which zstd compresses far better than DuckDB's native encodings would compress real logs,
so the 10x size gap is exaggerated; the direction is not. All runs are warm for the operating system's cache; "cold" here is only the
first run of a fresh process and is not separated. Native storage v2.0.0 (DICT_FSST) and v1.5.0 are the same in speed and size on this
data. Verdict on formats: a native table answers the scans 1.5 to 5x faster and uses 10x the disk and 2.3x the memory; at 3M events
every query is far under 0.5 s in all formats, so the Parquet default does not need to change on speed.

### Appender against the Parquet fan-out (answer to "is the fan-out needed?", from the write-stage and format blocks)

1. **Fan-out** (today): parse threads write segments in parallel; the write stage is never the limit (1.15M events/s per writer, 7 to 10M
   with 8 to 12); 165 MB per 3M events; catalogue of segments, compaction, deletion list and `union_by_name` are the code it costs.
2. **One Appender** into a native table: 0.74M events/s, so with 8 parse threads producing about 1M events/s it would be the bottleneck and
   needs a queue in front of it; peak +175 to +470 MB; 975 MB to 1.7 GB on disk for 1.7M to 3M events. It would delete the segment catalogue,
   compaction and `union_by_name`, but not the need for a deletion path or for the Tantivy index.
3. **Hybrid** (fan-out, then `INSERT INTO native SELECT * FROM view`): 2.8 s (v2.0.0) or 4.0 s (v1.5.0) for 3M events, about 1M events/s,
   doubling the disk and holding 1.2 GB of RSS while it runs.

Not measured, honestly: the real pipeline with the sink swapped (the importer's sink interface would need an Appender implementation; the
write-stage numbers above bound it), end-to-end time until search is ready for each, the compacted-Parquet, DuckLake, Quack, VARIANT and
scaling-with-size cells, and the cold-cache runs (they need a cache purge this account cannot run). They are listed in the ADR as open.

### Results blocks recorded after the fact (rule 48)

**Writer bench, first run (the 387k / 725k / 5.1M figures quoted in the ADR and reports).** Harness
`crates/debrief-store-duck/tests/it/layout_bakeoff.rs`; command
`DEBRIEF_BENCH_COPIES=20 DEBRIEF_THREADS=8 cargo test --release -p debrief-store-duck --test it layout_bakeoff:: -- --ignored --nocapture`;
corpus: 20 copies of the invented samples (about 0.56M events, 28k per copy); build: branch `debrief/duckdb-2` at 7b5653fdd plus the
progress relay later committed as 08cf9f036, DuckDB 2.0.0; machine: M4 Pro, 14 cores; load: not recorded (the machine was shared; the
later runs below were taken at load 2 to 4). Results: native table with one Arrow appender 387,515 events/s (peak +526 MB, 324.5 MB on
disk); one Parquet writer 725,432 events/s (peak +2 MB, 38.1 MB, 48 segments); eight writers 5,087,660 events/s (115 ms, peak +9 MB).
These are lower than the quiet runs of the writer table above for the appender (737k to 745k at load 2.6 to 3.6) and the one-writer
case (1.15M); the first run was taken under load, so treat the quiet figures as the reference.

**Quiet real import, 1.3 to 1.55 million events/s.** Not measured by this branch: it is the research note's figure
(`docs/research/2026-10-duckdb-2-and-large-data.md`, branch `docs/research-duckdb-2` c755e717d, measured at 355fd94ae with DuckDB 1.5.6):
56,152,132 events in 8.07 GB, the release CLI plus store worker (`debrief import`), 36 to 56 s, parse pool `min(cores - 1, 8)`, corpus from
`gen_large.py` scale 1.0 (invented), machine M4 Pro; load: not recorded beyond "quiet". This branch's own pair runs (load 33 to 65) reached
0.69M to 0.99M events/s on a 2.42 GB corpus and must not be read as the pipeline's speed. Re-measure on a quiet machine with
`ab.sh LABEL 156|200 large03` (scale 0.3) before quoting a number.

**More than one Appender (`DEBRIEF_APPENDERS=1,2,4`, 20 copies, load 2.1 to 2.8, three runs).** n appenders on n connections of one
database, each appending its share of the batches in its own transaction, one checkpoint at the end:

| Appenders | Events/s | Against one | Peak over baseline | On disk |
|---|---|---|---|---|
| 1 | 738k to 744k | 1.00x | +477 to +479 MB | 324.5 MB |
| 2 | 925k to 937k | 1.25x | +217 to +316 MB | 327.4 MB |
| 4 | 774k to 793k | 1.06x | +157 to +180 MB | 504 to 506 MB |

This settles the open conflict between "a second appender adds nothing" and "four in-process appenders gain 1.8x": in this harness a
second appender adds 25%, a fourth falls back to 1.06x and writes a 55% larger file (more, smaller row groups). Neither 1.0x nor 1.8x
holds as a rule; the gain is small, peaks at two writers and stays below one Parquet writer (1.15M events/s) on every count. The Quack
harness's 355k against 200k was not reproduced here (a different harness and corpus).

## Import of an 8 GB folder until search is ready (2026-10-29)

The question: how long from "import folder" until search works, for the typical case of a folder of 7+ GB of logs, and where
does the time go? Every block below gives the date, build, machine, load, corpus, command and numbers (rule 48).

- Machine: Apple M4 Pro, 14 cores, 64 GB, macOS; corpus on a Samsung T7 Shield (USB SSD, about 1 GB/s at best).
- Corpus: `large10`, 56,152,132 events in 8.07 GB, 618 files: 8 log4net text files of 587 MB, 6 CLEF files of 409 MB, 4 gzip
  files, 600 small Serilog text files. It comes from `gen_large.py` scale 1.0 (invented data, never user logs).
- Build: release. The harness `crates/debrief-store-duck/tests/import_ready.rs` is on branch `wip/debrief-duckdb2-prototypes`;
  the code measured is `debrief/duckdb-2` at 9e3bb4a7f. The harness runs the shipped `StoreOptions` in-process with the store
  worker's allocator and times, from the start: the import, the full-text index covering every segment, and the catalogue built.
- Command: `DEBRIEF_READY_CORPUS=…/large10 DEBRIEF_READY_STORE=<new folder> cargo test --release --test import_ready -- --nocapture`,
  through `/Volumes/d7sst7/dev-targets/duck2-bench/ready.sh`. Load is the 1-minute load at the start of each run; the run itself
  adds about 9.
- "Warm" means the corpus was read once just before (`cat > /dev/null`, 9.4 s for 7.2 GB from cold).

Blocks from 2026-10-31 on are newest first, above the 2026-10-29 baseline.

### 2026-10-31, ordering without the second sort (plan SR4, branch `debrief/1.2-wp3`)

- **Commit:** base 3310fa25b (window ordered by the key, then `ORDER BY pos`) → change: the SR4 commit (the ids sorted
  once in a subquery, numbered by `row_number() OVER ()`, `pos::insert_sql`).
- **Machine:** Mac mini M4 Pro, 14 cores, 64 GB, macOS 27.2; shared with other agents.
- **Load:** 1-minute load at the start of each run 4.8 to 9.5 (each run waited for < 10); the 5-minute load was 9 to 15.
- **Build:** the DuckDB 2.0.0 CLI (`v2.0.0 d54cbbe3df`, the version the store links), 4 threads like the store, the
  store's import memory (768 MB, `IMPORT_MEMORY_LIMIT`, which `Inner::reorder` gives the ordering), spilling to a
  temporary folder.
- **Corpus:** the catalog of a `large10` store (`gen_large.py` scale 1.0, invented; 56,152,132 events, 443 segments,
  2.81 GB) imported by `import_ready` with the base commit; each run works on a fresh copy of its `data.duckdb`.
- **Command:** `/Volumes/d7sst7/dev-targets/wp3-bench/pos.sh <store> 1 "A B C"` (`CHECK=1` adds the key-order check
  at 8 GB); A is the shipped statement, B the window without the second sort, C the change.
- **Runs:** one round of A, B and C, and one more of C with the check; rounds 2 and 3 were stopped by a pause for
  machine load (pending). Single runs, so differences under about 20% would be noise; this one is about 4x.
- **Numbers:**

  | Measure | A, base | B, window only | C, change | Budget | Verdict |
  |---|---|---|---|---|---|
  | Ordering, 56M events | 57.0 s | 49.9 s | 11.9 s; 17.7 s | at least 30% faster than A | pass (69 to 79% less) |
  | Rows with `pos <> rowid` | 0 | 0 | 0 | 0 | pass |
  | Positions out of key order (`lag` check) | not run (the check ran out of 768 MB) | not run | 0 | 0 | pass |

- **Memory measure:** none taken; DuckDB was held to 768 MB in every variant (the check alone ran at 8 GB).
- **Notes:** dropping only the second sort (B) saves about 12%; the window sort over one 56M-row partition is the
  cost, and one ordinary sort followed by a streaming row number avoids it. DuckDB documents that a window with an
  empty `OVER` clause keeps the order of its input (<https://duckdb.org/docs/2.0/sql/dialect/order_preservation.html>);
  the unit test `the_ordering_stores_positions_in_time_order_and_in_position_order` checks both orders on 1.5M
  shuffled rows at 4 threads and 64 MB (it fails when the subquery's order is wrong). In the same base import the
  store logged `import: pos 40.7 s` (load 9.9 to 13 during the run, the import itself 154.9 s); the in-import time
  with the change is pending, like rounds 2 and 3. Raw output: `/Volumes/d7sst7/dev-targets/wp3-bench/pos-runs.txt`.

### Baseline

| Run | Load at start | Import | Events/s | Index ready | Catalogue ready | Peak RSS (import / after) |
|---|---|---|---|---|---|---|
| cold | 9.7 | 47.6 s | 1.18M | 222.7 s | 444.6 s | 1,918 / 2,463 MB |
| cold, sampled with sample(1) | 9.7 | 54.6 s | 1.03M | 237.8 s | 433.1 s | 1,880 / 2,511 MB |
| warm | 5.2 | 39.7 s | 1.41M | 208.3 s | 376.4 s | 1,902 / 2,564 MB |
| warm | 9.96 | 46.1 s | 1.22M | 218.7 s | 386.3 s | 1,949 / 2,589 MB |

Store: 4.95 GB (segments 2.82 GB, Tantivy index 1.52 GB, `data.duckdb` 222 MB). Search is ready 5 to 10 times later than the import
ends, so the background builds are the long pole, not the import.

### Where the time goes (sample(1) call trees, self time; `sampcat.py`, `sampwho.py`)

Three windows of the sampled cold run: the import (1 to 47 s), index and catalogue (60 to 200 s), catalogue alone (240 to 420 s).

1. **Import, parse threads** (about 7.5 of 8 busy):
   - Regex 38%. 88% of that is `Regex::captures_at` in `LineParser::line`; the bounded backtracker resolves the groups.
   - Threads blocked in `read()` 19% (cold only).
   - memcpy 10%, other parsing 8%, zstd 6%, Parquet encoding 4%, Arrow batch building about 1%.

   Large files are already split into 64 MB chunks parsed with rayon work stealing, largest file first. Warm, the threads stay
   busy to the end. Cold, a 6 s near-idle stretch (16 to 22 s) is disk waits during the sequential newline pre-scans of the large
   files: each large file is read twice, the second time from the page cache.
2. **End of the import**: about 8 s at 3.5 cores is `pos::rebuild`, 20% of the warm import. Its plan is a window sort and then a
   second full `ORDER BY pos` sort. The sort keys, about 1.3 GB at 56M rows, exceed the 192 MB limit and spill.
3. **Index**: bound by Tantivy's 2 indexing threads (`WRITER_THREADS`, 64 MB heap), busy about 90%. The segment reader and the
   docs pool mostly wait. About 330k docs/s.
4. **Catalogue**: one thread, one source at a time.
   - Entity extraction 34%, DuckDB row fetch 26%, allocation 14%.
   - DuckDB also opens the segment files for every per-source query.
   - About 1 core for 3 to 6 minutes.
5. **No overlap**: the import holds the store's write lock for its whole length (`lib.rs`, `import_keeping`), so the index and
   the catalogue start only when it ends.

### Parse speed: capturing without a rest-of-line tail (microbenchmark)

`LineParser::line` spends 38% of the parse threads' time in `Regex::captures_at` (above). Almost every text format ends in a greedy
rest-of-line group, `(?P<message>.*)$`: the log4net-pattern regex and every output template. The `regex` crate resolves capture
groups with a bounded backtracker over the whole match, so that tail costs as much as the rest of the line.

For one line (no `\n`, no `\r`) the tail matches whatever its prefix matched. So the prefix alone decides every other group, in the
same leftmost-first order, and the tail group is the rest of the line. `debrief_core::text_format` detects the tail on the parsed
pattern and captures with the prefix; any other line, or pattern, uses the whole regex.

- Date and build: 2026-10-29, release, on `debrief/duckdb-2` at 092f59495.
- Machine: M4 Pro, single thread, at load 27 (a relative comparison inside one process; the absolute times are high).
- Corpus: the first 1,000,000 lines of `large10/web/WEB01/orders-web01.log` (invented, `gen_large.py`).
- Command: `rx-bench <file> 1000000` (`duck2-bench/rx`, on `wip/debrief-duckdb2-prototypes`).

| Capture | ns per line | MB/s | Lines matched |
|---|---|---|---|
| whole pattern, `captures` (shipped) | 915 to 925 | 123 to 124 | 909,102 |
| whole pattern, `is_match` only | 119 to 130 | 876 to 952 | 909,102 |
| prefix captures, tail = rest of line | 470 | 242 | 909,102 |

The split captures equal the whole pattern's on all 1M lines, the message lengths included. A one-pass DFA, which would be faster
still, does not build for this pattern ("not one-pass: conflicting transition"). Expected effect on a real import: about half of the
regex share, so roughly 15 to 20% less parse CPU on text logs. The end-to-end import has not been measured yet: the machine had no
quiet window.

### Index writer threads and heap: one round on a busy machine (2026-10-30)

- Build: release, `wip/debrief-duckdb2-prototypes` at 5bac7512c (`ready-w3`). That is index settings, words without counts,
  one UPDATE per step, the ordering fix and lowered threads at QoS utility, the same index code as `debrief/duckdb-2` at
  98afb89ee.
- Corpus: `large10`, warm.
- Command: `exp.sh e4` (`import_ready` with `DEBRIEF_READY_WAIT=index DEBRIEF_READY_INDEX=threads,total_heap_mb`).
- Load: the 1-minute and 5-minute load at the start, and the 1-minute load at the end. Runs that ended above 15 were run
  again; this is round 1 of 3, and rounds 2 and 3 were not run (the machine was busy).
- Index ready is counted from the start of the import; searches are p50 of 20, run right after the index was ready.
- Peak RSS is the resident set size of the harness process (`import_ready`, which runs the store in-process), sampled by
  the harness; it is not the physical footprint (rule 26) and not the store worker's.
- Every variant indexes words without counts; words with counts against without were not compared like-for-like, so
  no size difference is claimed.

| Threads x heap | Load start / end | Import | Index ready | Docs/s after import | Index | Segments | "timeout" p50 (3.7M hits) | Peak RSS (harness) |
|---|---|---|---|---|---|---|---|---|
| 2 x 32 MB (old default) | 9.9, 14.8 / 11.6 | 39.7 s | 225 s | 303k | 1,435 MB | 24 | 374 ms | 2,926 MB |
| 4 x 64 MB | 9.5, 12.0 / 11.2 | 42.1 s | 227 s | 304k | 1,440 MB | 27 | 204 ms | 2,694 MB |
| 4 x 128 MB | 9.8, 11.6 / 13.8 | 58.3 s | 237 s | 314k | 1,441 MB | 23 | 191 ms | 2,793 MB |
| 4 x 256 MB | 7.4, 7.3 / 6.7 | 54.4 s | 281 s | 248k | 1,422 MB | 19 | 198 ms | 2,871 MB |
| 6 x 64 MB | 9.9, 14.7 / 12.0 | 45.4 s | 252 s | 272k | 1,446 MB | 30 | 198 ms | 2,689 MB |
| 6 x 128 MB | 9.7, 10.7 / 13.8 | 51.9 s | 255 s | 276k | 1,439 MB | 36 | 188 ms | 2,710 MB |
| 6 x 256 MB | 9.1, 14.9 / 8.7 | 77.2 s | 327 s | 225k | 1,439 MB | 37 | 146 ms | 2,730 MB |
| 13 x 64 MB | 8.4, 14.7 / 11.4 | 42.3 s | 363 s | 175k | 1,466 MB | 54 | 132 ms | 2,729 MB |
| 13 x 128 MB | 9.3, 14.5 / 9.5 | 64.4 s | 535 s | 119k | 1,471 MB | 53 | 149 ms | 2,741 MB |
| 13 x 256 MB | 8.2, 11.3 / 9.2 | 58.4 s | 549 s | 115k | 1,456 MB | 52 | 137 ms | 2,811 MB |

What the round shows, single runs on a busy machine (the import times scatter from 40 to 77 s), so differences under
about 20% are noise:
- No variant indexes faster than about 315k documents/s (4 x 128 MB); 2 and 4 threads are equal within the noise.
- More threads are slower past 4: 13 threads take 1.6 to 2.4 times as long as 2 or 4.
- More threads also leave more index segments (52 to 54 with 13, 19 to 27 with 2 and 4), and common-word searches ran
  faster with more threads (13 threads 132 to 149 ms, 4 threads 191 to 204 ms, 2 threads 374 ms); why is not
  established.

So the writer threads are no longer the limit. The suspects, not profiled yet, are the pipeline in front of them: one
Parquet reader, a 4-thread docs pool, an in-order feeder, and a commit every 4 segments. Auto is capped at 4 until that is fixed (plan package SR1). An earlier
round with the writer at QoS `BACKGROUND` (efficiency cores only) was void and is not shown.

Pending, on a quiet machine: rounds 2 and 3 of this sweep, and the store worker's physical footprint (rule 26) for each
variant. Until then, these numbers support the Auto cap of 4 and nothing finer.

## Analysis memory on Linux, 2026-10-29

`analysis_memory` (1M events, release, paddock-ci:v2 under amd64 emulation on Apple silicon, DuckDB limit 64 MB): RSS before the
queries 273 MB; anomalies peak 377 MB (+104 MB), Moment +4 MB, compare +1 MB. In CI (run 7102) the RSS before was 224 MB and the
anomalies peak 330 MB. The absolute peak is reported, not asserted; compare used to run out of the 64 MB limit because both of
its statements were open at once.

## The store's waived suites under load, two at a time or all at once (2026-11-09)

Why: CI 7822 (macOS, three runner jobs on one Mac) stopped `differential::answers_like_the_workspace_with_{default,sample}_profile`
and `large_folder::progress_starts_at_once_and_the_found_count_grows` at their 180 s waiver; in CI on a6ec5b419 the same tests
took 95 to 114 s. The FTS merge wait on the same train was ruled out first: with main's `fts.rs` the three took the same
24 to 34 s locally (two runs) as with the train's.

Setup: Mac mini (14 cores), `cargo nextest run -p debrief-store-duck --profile ci`, `NEXTEST_TEST_THREADS=5` (one runner's
core share), ten busy-loop processes in their own process group beside it (stopped after each run), on a machine already
busy with other work (load average 55 before and after each run). Branch `fix/combined-ci-debrief`.

| run | slowest waived test | differential default / sample | analysis default / sample | crate total |
|---|---|---|---|---|
| `duck-heavy` (2 at a time), run 1 | 33.7 s (large folder) | 27.0 / 23.3 s | 19.3 / 17.9 s | 87.5 s |
| no group (all at once) | 47.7 s (large folder) | 32.9 / 28.0 s | 18.3 / 17.5 s | 77.1 s |
| `duck-heavy` (2 at a time), run 2 | 39.1 s (large folder) | 29.1 / 24.7 s | 17.9 / 16.7 s | 95.3 s |

Single runs on a loaded machine. The group takes 18 to 29% off the slowest test, and adds 10 to 18 s to the crate's
wall time (fewer of the heavy suites overlap). The 180 s limit is unchanged (ER-12).

## The store's slow tests made cheaper (2026-11-09)

Why: CI 7825 (macOS, `duck-heavy` group already in place, 8 test threads) stopped
`streaming_import::ids_positions_and_results_do_not_depend_on_workers_or_arrival_order` at 90 s, and the waived tests took
84 s (large folder), 142 s and 131 s (differential, default and sample profile) of their 180 s.

Where the time went, single runs on an idle-ish machine:
- streaming_import: each of its 8 runs imports into a new store, about 30 ms per file with one worker (60 small files); the
  big file's size did not matter (5,000 lines instead of 30,000: same open time).
- differential (default profile, 12.6 s): import of both stores 1.7 s; timelines 5.5 s (the reference Workspace answers a
  smart-search timeline in about 0.75 s, and every query ran at 10 and 400 buckets); facets 2.0 s (13 queries x 7 fields);
  pages 1.8 s; operators 1.1 s.
- large_folder: 3,000 small files and 3 x 200,000-line logs, 16.6 s of import.
- Every test store took the app's thread budgets (up to 8 parse workers, 4 DuckDB threads, 4 index writer threads), so a
  few stores at once oversubscribed a shared runner.

What changed (branch `fix/debrief-duck-macos-cost`): test stores take two parse workers, two DuckDB threads and one index
writer thread (`tests/common::test_options`); streaming_import uses 24 small files, 6 worker/jitter runs instead of 8, and
now compares every event (it compared the first 2,000); differential covers queries x bucket counts and queries x facet
fields pairwise instead of as the full cross product; large_folder defaults to 500 files and 3 x 20,000-line logs (ten
parser chunks each). No limit raised, no group added.

Setup: Mac mini (14 cores), `cargo nextest run -p debrief-store-duck --profile ci`, `NEXTEST_TEST_THREADS=8` (CI 7825's
value), `duck-heavy` group in place, ten busy-loop processes in their own process group beside it (stopped after each run),
on a machine also busy with other work (load averages in the table).

| run (load before) | streaming_import | differential default / sample | large_folder | analysis default / sample | crate |
|---|---|---|---|---|---|
| before 1 (9) | 14.8 s | 27.7 / 23.1 s | 62.9 s | 21.0 / 19.7 s | 117.3 s |
| before 2 (57) | 16.0 s | 32.4 / 27.2 s | 45.9 s | 26.6 / 25.8 s | 111.3 s |
| after 1 (23) | 7.2 s | 21.6 / 18.2 s | 6.0 s | 22.7 / 22.1 s | 56.4 s |
| after 2 (29) | 7.7 s | 22.5 / 20.5 s | 6.1 s | 22.3 / 19.8 s | 56.2 s |

Single runs on a loaded machine. streaming_import about halves, large_folder drops by a factor of 8 to 10, the crate by
half. The differential tests drop by about a quarter only: what is left is the import of the samples into both stores and
the reference Workspace's smart-search answers (pages, timelines, facets of the two smart-search queries), which this change
does not touch. Six repeated runs of the changed tests (profile ci, no extra load) passed in 15.3 to 16.3 s.

After review (same day, same setup): the shipped thread counts are compared again
(`answers_like_the_workspace_on_a_file_of_several_products` runs at `StoreOptions::default()`; the nightly sets
`DEBRIEF_TEST_APP_BUDGETS=1`, which gives every test store the app's options; a new search test checks that the index at the
app's counts merges 12 commits into fewer segments and keeps every document), the coarse timelines also run with the two
time windows, all facet fields also with the text search, and large_folder left the 180 s waiver (and so the `duck-heavy`
group). One run:

| run (load before) | streaming_import | differential default / sample / several products | large_folder | index merge (new) | analysis default / sample | crate |
|---|---|---|---|---|---|---|
| after review (33) | 7.6 s | 27.5 / 24.3 / 5.4 s | 12.4 s | 9.3 s | 27.1 / 24.7 s | 61.6 s |

The differential tests gave back most of the first change's gain with the restored combinations, at a higher load than
the "after" runs above; large_folder now runs beside everything else instead of in the group. The whole crate also passes
with `DEBRIEF_TEST_APP_BUDGETS=1` (47.5 s without extra load).


## Store worker exit: crashes over runs of its stop (2026-11-10, ADR 0076 exit-phase amendment, WP-X0)

Rule 48 block. The store worker crashed in DuckDB at exit (21 crash reports on the development Mac, 2026-11-05 to 2026-11-10).
Two causes were candidates (ER-28): (a) a native thread of the worker still inside DuckDB while C++ destroys its statics,
(b) two threads in `exit` at once (the lifeline thread's `std::process::exit` and `main` returning). Each run starts a real
worker (`debrief-store-worker`), imports the samples (the repository's invented samples), and stops it the way Debrief does
(`StoreWorker::shutdown`, which closes the connection and then stdin) the moment the import is over, while the indexer and
the names catalogue work. How the worker ended is read with `waitid` (`WNOWAIT`). The harness is
`crates/debrief-store-worker/tests/it/exit_measure.rs` (`DEBRIEF_EXIT_RUNS`, `_PAR`, `_BUSY`, `_COPIES`, `_ARM`;
`cargo test -p debrief-store-worker --test it measure_the_workers_exit -- --ignored --nocapture`).

Setup: Mac mini (14 cores, macOS, Darwin 27.2), debug build, libduckdb 2.0.0, two runs at once (`DEBRIEF_EXIT_PAR=2`), on a
machine also busy with other agents (5-minute load 16 to 25 during the runs; `DEBRIEF_EXIT_BUSY` busy threads where noted).
"Crashed" is any signal but SIGKILL or a non-zero exit status; `parent_killed` (SIGKILL by the parent after its grace) was 0
in every run. Every run's line is `EXIT-MEASURE arm=... ended=...`; SIGSEGV (11) was the only crash seen.

The natural runs never crashed, so the per-run rate `p` is not measurable that way, and the arms need a hook that holds a
thread inside DuckDB when `main` returns: **the hook** (a temporary edit of the catalogue thread, never committed) keeps it
running `SELECT i FROM range(1)` (a statement that fails in the binder, which formats an error with identifiers: the
keyword-table path of 17 of the 21 reports) in a loop, outside the exit handler's count, until its stop flag is set. Every
arm below `H2` has it.

| arm | what runs | runs | crashed (SIGSEGV) |
|---|---|---|---|
| 0 natural (no fix, no hook) | the code before this change | 12 + 20 (8 copies) | 0 of 32 |
| 0 long statement (no fix; a 30-billion-row aggregate, interrupted at exit) | the code before this change | 75 | 0 of 75 |
| **0 H2** (no fix, hook) | the code before this change | 100 | **12 of 100** (p about 0.12; a first 20 gave 2) |
| **1 H2**: one exit route only | the lifeline closes the peer; `main` is the only exit; the catalogue is **not** joined | 100 | **22 of 100** |
| **2 H2**: the join only | the join runs in `main`, **both** exits kept (the lifeline still calls `exit`) | 100 | **100 of 100** |
| **fix H2** | both fixes (one exit route, the bounded join), hook | 200 (`BUSY=2`) | **0 of 200** |
| fix natural | both fixes, no hook | 100 (2 copies, `BUSY=2`) | 0 of 100 |

Review corrections (same day). The hook is now the `exit-hold` feature of `debrief-store-duck` (`DEBRIEF_EXIT_HOLD`), enabled
by the worker's dev-dependency, with a test (`the_worker_stops_its_store_threads_before_it_exits`) that fails when `run()`
does not stop the store threads. Arm 2 as first run (the row above, 100 of 100) **deviates from WP-X0's spec**: the lifeline
still exited at once, before the join. As specified (the join in `main`, the lifeline's `exit` only after the join, so both
`exit`s still run with nothing native alive) it was run again:

| arm | what runs | runs | crashed |
|---|---|---|---|
| **2 H2 as specified** | the join, both exits kept, the lifeline exits only after the join | 100 | **0 of 100** |
| fix H2 (the committed code, hook as the feature) | both fixes | 100 | 0 of 100 (2 `unknown`) |

Reading: arm 1 crashes without any second exit route, so (a), a live native thread during static destruction, is a cause on
its own. Arm 2 as specified does not crash, so a second `exit` alone, with nothing native alive, was not seen to crash:
(b) amplifies (a) (arm 2 as first run, where the second `exit` ran before the join: 100 of 100) but is not shown to be a cause
without it; the 0 of 100 bounds it only loosely (95% upper bound about 3%).

**The D-E4 gate for instance 5 is NOT met yet.** The gate is the rate of crash reports against today's rate (21 reports in six
days, about 3.5 a day). What was measured: the natural arm 0 was 0 of 107 runs, so the natural per-run rate `p` is
unmeasured and below about 0.028 (95%); and 0 of 100 after the fix says nothing when 0 of 107 was also the result before
it. The hooked rate (`p` about 0.12 with a thread held in DuckDB) proves the mechanism and the fix against that mechanism, not
the field rate. To close it: a field soak on the development Mac, about 1 to 2 days of normal use with 0 crash reports of
`debrief-store-worker` (against about 3.5 a day, 0 in 2 days is a 95% bound under one third of the old rate), or a natural
harness that reproduces the old rate (longer-lived workers with big stores) and then runs 3/p after the fix.

Not measured: the natural per-run rate (the 21 reports came from long-lived workers with big stores; the harness stops a worker
seconds after an import of a few MB), the hook's catalogue loop is a model of the thread the crash reports show, not the
catalogue's own statements; Linux and Windows (a native arm64 Linux run of the new tests: see the commit's report).

## The catalogue's tail commit, per-name statements against one set-based merge (2026-11-11)

Live follow adds the names of appended lines to a catalogued source (`catalogue::commit_tail`, branch
`fix/debrief-live-follow-catalogue`). It runs under the store's write lock, so what it costs per name is what an import
waits for. Measured by the store's own test `a_tail_commit_of_many_names_is_timed` (an in-memory store, one source, names
that are executables with about 25 trigrams each; Mac mini, debug build, load about 5, single runs; the same test, the
same machine, before and after the change).

| names | per-name UPDATE, then INSERT of the name and each trigram | staging table, one UPDATE, appenders |
|---|---|---|
| 1,000 new | 3,530 ms | 32 ms |
| 1,000 seen again (counts added) | 669 ms | 10 ms |
| 10,000 new | 32,992 ms | 213 ms |
| 10,000 seen again | 7,689 ms | 25 ms |

The first version (a statement per name and per trigram) took over half a minute for 10,000 names, so the merge is now one
UPDATE ... FROM over a staging table, a read of the names the source did not have, and appenders for the new rows and their
trigrams. What is left of the 213 ms is the 250,000 trigram rows of 10,000 new names (a tail of text lines brings a few
dozen names, not thousands). Cost per tail read: the events appended since the last read (read once, with their ids), plus
a pass over the source's catalogue rows for the update join; never the source's other events.

## The wait phase logs on a store call (2026-11-12, `debrief_core::wait_log`)

Every store call now opens a few watches (`DuckStore::conn()`: one for the borrow of the connection, more only when a lock is
contended), so the cost of one watch and its effect on a call were measured, before (`origin/main`, b519fd27a) and after
(branch `fix/debrief-store-phase-logs`, with the review fixes: a registry in 16 shards, no allocation for a static label, a
`Thread` handle in place of a name, a watchdog that sleeps with no timeout while nothing is open). The test is
`what_the_wait_logs_cost_a_store_call` in `tests/bench_waits.rs` of `debrief-store-duck` (`DEBRIEF_BENCH_WAITS=1000`, the
samples store of about 28k events, `--release`, Mac mini). Load was 10 to 21 (other agents were building; the target of
under 12 held only for the first pair), so the noise is as large as any effect. Two runs each, alternating, per-call averages:

| per call | before, run 1 | before, run 2 | after, run 1 | after, run 2 |
|---|---|---|---|---|
| `summary()`, 1 thread | 7,577 us | 6,612 us | 6,258 us | 6,281 us |
| `summary()`, 8 threads | 2,022 us | 1,899 us | 1,609 us | 1,722 us |
| `page(500)`, 1 thread | 15,706 us | 15,492 us | 14,887 us | 15,203 us |
| `page(500)`, 8 threads | 3,559 us | 2,992 us | 2,982 us | 3,082 us |

One watch alone (open, drop, a static label): 176 to 184 ns on one thread, 214 to 226 ns per watch with eight threads at once.
A call is 1,600 to 15,000 us here, so three watches (under 1 us) are under the noise: no slower call was measured, and the
"after" numbers are not faster for any reason of ours. The `format!` labels of `sync::blocking` (about 350 ns more, per shell
request, next to a thread-pool hand-off) are not on the store's hot path. An earlier debug-build run (one run each) showed the
same: within the noise.

## Start-up benchmark on a busy host (2026-11-16 and 17, `feat/bench-busy-host`)

Run 8175 reported "NOT MEASURED: 1 of 5 starts ran with host load <= 12 (14 discarded in 15 attempts, peak 1-minute load 49.4)" and
the job went red. The user's rule (2026-11-17): always take the start-up benchmark and record the host load and CPU idle with it,
never refuse to measure because the host is busy, fail only on a real regression. `scripts/ci/startup-bench.mjs` with the shared
`scripts/bench/busy-host.mjs` now fails on the tree CPU time over its threshold or a wall mark over a ceiling that only a broken start
reaches; everything else is a note with the numbers, on a train and on a tag alike. NOT MEASURED is only "the app gave no timings".
Mechanism: [benchmarks.md](../../../docs/benchmarks.md#timing-benchmarks-on-a-busy-host).

### 2026-11-16, start-up on an idle, a stressed and an overloaded Mac mini (3585bcab1)

- **Commit:** 3585bcab1 (the app is unchanged by this branch; only the benchmark script, its shared module and the budgets differ)
- **Machine:** Mac mini M4 Pro, 14 cores, 64 GB, macOS 27.2; the shared CI host, so other agents were building the whole time
- **Load:** the "unstressed" rows are not a quiet machine: host CPU idle before a start was 0 to 65% (median 35%). The stress rows
  had 0 to 1% idle. The "overloaded" rows were taken on 2026-11-17 while other agents' builds and tests ran: 1-minute load 97 to 177,
  CPU idle 0% for every start.
- **Build:** debug `.app` from `npx tauri build --debug --bundles app --config src-tauri/tauri.sidecars.conf.json`
  (`DEBRIEF_CARGO_PROFILE=debug`), libduckdb 2.0.0
- **Corpus:** none (the first run is a fresh data folder, not counted; the others are the everyday start)
- **Command:** `node scripts/ci/startup-bench.mjs <Debrief.app> --runs 5 --report-only --budgets <file that records only>` once per
  invocation; stress by `yes > /dev/null &` loops (14, 28, and 84 together with 4 `dd if=/dev/zero bs=1m count=1500` loops), started
  5 s before the first invocation and killed after the last, deliberately and for a few minutes only
- **Runs:** 38 invocations of 5 starts (190 starts): 6 unstressed, 6 with 14 `yes`, 4 with 28 `yes`, 3 with 84 `yes` + 4 `dd`, 3
  overloaded (no stress of ours), and 16 on 2026-11-17 at a moderate to light real load (8 at load 40 to 50, 8 at load 20 to 25) for the quiet limit. The baseline and
  3 sd table below uses the first 22; the quiet limit uses all 38. Reported: the median of each invocation's 5 starts, then the median and standard deviation of those 22
- **Numbers:**

  | Measure | Min | Baseline (median of 22) | Max | Std dev | Used for |
  |---|---|---|---|---|---|
  | Tree CPU at firstInteractive (user + sys, ms) | 470 | 515 | 700 | 49.1 | fail over 875 (below) |
  | windowCreated (ms) | 189 | 208 | 442 | 58.1 | note over 382; fail over 1040 (5 x) |
  | setupDone (ms) | 228 | 245 | 558 | 77.6 | note over 478; fail over 1225 |
  | pageLoad (ms) | 434 | 489 | 790 | 90.4 | note over 760; fail over 2445 |
  | firstPaint (ms) | 547 | 600 | 1059 | 139.8 | note over 1019; fail over 3000 |
  | windowReady (ms) | 548 | 601 | 1063 | 144.0 | note over 1033; fail over 3005 |
  | workspaceLoaded (ms) | 558 | 612 | 1070 | 145.3 | note over 1048; fail over 3060 |
  | firstInteractive (ms) | 565 | 620 | 1077 | 144.7 | note over 1054; fail over 3100 |

  By condition, median of the invocation medians (min to max), CPU and firstInteractive:

  | Condition | Tree CPU (ms) | firstInteractive (ms) | Reference workload (ms) |
  |---|---|---|---|
  | unstressed (6) | 525 (500 to 540) | 622 (597 to 637) | 125 (123 to 130) |
  | 14 `yes` (6) | 515 (500 to 540) | 614 (565 to 637) | 273 (193 to 359) |
  | 28 `yes` (4) | 495 (490 to 520) | 617 (583 to 635) | 323 (275 to 438) |
  | 84 `yes` + 4 `dd` (3) | 480 (470 to 490) | 585 (567 to 618) | 635 (529 to 684) |
  | overloaded, load 97 to 177, 0% idle (3) | 630 (540 to 700) | 972 (about 880 to 1100) | 620 and up (about 5 times) |

- **Thresholds and why (ER-12):**
  - CPU on a busy host fails over **875 ms** (`baselineMs` 515 + `noiseMs` 360): 1.25 times the worst invocation median measured
    (700 ms, load 150). Under `yes` and `dd` loops the CPU did not move (470 to 540 ms); under real build load (many processes,
    memory and cache contention) it rose by up to 40% (530 to 720 ms per start), and at a moderate real load (load 40 to 50, CPU
    idle about 5 to 15%) it was 550 to 640 ms. A tight threshold applied always (baseline + 3 sd of the calm conditions, 561 ms)
    failed the first overloaded run (650 ms), which is a busy host and not a regression.
  - CPU on a quiet host (user, 2026-11-17, "tighter when quiet") fails over **600 ms** (`cpu.quiet`: baseline 500 + 20%). It
    applies when the **median** of the host CPU idle readings around the starts (before and after each start, `iostat`) is **30%
    or more**; else the busy-host limit applies, and a CPU between 600 and 875 ms is a note naming both limits and the idle seen.
    Baseline 500 ms is the median of the 9 of 38 invocations whose median idle was 30% or more (they ranged 480 to 530 ms; 16 more
    invocations were taken on 2026-11-17 for this). The cutoff is 30%, not the 50% first proposed: no invocation of 38 had a median
    idle of 50% or more (best 49%), because other agents work on the host all day and the start itself uses about a core, so 50
    would never apply; 40 leaves 4 invocations (CPU 480 to 530), 30 leaves 9, and every invocation whose CPU was above 540 ms had a
    median idle under 30%. The median, not the lowest reading, decides, so one dip while the app starts does not turn a quiet host
    busy. If the idle was not read, the busy limit applies.
  - A wall mark fails only over **5 times its baseline** (`wallCeilingFactor`). The verdict judges the median of the starts, so
    5 is compared with the worst invocation median: 2.28 times its baseline (setupDone, overloaded; 1.74 for firstInteractive),
    so the ceiling is about 2.2 times that; the worst single start was 2.52 times. A broken start is far above it (the app waits
    10 s for a first paint, 16 times the firstInteractive baseline). A first try of 3 times was only 1.3 times the worst invocation
    median. Over baseline + 3 sd (the "noise threshold") but under the ceiling is a note.
  - The spread of the middle half of one invocation's five CPU times, `(P75 - P25) / median`, was at most 10.2% (2 to 6%
    unstressed). It is a note, never a failure.
- **The reference workload:** a single-threaded integer loop of 25 M iterations (`referenceWork`), timed 5 times before and 5 times
  after the starts: 121 to 125 ms at best on this host. The ratio of start-up to it is a note (5.0 idle, 1.7 under 28 `yes`, 1.6
  overloaded). It is not used to scale the wall time: under 14 to 84 CPU-bound loops it ran 2.2 to 5.2 times slower while the app's
  start moved by under 5%, so scaling would have put a 620 ms start at 120 to 280 ms and hidden a regression of two times. Its
  `(max - min) / median` spread was 3 to 162% unstressed and 68 to 180% under stress, so it cannot say "the host is too busy" either.
- **Notes:** the CPU time is that of the app and its sidecars, read with `ps -axo pid=,ppid=,cputime=` (10 ms resolution) when
  the "Startup timings" line arrives. The WebKit web-content process is not the app's child on macOS, so its CPU is not in the
  number. One start in 110 had a CPU of 1050 ms (28 `yes`); the median of five ignores it. The host CPU idle is read with
  `iostat -n 0 -c 2 -w 1` (1 s; `top -l 2` took 10 s on a host at load 70) and the load from `os.loadavg()`, both printed with every
  start and written to the JSON and the step summary. The earlier wall budgets (2026-10-24: 215/264/524/610/611/619/624 ms plus 50%)
  agree with the unstressed baselines (206/244/486/599/600/611/618). The stress was `yes` and `dd` only, plus whatever the other
  agents ran; a different neighbour (memory pressure) is covered only by the overloaded runs. Raw per-invocation JSON:
  `/Volumes/vault-dev/dev-targets/scratch/implementer-bench-busy/m-*.json` (scratch, not kept). A check run with the first
  (3 x, 561 ms) thresholds: unstressed and 28 `yes`, `PASS` (CPU 510 and 490 ms); overloaded, `FAIL` on CPU 650 ms, the reason for the
  thresholds above.

## The dock follows its container in the same frame (2026-11-17, `DockLayout.followContainer`)

The resize observer of `DockLayout.watchResize` now lays dockview out at the container's size at once (`api.layout(width, height)` when the two differ) instead of
waiting for dockview's own observer, which drew the old size for three frames (49 ms) after the Explorer closed. The cost was measured before
(`fix/sweep-e2e-failures`, 944f4a7e5) and after (`fix/debrief-dock-same-frame`), Chromium, Playwright 1.64, the e2e production build with the pinned clock, the
mock backend, 1440x900 start, an idle machine (CPU idle 33 to 49 % on two readings before each batch). The probe is a throw-away spec (not kept): 40 calls of
`page.setViewportSize` alternating 1000 and 1440 px wide, each followed by waiting for `[data-dock-planned]`; Chrome DevTools `Performance.getMetrics` taken before
and after the loop (differences); a `requestAnimationFrame` sampler of `stage.width - dock grid width` over the run, where the resting offset is 28 px (the
auto-hide bar) and a "lagged frame" is a sampled frame with another offset. Three runs each, one worker:

| per run of 40 resizes | before, runs 1 to 3 | after, runs 1 to 3 |
|---|---|---|
| script time (`ScriptDuration`) | 0.265, 0.457, 0.251 s | 0.303, 0.495, 0.344 s |
| layout time (`LayoutDuration`) | 0.070, 0.140, 0.072 s | 0.075, 0.124, 0.078 s |
| style recalculation | 0.089, 0.180, 0.088 s | 0.092, 0.150, 0.100 s |
| layouts (`LayoutCount`) | 248, 396, 262 | 277, 350, 270 |
| frames sampled | 315, 484, 310 | 352, 411, 336 |
| lagged frames (dock not as wide as its stage) | 33, 52, 33 | 24, 18, 16 |
| wall time of the loop | 5.0, 7.8, 5.0 s | 5.6, 6.6, 5.4 s |

The runs were not alternated (three before, then three after) and n is 3 per side, so no cost difference is claimed: the script-time medians are 0.265 s
(range 0.251 to 0.457) before and 0.344 s (range 0.303 to 0.495) after, about +2 ms per resize, and the ranges overlap; layout and style times and the number of
layouts per resize (6 to 7) look the same. A resize that is slower by more than about 5 ms was not seen, and a smaller one cannot be excluded with n = 3. The lagged-frame
result below does not depend on that. What changed is
the lagged frames, from 0.8 to 1.3 per resize to 0.4 to 0.5: the three frames the dock drew at the old width after the Explorer closed are gone; the lag
that remains (the dock's own first plan changing group sizes) is not width lag of the container.

## What a round of live follow costs (2027-01-02, roadmap 2047)

A live session looks for alerts after each refresh, and while it waits for a silence a round comes every 0.6 seconds. Measured once on the
Linux CI machine (run 15672, a test build without optimisation, DuckDB itself optimised), with a throw-away test on commit 1d7d52e480:
50 logs of 2,000 events each in one DuckDB store, the default profile and the default options, each round right after the one before.

| 15 rounds each | reading what is new (`append_tail`), median / most | looking for alerts (`after_refresh`), median / most |
|---|---|---|
| a line was written to each of the 50 logs | 781 / 1,116 ms | 1,311 / 1,933 ms |
| nothing new, a silence is waited for | 7 / 18 ms | 18 / 26 ms |

Reading: waiting costs about 25 ms in 600, also over hours. With many logs written at once a round is long. By reading the code, and not
measured apart, most of it is one question for each log that was written to (`look_at_endings`: who ended?), and the option `detectEveryMs`
says how often that is asked at most. An optimised build was not measured.
