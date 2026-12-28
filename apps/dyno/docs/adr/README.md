# Architecture decision records

Numbered, immutable once accepted (supersede with a new record rather than rewriting). Code comments cite these numbers,
so the numbering is fixed.

| # | Decision |
| --- | --- |
| [0001](0001-architecture.md) | A pure core, OS adapters behind ports, four kinds of process (app, agent, helper, plugins) |
| [0002](0002-sampling-architecture.md) | A per-user agent samples; the app subscribes to pushed updates; Dyno stays near 1 % CPU |
| [0003](0003-process-grouping.md) | Processes grouped by application |
| [0004](0004-cpu-taming-and-throttling-methods.md) | Superseded by 0021. CPU taming rules with an escalation ladder; per-OS throttling methods; crash recovery |
| [0005](0005-cleanup-safety.md) | Superseded by 0021. Cleanup safety: admission policy, preview, recoverable deletes |
| [0006](0006-privileged-helper-and-observe-only.md) | Observe-only by default; a privileged helper installed on first use (write parts superseded by 0021; no helper in 1.0) |
| [0007](0007-extensibility-three-tiers.md) | Extensibility: built-in core, TOML packs, out-of-process plugins |
| [0008](0008-storage-sqlite-and-retention.md) | SQLite in the agent, raw samples for a day, rollups for months |
| [0009](0009-native-feel.md) | The window behaves like a desktop application (Debrief ADR 0028) |
| [0010](0010-platforms-and-services.md) | Per-user agent on every OS: launch agent, systemd user unit, Windows Run entry |
| [0011](0011-design-system.md) | Design tokens, system fonts, two themes, a colour-vision-checked palette |
| [0012](0012-widgets-and-tray-items.md) | Widgets and tray items are versioned data (editable dashboard, several menu-bar items) |
| [0013](0013-alarms-lifecycle.md) | Alarms: an ISA-18.2 style lifecycle in a pure state machine |
| [0014](0014-local-api-cli-and-integrations.md) | One versioned, local-only, authenticated protocol for the CLI, the API and integrations |
| [0015](0015-benchmarks-network-and-ip-lookup.md) | Benchmarks on click out of process; sockets through a port; IP lookup is a browser hand-off |
| [0016](0016-privileged-helper-install-and-ipc.md) | The privileged helper: a registered system daemon, installed on a click, one authorised user, closed action list (read-only since 0021; not in 1.0, planned for 1.1) |
| [0017](0017-issues-and-the-program-baseline.md) | Issues from the OS logs behind a port; a baseline of programs that explains, never accuses |
| [0018](0018-throttling-lifespan-and-baselines.md) | Throttling episodes, hardware life forecasts as ranges and learned baselines: pure judging, read-only readers, evidence before alarms |
| [0019](0019-watched-folders-and-browser-lookups.md) | Sweeps superseded by 0021. Watched folders sweep into the quarantine only, previewed first; web and hash searches are browser hand-offs |
| [0020](0020-extras-backup-checks-and-taming-proof.md) | Extras and backup health behind a ToolRunner; the login-shell PATH resolver; taming rules that expire and prove their effect; backup health removed in 1.1.0 |
| [0021](0021-monitoring-only.md) | Monitoring only; any privileged helper is read-only and there is none in 1.0 (supersedes 0004 and 0005, amends 0006, 0007, 0016, 0018). Superseded in part (2026-11-06) by 0027 and 0032 |
| [0022](0022-helper-installed-with-the-app.md) | Overtaken by ADR 0027 (user, 28 December 2026). It adopts parts of it for 1.1.0 (helper-installed updates are not built): the helper is installed with the app on all three OS (per-machine NSIS, an unsigned .pkg, .deb scripts), runs nothing from a user-writable place, installs Dyno's signed updates itself, and reads all processes in bounded, scoped shapes |
| [0023](0023-paddock-app-shell.md) | The UI runs on the Paddock app shell and the shared dialog API: pages as contributions, OS-window dialogs with declared actions, the shell's settings, notifications and tray popover, a token bridge over `--pd-*` |
| [0024](0024-local-days-through-a-zone-port.md) | Local days, hours and minutes come from a time-zone port read from the OS (daylight saving included), never a stored offset |
| [0025](0025-supervisor-state-machine.md) | The agent supervisor is a pure state machine with one owner thread: explicit phases, numbered answers, quit decided once, a bounded model check with the five historical bugs as mutants |
| [0026](0026-macos-sockets-from-the-kernel-list.md) | macOS sockets come from the kernel's `pcblist_n` lists, never from a sweep over other programs' descriptors (Accepted) |
| [0027](0027-helper-for-1-1-0.md) | Dyno 1.1.0 (Accepted): the helper is switched on in Settings (one OS prompt), runs from a protected copy as a system service started with the OS, answers scoped read requests (processes, traffic, login items, SMART through on-demand smartmontools, firewall, counters) over `paddock-ipc`; packaging unchanged |
| [0028](0028-tray-items-keep-their-place.md) | Every menu-bar item is its own native icon with a stable OS identity (autosave name, GUID) so its place survives restarts and updates |
| [0029](0029-saved-views-disk-map-cache.md) | Saved views: disk-map scans (and the counter catalog and software list) kept in a rebuildable `cache.db` with one writer thread, shown at once with their age, refreshed on demand and swapped when done (Accepted) |
| [0030](0030-benchmark-tool.md) | The benchmark tool (Accepted): per-drive disk with direct I/O and a wear budget, CPU with a sustained run, STREAM-style memory and a latency sweep, GPU through wgpu in its own runner; runs as a cancellable job, at normal priority (rule 52), with repetitions, spread and method versions (amends 0015) |
| [0031](0031-network-threat-lists-world-map-and-firewall-view.md) | Network threat lists, the connections world map and a read-only firewall view: core features over opt-in downloaded data (Accepted) |
| [0032](0032-power-keep-awake-wake-on-lan-idle-actions-energy.md) | Power: keep awake, Wake-on-LAN, idle and timed sleep or shut down, scheduled wake and an energy report; amends 0021 and 0027 (Accepted 2026-11-03) |
| [0033](0033-no-test-fake-in-a-release-build.md) | No test fake in a release build: fakes compiled only for tests, every platform names every port, a wiring test and a shipped-feature check; real Windows readers for startup items, facts and file locks (Accepted 2026-11-08, for 1.1.1) |
| [0034](0034-newer-only-state.md) | Newer-only state: what is read under a lock is stored, pushed or installed only if nothing newer was stored (a generation and a newer-only slot; the settings carry a revision), replacing a dozen per-instance races (Accepted 2026-11-19) |

New records: copy the shape of an existing one (status, related, context, decision, consequences). ADR numbers are
allocated at merge time; renumber on a clash and fix the code comments that cite them.
