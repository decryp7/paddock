# 0136. State that only its owner's clean exit removes: the reproduced losses first, the `Owned` module last and only on evidence

- Status: **Accepted 2026-12-16 (build approved by the user; status synced to the decisions, ADR audit D6)**, revision 3. The user approved the full scope and the build, not each
  D1-D7 wording: decision 187 (2026-11-30: design one shared owned-record mechanism), 189 and 190 (2026-11-30: scope is everything, 14 to 18 agent-days),
  191 (2026-11-30, in chat: this third revision, full scope kept) and 411 (2026-12-14: the mechanism goes into the foundation, counted in the decision 409 bar);
  the decision log records on 189 that "D1-D7 wording not individually approved". Until the user words a decision otherwise, the coordinator's D-choices below stand as the plan, not as separate user answers. History: Proposed 2026-12-01. Revisions 1 (`b1b56f31b`) and 2 (`d1cc2c258`)
  failed independent review because they were argued from code nobody ran and used shared primitives by name. Before its number it was called `NEW-owned-records`.
- Landed on main 2026-12-16 (ADR 0096: an accepted text lands on main), copied from `origin/docs/adr-owned-records` at `55850e022812e409b7c2d846e137ca9d3dbc5232` (ADR 0091 evidence head); the evidence heads below are those of the text's own date.
- Related: ADR [0033](0033-processes-by-identity-never-by-a-bare-pid.md), [0092](0092-trust-bearing-files-are-created-owner-only-through-one-shared-type.md),
  [0119](0119-every-process-is-held-by-its-handle-and-ends-with-its-scope.md); rules 53, 55; ER-11, ER-21, ER-33, ER-37, ER-38, ER-44, ER-51.
- Evidence heads (ADR 0091), read 2026-12-01: `origin/main` = `51f3f1bd4` (every file:line without a branch name). Local `test/live-loss-repros` =
  `51f3f1bd4` plus **uncommitted** tests (the repros, in progress). `fix/socket-live-owner` = `53548b3a8`. `fix/tool-hold-leak` = `c1bc4feed`.
- Built on main: `InstanceLock`, `paddock_proc::presence`, `ProcessId`, `PrivateDir`, known-copies. On a branch: boot id in tool holds
  (`fix/tool-hold-leak`), socket owner locks (`fix/socket-live-owner`). **Announced for that branch, not in it at `53548b3a8`:** the shared private claim in `paddock_proc` (P3, P8 and M1 wait for it). Prerequisites this ADR adds: its packages.

## Evidence

**Reproduced** = a test of the named branch failed on unfixed code on macOS, output read for this revision (or, for sockets, the builder's report).
**Not reproducible** = a test was written and passed. **Not measured** = nobody saw it fail. Only the first two are facts. A repro injects the pid table,
the clock or the interleaving, so it shows that the code loses the state, not how often.

| # | Row | Standing | Package |
|---|---|---|---|
| E1 | Debrief: a safe-mode start after a crash sweeps the store the recovered session reopens | **reproduced** | P1 |
| E2 | Debrief: `--new-instance` deletes a recovered store main has open | **reproduced** | P1 |
| E3 | Debrief: `restart_app(safe_mode = true)` sweeps the store of the session it was started for | **reproduced** | P1 |
| E4 | The same restart with `safe_mode = false` | **not reproducible** | none |
| E5 | Debrief: `auto_clean_stores` (off by default) removes another instance's idle open store | **reproduced** | P1 |
| E6 | Debrief: extracted bundle over 7 days, of a live separate instance | **reproduced** | P1 |
| E7 | Debrief: browser profile over 24 h in use (logic only, no real browser) | **reproduced** | P2 |
| E8 | debrief-agent lock: empty file taken over; two takers; 1 s start difference (injected; whether Linux gives it is not measured); drop removes another's file | **reproduced**, 4 of 4 | P3 |
| E9 | throttle status row: a killed queued child hides the row from cap and stall watch | **reproduced**, both | P4 |
| E10 | sccache `start.lock`: a running start over 2 minutes loses its lock, the launcher starts twice (effect small: the second server start fails on the port) | **reproduced** | P5 |
| E11 | `./dev` toolchain lock: two takers, unsignallable owner, TZ | **reproduced**, 4 of 4 (run 2026-12-01, the stamp test included) | P6 |
| E12 | `recorded_presence` callers and record resolution: two pure tests (whole milliseconds never judged gone; whole seconds judged gone off Linux) | **not measured** (written, not yet run); reading found no shipped whole-second caller | none |
| E13 | Debrief: a separate instance that reopens main's store and then opens something else deletes it (`retire`, engine/mod.rs:413, through the `Scratch` kind of workspace_commands.rs:826) | **not measured**, found by reading now | P1, its test first |
| E14 | debrief-agent: a crashed run stays `Running` and is protected from retention for ever (a leak) | **not measured** | P7 |
| E15 | `dev wait` lock: a slow taker's `.take` is removed after 5 s | **not measured** | P8 |
| E16 | `prune_instances` under a Linux clock step | **not measured** | P9 |
| E17 | `recorded_presence` under a Linux clock step | **not measured**; cannot be without stepping a runner's clock | P10, its pure test first |
| E18 | Sockets: paddock-ipc and Pitcrew take a live owner's socket or folder | **reproduced** (builder's report), fixed on `fix/socket-live-owner` | **outside this ADR** |
| E19 | Tool holds: one Linux pid-namespace inode on every kernel | fixed on `fix/tool-hold-leak` by boot id plus namespace | outside |
| E20 | Pitcrew A17: adoption by pid and binary path | no loss found; see [A17](#not-changed) | none |

E1 to E3, E5 and E8 are in released code: `git tag --contains` of the commit that added `sweep_scratch` and the code at `debrief-v1.0.0`, `v1.0.1`
and `v1.1.1` show it (`auto_clean_stores` too; the exclusive-create lock at v1.0.0 and v1.1.1). E6 and E7 are in **no** tag. What E1 to E5 cost: the store is
imported again from its sources. Data is lost only when the sources are gone, or for what exists only in the store.

## The rule

**A free lock or a dead pid proves that the holder is gone. It does not prove that the state is disposable**, and the question belongs to whoever
knows what else wants the state. So: (1) one process class sweeps, with a keep set that covers every instance; (2) mutual exclusion is a kernel
lock on a file outside anything swept; (3) when a pid is alive, a sweep keeps, whatever the start time says; (4) a lock is taken settled (five checks, as `InstanceLock::claim`),
a sweep takes one look or none, and a lock file is private to its account or not used; (5) an identity that crosses machines names the boot and the pid namespace,
or it is judged by age only.

## Contracts of the primitives, and what they meet here

| Primitive | Contract, file:line | What it meets | Use |
|---|---|---|---|
| `InstanceLock::claim` | `crates/paddock-proc/src/instance.rs:71,96-112`: makes the parent folder, opens read+write+create with the **default mode, follows links**, never unlinks, no inode check. Held only after 5 checks 100 ms apart (`:24`). Only `ErrorKind::Unsupported` is `Unsupported` (`:132-139`); ENOLCK, EIO, EACCES are `Err` | debrief-agent `state_dir/locks` (default `<outputDir>/.debrief-agent/locks`, config.rs `state_dir`); owner SYSTEM, root or the user, or a share, as the administrator configured. `<git common dir>/paddock/waits` and the disk tool's own folder: the developer's, default mode | P3, P8. Not for Debrief stores |
| **Shared private claim** (coordinator, 2026-12-01: being added to `paddock_proc` on `fix/socket-live-owner`; no code there yet, so **no file:line and its contract is not read**) | announced: folder check, `O_NOFOLLOW`, `fstat`, then the lock on **that same descriptor**. This ADR designs no second one. A package may start only when the landed code shows: the checked descriptor is the locked one; the held inode is compared with its path; "refused" is told apart from "held", "unsupported" and "error"; on Windows others cannot **read** the file | as the row above | P3, P8, M1 |
| `PrivateDir` | Unix: folder owned by this uid, parent owned by it or root and **not group-writable unless sticky** (`private/unix.rs:244`). Windows: owner exactly **this account** (`private/acl.rs`, `owner_check`). `dir.rs:178-183` runs both | `/var/run/dyno-helper` 0755 root, parent `/private/var/run` `drwxrwxr-x root daemon` (measured 2026-12-01): **refused**. `%ProgramData%\Pitcrew` as LocalSystem: refused when Administrators own it (ACL not read, no Windows here). `~/Library/Application Support`: expected to pass, not run. An elevated Windows process: refused when Administrators own the folder | in no P package; M1 only, where a refusal means "run without `Owned`" |
| `presence_near` | `identity.rs:173`, slack `:242-244`: **1 s on Linux, 999 µs elsewhere**; a live pid with another start is `Gone` | whole-second records: Debrief and `paddock-startup` markers, debrief-agent `process_start`. 12:00:00.5 recorded as 12:00:00 differs by 500 ms: `Gone` | never with those. Allowed with µs records (profile names, wait-lock records) |
| `recorded_presence` | `identity.rs:193,247`: `Gone` when the holder started after `written_ms` plus the same slack | file mtimes and ms stamps. Forward clock step on Linux moves the start of a live process: `Gone` | no new use; P10 |
| `paddock_proc::presence` | `tree.rs:531`: `Gone` only when the OS says no such process, else `Running` or `Unknown` | any pid; a reused pid reads `Running` | P2, P4, P9, P10: errs towards keeping |
| Keep list | `lifecycle.rs:375,387`: sessions of **this** scope only; `instances/*` are not listed | a separate instance's is empty after start; main's misses every separate one | P1 makes main's cover all and stops everybody else |
| Single instance | `lib.rs:558-574`: plugin first, only when `single`; `SingleInstance(bool)` is the **wish** (`instance.rs:75,179`), true for a process that got past the plugin. `relaunch` releases it before the spawn (`lifecycle.rs`, `relaunch`) | two mains overlap for moments at a restart. The old one's own stores have a live pid; its adopted ones are named by its saved sessions | P1 relies on it. Whether the plugin can fail open is not measured |
| known-copies | header of `docs/known-copies.toml`: `delete_by` is a **tag**, a reached one is a **warning**; for owner `paddock` it is `vX.Y.Z` | `run-lifecycle` and the Chromium copy: both `debrief-v1.2.0` already | P1, P2, P9 touch copies: rule 55 |
| boot id | tool_cache.rs on `fix/tool-hold-leak`, `boot_id`, `compose_namespace`: Linux `boot_id`, macOS `kern.bootsessionuuid`, hex only, plus the namespace inode; either unreadable gives `0`, age only. Windows: none | unique per boot, so it names machine **and** boot. A VM resumed twice from one memory snapshot repeats it (not measured, accepted) | M1 uses this function, moved |

### Facts about the platform (from the socket security review)

Found **by reading vendor sources**, relayed by the coordinator on 2026-12-01; not run and not fetched again for this revision.

| Fact | What follows here |
|---|---|
| systemd removes a `RuntimeDirectory` when the service stops, also after a refused start | no lock of this ADR is in a runtime folder: P3 is in the agent's persistent `state_dir`, P6 in `RUSTUP_HOME`, P8 in the git common folder. The held inode is compared with its path |
| `LockFileEx` needs only **read** access | a lock others can read is a denial of service for a SYSTEM or root process. P3 locks only through the private claim; a folder it refuses gets **no** kernel lock (D5) |
| macOS: a full `AF_UNIX` backlog answers `ECONNREFUSED` | "refused" is not "dead". No package here judges by a connect. `answers()` at `53548b3a8` reads it as nobody; that is the socket branch's to settle |
| Windows may release a lock some time after a crash | a dead owner can look held. P3: that run is skipped and the next one runs. P6: waits inside its bound. P8: reports held. M1: keeps. Nothing is deleted or taken on it |
| A test that asserts only the outcome stays green when one of two guards is deleted | [Guards](#guards): one test per guard, each shown red with **only that guard** removed |

## Common practice (ER-37)

systemd-tmpfiles ages folders from **one** place and skips what is locked
([tmpfiles.d](https://www.freedesktop.org/software/systemd/man/latest/tmpfiles.d.html)); Nix has one collector and roots every client registers
([gc.cc](https://raw.githubusercontent.com/NixOS/nix/master/src/libstore/gc.cc)); daemons hold a kernel lock for life
([flock(2)](https://man7.org/linux/man-pages/man2/flock.2.html)); a Windows temporary file uses `FILE_FLAG_DELETE_ON_CLOSE`
([CreateFileW](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew)). All four were read for revision 2 and not fetched
again. "One sweeper, everybody registers" is P1; Debrief already does it for bundles and profiles (`app_dirs.rs:159`).

| Option | Days | Judgement |
|---|---|---|
| A. The reproduced rows only (P1 to P6, reviews) | 5.5 to 9.25 | **cheapest complete answer to what is known to happen** |
| B. A plus the unmeasured rows and the check (P7 to P12) | 8.5 to 15.25 | recommended; a package whose first test passes is dropped |
| C. B plus the module (M1, M2) | 14 to 24.75 | the full scope; not recommended now |
| D. A kernel lock per Debrief store (revision 2) | +1 to 1.5 over P1 | rejected: it needs a lock folder outside the swept root, settled adoption, the held lock passed to `retire`, a lock for `unpack_root` and an answer for old stores; P1 removes every reproduced row with none of it |

## Packages

Each stands alone. "Test first" must be red before the fix. If a **not measured** row's test passes on unfixed code, stop, report "not reproducible", delete the
package. The repro tests are cherry-picked from `test/live-loss-repros`. Days are agent-days with tests and hand-back; **(guess)** marks a wide guess.

### P1. Debrief: only the main instance sweeps, and its keep set covers every instance (E1, E2, E3, E5, E6, E13)
- **Files:** `apps/debrief/app/src-tauri/src/{lib.rs, lifecycle.rs, storage.rs, engine/mod.rs, workspace_commands.rs, share.rs}`.
- **Do:** (1) `lib.rs:657-664` calls one new function `start_up_store_sweep(&life, &root, config)`. It returns at once, with a log line, unless the scope is
  `Main`; else it runs `sweep_scratch` then `auto_clean_stores`. (2) `storage_stores_clear` (`storage.rs:298`) refuses in a separate instance in the
  words of `storage/plan.rs:224`. (3) `Lifecycle` keeps the data root. In `Main` scope `session_stores` and `session_sources` return the union of main's
  `sessions` and `recovered`, of `instances/*/sessions` and `instances/*/recovered`, and of `instances/*/adopted-stores`; a separate scope lists only its own, as today.
  Correct the doc comments that say separate sessions are not listed. At most 256 instance folders are read; more than that, or an unreadable folder, and both answer `None`:
  no store sweep runs, Storage clear refuses, and `init_bundles_root` (share.rs) passes `main_instance = false`, each with a log line. (4) `open_project_file_in_job`: in a separate instance, when the store is below the scratch root, append its path to
  `<own instance folder>/adopted-stores` (one per line) **before** `reopen`; if that write fails, do not reopen, import instead. Open it as
  `StoreKind::Project` unless the pid in its name is this process, so `retire` never deletes a store this instance did not make. (5) `sweep_scratch` and
  `clear_unused_for` read the keep set again before each removal (pass a closure).
- **Test first:** the four store repros and the bundle repro. The store tests call `start_up_store_sweep` instead of `sweep_scratch` or `clear_unused_for`;
  nothing else in them changes. New: `a_separate_instance_never_deletes_a_store_it_reopened` (E13), `main_keeps_the_store_a_live_separate_instance_adopted_before_its_first_autosave`,
  `an_unreadable_instances_folder_stops_every_sweep`, `storage_clear_is_refused_in_a_separate_instance`. Control: `restart_without_safe_mode_...` stays green.
- **Old against new:** a sweep runs only at start, so no old code sweeps once the app is updated; an old process has swept already. No transition.
- **Left:** a user who only ever starts separate instances keeps old stores. Between reading the keep set and removing one folder an instance can still adopt
  it, if no session of main names it: accepted. Rule 55: the canonical `paddock-startup` has no stores, so its waiver line is "no such mechanism there".
- **Size:** 1.5 to 2.25.

### P2. Debrief: a browser profile carries its owner (E7)
- **Files:** `apps/debrief/crates/chromium-driver/src/launch.rs:245`, `apps/debrief/app/src-tauri/src/browser/mod.rs:217-243`.
- **Do:** name the folder `chromium-driver-<pid>-s<start µs, 0 when unknown>-<random>`, still made by `tempfile`. The sweep (main only, over 24 h) also skips a name with a pid
  whose `paddock_proc::presence` is not `Gone`. Use `presence`, not the canonical's `presence_near` (`paddock-chromium/src/launch.rs:464`): on Linux that one
  can call a live owner gone; the 24 h stay as the second condition. A name without a pid goes by age as today. `paddock-proc` is already a dependency.
- **Test first:** the profile repro with the new name and this process's pid (its random name has no owner, so no fix could keep that one); plus
  `a_profile_of_a_dead_owner_over_a_day_goes`, `an_unreadable_process_table_keeps_every_owned_profile`, `an_old_name_goes_by_age`.
- **Children:** a browser that outlives its dead owner by a day can lose its profile. Nobody uses it then; `paddock_proc` ends it with its owner.
- **Old against new:** profiles of a process from before the update keep the age rule. Entry: the Chromium copy in known-copies, `debrief-v1.2.0`, unchanged.
- **Size:** 0.5 to 0.75.

### P3. debrief-agent: a kernel lock held for the run (E8)
- **Files:** `apps/debrief/crates/debrief-agent/src/lock.rs`, its `Cargo.toml` (add `paddock-proc`) and lockfile.
- **Prerequisite:** the shared private claim, landed, with the four properties of its contract row. Until then P3 does not start.
- **Do:** `acquire` makes `<dir>` 0700 on Unix when it is missing (an existing one is not changed), then takes the private claim on `<dir>/<safe schedule>.run` and keeps it in `RunLock`. *Held*: read the
  record for the pid and time (pid 0 when unreadable), return `LockError::Held`. *Error*: `LockError::Io`, the run is skipped as today. *Refused* (folder or file not
  private to this account) or *unsupported* (share): one warning with the reason, then today's code as it is, without a kernel lock and without `"kernel": true`: what works today keeps working, and E8
  stays there. With the lock held, read `<safe schedule>.lock`: absent: write it. With `"kernel": true`: its owner is gone, replace it. Without it
  (an old agent's, or one that had no kernel lock): held when the pid is alive and the recorded start is missing or within **2 s**, or the look is `Unknown`; **empty and younger than 10 s** is held (somebody is
  writing it); anything else is replaced. The new record carries `"kernel": true`, which an old agent ignores when it reads the file and refuses by pid. `Drop` removes the record only when its
  text is still ours, then lets the lock go.
- **Accounts mix safely:** SYSTEM with the kernel lock and an administrator's `once` that is refused it both read the record and judge it by pid, in both orders.
- **The folder and ER-38:** where an account can only **read** the folder, a kernel lock on a readable file would let it stop every run, which it cannot do today. Hence the private claim or none. Where it can write, it can
  stop a schedule today by planting a record with a live pid; unchanged. The lock authorises nothing.
- **Test first:** the four repros of `lock.rs`, unchanged. New: `an_old_agents_live_record_refuses_a_new_agent`, `an_old_agent_refuses_a_new_record` (keep the old
  `is_alive` in the test), `a_share_that_cannot_lock_runs_as_before`, `a_refused_folder_runs_as_before_without_a_kernel_lock`, `a_lock_error_skips_the_run`, `garbage_is_taken_over`.
- **Transition:** none to end: the record is the holder information and the fallback for good. `.run` files stay, one per configured schedule.
- **Size:** 1.25 to 2.25.

### P4. The status reader closes a dead child's wait (E9)
- **Files:** `crates/paddock-run/src/status.rs:133-182`, `tools/paddock-dev/src/pre_push/exec.rs:1245-1262,1513-1520`.
- **Do:** `Summary::close_gone(&mut self, gone: &dyn Fn(u32) -> bool, seen: &mut BTreeMap<String, u64>, now_ms)`: for each waiting id `<pid>-<agent>` (split at the first `-`; an id that does not parse keeps
  waiting) with `gone(pid)`, remove it and add `seen.entry(id).or_insert(now_ms) - queued_at` to the closed seconds. `exec.rs` passes
  `paddock_proc::presence(pid) == Gone`, with one `seen` map per row for both call sites. Not `recorded_presence` (E17). A reused pid keeps waiting, as today.
- **Test first:** the two `exec.rs` repros. New in `status.rs`: `a_gone_waiter_stops_growing_at_first_sight`, `unknown_keeps_waiting`, `a_live_waiter_without_a_throttle_record_keeps_waiting`.
- **Size:** 0.5 to 0.75.

### P5. sccache shim: the start lock names its owner (E10)
- **File:** `tools/paddock-dev/src/local_sccache.rs:706-712` (`shim_text`) and the start of `sccache env`.
- **Do:** after `mkdir` write `$$` to `start.lock/pid`. A lock with a pid file is stale only when `kill -0` fails (same user by construction: the folder is in the user's
  home); one without goes after 2 minutes as today. Release: remove the pid file, `rmdir`. `sccache env` started by hand removes a lock whose
  pid is gone. An old shim cannot remove a lock with a file in it (`rmdir` fails), so it runs plain rustc. Two takers of a dead lock can still start the launcher twice: harmless
  ("Address in use" is handled, `already_running`). A reused pid leaves compiles uncached until that process ends.
- **Test first:** the repro. New: `a_dead_starters_lock_is_taken`, `an_old_lock_without_a_pid_goes_after_two_minutes`.
- **Size:** 0.25 to 0.5.

### P6. `./dev` toolchain lock (E11)
- **File:** `dev:47-75` and its release calls.
- **Do:** (1) judging: a live owner is one `ps -p <pid>` lists, also when it may not be signalled; a record with a third line `flock` is dead when we hold
  the kernel lock, whatever its pid; a record without it is dead only when its pid is gone (the stamp is no longer compared). (2) Before the `mkdir` loop, `exec 9>>"$_lk.flock"` (made under `umask 077`, so another account can neither read nor lock it) and `perl -MFcntl=:flock` on
  descriptor 9, `LOCK_EX|LOCK_NB` once a second up to `PADDOCK_DEV_TOOLCHAIN_TIMEOUT`, then today's `::error::`. Any other lock error, or no `perl`: one warning, then the `mkdir` path
  alone. (3) `release` removes the folder only when line 1 is `$$`, then `exec 9>&-`; every failure return after the open also closes 9, so no build or
  daemon started later inherits it. `rustup` inherits it on purpose: an orphaned install still holds it. (4) The stamp is still written, unchanged, for old scripts.
- **Test first:** the two-takers, unsignallable-owner and live-owner-under-another-TZ repros. The stamp-equality repro is dropped: the stamp stops being an identity. New:
  `an_orphaned_install_still_holds_the_lock`, `nothing_started_after_release_has_descriptor_9`, `without_perl_the_old_lock_works`.
- **Windows:** whether Git for Windows' `perl` can lock an inherited descriptor is not measured. The package's first step is that test; if it fails, Windows keeps (1) and the `mkdir` lock.
  **Proposed amendment, 27 December 2026 (roadmap 1778):** it can, but such a lock counts inside one copy of Git only, and CI jobs use copies of their own. "Dead when we hold the kernel lock" then
  took over from a living owner (3 of 3, run 12774). So on Windows neither (1), (2) nor the `mkdir` record is used: the whole install runs under a lock that Windows keeps
  (`dev`, `toolchain_under_lock`), held by a program that lives as long as the install. macOS and Linux keep P6 as written.
  **Proposed amendment, 29 December 2026 (roadmap 1855):** the wait has no end of its own any more and `PADDOCK_DEV_TOOLCHAIN_TIMEOUT` is gone: an install may take as long as it
  takes, and a line each minute says who is waited for. Today's `::error::` is left for a lock folder that cannot be made, one in which no name can be written (it is taken
  away again) and one that named nobody at 60 looks in a row: its run was cut off between the two steps, and nobody can say whether an install goes on, so it stays.
- **Transition:** none to end: the `mkdir` record is the fallback without `perl`.
- **Size:** 1 to 1.75 (guess).

### P7. debrief-agent: a crashed run can be pruned (E14, after P3)
- **Files:** `job.rs:39,128`, `retention.rs:66`. `apply` takes `sole_runner: Option<&str>`: `Some(schedule)` when this run holds P3's **kernel** lock. A `Running` manifest of that schedule
  (`RunSummary.schedule`, run.rs:236) whose id is not `current` is then not protected: nobody else can be running it. No pid goes into the manifest, so nothing is compared. On a share without locks: `None`, as today.
- **Test first:** `a_crashed_run_of_the_schedule_whose_lock_we_hold_can_be_pruned`; control `another_schedules_running_run_stays`.
- **Size:** 0.25 to 0.5.

### P8. `dev wait` and the disk cleaner: a kernel lock around the takeover (E15)
- **File:** `tools/paddock-dev/src/wait_lock.rs`. `acquire` holds the shared private claim (prerequisite, as P3) on `<dir>/acquire.kernel` for its own steps only, one file per folder, never removed. The record
  stays the lock and the source of `Held{pid}`; the `.take` file is still made for old binaries, and a new one removes a stale `.take` only while it holds the kernel lock.
  Refused or unsupported: today's code, one warning. Held or an error: return `Held{pid: 0}` (the waiter reports and exits, nothing is removed). Callers pass
  `presence_near` (µs records). Also used by `disk/self_clean.rs:162`.
- **Test first:** two takers with the second run from the `presence` hook; `a_stale_take_is_not_removed_while_the_kernel_lock_is_held_elsewhere`. **Transition:** none to end.
- **Size:** 0.5 to 1 (guess).

### P9. `prune_instances`: a live pid keeps the folder (E16)
- **Files:** `crates/paddock-startup/src/lifecycle.rs:253` and Debrief's copy `lifecycle.rs:249` in one change (rule 55, `run-lifecycle`, `debrief-v1.2.0`).
- **Kind:** `instances/<pid>/` is **disposable**: `lifecycle.rs:28` says it is never offered for recovery. No lock, in or beside it, is needed.
- **Do:** remove only when the look at the pid in the **name** is `Gone` (or it is our own pid, as today). The start time is no longer read for this; a reused pid keeps a small folder until it is free. `previous_run` is unchanged: a marker
  is information and nobody sweeps it.
- **Test first:** `a_start_time_that_moved_keeps_a_live_instance` (both copies). The stale-folder test changes: the reused-pid case is now kept.
- **Size:** 0.25 to 0.5.

### P10. Deleting callers of the recorded start (E17)
- **Files:** `heavy_install.rs:229`, `pre_push/exec.rs:1040`, `tool_cache.rs` (after `fix/tool-hold-leak` lands); not `crates/`. Where a file is **deleted** on `recorded_presence == Gone`, on Linux only and while
  `paddock_proc::presence(pid)` is not `Gone`, also require an age over 7 days (`FOREIGN_HOLD_MAX_AGE_MS`, moved to one place). Why not plain "keep": in a container
  small pids are always alive and files would pile up. Kills stay exact.
- **Test first:** one pure test per caller with an injected "running, started later": kept under a week, removed over it; the other systems unchanged.
- **Size:** 0.5 to 0.75 (guess).

### P11. Identity leaks A9 and A15 (leak only, both keep when in doubt)
- A9: the ETW session name gains `-s<µs>`; the sweeper (`debrief-etw/src/session.rs:174`) judges a name without it as today and one with it by `presence`, then by start with a 2 s window. A15:
  the two Pitwall readers (`debrief-ai/.../discovery.rs:194`, `paddock-pitwall/src/discovery.rs:87`) keep their pid look; a comment says why. `startedAt` is **not** used: its resolution is not declared.
- **Test first:** `a_reused_pid_does_not_keep_an_etw_session`, `an_old_name_is_kept_while_its_pid_lives`. **Size:** 0.5 to 0.75 (guess: Windows).

### P12. Rule, lessons, narrow check
- Rule 105 (the five lines of [The rule](#the-rule)), one lessons entry. The check is report-only with a review date: in Rust (`syn`), a `remove_dir_all`, `remove_file` or
  `safe_remove` in a function that also judges a bare pid or a recorded start without `Gone`; `create_new(true)` on a name ending `.lock` or `.take`. Its blind spot (the judgement made in another function) is written with it.
- **Test first:** a positive control per pattern; a run on unfixed `sweep_scratch` and `acquire` that flags both. It removes nothing; its justification is the reproduced rows above. **Size:** 0.75 to 1.25.

## Guards

Every guard has its own test. The builder deletes the guard alone, sees **that** test red, restores it, and puts the red output in the hand-back. An outcome test does not count. Tests not named in the package are new.

| P | Guard deleted | Test that goes red |
|---|---|---|
| P1 | scope check before `sweep_scratch` | `a_safe_mode_start_...` (E1), with `auto_clean_days` 0 |
| P1 | scope check before `auto_clean_stores` | `auto_clean_is_not_reached_in_a_separate_instance` (calls the clean step with the scope; the store name has a dead pid) |
| P1 | Storage clear refusal | `storage_clear_is_refused_in_a_separate_instance` |
| P1 | union for stores; for sources; `adopted-stores` in it | `main_keeps_a_store_only_a_separate_session_names`; the bundle repro; `main_keeps_the_store_a_live_separate_instance_adopted_...` |
| P1 | refusal above the limit; on an unreadable folder | `more_instances_than_the_limit_stop_every_sweep`; `an_unreadable_instances_folder_stops_every_sweep` |
| P1 | adoption written first; failed write means import; kind `Project` | `the_adoption_is_on_disk_when_reopen_is_called` (hook in the host); `a_failed_adoption_write_imports`; `a_separate_instance_never_deletes_a_store_it_reopened` |
| P1 | keep set read again before each removal, scratch and clean | `a_session_saved_during_the_sweep_keeps_its_store`, one per function |
| P2 | pid in the name; presence check; age check; `Unknown` keeps | `a_new_profile_names_this_process`; the repro; `a_dead_owners_young_profile_stays`; `an_unreadable_process_table_keeps_every_owned_profile` |
| P3 | kernel lock | `with_the_record_removed_a_second_run_is_still_refused` |
| P3 | record: live pid; 2 s; `Unknown`; empty and young | `an_old_agents_live_record_refuses_a_new_agent`; the one-second repro; `an_unreadable_table_holds_an_old_record`; the created-not-written repro, each with the `.run` lock free |
| P3 | `kernel: true` read; drop compares the text; refused and unsupported take no lock | `a_dead_kernel_record_with_a_reused_pid_is_replaced`; the drop repro; the two `..._as_before` tests |
| P4 | `Gone` only; parse refusal; `seen` map; each of the two call sites | `unknown_keeps_waiting`; `an_id_without_a_pid_keeps_waiting`; `a_gone_waiter_stops_growing_at_first_sight`; the cap repro and `the_reported_run_time_excludes_only_the_wait_up_to_first_sight` |
| P5 | pid file keeps a live lock; a dead pid frees it; old lock by age | the repro; `a_dead_starters_lock_is_taken`; `an_old_lock_without_a_pid_goes_after_two_minutes` |
| P6 | `flock`; `ps -p`; the `flock` line; release ownership; `9>&-`; `umask` | `with_the_folder_removed_a_second_install_still_waits`; unsignallable owner; `a_dead_flock_record_with_a_reused_pid_is_taken`; `release_leaves_another_owners_folder`; `nothing_started_after_release_has_descriptor_9`; `the_flock_file_is_0600` |
| P7 | same schedule; not the current run; only with the kernel lock | `another_schedules_running_run_stays`; `the_current_run_stays`; `without_the_kernel_lock_a_running_run_stays` |
| P8 | kernel lock; `.take` removal only under it; near comparison | two takers; `a_stale_take_is_not_removed_while_...`; `a_start_a_few_microseconds_off_is_the_same_waiter` |
| P9 | `Gone` only, in each copy | `a_start_time_that_moved_keeps_a_live_instance` and `pruning_keeps_every_folder_when_the_process_table_cannot_be_read` (exists), per copy |
| P10 | alive check; age; Linux only | per caller, three pure tests |
| M1 | each compare, each refusal, the boot check, the one look | one test per line of its list, the second compare apart from the first |

## Not changed

- **Pitcrew A17.** Today: pid **and** executable path (`supervisor.rs:446-447`, `probe.rs:170`). Revision 2's "only on a match of the start time" would have left a busy runner unmanaged after an upgrade, because `state.json` has no start
  (`pitcrew-core/src/state.rs:49`). A second runner is also refused by `launch` (`supervisor.rs:764`, `running_runner`, which counts an unreadable command line as a runner). A reused pid that runs the same binary in the same
  folder **is** a runner of that folder. No start time is added, so no upgrade and no clock step can launch a second one. A test guards it: `an_old_state_without_a_start_adopts_and_never_launches_a_second_runner`, on the socket branch or the next
  Pitcrew change.
- Markers (A3, A6, A11) are read, never swept. Sockets, Dyno's helper and Pitcrew's folder locks: `fix/socket-live-owner`, where the lock path, owner, mode, two-lock order and the connect probe for old owners are decided and reviewed.
- Throttle tickets, worktree locks and kept folders: not touched.

## Stop point: is the module worth building?

`Owned` would give disposable folders (A12, A13, A14, S18, S20, S21, paddock-dev row 15) one lock-backed record and one sweep. **No reproduced row needs it**, and
with E6 and E7 fixed by P1 and P2 no known live-loss row of any standing does.

- **For:** one implementation instead of several sweepers; leaks end on every OS; the next app does not invent another pid-in-a-name scheme; the class has been seen more than ten times (ER-21).
- **Against:** it removes leaks only, and **nobody has measured how much disk they leak**; most rows have an age sweep; it adds locks, identities and a trust model to code that has none, and this ADR was wrong about exactly such code twice; browser
  profiles (A19, S13) and sockets (A10, S6) cannot use it; on Windows it has no boot identity; the per-row alternative is a few lines each.
- **Recommendation: do not build it now.** Reopen when a leak is measured in GB or the check of P12 finds a third hand-written sweeper. Going past this point needs the user's yes on the total.

If it is built, these are fixed decisions, not options:

### M1. `paddock_proc::owned`
- **Record** `<kind>-<boot>-<nonce>.own`, state `<same>.d` beside it. `boot` = the first 16 hex digits of a hash of the boot id and pid namespace (the function of `fix/tool-hold-leak`, moved); nonce 128 bits. Nothing in the file is read for a decision. A root is an
  `OwnedRoot` on a `PrivateDir` inside the app's own data or cache folder, never `/tmp`, `/var/run` or `%ProgramData%`; refused means the caller runs without `Owned` and logs once. Privileged processes do not use it.
- The checks and the lock are the shared private claim's, not a second implementation.
- **Create:** a new name, private claim (it compares handle and path); write; compare **again**; only then make the state. Different: retry, 8 times.
  **The lock cannot be taken for any reason: `create` fails** and removes its empty record. There is no `locked:false`.
- **Sweep:** bounded; another boot: kept until the kind's `max_age` (also after a reboot, and always on Windows); one look at the lock, no settle; compare; remove state, then record. A state without a record is reported (`orphan_state`) and kept. Counts per reason.
- **Children:** a kind is allowed only when no child process uses the state after the owner is gone. No callback; A19 and S13 stay out. **Sockets:** A10 and S6 stay out: kind, boot and nonce leave too little of the 100 bytes of `sun_path` (`endpoint/unix.rs`, `MAX_SOCKET_PATH`), and
  the fallback is `/tmp`.
- **Test first:** `a_killed_owners_state_goes_and_a_live_ones_stays`; then two sweepers in both orders, a sweeper between every two create steps, a crash after every step of create and release, another boot, lock errors, a link, a foreign uid, a wide mode, a budget test (N lock calls, 0 waits), and a control without the lock check that goes red.
- **Size:** 3.5 to 6 (guess).

### M2. Adoption, one commit per row
- A12 symbol `.part`, A13 exports, A14 redacted copies, S18, S20, S21, row 15. Each row names who else might reopen the state ("nobody", with the file:line that shows it), and its test is a killed owner. **Transition:** old names keep their sweep until `debrief-v1.3.0` (apps) or `v0.4.0` (tools), entries in
  known-copies, whose reached tag only **warns**; the removal is the last commit of M2, so nothing depends on the warning. S19 and S22 are single files: `FILE_FLAG_DELETE_ON_CLOSE` on Windows, no record.
- **Size:** 1.25 to 2.25 (guess).

## Estimate

| Part | Low | High |
|---|---|---|
| Reproduced: P1 1.5-2.25, P2 0.5-0.75, P3 1.25-2.25, P4 0.5-0.75, P5 0.25-0.5, P6 1-1.75 (guess) | 5 | 8.25 |
| Review of it (one round; P3 runs as SYSTEM, so a second for P3) | 0.5 | 1 |
| **A. after the reproduced rows** | **5.5** | **9.25** |
| Unmeasured: P7 0.25-0.5, P8 0.5-1, P9 0.25-0.5, P10 0.5-0.75, P11 0.5-0.75 | 2 | 3.5 |
| P12 | 0.75 | 1.25 |
| Review of it | 0.25 | 1.25 |
| **B. at the stop point** | **8.5** | **15.25** |
| M1 3.5-6, M2 1.25-2.25, two review rounds 0.75-1.25 | 5.5 | 9.5 |
| **C. full scope** | **14** | **24.75** |

Approved: **14 to 18** (a guess, user). C starts at its bottom; its high end is 6.75 days over and needs the user's yes. B is under or inside it, A well under. Firm: P1, P2, P4, P5, P7, P9, P12. Guesses: the rest (P3 and P8 depend on a claim nobody has read yet) and the reviews. Not counted: the
socket branch and `fix/tool-hold-leak` (their own work), and release CI (rule 54: P1 to P3 and P7 change what Debrief ships).

## Decisions

All **Proposed: coordinator**. **D1** the five-line rule. **D2** only the main instance sweeps (P1), no lock per store. **D3** P1 to P6 first, in that order, each on its own branch; P4 to P6 may pass P3 while it waits for the private claim. **D4** an unmeasured row whose test passes is dropped.
**D5** debrief-agent's kernel lock is private or not used; a refused folder keeps today's record. **D6** A17 and the markers unchanged. **D7** no transition with an end outside M2. **D10** one test per guard, shown red alone. **D8** stop before M1; not built without the user's yes and a measured leak.
**D9** which Debrief release carries P1 and P3 (1.2, or a 1.1.x fix): the released losses make this the user's question.

## The 23 findings of the second review

| # | Finding | Answer |
|---|---|---|
| 1 | Lock folder inside the swept root | No store locks at all (P1, D2). `.run` and `acquire.kernel` are in folders nobody sweeps |
| 2 | Per-instance keep list; safe mode sweeps | P1 (1) and (3); E1 to E3 are its tests |
| 3 | `PrivateDir` refuses the real folders | Contract row; no P package uses it. Sockets: own branch, which also has to leave the systemd `RuntimeDirectory` |
| 4 | Seconds against sub-second slack | `presence_near` barred from seconds records; P9 does not compare starts; P3 uses 2 s, for old records only |
| 5 | `instances/<pid>` kind and lock | Disposable, no lock (P9) |
| 6 | One lock, two resources (Pitcrew) | Outside: data then socket lock, endpoint bound before the supervisor, on `53548b3a8` (read); its security review is open |
| 7 | Agent folder and trust | P3: private claim, or none and today's record; held, refused, unsupported, error and two accounts each decided |
| 8 | A17 could start a second runner | Unchanged; guard test; `running_runner` refuses (the reviewer's "launches a second copy" would be a refused start) |
| 9 | Two missing rows | E6 in P1, E7 in P2 |
| 10 | `recorded_presence` and the clock step | P2, P4 and P9 do not use it; P10 for the deleting callers; not measured (E17) |
| 11 | Adoption without settle | No adoption lock; P3 and P8 use the settled claim; M1's sweep one look |
| 12 | WP-2 buildability | Moot without locks; E13 covers `retire`; `unpack_root` stores carry the live pid and are swept only by main |
| 13 | WP-3 details | P7 without a pid in the manifest; old agent refused by the record P3 keeps writing |
| 14 | Undated transitions | Designed away (P3, P6, P8 keep the record for good); M2 alone has tags |
| 15 | Descriptor 9, perl wait, ENOLCK | P6 (2) and (3). The shim needs none: no descriptor (P5) |
| 16 | `children` cannot be answered | Kinds with children excluded; callback dropped (M1) |
| 17 | Socket path length | A10 and S6 out of the module |
| 18 | `locked:false` | Removed: create fails. Second `fstat` after the write; `orphan_state` |
| 19 | Estimates, review rounds | Re-added above, totals before P1; second round for P3 and M1 |
| 20 | WP-7 hex, half-unreadable, Windows | Done on `c1bc4feed`: hex only, `0` when half-unreadable, Windows age only |
| 21 | S7 transition and uninstall | Outside: a connect probe and the lock file's removal are on `53548b3a8`; the probe reads macOS `ECONNREFUSED` as dead, which the review says is wrong: open there |
| 22 | `Held{pid}` source | The record stays (P8) |
| 23 | Unbounded lock files | One per schedule (P3), one per folder (P8), one per pin (P6), none per store |

## Risks

- P1 relies on the single-instance plugin; if it ever lets two mains run, both sweep with keep sets that cover both, and own stores have live pids.
- Repros inject state. E7 was not seen with a real browser, E8's third case not on Linux, nothing on Windows.
- Debrief's copies go at `debrief-v1.2.0`; P2 and P9 patch code that the adoption deletes, and the adoption must keep the behaviour (its tests move with it).
