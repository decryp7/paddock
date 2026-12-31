# Features

What Dyno does, and honestly how far each feature is. Taming, cleanup and tuning are dropped ([ADR 0021](adr/0021-monitoring-only.md), listed in the [roadmap](roadmap.md#dropped)).
**Built** means the code exists and is tested; **Planned** means it is not in the code (see [roadmap.md](roadmap.md) for the work package).
How to use each page is in the [user guide](user-guide.md).

## Contents

- [Live monitoring](#live-monitoring)
- [History](#history)
- [Processes](#processes)
- [Why is it slow?](#why-is-it-slow)
- [Extras](#extras)
- [Health and startup](#health-and-startup)
- [Throttling, hardware life and what is normal](#throttling-hardware-life-and-what-is-normal)
- [Disk map](#disk-map)
- [Alerts and reports](#alerts-and-reports)
- [Tray, window and settings](#tray-window-and-settings)
- [Power](#power)
- [AI access](#ai-access)
- [What Dyno writes](#what-dyno-writes)
- [Extensibility](#extensibility)
- [Updates](#updates)
- [Later](#later)
- [Platforms](#platforms)

## Live monitoring

**Built.** The agent samples CPU (total, per core), memory (used, commit, pressure), disks (free space, throughput),
network, and GPU, battery, temperatures and fans where the OS tells; every sensor that is missing shows *why* (a `Reading`
with a reason), never a zero. Intervals adapt: 1 s and 2 s by default while someone watches, 2 s and 10 s when nobody does,
doubled on battery, stretched when Dyno itself is over its CPU budget. The dashboard shows tiles with sparklines, the top
apps by CPU and memory, and "Dyno: x % CPU, y MB" (its own overhead, measured; [architecture](architecture.md#dynos-own-overhead)).

## History

**Built.** The agent keeps raw points for a day, then 1-minute, 15-minute and hourly rollups with min, average and max (so a
short spike stays visible at every zoom level), per-app minutes for "top consumers", disk space for the forecast, timeline
events and boot records, in SQLite ([ADR 0008](adr/0008-storage-sqlite-and-retention.md)). History keeps running with the
window closed. Retention is configurable. A damaged database is moved aside and recreated. The **crashes** series comes from the Issues log below.

## Issues

**Built.** The agent reads what the OS itself recorded, read-only and with timeouts: macOS crash reports in
`~/Library/Logs/DiagnosticReports` and the unified log (`log show`), the Windows Event Log (Application, System, Windows
Update), the Linux journal and `coredumpctl`. Crashes, hangs, unexpected shutdowns, disk and memory errors, overheating, failing
services, running out of memory, update and driver failures are normalised, stored in SQLite and shown with a daily
**stability score** (0 to 100, a pure function of how often each kind happened), the apps and kinds with the most trouble, the
trend against the period before and each event's own text. A log that cannot be read is listed as
"could not be read: reason", never an error, and no score is claimed when none can be read, or for a day that nobody read. **Export for Debrief** saves the
period as JSON lines. Serious issues raise alarms; a crash loop raises the crash-loop alert; the health reason "crashing apps"
and the weekly report count crashes. See [ADR 0017](adr/0017-issues-and-the-program-baseline.md).

## New and unusual programs

**Built.** A transparency tool, not an antivirus. Dyno keeps a baseline of the programs seen on this PC, learning silently for a
configurable period (7 days by default) so a fresh install does not flag everything. After that it lists programs it has not
seen, and says **why** one may be worth a look ("unusual because it runs from a temporary folder, is not signed"): an unusual
place, a name one letter from a system program, an invalid or missing signature, many child programs or connections, a new
startup entry. An entry that is only new goes away by itself after 14 days; "Forget the programs Dyno knows..." starts the learning again.
Nothing ends or removes a program.

## Processes

**Built.** A tree grouped by application ([ADR 0003](adr/0003-process-grouping.md)); details per process (command line,
working directory, modules, connections, signer; on macOS and Linux today, Windows details are not wired yet); "what is locking
this file" (`lsof`, `/proc`; Windows not wired); open its folder. Your own and the system's processes are listed one by one; other accounts' processes are one **Other users** row, and details the OS withholds say *Unavailable* with the reason. `dyno snapshot` prints
all processes as they are now; the window has no page to compare two moments. Dyno has no way to act on any process.

![The page Network: connections grouped by program](screenshots/window/network.png)

**Network traffic per program** (Network page, process details): macOS from `nettop`, Linux from the kernel's per-socket TCP byte
counters (no root; other users' programs are not attributed), Windows needs administrator rights for the OS's per-connection counters, so the page says so. Where it cannot be read the page shows the reason instead of zeros.

## Why is it slow?

**Built.** `WhySlow` returns a diagnosis: a headline and causes (kind, confidence, evidence, the busiest apps behind each cause,
how many seconds were measured, and suggestions in words); `Anomalies` lists unusual behaviour; disk-full
forecasts come from history. The dashboard card shows the answer on request ("Check now") and links to the **Why slow** page:
every cause with what was measured, the apps involved, links to Processes / Network / Flight recorder / Health, **Run again**,
**Copy as text**, and the earlier results of this session. Suggestions only point to a screen; nothing here changes a process. The history of results is kept in the app for the session (the engine
does not store diagnoses).

## Extras

**Built** (WP-13), all read-only, on the **Extras** page; every tool runs with a timeout and a missing or refused tool becomes a sentence
saying why, never an empty screen.

- **What changed**: installs, updates, removals, new startup items, setting changes in a window you pick. Dyno compares
  the software and startup lists every few hours and says since when it has been watching; the first look is a silent baseline.
- **Sleep**: what keeps the computer awake (`pmset -g assertions`, `powercfg /requests`, `systemd-inhibit --list`) and what woke it
  (`pmset -g log`, `powercfg /lastwake`). Windows lists blockers only to administrators and says so.
- **Boot**: how long each start-up took until the desktop settled (recorded by the agent from now on), a sentence comparing the last
  recorded one with the usual, and on Linux and Windows which start-up the system measured last, how long it says it took, and what slowed it (`systemd-analyze blame`, Diagnostics-Performance events). macOS keeps
  no breakdown and says so.
- **Apps**: bytes received and sent per app (the OS's counters; macOS) and energy impact per app (macOS `top`); Windows and Linux say
  why there is no energy number.
- **GPU**: GPU use per process (macOS accelerator client time, Windows GPU Engine counters, NVIDIA `nvidia-smi pmon`); Linux with
  other graphics says it needs the vendor's tool.
- **Files**: large and duplicate files in a folder you choose. Duplicates are matched by SHA-256 after size and the first 64 KiB.
  View only: Dyno lists them with their folder; it opens, moves and removes nothing.
- **Inventory**: the installed software next to the hardware; **Export report** saves Markdown or JSON where you choose.
- **Maintenance**: windows (days and times) when Dyno's heavier background work may run: reading the OS logs and
  change recording. A click always runs.

## Health and startup

**Built** (view only). `Health` returns a score and grade with reasons (no fix buttons). `StartupEntries` lists what starts at
login (Windows: Run and RunOnce entries and Startup folders, not sign-in tasks and Store apps; macOS: launch agents, and login items through the privileged helper (Dyno 1.1.0; without it the page says they need administrator rights); Linux: autostart and user units), with a filter that hides
the operating system's entries. Dyno does not enable or disable an entry.

## Throttling, hardware life and what is normal

**Benchmarks** (ADR 0030) run only on a click, as a job with phases, a Cancel that always works, and no timeout. *Quick* and *Full* presets, a *Sustained processor* run (2 to 20 minutes, with clock and temperature beside the throughput, stopped by Dyno if the processor stays close to its critical temperature) and *Custom*. The picker shows about how long the run takes and the most it writes to each drive. The disk test writes one scratch file per chosen drive and never writes more than the amount shown. It bypasses the file system's cache where the drive allows that, and the result says so where it did not. It removes the file at the end, also after Cancel or an error. Only when its program could not be ended does the folder stay, until the agent's next start. Results show the median with the spread of the repetitions and mark an unsteady metric in words; no single score.

![The page Lifespan: how long the drive and the battery are likely to last](screenshots/window/lifespan.png)

**Built** ([WP-23](roadmap.md#wp-23-throttling-detector), [WP-24](roadmap.md#wp-24-disk-and-battery-life-forecasts),
[WP-25](roadmap.md#wp-25-is-this-normal-baselines), [ADR 0018](adr/0018-throttling-lifespan-and-baselines.md)). All three only
observe; nothing here changes a setting.

- **Throttling.** `Throttling` answers whether the CPU runs slower than it could while busy, and why: heat, a power limit, a
  battery-saving mode, or "unexplained" (with what could not be ruled out). It states how much speed is lost, how sure it is
  (low, medium, high) and the numbers behind it. A machine that does not report its clock or temperature gets "cannot tell" and a
  list of what it does and does not report. A lasting episode (busy and slow for 20 s) is stored with its cause, duration, share
  of speed lost and peak temperature; the **Throttling** page lists the last 30 days. The same detector names the cause in
  **Why slow**, and a lasting episode at medium confidence or better can raise an alarm.
- **Disk and battery life.** `Lifespan` forecasts "about 7 years of writes left (5 to 10 years)" for an SSD from its wear counter
  and bytes written, and "replace the battery in about 23 months (17 to 31 months)" from its capacity trend and charge cycles. Each
  forecast is a range with the readings it stands on and a confidence; with under two weeks (SSD) or four weeks (battery) of history
  it says so instead of guessing, and a part Dyno cannot read says why and what would help (installing smartmontools). A replaced disk or battery starts a new series. A part past its limit, or with under a year left at medium confidence,
  appears in Health, the weekly report and, if you allow it, as an alarm.
- **Is this normal?** Dyno learns, per metric (CPU, memory, disk writes, network, temperature, GPU) and per app (CPU, memory), what
  is usual for each weekday and hour, and says when the present is outside it in words ("higher than usual for Tuesday mornings",
  with the usual value and range). A new install learns silently for seven days (1 to 30 in Settings). The dashboard shows only what
  is unusual; alarms for values far above usual that last five minutes are off until you turn them on.
- **Where it reads from** (observe-only): macOS `pmset -g therm`, `ioreg` and, for SSD wear, `smartctl` when installed; Linux the
  kernel's thermal-throttle counters, cpufreq limits and `/sys/class/power_supply`, and `smartctl`; Windows `powercfg /batteryreport`
  and `smartctl`, with throttling inferred from the clock, the temperature and the power mode (Windows reports no reason). The
  Windows readers run only in CI and on Windows machines; macOS and Linux paths are tested here.

## Disk map

**Built.** A clickable map of where the space went: a ring chart of a volume (internal, external or network) or a folder, where
each ring is one folder level. Click a segment to make that folder the centre, use the breadcrumb or the centre to go back,
hover for name, size and share. The scan shows its progress, has a Cancel and is bounded in what it keeps. **Table** lists the same level.
It is a map to look at: Dyno deletes, moves and renames nothing; it only shows a folder in the file manager and copies its path or size.

**Saved maps (1.1, ADR 0029).** A finished scan is kept on this computer, in the
system cache folder (on macOS marked out of Time Machine backups; on Windows and Linux the cache folder, which backup tools usually skip, is not enforced), so the disk map opens on the last map at once after a restart, an update or a login,
with its age ("scanned 3 days ago", "saved") and, for a whole volume, the net change in used space since the scan (a net
figure: files deleted and files written add up). A cancelled or failed scan is kept too and marked partial. Nothing is read
again unless you choose **Scan again**, or set "Refresh when opened" in the settings (off by default: scanning a volume is the
heaviest thing Dyno does). The map you were looking at stays on screen, readable, with the new
pass's progress above it and **Show progress** for the growing tree; the page swaps to the new map when the pass is done, and
Cancel or a failed scan keeps the old map. The counter list and the installed-software list are kept the same way and
shown at once as "last known", with their age, while Dyno reads them again. In the settings under Disk map: keep them or not
(off forgets them all, with the saved counter list and software list), the space they may take (1,024 MB by default, 64 to 8,192), refresh when opened, and **Forget saved
maps**; each map has **Forget this map**. Sixteen maps at most, one per volume or folder; a map of a different disk
mounted under the same name is not shown.

Hidden space is one number. The largest files and the copies in a folder are on the page Extras.

**Planned.** What the hidden space is made of (purgeable space, snapshots, other volumes). Refreshing a saved map by reading only what changed (macOS
file-system events; the Windows change journal once the helper exists).

## Alerts and reports

![The page Alarms with four open alarms](screenshots/window/alarms.png)

**Built.** Alarms (low disk, overheating, crash loops, throttling) notify and follow an ISA-18.2 style lifecycle
([ADR 0013](adr/0013-alarms-lifecycle.md)); acknowledging, muting and notes are Dyno's own data and change nothing else. `WeeklyReport { weeksAgo }` builds the report for any of the last 52 weeks from stored data, in the engine:
health score and its trend, CPU and memory, the busiest apps, free space and the disk-full forecast per disk, the week's alerts
as issues, and what changed (installs, updates and startup entries seen). A week with nothing in it is a valid
report ("Nothing to report"). What Dyno does not know about a week (a score, its change, the load, crashes) is named with the reason,
never shown as 0 or "no change". The **Reports** page offers the last 12 weeks and exports the week as Markdown or a web page
(`SaveReport`, through the OS save dialog; dates in the export are in your time zone, which it names). The health score is recorded hourly while the app asks
for it (the dashboard and Reports do), so a week with no visit has no trend. A weekly OS notification is not built.
[WP-08](roadmap.md#wp-08-alerts-and-the-weekly-report).

## Performance counters

**Built.** The **Counters** page browses the raw performance counters the OS offers, found by name: first the objects, then an
object's counters with its instances, or a search by words (every word must match; best match first). Any counter can be charted
next to Dyno's own events (alarms, issues) for 5 minutes, 15 minutes or an hour, up to 32 at once with two
units on the axes at most. A counter that has gone (a device unplugged, a program ended) is shown as unavailable with the reason,
never as zero. Counters can be pinned (kept in settings, so they survive a restart), saved as named sets, and added to the
dashboard as a graph widget. Counters are read only while the page or a dashboard widget needs them; the engine bounds objects,
counters, instances, history points and results, and every call into the OS has a deadline. Windows uses PDH, with the names in the
user's language; macOS reads `vm_stat`, `netstat -inb`, `iostat -Id` and `sysctl`; Linux reads `/proc` (memory, paging, network,
disks, load, context switches and pressure). Running totals are shown as the rate per second. Per-device IOKit statistics are not
read. [WP-12](roadmap.md#wp-12-performance-counters-browser).

## Command line

The `dyno` command speaks the agent's own local protocol (ADR 0014): `status`, `why-slow`, `top`, `alarms`, `snapshot` and `counters` read, as text or `--json`; `awake`, `idle`, `wake` and `wake-schedule` ask the agent to act; `mcp` serves MCP to a host while Dyno is open. It ships in the installers. A `dyno` built for another protocol version than
the running Dyno refuses with a message. [cli.md](cli.md). [WP-27](roadmap.md#wp-27-dyno-cli).

## Tray, window and settings

**Built.** An icon with a live metric (CPU, memory, …, chosen in Settings; a template image on macOS) with a menu, and a small popup on macOS and Windows; closing the window destroys it and keeps the tray and the agent; when Start at login is on, Quit leaves the
agent measuring on macOS, and on Linux with the `.deb`; otherwise, and always on Windows and with the AppImage, Quit ends it too: a planned sleep doesn't come until Dyno is open
again, and of the planned wakes at most the next one, which the system may have already. Settings: tray metric and style, sampling intervals, history
retention, start at login, alert settings; light or dark, contrast and how close things stand are under Appearance. Light and dark themes with a colour-vision-checked palette
([ADR 0011](adr/0011-design-system.md)); the window is drawn with GPUI and has no web page inside.

## Power

**Built** (1.1.0, [ADR 0032](adr/0032-power-keep-awake-wake-on-lan-idle-actions-energy.md)). The Power page (tabs Keep awake, Sleep and shut down, Schedule, Wake devices), the tray menu and the commands `dyno awake`, `dyno idle`, `dyno wake`
and `dyno wake-schedule`.

Everything here works while Dyno runs. With "Start at login" on, planned sleep, wakes and keep awake go on after "Quit" on macOS, and on Linux with the `.deb`. An AppImage has to stay open.
Otherwise, and always on Windows, "Quit" stops them until Dyno runs again. Of the scheduled wakes at most the next one still comes on macOS and
Linux, because the system has it already.

- **Keep awake:** hold the computer awake for 30 minutes, 1, 2 or 4 hours, until a time of day, until you stop it,
  while a program runs, or while the computer is busy (up to 7 days with `dyno awake on --for`). The hold ends if Dyno restarts.
- **Idle and timed actions:** sleep, hibernate (Windows and Linux) or shut down after the computer has been truly idle for a
  while, or at a time of day, by the OS's normal path and never forced. Off by default; a countdown with Cancel comes first.
  Shutting down (and hibernating on Linux) needs Dyno to be running, because it opens a window with the countdown first; turn on "Start at login"
  for that. It then also goes ahead when the screen is off or locked, or another window covers Dyno. What isn't saved in other programs can be
  lost. An action whose time passed while the computer slept or was off is not made up for: Dyno waits for its next time and says so.
- **Scheduled wakes:** wake this computer at a time you choose, keep it awake for a while, wake chosen computers and run one
  fixed task. Off until you turn it on in Settings; on macOS, and on Linux with the `.deb`, the administrator helper sets the wake. An AppImage has no helper and can't set one.
- **Wake-on-LAN:** save other computers and wake them, or test whether one wakes; a check of this computer says whether it can
  be woken. Their passwords are kept by the credential store on Windows and Linux,
  and on macOS in files that only you can read.

## AI access

**Built** (1.1.0, family [ADR 0007](../../../docs/adr/0007-mcp-servers-across-the-family.md) and ADR 0032 decision D7). **Settings > AI access**, off by default, lets a program on this
computer that speaks MCP read eight reading tools (a system summary, CPU and memory, disks with drive health, the top
programs, a network summary, alarms, the history of one metric, sensors) and two power readings (power state, saved
computers). Two actions, waking a saved computer and keeping this one awake for up to 12 hours, stay hidden until you allow
each by name. Dyno listens on this computer only, while it runs and a key exists; `dyno mcp` bridges a client that starts
commands. Sleep, shut down, timed actions and scheduled wakes are never tools.

## What Dyno writes

**Built.** Dyno keeps its own data. Taming, cleanup and tuning are dropped ([ADR 0021](adr/0021-monitoring-only.md)); keep awake, Wake-on-LAN, scheduled wakes and sleep, hibernate (Windows and Linux) or shut-down after idle or at a set time run as you set them up ([ADR 0032](adr/0032-power-keep-awake-wake-on-lan-idle-actions-energy.md)). The agent runs with your own rights, and a figure the OS withholds says *Unavailable* with the reason
(user guide, [Running with your own rights](user-guide.md#running-with-your-own-rights)). An optional administrator helper, turned on in Settings, reads what needs administrator rights, sets Dyno's own scheduled wakes (macOS, and Linux with the `.deb`) and installs the pinned disk-health tool on request (Windows), with an audit log (ADR 0027). Tests act only on processes and folders they create.

## Extensibility

**Partly built.** Out-of-process Rust plugins (`dyno-plugin-api`, `dyno-plugin-host`, an example plugin; guarded with timeouts,
a memory cap and quarantine) are built and listed in Settings; they are sensors only, and their contributions are minimally wired
([G5](roadmap.md#known-gaps-in-the-foundation)). Declarative TOML packs (read-only data) are planned for after 1.0
([WP-15](roadmap.md#wp-15-declarative-toml-packs-later-after-10)). See [plugins.md](plugins.md) and [ADR 0007](adr/0007-extensibility-three-tiers.md).

## Right-click search and hash search

- **Search the web** (Processes, Network, Issues, New and unusual menus): a dialog with the text, private details removed
  (home folders, user and computer names, IP and e-mail addresses, GUIDs, serial numbers) and what was removed. Edit it; nothing
  leaves the computer until Search, which opens your browser.
- **Search file hash on VirusTotal**: Dyno computes the SHA-256 on your computer, shows it, and on a click opens VirusTotal's page
  for that hash. Nothing is uploaded.
- **Hide system entries** (Health): leaves out the operating system's start-up entries, with a count.
- **Network changes on the timeline**: Wi-Fi joins and leaves, VPN up and down, IPv4 address changes.

## Updates

Dyno looks for a newer version a minute after it starts and then once a day, until you turn that off, and whenever you ask. A build that is no
release has no key for updates: it never looks, and its page says so. Download and install are a click each, and only a package that is signed for Dyno is installed. How it goes on
each system: [user guide](user-guide.md#updates).

## Later

After 1.0 (all in [roadmap.md](roadmap.md)): declarative read-only packs (WP-15), an optional local web API (WP-16), "Explain
this" via Pitwall (WP-17), suite tie-ins (WP-30), session recording to CSV or Parquet (WP-31) and a multi-PC LAN view.

## Platforms

| | Windows 10 / 11 | macOS 13+ | Linux (systemd) |
| --- | --- | --- | --- |
| Sensors | CPU, memory, disk, network through performance counters | sysinfo plus memory pressure, GPU | sysinfo plus PSI, diskstats, hwmon, GPU |
| Details of a process, locks of a file | not read yet | built | built |
| Start-up entries, facts | built | built | built |
| Agent at login | per-user Run entry | launch agent (`SMAppService`) | `.deb`: systemd user unit; AppImage: Dyno itself opens |
| Package ([releases](releasing.md)) | installer for every user of the PC | `.dmg` with the app, sealed with our own certificate; an update fetches `.app.tar.gz` | `.deb`; AppImage, which can't install the helper |
