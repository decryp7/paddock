# User guide

Dyno watches your computer and tells you in plain words why it is slow. It keeps a history of processor, memory, disk and network,
warns you when something goes wrong, and changes nothing by itself. If you ask for it, it also keeps the computer awake, puts it to
sleep, shuts it down, and wakes it or other computers.

**Where to begin:**

- You are new here: [Install](#install), then [The first ten minutes](#the-first-ten-minutes).
- You had Dyno 1.1.0: [Coming from Dyno 1.1.0](#coming-from-dyno-110).
- Something doesn't work: [When something goes wrong](#when-something-goes-wrong).

## Words in this guide

| Word | What it means |
| --- | --- |
| Agent | The background program `paddock-dyno-agent`. It measures and keeps the history, also while no window is open |
| Icon | Dyno's icon in the menu bar (macOS), beside the clock on the taskbar (Windows) or in the panel (Linux) |
| Popup | The small window that opens when you click the icon (macOS and Windows) |
| Helper | An optional small program with administrator rights. It reads what the system shows only to administrators |
| App | All processes of one program together, for example a browser and its 40 helpers |

Two signs mean different things. A grey `?` means "not known": rest the mouse on it and Dyno says why. A `–` means "there is none".
Dyno never shows 0 for something that it could not read.

## Install

The steps for Windows, macOS and Linux are in the [README](../README.md#quick-start). More about each system:
[macOS](macos.md), [Linux](linux.md).

How Dyno gets a newer version later: [Updates](#updates).

## The first ten minutes

1. **Open Dyno.** The window shows the **Dashboard**. If the agent isn't running, Dyno starts it. The first values come after a few
   seconds.
2. **Ask why the computer is slow.** On the Dashboard, choose **Check now** on the card "Why slow".
3. **See who uses the most.** Open **Processes** in the list on the left.
4. **Decide whether Dyno starts with the computer.** Open the settings (`Cmd+,` on macOS, `Ctrl+,` on Windows and Linux), choose
   **Start at login** and turn on **Open Paddock Dyno when you log in**. It is off until you do that.
5. **Choose what the icon shows,** in the settings under **Menu bar** (macOS), **Taskbar icons** (Windows) or **Panel icons**
   (Linux).

Give Dyno a week. Then it knows what is usual for this computer, and says so when something isn't.

## Close, quit and start at login

What goes on measuring depends on how you leave Dyno.

| What you do | What happens |
| --- | --- |
| Close the window | Nothing stops. The icon stays, and Dyno goes on measuring |
| Choose **Quit** on macOS, or on Linux with the `.deb`, with "Start at login" on | The icon goes away. The agent goes on measuring, and planned sleep still comes, but a warning that has already begun is called off; a planned shutdown doesn't, because it needs Dyno's window |
| Choose **Quit** on macOS, or on Linux with the `.deb`, with "Start at login" off | Everything stops until you open Dyno again |
| Choose **Quit** on Windows, or with the AppImage | Everything stops until you open Dyno again, whether "Start at login" is on or off |
| Choose **Quit and stop measuring** | Everything stops, on every system, until you open Dyno again or, if it starts at login, until you log in |

The menu of the icon says in its own words what Quit does: "Quit Dyno (keeps measuring)" or "Quit Dyno (stops measuring)".

- **On Linux without panel icons** (and whenever no icon can be shown) there is nowhere for Dyno to stay. Closing the last window then
  quits Dyno. On a Mac, Dyno also stays in the Dock.
- **The AppImage** measures only while it is open, also with "Start at login" on. When you quit it, everything stops. After you moved or
  renamed the file, open Dyno once: then "Start at login" knows the new place.
- **If you switched the start off in the system's own settings,** Dyno leaves it off and says so. On Windows switch it on again in the
  Task Manager, under Startup apps. On macOS allow it in the login items; **Open the system's settings** takes you there.

## Updates

Dyno can look for a newer version, fetch it and install it. Each step waits for you. Your history and settings stay.

1. Open the settings and choose **Updates**.
2. Choose **Check now**. If there is a newer version, the page shows its number and what is new.
3. Choose **Download**. Dyno fetches it and checks its signature. A file that wasn't signed for Dyno is never installed, and neither is an
   older version.
4. Choose **Restart to update**. Dyno closes, installs the new version and opens again. If you don't want it, choose **Discard the download**.

Dyno also looks by itself: a minute after it starts, then once a day. It asks the server that the page names for the newest version, and
says nothing about you or your computer. When it finds something, it tells you; **Show the update** opens the page. It downloads nothing
without asking. If you don't want that, turn off **Check for updates automatically**. **Check for updates...** in the menu
opens the page and looks, unless an update is waiting there already.

| System | What happens at "Restart to update" |
| --- | --- |
| Windows | Windows asks for permission once. If you aren't an administrator, one has to enter a name and password. The new version is there for every user of the PC |
| macOS | The new app takes the place of the old one. No password is asked for, but you must be allowed to change the folder that the app lies in |
| Linux, `.deb` | The system asks for an administrator's password and installs the package |
| Linux, AppImage | The new file takes the place of the old one, under the same name. You must be allowed to change its folder |

On macOS and with the AppImage you can also turn on **Install it when the program quits**. Then nothing is restarted now. If Dyno
goes on measuring after you quit it, it asks macOS to start the new version's agent after the install. macOS may refuse that. Then Dyno
measures again, and planned sleep comes again, when you open it the next time.

**What a restart ends.** Dyno stops measuring for a moment. A benchmark that runs is cancelled, and **Keep awake** ends. What you
planned for later still comes. A sleep or shutdown whose warning has begun, or whose time falls into the restart, isn't carried out; Power
and the Dashboard say so.

**The helper** for Administrator readings is renewed with the update on Windows and with the `.deb`. On macOS it goes on as it is. The wakes
that it has set stay. If the settings say "On, update available" under **Administrator readings**, choose **Update the helper**; the system
asks for your permission. If they say "Too old for this Dyno", its readings stop until you do that.

**If it doesn't work,** the version that you have stays, and the page says why and what helps. Do what the page says. Install by hand
only when the page offers it, never after a failed signature check.

## Coming from Dyno 1.1.0

The new Dyno is a separate program with its own name, **Paddock Dyno**, and its own folders. At its first start it copies the history
of the earlier Dyno. It only reads the earlier files and changes nothing in them.

**On Debian and Ubuntu,** first turn off "Start Dyno at login" in the earlier Dyno and choose "Quit and stop measuring". Otherwise it goes
on in the background until you log out. Then remove its package: `sudo apt remove dyno`. Both packages bring the command `dyno`, so the system
doesn't allow both. Your data stays in your home folder.

**On macOS, on Windows and with the AppImage,** both can run side by side. They then both measure, which costs twice. What the earlier Dyno
measures after the copy stays with the earlier Dyno. When you are happy with the new one, turn off "Administrator readings" and "Start
Dyno at login" in the earlier Dyno, choose "Quit and stop measuring", and uninstall it or delete its AppImage.

| What | What becomes of it | What you do |
| --- | --- | --- |
| Measurements, notes on alarms, reports, results of benchmarks | Come along | Nothing |
| Settings, your alarm rules, the Dashboard | Come along | Nothing |
| The look of the window, the switches of AI access, saved disk maps | Stay behind | Set them again; scan the disk again |
| Alarms that you silenced | Stay silent | Nothing |
| Your lists of internet addresses | Come along | Nothing, but see the next line |
| A list that is fetched from an address that may hold a key | Is switched off and can't be fetched any more | On **IP lists**, add the list again with its whole address, and remove the one that is off |
| Start at login | Is off | Turn it on in the settings, under **Start at login** |
| Sleep when idle, sleep or shut down at a time of day | Come along, switched off | Switch them on under **Power > Sleep and shut down** |
| Planned wakes | Come along, switched off, without the other computers that they woke | Switch them on under **Power > Schedule** and choose the computers again |
| Computers for Wake-on-LAN and their passwords | Stay behind | Add them again under **Power > Wake devices** |
| Keys of AI programs | Stay behind | Make new ones in the settings, under **AI access** |
| Plugins | Stay behind | Copy them into the new [plugin folder](plugins.md#build-and-install) |
| Administrator readings (the helper) | Is not turned on | Turn it on in the settings, under **Administrator readings** |

These things are off so that two Dynos never put the computer to sleep, or wake it, at the same time.

**Health** shows what came along and what didn't, until you choose **Close** there. If the copy didn't work, Health says why and what
to do. A common case is that the earlier Dyno was ended before it had saved everything: start the earlier Dyno once, quit it, and then
start the new one. Dyno tries again at each start.

**What else is different:**

- The window is drawn by the program itself. It has no web page inside any more.
- "Hide signed apps" for start-up programs is gone.
- The page Diagnostics is gone. Choose **Report a problem...** in the menu Help instead.
- The command `dyno-agent` is gone. `dyno-agent status` is now `dyno agent status`, and so are the others. The variable `DYNO_DATA_DIR` is
  now `PADDOCK_DYNO_DATA_DIR`.
- Critical alarms get through in quiet hours too. There is no switch for that any more.
- The command in a terminal is still called `dyno`. On macOS and Windows an old link or an old entry in your `PATH` still starts the
  earlier one; [cli.md](cli.md#installing-and-putting-it-on-your-path) says how to change it.

## The window

- **The list on the left** holds the pages. The button at the top left folds it up.
- **`Cmd+P`** (`Ctrl+P` on Windows and Linux) opens "Go to page...". Type a part of the name.
- **`Cmd+Shift+P`** (`Ctrl+Shift+P`) opens "All commands...", for example "Run again" or "Add rule...".
- **At the bottom right** you see the running jobs. A long read, such as a scan of the disk map, is a job: it shows how far it is and has
  **Cancel**. When a part of Dyno itself has a fault, that stands beside it. Click it to see why and what helps.
- **Read again** asks the system once more. Next to it stands when the values were read.

## The pages

### Dashboard

The Dashboard shows the present state at a glance: health, processor, memory, disk, network and, where your computer has them,
graphics, battery, temperatures and fans. A card that has nothing to show says why, for example "No battery".

- **Is this normal?** appears when Dyno knows your usual week. It lists only what is out of the ordinary for this weekday and hour.
  Dyno learns for seven days first; the line under the title says which day it is. The days are calendar days: they count also when
  the computer is off. You change the period in the settings, under **Hardware and what is normal**.
- **The history chart** covers 1 hour, 24 hours, 7 days or 30 days, and marks when the computer was started. Point at it to read its
  numbers.
- **"Dyno: x % CPU, …"** under the title is what Dyno itself uses.
- **On a Mac,** what goes through a mounted disk image counts twice in the disk speed: for the image and for the drive that it lies on.

**Arrange it your way.** Choose **Edit layout**. Then drag a card to move it, or drag its edge to change its size. With the keyboard:
the arrow keys move the chosen card, and Shift with an arrow key changes its size. **Add widget** adds a card. **Presets** has ready
layouts (Overview, Developer, Gaming, Battery), and **Save as preset…** keeps your own. **Options of …** on a card sets what it shows
and from which value it warns. **Undo** takes back a step, and **Reset to the original layout** starts over. Choose **Done** at the
end.

### Processor

There is no entry for it in the list. Click the arrow on the CPU card of the Dashboard. The page shows the load of each core now, the
load per core over an hour, a day, a week or a month, and the hottest apps. **Back to the dashboard** takes you back.

### Processes

All running programs, with processor, memory and disk. The traffic of each program stands on [Network](#network). Dyno can't end, pause
or change a program; use your system's own task manager for that.

- **Apps** puts the processes of one program together, **Tree** shows who started whom, and **All** lists each process.
- **To find one,** type its name, account or process number into the field at the top.
- **Choose a row** to see its details: the tabs **Overview**, **Parents**, **Files**, **Network** and **Libraries**. On
  Windows Dyno can't read many of these yet, and says so.
- **What is locking this file?** Enter the path of a file or a folder and choose **Find**. Dyno names the programs that have it open.
  Not on Windows yet.
- **Right-click a row** for **Open file location**, **Search the web...** and **Search file hash on VirusTotal...**
  ([what these send](#searching-the-web-and-virustotal)).

Programs of other people's accounts stand in one row, **Other users**. [Administrator readings](#administrator-readings) show them one
by one.

### Why slow

Names the likeliest cause when the computer is slow. You see how sure Dyno is, what was measured, which apps are behind it and where to
look closer. **Run again** checks anew. **Copy as text** puts the result on the clipboard. **Earlier in this session** lists the results
since you opened Dyno.

### Throttling

A processor slows itself down when it is too hot or gets too little power. This page says whether that is so right now, why, how much
speed it costs and how sure Dyno is. Below stand the slowdowns of the last 30 days, and what your computer reports about it and what it
doesn't. If it reports too little, the page says so instead of guessing.

### Issues

What your system wrote into its logs when something went wrong: crashes, programs that stopped responding, unexpected shutdowns, disk
and memory errors, services that failed.

- **Stability today** is a number out of 100. The bars are the days before. A day whose logs Dyno has not read has no bar and no
  number.
- **Choose a program or a kind** to see only those. **Clear filter** shows all again.
- **Choose an issue** to read what the system said, word for word.
- **Read the system logs now** reads them at once. Otherwise Dyno reads them by itself.
- **Export for Debrief...** saves the issues as a file that Debrief can open.

If a log couldn't be read, the page says which one and why. The number is then "at most" that good.

**The tab New and unusual** lists programs that Dyno has not seen on this computer before. For the first week it only learns which
programs belong here; the switch is **Learn quietly first**, in the settings under **New programs**. Each entry says why it is there,
for example that the program isn't signed or runs from a temporary folder. That is a reason to look at it, not a verdict. A program
that is only new goes away by itself after 14 days. **Forget the programs Dyno knows…** starts the learning again. Dyno never ends or
removes a program because of this list.

### Inventory

![The page Inventory: a drawing of the memory slots, two of four in use](screenshots/window/inventory.png)

What is built into this computer: memory with its slots, processor and drives. The page also says what could be better, for example
free memory slots or memory that runs slower than it could. **Slots** draws the slots, **Table** lists them.

On Linux the details of the memory modules need [Administrator readings](#administrator-readings), which only the `.deb` has. The software that is installed
stands elsewhere: under [Extras](#extras), on the tab Inventory.

### Disk map

Shows where the space on a drive went, one folder level at a time, as **Rings** or as a **Table**.

1. Choose a volume, or **Choose a folder…**, and start the scan. It shows its progress and has **Cancel**.
2. Click a part to go into that folder. **Go up** takes you back out (`Option+Up` on macOS, `Alt+Up` elsewhere).
3. Right-click a part to show it in the file manager or to copy its path or size.

Dyno deletes and moves nothing.

**The map is kept on this computer,** so it is there at once the next time. The page says how old it is and how much more or less is
used now: "This map was saved. 12.4 GB more was used when Dyno opened it than at the scan, all in all." Files that came and files that
went are added up in that number.

- **Scan again** reads everything anew. The old map stays until the new one is done, and also when you cancel.
- Dyno scans by itself only if you want that: in the settings under **Disk map**, "Refresh when opened".
- **Forget this map** deletes the one that you see. **Forget saved maps** in the settings deletes all.
- All maps together may use 1 GB. "This map is too big to keep for the next time" means that you can raise **Space for saved maps** in
  the settings.
- On macOS, Dyno sees more after you give it Full Disk Access. **Open Full Disk Access** on the page takes you to the right place.
- **Hidden space** is what the drive counts as used but Dyno couldn't find in files.

### Network

![The page Network: connections grouped by program](screenshots/window/network.png)

Which programs are connected to what, and which ports can be reached from outside. Dyno only looks; it never closes a connection.

- **Connections** lists who your programs talk to. **Listening** lists the programs that wait for others; **Exposed only** leaves those
  that other computers can reach.
- **Group by** program, by remote host or not at all. The search field takes a port, an address or a program.
- **Host names** asks your name server for the names behind the addresses. It is off at every start, because your name server then
  sees the addresses.
- **Right-click a connection** to look up its address in the browser, search the web for it, copy it or go to its process.
- **Traffic of each program:** on macOS and Linux Dyno reads it with your own rights. On Windows it needs
  [Administrator readings](#administrator-readings).
- **Flagged by** means that the address stands in one of your [IP lists](#ip-lists).

### Connections map

The countries that your programs are connected to, as **Map** or as **Table** with the same numbers. Click a country on the map, or
choose **Show connections** in the table, to see its connections.

The page needs a location database. Allow the download in the settings, under **Online data**. The country is where an address is
registered. Big networks answer from a place near you but stand under one country.

### IP lists

![The page IP lists with a typed list, a list from a file, a list from an address, and the allow list](screenshots/window/ip-lists.png)

Lists of internet addresses that you don't trust. When a program connects to one, the page Network marks it. A mark is a hint, not a
proof, and nothing is blocked. Dyno comes without any list.

1. Choose **Add a list**.
2. Type the entries, take a text file, or enter an address on the internet. A file may have up to 16 MB.
3. For an address, choose how often Dyno fetches it: at most every hour, or only when you ask.

- **The switch** beside a list turns it off without deleting it.
- **Remove duplicates** says first what would go. Your notes (behind a `#`) stay.
- **The allow list** holds addresses that are never marked, whatever a list says. A host name there only cancels host names in your own
  lists.

### Firewall

How the firewall of your system is set: on or off, what it does with connections that no rule covers, and its rules. Dyno never changes
a rule and never switches the firewall.

| System | What you see |
| --- | --- |
| Windows | Windows Defender Firewall |
| macOS | The Application Firewall. The rules of the packet filter (pf) need [Administrator readings](#administrator-readings) |
| Linux | nftables; its rules need [Administrator readings](#administrator-readings), which only the `.deb` has |

### Counters

The raw measurements that your system offers, hundreds of them.

1. Search with words, for example `disk queue`, or open an object and choose an instance.
2. Choose **+** to draw the counter in the chart. The chart covers 5 minutes, 15 minutes or 1 hour, and marks alarms and issues.
3. **Pin** a counter that you want to keep. Dyno then reads it also while the page is closed.

A counter can also go to the Dashboard: **Add to the dashboard**. **Sets** keeps several counters under one name. A value per second
needs two readings, so its line starts a moment later.

### Benchmarks

Measures how fast the computer is. Nothing runs before you click.

1. Choose what to measure: **Quick** (processor, memory and the system drive), **Full** (also the graphics and the drives that you
   tick), **Sustained processor** (all cores for 2 to 20 minutes, to see whether the speed holds) or **Custom**.
2. Read how long it takes and how much it writes. Both stand below the choice.
3. Leave the computer alone and choose **Run benchmarks**.

- **The drive test** writes one file of its own and removes it at the end, or after a crash when the agent starts again. It never touches
  your files. It goes past the system's cache, so the numbers are the drive's; where a drive doesn't allow that, the result says so. If
  Dyno isn't allowed to write at the top of a drive, it offers to use a folder that you choose.
- **Cancel works at any moment.** No clock ends a run. "Still working" and "Not responding" only tell you how it is going.
- **Before and after a change** measures twice, for example before and after you changed a power setting, and compares.
- **Reading the results:** each number is the middle one of several measurements, with the range beside it. "Unsteady" means that they
  were far apart. Tick two runs and choose **Compare**.
- **On battery** Dyno asks first, because the numbers are lower then.

### Alarms

![The page Alarms with four open alarms](screenshots/window/alarms.png)

Dyno raises an alarm when something needs attention, for example a disk that is nearly full or an app that keeps restarting. The page
has three tabs.

**Active** lists the open alarms. For each one you can:

- **Acknowledge** it: you have seen it. An alarm that is over stays in the list until you do that. **Acknowledge all** does it
  for all of them.
- **Shelve** it for an hour, until tomorrow or until the computer restarts: it stays in the list, but sends no notification.
- **Mute this rule**: alarms of this rule are listed, but never send a notification.
- **Add a note**, for example what you did about it. Choose the alarm to see its notes and what happened to it.

**History** lists what happened to the alarms, the newest first.

**Rules** has the rules of your own and says when alarms are heard:

1. Choose **Add rule**.
2. Give it a name, choose what to **Watch** (for example Memory), whether **Above** or **Below** raises the alarm, the **Limit**, and
   for how long it has to stay so.
3. Choose how serious it is: Info, Warning or Critical. Then choose **Add rule**.

- **Show desktop notifications** switches all notifications of alarms on or off.
- **Quiet hours** holds them back between two times. Critical alarms get through all the same.
- **Network alarms** are off until you turn them on: one for a program that begins to listen for other computers, one for a program that
  talks to a new computer.
- **Noisiest rules** shows which rules fire the most, and **Muted rules** which ones you silenced.

The limits of the built-in alarms (free space, temperature, long high CPU) are in the settings, under **Alerts**.

### Reports

A summary of a week: health, load, the busiest apps, how soon a drive is full, issues and alarms. Choose one of the last 12 weeks.
**Export…** saves it as Markdown (a text file) or as a web page, where you choose and nowhere else. If Dyno didn't measure in a week, the
report says so.

### Flight recorder

Keeps the last ten minutes, second by second: processor, memory, disk, network and the busiest programs. It answers "what was that
just now?".

- **When a warning or a critical alarm is raised,** Dyno saves these ten minutes by itself, at most once in two minutes.
- **Capture now** saves them at once.
- **Record continuously** turns the recorder off and on. While it is off, nothing can be saved, also not for an alarm.
- **Choose a saved capture,** then click in a chart to see that second and who was busiest. Dyno keeps the last 20.

### Health

One number out of 100, with every reason that took points away: a drive that is failing or nearly full, a worn battery, too little
memory, heat, crashes, waiting updates or a restart that is due. What Dyno couldn't check stands there too, so that a good number
doesn't hide it.

Below is the list of what starts when you log in. **Hide system entries** leaves out those of the system. Dyno shows them and changes
nothing. On macOS the login items and background items need [Administrator readings](#administrator-readings). On Windows Dyno reads the
Run entries of the registry and the Startup folders, but neither planned tasks nor apps from the Store.

### Power

Keeps the computer awake, puts it to sleep, wakes it. [Its own chapter](#power-keep-awake-sleep-and-wake) says how.

### Extras

Eight small tools. They change nothing.

| Tab | What it answers |
| --- | --- |
| What changed | What was installed, updated or removed in the last days, and which start-up programs are new |
| Sleep | What keeps the computer awake, and what woke it. On Windows only an administrator can see what keeps it awake |
| Boot | How long the start took, and on Windows and Linux what slowed it |
| Apps | Network traffic and energy of each app. macOS shows the energy; Windows and Linux say why there is none |
| GPU | Which programs use the graphics processor |
| Files | Large files and copies of files in a folder that you choose. Dyno only lists them |
| Inventory | The installed software. **Export report…** saves the list |
| Maintenance | When Dyno may do its heavier work, such as reading the logs. What you click yourself always runs |

### Past messages

What Dyno told you, also in earlier runs. The number beside the page counts the messages that you haven't seen. A button in a message
still works here. A message that you remove stays gone. After a restart the list is there again, but not in safe mode: there it begins
empty, and nothing of it is kept.

### Lifespan

![The page Lifespan: how long the drive and the battery are likely to last](screenshots/window/lifespan.png)

How long your drive (SSD) and your battery are likely to last, as a range: soonest, expected, latest. Dyno needs readings of about two
weeks for a drive and about a month for a battery. If it can't read a drive, it says what to install; see
[Disk health tool](#settings).

With two batteries the forecast follows one of them and says which ("battery 1 of 2").

## The icon, its menu and the popup

**The icon** shows a live value, for example the load of the processor. You can have several icons, one for each value. Choose them in
the settings, under **Menu bar**, **Taskbar icons** or **Panel icons**. **Style** draws the value as a number, a graph, bars or a ring.
When a value is over its limit, the icon shows an alert.

- **Windows puts new icons behind the arrow ^.** Drag them from there onto the taskbar once. Windows remembers it.
- **On Linux** the desktop has to show such icons. GNOME needs the extension AppIndicator; [linux.md](linux.md#panel-icons) says more.

**The popup** opens when you click the icon, on macOS and Windows. On Linux a click opens Dyno's window instead, because a panel there
doesn't say where the icon is. The popup shows Dyno's health and the widgets that you chose: Active alarms, Disk space, CPU and
memory, Network, Last issue, Pinned counters, Top apps. **Customize widgets…** behind the three dots changes them, or the settings under
**Popup**. **Open Dyno** opens the window.

**The menu** opens with a right-click on the icon. It has "Open Dyno", the computers that you can wake, a running countdown with its
"Cancel", and the ways to [quit](#close-quit-and-start-at-login). It can also have a submenu **Keep awake**: turn on "Show Keep awake in
the icon's menu" in the settings, under **Keep awake**.

## Power: keep awake, sleep and wake

Nothing here happens until you set it up. All of it is done by the agent, so it has to run:

- **On macOS, and on Linux with the `.deb`,** turn on "Start at login". Then it works also after you quit Dyno.
- **On Windows, and with the AppImage,** Dyno has to be open. Its window may be closed.

### Keep the computer awake

1. Open **Power**, tab **Keep awake**.
2. Choose how long: 30 minutes, 1, 2 or 4 hours, until a time of the day, while the computer is busy, while a program runs, or until you
   stop it.
3. **Stop keeping awake** ends it.

It also ends when the agent ends or the computer restarts. **Keep the display on too** leaves the screen on.

In a terminal: `dyno awake on --for 2h`, and `dyno awake off`. The command can also hold longer, up to 7 days (`--for 168h`).

### Sleep, hibernate and shut down

On the tab **Sleep and shut down** there are two ways:

- **When nobody uses the computer:** turn on **Act when idle**, choose after how long and what to do, and choose **Save rule**. Under
  "Not while" you say when Dyno shall wait, for example while sound plays or the processor is busy.
- **At a time of day:** turn on **Run timed actions** and choose **Add timed action**.

Hibernate is there on Windows and Linux. macOS decides by itself when to hibernate.

**Dyno warns you first.** A countdown runs, and you can stop it: with "Cancel" in the window or the menu of the icon, "Don't do it" in
the notification, or `dyno idle cancel` in a terminal. "Snooze" puts it off for a while. Moving the mouse also stops it when the rule
is the one for an idle computer.

> **Save your work before you leave.** When the time is up, Dyno goes ahead, also when the screen is dark or locked or another window
> covers the countdown. It uses the system's normal way and never forces it, so a program with unsaved work may stop a shutdown. Not
> every program does that. What isn't saved can be lost.

- **To shut down, and to hibernate on Linux, Dyno itself has to be running,** not only the agent, because it opens a window with the
  countdown. If Dyno isn't running or can't open a window, nothing happens, and the page says that the action was missed and why.
- **An action never comes late.** If its time passed while the computer slept or was off, Dyno leaves it out and says so. When Dyno runs
  and is only busy, it may begin up to 10 minutes late.
- **"Once" at 06:00, set in the afternoon,** means the next morning.

### Wake this computer at a time

1. On the tab **Schedule**, turn on **Turn on scheduled wake**. The same switch is in the settings, under **Waking computers**.
2. On macOS, and on Linux with the `.deb`, turn on [Administrator readings](#administrator-readings) too: there only the helper may set a
   wake. An AppImage has no helper, so it can't wake this computer.
3. Choose **Add schedule**. Set **Wake at** and **How often**. If you like, Dyno keeps the computer awake for a while afterwards, wakes
   other computers or lists the installed software.

A computer that is shut down is not woken. A wake that didn't happen is shown as missed and never made up for. After you quit Dyno, the
next wake may still come on macOS, and on Linux with the `.deb`, because the system has it already.

### Wake another computer

1. On the tab **Wake devices**, choose **Look for computers** or **Add by hand**.
2. Choose **Test** once while that computer sleeps. Dyno says whether it answered.
3. Wake it there, from the menu of the icon or with `dyno wake NAME`.

The other computer has to allow this. **This computer** on the same tab says whether this one can be woken, and what to change.

### Energy

The tab **Energy** estimates what the computer uses: how long it was on and asleep in the last 7, 30 or 90 days, times the watts and the
price that you enter in the settings, under **Energy**. Dyno counts only while it runs; the rest is "Not seen".

## Settings

Open them with `Cmd+,` on macOS or `Ctrl+,` on Windows and Linux. Changes are saved as you make them. The field at the top searches.
**Show advanced settings** at the bottom shows the rare ones.

| Section | What you set there |
| --- | --- |
| Appearance | Light or dark, contrast, how close things stand |
| Start at login | Whether Dyno starts when you log in |
| Logging | How much Dyno writes into its log, how much of it in a day, and for how many days it stays. The window logs at the new level at once, the agent when it starts the next time |
| Remove Paddock Dyno | macOS and AppImage only: takes away what Dyno set up in the system; [see below](#remove-dyno) |
| Updates | Whether Dyno looks for a newer version by itself; [its own chapter](#updates) |
| AI access | Whether an AI program may ask Dyno; [its own chapter](#ai-access) |
| Administrator readings | The helper; [its own chapter](#administrator-readings) |
| Disk health tool | Installs smartmontools, which reads the wear of drives, on Windows. On macOS and Linux install it yourself, for example with Homebrew or your package manager |
| Menu bar, Taskbar icons or Panel icons | What the icons show |
| Popup | What the popup shows, and in which order |
| Measuring and history | How often Dyno measures, and how long it keeps what. If you shorten the time, Dyno asks before it deletes older history |
| Online data | What Dyno fetches from the internet for the connections map |
| Address lookup | The web page that opens when you look up an address |
| Disk map | What a scan keeps, and whether maps are saved |
| Parallelism and cost | How much of the computer Dyno's long reads may use |
| Alerts | The limits for free space, temperature and long high CPU, and from when an icon shows an alert |
| Hardware and what is normal | How long Dyno learns, and what may raise an alarm |
| New programs | Whether Dyno watches for new programs |
| Keep awake | What counts as busy, and whether the screen stays on |
| Energy | Watts, price and currency |
| Waking computers | Whether Dyno may wake this computer and others |
| Plugins | Which [plugins](plugins.md) there are, and how each one is |

**How long the history is kept, if you change nothing:** every reading for 1 day, averages of a minute for 14 days, of 15 minutes for 90
days, of an hour for 2 years.

## Running with your own rights

Dyno runs with the rights of your account. It needs an administrator only to install: on Windows and for the Linux `.deb`, and on macOS
for the first start. What the system shows only to administrators says "Unavailable" with the reason.

### Administrator readings

The helper is a small program with administrator rights. It reads what your account can't. It is off until you turn it on.

1. Open the settings, **Administrator readings**.
2. Choose **Turn on administrator readings**.
3. The system asks for your permission: a password or Touch ID on macOS, a password on Linux, User Account Control on Windows. Windows
   says "unknown publisher", because Dyno isn't signed for Windows. That is expected.

**Turn off administrator readings** removes it again. The AppImage for Linux has no helper; the `.deb` has it.

What it can add (each only on some systems; the settings show those of yours):

<!-- helper-readings:start -->
- Every process of every account
- Per-program network traffic
- Disk health
- What is keeping the computer awake
- Login items and background tasks
- Firewall (pf) rules
- Temperature and energy readings
- Which program owns each socket and file
- Firewall (nft) rules
- Memory modules
<!-- helper-readings:end -->

| System | What it adds |
| --- | --- |
| Windows | All accounts' processes, network traffic of each program, disk health, what keeps the computer awake. It also installs the disk health tool when you ask |
| macOS | All accounts' processes, login items and background tasks, the rules of the packet filter, temperatures, fans and the energy of the processor. It also sets your scheduled wakes |
| Linux, only with the `.deb` | All accounts' processes, which program holds a socket or a file, the nftables rules, disk health, memory modules. It also sets your scheduled wakes |

**Who sees what:** the account that turned it on and administrators see everything. Any other account sees its own programs and those of
the system, and the rest as "Other users". The helper writes down every change that somebody asks for; **Show** in the
settings lists what it did. File contents and command lines never stand there.

## AI access

An AI program on this computer can ask Dyno how the computer is doing. It does that with MCP, the Model Context Protocol. This is off
until you turn it on, and nothing outside this computer can connect.

1. Open the settings, **AI access**, and turn it on.
2. Write the program's name under **New key for** and choose **Make key**.
3. Choose **Copy key**. The key is shown only this once.
4. Under **Connect a program** choose **Copy settings** and paste them into the AI program's file with settings, if that has `mcpServers`,
   as the one of Claude Desktop has. The full path of the command and the key you just made are in them. If the program asks for a command
   instead, choose **Copy command**, and give it the key as the variable `DYNO_MCP_KEY`.

A key is shown only once. If it is gone from the page, the copied settings say "PUT THE KEY HERE" in its place: put yours there, or make a
new one.

If the page shows no command, it says why and what to do. If the program `dyno` is missing, install Dyno again. On macOS move Dyno into the
folder Applications first. An AppImage lies in another place at every start, so unpack it once with the command that the page shows, and
start Dyno from the folder that comes of it.

An unpacked Dyno can't install updates itself: fetch the new AppImage and unpack it again. To remove it, first turn off "Start at login",
then choose **Quit and stop measuring**, and delete the folder.

Dyno has to be running, and its window may be closed. The line under the switch says the port on which Dyno listens and the file in
which a program can find that port.

**What a program may ask.** Each question has a switch of its own, and all of them are on:

| Question | What the program gets |
| --- | --- |
| System summary | The system, how long it has been on, processor, memory |
| CPU and memory | The load, on request of each core, and the use of memory |
| Disks | Size and free space, speed, and the health of drives |
| Top processes | The busiest programs, with name and number |
| Network summary | How much is received and sent, and how many connections there are |
| Alarms | The open alarms and the latest changes |
| History | One value over an hour, a day, a week or a month |
| Sensors | Temperatures, fans, battery, graphics |
| Power state | Whether Dyno keeps the computer awake |
| Wake-on-LAN computers | The computers that you saved |

It never gets command lines, the names of accounts, the paths of programs, the computer's name or network addresses. Names that you gave
yourself, for example to a drive or a rule, are passed on.

**What a program may change.** Two things, and only after you allow each: **Wake a computer** and **Keep the computer awake** (at most 12
hours). It can never put the computer to sleep, shut it down or end a program.

**What was asked** lists the last 500 questions since Dyno was opened: when, who and what, but not the answer. **Revoke...** ends a key
at once.

## Searching the web and VirusTotal

- **Search the web** shows you the text first, without private details. Change it if you like. Nothing leaves the computer until you
  choose **Search**; then your browser opens.
- **Search file hash on VirusTotal** computes a fingerprint of the file on your computer (SHA-256). **Open VirusTotal** opens the page
  for that fingerprint in your browser. The file itself is never sent.

## In a terminal

`dyno` answers the same questions in a terminal or a script. Dyno, or at least its agent, has to be running.

```sh
dyno status                        # how the computer is doing
dyno why-slow                      # what slows it down
dyno top --by memory -n 5          # the five apps with the most memory
dyno alarms                        # what needs attention
dyno snapshot > now.json           # everything measured now, with every process
```

Two snapshots are the way to compare the processes of two moments: the window has no page for that. All commands, and how to make
`dyno` known to your terminal: [cli.md](cli.md).

## When something goes wrong

| What you see | What to do |
| --- | --- |
| A page says that it couldn't read something | Read the reason, then choose **Try again** |
| "Agent stopped", or no page has values | Wait a minute: Dyno starts the agent again by itself. If it doesn't come back, click the fault at the bottom right: it says why and offers **Try again** |
| There is a gap in the history after a restart | Dyno didn't run in that time. Turn on [Start at login](#close-quit-and-start-at-login) |
| A value says "Unavailable" or `?` | Rest the mouse on it. The reason is often that the computer has no such part, or that only an administrator may see it |
| Windows: a process shows no details, or Dyno can't say who locks a file | Dyno can't read these on Windows yet |
| Windows: I can't find the icon | It is behind the arrow ^ of the taskbar. Drag it out |
| A message went away before you read it | Open the page [Past messages](#past-messages) |
| Linux: there is no icon | The desktop has to show such icons; see [linux.md](linux.md#panel-icons) |
| An update couldn't be installed | The page **Updates** in the settings says why and what helps. Your version stays; see [Updates](#updates) |
| macOS: the agent doesn't come back after an update | See [macos.md](macos.md#after-an-update) |
| A planned sleep didn't come | Look at **Power > Sleep and shut down**: it says why. Often Dyno wasn't running; see [Power](#power-keep-awake-sleep-and-wake) |
| Dyno stopped because of a fault | At the next start it asks how to go on. If it keeps happening, choose **Open in safe mode**: Dyno then uses its original settings and windows. Yours are kept. **Restart as usual** in the menu goes back to them |
| `dyno` says "Dyno is not running" | Open Dyno |
| `dyno` refuses the data folder, or doesn't find the agent with `sudo` | Run it as yourself, without `sudo`. If the message says that others can write in the folder, take that right away: `chmod go-w <folder>` |
| macOS: Dyno refuses a data folder on another drive | "Ignore ownership on this volume" is on for that drive. Turn it off in the Finder's information window, or name another folder with `PADDOCK_DYNO_DATA_DIR` |

**To report a problem,** choose **Help > Report a problem...**, look at what the report contains and choose **Save report...**. Dyno sends
nothing; you decide who gets the file.

## Files and logs

| | macOS | Windows | Linux |
| --- | --- | --- | --- |
| History and settings | `~/Library/Application Support/Paddock Dyno/agent` | `%LOCALAPPDATA%\Paddock Dyno\agent` | `~/.local/share/paddock-dyno/agent` |
| Logs of the window | `~/Library/Logs/Paddock Dyno` | `%LOCALAPPDATA%\Paddock Dyno\logs` | `~/.local/state/paddock-dyno/logs` |
| Logs of the agent | `~/Library/Logs/Paddock Dyno/agent` | `%LOCALAPPDATA%\Paddock Dyno\logs\agent` | `~/.local/state/paddock-dyno/logs/agent` |

The history is `dyno.db`, the settings are `settings.json`. There is one log file for each day; how long they stay is in the settings under
**Logging**. The logs hold no file contents and no
command lines.

After a change under **Logging**, start the agent again so that it logs the same way: choose **Quit and stop measuring** in Dyno's menu and
open Dyno once more. Without that, an agent that was waiting while Dyno's own one ran takes over only the new level, not the size and the
number of days.

## Remove Dyno

Your history and settings stay on the computer, in the folders above.

- **Windows:** uninstall Paddock Dyno in the system's settings, under Apps.
- **macOS:** open the settings, **Remove Paddock Dyno**, and choose **Prepare removal...**. Dyno then no longer starts at login, its helper
  goes, for which macOS may ask for your password, and the agent stops last. If something is still there, the page names it with the
  reason, and **Try again** goes on. Then choose **Quit** and move the app to the Bin.
- **Linux, `.deb`:** see [linux.md](linux.md#removing-dyno).
- **Linux, AppImage:** the same as on macOS, then delete the file.
