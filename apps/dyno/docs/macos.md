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

`beforeBuildCommand` builds the `paddock-dyno-agent` sidecar and the UI first. The bundle is
`target/dist/bundle/macos/Paddock Dyno.app` and `target/dist/bundle/dmg/Dyno_<version>_aarch64.dmg` (or under `CARGO_TARGET_DIR`).
`tauri.macos.conf.json` of that version sets `signingIdentity "-"` (ad-hoc seal), `hardenedRuntime false` (rule 23) and bundles
`Contents/Library/LaunchAgents/net.decryptology.paddock.dyno.agent.plist`. Set `CI=true` to stop the DMG step from scripting Finder.

```sh
codesign -dv --verbose=2 "target/dist/bundle/macos/Paddock Dyno.app" 2>&1 | grep -E 'Signature|Identifier'   # Signature=adhoc
```

## 2. Install

Open the `.dmg`, drag Dyno to Applications and open it from there; it is not notarised, so the first time macOS says "Not Opened": choose Done, then System Settings > Privacy & Security > **Open Anyway**, **Open Anyway** again, and enter an administrator's name and password (once). **Launch at login** is off until you turn it on in Settings: then Dyno registers the agent with `SMAppService` and macOS may ask you to allow it under
**System Settings > General > Login Items & Extensions**. No administrator rights are needed.

Why ad-hoc signing matters: `SMAppService` and launch agents refuse a linker-signed bundle (error -67056). After an update
launchd may keep the previous code requirement and refuse the new agent ("needs LWCR update", spawn failed, exit 78 EX_CONFIG).
Registering again over the old job does not help, so Dyno replaces it by itself: once after every version change, and whenever
launchd reports it stale while the agent does not answer, it unregisters, runs `launchctl bootout`, waits until launchd has
dropped the job, registers again and retries a bounded number of times (`paddock_service::repair::replace`, wired in `app/src-tauri/src/login.rs`; each step is in
Dyno's log). An item you switched off in Login Items is left alone.

## 3. Verify

```sh
paddock-dyno-agent status                                   # running: pid …, version …, protocol …
paddock-dyno-agent service status                           # installed, running (CLI route, see below)
launchctl print gui/$(id -u)/net.decryptology.paddock.dyno.agent | head -30   # state = running
paddock-dyno-agent once | head -30                          # one measurement as JSON (changes nothing)
paddock-dyno-agent bench 25 summary                         # Dyno's own CPU (share of ONE core) and memory
tail -f ~/Library/Logs/"Paddock Dyno"/agent/agent.log               # the agent's output (when started by the launch agent)
```

`paddock-dyno-agent` is `Paddock Dyno.app/Contents/MacOS/paddock-dyno-agent`. Take overhead numbers only on a quiet machine
(`sysctl -n vm.loadavg`) and write the load average next to them.

Outside a bundle (a development build) `paddock-dyno-agent service install` writes `~/Library/LaunchAgents/net.decryptology.paddock.dyno.agent.plist`
and bootstraps it (`launchctl bootout` first, so a stale definition never survives); `uninstall` removes both. Do not mix the two
routes on one machine.

## Permissions and what Dyno can see

- Your own processes: everything (command line, working directory, open files through `lsof`, signer through `codesign`).
- System processes (uid below 500) are listed one by one with name, path, owner and parent. macOS gives CPU, memory and disk only for
  your own processes, so for system processes those columns say *Unavailable: macOS shows this only for your own processes*. Other
  accounts' processes are one **Other users** row that shows how many there are; its CPU, memory and disk totals say *Unavailable* with the same reason.
- Dyno installs no helper and no LaunchDaemon until you turn on Administrator readings (Dyno 1.1, ADR 0027), which asks for your password once and registers `net.decryptology.paddock.dyno.helper`. Without it Dyno runs only with your own rights.

## After updating Dyno

Replace the app. If the agent does not come back, `paddock-dyno-agent service ensure` (or turn Launch at login off and on). Check with
`launchctl print` that the job runs the new binary.

## Logs and files

`~/Library/Application Support/Paddock Dyno/agent` (`dyno.db`, `settings.json`, `agent.json`,
`logs/app.log`), `~/Library/Logs/Paddock Dyno/agent/agent.log`.

## Removing Dyno

Turn off Launch at login (or `paddock-dyno-agent service uninstall`), quit the app, delete `Paddock Dyno.app` and, if you want, the data
folder above. If the agent is still registered, remove it in System Settings > Login Items & Extensions.

## Running the tests on a Mac

`cargo test --workspace` includes real macOS platform tests: they spawn their own dummy processes and act only on those. Do
not run them while you depend on a process whose name matches a test dummy; they never touch anything else.
