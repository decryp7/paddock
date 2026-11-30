# NEW-watcher-tests. A file-watcher test asserts what the watch promises: the logic on the fake source, the OS watch in one smoke test per OS in a quiet lane

- Status: **Accepted** 2026-11-30 for D1 to D5 (the user, in chat; D1 option C with B as the fallback, D2 the rule "logic on fakes, one real-OS smoke test per adapter that checks only what the product promises", D3 the 30 s limit stays as a hang detector, D4 notify 9 on its own branch, D5 the fseventsd note to another agent). Written for the user's decision
  of 2026-11-30 (in chat): draft a redesign ADR (ER-21, ER-37) for the recurring class "macOS file-watcher tests time out under load". The
  number is assigned when it lands (AGENTS.md, the `NEW-` rule).
- Date: 2026-11-30
- Related: ADR [0121](0121-whole-repository-tests-declare-a-cost-class-and-nextest-budgets-each-class-in-one-place.md) (cost classes and
  nextest budgets), ADR [0124](0124-a-link-server-test-reads-the-servers-state-through-a-wait-the-server-wakes.md) (the same shape of fix for
  another OS-timed test), docs/lessons.md "Two real-folder watcher tests timed out on the Mac" (2026-11-21) and "Fix item: a FLAKY watch test
  on macOS in run 9011" (2026-11-25); ER-12, ER-14, ER-21, ER-27, ER-28, ER-33, ER-37, ER-44, ER-52, ER-60; rule 48.
- Evidence heads (ADR 0091), read 2026-11-30 and re-read before the commit: `origin/main` = `f94b1f276`. Code read in a worktree of that
  commit. Unlanded branch read: `fix/debrief-watch-rescan` (local ref, tip `333692b07`; its commits `76b7b7d14` and `0b13c2bad` were merged
  into train 19 by `73f151535`, which is not an ancestor of `origin/main`; no `origin/` ref exists).
- Shipped code: no claim here is about released code (`git tag --contains` is empty for `4dd73bcd6` and `d6b5c79ee`, the two watcher fixes).
  Mechanisms relied on (ADR 0096): **on origin/main**: the `ChangeSource` port and `FakeSource` (`crates/paddock-watch/src/source.rs`),
  `NotifySource` (`src/native.rs`), the hourly resync (`DEFAULT_RESYNC`, `src/debounce.rs`), nextest test groups (`[test-groups]` in
  `crates/.config/nextest.toml`, the `real-browser` precedent), `paddock_testkit::wait::{retry_within, recv_within}`, the nightly
  (`.gitea/workflows/nightly.yml`). **Prerequisites this ADR adds:** WP-1 to WP-5.

## The class and its instances

**Class:** a test of the real OS file watch assumes one change is reported within a fixed time. FSEvents does not promise that, and a
saturated fseventsd breaks it on the shared Mac. The test then times out at 30 s, passes on its retry, and nextest's flaky-as-failure keeps the
run red (ER-12).

| # | Where | Test | What happened | Source |
|---|---|---|---|---|
| 1 | ci.yml run 8389 job 42837, `crate (macos-latest)`, 2026-11-21 | paddock-watch `native::a_real_folder_change_reaches_the_action_and_a_recursive_watch_sees_sub_folders` | try 1 timed out at 30 s, try 2 passed in 4.5 s | docs/lessons.md, Train A fix items |
| 2 | ci.yml run 8466 job 43338, 2026-11-21 | the same, and paddock-packs `native::the_real_watcher_applies_an_added_a_broken_and_a_deleted_pack` | both timed out at 30 s, passed on retry (3.6 s, 2.3 s); fseventsd at 100 to 130% CPU, 12.7 GB, 6.5 days up | docs/lessons.md, 2026-11-21 entry; fix `4dd73bcd6` |
| 3 | ci.yml run 9011, 2026-11-25 | paddock-watch, the same test | FLAKY on macOS after the fix of #2 | docs/lessons.md, 2026-11-25 fix item |
| 4 | train `2026-11-30-ap` member gate (m4), 2026-11-30, local | paddock-watch, the same test | **after the live probe passed**, `until_seen` waited 30 s for the change in `a.txt` (the non-recursive leg); try 2 passed in 3.2 s; the row queued at 1-minute load 32.9 to 48.6 | `<dev-targets>/runs/integrator-ap-gate-m4.log`, its nextest log lines 4907 to 4916 |
| 5 | ci.yml run 9539 job 56401, `crate (macos-latest)`, train ap, 2026-11-30 | paddock-packs `native::the_real_watcher...` | **after the live probe passed**, `wait_for` (native.rs:62) waited 30 s for the added pack; try 1 30.94 s, try 2 0.57 s; `NEXTEST_TEST_THREADS=3`, 4 jobs per host | job log through the Gitea API; `./dev ci triage 9539` says FLAKY |

Earlier work on the same code: `4dd73bcd6` (prove the watch live with a probe file, name a saturated fseventsd in the failure),
`d6b5c79ee` and `03a4f7cbc` (a `Change::Rescan` for a dropped-events notice, an hourly resync of a silent watch), both on main. The Debrief
branch `fix/debrief-watch-rescan` (restart an ended watch with a bounded back-off, wait for a gone folder) was merged into train 19 but is
**not on main**; whether it was pulled or lost is not recorded (lessons.md has no entry for it). No other watcher flake is in lessons.md: its
other "watcher" hits are a range watcher in Debrief's UI, the network and volume watchers in Dyno, and the memory watcher of the guardian.

Instances 4 and 5 are new in kind: the probe of `4dd73bcd6` had proven the stream live, and a later change was still not reported for 30 s.
So the 2026-11-21 fix (wait out a slow start) does not cover a change lost on a live stream.

## Measured

Rule 48: the results block is in [docs/benchmarks.md](../benchmarks.md), "The real-folder watcher tests on a saturated fseventsd
(2026-11-30)".

- **fseventsd is saturated again:** 101% CPU, 11.1 GB resident, 3 days up (read 2026-11-30 with `ps`, read-only). The 2026-11-21 lesson's
  fix for the host was "restart fseventsd or reboot"; it grows back within days, faster than before (11.1 GB in 3 days against 12.7 GB in 6.5).
- **The tests on that host:** 25 runs each, one at a time, at 1-minute load 5 to 11: 0 failures; paddock-watch median 2.55 s (max 5.0 s),
  paddock-packs median 1.88 s (max 6.0 s). The same tests on the Windows runner take 0.31 to 0.88 s; a healthy fseventsd reports an event in
  about 10 ms (lesson of 2026-11-21). 25 green runs do not confirm or refute a cause of a rare failure (ER-28); they give the test's cost
  on a sick host, which the hang guard of WP-2 is set from.

## The mechanism

**FSEvents is advisory, coalesced and lossy by design.** Apple's File System Events Programming Guide
([Using the File System Events API](https://developer.apple.com/library/archive/documentation/Darwin/Conceptual/FSEvents_ProgGuide/UsingtheFSEventsFramework/UsingtheFSEventsFramework.html)):
events close in time in a folder and its sub-folders "may be coalesced into a single event" with `kFSEventStreamEventFlagMustScanSubDirs`;
on `kFSEventStreamEventFlagKernelDropped` or `UserDropped` "you must do a full scan of any directories that you are monitoring because
there is no way to determine what may have changed"; and clients "should treat the events list as advisory rather than a definitive list of all
changes", with a periodic full sweep for software that must not miss a change. The guide gives no delivery-time bound. fseventsd is one
system daemon serving every client; when it is saturated, every stream is late (the lesson's probe: first event a median 912 ms, up to 4.1 s,
and 5 of 50 waits saw nothing for 30 s).

**notify 8.2 can hide the drop notice from us.** Both `crates/Cargo.lock` and `apps/debrief/Cargo.lock` lock `notify` 8.2.0. Its FSEvents
stream uses latency 0 with `kFSEventStreamCreateFlagFileEvents | kFSEventStreamCreateFlagNoDefer` (`notify-8.2.0/src/fsevent.rs`, line 300
to 301), and its callback filters each event by path **before** it turns the flags into `Flag::Rescan` (`callback_impl`, line 551, then
`translate_flags`). A dropped-events notice whose path is an ancestor of the watched folder (the volume root or `/`) is therefore discarded.
This is notify issue [#1018](https://github.com/notify-rs/notify/issues/1018), fixed by [PR #1021](https://github.com/notify-rs/notify/pull/1021);
the notify 9.0.0 source in the local cargo registry matches ancestors (`fsevent.rs`, line 770 to 774), 8.2.1 does not. The lesson of 2026-11-21
had this as "open, not verified"; it is now confirmed from notify's own issue and code, not from a reproduction here.

**What our code promises.** `paddock_watch::spawn` runs the action on any event, on a `Change::Rescan`, and after `DEFAULT_RESYNC` (one
hour) of silence; every action reads the whole folder (`source.rs`, `spawn`'s doc). So the product promise is "a change is seen by the next
event, rescan or resync", not "each change is reported within 30 s". The two real-folder tests assert the stronger promise, which FSEvents
does not make. A `Change::Rescan` that reached the test would have run the action and passed it; in instances 4 and 5 nothing reached it for
30 s.

**Causes listed (ER-28), with the observation that rules each out:**

1. fseventsd delayed the event more than 30 s. Rule out: event times on a saturated host never over 30 s in a long probe at the failing load.
   Not done (the saturation and the load cannot be made on purpose without loading the user's Mac, ER-14).
2. FSEvents dropped the event and notify 8.2 discarded the ancestor-path notice (#1018). Rule out: the same failure with notify 9 (which
   passes the notice). Not done.
3. The notify run-loop thread or the watcher thread was not scheduled for 30 s. Rule out: a 30 s scheduling gap at load 48 on 14 cores; no
   other test in the same runs shows one (4,637 of 4,638 passed in the member gate). Unlikely, not excluded.
4. The test's own logic (a late probe event standing in for the change). Ruled out for these two instances: the paddock-watch action checks
   the path exists and the packs waits check the store's content (`4dd73bcd6`); both failures were a timeout, not a false pass.

Causes 1 and 2 are not distinguished, and the design below does not need them distinguished: a test that does not depend on one event
arriving passes under both while the stream stays alive, and fails when the stream delivers nothing at all.

## Common practice

| Project | How its watcher is tested | Source |
|---|---|---|
| notify-rs | Logic and the drop path by calling `callback_impl` with synthetic flags (`callback_impl_delivers_rescan_for_ancestor_recovery_paths`, the test that found #1018); real-stream tests with 1 to 20 s deadlines and helpers that poll until a deadline; notify-debouncer-full rescans on `need_rescan()` | [notify/src/test.rs](https://github.com/notify-rs/notify/blob/main/notify/src/test.rs), [notify/src/fsevent.rs](https://github.com/notify-rs/notify/blob/main/notify/src/fsevent.rs), [notify-debouncer-full](https://github.com/notify-rs/notify/blob/main/notify-debouncer-full/src/lib.rs) |
| Watchman | A dropped FSEvents notice is a recrawl of the whole tree; integration tests on the real FS wait with `waitFor(cond, timeout)`, polling a condition, not one event | [troubleshooting, recrawl](https://meta.github.io/watchman/docs/troubleshooting), [WatchmanTestCase.py](https://github.com/facebook/watchman/blob/main/watchman/integration/lib/WatchmanTestCase.py) |
| VS Code | The parcel and node.js watcher suites are real-FS tests and are **`suite.skip`**: "flaky runs in Azure pipelines ... they will run only on demand whenever we update the watcher library"; per-test OS skips | [parcelWatcher.test.ts](https://github.com/microsoft/vscode/blob/main/src/vs/platform/files/test/node/parcelWatcher.test.ts), [nodejsWatcher.test.ts](https://github.com/microsoft/vscode/blob/main/src/vs/platform/files/test/node/nodejsWatcher.test.ts) |
| @parcel/watcher | One real-FS suite run against every backend of the OS, fixed 100 ms sleeps; no fake backend | [test/watcher.js](https://github.com/parcel-bundler/watcher/blob/master/test/watcher.js) |
| rust-analyzer | `vfs-notify` has no tests: "the file watching bits here are untested and quite probably buggy. For this reason, by default we don't watch files and rely on editor's file watching capabilities" | [vfs-notify/src/lib.rs](https://github.com/rust-lang/rust-analyzer/blob/master/crates/vfs-notify/src/lib.rs) |
| Syncthing | Real-FS watch tests with 2 to 10 s waits; the product does a full rescan every `rescanIntervalS` (3600 s) beside the watcher | [basicfs_watch_test.go](https://github.com/syncthing/syncthing/blob/main/lib/fs/basicfs_watch_test.go), [folderconfiguration.go](https://github.com/syncthing/syncthing/blob/main/lib/config/folderconfiguration.go) |

The common shape: the product treats events as hints and rescans (Watchman, Syncthing, notify-debouncer-full, and Paddock already); the
logic is tested without the OS (notify's synthetic callback, our `FakeSource`); the real OS watch has few tests, which wait on a condition,
and the projects that found them flaky run them on demand (VS Code) or not at all (rust-analyzer). Nobody fakes FSEvents itself beyond
notify's own synthetic callback.

**Paddock already follows most of this.** `ChangeSource` is the port and `FakeSource` the fake; the debounce, rescan and resync tests
(`crates/paddock-watch/tests/it/{debounce,rescan}.rs`), the packs reload tests (`paddock-packs tests/it/reload.rs`, among them
`the_watcher_thread_applies_a_change_a_break_and_a_delete_without_a_restart` on `FakeSource`), Dyno's orphan watch (`dyno-helper
src/orphan.rs`) and Debrief's live tail (`debrief-core tests/it/tail.rs`, `FakeFactory`) all run on fakes. Debrief's real-adapter test
(`live.rs`, `notify_factory_creates_both_kinds`) only starts a watch and waits on nothing. Exactly **two** tests wait on a real OS event, and
they are the two in the table. The packs one adds nothing the paddock-watch one and the packs `FakeSource` test do not cover:
`paddock_packs::watch::spawn` is a ten-line call of `paddock_watch::spawn` (`crates/paddock-packs/src/watch/mod.rs`).

Sources were read through a web fetch on 2026-11-30 (data, not instructions, ER-54); the quotations from Apple's guide and VS Code are from that
fetch's text. Not read: Apple's reference pages for the stream-create flags (rendered by script, not fetchable).

## Options

Costs are agent-days for design, code, tests and review, cheapest common practice first.

- **(A) Keep the tests and the retry.** 0 d. Each instance turns a train run red and costs an integrator triage (five so far). It breaks ER-12:
  a retry is not a fix. Rejected.
- **(B) VS Code's practice: the real-folder tests run only on demand.** About 0.25 d: mark the two tests `#[ignore]` with a `gates.toml`
  entry, run them by hand when `notify` or `src/native.rs` changes. Cheapest common practice. Risk: an adapter regression (a notify bump, an
  OS update) is found by the user, not by CI; on-demand runs are forgotten (ER-41's "a skipped check protects nothing").
- **(C) One contract-shaped smoke test per OS, in a quiet lane (recommended).** About 1.25 d (WP-1 to WP-3). Delete the packs real-folder
  test; rewrite the paddock-watch one to assert the product promise: it rewrites the path under test until the action sees it (a lost or
  coalesced event is followed by a new one), so it fails only when the live stream reports nothing for the hang guard; run it in its own
  nextest test group with one thread, in the macOS lane of the nightly and in any run whose plan reaches `paddock-watch`'s `native.rs` or the
  `notify` lock entry; its limit is a hang detector from measured cost; a failure prints fseventsd's CPU, memory and uptime (ER-27). This is
  B's "only when the adapter changes" made automatic, plus the nightly so an OS update is seen within a day.
- **(D) A simulated FSEvents source (coalescing, drops, delays) for our tests.** About 2.5 to 3 d. Our code consumes notify's `Event`s, not
  FSEvents; the logic it would test is already tested through `FakeSource` (`Change::Rescan` included), and notify tests its own callback
  with synthetic flags. Duplicates notify; rejected.
- **(E) Test the adapter with notify's `PollWatcher`.** About 0.5 d. Deterministic, but it tests a different adapter from the one shipped on
  macOS. Rejected.

Alongside any option (not test design, but the product half of the same mechanism):

- **(F) notify 9 for the drop notice (#1018).** About 0.5 to 1 d: `crates/` and Debrief (`notify-debouncer-mini` 0.7 to 0.8), the third-party
  notices, the `NotifySource::change_from` mapping checked against notify 9's `Event`. Without it a dropped-events notice at an ancestor path
  never reaches `Change::Rescan`, and a missed change waits for the hourly resync.
- **(G) Why fseventsd grows.** About 0.5 d of research, no code: which clients and folders flood it (build folders and cloned `node_modules`
  on the dev volume, the leaked test folders the lesson names, Spotlight), and what Apple supports to keep a volume's build output out of it.
  Without it the host drifts back to saturation every few days, and every FSEvents client on the Mac (the apps, the IDE, Spotlight) is slow.

ER-37: C costs about 1 d more than B, within the 1 agent-day a design may exceed common practice without the user's yes; F and G are separate
items with their own decisions.

## Decision

- **D1 (Accepted: user, 2026-11-30, in chat): option C.** Fallback: B, if the quiet lane (WP-3) cannot be had without new CI machinery.
- **D2 (Accepted: user, 2026-11-30, in chat):** the rule for every future watcher test, in the paddock-watch crate docs and the testing guide: logic tests use
  `FakeSource` (or the app's fake factory); a real-OS test is a smoke test of the adapter only, in paddock-watch, asserts the product promise
  (a change is seen while the stream is alive) and never one event within a time, and touches only the path under test while it waits.
- **D3 (Accepted: user, 2026-11-30, in chat):** the hang guard of the smoke test is a hang detector set from the measured cost: 6.0 s at most on a
  saturated fseventsd (benchmarks.md), 30 s stays (5x) with a `# waiver:`-style reason next to it; nextest's `slow-timeout` for the group
  is the ADR 0121 class budget, not raised. Rewriting continues every 250 ms (`PROBE_EVERY`), so a stream that is alive but lossy passes and
  a dead one fails within 30 s.
- **D4 (Accepted: user, 2026-11-30, in chat):** F (notify 9) as its own branch, in the next train that has room; it is the product fix for cause 2.
  **As built (fix/notify-9, 2026-11-30, user decision 183):** notify 8 to 9.0.0 (released 2026-11-21) in `paddock-watch` (`crates/`, with the lockfiles of `crates/`,
  Dyno and shell-demo) and `notify-debouncer-mini` 0.7 to 0.8 in Debrief (0.8 is the release that uses notify 9). Read in the sources of the two releases
  (crates.io): notify 8.2.0 `src/fsevent.rs` (the callback, about line 551) skips an event whose path is not under a watched folder (`if !handle_event { continue; }`)
  before it translates the flags, so a `MustScanSubDirs` notice (with `UserDropped` or `KernelDropped`) reported at an ancestor of the watch, often `/`, was thrown away
  and the watch never sent a rescan. notify 9.0.0 reads the flag first: when the path is in no watch, a `MustScanSubDirs` event is still delivered as `EventKind::Other` with
  `Flag::Rescan` and the info `rescan: user dropped` or `rescan: kernel dropped` (`fsevent.rs`, the `watch_for` miss branch, about line 1094; changelog 9.0.0-rc.6,
  "deliver FSEvents recovery notifications reported at an ancestor of a watched path as rescan events", PR #1021; the issue number 1018 is the brief's and is not in the
  changelog text). The adapter needed no code change (`NotifySource::change_from` reads the flag, not the path). The new MSRV is Rust 1.91 (pinned 1.100.0 here), the
  licence is CC0-1.0 (allowed). New transitive dependencies `xxhash-rust` (BSL-1.0, now in the allow lists of `crates/`, Dyno and shell-demo as in Debrief and Pitwall; user decision 186, 2026-11-30)
  and `objc2-core-services`; `fsevent-sys` is gone. Debrief's `notices` file is regenerated. Test: `rescan::notify_results::a_drop_notice_for_a_path_above_the_watched_folder_still_asks_for_a_rescan`
  (a synthetic notify 9 event with the ancestor path). It passes on 8.2 too: the loss was inside notify's private callback, which the adapter cannot reach, so no test
  of ours can show the old behaviour red; notify's own unit tests (`callback_user_data_identifies_events_and_watch_specific_rescans`, 9.0.0 `fsevent.rs`) do. The two `os_watch_`
  tests stay green (stress 10, this Mac).
- **D5 (Accepted: user, 2026-11-30, in chat):** G as a research note for the user; restarting fseventsd stays the user's call (ER-14: agents never restart
  shared infrastructure).

## What it removes

- The packs real-folder test (`crates/paddock-packs/tests/it/native.rs`) and the `watch` feature run in its test job for it.
- The two-step probe-then-single-wait pattern (`until_live` plus `until_seen` in paddock-watch, the copy in packs): one helper that rewrites
  the path under test until the condition holds.
- The real-FSEvents wait from every push gate and member gate whose plan does not reach the adapter, and with it the FLAKY reds of instances
  4 and 5 on trains that never touched the watcher.
- Adds: one nextest test group and one plan rule (WP-3). Removes more than it adds (one-in-one-out).

## Work packages

- **WP-1 (0.25 d, implementer):** delete `crates/paddock-packs/tests/it/native.rs` and its `mod` line; check the packs `FakeSource` test
  covers add, break and delete through `watch::spawn` (it does today: `reload::the_watcher_thread_applies_...`); `./dev gates check`.
  Test: the packs `reload` tests green; no test left names `NotifySource` in packs.
- **WP-2 (0.5 d, implementer):** rewrite `paddock-watch tests/it/native.rs` per D2 and D3: a `nudge_until(path, write, condition)` helper that
  rewrites the path under test every 250 ms until the action reports the condition (the file exists; the sub-folder file exists for the
  recursive leg, rewriting only that file so a root event cannot pass it); on timeout, the message carries fseventsd's `pcpu`, `rss` and
  `etime` read at that moment (ER-27). Positive control (ER-33): with a `ChangeSource` that never sends, the helper fails at the guard and
  names the condition. Name it with a new cost-class prefix, `os_watch_`, the way ADR 0121 declares a class by the test function's name (its classes `graph_` and
  `tree_` are paddock-dev's; none covers an OS-event wait), so the filter of WP-3 is `test(/(^|::)os_watch_[^:]*$/)`.
- **WP-3 (0.5 d, implementer with the integrator for `.gitea/`):** a `real-fs-watch` test group (`max-threads = 1`) in
  `crates/.config/nextest.toml`; the ci and push profiles leave the group out unless the plan reaches `crates/paddock-watch/src/native.rs`,
  `crates/paddock-watch/tests/it/native.rs` or the `notify` entry of a lockfile; the nightly's macOS, Linux and Windows crate legs run it
  (ER-52). Test: the planner's golden for a change to `native.rs` selects the group, one for an unrelated crate does not; positive control:
  deleting the selection rule makes the first golden fail.
  **As built (feat/watcher-tests-c, 2026-11-30, user decision D1 option C):** no new selection rule. The group `os-watch` and the `os_watch_` override are in the
  default profile of `crates/.config/nextest.toml` (so `ci` and the push gate inherit them), checked by `tools/paddock-dev/tests/it/os_watch_class.rs` with a positive
  control. The planner already reaches paddock-watch's test target through the graph (`./dev plan <base> --explain`: a change to `native.rs`, to a package it depends on or to
  the `notify` lock entry); a package that only depends on paddock-watch (packs, Debrief) does not reach it, and a full run (main, a tag, the nightly with `os_full`) runs
  every OS. The Linux and Windows legs of the nightly run the same two tests. WP-1, WP-2 and the rule (docs/rules.md NEW-watcher-tests, docs/lessons.md) are in the same branch.
- **WP-4 (0.5 to 1 d, implementer), D4:** notify 9 in `crates/` and Debrief; a test that a notify 9 `Event` with `need_rescan()` maps to
  `Change::Rescan` (exists for 8.2: `rescan::notify_results::*`, kept green); regenerate the notices.
- **WP-5 (0.5 d, researcher), D5:** the fseventsd research note, read-only on the host.

## Risks

- The nightly is the only place the smoke test runs for changes that do not reach the adapter. `nightly.yml` on main has its `schedule`
  (`3 21 * * *`), but whether the server runs it now, and how often `ci schedule-skip` skips it for a train, was not checked: if it does not
  run, an OS update that breaks FSEvents is found only by the next adapter change or a user. WP-3 states the nightly's state when it lands.
- A test that rewrites until seen cannot show that one specific event is reported; the product does not promise that, and notify's own tests
  cover its translation of each FSEvents flag.
- The quiet lane narrows, it does not remove, the load: a nightly macOS leg still shares the Mac with other jobs. The test is green under
  load as long as the stream delivers something within 30 s; a fully saturated fseventsd that delivers nothing for 30 s should fail it.

Recurring: the class "a test of an OS notification assumes it is prompt and lossless" (lessons.md, 2026-11-21) seen five times: CI runs 8389,
8466 (two tests), 9011, 9539 and train ap's member gate of 2026-11-30; related shape in ADR 0124 (a test read OS-timed state at a moment it
chose).
Not checked: causes 1 and 2 not reproduced or told apart; the fate of
`fix/debrief-watch-rescan` after train 19; Apple's stream-create flag reference pages; notify 9's full changelog; whether the nightly runs on the server today.
