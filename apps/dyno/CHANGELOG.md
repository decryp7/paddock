# Changelog

## [Unreleased]

### Added

- The new window has the disk map: rings or a table of what fills a volume or a folder, with the hidden space and what could not be read. A new scan leaves the old map in place until it is done.
- The new window has the page Extras: what changed on this computer, what keeps it awake and what woke it, how long it took to start, use per app (energy only on macOS), the graphics processor, large files and copies in a folder that you choose, the installed software with a report, and maintenance windows.
- The new window has the page Network: the connections and the listening ports, by program, by remote host or in one list, with the traffic of each program (on Windows only when Dyno has administrator rights). The chosen connection stays the chosen one while the list changes. Dyno asks the name server for host names only after you switch that on.
- The new window has the page Firewall: the state of the system firewall, its defaults and its rules (those of pf on macOS and of nftables on Linux need the administrator helper, which the AppImage doesn't have). Rules that Dyno can't show as what they are get counted, with the reason. Dyno never changes a rule.
- The new window has the page Issues: how steady the computer was on each day, the programs with the most trouble, and each crash or other problem that the system logged, under its day, with the system's own words. A day whose logs Dyno did not read has no score, and a log that can't be read is named with the reason. "New and unusual" lists the programs that are new here and why one may be worth a look.
- The new window has the page Alarms: what is wrong now, with a button to acknowledge, shelve or mute, what happened before, your own rules, quiet hours, and which rules go off most often. An alarm whose value can't be read any more stays open and says so.
- The new window has the page IP lists: lists that you type, import from a file or have fetched from an address, the allow list, and what Dyno may do online for them. A list can also be fetched only when you ask. A file over 16 MB is refused with its size. "Remove duplicates" says first what goes, and leaves your notes and lines that Dyno doesn't understand where they are.
- The new window has the page Connections map: where in the world the connections go, as a map or a table with the same numbers. A click on a country, or Enter, shows its connections.
- The new window has the page Throttling: whether the processor is slowed right now, by what and how sure Dyno is, and the slowdowns of the last 30 days.
- The new window has the page Power: keep awake, sleep and shut down when nobody uses the computer or at a set time, scheduled wakes with a job, computers to wake over the network, and what the battery and the processor used.
- The new window has the page Flight recorder: the last ten minutes, second by second, of an alarm or of the moment you chose, and who was busiest. A click in a chart chooses the second.
- The new window has the page Reports: one of the last 12 weeks with its score, load, busiest apps, disks, issues and alarms, and the week as Markdown or a web page where you choose.
- The new window has the page Health: the health score with every reason, what was not checked, and what starts when you sign in. The columns for what each start costs are gone, because Dyno has never measured that.
- The new Dyno brings the measurements, the notes, the settings, the benchmark results and the lists of internet addresses of an earlier Dyno along, once, at its first start. The earlier files are only read, also while the earlier Dyno runs; what it measures afterwards stays with it. Start at login, timed actions and sleep when idle are off until you switch them on. Planned wakes come along, each switched off and without the devices it woke; alarms that you silenced stay silent. Wake-on-LAN devices, passwords, keys of AI programs, keys in the address of a list and plugins stay behind. Health names all of this until you have seen it.
- The new window has the page Past messages: what Dyno told you, also in earlier runs, with the buttons of each message. A message that you remove stays gone after a restart. The sidebar counts the ones that you haven't seen.
- Settings > Logging says how much Dyno writes to its log, how large a day's file gets and how many days are kept. The level holds at once for the window. The agent takes the settings over when it starts the next time; the page says how to start it again.
- The app menu has "Restart in safe mode", and in safe mode "Restart as usual".
- Settings > AI access shows the whole path of the `dyno` command, and settings that you can copy into another program. Before, you had to find the program yourself.
- With "Start at login" on, macOS, and Linux with the `.deb`, no longer start an agent again and again while the app's own runs. The one that they start waits and takes over as soon as the first one ends.
- On macOS, and with the AppImage, the settings have "Remove Paddock Dyno". It takes away the administrator helper, the wakes that it set, start at login and the agent, and names what is still there. Your data stays.

### Changed

- Dyno looks for a newer version by itself, a minute after it starts and then once a day. Turn that off in the settings under "Updates". It asks the release server for the newest version, says nothing about you, and downloads nothing without asking. Before, it looked only after you had switched it on.
- The AppImage sets up no service for the agent. With "Start at login" on, Dyno itself opens when you log in, and it measures only while it is open. Before, the service named a folder that is gone after the next login. After you moved the AppImage or replaced it by a newer one, open Dyno once: it then names the new file for the next login.
- Start at login is off until you switch it on. Without it, and always on Windows, Quit ends the measuring too, and a planned sleep doesn't come until you open Dyno again. Settings says so under "Start at login".
- When Dyno is about to put the computer to sleep or shut it down, the window says so too, with a button that stops it. Before, only the system's notification and the menu said it.
- Quiet hours no longer hold back critical alarms. The setting that could do that is gone; if you had switched it off, critical alarms are heard again. A rule that you muted or shelved stays silent. The page Health tells you when your earlier Dyno had it switched off.
- What Dyno could not read now says so, with the reason, in the window, the command line, saved data and the answers to AI clients. Before, some of it looked like "none", 0 or "off": the state and the rules of a firewall, the connections and libraries of a process, crash counts from a log that was read in part, traffic and energy per app, and the processor and memory when the system did not answer. A gap in the measurements is now a gap in the chart, and an alarm rule does not count it as 0.
- Answers that Dyno keeps for a while say when they were read: installed software, startup entries, the inventory, health, disk health and more. "Read again" really asks the system again. Asking many times starts one reading. The JSON of the command line and the answers to AI clients carry that time (`readAtMs` for AI clients), so scripts that read the old form need a look.
- `dyno idle --json` answers `{"idle": ..., "timed": ...}`: the idle rule as before, and beside it the actions at a set time. Scripts that read the old form look one step deeper.
- `dyno status --json` says `null` for `dynoCpuPercent` when Dyno could not read its own use, and for `uptimeSecs` when the system does not say how long it runs. Before, it said 0.

### Removed

- Dragging a row in the settings of the menu bar items and the popup. "Move up" and "Move down", or Alt with an arrow key, change the order there.
- The page Diagnostics. Choose Help > Report a problem... instead.
- The command `dyno-agent`. `dyno-agent status` is now `dyno agent status`, and so are the others. `DYNO_DATA_DIR` is now `PADDOCK_DYNO_DATA_DIR`. A script that uses the old names has to be changed.
- The switch "Hide signed apps" for startup entries, and their publisher. No system ever filled it in, so the switch hid nothing.
- The search for project folders in your home folder. Nothing in Dyno used what it found.
- The web window. A new one, written in Rust, takes its place (roadmap 1706, 937). Version 1.1.0 stays on the releases page.

### Fixed

- On Linux in another language than English, Dyno understands the system's tools. Before, it could miss for example which package a program belongs to, and said so.
- A program that starts at login shows "not known" when the system doesn't tell whether it is on, with the reason. Before, one that was turned off could show as on.
- On Linux, the popup no longer says "Offline now." for a moment when the only network connection has just come up.
- When Dyno can't look for its own copy of smartctl, "Remove" says so. Before, it said that the tool was removed, and it was still there.
- When the list of folders that a benchmark left after a crash is damaged, Dyno keeps it and says so in the log. Before, it deleted the list, and such a folder, possibly gigabytes, stayed without a word. The list is also written so that a crash no longer damages it.
- A folder that a benchmark left on a drive is removed at Dyno's next start with that drive at the same place, also when the drive was pulled out during the benchmark. Before, Dyno forgot such a folder when the drive wasn't there.
- On macOS, `dyno agent service status` and `ensure` say so when the file of Dyno's service can't be read. Before, they said "not installed" and "nothing to do".
- When the system doesn't say how many processors the computer has, the benchmarks of the processor and the memory are not run and say why, and Dyno's own use of the processor and that of each program are "not known". Before, a result of one processor was kept as that of all.
- A test of waking another computer says so when Dyno could not look whether it answers. Before, it said "No answer".
- When macOS or Linux does not say whether the background service runs, "Quit" leaves the service's agent alone, and the menu does not say "stops measuring". Before, Dyno ended the agent, and the system had to start it again.
- When Dyno is closed or updated while it warns that the computer is about to sleep or shut down, it says afterwards that this was not carried out. Before, a planned shutdown was gone without a word, or, where the agent goes on after "Quit", the computer went down although nobody could cancel it any more.
- Quitting Dyno no longer waits for a search through the system's logs that runs in the background. On Windows and Linux, Cancel now stops such a search at once too.
- A planned sleep or shutdown never comes late: one whose time passed while the computer slept, was off or had its clock changed is missed, and Dyno says so. When Dyno runs and is only busy, it may begin up to 10 minutes late. "Once at 06:00", set in the afternoon, means the next morning.
- Switching off or removing a planned action stops its countdown at once, also when you had put it off. A put-off action has "Cancel" on the page.
- Dyno shuts the computer down only after a warning in its own window. It opens the window for that, and shuts down also when the screen is off or locked. When Dyno isn't running as the countdown begins, or can't open a window, it doesn't shut down, and it says so at its next start.
- An alarm that you shelved until the next restart comes back after it. Before, it never did.
- The advice for a rule that goes off often counts across restarts of Dyno. Before, it began at 0 with each start, so it hardly ever came.
- An icon in the menu bar or the taskbar also marks an alarm that began before the window's program did, and its tip says "(alarm)". Before, the tip said "above its limit" for a value that was too low, too.
- The popup no longer says "All clear" when some alarms could not be read. It says so beside the others, with the reason.
- When Dyno's agent stops, no program of the system that was reading for it runs on. One that changes something, such as unpacking smartctl on macOS, gets up to 2 seconds to finish. Before, such a program stayed, and without Dyno nothing limited its time.
- When a program of the system took too long, the message names it as one and says that Dyno stopped it. Before, it was "log did not finish within 120 s."
- After a journey to another time zone a scheduled wake comes at the hour that you chose, in the new place. Before, it came once more at the hour of the old one.
- When the system can't say its time zone for a moment, planned times stay where they are. Before, Dyno counted in UTC until it could read the zone again.
- The flight recorder forgets what it held when you switch it off, and says so when it has no current readings to save.
- The weekly report no longer makes up what it does not know. A change of the score that can't be told was shown as "no change", a week without measurements as an average load of 0 %, and a score from months ago stood in for the week before. Each now says that it is not known, and why. Alarms of older weeks are counted fully, and a disk that was last seen before the week is no longer listed.
- On a Mac, the disk speed is now about half of what earlier versions showed: they counted the internal drive twice. The values that an earlier Dyno measured stay as they are, and Dyno learns anew how much the disks usually write. Check your limits for the disk speed under Power, for "Keep awake" and for the idle rules: they are compared with the new, lower value, so a copy that kept the Mac awake may not do so any more.
- A drive that you plug in, or a network that appears, no longer makes one huge value: Dyno took everything that it had counted before for the traffic of one second. The first value of the network, the disks and each program is "not known" now, because a speed needs two readings.
- When no browser opens for a search, a file's hash or an address, Dyno says why and gives you the address to copy. Before, it told you to copy an address that it didn't show.
- Throttling no longer says "No throttling" on a computer on which Dyno could not notice any. The sum of the last 30 days counts every slowdown, not only the newest 100.
- The popup says "Not known since" with the time for an alarm that Dyno can't judge at the moment. Before, it looked like one that still holds.
- Benchmarks: when the program of a disk test could not be ended, its test folder is no longer deleted while the program may still write to it. Dyno removes the folder at the agent's next start, or at a later one when it can't be removed yet. On Linux with a user session this does not hold yet.
- An administrator helper that you switched off in the system's settings stays off when Dyno updates or repairs it. Only "Turn on" switches it on again. A helper that is switched off, or whose service is gone, now shows as "Off" with "Turn on" on every system; before, Windows and macOS said "Not running".
- When Windows refuses a step of the administrator helper, the message says where the reason stands: Event Viewer > Windows Logs > Application, source PaddockDynoHelper. The helper writes it there, without the names of accounts.
- An IP list that can't be saved is refused with the reason; before, it looked saved and was gone after a restart. A damaged file with the lists is kept beside the new one and named on the page; before, the next change wrote over it.
- "Remove duplicates" of an IP list no longer drops your comments and the lines that Dyno doesn't understand.
- "Try again" beside the traffic of the programs asks the administrator helper at once. Before, the click did nothing for up to a minute.
- A volume that is mounted just as Dyno finishes listing the volumes is no longer missed until the next listing (up to several minutes): the event that arrives at that moment lists them once more.
- Editing an IP list right after you cancelled the rebuild of the match index now rebuilds it, instead of being counted as covered by the rebuild you cancelled.
- A laptop with two batteries shows the charge of both together, and alarms use it too: Dyno read only the first one. "On battery" follows the charger, because one battery can be emptied while the other is filled. When one of the two can't be read, the dashboard says so, and alarms wait. Lifespan still follows one battery, and now says which one of how many.

### Security

- Any account on the computer could stop the administrator helper by connecting to it and leaving at once, about fifty times in a row (Windows). The helper no longer counts such a client as its own failure.
- A damaged or crafted location database could make Dyno use very large amounts of memory and processor time while it opened the file or looked up an address (RUSTSEC-2026-0712, in the maxminddb library). The library is updated to 0.33.0, which puts limits on what one read may expand; a file over them is refused or answers nothing.

## [1.2.0] - 2026-11-21

**The Dyno app and its agent must be the same version.** Dyno 1.2.0 talks a new protocol (version 8) between the app and the agent. At the next start an older app or agent is replaced, never read wrongly. The administrator helper of 1.1.0 keeps working; Settings offers the newer one.

### Changed

- Dyno starts fewer programs while it watches your computer. The helper reads fans and CPU power with one powermetrics run per reading (it took two on an Intel Mac and four on Apple silicon), and a long Processes list is read from one look at the process table instead of one per page, with the account list kept between looks. New programs are checked for a signature together, and each file is checked once until it changes; the check no longer holds up the details of a process you open. Each round of history is saved in one write.
- Memory modules on Windows and macOS are now read by the agent itself, so their source shows Local instead of the helper.
- On Linux the helper's card now lists disk health (SMART), which it already read for the wear forecast.
- Health no longer says "Nothing needs your attention" when it could not read a fact the score looks at (disk health, a pending restart, pending updates). It says "Nothing found in what Dyno could check" and lists what was not checked; facts Dyno never reads on this OS are listed once as coverage. The score is unchanged.
- A job that a limit stopped now says which limit it was.
- Report a problem: the report now keeps private network addresses and this computer's own address, because they show how the network is set up and say nothing about who you are. Public addresses are still replaced.

### Fixed

- A tray item whose metric an alarm covers is now marked only while that alarm's condition holds. An alarm that has cleared but is not acknowledged stays in the alarm list as before, and no longer keeps the tray item marked.
- Dyno no longer shows or applies a state that was already out of date when two things happened at once. Saving the Settings window now refuses a copy that was taken before something else changed the settings (another window, an alert rule), reloads the settings and says so, instead of silently putting the old values back. An edit of an IP list made while the match index is being rebuilt is now in the index when the rebuild ends (a list you switched off stops matching). Switching saved maps off right as a save is queued no longer leaves a saved map on disk. Alarm changes, the keep-awake and idle state, the Wake-on-LAN list and the scheduled-wake list reach the app in the order they happened, so the tray and the pages end in the current state. Forgetting the "unusual programs" baseline while a look is running leaves no rows of the old baseline. The firewall page answers within its bound while a read is running, a keep-awake "while a program runs" hold is not ended by a reading taken for another program, and a wear re-read asked for while one runs is done again after it. The alert-rule editor's save now reloads the settings when it is refused as stale, like the Settings page, and the Settings page keeps your unsaved edits on the reloaded settings. Two quick saves from one window no longer refuse each other. A rebuild of the IP-list index that is just ending no longer swallows an edit made at that moment.
- An alarm whose condition went away (it was not seen again before its time ran out) was reported as gone again at every check, every 30 seconds, and each time added a line to its history. It is now reported once.
- Dyno's data folder, its AI access folder, its caches (saved maps, location databases, lists), its Wake-on-LAN password folder and its battery-report folder are now made owner-only in the call that creates them, instead of being narrowed afterwards. The default per-user folders are used as they are (the system keeps other accounts out of your profile), including a folder made by an administrator on Windows. On Windows a new default folder gets the access list it inherits from your profile folder (you, administrators and the system); on macOS and Linux it is created 0700. A folder you name yourself (with the data-folder setting of the environment, or portable mode for the AI access folder) that other accounts can write is refused: Dyno does not start, the app shows why and what to do (fix the folder's permissions or name another), and nothing is written there. A saved-maps file that is open to others is used as it is. On Windows, the app now checks that the process serving its pipe runs as your account before it sends anything.
- An administrator helper from an older Dyno that Dyno still accepts is now offered the newer helper that ships with the app: Settings shows "Update available" and "Update the helper", and the helper's readings keep working until you choose to update. A helper of the same version and build, or a newer one, is left alone; a newer one is never replaced by an older one. The agent's checks of its own program file now end on time even on a busy computer.
- A helper version with a pre-release suffix (for example 1.1.0-beta.1) now counts as below the release it precedes, as SemVer says, so a pre-release helper is no longer accepted where 1.1.0 is the minimum. Settings now says "Update needed" for a helper that must be updated before Dyno can use it.
- The dyno mcp command and other AI clients now say "Dyno isn't open" within a second when the Dyno app was killed, instead of waiting about ten seconds for an answer that cannot come. An app that is merely slow to answer is still waited for.
- When Dyno cannot find your home folder, it no longer falls back to a shared folder in the temporary folder, where another user on the same computer could have put a file for Dyno to trust. It now uses a private folder made for your account only and refuses a folder that belongs to someone else or is a link. If no safe folder exists, the command stops and says what to set. The file that tells the app where the agent is runs is also ignored when its folder is a link or belongs to another user.
- Scheduled wake: when the agent stops just as a wake is due, it now either runs the wake's actions and records that they ran, or does neither and handles the wake at its next start. No keep-awake or job starts after the agent has begun to stop. The computer's next wake is now set before Dyno records it, so a stop in between never leaves a wake that Dyno shows but the system does not have.
- When the agent stops (at logout, at shutdown or when the app quits), it no longer waits for a temperature and energy reading or a scheduled-wake change that the administrator helper is still working on. Waiting for one could take longer than the system allows, and the agent was then ended without closing its history cleanly. A stop request that arrives while the agent is still starting now lets the start finish before the agent stops.
- Report a problem: a Windows user folder name made of several words, such as a first and last name, is now removed completely, also when it comes last in a line or is followed by more text. Up to 20 characters of the name are removed, so a word or two after it may go too. On macOS and Linux the first word of the account folder is removed.
- Windows: the installer's helper program is built to be identical from one Dyno release to the next, with a full version description and a manifest that asks for no extra rights, so a Windows Security verdict on it carries over to later releases. It now has a version of its own, not Dyno's.
- Dyno's programs no longer hold the account name of the person on whose computer they were built.
- Menu-bar and tray items: each item has a Style select. Changing the style keeps the same tray icon: Dyno repaints it and no longer removes it and adds a new one. Before, the only way was to add another item, which Windows put in the overflow. On a Mac a number's format is one of its styles there ("Number" or "Number, one line").
- On Windows, adding an item says that Windows puts the new icon in the overflow and how to keep it on the taskbar (Settings > Personalization > Taskbar > Other system tray icons). Hide note closes it.
- Every style draws its own picture. On Windows and Linux, Bars is a vertical column (it drew the meter) and Graph and number is the number above a small graph (it drew the graph), at every icon size. On a Mac the Ring is a full ring (it drew the meter).
- A Line graph over its limit shows the alert (a corner notch and the danger colour) on Windows and Linux; it showed nothing.
- An item with no reading (or while the agent is away) shows a dash on its bar, meter, ring or graph, so it no longer looks like 0 %.
- Network and temperature items are named by their metric ("Download", "Temperature") and say what they draw in place of a style.
- A graph you add, or change an item to, starts with the recent values instead of one column, and a graph keeps its history when another item changes.

## [1.1.0] - 2026-11-06

**On Windows, uninstall Dyno 1.0.0 first (keep your data), then install 1.1.0; 1.0.0 may offer this update but cannot install it.**

To keep your data, open Settings > Apps, uninstall Dyno and leave "Delete the application data" unchecked. Then run the 1.1.0 setup from the releases page. Your history stays. On macOS and Linux, update as usual.

### New

- Administrator helper: optional. Turn it on, repair it, update it or turn it off in Settings.
  - With it, Dyno reads every account's processes, temperatures, fans, energy, memory modules and which program owns each connection or file.
  - Without it, everything keeps working with your own rights. A reading Dyno cannot get says why.
  - Dyno asks the system for permission each time the helper is installed, repaired or removed.
- Power actions: Sleep, Hibernate and Shut down by a rule. Rules can follow idle time or a time of day.
  - A countdown with Cancel shows first. Snooze delays the action.
  - Keep awake holds the computer awake for a time, until a time of day, until you stop it, while a program runs, or while the computer is busy. It is on the Power page, in the tray menu and in the command "dyno awake".
- Wake-on-LAN: save your other computers, wake them and test whether they wake. A check of this computer says whether it can be woken over the network and what to change.
- Scheduled wake: wake this computer at a time you choose, keep it awake for a while, and wake chosen computers. It is off until you turn it on in Settings. A wake that was missed is shown as missed and is never run late. Nothing can wake a computer that is shut down.
- AI access over MCP: Settings > AI access offers read-only tools to a program on this computer that speaks MCP, such as Pitwall.
  - It is off until you turn it on. Nothing listens until it is on and you have made a key.
  - Every call is listed on the page. Every tool has its own switch.
  - Keep awake and wake a computer can change things. Each needs your permission by name.
  - Dyno never gives out command lines, user names, program paths, the computer's name, network addresses or alarm details.
- Jobs view: changing Start at login shows Cancel while it works. Cancel stops the change at its next step.
- Windows: Dyno installs once for every user of the PC, in Program Files.
  - Updates from the app show one Windows permission prompt. A standard user types an administrator's name and password.
  - If you decline the prompt or the installer stops, Dyno starts again and says so, with Install again.
  - After an update the helper is refreshed if it is on. If that fails, Settings offers "Update the helper".
- Saved views: disk maps, the counter list and the installed-software list show at once after a restart, with their age.
- Benchmarks: a processor, memory and disk test that you start yourself. It repeats, shows the middle result with its spread and marks an unsteady result. The disk test writes at most 14.5 GiB per drive and deletes it at once. On battery it asks first.
- Network: choose lists of addresses and Dyno marks matching connections. See your connections on a world map and read your firewall rules. Dyno never changes the firewall. Each network feature has its own switch.
- Every metric can be its own menu-bar or tray item, up to 32.
- The dashboard is a free-size grid of widgets. A 1.0 dashboard is upgraded on the first start.
- Report a problem is one dialog. It explains a broken helper, how Dyno starts at login and what is not in the report. It warns that issue reports are public.
- If a window does not start, you can still save a problem report from the question Dyno asks, or from a terminal with the option "--export-diagnostics".
- Quit and stop measuring closes Dyno and the agent until you open Dyno again or log in.
- Notifications: select and delete messages, or delete all. Deleted messages stay gone after a restart.
- Dialogs fit their content and keep the size you give them.

### Fixed

- Free disk space was stale: the menu bar popup showed the figure from when Dyno started (589 GB on a Mac that had 1,256 GB free). Dyno now reads the free space of every disk once a minute (Settings > Parallelism and cost > Free space refresh), and again when you open the popup or the Disk map.
- macOS: the popup, the dashboard and the Disk map now agree on free space. All use the figure Finder shows, which counts space the system can give back on demand.
- Disk and file sizes now read in decimal units like Finder and the disk makers (a 1 TB disk shows 1 TB, not 931 GB). Memory keeps binary units.
- Repair of the login service no longer waits behind a start, and says what happened and what to do next. Quit waits for a repair or cancels it. Dyno no longer starts a second agent while the system is still registering the service.
- Start at login: turning it off stays off. On Linux, a unit you disabled stays disabled.
- macOS: Dyno no longer asks for your Keychain password after an update. Wake-on-LAN passwords and AI access keys are now kept in files only you can read.
- Snooze on a timed power action now delays it. Before, it cancelled the action for the day.
- The window and tray no longer miss updates from the agent when they are busy (power, scheduled wakes, alarms, alerts, activity).
- A scheduled wake saved while Dyno was syncing wakes is no longer cancelled.
- Dyno lowers its background threads on Linux even when started under "nice".
- Windows: if Windows Security removes a part of Dyno, paddock-setup.exe, as a false detection, the installer now stops with a message instead of ending as if all were well. It says to restore the file in Windows Security > Protection history, then run the installer again. The uninstaller says so too and goes on.
- An update package is checked again right before it is installed.
- macOS: memory in use matches Activity Monitor. Memory alarms can now fire on a Mac where they stayed quiet.
- Lifespan on an Apple silicon Mac reads the internal SSD.
- Health: an active alarm lowers the health score.
- Disk map: one folder that times out no longer stops the whole scan.
- Windows: at logon the tray icon and window start, and no command prompt stays open. The helper starts with the computer, and says why when it cannot.
- Windows firewall rules show the name Windows shows.
- Tables grow and shrink with the window. The page scrolls once.
- Reports: the Disks card no longer spills, and tiny or empty volumes are left out.
- History: switching the range no longer leaves the chart empty.
- macOS: menu-bar icons no longer flash, and show their reading when you hover.
- "Is this normal?" counts days by your own calendar.
- About: "See all releases" opens the releases page.
- AI access: the dyno mcp command answers every request. If Dyno ends the connection first, for example while its agent restarts, each open request gets an error and the command exits with code 1 and says what to do. It no longer ends with code 0 after answering nothing. It says "refused the key" only when the key was wrong.

### Removed

- Backup health: the page, its Settings section, the widget, the alarms and the "backup" command. Saved settings that name it still load; the backup parts are dropped.

### Changed

- Lists in widgets show everything and scroll.
- Lower CPU use when no window is open.
- The Processes tree opens quickly with thousands of processes.
- The log says what you did (not what you typed) and how the last run ended.

## [1.0.0] - 2026-10-29

### Fixed

- macOS: a look that waits for the login service (`SMAppService.status`, 21 s on a loaded login) reads the discovery file and the lock again every 100 ms and returns as soon as an agent holds the lock, so the app connects when launchd's agent is up instead of when the service answers.
- The diagnostics bundle reads its logs from the folder `run` named (carried by the agent's folders), so a test harness never copies the machine's real Dyno logs; a log that does not fit is left out instead of failing the save, and the newest logs are taken per process.
- Report a problem is reachable: Help menu item and a command-palette entry (the UI never imported the shared diagnostics dialog); it shows the app log and the agent log read from disk, so both are there with the agent stopped. The Diagnostics page's saved bundle now holds the newest app and agent logs (`logs/`).
- macOS: a service recheck in the wait for the agent no longer blocks the look while the folder lock is held (the agent is up): at login under load the rechecks, each waiting on `SMAppService.status`, delayed the connect.
- macOS: a restart with Dyno running ("Reopen windows when logging back in") starts Dyno hidden in the tray, whatever Start at login says; loginwindow's restore request (`rsto`, sender checked by its executable path) counts like a login-item start (`lgit`). The log says which signal decided (`flag`, `login item`, `restored at login`).
- Settings: when a save cannot reach the agent ("The Dyno agent is not running"), the page puts the controls back to what is stored and shows Retry, which sends the edit again. Before, the switch kept the unsaved position, so the next press equalled the stored value and nothing was saved. An engine refusal still keeps the edit so it can be corrected.
- macOS: at login the app connects to the agent that launchd started as soon as its file is there, without waiting for `SMAppService.status`. That call is an xpc round trip to smd and blocked the first look for about 30 s on a busy login (sampled in the VM); the service is now asked again right after the connection, for the hand-over, and still decides a look that has no agent to connect to.
- An agent that the system or another app (App Tamer) has stopped is reported as "Paused by macOS or another app" and waited for: no Retry on the chip, and nothing ends or replaces it (ADR 0031). Before, a stopped start counted as having done nothing for 60 s and Retry ended it.

- Logs for root cause (login start and every other start): the agent now writes its own dated log (`dyno-agent.<day>.log` beside the app's `dyno.<day>.log`, with the panic hook and a crash marker) with a line per step of its start (lock, store, endpoint bound and `agent.json` written, running, stopping) and millisecond counts; its errors go there instead of standard error. The app's own lines go to the same shared file as the shell's (the separate `logs/app.log` is gone) and tell the login start step by step: the open event that started it, each decision look with the service's answer and how long `SMAppService.status` took, the discovery file and lock, every change of the link's phase with its duration, connect attempts, launches, closes and failed requests (names and codes only), and the time from connecting to the first data. Repeats are told once. Report a problem now includes both logs and the agent's own `agent.log`, and works with the agent down.
- Fixed a gap that skipping the service on the decision look opened: switching Start at login off right after the app connected, before the service had answered once, no longer leaves the service's agent connected and unsupervised (a change of the service with no earlier answer takes the agent back; a first answer that is only a baseline still does not).
- Logs: the agent's refusal says why, who holds the folder (its pid) and what started the refused agent, and `agent.log` is gone (everything is in the dated log); connect attempts carry the attempt number, the time since the link began and the attempts a success took; a connect in the app's log and the agent's lines share `AgentRun`; a flapping link is summarised once a minute; failed requests are told once per request name.
- The first look at login no longer waits for `SMAppService.status` when an agent is already there: the look was wrongly never marked as a decision look, so the service was always asked first.
- macOS: a healthy agent that launchd runs is no longer thrown away at login. The reader of `launchctl print` took the nested `state = active` lines of the coalitions for the job's state, so a running job looked stopped, and "has a launch constraint" alone counted as refused; the repair then killed the agent four times and printed "needs LWCR update" without launchd having said so. Only spawn failed, exit 78 and "needs LWCR update" mark a refused job, a running job is never replaced because the app has not connected yet, and the failure message prints the state launchd reported. `launchctl` output is read while it runs (a listing over 64 KiB blocked it until the 5-second timeout on every look).
- macOS: the reader of `launchctl`, the "is this job refused" decision and `launchctl bootout` now come from the shared `paddock-service` crate (no copy in Dyno); a pending or running job is never called stale, and `launchctl` output is read while the tool runs.
- The agent's `settings.json` is no longer moved aside as `settings.json.corrupt` at every app start (the shell used the same file name; see the shared changelog), so Start at login and the other settings survive a restart.
- macOS: the Network page, a program's connections and open files, and "what is locking this file" no longer ask the kernel about other programs' sockets, pipes and kqueues one descriptor at a time (`proc_pidfdinfo`, `lsof`), which could rarely make macOS fail another app's waiting reads and writes on a socket with EBADF. Sockets now come from the kernel's own TCP and UDP lists (the owner is the process the socket works for), files and libraries from `libproc` file descriptors only (Dyno ADR 0026). The agent and the `dyno` command carry a dotted code-signing identifier (`net.decryptology.dyno.agent`, `.cli`) from an embedded Info.plist, which macOS 27 needs to show the whole list; without it the Network page says why instead of listing only Dyno's own sockets.
- macOS: turning on Launch at login adds Dyno's own two entries to Login Items, the app and its agent (the app registers itself with `SMAppService.mainApp`; no extra "dyno-app, unidentified developer" row, nothing under `~/Library/LaunchAgents`), it is refused with a message when Dyno runs from the disk image or a quarantined download, and a login start still opens in the tray. `dyno-agent service` refuses inside the app on macOS. The "First launch" notes describe the macOS 26 steps.

### Added

- Widget layouts are shared with the other apps (family ADR 0035, `paddock-widgets`): the tray popup, the dashboard and the menu-bar items each have a closed catalogue (`dyno_core::widgets`), live in the agent (`settings.json` `popover`, `dashboard`, `menuBar`) and change only through `EditWidgetLayout`, which validates the whole result, saves it and tells every window. The popup shows the widgets you choose (default: active alarms, disk space, CPU and memory; up to 8), each with its own loading, empty, error and working state, and says "Agent stopped" once, with Restart agent, when the agent is away. Values are built in one pure module (`widgets::popover_values`) from what the agent already keeps and the live push, and are sent to the popup only while it is visible. `PROTOCOL_VERSION` is 3. Pinned counters are not in the live push: while the popup is visible the app asks the agent for them every 5 seconds (from the counters' kept readings, never a fresh OS read); the backup widget carries `lastBackup` and the UI draws its age. The old `tray` and `trayItems` settings keys are gone (Dyno 1.0 is unreleased: nothing is migrated). The default popup fits the family's 520 px popup cap without scrolling, also while the agent is stopped: one alarm row and two volume rows are shown before "+N more" (`tray-fit.spec.ts` checks the default and the taller states).
- The widget UI is on the shared components (family ADR 0035): the tray popup draws the engine's layout with `pd-widget-area` and one template per widget kind (the calm alarms row, the agent notice, the ⋯ footer menu with Customize widgets…, Settings… and Quit Dyno; a shortcut is shown only if the popover window binds it, as Ctrl on Windows and Linux); Settings > Menu bar has the popup widgets chooser with a live preview and the menu-bar items editor, and the dashboard's edit mode is the same chooser with presets (edits apply at once and have Undo; there is no Save dashboard). The TypeScript copy of the layout model (`widget-model.ts`) and Dyno's hand-written `Settings`, `DashboardLayout` and `TrayItems` types are gone: only the generated types are used. The dashboard no longer colours a widget by threshold until the engine supplies dashboard values.
- The link to the agent is now a state machine with one owner (ADR 0025): a request made before the first connection waits for the connection or for a shown stall with Retry instead of failing after 8 seconds, a connection that drops right after it was made backs off, and a start, a hand-over and a quit can no longer interleave into two agents or a wrong "stopped" note.
- Dyno measures your PC and explains why it is slow; it only looks and changes nothing on your computer. On Windows, macOS and Linux, with your own rights: no privileged helper and no administrator prompt (the helper is planned for 1.1), and a figure the OS keeps from you says *Unavailable* with the reason.
- A per-user background agent samples the machine and keeps its history while the window is closed; the app and the `dyno` command line talk to it over one local IPC. Only one agent runs per user: it holds a lock on its data folder, a second one exits at once (code 3) without touching the history, and the app waits for a slow-starting agent instead of starting another one (a cold, slow disk can take a minute), then stops exactly the agent it started when you quit. Turning Launch at login on hands the agent over to the system's login service (macOS, Linux) instead of running two; turning it off brings back the app's own. A start that takes long is never given up on, but the status bar says why (still starting, waiting for the login service, another agent holds the data folder) with a Retry; if the login service starts no agent, Dyno starts its own and says so. Its own cost is shown ("Dyno: x % CPU, y MB") and it stretches its sampling when it is over budget.
- Live dashboard: CPU, memory, disk and network, plus GPU, battery, temperatures and fans where the OS reports them (otherwise the reason, never a zero), with sparklines, a health score and customisable widgets.
- History in SQLite that survives closing the window: raw points for a day, then 1-minute, 15-minute and hourly rollups with min, average and max, so a short spike stays visible; retention is configurable and a damaged database is set aside and recreated (one another process is writing is not damaged and stays).
- Processes grouped by application, with details (command line, modules, connections, signer; macOS and Linux first), "what is locking this file", open location, snapshots and diffs, network traffic per program where the OS allows it, and the **Other users** row.
- Why is it slow: a diagnosis with causes, confidence, evidence and suggestions, anomalies, a disk-full forecast, throttling detection, SSD and battery life ranges and learned "is this normal" baselines.
- Alarms with an ISA-18.2 style lifecycle (low disk, overheating, crash loops, throttling, stale backups), acknowledged, muted and annotated in Dyno's own data; issues from the OS logs (crashes, hangs, unexpected shutdowns) with a stability score and export for Debrief; new and unusual programs against a learned baseline; and a weekly report for any of the last 52 weeks, exported as Markdown or a web page.
- Disk map: a ring chart of a volume or folder where a click drills in, with a live scan job (phases, Cancel, bounded in depth, entries and time), Retry for folders the OS refused, Reveal and Copy path, and a hint while Full Disk Access is missing on macOS. It deletes, moves and renames nothing.
- Health and startup items with reasons only, a performance-counter browser with charts, named sets and dashboard graph widgets, extras (what changed, sleep, boot, per-app network and energy, GPU per process, large and duplicate files, inventory with memory-slot drawings and export, maintenance windows), backup health (Time Machine, Windows Backup and File History, restic, Borg), benchmarks on click, a flight recorder and the diagnostics bundle.
- Web and VirusTotal search from right-click menus only open your browser, with private details removed first; the file hash is computed on your computer and nothing is uploaded.
- The `dyno` command line (`status`, `why-slow`, `top`, `alarms`, `snapshot`, `counters`; text or `--json`), shipped in the installers.
- Out-of-process Rust sensor plugins with timeouts, a memory cap and quarantine, listed in Settings.
- Runs on the Paddock app shell: one frame, notifications and service health, jobs with Cancel, settings, About, updates and What's New, the tray with a live metric and compact dropdown, and light and dark themes with a colour-vision-checked palette. Closing the window keeps Dyno measuring.
- Every dialog is on the shared dialog API: the alert rule, the lookups and the lockers list are dialog windows with their contracts declared in Rust, deleting an alert rule asks with the shared confirmation, and the buttons follow each system's order.
- About shows the build's commit and date.
- Updates are opt-in and signed with the Paddock family key: one HTTPS GET of the `dyno-latest` release, every update verified before it installs, and a build without the key never checks. The installers are an NSIS setup (Windows, per user), an ad-hoc signed `.dmg` (macOS) and a `.deb` and AppImage (Linux), each with the `dyno-agent` and `dyno` sidecars.
- Settings > Parallelism and cost: how many threads read folders (Auto or 1 to 16, for the disk map and the file finder; Auto follows the kind of volume), how many jobs run at once (Auto or 1 to 8, read at start) and the file finder's limits (files looked at, folder depth, content compared), all validated by the engine. The finder skips a file over the comparison budget and carries on, counts the folders it could not read, and counts the threads of a cancelled search on a dead share together with the disk map's per host (restarting Dyno clears it). Child processes of the log read are the shared `paddock-proc`: their own process group ended as a whole, lower priority without `nice(1)`.
- Finding large and duplicate files, reading the system logs, checking the backups, hashing a program's file and the sleep, boot, app-usage and software reads are jobs on the shared `paddock-jobs`: starting one answers at once, the agent pushes every status to the shell (`paddock://jobs`), so the Jobs view, the status item and the pages show it with the phase's own count (a growing count while it walks or streams, then the comparison, then the bytes read), "Still working" at the shell's threshold, and Cancel in every phase. A cancelled or failed job changes nothing, and no timeout of the UI ever abandons a running one (the UI has no timer at all; a shared check over the app's sources keeps it so). Cancelling a system-log read kills the `log show` process at once; a log read or backup check asked for while the scheduled one runs waits for it. The file finder is bounded in files (500,000), folder depth (48 levels) and bytes compared (64 GiB) and says which limit stopped it and what to do. The agent protocol is version 2 (`StartJob`, `Jobs`, `CancelJob`, `JobResult` replace `FindFiles`, `RescanIssues`, `RefreshBackup`, `FileHash`, `SleepBlockers`, `BootAnalysis`, `AppUsage` and `SoftwareInventory`; `Message::Job` pushes a status).
- A command palette: Mod+P goes to any page, Mod+Shift+P runs a command (the pages' own buttons, such as Read the system logs now, Check now, Run again, Save bundle, Add rule; each shows its page first and is off while the page's button is).
