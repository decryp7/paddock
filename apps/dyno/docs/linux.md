# Dyno on Linux

Dyno runs on desktop Linux with systemd, on x86-64. The packages are made for Ubuntu 22.04, Debian 12 and newer (glibc 2.35 or newer).

## Install

There are two packages:

| Package | For whom |
| --- | --- |
| `Paddock Dyno…_amd64.deb` | Debian, Ubuntu and their relatives. It has the command `dyno` and the helper for Administrator readings |
| `Paddock Dyno…_amd64.AppImage` | Other systems. It has no helper |

**The `.deb`:**

```sh
sudo apt remove dyno                                  # only when the earlier Dyno (1.x) is installed; end it first, see below
sudo apt install "./<name of the file>.deb"
```

If the earlier Dyno is installed, first turn off "Start Dyno at login" in it and choose "Quit and stop measuring". Otherwise it goes on in
the background until you log out. Then remove its package. Both packages hold `/usr/bin/dyno`, so the new one says `Conflicts: dyno`. Your
measurements and settings stay in your home folder, and the new Dyno copies them at its first start.

`apt` brings `libgcc-s1`, `libxcb1`, `libxkbcommon0` and `libxkbcommon-x11-0`. It also recommends a Vulkan driver
(`mesa-vulkan-drivers`), which draws the window, and `polkitd` and `pkexec`, which ask for your password when you turn on
Administrator readings.

**The AppImage:** allow it to run (`chmod +x <file>`) and open it. It uses the libraries and the Vulkan driver of your system.

## Start at login

It is off until you turn it on: settings, **Start at login**, **Open Paddock Dyno when you log in**. No administrator is needed.

**The AppImage** sets up no systemd unit, because its programs are only there while it is open. With the switch on, Dyno itself opens when
you log in. It measures only while it is open. `paddock-dyno-agent service install` refuses there and says why. After you moved or renamed
the file, open Dyno once: then the start at login knows the new place. An entry that you removed or switched off yourself stays as it is.

**The `.deb`** also installs a systemd **user** unit and enables it:
`~/.config/systemd/user/paddock-dyno-agent.service` (`Restart=always`, `RestartSec=5`, `Nice=10`, `CPUWeight=20`,
`IOSchedulingClass=best-effort`, `IOSchedulingPriority=7`, `MemoryHigh=256M`).

- **If you switched the unit off yourself** (`systemctl --user disable paddock-dyno-agent`), Dyno leaves it off and names the command that
  switches it on.
- **A unit that you stopped** stays stopped until Dyno starts the next time.
- **When you log out,** the agent ends with your last session and starts again at the next login. To go on measuring when nobody is logged
  in, run `loginctl enable-linger $USER` once. That is your decision; Dyno never does it.
- **Without systemd** Dyno starts the agent itself, and it ends with your session.

## Panel icons

The desktop has to show such icons. KDE does. GNOME needs the extension AppIndicator (package `gnome-shell-extension-appindicator`):
install it, switch it on, and Dyno's icons appear.

While no icon can be shown, the settings under **Panel icons** say so, Dyno opens its window when you log in, and closing the last window
quits Dyno. A click on the icon opens Dyno's window. Which click opens the menu is decided by the panel.

## Check that it runs

```sh
dyno agent status                                           # running: pid …, version …, protocol …
dyno agent service status                                   # installed, running
systemctl --user status paddock-dyno-agent                  # active (running)
journalctl --user -u paddock-dyno-agent -f                  # the agent's output
dyno agent once | head -30                                  # one measurement as JSON
dyno agent bench 25 processes                               # Dyno's own CPU (share of ONE core) and memory
```

The `.deb` puts `dyno` on your `PATH`. The AppImage has it inside, but a terminal doesn't find it there, and it has no unit
for the two commands of systemd.

## What Dyno can see and do

- Sensors: sysinfo plus PSI (`/proc/pressure`), `/proc/diskstats`, hwmon temperatures and fans, GPU where exposed.
- Process details from `/proc` (command line, working directory, open files, autostart origin) for your own processes. With
  `hidepid=0` system processes are listed one by one and other accounts' processes are one **Other users** row; both show name, owner and CPU, and their path and disk I/O are *Unavailable* (see "What Dyno can read without root" below).
- Network traffic per program: cumulative TCP bytes per socket from the kernel's `sock_diag` (`tcp_info`, kernel 4.1 or later, any
  user may ask) matched to programs through `/proc/<pid>/fd`. Other users' programs are not attributed without root; UDP has no
  byte counters; bytes of a connection that closed between two reads are not counted. Without netlink access the Network page says so.
- Startup list: XDG autostart entries and systemd user units.
- On Linux sysinfo lists threads as processes; Dyno filters them and never signals a thread id as a process.

## After updating Dyno

How to look for a newer version and install it from inside Dyno: [Updates](user-guide.md#updates). You need nothing else afterwards: the
agent starts again with the new version by itself.

- **The `.deb`:** the system asks for an administrator's password, and its own package program installs the new package. That needs
  `pkexec` and a desktop that can ask. Without them, download the new package and install it as you did the first time. If the system is
  just installing something else, wait and try again.
- **The AppImage:** the new file takes the place of the old one, under the same name and in the same folder. If you may not change that
  folder, Dyno says so: quit Dyno, move the file to your home folder and start it from there.
- **If you moved the AppImage** or gave it another name, open it once from its new place. The start at login then knows it.

## Logs and files

The history and settings are in `~/.local/share/paddock-dyno/agent` (`dyno.db`, `settings.json`). The logs are in
`~/.local/state/paddock-dyno/logs`, one file for each day; those of the agent are in the folder `agent` there. What the agent prints when
systemd starts it is in the user journal.

## What Dyno can read without root

No helper runs until you turn on Administrator readings. The `.deb` brings `paddock-dyno-helper.service` switched off, with a polkit rule; the
AppImage has no helper. With `hidepid=0` (the default) `/proc` gives CPU and owner for every
process (memory for other accounts' processes is resident memory only, which overstates shared memory, so it says *Unavailable* with that reason); disk I/O and the program path need ptrace rights, so for system processes and other accounts they say *Unavailable: Linux
shows this only for your own processes*. System processes (uid below `UID_MIN` in `/etc/login.defs`, default 1000) are listed one
by one; other accounts' processes are one **Other users** row with the number of processes and CPU. With `hidepid=1` or `2` the
list says in one line that the system hides other accounts' processes. The details of the memory modules (DMI) need root and say so.

## Benchmarks (ADR 0030, work package B2)

The benchmark runner (`paddock-dyno-bench`) is started on a click, never on its own. On Linux with a systemd user manager it runs as a
named transient unit, outside the agent's cgroup and nice value, so its result is the machine's speed and not the agent's
lowered share:

```
systemd-run --user --unit=paddock-dyno-bench-<run id>-<kind> --collect --wait --pipe --service-type=exec -- paddock-dyno-bench <kind> ... --wait-go
```

- Cancel, "Not responding" Cancel, a safety stop (the computer switched to battery without consent) and the agent's shutdown all
  run `systemctl --user stop paddock-dyno-bench-<run id>-<kind>.service`; killing the `systemd-run` client would leave the unit running.
- Before the runner measures, the agent writes the unit's name and `InvocationID` to `bench-units.json` beside the benchmark
  history and then writes `go` on the runner's stdin. On its next start the agent stops a `paddock-dyno-bench-*` unit only if a record
  has its name and its InvocationID (rule 53: a reused name could be someone else's unit); any other is left alone and logged.
- Without a user manager the runner is an ordinary supervised child of the agent, and the run records "limited: nice 10, memory
  limit 256 MiB" and is shown as low confidence.

Verified on a real systemd (Ubuntu 24.04 arm64, systemd user manager, OrbStack test machine `paddock-gate-arm`, 2026-11-03; the
agent side was run at nice 10 to show the unit does not inherit it):

| Check | Result |
|---|---|
| Nice value and memory limit of the unit | `Nice=0`, `MemoryHigh=infinity`, `MemoryMax=infinity` (shown by `systemctl show`); the runner sees `nice 0` and `memory.high = max` from inside |
| `--pipe`, stdin `go` and the InvocationID | The runner printed nothing before `go`; `go` written to the client's stdin reached it; `systemctl --user show -p InvocationID --value` returned a 32-digit id while the unit ran |
| Cancel on an all-core burner (8 busy loops) | `systemctl --user stop` took 7 ms by hand; `ProcessLauncher::run` returned in under 2 s after the decision; no process left, unit inactive |
| Restart cleanup | A recorded leftover unit was stopped; a unit with the same prefix and a foreign InvocationID stayed running; the records were forgotten |

These are `crates/dyno-agent/tests/bench_units.rs` (a scripted runner, no benchmark work). They are `#[ignore]`d in a plain
`cargo test` and FAIL without a user manager (never a silent pass). No CI container has a user manager, so CI does not run them. The check
`cargo test -p dyno-agent --test bench_units -- --ignored --test-threads=1` is run by hand on a Linux machine with a user session before a Dyno tag (`docs/releasing.md`, step 2c). On a headless machine start the manager first
(`sudo loginctl enable-linger $USER`, then `XDG_RUNTIME_DIR=/run/user/$(id -u)`). Unit tests of the pure parts (command
lines, parsers, cleanup decisions) are in `dyno_core::bench::unit`, and the agent's logic runs against a scripted child.
`LINUX_UNITS_VERIFIED` in `bench.rs` switches the unit mode off in one place if it ever has to be.

## Removing Dyno

**The AppImage:** open the settings, **Remove Paddock Dyno**, and choose **Prepare removal...**. Dyno turns off its start at login and stops its
agent. Then choose **Quit** and delete the file.

**The `.deb`:**

1. If you turned on Administrator readings, turn them off in the settings.
2. Turn off **Open Paddock Dyno when you log in** and quit Dyno.
3. `sudo apt remove paddock-dyno`. (`sudo apt remove dyno` removes the earlier Dyno, not this one.)

Your history and settings stay in your home folder. `sudo apt purge paddock-dyno` also removes what the helper kept, not your history.

## What was tested where

CI's Linux job builds Dyno and tests it against a real `/proc` and `/sys`. The start at login, the icon in the panel and the packages need
a real desktop; [testing-manual.md](testing-manual.md) has the steps.
