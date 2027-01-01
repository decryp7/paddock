# Dyno on macOS

Dyno needs macOS 13 or newer. It is sealed with our own certificate, which Apple doesn't know, and is not notarised. That is why macOS
asks more the first time. Every version has the same seal, so the rights that you gave Dyno stay after an update
([how a release is made](releasing.md)).

## Install

1. Open the `.dmg` file, move `Paddock Dyno.app` into the folder Applications and open it from there.
2. macOS says "Not Opened". Choose Done.
3. Open System Settings > Privacy & Security, choose **Open Anyway**, then **Open Anyway** again, and enter an administrator's name and
   password. This is needed once.

The earlier Dyno (`Dyno.app`) can stay beside it. [Coming from Dyno 1.1.0](user-guide.md#coming-from-dyno-110) says what comes along.

## Start at login

It is off until you turn it on: settings, **Start at login**, **Open Paddock Dyno when you log in**. macOS may ask you to allow it under
**System Settings > General > Login Items & Extensions**. No administrator is needed.

There macOS shows two entries: the app under "Open at Login" and the agent under "Allow in the Background". An item that you switch off
there stays off.

## After an update

How to look for a newer version and install it from inside Dyno: [Updates](user-guide.md#updates). The new app takes the place of the
old one, and no password is asked for. If you may not change the folder that the app lies in, Dyno says so: quit Dyno, move the app to
the folder Applications in your home folder and start it from there. You can also quit Dyno and put a newer app in the place of the old one
yourself.

After the update Dyno registers its agent anew by itself. If the agent doesn't come back after a few minutes, turn **Open Paddock Dyno when you log in** off and on again.

Why this can fail: `SMAppService` and launch agents refuse a linker-signed bundle (error -67056). After an update
launchd may keep the previous code requirement and refuse the new agent ("needs LWCR update", spawn failed, exit 78 EX_CONFIG).
Registering again over the old job does not help, so Dyno replaces it: once after every version change, and whenever
launchd reports it stale while the agent does not answer, it unregisters, runs `launchctl bootout`, waits until launchd has
dropped the job, registers again and retries a bounded number of times (`paddock_service::repair::replace`, wired in `app/src-tauri/src/login.rs`; each step is in
Dyno's log).

## Check that it runs

```sh
paddock-dyno-agent status                                   # running: pid …, version …, protocol …
launchctl print gui/$(id -u)/net.decryptology.paddock.dyno.agent | head -30   # state = running
paddock-dyno-agent once | head -30                          # one measurement as JSON (changes nothing)
paddock-dyno-agent bench 25 summary                         # Dyno's own CPU (share of ONE core) and memory
ls ~/Library/Logs/"Paddock Dyno"/agent                       # the agent's logs, one file a day
```

`paddock-dyno-agent` is `Paddock Dyno.app/Contents/MacOS/paddock-dyno-agent`. Take overhead numbers only on a quiet machine
(`sysctl -n vm.loadavg`) and write the load average next to them.

The agent's own `service` commands refuse inside the app: there the login item is macOS's (`SMAppService`). In a development build outside a
bundle, `paddock-dyno-agent service install` writes `~/Library/LaunchAgents/net.decryptology.paddock.dyno.agent.plist`
and bootstraps it (`launchctl bootout` first, so a stale definition never survives); `uninstall` removes both. Do not mix the two
routes on one machine.

## Permissions and what Dyno can see

- Your own processes: everything (command line, working directory, open files through `lsof`, signer through `codesign`).
- System processes (uid below 500) are listed one by one with name, path, owner and parent. macOS gives CPU, memory and disk only for
  your own processes, so for system processes those columns say *Unavailable: macOS shows this only for your own processes*. Other
  accounts' processes are one **Other users** row that shows how many there are; its CPU, memory and disk totals say *Unavailable* with the same reason.
- Dyno installs no helper and no LaunchDaemon until you turn on Administrator readings (ADR 0027), which asks for your password once and registers `net.decryptology.paddock.dyno.helper`. Without it Dyno runs only with your own rights.

## Logs and files

The history and settings are in `~/Library/Application Support/Paddock Dyno/agent` (`dyno.db`, `settings.json`). The logs are in
`~/Library/Logs/Paddock Dyno`, one file for each day; those of the agent are in the folder `agent` there.

## Removing Dyno

1. Open the settings, **Remove Paddock Dyno**, and choose **Prepare removal...**. Dyno turns off its start at login, takes its helper away
   with the wakes that it set, and stops its agent last. The helper lies outside the app and would stay otherwise. macOS may ask for your
   password.
2. If something is still there, the page names it with the reason. Choose **Try again**.
3. Choose **Quit** and move `Paddock Dyno.app` to the Bin.

Your history and settings stay in the folder above.

## Running the tests on a Mac

`cargo test --workspace` includes real macOS platform tests: they spawn their own dummy processes and act only on those. Do
not run them while you depend on a process whose name matches a test dummy; they never touch anything else.
