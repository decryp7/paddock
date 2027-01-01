<div align="center">

<img src="docs/images/dyno-icon.svg?v=b33176be" alt="Dyno icon" width="96" height="96">

# Dyno

**Watches your PC.** A background agent samples the machine and keeps its history while the window is
closed; the app shows what is happening, says in plain words why it is slow, raises alarms, maps the disk and runs
benchmarks on click. When you set it up, it keeps the computer awake and wakes other computers, and it can sleep, hibernate (Windows and Linux) or shut down the computer after idle or at a set time ([ADR 0032](docs/adr/0032-power-keep-awake-wake-on-lan-idle-actions-energy.md)). On **Windows, macOS
and Linux**.

A dynamometer measures an engine under load and shows where the power goes: Dyno does that for your computer.

</div>

![Dyno: See why your PC is slow](docs/images/dyno-hero.svg?v=62e715fa)


> **Status.** The newest published version is 1.1.0. This source is the version after it, with a new window and under the new name Paddock Dyno;
> it is not published yet. Dyno is a monitor: it shows, explains and warns, and changes nothing by itself. Taming, cleanup and tuning are
> dropped, not postponed ([ADR 0021](docs/adr/0021-monitoring-only.md)). [docs/features.md](docs/features.md) says exactly what is real
> and [docs/roadmap.md](docs/roadmap.md) lists what is left.

New here? The [user guide](docs/user-guide.md) begins with the first ten minutes. You know Dyno 1.1.0? Read
[Coming from Dyno 1.1.0](docs/user-guide.md#coming-from-dyno-110).

![The page Alarms with four open alarms](docs/screenshots/window/alarms.png)

## At a glance

A per-user **agent** measures and keeps the history whether or not the window is open; an unprivileged **app** (window
and tray) shows it and sends requests over one local IPC; a pure Rust **core** holds every rule (grouping, diagnosis,
alarms, health, forecasts); thin **adapters** per OS read the counters. Everything runs with your own rights: what the OS shows only to administrators is marked *Unavailable* with the reason. An optional administrator helper reads those figures, sets Dyno's own scheduled wakes (macOS, and Linux with the `.deb`) and installs the pinned disk-health tool on request (Windows). Details: [architecture](docs/architecture.md) and every diagram in
[docs/design.md](docs/design.md).

## Why Dyno

Task managers show numbers; cleaners and "boosters" change things behind your back. Dyno does the first well and never
does the second:

- **Measures and explains.** Dyno keeps its own data (history, settings, alarm acknowledgements and notes). Power actions run as you set them up ([ADR 0032](docs/adr/0032-power-keep-awake-wake-on-lan-idle-actions-energy.md)).
- **Explains, not just counts.** Processes are grouped into applications, the diagnosis names the likeliest cause with its
  evidence, anomalies are called out, and history keeps short spikes visible.
- **Light.** Adaptive sampling, one SQLite writer, no web page. The agent of the earlier version used about 2 to 3 % of one core and 24 MB
  on a 14-core M4 Mac mini; this version isn't measured yet (see [Dyno's own overhead](docs/architecture.md#dynos-own-overhead)).
- **Local only.** No telemetry, no cloud, no accounts.
- **Cross-platform.** Windows, macOS and Linux, each with its own service manager.

## Key features

![Dyno features](docs/images/dyno-features.svg?v=be3ece4f)

![How Dyno works](docs/images/dyno-how-it-works.svg?v=930f1cc0)

Every feature, with its state, is in [docs/features.md](docs/features.md). Built today:

1. **Live dashboard.** CPU, memory, disk, network, plus GPU, battery, temperatures and fans where the OS tells (otherwise
   a reason, never a zero), with sparklines, a history chart, what Dyno itself uses and a health score. You arrange the
   cards yourself.
2. **History that survives closing the window.** Raw points for a day, then 1-minute, 15-minute and hourly rollups holding
   min, average and max ([ADR 0008](docs/adr/0008-storage-sqlite-and-retention.md)).
3. **Processes by application.** A tree grouped by app ([ADR 0003](docs/adr/0003-process-grouping.md)), sortable and
   searchable, with details (command line, libraries, connections, signer), "what is locking this file" and open file location.
   On Windows most details and the locks are missing.
4. **Why is it slow?** A diagnosis with causes, confidence, evidence and suggestions; anomalies; disk-full forecast;
   throttling, SSD and battery life ranges and learned baselines ([ADR 0018](docs/adr/0018-throttling-lifespan-and-baselines.md)).
5. **Alarms, issues and the weekly report.** Alarms that notify with an ISA-18.2 style lifecycle
   ([ADR 0013](docs/adr/0013-alarms-lifecycle.md)); crashes and errors from the OS logs with a stability score
   ([ADR 0017](docs/adr/0017-issues-and-the-program-baseline.md)); a report for each of the last 12 weeks.
6. **Health and startup items,** with reasons only: Dyno shows, it does not fix.
7. **Disk map, counters, extras.** A disk map (a ring chart of a volume or folder where a click goes a level in, with a live scan you can cancel; it is kept for the next time), a performance-counter browser, what changed,
   sleep, boot, GPU, inventory, find files (view only)
   ([ADR 0020](docs/adr/0020-extras-backup-checks-and-taming-proof.md)).
8. **Benchmarks on click,** network view, connections map, IP lists, firewall view, web and VirusTotal search (they only open your browser), the flight
   recorder and the problem report (a zip you look through and save yourself).
9. **An icon** in the menu bar, taskbar or panel with a live value, and a small popup on macOS and Windows; closing the window keeps Dyno
   measuring.
10. **Native feel** ([ADR 0009](docs/adr/0009-native-feel.md)), light and dark themes, a colour-vision-checked palette
    ([ADR 0011](docs/adr/0011-design-system.md)).
11. **The `dyno` command line:** `status`, `why-slow`, `top`, `alarms`, `snapshot`, `counters`, `awake`, `idle`, `wake`,
    `wake-schedule` and `mcp` ([docs/cli.md](docs/cli.md)), shipped in the installers.
12. **Extensible with sensors:** the core and out-of-process Rust plugins that add sensors
    ([ADR 0007](docs/adr/0007-extensibility-three-tiers.md), [docs/plugins.md](docs/plugins.md)).
13. **Power:** keep awake, sleep, hibernate (Windows and Linux) or shut down after idle or at a set time, scheduled
    wakes and Wake-on-LAN, each only when you use it or turn it on ([ADR 0032](docs/adr/0032-power-keep-awake-wake-on-lan-idle-actions-energy.md)).
14. **Updates** from inside Dyno: it looks once a day until you turn that off, and when you ask. It downloads and installs nothing without
    asking, and only what is signed for Dyno ([Updates](docs/user-guide.md#updates)).
15. **AI access** (off by default): a local MCP client reads eight reading tools and two power readings; it can wake a
    saved computer or keep this one awake for up to 12 hours only if you allow each action. Dyno must be open; `dyno mcp`
    bridges a client that starts commands.

Later (see the roadmap): "start as administrator at login"; declarative read-only packs, an optional local web API, "Explain this",
suite tie-ins, session recording, a multi-PC view.

### Screenshots

| | |
| --- | --- |
| ![Network](docs/screenshots/window/network.png) | ![Inventory](docs/screenshots/window/inventory.png) |
| ![IP lists](docs/screenshots/window/ip-lists.png) | ![Lifespan](docs/screenshots/window/lifespan.png) |

## Quick start

The packages of this version aren't published yet. The steps below are for them. Their names begin with `Paddock Dyno`. Later versions come
from inside Dyno, when you ask for them: [Updates](docs/user-guide.md#updates).

**You have Dyno 1.x already?** The new Dyno copies its history and settings at the first start and changes nothing in the old files. On
Debian and Ubuntu first end the earlier Dyno and remove its package, as [below](#linux-systemd-x86-64). On macOS and Windows both can be
installed.
[What comes along and what you set up again](docs/user-guide.md#coming-from-dyno-110).

### Windows (x64)

1. Run `Paddock Dyno…_x64-setup.exe`. Windows may warn, because the installer isn't signed: choose "More info", then "Run anyway".
2. Answer the User Account Control prompt. Dyno is installed once for every user of the PC, in Program Files.
3. Open Paddock Dyno from the Start menu.

Dyno then runs with your own rights. What Windows shows only to administrators says *Unavailable* with the reason. Turn on **Open Paddock Dyno
when you log in** in the settings, under **Start at login**, if you want it; Dyno then writes a **Run** value named `Paddock Dyno` for your account.
There is no service, because a service can't see your idle time or your settings ([ADR 0010](docs/adr/0010-platforms-and-services.md)).

### macOS (13 or newer)

1. Open the `.dmg` file, move `Paddock Dyno.app` into the folder Applications and open it from there.
2. macOS says "Not Opened", because the app isn't notarised. Choose Done.
3. Open System Settings > Privacy & Security, choose **Open Anyway**, then **Open Anyway** again, and enter an administrator's name and
   password. This is needed once.

More, also what to do after an update: [docs/macos.md](docs/macos.md).

### Linux (systemd, x86-64)

- **Debian, Ubuntu and their relatives:** if you have the earlier Dyno, first turn off "Start Dyno at login" in it and choose "Quit and
  stop measuring". Otherwise it goes on in the background until you log out. Then remove its package: `sudo apt remove dyno`.
  To install the new Dyno: `sudo apt install "./<name of the file>.deb"`.
- **Other systems:** make the AppImage runnable (`chmod +x <file>`) and open it. It measures only while it is open; the `.deb` can also set
  up a systemd user unit that measures from your login on.

The icon needs a desktop that shows such icons; GNOME needs the extension AppIndicator. More: [docs/linux.md](docs/linux.md).

## Status

| Area | State |
| --- | --- |
| Core | Built and unit-tested: model, grouping, diagnosis, anomalies, forecast, health, history, alarms, baselines, protocol. |
| Agent | Sampling loop, SQLite history with rollups, alarms, issues, flight recorder, weekly report, disk usage, benchmarks, startup list (view), plugin host (sensors), service install/ensure. |
| Platform adapters | macOS and Linux: sensors, details, locks, startup, facts, user activity (macOS tested on a real Mac, Linux in CI's Linux job). Windows: the same but for the details of a process and the locks of a file, which are not wired yet. |
| App | A new window, drawn with GPUI: pages, settings, icons with menu and popup. It has no web page inside. |
| Privileges | Everything runs with your own rights; unreadable figures say why and other users' processes are one "Other users" row. The administrator helper is optional (ADR 0027); "start as administrator at login" comes later. |
| Installers | 1.1.0 is published. Those of this version (Windows installer, macOS app, `.deb`, AppImage) are built, not published. |

## Roadmap

[docs/roadmap.md](docs/roadmap.md): every remaining feature as a work package with scope, acceptance criteria,
dependencies and the files it touches, plus the known gaps in the foundation.

## Documentation

| Document | What it covers |
| --- | --- |
| [docs/features.md](docs/features.md) | Every feature and whether it is built |
| [docs/user-guide.md](docs/user-guide.md) | First steps, coming from 1.1.0, every page, the icon, power, settings, AI access, troubleshooting |
| [docs/architecture.md](docs/architecture.md) | Overview, core, agent, app, state and files, security, Dyno's own overhead |
| [docs/design.md](docs/design.md) | All design diagrams on one page (C4, deployment, use cases, domain, flows, states) |
| [diagrams/STYLE.md](diagrams/STYLE.md) | The diagram style guide |
| [docs/cli.md](docs/cli.md) | The command `dyno` |
| [docs/macos.md](docs/macos.md) | Install, update, check and remove on macOS |
| [docs/linux.md](docs/linux.md) | Install, update, check and remove on Linux |
| [docs/development.md](docs/development.md) | Building, testing, CI/CD, layout, where to add things |
| [docs/releasing.md](docs/releasing.md) | Releases and signed updates |
| [docs/testing-manual.md](docs/testing-manual.md) | Manual tests that need a real desktop |
| [docs/plugins.md](docs/plugins.md) | Writing an out-of-process plugin |
| [docs/suite-lessons.md](docs/suite-lessons.md) | Pitfalls the sister apps already hit |
| [docs/adr/](docs/adr/README.md) | Architecture decision records 0001 to 0034 |

## Building from source

Prerequisites: Rust (the version stands in `rust-toolchain.toml` at the root of the repository), and the Xcode command line tools on macOS or the MSVC build tools on Windows.

```sh
cargo nextest run --workspace          # core, platform, agent, plugin and app tests
cargo run -p dyno-agent -- once        # one measurement as JSON, changes nothing
cargo build -p dyno-agent && cargo run -p dyno-app    # the window, with the agent beside it
cargo run -p dyno-agent -- bench 25 processes   # Dyno's own overhead
```

More in [docs/development.md](docs/development.md).

## Contributing

Read [AGENTS.md](AGENTS.md) first: design principles, safety, security and robustness rules, quality gates. Use
[Conventional Commits](https://www.conventionalcommits.org/); releases are `dyno-vX.Y.Z` tags following semver
([docs/releasing.md](docs/releasing.md)).

## Security and privacy

- The agent never trusts the app: every request is parsed into a typed value and
  validated in Rust; the IPC is local only, token-authenticated and bounded.
- Dyno writes its own data. It has no process actions, deletes or settings changes; power actions and the helper's scheduled wakes run as you set them up ([ADR 0021](docs/adr/0021-monitoring-only.md), [ADR 0032](docs/adr/0032-power-keep-awake-wake-on-lan-idle-actions-energy.md)).
- Dyno runs with your own rights; only the optional administrator helper, which you turn on in Settings, runs elevated, and it audits every call.
- Logs never contain file contents or command lines. No telemetry.
- Found a vulnerability? Please report it privately to the maintainers rather than in a public issue.

## Licence

Dyno is licensed under either of [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
