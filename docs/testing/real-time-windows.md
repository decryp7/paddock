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
     `recv_timeout(..).is_err()` ones in `debrief` `after_first_paint.rs`, `jobs/service.rs`, `live.rs`, `dyno-agent` `jobs.rs`, `dyno-bench` `emit.rs`, `pitcrew`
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
`jobs/service.rs` `wait_returns_only_once...` and `live.rs` `refreshes_run_one_at_a_time` (the claim "wait blocks" is only visible as a window; needs a lock-contention counter), `import_discovery.rs` `the_first_progress_is_finding...` (needs an observer hook on `ImportProgress`), `stand_in.rs` `..._waits_for_a_file...` (the "did not go on" half) and `a_named_pipe_hands_one_stand_in...` (`reads_file` cannot echo what it read), `qlang.rs` and `parity.rs` (sleep then cancel, both outcomes accepted: a smoke check), `output.rs` upper bound, `peer/tests.rs` polite pair (`elapsed() < CANCEL_GRACE`), `worker.rs` mid-query kill.

### Needs a production seam (not done; each is a design question for the owner)

| Test | Seam |
|---|---|
| `debrief-cli` `cli.rs` `watch_reports_a_missing_folder...` | `watch_with(.., ticks: &mut dyn Ticks)`, or the `paddock_env::clock` port with a sleep |
| `debrief-ipc` `peer/tests.rs` polite pair | `PeerOptions::cancel_grace` |
| `debrief-store-duck` `catalogue.rs` `giving_up_on_a_source...` | `Waits::is_waiting_on(label)` |
| `store_pane.rs` `one_run_at_a_time` | `DuckStore::sql_running()` (DuckDB reports no progress for `range()`) |
| `qlang.rs`, `parity.rs` | a `QueryControl` accessor saying the interrupt hook is registered |
| `dyno` `link/tests.rs` `the_first_runs_registration...` | a Tick or Transitions counter on the link driver |
| `dyno-helper` `server.rs` `a_scenarios_window_holds...` | `paddock-ipc` `logged_closed_by(run, close)` |
| `paddock-chromium` `launch/tests.rs` `a_look_the_browser_does_not_answer...` | a pure `look_budget(remaining)` |
| `paddock-files` `open.rs` `a_finished_child_is_reaped...` | the reaper returns how the child ended |
| Spotter `long_operations.rs` `cancelling_check_all_stops...` | same sink-cancel shape as its sibling; not yet converted |
| `spotter-sources` `folder.rs` settle | the settle wait reads `Instant` directly, not the clock port (decisions 358/363) |

### Read and fine (no timing decides the verdict)

`names.rs`, `segmented_download.rs` `an_unreadable_sidecar...`, `source.rs` `threads_are_not_sampled...`, `captures.rs` x2, `bench_reads.rs`, `store_pane.rs` `sql_results_export...`, `firewall.rs`, `processes.rs`, `probe.rs`, `basics.rs` x2 (false positives), `unix.rs`, `loopback.rs` `a_key_line...`, `service_main.rs`, `holder.rs`, `reap.rs`, `stand_in.rs` `a_broken_script...` and `npm_like...`.

## The scan is kept: `tools/paddock-dev/tests/it/test_time_windows.rs`

A report-only member audit (re-run it with `cargo nextest run -E 'test(test_time_windows)' --no-capture` in `tools/paddock-dev`). It reads every `.rs` file under `crates/`, `tools/`, `apps/`, picks each test function that has a thread or process spawn, a literal wait under 1 s (or a `recv_timeout`/`elapsed()`), and no `ManualClock`, and prints one `::warning file=..,line=..::real-time window in test <name>` per function. It never fails on findings (ER-41); a planted case proves it finds one, a clean case proves it stays quiet (ER-33). A site that is reviewed and stays carries `// clock: <why>` inside the function (a hang guard gets `// clock: hang guard, <why>` next to its `// conformance: hang-guard` comment), which the scan reads as its waiver. The first run found 73 sites; after these conversions it finds 33 (the kept negative windows, the seams above, and sites that the reviewers judged fine). It becomes blocking only with the user's yes.
