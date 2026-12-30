# Dyno on macOS: build, install, verify

Dyno needs macOS 13 or newer (Apple Silicon or Intel). The build is ad-hoc signed, not notarised.

> **The web window is gone (30 December 2026, roadmap 1706).** Until the GPUI version there is no app to build, install or start from this
> source; the agent and the command line build and run. What this page says about the app is for the released version (1.1.0).

## 1. Build

The agent and the command line, from this source: `cargo build -p dyno-agent -p dyno-cli` (Xcode command line tools and Rust stable). The app,
from the source of tag `dyno-v1.1.0` (Node 24 too):

```sh
cd app
npm ci
npx tauri build --bundles app,dmg -- --profile dist
```

`beforeBuildCommand` builds the `dyno-agent` sidecar and the UI first. The bundle is
`target/dist/bundle/macos/Dyno.app` and `target/dist/bundle/dmg/Dyno_<version>_aarch64.dmg` (or under `CARGO_TARGET_DIR`).
`tauri.macos.conf.json` of that version sets `signingIdentity "-"` (ad-hoc seal), `hardenedRuntime false` (rule 23) and bundles
`Contents/Library/LaunchAgents/net.decryptology.dyno.agent.plist`. Set `CI=true` to stop the DMG step from scripting Finder.

```sh
codesign -dv --verbose=2 target/dist/bundle/macos/Dyno.app 2>&1 | grep -E 'Signature|Identifier'   # Signature=adhoc
```

## 2. Install

Open the `.dmg`, drag Dyno to Applications and open it from there; it is not notarised, so the first time macOS says "Not Opened": choose Done, then System Settings > Privacy & Security > **Open Anyway**, **Open Anyway** again, and enter an administrator's name and password (once). The first time it runs, Dyno turns on **Launch at login** by itself (Settings can turn it off): it registers the agent with `SMAppService` and macOS may ask you to allow it under
**System Settings > General > Login Items & Extensions**. No administrator rights are needed.

Why ad-hoc signing matters: `SMAppService` and launch agents refuse a linker-signed bundle (error -67056). After an update
launchd may keep the previous code requirement and refuse the new agent ("needs LWCR update", spawn failed, exit 78 EX_CONFIG).
Registering again over the old job does not help, so Dyno replaces it by itself: once after every version change, and whenever
launchd reports it stale while the agent does not answer, it unregisters, runs `launchctl bootout`, waits until launchd has
dropped the job, registers again and retries a bounded number of times (`paddock_service::repair::replace`, wired in `app/src-tauri/src/login.rs`; each step is in
Dyno's log). An item you switched off in Login Items is left alone.

## 3. Verify

```sh
dyno-agent status                                   # running: pid …, version …, protocol …
dyno-agent service status                           # installed, running (CLI route, see below)
launchctl print gui/$(id -u)/net.decryptology.dyno.agent | head -30   # state = running
dyno-agent once | head -30                          # one measurement as JSON (changes nothing)
dyno-agent bench 25 summary                         # Dyno's own CPU (share of ONE core) and memory
tail -f ~/Library/Logs/Dyno/agent.log               # the agent's output (when started by the launch agent)
```

`dyno-agent` is `Dyno.app/Contents/MacOS/dyno-agent`. Take overhead numbers only on a quiet machine
(`sysctl -n vm.loadavg`) and write the load average next to them.

Outside a bundle (a development build) `dyno-agent service install` writes `~/Library/LaunchAgents/net.decryptology.dyno.agent.plist`
and bootstraps it (`launchctl bootout` first, so a stale definition never survives); `uninstall` removes both. Do not mix the two
routes on one machine.

## Permissions and what Dyno can see

- Your own processes: everything (command line, working directory, open files through `lsof`, signer through `codesign`).
- System processes (uid below 500) are listed one by one with name, path, owner and parent. macOS gives CPU, memory and disk only for
  your own processes, so for system processes those columns say *Unavailable: macOS shows this only for your own processes*. Other
  accounts' processes are one **Other users** row that shows how many there are; its CPU, memory and disk totals say *Unavailable* with the same reason.
- Dyno installs no helper and no LaunchDaemon until you turn on Administrator readings (Dyno 1.1, ADR 0027), which asks for your password once and registers `net.decryptology.dyno.helper`. Without it Dyno runs only with your own rights.

## After updating Dyno

Replace the app. If the agent does not come back, `dyno-agent service ensure` (or turn Launch at login off and on). Check with
`launchctl print` that the job runs the new binary.

## Logs and files

`~/Library/Application Support/Dyno` (`dyno.db`, `settings.json`, `agent.json`,
`logs/app.log`), `~/Library/Logs/Dyno/agent.log`.

## Removing Dyno

Turn off Launch at login (or `dyno-agent service uninstall`), quit the app, delete `Dyno.app` and, if you want, the data
folder above. If the agent is still registered, remove it in System Settings > Login Items & Extensions.

## Running the tests on a Mac

`cargo test --workspace` includes real macOS platform tests: they spawn their own dummy processes and act only on those. Do
not run them while you depend on a process whose name matches a test dummy; they never touch anything else.
