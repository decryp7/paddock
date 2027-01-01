# 10. Platforms and services: a per-user agent on every OS, registered the OS's own way

- Status: accepted (2026-10-22); amended at the end on 2026-12-30 (no web window) and 2026-12-31 (the old entries stay)
- Related: ADR 0001, 0002, 0006, `dyno_agent::service` (`spec.rs`), `dyno_platform`, docs/macos.md, docs/linux.md;
  docs/suite-lessons.md (the pitfalls behind several rules below)

## Context

The agent must sample while the window is closed and come back after a crash, an update or a reboot, on Windows 10/11,
macOS and Linux (all three first-class). Each OS has a different way to run a background program, and the obvious
choice on Windows (a service) is the wrong one for Dyno.

## Decision

1. **The agent runs per user, in the user's session, on every OS.**
   - **macOS: a launch agent.** The bundle carries
     `Contents/Library/LaunchAgents/net.decryptology.dyno.agent.plist`, and the shell registers it with
     `SMAppService` (macOS 13+; approval in System Settings > Login Items when the OS asks). The plist runs
     `dyno-agent run` at login (`RunAtLoad`, `KeepAlive`, `ThrottleInterval` 10 s, `LimitLoadToSessionType Aqua`,
     `ProcessType Standard`; amended 2026-10-30: launchd runs a `Background` job as a DARWIN_BG process with every
     thread clamped to the `BACKGROUND` QoS band, and the agent answers every request of the app). The bundle is ad-hoc
     signed (`signingIdentity "-"`) because `SMAppService` and launch agents refuse a linker-signed bundle (-67056).
     After an app update launchd may keep the old code requirement and refuse the new binary ("needs LWCR update",
     spawn failed, exit 78); registering over the live job changes nothing.
     The shell therefore replaces the registration (unregister, `launchctl bootout`, wait until the job is gone,
     register, bounded retries) once per version change (the version is recorded in `service-net.decryptology.dyno.agent.json` in
     the data folder by `paddock_service::record`) and whenever `launchctl print` reports it stale while the agent is silent
     (`paddock_service::plan::plan`, `repair::replace`, `Manager::on_start`; Paddock rule 24; since 1.1.0 the shared crate, no Dyno copy). Outside a bundle (development, the CLI) `dyno-agent
     service install` writes `~/Library/LaunchAgents/net.decryptology.dyno.agent.plist` and runs `launchctl bootout`,
     waits (bounded) until launchd dropped the job, then `bootstrap`, logging to `~/Library/Logs/Dyno/agent.log`.
   - **Linux: a systemd user unit.** `~/.config/systemd/user/dyno-agent.service`, `Restart=always`, `RestartSec=5`,
     `Nice=10`, `CPUWeight=20`, `IOSchedulingClass=best-effort` with `IOSchedulingPriority=7` (never the idle class,
     rule 52: the agent reads the folders of a scan the person watches), `MemoryHigh=256M`, `WantedBy=default.target`,
     enabled with `systemctl --user enable --now`. Without systemd the app starts the agent itself (ADR 0002).
     Since 1.1.0 the unit is the shared `paddock_service::Manager` over its systemd backend (`dyno_agent::service::linux`; Paddock ADR 0056):
     `dyno-agent service install|uninstall|ensure` and the app's Settings switch, repair at start, Quit and resume call it, so a
     `systemctl --user disable` is the user's switch, an update rewrites a stale unit once, and a removal that systemd did not
     confirm is an error, not "removed".
   - **Windows: a per-user `Run` entry, not a service.** `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value
     `Dyno`, data `"<exe>" run`.
2. **Why not a Windows service (SCM).** Services run in session 0, isolated from the desktop since Vista. From there the
   agent could not read the user's idle time (`GetLastInputInfo`), the foreground window, the user's `HKCU` startup
   items, their `%LOCALAPPDATA%` data folder or their process list as the user sees it, and it would run as
   LocalSystem, which is the opposite of ADR 0006. A per-user Run entry starts the agent in the right session at
   logon with the right rights. The **LocalSystem piece is the helper** (ADR 0006), started on demand and later, never
   the sampler. Trade-off: no automatic restart after a crash until the next logon; the app restarts a dead agent when
   it is open, and a later hardening can add a Task Scheduler "on failure" restart.
3. **Never self-installing.** `ensure` re-registers a service that is installed but stale (another executable, or
   launchd unable to spawn it); a service that is not installed stays not installed. Installing is the user's choice
   in Settings or the first-run prompt.
4. **Update flow.** An app update replaces the executables; the app calls `dyno-agent service ensure`, and the discovery
   file's `version` lets a newer app ask an older agent to `Shutdown` so the service manager brings back the new one.
   The restart happens when idle (no action in flight).
5. **Remote Desktop and multiple sessions (Windows).** The user's session is not always the console session. Anything
   that needs the user's session enumerates sessions (WTSEnumerateSessionsW; prefer active, then console, then lowest
   id). Per-user agents each serve their own session.
6. **Linux: threads are not processes.** sysinfo lists threads as processes on Linux; every adapter filters
   `thread_kind()`, and nothing ever adopts or signals a TID as a process.
7. **Target-OS path rules.** A pure function that takes a target OS (cleanup roots, startup locations, protected
   paths) builds and compares paths with *that OS's* rules, not the host's `Path`: it must be testable on any CI
   host. `dyno_core::cleanup::policy` normalises separators and case itself; `dyno_agent::cleanup::roots` takes an
   `Env` instead of reading the host.
8. **Windows console programs** get a `conhost.exe` child: process counts and trees differ from Unix, and a helper
   started with the parent is never treated as the child's own work (grouping and rules).
9. **Login-shell PATH for anything the agent starts.** launchd and systemd start with a minimal `PATH`. The agent
   calls external tools through `dyno_platform::process` (absolute system paths where possible, timeouts, no console
   window on Windows). Anything user-configured that the agent or a plugin must start (a backup tool, a pack's
   probe) receives the user's **login-shell PATH**, obtained once (bounded, timed out, cached), plus a validated
   per-item environment override. This is the rule; the shell-PATH resolver itself is not built yet (no feature starts
   user tools today).
10. **Where files live.** `%LOCALAPPDATA%\Dyno`, `~/Library/Application Support/Dyno`, `$XDG_DATA_HOME/dyno`
    (`~/.local/share/dyno`); process-control state under `%LOCALAPPDATA%\Dyno`, `~/Library/Application Support/Dyno`,
    `$XDG_STATE_HOME/dyno`. `DYNO_DATA_DIR` overrides the data folder (tests use it, so none touches a real profile).
11. **One agent, and who runs it (amended 2026-10-30).** The agent holds an OS lock on `agent.lock` in its data folder;
    a second one exits at once with code 3. While launchd (`KeepAlive`) or systemd (`Restart=always`) supervises the
    agent, the app starts none of its own and waits for the service's. Turning Launch at login on while the app's own
    agent runs hands over: the app asks its agent to exit and ends that process (only the one it started, rule 53), and
    the service's agent, refused until then, takes over at its next restart (launchd's `ThrottleInterval` 10 s,
    systemd's `RestartSec` 5 s). Turning it off: the app asks the former service's agent to exit over its connection
    (never a kill) and starts its own. A Windows `Run` entry starts the agent only at the next logon, so it supervises
    nothing now and the app keeps its own agent (which Quit then leaves running, as before).
    Waits are judged by run state (ADR 0031), and none ends on a clock, but each long one says why and offers Retry:
    after about 5 s "still starting" (the agent this app started has not written its discovery file: Retry ends that
    process through its handle and starts again), "waiting for the login service" (Retry starts the app's own agent) and
    "another agent holds the data folder" (Retry runs the connection steps again). A service that supervises on paper
    but runs nothing (macOS: SMAppService enabled, not switched off in Login Items, and the job loaded in launchd;
    Linux: `systemctl --user is-active`, `active` or `activating`) is told by the lock: when no process held it across
    four rechecks in a row (about 20 s, longer than launchd's 10 s throttle), the app starts its own agent and says so,
    and does not hand it over again until the service shows it works. A discovery file counts as ready only if it was
    written after the wait began or its agent answers; a refusal or a missing lock is written to `logs/agent.log` too.
    Follow-ups, not yet done: kickstart the service after a hand-over instead of waiting for its throttle; probe
    `RequiresApproval` again so an approval given later is noticed; slow the `is_held` probe in the waits (it takes and
    releases the lock at every look); the `/tmp/Dyno` fallback folder for an unwritable data folder. For 1.0.1: keep the service fallback visible after
    Running (an activity entry or a chip note); name the OS's own login-items place on Linux in that note; on Quit while
    the fallback is on and the service supervises, end the app's own agent so the service's takes over.

12. **Amendment 2026-10-31: the single route on macOS.** One Settings switch now means one main-app registration plus the
    existing agent service, and nothing is written under `~/Library/LaunchAgents`.
    - The app registers itself with `SMAppService.mainApp` (one "Dyno" row in Login Items); `tauri-plugin-autostart`
      is kept for Linux and Windows only (since replaced there too: amendment of 2026-11-04, the per-user writers of
      `paddock_service::login`). The old route wrote `~/Library/LaunchAgents/Dyno.plist`
      (label `Dyno`, a second row "dyno-app, Item from unidentified developer") with the path recorded at setup. On start
      the app deletes that file only when it has exactly the plugin's shape (`paddock_service::login::LegacyLaunchAgent::matches`, Dyno's `login::LEGACY_LAUNCH_AGENT`: label
      `Dyno`, the program `<folder>/Dyno.app/Contents/MacOS/dyno-app`, optionally `--hidden`, `RunAtLoad`, nothing else; never a link or another file). Because that file existed only when the switch was on, removing it also registers the new
      main-app entry once (`LegacyLaunchAgent::migrate`), so the switch never says on with nothing registered.
    - Both registrations are refused (turning on only) when the executable is translocated (`/AppTranslocation/`) or under
      `/Volumes/`: the path would not exist after the next login. The message says to move Dyno to Applications.
    - A login start has no `--hidden` any more. The open-application Apple Event carries `keyAELaunchedAsLogInItem`
      (`'lgit'`; Apple's `AERegistry.h`, read 2026-10-31: "If present in a kAEOpenApplication event, application was
      launched as a login item and probably shouldn't open up untitled documents"), as a parameter or as the value of
      `keyAEPropData`; it is read through `NSAppleEventManager.currentAppleEvent`
      in the run loop's `Ready` event (a plugin's setup runs earlier, in `Builder::build`, where the event is still nil; the
      App's setup and `Ready` run inside `applicationDidFinishLaunching`). The shell starts in the tray; the main window
      is opened in `Ready` unless `--hidden` or the login event asked for the tray. The log line `started hidden (flag or
      login item)` or `started with a window` records the decision. Whether `SMAppService.mainApp` launches carry
      `'lgit'` is verified only by the VM run. A missed detection shows the window; it never hides one.
    - `dyno-agent service install|uninstall|status|ensure` refuses on macOS when run as `*.app/Contents/MacOS/*` (same launchd label as the
      `SMAppService` agent: `uninstall` would boot out the real agent, `status` would report "not installed").
      Outside a bundle (development) it works as before.

## Consequences

- The agent works the same everywhere; only registration and a few adapters differ.
- On Windows a crashed agent stays down until the app or the next logon; documented in docs/architecture.md.
- Per-OS verification commands (`dyno-agent service status`, `launchctl print`, `systemctl --user status`) are in
  docs/macos.md and docs/linux.md.

## Amendment: the web window is gone (2026-12-30, roadmap 1706)

It follows from decision 934 of 2026-12-23 (the move to GPUI). The part "For the GPUI version" is proposed.

The services of this record are unchanged. What section 12
says about the start of the app needs a new place:

- **Still holds, and is in code:** the registrations (`login.rs`, `paddock_service`), the refusal for a translocated app or one under
  `/Volumes/`, the repair after an update, and one agent per data folder (section 11). The
  service that "Quit and stop measuring" stopped comes back, and a first run registers, **before** the link may start an agent of its own
  (`agent_start::start`).
- **Gone with Tauri:** the moment in which the app decides between a window and only the tray. It was the run loop's `Ready` event, and the
  plugin for a single running copy came first.
- **For the GPUI version:** macOS tells about a start at login only in the open-application event, and it can be read only while that event
  is handled (`applicationDidFinishLaunching`). Ask `paddock_service::apple_event::open_event` there and give the answer to
  `paddock_service::launch::launch_reason`. On Windows and Linux `--hidden` says it. In doubt show the window. Without a tray never start
  hidden. A second start shows the window of the running copy and starts nothing.

## Amendment: the new Dyno leaves the old one's entries alone (2026-12-31, roadmap 937)

The GPUI version is an app of its own beside the installed Dyno (decision 1694). So it changes nothing that the old one registered: the
one-time removal of `Dyno.plist` (section 12; `paddock-service` no longer has it either), the repair of the start entry of version 1.0.0 on Windows and the removal of its file
`service-registered-version` are gone from the code. The old Dyno's entries stay its own matter: on
Windows and Linux its uninstaller takes them away. macOS has no uninstaller; there the old Dyno takes its own entries back when
"Launch at login" is turned off in it, and Dyno 1.1.0 removes the leftover of 1.0 when it starts.

**Start at login is off** in the new Dyno (decided 2026-12-31), also when there is no settings file and
after the takeover of the old Dyno's settings, whatever it was there. The person turns it on. Two Dynos that start at login would both
measure.

**The names** stand in one place, `crates/dyno-core/src/names.rs`. A test there compares them with those of the Dyno that is installed
today:

| | Installed today | New Dyno |
|---|---|---|
| Name, folder on macOS and Windows | `Dyno` | `Paddock Dyno` |
| Id | `net.decryptology.dyno` | `net.decryptology.paddock.dyno` |
| Folder on Linux | `dyno` | `paddock-dyno` |
| Window's program | `dyno-app` | `paddock-dyno` |
| Agent's program | `dyno-agent` | `paddock-dyno-agent` |
| Variable for the agent's folder | `DYNO_DATA_DIR` | `PADDOCK_DYNO_DATA_DIR` |
| Helper | `dyno-helper` | `paddock-dyno-helper` |
| Update address | `dyno-latest` | `paddock-dyno-latest` |
| Command | `dyno` | `dyno` |

The agent writes in a folder `agent` below the app's own, so that it and the window never write one file. Until somebody takes the old Dyno
off the computer, both may run at the same time on macOS and Windows, each with its helper (on Debian and Ubuntu they can't both be installed, see below): neither cancels a wake, a start entry or a service of the other, and
"keep awake" of the old one keeps the new one's idle rules from putting the computer to sleep. Older records name today's Dyno.
The command is the one name that both have (decided by the user, 31 December 2026). On Debian and Ubuntu both packages hold `/usr/bin/dyno`,
so the earlier Dyno has to be removed there first (`sudo apt remove dyno`); measurements and settings stay.

## Amendment, proposed: Dyno keeps the names of Dyno 1.1.0 (2027-01-01, roadmap 1694)

It replaces the amendment above, after decision 1694 of 1 January 2027: "retain dyno name instead of paddock dyno". Dyno 1.1.0 is uninstalled
before this version is installed, so the two never stand on one computer, and nothing of Dyno 1.1.0 is taken over.

- **The names are those of the column "Installed today":** `Dyno`, `net.decryptology.dyno`, `dyno`, `dyno-app`, `dyno-agent`, `dyno-helper`,
  `DYNO_DATA_DIR`. They still stand in one place, `crates/dyno-core/src/names.rs`. One constant can be the shown name, the folder's name and
  the name that passwords are kept under, because there is no second Dyno to keep apart.
- **Only the update address stays `paddock-dyno-latest`.** Dyno 1.1.0 reads `dyno-latest` and can't install this version.
- **The `.deb` has no `Conflicts` any more:** it has the name of the earlier package. The installers don't look for Dyno 1.1.0; the user guide
  says how to remove it.
- **Start at login stays off** until the person turns it on, and the agent keeps its own folder `agent` below the app's.
- **A development build refuses the real places.** With the real names, a program from a test or from the source could meet the installed Dyno.
  `dyno_core::places` gives the folders, and refuses a development build that names none of its own (`DYNO_HOME`, or `DYNO_DATA_DIR` for the
  agent); `places::installed_only` refuses it the login entry, the agent's service and the helper. Checked by the tests in `places.rs` and by
  `dyno-agent/tests/no_real_machine.rs`.

## Amendment: the service's agent waits for its turn (2026-12-31, roadmap 1951)

It changes point 11. In use, launchd started an agent every 11 s for days: each found `agent.lock` held by the app's own agent and ended with
code 3, and `KeepAlive` started the next one. The hand-over covers only an agent that this run of the app started, so nothing ended it.

- The login service's definition (the bundled plist, the plist that `service install` writes, the systemd unit) starts `run --wait`. While another
  agent holds the data folder this one waits, looks at the lock twice a second and opens nothing. It takes over when the other one ends, without
  waiting for `ThrottleInterval` or `RestartSec`. The service manager's TERM ends the wait.
- It remembers its own file from before the wait. When an update replaces that file meanwhile, it ends with code 0 instead of taking over, and the
  service manager starts the new program.
- The app's own agent (`run`) is refused as before, with code 3, and the app then connects to the one that runs.
- A Windows `Run` entry starts once at logon and never again, so it keeps `run`.

Considered: `KeepAlive` only after a failure (`SuccessfulExit` false, `Restart=on-failure`), with code 0 for the refused one. It would stop the
repeating, and then nobody would take over when the app's agent ends. Tests: `tests/term.rs`, the four about the service's agent.
