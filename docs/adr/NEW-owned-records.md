# NEW. State that only its owner's clean exit removes: live-loss fixes with plain locks first, then one `Owned` record for disposable state

- Status: **Proposed** 2026-11-30, revision 2. Every decision is **Proposed: coordinator**. User decision 190 (2026-11-30, in chat) set the
  scope: the corrected full scope, with this ADR rewritten and independently reviewed again before any mechanism code. It approves no
  design decision below. Revision 1 (`b1b56f31b`) was written for user decision 187; an independent review of it said NOT YET. The
  answers to its findings are in [Review findings](#review-findings). The number is assigned when it lands.
- Date: 2026-11-30
- Related: ADR [0031](0031-patience-not-wall-clocks.md), [0033](0033-processes-by-identity-never-by-a-bare-pid.md),
  [0092](0092-trust-bearing-files-are-created-owner-only-through-one-shared-type.md) (private folders), [0102](0102-a-landing-push-takes-the-heavy-slot-first-and-its-budget-counts-run-time.md)
  (the throttle CI marker), [0112](0112-job-owns-its-processes.md),
  [0119](0119-every-process-is-held-by-its-handle-and-ends-with-its-scope.md); docs/lessons.md "A lock that can be reclaimed races; take
  an OS lock and act while holding it" (2026-10-28) and "A just-released lock can look held" (2026-10-31); rules 53, 55; ER-21, ER-33,
  ER-37, ER-38, ER-41, ER-44, ER-51.
- Evidence heads (ADR 0091), read 2026-11-30: `origin/main` = `51f3f1bd4`, read in a worktree whose tree is that commit plus revision 1 of
  this file. Unlanded: `origin/fix/tool-hold-leak` = `22f601d03`; local branch `fix/socket-live-owner` = `51f3f1bd4` (no commit yet, its
  worktree has edits; being built now, WP-1).
- Built on main and relied on: `paddock_proc::InstanceLock` (also in `dyno-v1.0.0` and `dyno-v1.1.0`), `ProcessId`, `recorded_presence`,
  `presence_near`, `paddock_env` `PrivateDir`, `paddock_testkit::lock`, C181. Held on a branch: the namespace-tagged tool holds of
  `fix/tool-hold-leak`. Prerequisites this ADR adds: the work packages.
- What was measured and what was read: everything about this repository is **read** at the heads above, and no failure below was
  reproduced. Four facts about locks were **measured** on this Mac (macOS, APFS) and are marked so. Nothing was run on Linux or Windows.

## The class

A file, folder, link or lock that stands for a running owner and that only the owner's clean exit removes. A crash leaves it, and the next
process must decide whether the owner is still there. Two failures follow: **live loss** (a live owner's state is removed or taken over) and
**leaks** (a dead owner's state stays). Live loss costs data or a running service. A leak costs disk.

Revision 1 treated one question, "is the owner alive?", as the whole problem and proposed one answer, "the lock is free, so remove it".
That is wrong. **A free lock proves that the holder is gone. It does not prove that the state is disposable.** Debrief's scratch stores
are reopened after their owner died, and a run marker tells the next start about a crash exactly because it survived. So there are five
kinds of state, and only one of them needs a new mechanism:

| Kind | What a dead owner means | Answer | New code |
|---|---|---|---|
| **L** mutual exclusion | somebody else may take it | a plain kernel lock on a file with a stable name that is never unlinked (`InstanceLock`) | none |
| **A** adoptable state | it stays and may be reopened | a plain kernel lock per state, at a stable name; opening it takes that lock first, deleting it also takes it first | none beyond L |
| **M** liveness marker | "the last run died" is the information | read it and judge by `ProcessId`; never swept by anybody | none |
| **I** identity record | it goes when its process is gone | pid, start time **and the kernel it means something on** (one-line identity fix) | none |
| **O** disposable state | it can be removed | `Owned`: one record, one nonce, one sweep | the module |

**Where the module is not needed, said plainly:** every row that loses live state today (next section) is kind L, A, M or I. A plain lock
or an identity fix removes it, and the module does nothing for it. The module is for leaks only.

### Rows that lose live state today

| Row | How a live owner loses (read, not reproduced) | Fix | Needs the module? |
|---|---|---|---|
| S7 | `crates/paddock-ipc/src/endpoint/unix.rs:100`: any socket at the path is unlinked before `bind`. Reached by Dyno's root helper through `bind_system` (`dyno-helper/src/serve.rs:178`) | plain private lock | no |
| A16 | `apps/pitcrew/crates/pitcrew-service/src/ipc.rs:294`: same. It also starts too late: `host.rs:55` runs `Supervisor::new` before `ipc::serve`, so a second service rewrites the configuration, loads the state and adopts the live service's runners (`supervisor.rs:443-465`). On Windows the pipe then refuses it, and the `on_fatal` path sends `Msg::Shutdown` (`host.rs:74-78`), whose `shutdown` asks **the adopted runners of the live service** to stop (`supervisor.rs:1944`) | plain lock on `data_dir` before `Supervisor::new` | no |
| A8 | `apps/debrief/app/src-tauri/src/engine/mod.rs:428` and `storage/stores.rs:115`: an adopted store keeps the dead owner's pid in its name, so the pid test says dead. Only the keep list guards it, and that list is the sweeper's **own** sessions (`lifecycle.rs`, `session_stores`; "the sessions of separate instances are not listed"). The sweep runs in every instance (`lib.rs:661`). Main reopens a recovered store, then a `--new-instance` start sweeps with an empty keep list and removes it while it is open. `auto_clean_stores` has the same gap | a plain lock per store (kind A) | no |
| A5 | `apps/debrief/crates/debrief-agent/src/lock.rs`: (1) two starters both judge the lock stale, both remove it, and the second removes the first's new lock; (2) `create_new` then write: a reader in between sees an empty file, calls it unreadable and takes it over; (3) `now == then` compares whole seconds exactly, and on Linux a start time is derived from a boot time that moves when the clock is stepped, so a live holder can be judged another process; (4) `Drop` removes the file whoever owns it | a plain lock per schedule | no |
| 9 | `dev:55-76`: two takers both `rm -rf` a dead lock and the second removes the first's. `proc_stamp` compares `ps -o lstart` text, which depends on TZ and locale, and calls a process it may not signal gone (`kill -0` fails with EPERM). `release` removes the lock whoever owns it | `flock` in the shell | no |
| 10 | `local_sccache.rs:708`: a start that takes over 2 minutes loses its lock. The consequence is small: a second `--start-server` fails with "Address in use" (`local_sccache.rs:882`). A lock lost, no state lost | `flock` in the shim | no |
| 6 | `wait_lock.rs:84`: a `.take` older than 5 s is removed although its maker may only be slow, and its maker then unlinks a lock it no longer guards; `presence()` compares the start exactly (the Linux clock step above) | a plain lock | no |
| 4 | the reverse: a **dead** waiter counts as live for ever (`status.rs:139`, `exec.rs:1516`), so neither the cap nor the stall watch judges the row | judge the id by identity | no |
| 1 | `fix/tool-hold-leak`: on Linux the namespace is the inode of `/proc/self/ns/pid`. The kernel's first pid namespace has the **same fixed inode on every kernel**, `PID_NS_INIT_INO = 0xEFFFFFFC` ([uapi nsfs.h](https://raw.githubusercontent.com/torvalds/linux/master/include/uapi/linux/nsfs.h)), so two Linux hosts or VMs that share the folder look like one namespace, and so do two boots. A live hold of the other host is removed when its pid is free here | one-line identity fix: add the boot id | no |
| S14, A6, A7 | `prune_instances` removes `instances/<pid>` when the start differs by more than 1 s: a Linux clock step can prune a live instance's session | judge by `ProcessId` with its slack; keep when in doubt | no |

A5, A8 and A16 are in released code: their files are in `debrief-v1.0.0` (lock), `debrief-v1.0.0` to `debrief-v1.1.1` (`sweep_scratch`) and
`pitcrew-v1.0.0`/`v1.0.1` (the unlink); S7's is in `dyno-v1.0.0`/`v1.1.0`. Only their presence at the tags was checked, not each interleaving.

### Every row, classified

Correct today and unchanged: K1 to K8 (kernel locks: `InstanceLock`, CI slots, throttle slots, build-folder locks, dev-tool store, npm
cache, owner map, `./dev` build lock), S1 (abandoned mutex), S3 (staging under the installer mutex), S4 and S9 (kernel locks), S12
(guardian, pipe EOF). Their holder notes stay information only. **Caveat found now:** `InstanceLock::claim` opens with the default mode (0644 under the
usual umask) and follows links; see [ER-38](#trust-model-er-38).

| Row | Where | Kind | What happens to it |
|---|---|---|---|
| 1 | tool holds, `tool_cache.rs` on `fix/tool-hold-leak` | I | boot id added to the namespace (WP-7). Not moved to `Owned`: the hold is a hard link that old and new `./dev` share, and the branch already counts what it keeps |
| 2 | `ProcessId` and kills | I | correct |
| 3, 7 | worktree locks, kept folders | out | the owner is an agent or a worktree, not a process; unchanged (ER-2, docs/kept-folders.toml) |
| 4 | throttle status file | I | WP-5 |
| 5 | throttle tickets and markers | I | **no migration** (P1-6). Identity records stay; throttle's `procs.rs` is already built on `ProcessId` |
| 6 | `wait_lock.rs` | L | WP-4 |
| 8 | test-cache scratch bodies, `*.tmp<pid>` | out | in a scratch folder the caller owns; the pass records are content, not owner records |
| 9, 10 | `toolchain_lock`, sccache `start.lock` | L | WP-6 |
| 11 | `claim_run_logs`, `exec.rs:1059` | I | **correct today** (revision 1 called it a bare pid: it is judged with the file's mtime by `recorded_presence`); no work |
| 12 | `pp-<pid>-<start>-<sha>` worktrees | I | correct today (`may_be_alive`, start 0 kept); no work |
| 13 | `.download.<pid>` | I | correct today (`recorded_presence`); no work |
| 14 | CI socket folders with an owner folder | out | lifetime tied to a parent; correct |
| 15 | pid-named temp, `.part`, staging in paddock-dev | O | WP-13, only those with no other sweeper |
| A2, S5, S8 | discovery files | I | hints, correct; never swept |
| A3 | `run-*.marker` | M | judged read-only; **never `Owned`** |
| A5 | debrief-agent schedule lock | L | WP-3 |
| A6, A7, S14 | `running.marker`, `running.json` | M | WP-8; Debrief's copy deleted |
| A7, S14 | `instances/<pid>/` (session state) | A | keeps today's prune, but by identity with slack and only when the folder's lock is free (WP-8) |
| A8 | scratch stores | A | WP-2. The keep list stays: it says "somebody will want it", the lock says "somebody has it" |
| A9 | ETW sessions | I | bare pid, errs towards keeping, so a leak only; the start time goes into the name (WP-9) |
| A10, S6 | private socket folders | O | WP-11, WP-12 |
| A11 | run manifest `Running` | M | "interrupted" when the schedule lock of WP-3 is free and the process recorded in it is gone. No sweep |
| A12 | symbol `.part-<pid>-<n>` | O | WP-12 (age is an acceptable fallback today) |
| A13, A14 | `export-<pid>`, `redacted-<pid>-<n>`, `.partial` | O | WP-12 |
| A15 | debrief-ai and `paddock-pitwall` readers | I | use `startedAt` (WP-9); both err towards "live", so no live loss |
| A16, S7 | sockets | L | WP-1 |
| A17 | pitcrew's adopted runner | I | record the start time, adopt only on a match (WP-9). The runner outlives the service by design: adoptable, never swept |
| A18 | shell-demo heartbeat | out | a demo's lease |
| A19 | Spotter profiles | O, with children | WP-12 |
| S10 | `paddock-chromium` profiles | I, with children | identity already; `s0` falls back to a bare pid but errs towards keeping: a leak, no work |
| S13 | `scope-*` folders | O, with children | WP-11 |
| S18 to S22 | archive staging, testkit and env temp | O or single file | WP-11, WP-13 |

Throttle's `.info` and slots, CI's `.owner`: holder notes, information only, as above.

## Common practice

Read on 2026-11-30 unless marked.

- **flock / LockFileEx.** A lock belongs to the open file description and goes with its last descriptor
  ([flock(2)](https://man7.org/linux/man-pages/man2/flock.2.html)). On NFS it is emulated as a byte-range lock and needs a writable
  open; on CIFS since Linux 5.5 it is emulated with SMB byte-range locks and is no longer advisory (same page). Windows: "Locking a region that goes
  beyond the current end-of-file position is not an error", an exclusive region denies other processes reads and writes **of that
  region**, an inheriting child "is not granted access to the locked region", and the OS unlocks when the process ends, at a time that
  "depends upon available system resources"
  ([LockFileEx](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-lockfileex)).
- **Nix temporary roots**: a locked file per process; the collector that gets the lock knows the owner is dead, deletes, and the creator
  re-checks that its file was not deleted between open and lock
  ([gc.cc](https://raw.githubusercontent.com/NixOS/nix/master/src/libstore/gc.cc), read for revision 1).
- **systemd-tmpfiles**: takes "an exclusive BSD file lock" on each item its ageing is about to remove, and skips an item that is already
  locked "(and everything below it)"; programs lock their own directory to be left alone
  ([tmpfiles.d](https://www.freedesktop.org/software/systemd/man/latest/tmpfiles.d.html)). The same rule as kind A and O: the deleter takes the lock first.
- **Windows `FILE_FLAG_DELETE_ON_CLOSE`**: the file goes when its last handle closes, a crash included; every other open must use
  `FILE_SHARE_DELETE`; opening a file that is pending deletion fails with `ERROR_ACCESS_DENIED`
  ([CreateFileW](https://learn.microsoft.com/en-us/windows/win32/api/fileapi/nf-fileapi-createfilew)).
- **Abandoned mutexes, `RuntimeDirectory=`, leases**: as in revision 1 (S1; row 14; leases only where no kernel sees both sides).
- **machine-id**: "uniquely identifies the host" but an image used on several machines must ship it empty
  ([machine-id(5)](https://man7.org/linux/man-pages/man5/machine-id.5.html)). A cloned disk therefore can repeat it, so a machine id alone
  proves nothing about another kernel.

Measured on this Mac today, with `perl`'s `flock` and the shell:

1. `exec 9>>file` in a shell and `perl` locking descriptor 9: the lock stays after `perl` exits, for as long as the shell has descriptor 9.
2. A child that inherits descriptor 9 keeps the lock after the shell is gone; a child started with `9>&-` does not.
3. The lock is free once that child ends.
4. **A process that can only read the file (mode 0444, opened for reading) can take `LOCK_EX`.** Anybody who can open a lock file can hold it.

## Options

| Option | What | Cost (agent-days) | Judgement |
|---|---|---|---|
| A | Fix instances as they are found | 0 now | Rejected (ER-21): seen more than ten times |
| **B1** | **The live-loss fixes with plain locks and identity, plus the read-only markers, the check and the docs; no module** | **about 9.5 to 15.75** | **the cheaper common-practice option.** Every live loss is gone; leaks stay and are named |
| **B2** | **B1 plus the `Owned` module and its adoption (kind O)** | **about 18 to 29.75** | the scope of decision 190. Removes the leaks too |
| C | Revision 1's design: everything in one record type | 10.75 as priced in revision 1, which was too low | Rejected: wrong for kinds A and M, unsafe across kernels, no trust model |
| D | Leases everywhere | more than B2 | Rejected: a clock for what the kernel knows |

B1 is the first half of B2, so nothing is thrown away when B2 stops after it.

## Design of the live-loss fixes (no module)

**Kind L and A use `InstanceLock`, at a stable name that is never unlinked.** A lock file that is unlinked and recreated is the shape that
races. Two additions, in WP-1:

- `InstanceLock::claim_private(dir: &PrivateDir, name)`: 0600, `O_NOFOLLOW`, `O_CLOEXEC`, owner and mode checked from the handle (`PrivateDir` has the
  checks). After `try_lock` it compares `fstat` (device and inode; Windows: volume and file id) of the handle with the path, and tries
  again with the new file when they differ. `claim` stays for folders that are private anyway.
- An error other than "held" or "unsupported" (ENOLCK, EIO, a share violation) is an error to the caller, never "free". Each caller says which way it
  errs: a second server **does not start**; a sweep **keeps**.

**Sockets (S7, A16; `fix/socket-live-owner`).** The lock is taken before the unlink and held for the server's life. For S7 the file is a 0600
file made through a private folder, not a 0644 file beside a world-connectable socket: by measurement 4 any local user could hold such a lock and
keep Dyno's root helper from starting. For Pitcrew the lock is `data_dir/service.lock`, taken in `start_gated` **before `Supervisor::new`**,
on Windows too (the pipe refuses only after the supervisor has acted); the socket folder differs from `data_dir` on Linux, so a lock
beside the socket would not protect the configuration and state. The service has not written to the log folder yet either, so a refused start
changes nothing. An old service without the lock: for one release the new one also refuses when the socket answers a connect.

**A8.** A store has a lock file beside it, `<root>/.locks/<store name>.lock`. `create`, `reopen` and every delete (`retire`, `sweep_scratch`,
`auto_clean_stores`, the Storage page's clear) take it; a delete that does not get it keeps the store and says "in use". **Adopt takes the
existing lock first, then opens**; a held lock means another window has it, and the project imports its files again (the code's existing
fallback). One look, no settle: a false "held" only keeps. The keep list stays. A store of an old Debrief has no lock file: it is judged by the
keep list and pid as today. Old Debrief processes do not take the lock, so a running old version is protected only by that pid test; the single
instance and the updater's restart make that a short window.

**A5, A11.** The lock file becomes `locks/<schedule>.kernel.lock` (a new name) with the holder written into a separate
information file. An old `<schedule>.lock` that names a live process still refuses the run; the new agent writes none.

**Row 4 (P1-7).** The status reader, not the writer, judges. The id is `<pid>-<name>` and the event has `at_ms`. A waiter for which
`ProcessId::recorded_presence(pid, at_ms)` is `Gone` stops waiting, and its wait is **closed at the time the reader first saw it gone** (the watch
keeps that time per id). The seconds up to then stay queue seconds, so the row cap does not suddenly count them as run time. `Unknown` is
waiting. A later `admitted` or `done` line wins. "No live record" is not the test: an old throttle, or one whose record could not be locked, has
no record and would be called dead while it waits.

**Row 6 (P1-9).** The kernel lock has a new name (`<hex>.kernel`), because an old binary would treat the new file at the old name as empty and
unlink it after 5 s. During the transition a new binary takes the kernel lock **and then the old record through the old code**; an old
binary sees the record and refuses. The old half goes in a second, small change once no worktree builds an older `./dev` (a dated entry in
known-copies.toml).

**Rows 9 and 10 (P1-9, P2).** Row 9 opens descriptor 9 on `<lock>.flock` and lets `perl` lock that descriptor; the shell holds it, and `rustup`
**inherits it on purpose**: while an orphaned `rustup` still writes, the lock is held (measurements 1 to 3). K8 does the opposite (it runs
the work under `perl`, whose descriptors are close-on-exec, `$^F` = 2, measured) because its children include cargo and the sccache server. So:
tools that start daemons never inherit; a tool that must not overlap with its own orphan does. The sccache probe in the same script is
started with `9>&-`. The `mkdir` lock is still made inside the lock during the transition, so an old `./dev` waits. Missing `perl`: the old
`mkdir` path alone, with one warning line; never "unlocked and silent". In row 10 the shim does the same with a non-blocking lock, without
inheritance (`sccache env` starts a server); without `perl` it keeps today's `mkdir`. Whether Git for Windows' `perl` locks an
inherited descriptor is not verified: WP-6 tests it before it relies on it.

**Row 1.** `own_namespace` becomes boot id plus pid namespace (Linux `/proc/sys/kernel/random/boot_id`; macOS `kern.bootsessionuuid`, readable without rights,
measured). It fits the branch before it lands.

**Markers (M).** A marker is read, judged with `ProcessId::presence_near` (slack, `Unknown` is not "crashed") and replaced by its own process
only. Nothing sweeps a marker. Debrief's copy of the logic is deleted in favour of `paddock_startup`'s.

## Design of `Owned` (kind O only)

`paddock_proc::owned`. Three types, and no function that turns one into another:

- `OwnedRoot::open(PrivateDir, kind: &'static Kind)`: a folder with the checks of the trust model.
- `OwnedRoot::create() -> Owned`: holds the lock, gives `state()`, the one path that belongs to it; `release() -> Result`; `Drop` is best effort.
- `OwnedRoot::sweep(limit) -> SweepReport`.

Markers have no type here (they are never swept). Adoptable state has none either: it is `InstanceLock` on a stable name. A kind is declared
in one place with its name, `children` policy, optional `max_age` and whether state is a file or a folder. One record covers a **whole run
folder**, not each file in it, so a process has one descriptor per root.

**Names (P1-2, P1-3).** `<kind>-<machine>-<nonce>.own` and the state `<kind>-<machine>-<nonce>.d` (or `.f`). The nonce is 128 random bits. The state is
named **from the file name of the record**, never from its content, so a planted or damaged record cannot point the sweep elsewhere (P1-4). `<machine>` is a
short hash of the machine identity and is in the name, so another machine's record is recognised even when it is empty or cut short.

**Create.** (1) open the record with `O_CREAT|O_EXCL|O_NOFOLLOW|O_CLOEXEC`, 0600, at its final name (no temporary name and no rename, so
Windows needs no rename of a locked file); (2) `try_lock`; (3) compare `fstat` with the path (a sweeper may have taken and removed the empty file between 1
and 2): different, missing or held means start again with a new nonce, at most 8 times; (4) write the record, at most 1 KiB: format version, machine,
boot, pid, start time, pid namespace, written time, kind, `locked: true|false`; (5) only then make the state. Nothing in the
record is ever used as a path.

**Release.** Remove the state, then unlink the record, then close. A state that cannot be removed leaves its record: the lock goes, and a sweep tries again.

| Crash after | On disk | Sweep |
|---|---|---|
| create 1 or 2 | an empty record, lock free, no state | removes the record (identity from the name); the live creator notices in step 3 |
| create 4, half written | unreadable record, no state (state comes after) | state absent: removes the record; state present: keeps both, `garbled` |
| create 5 or running | record and state | removes the state, then the record |
| release, state half removed | record and part of the state | goes on |
| release, record unlinked | nothing | nothing |

`locked: false` is written when the lock could not be taken for any reason but "held": unsupported, ENOLCK, EIO, a permission. The owner goes on; a sweep
never judges that record by its lock. A lock error met **by the sweep** is counted `lock_error` and keeps. A power cut may leave the
record empty although the state exists (no fsync): kept as `garbled` until `max_age`.

**Sweep (P1-8).** For each record of its kind, at most `limit` (the rest is reported, not silent):

1. name from another machine: `foreign`, kept (removed only past a declared `max_age`);
2. open with the create flags minus creation, check owner, type and mode: else `refused`;
3. `try_lock` **once, no settle and no wait**: held is `live`. `InstanceLock::claim`'s five checks cost 400 ms per live record, 40 s for a
   hundred. A false held (a spawn's copy of the descriptor) only delays a removal;
4. compare `fstat` with the path: different means another sweeper was faster, `raced`, nothing is touched;
5. read the bounded record through the handle that holds the lock;
6. boot identity (next section) and, for `locked: false`, identity instead of the lock;
7. the `children` policy;
8. remove the state, then the record, while holding the lock.

`SweepReport` counts `removed`, `live`, `foreign`, `unknown`, `children`, `garbled`, `refused`, `lock_error`, `raced`, `failed` and `left` (over the
limit). **Budget test:** a sweep over 500 live records calls the pace port 0 times and the lock port exactly 500 times, with the ports counted, not timed.

**Two kernels (P1-3).** `flock` on a folder that two kernels share succeeds on both, so it never reports "unsupported", and a free lock proves
nothing about the other side. The lock is the authority only for a record of this kernel:

- **same boot id**: this kernel (Linux containers share the host's `boot_id`). The lock decides.
- **same machine, another boot id, and the root is on a local disk file system** (macOS `MNT_LOCAL`; Linux an allow-list: ext4, xfs, btrfs, tmpfs, overlay;
  Windows `DRIVE_FIXED`): an earlier boot, so the owner is gone and the free lock agrees. The local-disk condition is what a cloned machine id cannot satisfy:
  two clones share a folder only through a network or VM share.
- **anything else**, an unreadable identity included: `foreign`, kept.

Identity is used only for `locked: false`, only for the same boot and the same pid namespace, through `recorded_presence`. Machine
identity: `IOPlatformUUID`, `/etc/machine-id`, `MachineGuid`. A Linux container without a machine id has only its boot id, so after a reboot
its records are foreign and go by `max_age`. Windows has no boot GUID that is safe to rely on here: it uses machine plus `DRIVE_FIXED`; WSL writes
through another kernel and has another machine identity, so it is foreign.

**A dead owner's children may live.** The lock does not follow children (`O_CLOEXEC`; on Windows a child gets no access to the region), so
a free lock does not mean a browser has stopped using its profile. `children` is required in a `Kind`: `None`, or `Ended(fn(&Record) -> Presence)`,
where only `Gone` removes. On Unix the guardian ends the children of a scope but a scope whose child was never registered has none;
on Windows the kill-on-close job does. A kind that cannot say is not adopted (A19 and S13 must supply it). Passing the descriptor to a child on purpose,
as row 9 does, is not used for browsers: whether Chromium keeps an inherited descriptor is not verified.

**Windows (P2).** `std`'s `try_lock` locks the whole file (offset 0, length `u32::MAX:u32::MAX`, std 1.100 source), which is why K3 and K7 need a
sidecar. `Owned` calls `LockFileEx` itself for **one byte far past the end** of the file, so the record stays readable and no sidecar exists. It opens with
read, write and delete sharing. `FILE_FLAG_DELETE_ON_CLOSE` was compared: it removes a single temporary file on a crash with no sweep, so it is the
better answer for single-file temporaries on Windows (S19, S22) and it is **not** used for records: it would remove the record and leave its
state folder with nothing to judge it by. A file pending deletion opens with `ERROR_ACCESS_DENIED`: the sweep counts it `raced` when it is gone at
the second look, else `refused`; it is never `garbled` and never retried in a loop. The OS may unlock late after a crash, so a dead owner can look held: kept until the next sweep.

**Degrade.** A root that fails the checks, or a create that fails 8 times, gives an error; the caller decides (usually: run without `Owned` in a fresh temporary
folder and log it once).

## Trust model (ER-38)

- **Who may write a root.** `OwnedRoot` takes a `PrivateDir`: owner is this user (root for a root process), no write for others, parent checked, links
  refused, all from the handle. `/tmp` itself is never a root; `private_fallback_dir` makes the one allowed folder there. An existing
  folder that is too open is refused, never tightened (ADR 0092).
- **Files.** 0600, `O_EXCL`, `O_NOFOLLOW`; the sweep refuses another uid, a link, a non-file, and mode bits for group or others. Reads are
  bounded at 1 KiB, parsed into a typed record, and an unknown version is `garbled` and kept.
- **No path in the payload.** The state name comes from the record's name, `kind` is a constant of the program, and the removal is relative to the root's handle
  and does not follow links. A same-user process can still delete its own user's files; `Owned` gives it nothing more.
- **Privileged processes** (Dyno's root helper, Pitcrew's and debrief-agent's LocalSystem services): they never sweep a folder a standard user can
  write, and their locks and roots are in folders only root or administrators can open. The reason is measurement 4: a file that others can **read**
  is a file that others can lock, and that stops the service (denial of service). On Windows the folder's ACL must deny standard
  users read on the lock file, since a handle with GENERIC_READ can lock. `%ProgramData%\Pitcrew` is documented as administrator-writable
  (`paths.rs:4`); whether users can read it is not verified: WP-1 checks and tightens the lock file's own ACL.
- **A lock authorises nothing.** Holding a lock or having a record never answers "may this caller do this?" (ER-38: the caller's identity read from the OS).
- **Residual risk.** A same-user process can hold a lock and so keep a second instance from starting or keep garbage. That is the trust level
  every app has today.

## Decisions

All **Proposed: coordinator**.

- **D1.** State is classified L, A, M, I or O; `Owned` is for O only. A row never moves between kinds without this ADR's table changing.
  Proposed: coordinator.
- **D2.** Live-loss fixes first (WP-1 to WP-9), each on its own branch, with plain locks and identity, independent of the module. Proposed: coordinator.
- **D3.** Throttle's tickets and markers are not migrated (P1-6). Proposed: coordinator.
- **D4.** Markers are judged read-only and never swept; adoptable state is adopted and deleted only under its existing lock. Proposed: coordinator.
- **D5.** In `Owned` the lock decides only for this kernel's records; all others are kept or go by a declared maximum age. Proposed: coordinator.
- **D6.** Trust model as above; privileged locks only in private folders. Proposed: coordinator.
- **D7.** Each format change lives beside the old one until a dated end (WP-3, WP-4, WP-6). Proposed: coordinator.
- **D8.** A stop point after WP-9: the module (WP-10 to WP-13) starts after the second review and only if the estimate below is accepted. Proposed: coordinator
  (and the user, because the total is above the range the user approved).

## Work packages

Days are agent-days with tests, hand-back and the reviews' fixes of that package. **(guess)** marks a wide-range guess; the others are estimated from the
files read. Every fix starts with a failing test that shows the named interleaving (ER-11).

| WP | What | Failing test first | Size |
|---|---|---|---|
| WP-1 | Sockets S7 and A16 (`fix/socket-live-owner`, being built), `claim_private`, the `fstat` check, Pitcrew's lock before `Supervisor::new` on every OS | a second server leaves the live socket; a refused Pitcrew start leaves configuration, state and runners untouched; a lock readable by others is refused | 1.25 to 2 |
| WP-2 | A8: lock per store; adopt, `retire`, both sweeps and the Storage clear | instance C sweeps while B has an adopted store of a dead A | 1 to 1.75 |
| WP-3 | A5 on `InstanceLock`, A11 "interrupted", old-record refusal | two takers of one dead lock; a reader between create and write; a one-second start difference | 1.25 to 2 |
| WP-4 | Row 6 with the two-format transition | an old-format taker against a new holder, and the reverse | 0.75 to 1.25 |
| WP-5 | Row 4 | a child killed while queued: the wait closes at observation; `Unknown` stays waiting; a no-record live waiter stays waiting | 0.5 to 0.75 |
| WP-6 | Rows 9 and 10, transition, missing `perl`, inheritance, Git for Windows | two takers; an orphaned install still holds; a daemon does not | 1 to 1.75 (guess: Windows) |
| WP-7 | Row 1: boot id in `own_namespace`, in or right after `fix/tool-hold-leak` | the same pid namespace inode with another boot id is foreign | 0.25 |
| WP-8 | S14, A6, A7: `ProcessId` with slack, lock on `instances/<pid>`, Debrief's copy deleted | a start shifted by a clock step keeps a live instance | 1.5 to 2.5 |
| WP-9 | Identity one-liners: A9, A15 (two readers), A17 | a handed-on pid per reader | 0.75 to 1.25 |
| WP-10 | The module | see the list below | 4 to 6.5 (guess) |
| WP-11 | Shared crates: S6, S13, S18 to S22 as far as not single-file | per row | 1.5 to 2.5 (guess) |
| WP-12 | Apps: A10, A12, A13, A14, A19 | per row | 1.5 to 2.5 (guess) |
| WP-13 | paddock-dev row 15 | per row | 0.75 to 1.5 (guess) |
| WP-14 | The narrow check | positive control | 0.75 to 1.25 |
| WP-15 | Rule `NEW-owned-records`, lessons entry, known-copies entries with dates | n/a | 0.25 to 0.5 |
| Reviews | one round per half; a second for the module and its trust model (ER-8) | n/a | 1 to 1.5 (guess) |

**WP-10's tests** (those missing from revision 1 are in bold): a killed owner is removed (SIGKILL, `TerminateProcess`); a live one is kept; a spawn's
copy of the descriptor only delays; **two sweepers at once, on both orders of open, lock and unlink**; **a sweeper between each pair of create
steps**; **a crash after every step of create and release**; **another machine, another boot, a cloned machine id on a network share, an unreadable identity**;
**ENOLCK and EIO from the lock on both sides, `locked: false` with a live and a dead owner, in and out of the pid namespace**; **a link, a
foreign uid, a wide mode, a 1 MiB record, a record whose content names a path**; **a live child of a dead owner**; **`ERROR_ACCESS_DENIED` while deleting; reading a
record while it is locked**; **the budget test**; **an old program version's record is kept**; and a control that deletes the lock check and
goes red (ER-33). Root-owned and other-uid cases run in CI's Linux container as uid 65534.

**WP-14, narrowed (P2).** Revision 1's check flagged every path built from a pid, hundreds of correct temporaries and log names. The check now
flags three things outside `paddock_proc`: a call that **removes** (`remove_file`, `remove_dir_all`, `safe_remove`) in a function that also judges a
bare pid (`paddock_proc::presence`, `sysinfo` `process(..)`); `create_new(true)` on a name ending in `.lock` or `.take`; and, in shell scripts,
`mkdir` on a name ending in `.lock`. Rust through `syn` (ER-42). Report-only until its first green run, review date, shrink-only register. What it
cannot see is recorded with it: a judgement made in another function.

**Order.** WP-1; then WP-2 and WP-3 (Debrief's release line); WP-5, WP-7, WP-4, WP-6 (tools); WP-8, WP-9; WP-14, WP-15. **Stop point and re-review.** Then
WP-10, WP-11, WP-12, WP-13. No package of the first half waits for WP-10.

## Estimate

| Part | Low | High |
|---|---|---|
| Live loss: WP-1 to WP-7 | 6 | 9.75 |
| Markers and identity: WP-8, WP-9 | 2.25 | 3.75 |
| Check and docs: WP-14, WP-15 | 1 | 1.75 |
| Reviews of this half | 0.25 | 0.5 |
| **B1, up to the stop point** | **9.5** | **15.75** |
| Module and adoption: WP-10 to WP-13 | 7.75 | 13 |
| Reviews of the module | 0.75 | 1 |
| **Total, full scope (B2)** | **18** | **29.75** |

The user approved **14 to 18** (the reviewer's wide-range guess). The full scope starts at the top of that range and its middle, about 24, is
about 6 days above 18. The firm part is WP-1 to WP-5, WP-7 to WP-9, WP-14 and WP-15; WP-6, WP-10 to WP-13 and the reviews are guesses. B1 alone
(9.5 to 15.75) is inside or under the approved range. Going on past the stop point needs the user's yes on the new total (ER-37).
The larger parts of the difference from revision 1 (10.75 d): the transitions, the trust and two-kernel rules with their tests, and A8 and
Debrief's lifecycle, which revision 1 priced as simple replacements.

## Review findings

Checked against the code at the evidence heads. "Holds" means the finding is right and fixed above.

| Finding | Verdict | Evidence and answer |
|---|---|---|
| P1-1 free lock is not disposable | Holds, and worse | `workspace_commands.rs:822` reopens a scratch store; the keep list is per instance, so A8 is a live loss today. Kinds L, A, M, I, O |
| P1-2 two sweepers | Holds | `claim_once` has no identity check. Create step 3, sweep step 4, state named by the nonce |
| P1-3 two kernels | Holds; also in the tool-hold branch | `judge` maps only `Unsupported`; `PID_NS_INIT_INO` is fixed. Machine in the name, boot in the record, local disk |
| P1-4 trust model | Holds | revision 1 had none; `InstanceLock` opens with default mode and follows links. Measured: a read-only open can take `LOCK_EX` |
| P1-5 Pitcrew | Holds, and worse on Windows | `host.rs:55` before `:75`; the refused service shuts down the adopted runners. Lock before `Supervisor::new` |
| P1-6 throttle | Holds | `slotflow.rs:271`: the marker names the slot holder's pid and a short `throttle mark` writes it; `lock.rs:1055`: the ticket name is the queue order; one root for all versions. Dropped |
| P1-7 row 4 | Holds | `status.rs` is pure and has no presence; "no record" would call old and unlockable waiters dead |
| P1-8 settle | Holds | `claim` waits 4 x 100 ms per held lock |
| P1-9 transition | Holds | old `wait_lock` unlinks an empty file after 5 s; old `toolchain_lock` sees only its folder |
| P2 A5, A8 | Hold | four A5 interleavings above; A8 as P1-1 |
| P2 row 9 | Holds | three ways above |
| P2 row 10 | **Partly right** | the lock is lost, but the second start fails with "Address in use" and nothing else is lost. Fixed with row 9, lowest priority |
| P2 crash windows, lock errors | Hold | tables above; `locked: true\|false` |
| P2 perl, inherited descriptors | Hold | measured; missing `perl` keeps `mkdir` with a warning |
| P2 Windows | Holds | std source and Microsoft's documentation above; no sidecar; no `DELETE_ON_CLOSE` for records |
| P2 children | Holds | `children` is required in a kind |
| P2 missing tests, WP-8 too wide | Hold | WP-10's list; WP-14 narrowed |
| Revision 1's own errors, found now | fixed | row 11 was not a bare-pid judge; rows 12 and 13 were correct; "S7 and A16 are the only live losses" was wrong |

## Risks

- **A plain lock is held by whoever can open it.** Hence private folders for privileged services. A lock file made world-readable by an older version is refused, not tightened.
- **Transitions can be forgotten.** Each has a dated known-copies entry.
- **The estimate of WP-10 is a guess**; a third of it is Windows and other-uid tests.
- **A kind declared O by mistake loses data.** The table is the only place; the reviewer of each adoption asks "does anybody reopen this?".
- **Network home folders:** `foreign` records pile up until their `max_age`; the count makes that visible.

## Consequences

Good: every known live loss goes with mechanisms the repository already has, and leaks go with one module that says what it kept and why. Bad:
one open descriptor per owned run folder, a lock file per store and per schedule that stays, two formats side by side for a while, and shell
locks that need `perl`.
