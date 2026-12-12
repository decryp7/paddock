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

## Not reviewed (75 functions the scan flagged)

Most are product-timeout tests like the ones in class 5 (the slow side is held by a gate or never answers). Each owner should read its function for a positive
short window or a quiet window; the scan is `chore/clock-sweep`'s one-off script and is not kept.

- `apps/debrief/app/src-tauri/src/jobs/service.rs:1073` `wait_returns_only_once_the_job_is_recorded_as_ended`
- `apps/debrief/app/src-tauri/src/live.rs:809` `refreshes_run_one_at_a_time`
- `apps/debrief/app/src-tauri/src/names.rs:718` `the_book_survives_a_restart_and_tolerates_bad_files`
- `apps/debrief/app/src-tauri/src/sync.rs:96` `a_long_request_logs_its_phase_at_info_and_ends_at_debug`
- `apps/debrief/app/src-tauri/src/windows.rs:408` `lookups_do_not_wait_while_a_window_is_built`
- `apps/debrief/crates/chromium-driver/src/launch.rs:1333` `a_look_the_browser_does_not_answer_ends_with_the_callers_time_and_names_the_command`
- `apps/debrief/crates/debrief-agent/src/agent/tests.rs:190` `run_loop_stops_and_waits`
- `apps/debrief/crates/debrief-ai/src/engine/pitwall/http.rs:500` `slow_first_byte_and_stalled_body_time_out_and_cancel_acts_at_once`
- `apps/debrief/crates/debrief-ai/src/engine/pitwall/tests.rs:376` `slow_answers_time_out_and_cancel_stops_at_once`
- `apps/debrief/crates/debrief-ai/tests/it/segmented_download.rs:365` `an_unreadable_sidecar_or_a_wrong_checksum_never_leaves_a_bad_file`
- `apps/debrief/crates/debrief-ai/tests/it/segmented_download.rs:414` `progress_never_goes_backwards_or_past_the_total_and_names_the_connections`
- `apps/debrief/crates/debrief-cli/tests/it/cli.rs:396` `watch_reports_a_missing_folder_and_a_vanishing_file`
- `apps/debrief/crates/debrief-core/src/ingest/pipeline.rs:407` `the_walk_is_held_back_by_the_queue_and_finding_overlaps_importing`
- `apps/debrief/crates/debrief-core/src/ingest/pipeline.rs:441` `cancel_stops_the_walk_and_the_import_and_lists_the_rest_as_not_imported`
- `apps/debrief/crates/debrief-core/tests/it/import_discovery.rs:66` `the_first_progress_is_finding_and_the_found_count_only_grows`
- `apps/debrief/crates/debrief-core/tests/it/plugin_graph.rs:680` `the_watchdog_marks_a_sleeping_service_hung_on_the_calling_thread`
- `apps/debrief/crates/debrief-ipc/src/child.rs:479` `a_main_that_lost_the_claim_ends_the_process_within_the_bound`
- `apps/debrief/crates/debrief-ipc/src/peer/tests.rs:143` `a_callee_that_ignores_the_deadline_and_the_cancel_is_a_timeout`
- `apps/debrief/crates/debrief-monitor/src/dotnet_win_tests.rs:177` `module_probe_detects_the_framework_and_native_processes`
- `apps/debrief/crates/debrief-monitor/src/source.rs:232` `threads_are_not_sampled_as_processes`
- `apps/debrief/crates/debrief-plugin-api/src/output.rs:406` `a_stream_waits_for_the_hosts_credit_instead_of_buffering`
- `apps/debrief/crates/debrief-plugin-dumps/src/capture.rs:351` `a_running_process_is_dumped_and_reads_back`
- `apps/debrief/crates/debrief-plugin-native/src/captures.rs:354` `captures_stop_cancel_fail_and_are_listed_newest_first`
- `apps/debrief/crates/debrief-plugin-native/src/captures.rs:416` `running_captures_are_bounded_and_files_are_named_safely`
- `apps/debrief/crates/debrief-plugins/tests/it/native_profiling.rs:42` `samples_a_process_out_of_process_and_reports_the_capture_as_a_task`
- `apps/debrief/crates/debrief-store-duck/src/analysis.rs:1540` `concurrent_identical_analyses_compute_once`
- `apps/debrief/crates/debrief-store-duck/src/catalogue.rs:1484` `giving_up_on_a_source_waits_for_the_write_lock`
- `apps/debrief/crates/debrief-store-duck/src/progress.rs:147` `a_statement_cancelled_once_progress_shows_stops_with_the_relay_running`
- `apps/debrief/crates/debrief-store-duck/tests/bench_reads.rs:56` `read_operations_meet_the_budget`
- `apps/debrief/crates/debrief-store-duck/tests/it/qlang.rs:51` `programs_run_like_the_workspace`
- `apps/debrief/crates/debrief-store-duck/tests/it/store_pane.rs:368` `the_console_stops_at_its_time_and_memory_limits_and_when_cancelled`
- `apps/debrief/crates/debrief-store-duck/tests/it/store_pane.rs:441` `one_run_at_a_time`
- `apps/debrief/crates/debrief-store-duck/tests/it/store_pane.rs:531` `sql_results_export_to_csv_whole_and_bounded`
- `apps/debrief/crates/debrief-store-worker/tests/it/parity.rs:128` `every_operation_over_the_worker_answers_like_the_store`
- `apps/debrief/crates/debrief-store-worker/tests/it/worker.rs:512` `a_worker_killed_mid_import_or_mid_query_fails_the_call_and_recovers`
- `apps/debrief/crates/debrief-store-worker/tests/it/worker.rs:627` `the_store_pane_reaches_the_worker`
- `apps/debrief/crates/debrief-symbols/src/servers.rs:345` `the_gate_bounds_concurrent_downloads`
- `apps/debrief/crates/debrief-symbols/tests/it/dbghelp.rs:70` `walks_a_suspended_thread_of_this_process`
- `apps/dyno/app/src-tauri/src/link/tests.rs:1564` `the_first_runs_registration_is_done_before_the_first_launch`
- `apps/dyno/crates/dyno-agent/src/extras/finder.rs:689` `cancel_returns_at_once_while_a_call_is_stuck_and_its_threads_count_on_the_host_until_they_return`
- `apps/dyno/crates/dyno-agent/src/firewall.rs:466` `a_view_asked_while_a_read_holds_the_helper_sources_still_answers_within_its_bound`
- `apps/dyno/crates/dyno-agent/tests/jobs.rs:438` `a_rescan_waits_for_the_scheduled_read_instead_of_answering_with_the_old_state_and_cancel_wakes_the_wait`
- `apps/dyno/crates/dyno-agent/tests/jobs.rs:611` `a_rescan_that_loses_the_race_to_the_scheduled_read_waits_for_it_instead_of_answering_at_once`
- `apps/dyno/crates/dyno-helper/src/server.rs:652` `a_scenarios_window_holds_an_end_line_that_lands_just_after_its_own`
- `apps/dyno/crates/dyno-platform/src/network.rs:280` `a_listener_a_child_inherited_is_still_listed_as_its_parents`
- `apps/dyno/crates/dyno-platform/src/process.rs:375` `cancel_kills_a_streamed_tool_that_is_silent`
- `apps/dyno/crates/dyno-platform/src/processes.rs:612` `threads_are_not_listed_as_processes`
- `apps/pitcrew/crates/notify-channels/src/tests.rs:389` `silent_server_times_out`
- `apps/pitcrew/crates/pitcrew-service/src/probe.rs:580` `threads_are_not_processes`
- `apps/spotter/crates/spotter-engine/tests/long_operations.rs:100` `cancelling_check_all_stops_the_waiting_checks_quickly`
- `apps/spotter/crates/spotter-engine/tests/long_operations.rs:121` `a_single_check_shows_the_growing_count_and_is_not_marked_failed_when_cancelled`
- `apps/spotter/crates/spotter-render/tests/install_progress.rs:174` `cancel_while_the_server_does_not_answer_is_heard_within_a_moment`
- `apps/spotter/crates/spotter-sources/src/folder.rs:928` `a_file_that_is_still_being_copied_is_not_announced`
- `apps/spotter/crates/spotter-sources/src/folder.rs:1319` `the_settle_wait_is_labelled_counts_up_and_can_be_cancelled`
- `crates/paddock-chromium/src/launch/tests.rs:1264` `a_look_the_browser_does_not_answer_ends_with_the_pages_time_and_says_so`
- `crates/paddock-download/tests/it/http.rs:1011` `transport_failures_are_classified`
- `crates/paddock-files/src/open.rs:594` `a_finished_child_is_reaped_and_a_hung_one_is_stopped`
- `crates/paddock-ipc/src/child.rs:348` `a_main_that_lost_the_claim_ends_the_process_within_the_bound`
- `crates/paddock-ipc/src/endpoint/unix.rs:571` `a_draining_socket_still_waits_for_data_times_out_and_writes`
- `crates/paddock-ipc/tests/it/basics.rs:22` `json_crosses_as_text_in_postcard_and_as_itself_in_json`
- `crates/paddock-ipc/tests/it/basics.rs:50` `bad_bodies_are_errors`
- `crates/paddock-mcp/src/loopback.rs:1718` `a_key_line_that_cannot_be_read_is_refused_as_a_handshake_problem`
- `crates/paddock-mcp/src/loopback.rs:1994` `a_stop_returns_within_its_bound_and_names_a_thread_that_overran`
- `crates/paddock-mcp/src/loopback.rs:2132` `a_member_added_while_the_accept_thread_ends_is_waited_for`
- `crates/paddock-service/src/service_main.rs:881` `a_stop_in_progress_is_reported_again_with_a_rising_checkpoint_until_the_body_is_done`
- `crates/paddock-slots/tests/it/holder.rs:538` `control_a_holder_whose_lock_file_is_untouched_keeps_its_slot`
- `crates/paddock-testkit-start/src/reap.rs:406` `wait_ends_at_its_bound_while_a_child_runs_and_reports_gone_after_the_end`
- `crates/paddock-testkit/src/process.rs:1636` `a_git_that_does_not_answer_its_exec_path_in_time_is_no_answer`
- `crates/paddock-testkit/tests/it/stand_in.rs:269` `a_broken_script_exits_70_and_says_why`
- `crates/paddock-testkit/tests/it/stand_in.rs:324` `npm_like_answers_the_common_calls_as_npm_prints_them`
- `crates/paddock-testkit/tests/it/stand_in.rs:599` `a_stand_in_that_waits_for_a_file_runs_on_only_once_it_exists`
- `crates/paddock-testkit/tests/it/stand_in.rs:718` `a_named_pipe_hands_one_stand_in_to_another_and_the_reader_blocks_until_it_is_written`
- `crates/paddock-testkit/tests/it/stand_in.rs:752` `a_stand_in_that_ignores_term_survives_it_and_dies_of_kill`
- `crates/paddock-testkit/tests/it/stand_in.rs:806` `a_stand_in_that_stops_itself_goes_on_after_sigcont`
- `crates/paddock-testkit/tests/it/stand_in.rs:1241` `repeats_its_steps_until_it_is_ended_and_burns_cpu_until_it_is_ended`
