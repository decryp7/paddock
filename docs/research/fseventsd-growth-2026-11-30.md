# Why fseventsd grows on the development Mac (2026-11-30)

Short research note, asked for by the user on 2026-11-30. fseventsd sat at about 100% CPU with 11.1 GB of memory after 3 days
up; on 2026-11-21 it was 12.7 GB after 6.5 days (docs/lessons.md, "Two real-folder watcher tests timed out on the Mac").
A saturated fseventsd slows or drops events for every FSEvents client: the IDEs, Time Machine, and our watcher tests
(`crates/paddock-watch/tests/it/native.rs`, `crates/paddock-packs/tests/it/native.rs`).

All measurements below were read-only and taken as the normal user: nothing was restarted, killed or reconfigured.
Volumes are named by role: **the system data volume** (the internal APFS Data volume), **the dev volume** (the external
APFS volume with the worktrees, build folders, run logs and caches) and **the archive volume** (a second external APFS
volume). Raw paths stayed on the machine; the tables give categories only.

**Heads read** (ADR 0091): Paddock `origin/main` f94b1f2768f5 (2026-11-30). macOS 27.2.1 (26B131). No Paddock code is
changed or relied on beyond the two watcher tests and the lesson cited above.

## 1. What Apple documents

**Verified (Apple's text):**

- The kernel passes file-system changes to a daemon that "filters this stream and sends out notifications"; events are per
  directory and "the file system events daemon also coalesces multiple notifications on a given directory if they occur in
  a short period of time". The history is "a persistent database which stores a record of all changes throughout time", and
  "the file system events API provides the foundation for Apple's backup technology" (Time Machine). File System Events
  Programming Guide, *Technology Overview*:
  <https://developer.apple.com/library/archive/documentation/Darwin/Conceptual/FSEvents_ProgGuide/TechnologyOverview/TechnologyOverview.html>.
- The history is "stored in a series of files in the `.fseventsd` directory at the root level of each volume (accessible
  only by the root user)", in a format that "may change at any time". **To disable logging on a volume** ("for creating a
  backup volume, for example"): create `.fseventsd` at the top of the volume and an empty `no_log` file in it. History can
  be removed only up to an event ID (`FSEventsPurgeEventsForDeviceUpToEventId`). *File System Event Security*:
  <https://developer.apple.com/library/archive/documentation/Darwin/Conceptual/FSEvents_ProgGuide/FileSystemEventSecurity/FileSystemEventSecurity.html>.
  Both pages are the archived guide (last revised 2012); Apple has no newer prose guide.
- **Dropped events are part of the contract.** The SDK header (`FSEvents.framework/Headers/FSEvents.h`, Xcode's macOS SDK
  on this Mac): `kFSEventStreamEventFlagUserDropped` or `KernelDropped` "may be set in addition to the
  kFSEventStreamEventFlagMustScanSubDirs flag to indicate that a problem occurred in buffering the events ... and that the
  client must do a full scan of any directories ... being monitored by this stream."
- Apple documents **no** setting for fseventsd's memory, no per-folder exclusion from FSEvents, and no mount option that
  turns FSEvents off. There is no `fseventsd` man page.
- Spotlight's Search Privacy list excludes folders or disks from Spotlight
  (<https://support.apple.com/guide/mac-help/mchl1bb43b84/mac>); `tmutil addexclusion` excludes items or volumes from Time
  Machine (`man tmutil`). Neither stops FSEvents from recording or delivering events: they only change what those two
  clients do with them.

**Read, not verified (Apple Developer Forums, not documentation):** thread 849819, "fseventsd cleanup cursor exhaustion and
notification stalls on macOS 26.7.1" (<https://developer.apple.com/forums/thread/849819>, October 2026, feedback
FB25090184, FB25224901, FB25346707). A user's disassembly reports that fseventsd's in-memory event table cannot grow past
**262,144 buckets**, and that once it stops resizing, a cleanup scan cursor can stick and zero-reference records stop being
freed: memory and CPU climb and notifications stall until fseventsd restarts. Workloads named: large Bazel build trees, AI
coding agents, continuous backup. Apple DTS replied: "there are definitely bugs here as FSEvents shouldn't impact the system
under basically 'any' load", guessed that "multiple clients monitoring the overall file systems" make it hold more event
data, and recommended moving the busy tree into its own file system, either a separate APFS volume or a disk image. No fix or
patched build is named. Another report in the thread was on macOS 27.0.1.

## 2. What this Mac shows

### 2.1 The daemon

| Measure (2026-11-30) | Value | How |
|---|---|---|
| Uptime of fseventsd | 3 d 0 h 34 min (since boot) | `ps -o etime` |
| CPU | 101.8% (`ps`), 103.3% (`top -l 2`) | |
| Resident memory | 11,925,872 KiB at 16:17; 12,264,544 KiB at 16:27; 12,526,864 KiB at 16:33 | `ps -o rss`; **+587 MiB in 16 min** |
| Threads | 15 | `top` |
| Memory map | not measured: `vmmap` needs root for a root daemon | |

The growth rate is not steady. 11.1 GiB in 3 days is about 3.7 GiB a day; the 10-minute window above ran at about 2 GiB an
hour, during agents' builds, test runs and a `worktree add`. My own subscriber (2.3) was also running in that window, and the forum
thread suggests clients can make fseventsd keep more data, so the window is an upper bound, not a rate.

### 2.2 fseventsd's own log (`log show --predicate 'process == "fseventsd"' --last 24h --info --debug`, summarised)

| Message (counts over 24 h) | Count | Meaning |
|---|---|---|
| `client_buffer_flush: sending client(...) USER DROPPED event to pid <backupd>` | 127,338 | Time Machine's event buffer overflowed. All 127,338 went to one pid, `backupd`, in bursts at each hourly backup (10:19, 11:16 to 11:17, 12:16 to 12:17, 13:16, 14:17 to 14:18, 15:18). |
| `event table has grown too large. (filled 196608 / mask 0x3ffff)` | 1 (12:37) | The in-memory table is at 262,144 buckets (mask 0x3ffff) and 75% full, which is **the size cap the forum thread describes**. It cannot double again. |
| `handle_vfs_event: mount_point(...) dev(...) will be completely ignored` and `DI_IGNORE_ME` | 7 and 122 | The Time Machine backup image mounted at each backup is ignored. This is expected. |
| `fsevent_add_client: no bundle id available` | 131 | New command-line clients (no app bundle), about 5 an hour. |
| `purge_history_policy` | 9 (03:41) | The nightly history purge ran for the system data volume, the dev volume and the archive volume. |

So, on this boot: **the table has reached its cap** (the state the forum thread ties to runaway memory and CPU), and Time
Machine loses its live event feed at every backup. A client that receives `MustScanSubDirs` must rescan what it watches
(header, above). Whether `backupd` then scans the whole system data volume was not seen in its log: its 16:21 backup logged
"Finished collecting events from volume Data" and copied 140 items.

### 2.3 Which paths make the events

fs_usage needs root, so I counted events with a small FSEvents subscriber of my own: one stream on `/` with file-level
events and 1 s latency, counting per path for a fixed time, then sorting paths into categories (the scratch program and
its category rules are not committed; they are a 50-line Swift file around `FSEventStreamCreate`). It sees what the user
may read, which here is all of the dev volume and the user's temp folders. Three windows:

| Category | Window A, 120 s | Window B, 120 s | Window C, 600 s |
|---|---|---|---|
| Events delivered | 17,913 | 18,038 | 110,261 (184 a second) |
| Dropped (`MustScanSubDirs`) in my own stream | 13 | 56 | 340 |

Window B and C by category (share of events):

| Category | B, 120 s | C, 600 s | Volume |
|---|---|---|---|
| cargo target folders (`incremental`, `deps`, `.fingerprint`, nextest output) | 12.8% | **55.9%** | dev |
| per-user temp folder (test fixtures) | 31.9% | **20.5%** | system data |
| git metadata (refs, logs, locks, config) | 20.1% | 8.3% | dev |
| sccache local cache | 0.1% | 3.8% | dev |
| git objects (main repository) | 9.9% | 3.2% | dev |
| worktree checkouts (sources) | 21.8% | 3.1% | dev |
| user Library, system db, /tmp, other | 2.9% | 4.9% | system data |
| node_modules, run logs | 0.3% | 0.2% | dev |

What the categories are, from the path shapes:

- **Per-user temp folder** (`$TMPDIR` on the system data volume): test fixtures made by `tempfile` (`.tmpXXXXXX`), each a
  git repository (`.git/objects`) or a copy of the repository (`copy/crates`, `copy/ui`). These are the Paddock test suites
  run by agents on this Mac (paddock-dev, testkit). They are on the system data volume, which is the volume Time Machine
  backs up.
- **Worktree checkouts** (dev volume): a `./dev worktree add` writes one full checkout, about 4,000 events for one
  checkout in window B.
- **git metadata** (the main repository's `.git` on the dev volume): objects, `refs`, `logs/refs`, `config.lock`,
  `index.lock`, `HEAD.lock`, and the worktree wait files. Every worktree's git writes land in the one shared `.git`.
- **cargo target folders** (dev volume): `incremental`, `deps`, `.fingerprint`, `nextest` output.
- **sccache, node_modules, run logs**: small in every window. sccache's local cache barely shows (16 events in B);
  node_modules is cloned from the shared cache by `worktree add`, which appears under worktree checkouts.

**Ranking by evidence (window C, the longest):** (1) cargo build folders on the dev volume, more than half of all events;
(2) test fixtures in the per-user temp folder on the system data volume, about a fifth; (3) git metadata, objects and
worktree checkouts on the dev volume, about a seventh, in bursts at each `worktree add`; (4) sccache; then everything else.
The short windows show how bursty it is: in window B, with a `worktree add` running and no large build, checkouts and git
were half the events. **Most events come from the dev volume, which is already a separate APFS file system** (Apple DTS's
recommended layout), so separation alone has not kept the one daemon, which serves every volume, below its table cap. Time
Machine does not make the events, but it is the client that loses them. The ranking depends on what agents happen to be
doing: three windows on one afternoon, at load 7 to 22, are a sample, not a profile.

### 2.4 Time Machine and Spotlight state (read-only)

- `tmutil isexcluded`: the dev volume and the archive volume are **already excluded** from Time Machine; the system data
  volume is included. The destination is a network disk. The backup log names one volume, "Data".
- `mdutil -s`: Spotlight **indexing is already off** on the dev volume and the archive volume; it is on for the system data
  volume.
- Whether a `no_log` file already exists on either external volume: not measured (`.fseventsd` is root-only).

## 3. Common practice

| Option | Who recommends it | What it changes | What breaks |
|---|---|---|---|
| Put the busy tree on **its own APFS volume** | Apple DTS in forum thread 849819 | Separates the tree's events from the volumes other clients watch | Nothing: already done for the worktrees and builds (the dev volume). Not done for the test temp folders. |
| Exclude from Spotlight (Search Privacy, `mdutil -i off`) | Apple's Mac User Guide; Flavio Copes, "Why parallel coding agents can make your Mac work harder" (<https://flaviocopes.com/mac-agent-file-churn>) | Spotlight stops indexing it | Finder and Spotlight search stop finding files there. It does **not** stop FSEvents. Already done for the dev volume. |
| Exclude from Time Machine (`tmutil addexclusion`) | `man tmutil`; Eclectic Light (<https://eclecticlight.co/2021/08/03/knowing-what-not-to-back-up-and-how/>) | backupd skips it | No backup of it. Does not stop FSEvents. Already done for the dev volume. |
| `.fseventsd/no_log` on a volume | Apple's FSEvents guide ("for creating a backup volume") | fseventsd stops writing that volume's on-disk history | Any client that asks for events **since an earlier ID** (Time Machine, backup tools, apps that resume after a restart) cannot catch up on that volume and must rescan. Whether **live** streams on that volume still get events is not documented; reports disagree (hostilefork, <http://blog.hostilefork.com/trashes-fseventsd-and-spotlight-v100/>, says notifications break). It does not touch the in-memory table, so it does not obviously help the cap in 2.2. |
| Restart fseventsd when it runs away (`sudo killall fseventsd`; launchd restarts it), or reboot | The forum thread's reporters; a published watchdog (<https://github.com/Hixie/contraptions/tree/main/fseventsd-watchdog>) | Memory back to MB, events prompt again (measured here on 2026-11-21: 0 of 100 lost, about 10 ms each) | Every live stream on the machine is cut: clients see `MustScanSubDirs` or `RootChanged` and rescan; Time Machine's next backup may rescan. An IDE or watcher that does not handle it can miss changes until reopened. |
| Mount options | none found | APFS has no mount option that turns off FSEvents | n/a |

Common practice for developer Macs, in short: keep build output and caches off the system volume, exclude them from
Spotlight and Time Machine, let watchers ignore build folders, and restart fseventsd (or reboot) when it runs away until
Apple fixes the daemon. `no_log` is used for backup and scratch disks that no client resumes on, not as a performance switch.

## 4. Recommendation

Ranked. Steps 1, 3 and 4 are for the user to run; Paddock changes nothing on the system.

1. **Now, and whenever fseventsd is at about 100% CPU and over a few GB: restart it at a quiet moment** (no backup running,
   no watcher tests in CI on this Mac). It is the only measure shown here to restore prompt events.
   - Check: `ps -o etime,pcpu,rss -p "$(pgrep -x fseventsd)"`
   - Restart: `sudo killall fseventsd` (launchd starts it again within a second; check with the same `ps`).
   - Undo: none needed; a reboot is the alternative.
   - Risk: every running watcher (IDEs, `notify`, backupd) gets a rescan signal; reopen a project if an IDE misses changes.
2. **Make fewer events at the source (Paddock work, WP-1 and WP-3).** No system setting removes events; only less churn does.
   - Test fixtures are the largest source on the system data volume, the one Time Machine drains (2.2, 2.3). Pointing the
     agents' test runs at a temp folder on the dev volume (already excluded from Spotlight and Time Machine, already its own
     file system) moves them off it (WP-1). CI's macOS jobs on this Mac use a per-job temp folder that is also on the
     internal disk (the `job-tmpdir` line quoted in docs/lessons.md, 2026-11-21), so WP-1 covers them too.
   - Cargo build folders are the largest source overall. Whether turning off incremental compilation for test builds
     (common in CI, and sccache does not cache incremental crates anyway) cuts the events without costing build time is a
     measurement, not a recommendation yet (WP-3).
3. **Not recommended now: `no_log` on the dev volume.** It is the documented switch, nothing that resumes from history needs
   the dev volume (Time Machine excludes it, Spotlight is off), so the risk is low; but it only stops the on-disk journal, and
   the evidence (2.2) points at the in-memory table, which it does not obviously touch. If the user wants to try it as an
   experiment, measure fseventsd's RSS growth per hour for a day before and after:
   - Do: `sudo touch "/Volumes/<dev volume>/.fseventsd/no_log"`, then unmount and mount the volume again (or reboot).
   - Undo: `sudo rm "/Volumes/<dev volume>/.fseventsd/no_log"`, then remount.
   - Risk: live watchers on the dev volume (IDEs, watcher tests whose folders are there) may stop getting events. Run
     `crates/paddock-watch`'s native test with its folder on the dev volume once after the change; if it fails, undo.
4. **Fallback: a weekly reboot**, if step 1 is needed more than about twice a week.
5. **File feedback** with Apple citing FB25090184 and the "event table has grown too large (filled 196608 / mask 0x3ffff)"
   line, so the duplicate is counted.

**Work packages (Paddock):**

- **WP-1 (about 0.5 agent-day):** the test runner (`./dev throttle` / nextest profiles on macOS) sets `TMPDIR` to a kept,
  declared folder on the dev volume (docs/kept-folders.toml entry, owner, size limit, eviction; ER-51, ER-62: the folder comes
  from `git config paddock.worktreeRoot`, never a path in code). Measure with the subscriber method of 2.3: events on the
  system data volume during one `paddock-dev` test run, before and after.
- **WP-2 (about 0.25 agent-day):** the host check that the watcher tests print on timeout (`HOST_HINT`) also names the
  restart step of 1, and `./dev load` reports fseventsd's CPU and RSS beside the host load, so a runaway is seen before
  a test times out.
- **WP-3 (about 0.5 agent-day, measurement only):** count events (2.3 method) and time one cold and one warm build of `crates`
  with `incremental = false` in a profile against the default, interleaved A/B (ER-28); record in docs/benchmarks.md (rule 48)
  and recommend only if build time does not get worse.

Against common practice (ER-37): the user's steps are the common practice (restart when it runs away, reboot as fallback);
WP-1 to WP-3 total about 1.25 agent-days, and the cheaper option is to do none of them and only restart.

## 5. Not measured

- fseventsd's memory map (`vmmap` needs root) and the live client list with their watch scopes (no read-only tool).
- `fs_usage` (needs root): the ranking in 2.3 comes from an FSEvents subscriber instead, which sees only paths the user may
  read and may itself drop events (it did: 13, 56, 340).
- Whether `no_log` stops live delivery on macOS 27, and whether it changes the in-memory table.
- The size of each `.fseventsd` folder (root-only).
- Whether backupd does a full scan after its dropped events.
