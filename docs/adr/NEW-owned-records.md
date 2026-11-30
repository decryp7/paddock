# NEW. State that only its owner's clean exit removes: an owner holds a kernel lock on its record, and one sweep judges by that lock

- Status: **Proposed** 2026-11-30. Every decision below is **Proposed: coordinator**; D6 (the app work packages) also needs the user's
  yes because it is more than 1 agent-day beyond the tools-only option (ER-37, rule 76). Written for user decision 187 (2026-11-30, in
  chat): design ONE shared mechanism for "state that only its owner's clean exit removes" (ER-21, ER-37, ER-51, rule 53). The number is
  assigned when it lands (AGENTS.md, the `NEW-` rule).
- Date: 2026-11-30
- Related: ADR [0033](0033-processes-by-identity-never-by-a-bare-pid.md) (processes by identity), ADR
  [0031](0031-patience-not-wall-clocks.md) (judged on observations, not on elapsed time), ADR [0112](0112-job-owns-its-processes.md) and
  [0119](0119-every-process-is-held-by-its-handle-and-ends-with-its-scope.md) (start, hold, watch, end), ADR
  [0022](0022-rust-developer-and-ci-tool.md) (the CI kit's slots); docs/lessons.md "A lock that can be reclaimed races; take an OS lock and
  act while holding it" (2026-10-28), "A just-released lock can look held" (2026-10-31), "A cached tool vanished under a long run"
  (2026-11-14), "A pid is not a process" (2026-10-30), "A recorded pid is read once, as an identity or as \"ended\"" (2026-11-15); rules 53,
  55; ER-21, ER-22, ER-33, ER-37, ER-41, ER-42, ER-44, ER-45, ER-51.
- Evidence heads (ADR 0091), read 2026-11-30 and re-read before the commit: `origin/main` = `51f3f1bd4`, read in the worktree
  `owned-adr` checked out at that commit (and through `git show origin/main:<path>` for `apps/` and `crates/`). Unlanded branch read:
  `origin/fix/tool-hold-leak`, tip `22f601d03` (commits `d73540b18`, `0d8179d5a`, `a53116ea9`, `22f601d03`; not an ancestor of
  `origin/main`).
- Shipped code (ADR 0096): `paddock_proc::InstanceLock` is in released code (`7f8fbc3dd` is contained in the tags `dyno-v1.0.0` and
  `dyno-v1.1.0`). No other claim here is about released behaviour. **Mechanisms relied on, on origin/main:** `paddock_proc::InstanceLock`,
  `is_held_settled`, `held_state` (`crates/paddock-proc/src/instance.rs`), `ProcessId`, `ProcessId::recorded_presence`
  (`crates/paddock-proc/src/identity.rs`), `paddock_proc::hint` (`crates/paddock-proc/src/hint.rs`), `std::fs::File::try_lock` (Rust 1.89),
  the `perl` flock idiom of `./dev` (`dev:735-756`), `paddock_testkit::lock::{await_free, await_held}` and C181. **Held on a branch:** the
  namespace-tagged tool holds of `fix/tool-hold-leak`. **Prerequisites this ADR adds:** WP-1 to WP-9.

## The class

**Class: a file, link, folder or lock that stands for a running owner, which only that owner's clean exit removes.** A crash, a kill, a
power cut or a second Ctrl+C leaves it behind, and whoever comes next must decide whether the owner is still there. Every instance below
answers that question its own way: a kernel lock, pid plus start time, a bare pid, the file's age, the folder's age, or not at all. The
wrong answer costs in both directions: a live owner's state is removed (2026-11-10, a cleanup removed a live agent's worktree; 2026-11-14, a
cached tool vanished under a long run) or a dead owner's state is kept for ever (2026-11-30, 588 tool holds since 11-25 kept 1.7 GB, the
`dev` comment on `fix/tool-hold-leak`).

Seen many times; the instances named in decision 187 are rows 1 to 8. The rest were found by a sweep of `origin/main` for writes that
name an owner process (`std::process::id()` in a path or a body, `pid`, `start`, `.lock`, `held`, `owner`, `try_lock`, `create_new`,
`mkdir` locks in shell) in non-test code. Each row says how the record is released on a clean exit and **how a dead owner is detected
today**.

### Already on a kernel lock (the pattern this ADR generalises)

| # | Where (write) | Record | Dead owner detected by |
|---|---|---|---|
| K1 | `crates/paddock-proc/src/instance.rs:71` (`InstanceLock::claim`) | one instance per folder (Dyno's `agent.lock`, `apps/dyno/crates/dyno-agent/src/instance.rs:47`) | kernel lock; `HELD_CHECKS` settles a spawn's descriptor copy |
| K2 | `crates/paddock-slots/src/lib.rs:1-5`, `src/fs.rs` | CI slots `slots/sN.lock` plus `sN.owner`, `sN.live` | kernel lock; the owner record is information only |
| K3 | `crates/paddock-throttle/src/slotfile.rs:1-11`, `src/lock.rs:1-16` | throttle slots `throttle-slotN.lock` plus `.info` | kernel lock; "nothing decides whether a holder is alive, and nothing breaks a lock" |
| K4 | `tools/paddock-dev/src/pre_push/exec.rs:1414-1440` | build-folder lock `build-locks/<dir>.lock`, holder record inside | kernel lock; the record only feeds the wait line |
| K5 | `tools/paddock-dev/src/ci_dev_tool_store.rs:135-160` | the dev-tool store's `.lock` plus owner note | kernel lock |
| K6 | `tools/paddock-dev/src/deps_cache.rs:161,212,352`; `pre_push/kept.rs:133` | the shared npm cache entries; cargo's own locks | kernel lock (shared and exclusive) |
| K7 | `tools/paddock-dev/src/worktree/owners.rs:1-9` | the owner map's `.lock` plus `.holder` sidecar | kernel lock; the sidecar only names the holder (Windows locks are mandatory, so the locked file cannot be read) |
| K8 | `dev:735-756` | the `./dev` build lock `locks/build-<root>-<hash>.lock` | kernel lock through `perl -MFcntl=:flock` (macOS has no flock(1)) |

These are not defects. They are the evidence that the repository already chose this answer for mutual exclusion (lessons.md, 2026-10-28:
"a lock between processes is an OS file lock held by a process that lives as long as the owner ... nothing is reclaimed").

### Judged some other way (the instances to migrate)

| # | Where (write) | Record | Released on clean exit | Dead owner detected by today |
|---|---|---|---|---|
| 1 | `tools/paddock-dev/src/tool_cache.rs:77` (main); `a53116ea9` on `fix/tool-hold-leak` | tool holds `~/.paddock-dev/held/<tool>-<pid>-<nanos>[.<ns>]` (hard links) | `Drop for Held` (:53) | main: **age only**, 7 days (`STALE_HOLD`, :61, `sweep` :101). Branch: pid plus start time within its own pid namespace (`own_namespace`, `sweep_with`), a week for other namespaces, refusals counted (`removed`, `unverified`, `foreign`) |
| 2 | `crates/paddock-proc/src/identity.rs:66` (`ProcessId`) and every kill | stale-pid kills (rule 53, ADR 0033) | n/a | pid plus start time; `Presence::Unknown` is never "gone" |
| 3 | `tools/paddock-dev/src/worktree/note.rs:8` (lock note), `worktree/owners.rs:115` (`reserve`) | git worktree lock (`owner=<role>:<task>`), the owner map's pending reservation | `./dev worktree release`/`drop`; `unreserve` | the owner is an **agent, not a process**: nothing can judge it; `clean` keeps every locked worktree (ER-2). The reservation goes by **age** (`PENDING_TTL`) |
| 4 | `crates/paddock-throttle/src/runner.rs:172-200`, `status.rs:18` | `THROTTLE_STATUS_FILE` lines `queued`/`admitted`/`done`, id `<pid>-<name>` (`runner.rs:210`) | `done` line | **nothing**: a throttle killed between `queued` and `done` stays in `Summary::waiting`; the row watch then counts the rest of the row as queue time (`pre_push/exec.rs:1516-1521`), so neither the row cap nor the stall watch judges it (read, not reproduced) |
| 5 | `crates/paddock-throttle/src/lock.rs:474` (`mark`), `:1048` (`make_ticket`) | queue tickets `pitcrew-heavy.ticket.<us>-<pid>`, `--high` and drain markers | removed by their run | pid plus a record epoch, through throttle's **own copy** of the liveness rule (`src/procs.rs:28-40`, `pid_alive`, 2 s slack, seconds); unreadable tickets by **age** (`unreadable_limit`, `lock.rs:528,543`) |
| 6 | `tools/paddock-dev/src/wait_lock.rs:84-120`, used by `disk/self_clean.rs:162` and `wait.rs:997` | the disk-clean lock and `dev wait` locks `<hex>.lock` (pid, start) | `Drop` if it still names this process (:129) | pid plus start time; takeover by an exclusive `create_new` of `<lock>.take`; an **empty** lock by **age** (`EMPTY_STALE`, 5 s). A reclaimable lock: the shape lessons.md 2026-10-28 forbids |
| 7 | `tools/paddock-dev/src/disk/record.rs:9,51` (`.paddock-owner.toml`), `kept_folders.rs:52` | kept-folder owner records (docs/kept-folders.toml) | `./dev worktree drop`/`clean`, `disk clean` | the owner is an **agent, job or worktree** (`owner`, `link`): judged by the linked worktree's existence, `last_used` age and "a process has a file open" (`worktree/procs.rs`, `disk/orphan.rs:81-104`) |
| 8 | `tools/paddock-dev/src/test_cache/s3.rs:211,302`, `probe.rs:114`, `store.rs:297` | test-cache scratch bodies `<pid>-<i>` and temp records `*.tmp<pid>` | removed after the call, rename | **not judged**: they live in a scratch folder the caller passes. The pass records themselves are content records (`run: local-<pid>` is attribution), **not** owner records: out of the class |
| 9 | `dev:55-76` (`toolchain_lock`) | `RUSTUP_HOME/.paddock-install-<pin>.lock/` (`mkdir`), `owner` = pid plus `ps -o lstart` | `toolchain_lock release` | pid plus start text; **takeover** by `rm -rf` (a reclaimable lock); an empty `owner` waits out the 900 s limit |
| 10 | `tools/paddock-dev/src/local_sccache.rs:709-712` (the rustc shim) | `sccache-run/start.lock/` (`mkdir`) | `rmdir` after the start | **age only**: `find -mmin +2 -exec rmdir` |
| 11 | `tools/paddock-dev/src/pre_push/exec.rs:1059-1062` (`claim_run_logs`) | the push's log folder `owner` file: bare pid, plain `fs::write` | never removed (the folder is pruned) | pid plus the file's mtime (`recorded_presence`, :1040) |
| 12 | `tools/paddock-dev/src/pre_push/mod.rs:143-170,266` | throw-away push worktrees `pp-<pid>-<start>-<sha>` | removed by the run | pid plus start time (`may_be_alive`), start 0 kept |
| 13 | `tools/paddock-dev/src/heavy_install.rs:217-231` | `.download.<pid>` folders | removed by the run | pid plus the folder's mtime (`recorded_presence`) |
| 14 | `tools/paddock-dev/src/ci_isolation/tmpdir.rs:271-290` | CI socket folders `pd-*` with `.owner` = the job folder | job's remove | the owner **folder**'s existence (a lifetime tied to a parent, systemd's runtime-directory shape) |
| 15 | `tools/paddock-dev/src/ci_dev_tool_store.rs:219,225`, `ci_host/host_tools.rs:159,240`, `ci_setup_rust.rs:640`, `local_sccache.rs:911,949`, `deps_cache.rs:279`, `mutants_gate.rs:974`, `heavy_tool.rs:91` | pid-named temp, `.part`, `.gone`, staging and scratch paths | removed or renamed by the run | **mostly nothing** (a crash leaves them; some are under a folder another sweep owns) |

Apps (sweep of `apps/` on `origin/main`, by a read-only agent; rows A8, A16 and A18 re-read by me):

| # | Where (write) | Record | Dead owner detected by today |
|---|---|---|---|
| A2 | `apps/dyno/crates/dyno-agent/src/discovery.rs:43` | `agent.json` (endpoint, token, pid, `started`) | a hint (rule 53): `of_recorded`, `remove_if_same`, and the agent lock K1. Correct |
| A3 | `apps/dyno/app/src-tauri/src/lib.rs:669`, `dyno-agent/src/cli.rs:293` (`paddock_startup::run_marker`) | `run-app.marker`, `run-agent.marker` (`<pid> <start>`) | pid plus start time; used only to say "the last run died". Correct |
| A5 | `apps/debrief/crates/debrief-agent/src/lock.rs:117-121` (`create_new`) | `locks/<schedule>.lock` (pid, `processStart`) | pid plus start through **its own sysinfo probe**; a record without `processStart` by **bare pid** (:154). A reclaimable lock |
| A6, A7 | `apps/debrief/app/src-tauri/src/lifecycle.rs:332` | `running.marker`; `instances/<pid>/` | pid plus start (±1 s) through **its own** `os_probe`; a marker without a start time, or a missing marker, by **bare pid** |
| A8 | `apps/debrief/app/src-tauri/src/engine/mod.rs:337` | scratch stores `<window>-<pid>-<n>` | **bare pid** (`sweep_scratch`, :445-448, `sysinfo` `process(p).is_some()`) |
| A9 | `apps/debrief/crates/debrief-etw/src/session.rs:213` | Windows ETW sessions named `...-<pid>-...` | **bare pid** (`orphan.rs:34`, `OpenProcess`) |
| A10 | `apps/debrief/crates/debrief-ipc/src/endpoint.rs:146` | `<tmp>/<prefix>-<random>/w.sock` | **nothing**: a crashed owner's folder stays (its doc, :81) |
| A11 | `apps/debrief/crates/debrief-agent/src/job.rs:84` | run `manifest.json` with `status: Running` | **nothing**: stays Running, and retention protects it for good |
| A12 | `apps/debrief/crates/debrief-symbols/src/fetch.rs:130` | `<name>.part-<pid>-<n>` | **age only**, 1 h (`cache.rs:47-55`) |
| A13, A14 | `apps/debrief/crates/debrief-store-duck/src/project.rs:115`, `redaction.rs:51`, `console/export.rs:50` | `tmp/export-<pid>`, `tmp/redacted-<pid>-<n>`, `.partial` | **nothing** after a crash; a leftover `export-*` misleads `export_phase` |
| A15 | `apps/pitwall/crates/pitwall-server/src/app.rs:331-333` | `discovery.json` (pid, port, `startedAt`) | single instance by the port bind (kernel). Debrief's reader (`debrief-ai` `engine/pitwall/discovery.rs:170`) ignores `startedAt`: **bare pid** |
| A16 | `apps/pitcrew/crates/pitcrew-service/src/ipc.rs:293-295` | `pitcrew.sock` | **nothing**: an unconditional `remove_file` before `bind`, so a second service takes a live one's socket |
| A17 | `apps/pitcrew/crates/pitcrew-service/src/supervisor.rs:802` | the adopted runner's pid in the state file | **bare pid** plus the binary's path; `ProcessId::of` after adoption |
| A18 | `apps/shell-demo/src-tauri/agent/src/lib.rs:119` (`beat`) | `agent/heartbeat.json` | **a lease**: 15 s (`STALE_AFTER`, :52); never removed. Acceptable for a demo |
| A19 | `apps/spotter/crates/spotter-render/src/launch.rs:294-305` | Chromium profile `spotter-render-<pid>-<ns>-<n>` | **nothing**: no sweep of `profile_base` |

Shared crates (sweep of `crates/` on `origin/main`, by a second read-only agent; rows S7 and S14 re-read by me; Dyno's and the kernel-lock
rows above are not repeated):

| # | Where (write) | Record | Dead owner detected by today |
|---|---|---|---|
| S1 | `crates/paddock-setup/src/native/mutex.rs:122` (`CreateMutexW`), `native/hold.rs:76` | the installer's named mutex in an Administrators-only namespace | **kernel**: an abandoned mutex is free (the Windows common practice). Correct |
| S3 | `crates/paddock-setup/src/apply.rs:248`, `native/apply.rs:121` | `updates/run-<pid>-<ms>/` | not judged by name: `staging::clean` (`staging.rs:78`) removes every entry under the installer mutex. Correct (a lifetime under a lock) |
| S4, S9 | `crates/paddock-service/src/record.rs:449`; `crates/paddock-runtime/src/store.rs:349-355` | `service-<label>.lock`; the runtime store's `.lock` | **kernel lock**. Correct |
| S5 | `crates/paddock-ipc/src/link/discovery.rs:65` | companion discovery JSON (pid, `started_ms`) | `recorded_presence` (correct); `remove_if_owned_by` (:67-74) compares the pid only, which is safe because only the owner calls it with its own pid |
| S6 | `crates/paddock-ipc/src/endpoint/unix.rs:58-71` | private socket folder `paddock-<random>/s.sock` | **nothing**: never swept after a crash |
| S7 | `crates/paddock-ipc/src/endpoint/unix.rs:100-111` (`bind_fixed`) | a socket at a fixed path | **nothing**: any socket there is unlinked before `bind`, so a second server takes a live one's path (Windows: `FILE_FLAG_FIRST_PIPE_INSTANCE`, kernel) |
| S8 | `crates/paddock-mcp/src/listener.rs:225` | `mcp-listener.json` (pid, `started_us`) | `ProcessId` presence on read; ignored when stale, never swept |
| S10 | `crates/paddock-chromium/src/launch.rs:437-446,498-511` | browser profiles `<prefix><pid>-s<start>-<ns>-<k>` | pid plus start (`presence_near`); **bare pid** when the start is `s0` or missing (:464-468) |
| S12 | `crates/paddock-proc/src/guardian/unix.rs:424-438` | `.paddock-proc-guardian` marker (`<pid> <start>`) | **kernel**: EOF on the owner's pipe, plus identity. Correct |
| S13 | `crates/paddock-proc/src/scope.rs:263-283` | `scope-<name>-<pid>_<µs>_<seq>/` | the guardian, only when a child was registered with the folder (Unix); **never** on Windows; no sweep |
| S14 | `crates/paddock-startup/src/lifecycle.rs:449,478`, `run_marker.rs:67` | `running.json`, `instances/<pid>/`, `run-<process>.marker` | pid plus start (±1 s) through its **own** sysinfo `os_probe` (:81); **bare pid** when the start is missing (`alive`, :205-222) or the instance marker is missing. Debrief's `lifecycle.rs` (A6, A7) is a separate copy of the same logic |
| S18 | `crates/paddock-archive/src/stage.rs:15-25,106` | `.<dest>.paddock-{staging,expand,old}-<pid>-<n>` | **age only** (`sweep_stale`), and only tests call it |
| S19-S22 | `crates/paddock-env/src/atomic.rs:67-77`, `private/dir.rs:257`; `crates/paddock-service/src/privileged/files.rs:142-147`; `crates/paddock-testkit/src/process.rs:944-949,1019`, `exe.rs:59-64`; `crates/paddock-testkit-start/src/reap.rs:163` | pid-named temp, staging and scratch paths | **nothing**, or **age only** (testkit `SWEEP_AGE`, 1 h); `files.rs` removes any same-name temp first |

Reader side: `crates/paddock-pitwall/src/discovery.rs:87-93,170` judges Pitwall's `discovery.json` by **bare pid** (`paddock_proc::presence`)
although the file carries `startedAt` (the same defect as A15's reader).

### What the instances share

Four answers exist today, and each instance picked one by itself:

1. **A kernel lock** (K1 to K8): correct by construction, no judgement, no clock, no pid reuse, no namespace question.
2. **pid plus start time** (rows 1-branch, 2, 6, 9, 11 to 13, A2, A3, A5 to A7, S5, S8, S10, S14): correct when the process table can be
   read, in one pid namespace, on one boot; `Unknown` can persist (identity.rs:126-131), so a sweep must keep and count it. Implemented
   **five times**: `paddock_proc::ProcessId`, throttle's `procs::pid_alive` (seconds, 2 s slack), `paddock_startup`'s `os_probe`,
   Debrief's own `lifecycle.rs` and debrief-agent's `SystemProbe`.
3. **Age** (rows 1-main, 3-reservation, 5-unreadable, 6-empty, 10, A12, A18, S18, S20): wrong in both directions under a long run or a
   stopped clock; acceptable only as a last fallback with a bound far above any real run.
4. **Nothing or a bare pid** (rows 4, 15, A8 to A11, A13 to A17, A19, S6, S7, S10-fallback, S13, S14-fallback, S19 to S22): leaks or,
   worse, acts on someone else's pid or socket.
5. **A kernel object that is not a lock** (S1 the abandoned mutex, S12 the guardian's pipe EOF, Pitcrew's and S7's Windows
   first-pipe-instance): correct, and the same idea as 1.

Two shapes are **not** process ownership and stay out of the mechanism: an owner that is an agent or a job (rows 3 and 7; it has no
process the tool can hold for its life, see D5) and a lifetime tied to a parent folder (row 14; that is already the common-practice
shape).

## Common practice

Verified by reading the sources on 2026-11-30 (quoted); items marked *read* were not re-read verbatim.

- **Kernel-held advisory locks.** `flock(2)`: a lock belongs to the open file description and is released by `LOCK_UN` "or when all such
  file descriptors have been closed"; "Locks created by flock() are preserved across an execve(2)"; "flock() places advisory locks only";
  over NFS since Linux 2.6.12 it is emulated as a whole-file `fcntl` lock
  ([man7 flock(2)](https://man7.org/linux/man-pages/man2/flock.2.html)). POSIX record locks are "automatically released when the process
  terminates", are released when the process closes *any* descriptor of the file, and are not inherited by `fork`; OFD locks are released
  only "on the last close of the open file description"
  ([man7 fcntl_locking(2)](https://man7.org/linux/man-pages/man2/fcntl_locking.2.html)). Windows `LockFileEx`: "If a process terminates
  with a portion of a file locked or closes a file that has outstanding locks, the locks are unlocked by the operating system", with the
  timing depending "upon available system resources"
  ([LockFileEx](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-lockfileex)). Rust's `File::lock`/`try_lock` are
  `flock` with `LOCK_EX(|LOCK_NB)` on Unix and `LockFileEx` with `LOCKFILE_EXCLUSIVE_LOCK(|LOCKFILE_FAIL_IMMEDIATELY)` on Windows, stable
  since 1.89.0, "released when this file (along with any other ... duplicated or inherited from it) is closed"
  ([std::fs::File](https://doc.rust-lang.org/std/fs/struct.File.html#method.try_lock)).
- **The same lock as a liveness test for a per-owner record: Nix's temporary GC roots.** Each Nix process writes its roots into
  `temproots/<pid>` and holds a write lock on it; the collector "Try to acquire a write lock without blocking. This can only succeed if the
  owning process has died", removes the file and writes `d` into it so a process that was waiting for the lock sees it was removed and
  starts again ([nix gc.cc](https://raw.githubusercontent.com/NixOS/nix/master/src/libstore/gc.cc), `createTempRootsFile`, `findTempRoots`).
  This is exactly the shape of the tool holds (row 1): a record per run, a shared collector, no clock.
- **Windows named mutexes and their abandoned state.** A wait returns `WAIT_ABANDONED` when the mutex "was not released by the thread that
  owned the mutex object before the owning thread terminated"; ownership passes to the caller, and "If the mutex was protecting persistent
  state information, you should check it for consistency"
  ([WaitForSingleObject](https://learn.microsoft.com/en-us/windows/win32/api/synchapi/nf-synchapi-waitforsingleobject)). The kernel, not a
  sweep, knows the owner died; the next owner repairs the state. `paddock-setup` already uses a named mutex for the installer (see the
  crates table).
- **Runtime directories tied to a lifetime.** systemd creates `RuntimeDirectory=` when the unit starts and "the innermost subdirectories
  are removed when the unit is stopped"; with `RuntimeDirectoryPreserve=no` (the default) they "are always removed when the service stops"
  ([systemd.exec](https://www.freedesktop.org/software/systemd/man/latest/systemd.exec.html)). A supervisor that outlives the work removes
  its state, so the work never has to. This is ADR 0112's unit folder and row 14's shape.
- **PID files with a start-time check.** The FHS PID-file convention (`/run/<name>.pid`, cleared at boot) could not be read (the FHS site
  served an anti-bot page); *read*: daemons that trust a bare pid file are the textbook case of pid reuse. Within one namespace, `pidfd`
  closes the reuse window for a child the caller has not reaped: the descriptor refers to the task, "the PID will not have been recycled"
  ([man7 pidfd_open(2)](https://man7.org/linux/man-pages/man2/pidfd_open.2.html)); across namespaces a pid means nothing: "processes in
  different PID namespaces can have the same PID" ([man7 pid_namespaces(7)](https://man7.org/linux/man-pages/man7/pid_namespaces.7.html)).
  This is why `fix/tool-hold-leak` had to tag each hold with its namespace.
- **Leases and heartbeats** (Gray and Cheriton, "Leases: An Efficient Fault-Tolerant Mechanism for Distributed File Cache Consistency",
  SOSP 1989, doi:10.1145/74850.74870, cited through Kleppmann): a lock across machines needs a term, "otherwise a crashed client could end
  up holding a lock forever"; a paused holder can outlive its lease and "make some unsafe change", so a lease protects a resource only with
  a fencing token the resource checks
  ([Kleppmann, How to do distributed locking](https://martin.kleppmann.com/2016/02/08/how-to-do-distributed-locking.html)). Leases are the
  answer when no kernel sees both the owner and the judge (another machine, an agent without a process); on one host they add a clock and a
  refresher for what the kernel already knows.

**Where kernel locks fall short** (each one is handled in the design): a lock is advisory (only cooperating code honours it); a child
started by fork-then-exec holds a copy of the descriptor until it execs (lessons.md 2026-10-31; `InstanceLock` settles it with
`HELD_CHECKS`); some network file systems cannot lock (`Claim::Unsupported`); a share between two kernels (a VM's virtiofs or 9p mount)
does not carry a lock from one kernel to the other (*read*, not measured here); Windows locks are mandatory, so a locked file cannot be read
by others (K3, K7 use a sidecar for that reason); a shell script needs `perl` for `flock` on macOS (K8).

## Options

Costs are agent-days for the mechanism and the tools-side migrations (rows 1, 5, 6, 9 to 13); the app rows are priced apart in D6.

**A. Keep fixing instances one by one (today).** 0 d now; each leak costs a fix like `fix/tool-hold-leak` (about 0.5 to 1 d) when it is
found, and four liveness copies stay. Rejected by ER-21: the class is seen many times, and the fixes do not converge (the tool-hold fix
added a namespace tag and a third counter to answer a question a lock does not ask).

**B. A kernel lock on every owner record, judged by one sweep (Nix's temproots pattern), with identity and age as declared fallbacks.**
*The cheapest common-practice option, recommended.* A new `paddock_proc::owned` module beside `instance` and `hint`:

- `Owned::create(dir, kind, payload) -> Owned`: makes `<kind>-<pid>-<start µs>-<nonce>.own` by creating it under a temporary name, taking
  an exclusive `try_lock`, writing the record (pid, start time, pid namespace, written ms, kind, the payload) and only then renaming it
  into place, so a sweep never sees a final name that is not yet locked (Nix needs its "size 0, try again" loop for that race; the rename
  removes it). On Windows the record is also written to `<same>.info` before the rename, because the locked file cannot be read there
  (the K3/K7 precedent). `Drop` removes the files it owns and then lets the lock go; the kernel lets it go on any other exit.
- `sweep(dir, kind, policy) -> SweepReport`: for every final name of `kind` (never a name it did not make): try the lock. **Free**: the
  owner is gone; remove the owned state through the caller's `remove` closure, then the record, while holding the lock (lessons.md
  2026-10-28: act while holding). **Held** (settled as `InstanceLock` does, `HELD_CHECKS`): live, kept. **Unsupported**: fall back to the
  owner's identity, only when the record's namespace is this process's (`recorded_presence` semantics: `Unknown` is kept), then to age,
  only when `policy.max_age` is declared for the kind and far above its longest run. The report counts `removed`, `live`, `unknown`,
  `foreign` (another namespace), `unsupported`, `garbled` (not a record) and `refused` (removal failed), each with its reason (ER-51: a
  bare "0 removed" hides why). A sweep never removes what it cannot prove dead; a probe that cannot see (no lock and no table) reports
  `not measured` (ER-33).
- `held_by_live_owner(path)` for readers that only need "is this one live" (the throttle status reader, row 4).

The record is the same idea the kernel already gives a Windows mutex (S1) and the guardian's pipe (S12): the owner holds a kernel object
for its life, and its death is the kernel's answer, not a judgement.

Cost: the module with tests on macOS, Linux and Windows (spawn-copy race, rename-in-place, Unsupported fallback, namespace, counts,
positive control) 1.5 d; tools migrations (WP-2 to WP-6) 3.5 d; the check (WP-8) 1 d. **About 6 d.** What it removes: the reclaim code
of `wait_lock` and `toolchain_lock`, throttle's liveness copy (`procs.rs`) and `unreadable_limit`, the 7-day and namespace logic as the
primary rule of the tool holds, the 2-minute `start.lock` age, the bare-pid run-log owner file; four liveness implementations become one.

**C. A shared identity record without a lock** (generalise `fix/tool-hold-leak`): `owned` records pid, start time and namespace; the sweep
judges by `recorded_presence` and falls back to age. About 4.5 d (no lock plumbing, no Windows sidecar). Weaker in every case B covers:
`Unknown` persists for root-owned or hidden processes, a pid means nothing in another namespace (the branch keeps such holds a week), the
clock slack is a judgement (`CLOCK_SLACK_MICROS`), and nothing stops two owners of one exclusive record (it is still a reclaimable lock
for rows 6, 9 and A5). Kept **inside B** as its fallback for file systems that cannot lock.

**D. Leases everywhere** (each owner refreshes a heartbeat; the sweep removes expired ones). About 7 d (a refresher per owner, a term per
kind, fencing where the state is acted on). Correct across machines, where B cannot work; on one host it brings back a clock and a pause
problem the kernel already solves. Used only for the shapes B cannot reach (D5).

**E. Runtime folders removed by a supervisor** (systemd's shape, ADR 0112's unit folder). Already the right shape for rows 14 and 15:
pid-named temp and part files belong under the run's own folder, which its owner's clean-up or the parent's sweep removes. Not a
replacement for B (the parent can die too, and the tool holds have no parent), but B's sweep is how an orphaned unit folder is judged: the
unit folder carries one `.own` record. Part of WP-6.

**Recommendation: B, with C's identity rule as B's fallback, E for scratch paths, and leases only for owners that are not processes.**
Fallback if WP-1 finds `File::try_lock` plus rename unusable on one platform (the Windows sharing mode of a locked, renamed file is not
verified here): C for that platform only, with its counts, which is what `fix/tool-hold-leak` already does for the tool holds.

## Decisions

- **D1. One mechanism: `paddock_proc::owned` (option B).** Every record that stands for a running owner process is made by
  `Owned::create` and judged by `owned::sweep`; nothing else writes a pid-named lock, marker or hold. Proposed: coordinator.
- **D2. The kernel lock is the authority; identity and age are fallbacks in that order, and each is counted.** A record is removed only
  when its lock is free; identity only when locking is unsupported and the record is of this pid namespace; age only for a kind that
  declares a maximum (the tool holds keep their week). Proposed: coordinator.
- **D3. The existing kernel locks stay as they are** (K1 to K8): they are the pattern, and their owner records are information only. Only
  `InstanceLock`'s settle logic is shared with `owned`. Proposed: coordinator.
- **D4. Reclaimable locks are replaced by plain kernel locks**: `wait_lock` (row 6) becomes an `InstanceLock` per target with a holder
  sidecar, `toolchain_lock` (row 9) and the sccache `start.lock` (row 10) use `./dev`'s `perl` flock idiom (K8). Proposed: coordinator.
- **D5. Owners that are not processes keep their own liveness source, and it is named:** a worktree lock is removed only by its owner or
  the coordinator (ER-2, unchanged); a kept folder is judged by its `link` (the worktree exists) and `last_used` (unchanged); the owner
  map's pending reservation keeps its TTL as a lease. None of them uses `owned`. A heartbeat for agent worktrees (the guard hook touching a
  last-seen time) is offered as a later option, not built here. Proposed: coordinator.
- **D6. The shared crates and the apps migrate after the tools** (WP-7a, then WP-7b in each app's own release line, ER-1): the shared
  crates of the S table, Debrief (A5 to A9, A11, A13, A14, the A15 reader), Pitcrew (A16, A17), Spotter (A19); Dyno is already correct
  (A2, A3, K1). About 4.5 d in all, more than 1 d beyond the tools-only option, so it needs the user's yes (ER-37). The socket takeovers
  (S7, A16) are offered first and alone. Proposed: coordinator (and the user).
- **D7. A check refuses new ad-hoc owner records** (WP-8), report-only first (ER-41). Proposed: coordinator.

## Work packages

Each lands as its own branch (ER-56); WP-1 first, then WP-2 to WP-6 in any order, WP-8 after WP-2.

| WP | What | Removes | Size |
|---|---|---|---|
| WP-1 | `crates/paddock-proc/src/owned.rs`: `Owned::create`, `owned::sweep`, `SweepReport`, `held_by_live_owner`; tests on three OS: a live owner is kept; a killed owner (SIGKILL, `TerminateProcess`) is removed; a child spawned while the record is held does not keep it after the parent dies (await through `paddock_testkit::lock`, C181); a sweep racing a create never removes a fresh record (the rename); `Unsupported` falls back to identity, other namespace to age, each counted; a positive control that hides the lock and goes red (ER-33). `known-copies.toml` entry `owner-liveness` naming the copies (throttle `procs.rs`, `paddock_startup` `os_probe`, Debrief `lifecycle.rs`, debrief-agent `SystemProbe`) with delete-by tags | nothing yet | 1.5 d |
| WP-2 | Tool holds (row 1): each hold gets an `Owned` record beside its hard link; `self sweep-holds` calls `owned::sweep` and keeps its one summary line (`swept <removed> <unverified> <foreign>` read by `dev:814-829` on `fix/tool-hold-leak`). Lands after `fix/tool-hold-leak`, which it supersedes as the primary rule | the namespace and week as the primary judgement; the name parsing of `made` | 0.5 d |
| WP-3 | `wait_lock` (row 6) to a kernel lock per target with a `.holder` sidecar; disk-clean and `dev wait` unchanged for callers | `.take` takeover, `EMPTY_STALE`, the presence closure | 0.5 d |
| WP-4 | Throttle tickets and markers (row 5) as `Owned` records; the status reader (row 4) asks `held_by_live_owner` for each waiting id, so a killed child's `queued` line stops counting as queue time | `procs.rs` liveness copy, `unreadable_limit`, the status file's blind spot (start with a failing test: a child killed while queued) | 1.5 d |
| WP-5 | `./dev`: `toolchain_lock` (row 9) and the sccache shim's `start.lock` (row 10) on `perl` flock (K8) | `mkdir` locks, `rm -rf` takeover, `-mmin +2` age, `proc_stamp` | 0.5 d |
| WP-6 | Push run-log `owner` (row 11), `pp-*` trees (row 12), `.download.<pid>` (row 13) as `Owned`; the pid-named temp and part paths of row 15 move under their run's own folder (option E) | three hand-written sweeps; bare-pid owner file | 0.5 d |
| WP-7a | Shared crates (each change updates every app that uses it, AGENTS.md): `paddock_startup` lifecycle and `run_marker` judge through `ProcessId`/`owned` with no bare-pid fallback (S14); `paddock-ipc` `bind_fixed` takes an `InstanceLock` beside the socket before it unlinks (S7) and its private socket folders carry an `.own` record (S6); `paddock-chromium` drops the `s0` bare-pid fallback (S10); `Scope` folders carry an `.own` record so an orphan is swept on Windows too (S13); `paddock-pitwall`'s discovery reader uses `startedAt` (`of_recorded`); `paddock-archive` `sweep_stale` and testkit staging judged by `owned` (S18, S20) | two liveness copies' bare-pid paths, a socket takeover, three leaks | 2 d |
| WP-7b | Apps (D6): Debrief's lock (A5) on `InstanceLock`, its own `lifecycle.rs` (A6, A7) replaced by `paddock_startup`'s, scratch stores and `export-`/`redacted-` folders as `Owned` (A8, A13, A14), the run manifest's `Running` judged by its owner's record (A11), the ETW session name carries the start time (A9), the debrief-ai Pitwall reader uses `startedAt` (A15); Pitcrew takes an `InstanceLock` before it unlinks its socket (A16) and records the runner's start time (A17); Spotter's profiles as `Owned` (A19) | four bare-pid judges, two liveness copies, five leaks, one socket takeover | 2.5 d |
| WP-8 | Check (id from `./dev check new-id --reserve`, Rust, `syn`, ER-42): in non-test code, a path or file body built from `std::process::id()` or a `ProcessId`, a `create_new` used as a lock, or a `mkdir` lock in a shell script, outside `paddock_proc::owned`, `instance`, `hint`, `recorded` and a register of exceptions that only shrinks (ER-46). Report-only until its first green run (ER-41); positive control; review date | silent new copies | 1 d |
| WP-9 | Docs: rule 53 gains "a record that stands for a running owner is made by `paddock_proc::owned`" (as `NEW-owned-records` until landing); lessons.md entry naming the class and its instances | n/a | 0.25 d |

Total about 10.75 d: 6.25 d for the mechanism, the tools and the check (WP-1 to WP-6, WP-8, WP-9), 4.5 d for the shared crates and the
apps (WP-7a, WP-7b). The two socket takeovers (S7, A16) are the only rows where a live owner can lose its state today; they can go first,
as a plain `InstanceLock` before the unlink, without waiting for WP-1 (0.5 d of WP-7a and WP-7b).

## Risks

- **The fork-to-exec descriptor copy** makes a just-released lock look held for a moment (lessons.md 2026-10-31). A sweep only errs
  towards keeping, so this delays a removal; it never removes a live record. The settle logic of `InstanceLock` is reused.
- **A detached child that inherits the record** (a `spawn_detached` that does not exec) would keep the owner alive for its life. `std`
  opens files close-on-exec and non-inheritable on Windows (slotfile.rs:6-7); WP-1 tests it.
- **File systems that cannot lock** (some network shares, a share between two kernels) fall back to identity and age; the count
  `unsupported` makes that visible instead of silent.
- **Windows:** a locked file cannot be read and an open file may not be renamable without delete sharing; the sidecar handles the first,
  WP-1 must prove the second or take the fallback.
- **Throttle is on every heavy step** (WP-4): it lands with the full throttle suite and one train of its own.

## Positive consequences

One answer to "is the owner still there?", given by the kernel; four liveness copies become one; no clock, no slack, no namespace
judgement in the common case; every sweep says what it kept and why.

## Negative consequences

Every owner holds one more open file for its life (one descriptor per record); Windows needs a sidecar file per record; shell code needs
`perl` for the lock (already true for `./dev`).
