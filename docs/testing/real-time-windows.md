# Real-time windows in tests (clock sweep, 2026-12-13)

Why: `paddock-ipc` `endings::log::tests::a_writer_that_never_goes_quiet_ends_the_wait_at_the_guard_not_never` failed once under load because a
real writer thread had to be scheduled inside a real 50 ms window (fixed on `fix/ipc-endings-guard-flake`: the loop takes its clock). This note is the sweep
of `crates/`, `tools/` and `apps/*/` for the same class: **a test whose verdict depends on how a loaded machine schedules a thread or process against a
real-time window** (user decisions 358 and 363: time only through the clock port; 392: measured hang detectors; ER-12).

## What was looked at

- **CI history.** `./dev ci triage <run> --no-history` over the 59 failed runs the Gitea API listed on 2026-12-13 (runs 9926 to 10237). The failing Rust tests there are not
  window tests: paddock-dev's unreadable-file and environment tests on other OS legs (`check_c24`, `check_c79`, `pre_push::tree_*`), `paddock-setup` on Windows.
  The browser specs that failed (`data.spec.ts` theme switch, the chart kit) are the WebKit and production-serve work of decisions 366 and 389. The one window
  test that failed under load is the `paddock-ipc` one above (push gate, load about 40). So **no other test has a recorded failure of this class**.
- **C30** (`conformance/c30-allow.json`, 176 entries, a gate for new findings): 16 warnings and 7 stale entries at the start. The 7 stale entries are removed
  (the list only shrinks, ER-46). The warnings are classed below.
- **A scan** of every `#[test]` / `#[tokio::test]` in `crates/`, `tools/`, `apps/` that has a thread or process spawn, a literal under 1 s (`from_millis(n < 1000)`)
  and a wait (`sleep`, `recv_timeout`, `wait_timeout`, `elapsed()` ...), and no `ManualClock`: 80 functions. 5 of them, and the C30 sites, were read in full and are classed below; the
  other 75 are listed at the end as **not reviewed**, by name. Reading them all was not done: it needs an area owner per app.

## Classes

1. **Real window decides the verdict (a flake that load can cause): converted.**
   - `paddock-ipc` `endings::log` quiet window: a scripted clock (`Settle`), done on `fix/ipc-endings-guard-flake`.
   - `debrief` `config_store.rs` `Debounced` test: the burst of five `schedule` calls ran on a real 50 ms delay, so a test thread descheduled for 50 ms between
     two calls let the timer write an older snapshot (`[1, 5]`, not `[5]`). The burst now runs on a one-hour delay, so only the flush writes; the timer path is a
     second writer with one snapshot and a wait on the write itself.
2. **A stopwatch asserted something the test already proved: assertion removed.**
   - `paddock-dev` `disk::self_clean` `the_start_never_waits_for_the_clean`: `start_detached` returned in under 2 s; the child, a 20 s sleep, still running is the proof.
   - `paddock-dev` `prerequisites` `the_lock_is_exclusive_bounded_and_released_on_drop`: the 5 s bound; the error returned while the holder holds is the proof.
   - `paddock-testkit-start` `reap` `wait_ends_at_its_bound_while_a_child_runs_...`: `Waited::Bound` is the proof.
3. **A read limit near the product's own gaps: made a hang guard.**
   - `paddock-testkit` `broken_server` drip test: the read limit was 500 ms against 40 ms gaps; now 10 s. The lower bound (the three bytes took their gaps) stays: a slow
     machine cannot break a lower bound.
4. **A true hang guard without its comment: comment added** (`// conformance: hang-guard`): `paddock-jobs` `single_flight` (60 s), `tools/throttle` `filelock` (two 10 s bounds
   on a command that would wait for ever).
5. **Left as they are, with the reason.**
   - Wall-clock arithmetic on a time the test itself set, with no waiting: `paddock-env` `clock.rs`, `paddock-dev` `ci_dev_tool_store`, `heavy_tool`, `tool_cache` (the file
     time is set to now minus a day, the renewed time is compared). Not scheduling dependent; C30 still warns, the allow list may not grow.
   - **Negative windows** (the test sleeps and asserts that something did *not* happen): `paddock-testkit` `stand_in.rs` (5 sleeps, 150 to 300 ms), and the
     `recv_timeout(..).is_err()` ones in `debrief` `after_first_paint.rs`, `dyno-agent` `jobs.rs`, `dyno-bench` `emit.rs`, `pitcrew`
     `notify-channels`. A loaded machine makes them pass more easily, never fail, so they do not flake; they can hide a bug (a false green). No scripted clock helps without
     a positive signal that the other side reached its wait; they stay unless their code gets a clock port.
   - **Product timeouts held by a gate** (the test gives the product a 1 ms deadline and holds the other side at a gate, so the order does not depend on timing):
     `paddock-ipc` `basics.rs`, `peer.rs`, `endpoint/unix.rs`. Read and fine.

## The 75 functions the scan flagged, sorted (2026-12-13)

Three read-only reviewers read all 75; the test-only conversions are on `chore/clock-sweep`. Paths are under `apps/` or `crates/`; a test name is given once.

### Converted: the verdict now rests on an event, a gate or a scripted clock (36)

- **Spotter:** `long_operations` `a_single_check_shows_the_growing_count...`, `folder.rs` `the_settle_wait_is_labelled...` and `a_file_that_is_still_being_copied...` (the Job sink cancels or appends on the first Settling report), `install_progress` `cancel_while_the_server_does_not_answer...` (a Notify when the request head arrives).
- **crates:** `paddock-download` `transport_failures_are_classified` (a never-answering delay; the connection is read to its end), `paddock-mcp` `loopback` `a_stop_returns_within_its_bound...` and `a_member_added_while_the_accept_thread_ends...`, `paddock-testkit` `process.rs` `a_git_that_does_not_answer...` and `stand_in.rs` `a_stand_in_that_waits_for_a_file...`, `..._ignores_term...`, `..._stops_itself...`, `repeats_its_steps...` (marker files, `waitpid(WUNTRACED)`, CPU time).
- **Debrief:** `sync.rs`, `windows.rs`, `chromium-driver` `launch.rs`, `debrief-agent` `run_loop_stops_and_waits` (`StopAfter` clock over `FakeClock`), pitwall `http.rs` and `tests.rs` (gates in the fakes), `segmented_download` progress test (rendezvous, check inside `on_data`), `pipeline.rs` x2 (`Sink` hold), `plugin_graph.rs` (gate in `Slow`), `peer/tests.rs` (rude callee on a gate), `output.rs`, `dotnet_win_tests.rs`, `capture.rs` and `native_profiling.rs` (the last three Windows-only, not compiled here), `debrief-store-duck` `analysis.rs`, `progress.rs`, `debrief-symbols` `servers.rs`, `dbghelp.rs` (Windows-only), `worker.rs` (the pid assert).
- **Dyno and Pitcrew:** `finder.rs`, `jobs.rs` x2, `process.rs`, `notify-channels` `silent_server_times_out`.

### True hang guards (comment `// conformance: hang-guard`)

`paddock-ipc` and `debrief-ipc` `child.rs` (`a_main_that_lost_the_claim...`), `paddock-jobs` `single_flight`, `tools/throttle` `filelock`. Hang guards of 20 s or more with no comment yet: `store_pane.rs` `the_console_stops_at_its_time...`, `worker.rs` `the_store_pane_reaches_the_worker`, `network.rs` `a_listener_a_child_inherited...`.

### Negative windows (the test asserts that nothing happened) kept, with the reason

A loaded machine makes these pass more easily, never fail, so they do not flake. The one-line reason is in a `// clock:` comment at each.
`import_discovery.rs` `the_first_progress_is_finding...` (needs an observer hook on `ImportProgress`), `stand_in.rs` `..._waits_for_a_file...` (the "did not go on" half) and `a_named_pipe_hands_one_stand_in...` (`reads_file` cannot echo what it read), `qlang.rs` (sleep then cancel, both outcomes accepted: a smoke check), `output.rs` upper bound, `peer/tests.rs` polite pair (`elapsed() < CANCEL_GRACE`).

### Seams (user decision 395: test-only seams are allowed; all added, 2026-12-13)

`paddock_testkit::Gate` (a held far side the test opens itself, hang-guarded) replaced the five hand-rolled `Mutex<Receiver<()>>` gates: pitwall `fake.rs` and `http.rs` `serve_held`, the pipeline `Sink`, `plugin_graph.rs` `Slow`, `peer/tests.rs`.

| Test | Seam added |
|---|---|
| `debrief-cli` `watch_reports_a_missing_folder...` | `watch_with(clock, pause, ..)` on the clock port; `watch` passes `SystemClock` |
| `debrief-ipc` `peer/tests.rs` polite pair | `PeerOptions::cancel_grace` (default `CANCEL_GRACE`) |
| `catalogue.rs` `giving_up_on_a_source...` | `Waits::is_waiting_on(label)` |
| `store_pane.rs` `one_run_at_a_time` | `DuckStore::sql_running()` |
| `qlang.rs` | `QueryControl::hooks_registered()`; both outcomes are still accepted, so it stays a smoke check |
| Dyno `link/tests.rs` | none needed: `Transitions::steps()` and `wait_steps()` existed |
| `dyno-helper` `server.rs` | `paddock-ipc` `logged_closed_by(run, close)` |
| `paddock-chromium` `launch/tests.rs` | a pure `look_budget(remaining)` with its own unit test |
| `paddock-files` `open.rs` | `spawn_detached` returns `Reaped { Exited, Stopped }` |
| Spotter `folder.rs` settle | `settle` reads the clock port (`scan_job_on`); the public `scan_job` passes `SystemClock` |
| Spotter `cancelling_check_all...` | converted: cancels when a watch reports `checking` (the check-all job mutes its checks' reports) |

### The in-flight signal (user decision 397, 2026-12-13)

`paddock_env::in_flight::InFlight` is the one read-only trait (`in_flight()`: begun and not ended, queued ones included; `begun()`: begun since the port was made, which never goes down). A port keeps an `InFlightCount`, takes a guard at the top of each operation and implements the trait by reading it; `paddock_testkit::wait_in_flight` and `wait_begun` are the waits on it. A test waits on `begun` for an operation that may already be over (a cancel or kill that accepts both outcomes) and on `in_flight` for one a held lock keeps alive.

| Port | What it counts | Test that waits on it |
| --- | --- | --- |
| `debrief-ipc` `Peer` | calls sent and not answered, streams included | (the IPC layer's own signal) |
| `debrief-store-client` `StoreWorker` | store calls (`call_with`, `call_controlled`) | `parity.rs` query cancel, `worker.rs` mid-query kill |
| Debrief `LiveSlot` | refreshes running or waiting for the one that runs | `live.rs` `refreshes_run_one_at_a_time` |
| Debrief `Jobs` | `JobHandle::wait` calls begun and not returned | `jobs/service.rs` `wait_returns_only_once...` |

The four tests no longer sleep or wait out a window; the register held no line for them (their `// clock:` comments were the waivers, now removed). Not on the trait yet: ports with no test that needs it (a port adds `InFlightCount` when one does).

### Read and fine (no timing decides the verdict)

`names.rs`, `segmented_download.rs` `an_unreadable_sidecar...`, `source.rs` `threads_are_not_sampled...`, `captures.rs` x2, `bench_reads.rs`, `store_pane.rs` `sql_results_export...`, `firewall.rs`, `processes.rs`, `probe.rs`, `basics.rs` x2 (false positives), `unix.rs`, `loopback.rs` `a_key_line...`, `service_main.rs`, `holder.rs`, `reap.rs`, `stand_in.rs` `a_broken_script...` and `npm_like...`.

## The scan is kept and blocks new sites

- `tools/paddock-dev/tests/it/test_time_windows.rs` (re-run: `cargo nextest run -E 'test(test_time_windows)' --no-capture` in `tools/paddock-dev`): picks each test function with a thread or process spawn, a literal wait under 1 s (or `recv_timeout`, `elapsed()`) and no scripted clock. It **fails for a site that is not in the register** `tools/paddock-dev/tests/it/real_time_windows_allow.txt`, for a register entry whose site is gone, and for an entry with no reason; a second test compares the register with the merge base (ER-46: growth needs the user). A site is waived in source with `// clock: <why>` inside the function. A planted case and a clean case are its positive controls (ER-33).
- The register holds the 29 sites that exist today, each with why it stays. It shrinks as sites are read or converted.
- **Sleeps in fakes (C71).** C71 already blocked `thread::sleep` in test code with a shrink-only baseline; decision 395's Clippy rule was not needed, because Clippy's `disallowed-methods` cannot be scoped to test code and C71 is. C71 now also reads fakes (`fake.rs`, `*_fake.rs`, `fake_*.rs`, `mock*.rs`, `testutil*.rs`) as test code and accepts `// clock: <why>` beside the sleep. The 27 existing sleeps in fakes carry that comment with their reason (the fake's own scripted delay, a `hang` mode or a poll tick); the baseline did not grow, and 38 stale entries of converted sites were removed from it.
