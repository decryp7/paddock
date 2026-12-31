# Manual tests

What automated tests cannot cover: a real desktop, a real OS service manager, real hardware. Run these before a release on
each OS you ship, with the release build. Use dummy
programs (`yes > /dev/null`, `ping -t`, `sleep 1000`) as targets. A number that is missing belonged to a test that has nothing left to test;
numbers aren't given again.

Record: date, OS and version, Dyno version, load average at the time, result per row.

## Install and start

| # | Steps | Expected |
| --- | --- | --- |
| 1 | Install from the release artifact; open Dyno | The Dashboard within a few seconds; no blank window |
| 2 | "Start at login" on: choose Quit in the menu of the icon; `dyno agent status` (macOS: `"/Applications/Paddock Dyno.app/Contents/MacOS/dyno" agent status`, Windows: `"C:\Program Files\Paddock Dyno\dyno.exe" agent status`; only the `.deb` puts `dyno` on the PATH). Then the same with "Start at login" off, and with "Quit and stop measuring" | macOS and Linux with the switch on: "running". In every other case, and always on Windows: "No agent is running." with a next step. The words of Quit in the menu said it before |
| 3 | Open Dyno again with no agent | The app starts one; tiles fill in |
| 4 | Settings > Start at login > Open Paddock Dyno when you log in: on, log out and in | Dyno is in the tray; `dyno agent status`, with the path of row 2, says running; history has no gap longer than the logout |
| 5 | The same switch off | The login registration is removed (macOS Login Items, `systemctl --user is-enabled paddock-dyno-agent`, the Run value) |
| 5a | Windows, macOS and Linux: make the Start at login change slow (for example a loaded VM, or a login service that is slow to answer), open the Jobs view while it works, then press Cancel. Change it again. Restart the computer | The job shows Cancel and ends as Cancelled; the next start puts any rest right; the second change is accepted and runs; after the restart the login item (macOS Login Items, `systemctl --user is-enabled paddock-dyno-agent`, the Run value) matches the Settings switch |
| 6 | Move `dyno.db` out of the data folder while Dyno is stopped, start; stop again and put it back | History starts again; an alert or note says so; with the file back, the history is there |

## Live data

| # | Steps | Expected |
| --- | --- | --- |
| 7 | Run a CPU burner (`yes > /dev/null`) | CPU tile and the app's row rise within a few seconds; stop it and they fall |
| 8 | Unplug the power (laptop) | The battery tile shows; Dyno's intervals double (Dyno CPU drops) |
| 9 | Desktop without a battery or sensor | The tile says why ("no battery"), never zero |
| 10 | Leave the window closed for 10 minutes, reopen | History has a continuous line for the gap |
| 11 | Watch "Dyno: x % CPU, y MB" with the dashboard open for 5 minutes | Stays near the targets in the roadmap; note the load average |

## Processes

| # | Steps | Expected |
| --- | --- | --- |
| 12 | Start `sleep 1000` (or `ping -t`); find it in Processes | Grouped under its parent, with details; no action on it is offered |

## Service and updates

| # | Steps | Expected |
| --- | --- | --- |
| 21 | macOS: `launchctl print gui/$(id -u)/net.decryptology.paddock.dyno.agent` after "Open Paddock Dyno when you log in" (the bundled `paddock-dyno-agent service status` refuses inside the app on macOS). Linux: `dyno agent service status`. Windows: `reg query HKCU\Software\Microsoft\Windows\CurrentVersion\Run /v "Paddock Dyno"` and `"C:\Program Files\Paddock Dyno\dyno.exe" agent service status` | macOS: `state = running`; Linux: "installed, running"; Windows: the value `Paddock Dyno` is `"C:\Program Files\Paddock Dyno\paddock-dyno.exe" --hidden` (the app starts at logon and starts the agent), and `"C:\Program Files\Paddock Dyno\dyno.exe" agent service status` says not installed. On macOS 26 Login Items shows two Dyno rows, both ours: one under "Open at Login" (the app) and one under "Allow in the Background" (the agent); no "paddock-dyno" row and no "Item from unidentified developer" |
| 22 | Install a newer build over the old one | The agent restarts into the new build; the app reconnects; no manual step (macOS: re-registration happens by itself) |
| 23 | `kill` the agent | It comes back within seconds (macOS, Linux); on Windows the app starts it |
| 24 | Install and update in a throwaway VM | The plan [below](#install-and-update-in-a-throwaway-vm), the rows with 24 |

### Install and update in a throwaway VM

Local only, never in CI. Run it before tagging, on the build the tag would ship. The VM only installs
and runs it.

**Machines.** A fresh standard-user (non-administrator) VM per run, reverted to its clean snapshot afterwards: macOS in
Tart (a clone of the base image), Windows in the unactivated Windows test VM (no licence is needed to run the tests; the
desktop watermark is expected). The Windows snapshot also holds a second standard account (for 24m), signed in once before the snapshot was
taken. Linux is covered by the `.deb` and AppImage checks in rows 1 to 23 and is not part of this plan; its helper is checked on a Linux VM
([helper-verification.md](helper-verification.md)).

**Packages.** Those that CI built on the commit to be tagged. For rows 24c and 24p to 24v also the packages of an older version that can update itself. A
throwaway key signs the test packages, and `latest.json` lies on a server of your own that the older version was built to ask. Rows 24d to 24g, 24l, 24n
and 24o were those of the earlier window; their numbers aren't given again.

| # | Steps | Expected |
| --- | --- | --- |
| 24a | Windows VM, standard user: run the CI-built `Paddock Dyno_<version>_x64-setup.exe` | One User Account Control prompt asks for an administrator; Dyno installs once for every user in `C:\Program Files\Paddock Dyno\` and starts as you; SmartScreen shows the documented "More info > Run anyway" path |
| 24b | macOS VM, standard user: move the CI-built `Paddock Dyno.app` to Applications, open it, then Done > Privacy & Security > Open Anyway > Open Anyway | An administrator name and password sheet appears (macOS 26); Dyno starts after it; the agent is registered (`launchctl print gui/$(id -u)/net.decryptology.paddock.dyno.agent`: running) |
| 24j | Right after 24a and 24b, on each VM: Settings > Administrator readings > Turn on administrator readings. Linux is not in this plan: check the helper on a Linux VM by the steps of [helper-verification.md](helper-verification.md) | One OS prompt (Windows User Account Control, macOS password or Touch ID, Linux polkit); the card says the helper runs; Processes lists every account's processes; the helper's audit log lists the calls |
| 24m | Windows, before 24k: sign out, sign in as a second standard user, open Dyno | One per-machine install serves both: the second account gets its own agent, its own data folder and its own `Paddock Dyno` value under its `HKCU\...\Run`; the helper answers it only as its policy allows (the owner and administrators in full, other accounts scoped, owner-only requests such as the audit log refused) |
| 24k | Turn the helper off on the same card | One OS prompt; the helper is stopped and removed (Windows: no `PaddockDynoHelper` service and no `C:\Program Files\Paddock Dyno Helper` folder; macOS: no `net.decryptology.paddock.dyno.helper` in `launchctl print system`; Linux: `/usr/lib/systemd/system/paddock-dyno-helper.service` stays, as the `.deb` ships it, but `systemctl is-enabled` says disabled and `is-active` says inactive); figures that need it say *Unavailable* again |
| 24h | Uninstall on each VM (Windows: Apps > Paddock Dyno > Uninstall; macOS: quit Dyno, turn off Settings > Start at login, move the app to the Bin; do not run `paddock-dyno-agent service uninstall`, it refuses inside the app on macOS) | The agent process is gone; Windows: the uninstaller asks for an administrator once; checked in the standard user's own hive (the uninstaller runs elevated as the administrator), `reg query HKCU\Software\Microsoft\Windows\CurrentVersion\Run` has no `Paddock Dyno` and no `Paddock Dyno agent` value; no `C:\Program Files\Paddock Dyno\` folder; macOS: no Login Items entry (neither the "Open at Login" nor the "Allow in the Background" row); history kept or removed as the uninstaller says. The uninstaller clears only the hives that are loaded, and the second account of 24m is signed out during the uninstall: sign in as that account afterwards and check its `reg query HKCU\Software\Microsoft\Windows\CurrentVersion\Run /v "Paddock Dyno"` too; a `Paddock Dyno` value left there is recorded as a known gap. Known gap (macOS): with the helper still on, deleting the app leaves `/Library/PrivilegedHelperTools/net.decryptology.paddock.dyno.helper` and its launchd job; the row passes only after 24k turned the helper off, and a leftover is recorded as the known gap |
| 24c | Revert each VM to its clean snapshot. Install the older version, let it record for a few minutes, then install the newer one over it while the older one runs | Dyno and its agent run in the new version (About; `dyno agent --version`, with the path of row 2); the history is still there; nothing was started by hand |
| 24p | Each system, the older version: settings > Updates > Check now, then Download, then Restart to update. Linux: once the `.deb`, once the AppImage | The page shows the new number and what is new; Dyno closes, installs and opens again in the new version; the agent runs in it too (`dyno agent --version`); history and settings are there. Windows: one permission prompt; Linux `.deb`: the system asks for a password; macOS and AppImage: no prompt |
| 24q | The same, but refuse the permission or close the password window (Windows, Linux `.deb`) | Dyno opens again in the old version and says why; Try again offers the permission once more |
| 24r | macOS and AppImage: Download, turn on Install it when the program quits, then quit Dyno | Nothing restarts at once; the next start is the new version. Windows and the `.deb` don't have the switch |
| 24s | Change nothing in the settings, start Dyno and wait two minutes. Then turn off Check for updates automatically, start again and wait once more | First a message says that the version is available, Show the update opens the page, and nothing was downloaded; the second time no message comes |
| 24t | Offer a package whose signature is from another key, then one that is older than the installed version | The first is refused with "did not pass the signature check", and the page says "If this happens again, don't install it by hand"; the second is never offered. Nothing is installed |
| 24u | macOS and AppImage in a folder that you may not change: Restart to update | Dyno stays in the old version and says to move the app or the file to a folder of your own |
| 24v | Windows and Linux with the helper turned on: update | The helper answers after the update, or Settings offers to update it; one that was switched off stays off |
| 24i | Revert both VMs | Nothing to clean up; record date, VM image, macOS and Windows versions, and the result per row |

## Privileges

Dyno runs with the user's rights; the optional administrator helper stays off until it is turned on (rows 24j and 24k). These checks run once per OS on the release build, with a standard (non-administrator) account and the helper off.

| # | Steps | Expected |
| --- | --- | --- |
| P1 | Install as a standard user; start Dyno | Windows: one User Account Control prompt at install; Linux `.deb`: `apt` asks for root; macOS: the Open Anyway sheet of 24b. No prompt at start; the agent runs as you |
| P2 | Open Processes | Your own and the system's processes are listed one by one; other accounts' processes are one **Other users** row (a second account logged in, or fast user switching, makes it appear) |
| P3 | Look at a system process's path, owner, CPU, memory and disk (per the OS table in ADR 0022) | Every figure the OS withholds says *Unavailable* with a plain reason; none shows 0 |
| P4 | Linux: remount `/proc` with `hidepid=2` (a VM) | The list says in one line that the system hides other accounts' processes |
| P5 | Check the process owner of `paddock-dyno-agent` and the app, and look for services, LaunchDaemons and systemd units named Dyno | The agent runs as you; with the helper off, no Dyno service or daemon runs (Linux: the `.deb`'s `paddock-dyno-helper.service` is present but disabled and inactive; with the helper on, only `PaddockDynoHelper`, `net.decryptology.paddock.dyno.helper` or `paddock-dyno-helper.service` runs) |

## Power and AI access

Automated tests never hold, sleep or wake a real machine (they use fakes behind `paddock_power::PowerOs`), so these rows are by
hand, once per OS, on the release build. Use a VM or a machine you may put to sleep; note what was left running. On Windows,
`dyno` means `"C:\Program Files\Paddock Dyno\dyno.exe"`.

| # | Steps | Expected |
| --- | --- | --- |
| W1 | Power > Keep awake: 30 minutes; then Until I stop it; then while busy (`yes > /dev/null`) and while a program runs (`sleep 1000`); stop each | The OS does not sleep while held (Windows `powercfg /requests`, macOS `pmset -g assertions`, Linux `systemd-inhibit --list`); the hold ends when stopped, when the busy work ends, or when the program exits; `dyno awake status` agrees |
| W2 | `dyno awake on --for 168h`, then `dyno awake off` | Accepted (the page offers up to 4 hours, the command up to 7 days as `168h`; `7d` is refused with a usage message); off ends it |
| W3 | On a real machine (Tart guests do not sleep, wake on a timer or take Wake-on-LAN): Power > Sleep and shut down: an idle rule to sleep after 5 minutes; move the mouse, then leave the machine idle; when the countdown shows, `dyno idle snooze 5` (typing the command counts as activity, so the idle time starts again); when it shows again, Cancel; then leave it idle once more | A countdown with Cancel shows first; snooze delays it and the countdown shows again after 5 minutes; Cancel stops it; left alone, the machine sleeps by the OS's normal path |
| W4 | On a real machine (Tart guests do not sleep, wake on a timer or take Wake-on-LAN): The same rule with Hibernate (Windows, Linux); then turn the idle rule off | Windows and Linux hibernate (wake the machine afterwards); macOS does not offer it and says macOS decides |
| W5 | On a real machine, with the idle rule of W3 and W4 off: a rule to shut down at a time of day two minutes ahead; when the countdown shows, `dyno idle snooze 5`; when it shows again, Cancel; then set it again and leave it | Snooze delays the timed action and the countdown shows again 5 minutes later; Cancel ends it for today (a one-time action for good); left alone, the OS shuts down normally (no forced close). Start the machine again before the next row |
| W6 | On a real machine (Tart guests do not sleep, wake on a timer or take Wake-on-LAN): on macOS and Linux turn the helper on first (24j); Power > Schedule > Turn on scheduled wake on; Power > Schedule: a wake in five minutes; sleep the machine. Then add a wake in five minutes, shut the machine down (Windows: `shutdown /s /t 0`, or turn Fast Startup off, so it is a full shutdown), and start it after that time | It wakes (macOS and Linux through the helper, which must be on; Windows through the agent's timer); a wake whose time passed while the machine was off is shown as missed and never run late |
| W7 | On a real machine (Tart guests do not sleep, wake on a timer or take Wake-on-LAN): Power > Wake devices: save a second VM or machine, test it, then wake it while it sleeps | The test says whether it answered; the wake reaches it; the check under This computer says whether this one can be woken |
| W8 | Settings > AI access on; write a name under New key for and choose Make key; connect a client that starts commands (for example Claude Desktop) with `dyno mcp` and `DYNO_MCP_KEY`; call a reading tool, then `keep_awake` and `wake_device` | Readings answer; the two actions are refused until each is allowed by name, then work (keep awake at most 12 hours); every call is listed under What was asked; revoking the key closes the connection |
| W9 | On a real machine: a rule to shut down at a time of day two minutes ahead; lock the screen or let it go dark before the countdown | The countdown runs all the same, and the computer shuts down. Then with Dyno quit (macOS and Linux, "Start at login" on): nothing happens, and the page says that the action was missed and why |
| W10 | A timed action whose time passes while the computer sleeps | It is left out and shown as missed, never made up for |

## Window, tray, native feel

| # | Steps | Expected |
| --- | --- | --- |
| 25 | Close the window; open it from the icon (Open Dyno) | The window comes back where it was; macOS: a click in the Dock opens it too |
| 26 | Linux without a panel for icons: settings > Panel icons; then close the window. Then with such a panel: click the icon | The settings say what to turn on; the app quits. With the panel: the click opens the window |
| 27 | Open the settings beside the main window, on a second screen if there is one; then add a schedule on Power, so that a third window opens | Each window can be used and shows what the others changed; closing one leaves the others; the icon stays |
| 29 | Dark and light themes, system switch | Follows the OS; no unreadable text |
| 30 | Resize to the minimum (900 x 600) | No clipped controls |
| 30a | macOS and Windows: click the icon; choose Customize widgets… | The popup opens at the icon and closes on a click beside it; the chosen widgets are in it |

## Safety and robustness

| # | Steps | Expected |
| --- | --- | --- |
| 31 | Corrupt `settings.json` while stopped | Dyno starts with the backup or defaults and says so |
| 32 | Make the data folder read-only | Dyno keeps working with in-memory history and says so |
| 34 | Inspect the data folder permissions | `agent.json` is readable by the owner only |
| 35 | Search the logs for a file path or command line you used | None present |

## Extras (WP-13)

| # | Steps | Expected |
| --- | --- | --- |
| 36 | Extras > Sleep while a video call or music plays (macOS, Linux) | The app appears under "Keeping this computer awake" with its reason; on Windows without administrator rights the tab says only an administrator can list blockers |
| 37 | Extras > Boot after a restart and after a second one | Two rows; the verdict appears from the fourth boot on. Linux: `systemd-analyze blame` entries; Windows: slow apps from the Diagnostics-Performance log |
| 38 | Extras > Files, choose a folder with two identical large files | Both listed as one duplicate group; nothing can be removed from Dyno |
| 40 | Extras > Inventory > Export report, open the file | Hardware and software lists; nothing else |
| 41 | Extras > Maintenance: a window that is closed now, wait/inspect | "Closed. The next window opens …"; no log read starts outside it; Read the system logs now on Issues still works |
| 42 | macOS on Apple silicon: Lifespan | The internal SSD is read and its health shown; a USB drive is listed as one macOS cannot read health from; no advice to turn on administrator readings |
| 43 | IP lists: add a list from an address and let it download; open Network, Connections map and Firewall (macOS, Windows and Linux, each) | Matching connections are marked; the map shows your connections with a legend; the firewall rules are listed with readable names and Dyno offers no way to change them; each feature has its own switch |

## Coming from Dyno 1.1.0

Use a test account with Dyno 1.1.0 that has history, a changed Dashboard, a silenced alarm, a planned wake, a Wake-on-LAN device, a timed action
and an AI key.

| # | Steps | Expected |
| --- | --- | --- |
| 44 | macOS and Windows: quit Dyno 1.1.0, install and open Paddock Dyno | The history, settings, Dashboard and alarm rules are there; Health lists what stayed behind and what is switched off; nothing sleeps, wakes or starts at login until it is switched on; the files of Dyno 1.1.0 are unchanged |
| 45 | Start both side by side | Both run and measure; each has its own icon, agent and data folder |
| 46 | End Dyno 1.1.0 hard (Activity Monitor, Task Manager), then open Paddock Dyno for the first time | Either the history comes along, or Health says why it didn't and what to do; after that step and a new start it is there |
| 47 | Debian or Ubuntu with the old package: `sudo apt install "./<file>.deb"`; then remove `dyno` first and install | The new package says `Conflicts: dyno`. Write down word for word what apt offers. The two are never installed together; after the removal the new one installs, and the history comes along |
