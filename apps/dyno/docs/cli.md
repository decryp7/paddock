# The `dyno` command

`dyno` talks to the running Dyno agent over the same local protocol as the app (ADR 0014): it reads `agent.json` in the data folder
(`PADDOCK_DYNO_DATA_DIR`, else `%LOCALAPPDATA%\Paddock Dyno\agent`, `~/Library/Application Support/Paddock Dyno/agent` or `~/.local/share/paddock-dyno/agent`), connects with the
per-launch token and asks the same requests. It never links the platform adapters, so it is small. The `awake`, `idle`, `wake` and `wake-schedule` commands ask the agent to act, and the agent validates each request ([ADR 0032](adr/0032-power-keep-awake-wake-on-lan-idle-actions-energy.md)). The agent binary's own `paddock-dyno-agent stop` and `paddock-dyno-agent service install|uninstall` act too: they stop the agent or register it to start at login. Build it with `cargo build -p dyno-cli` (the binary is named `dyno`).

## Installing and putting it on your PATH

The packages bring `dyno` next to the app. Dyno never edits your `PATH`, your shell profile or system folders for you. Here is how to do it
yourself, once:

| OS | Where it lands | Putting it on PATH |
| --- | --- | --- |
| Linux (`.deb`) | `/usr/bin/dyno` | Nothing to do: `/usr/bin` is already on PATH |
| macOS | `Paddock Dyno.app/Contents/MacOS/dyno` | `sudo ln -s /Applications/Paddock\ Dyno.app/Contents/MacOS/dyno /usr/local/bin/dyno`, or add `export PATH="$PATH:/Applications/Paddock Dyno.app/Contents/MacOS"` to `~/.zshrc` |
| Windows (installer) | `C:\Program Files\Paddock Dyno\dyno.exe` | Settings, System, About, Advanced system settings, Environment Variables: add that folder to your user `Path`; or run `dyno.exe` by its full path |

The AppImage has `dyno` inside, but nothing puts it on your `PATH`.

**If you had Dyno 1.1.0 on macOS or Windows:** its command is called `dyno` too. An old link in `/usr/local/bin` or an old entry in `PATH`
still starts that one, and it asks the earlier Dyno. Change the link or the entry to the folder in the table.

## Commands

| Command | What it does |
| --- | --- |
| `dyno status [--json]` | CPU, memory and pressure, swap, disks, network, battery, uptime, Dyno's own cost |
| `dyno why-slow [--json]` | The diagnosis: headline, causes with confidence, who is involved, what you could do |
| `dyno top [--by cpu\|memory] [-n N] [--json]` | The busiest apps (default CPU, 10 rows) |
| `dyno alarms [--all] [--json]` | Alarms that need attention (`--all` includes shelved ones) |
| `dyno snapshot` | Everything measured now, with every process, as JSON. Nothing is stored |
| `dyno counters list [OBJECT] [--json]` | The performance counter objects, or one object's counters and instances |
| `dyno counters search WORDS... [--json]` | Counters matching all the words |
| `dyno counters get PATH... [--json]` | Reads counters now; paths look like `\Memory\Free` or `\Network Interface(en0)\Bytes Sent`. Rates are read twice a second apart |
| `dyno awake [on\|off\|status] [--for 90m\|2h] [--until 18:30] [--busy cpu,network,disk] [--while-pid N] [--display]` | Keeps the computer awake; `on` without `--for` or `--until` lasts until `awake off` |
| `dyno idle [status\|cancel\|snooze MIN]` | The sleep and shut-down rules: what they wait for; cancels a countdown or snoozes it for 1 to 1440 minutes |
| `dyno wake NAME\|ADDRESS [--test] [--json]` | Wakes a saved computer with Wake-on-LAN; `--test` waits for it to answer |
| `dyno wake-schedule list\|add NAME --at 07:30 [--repeat once\|daily\|weekdays\|weekends] [--stay 30m] [--device NAME]... [--job software]\|cancel NAME\|ID` | Lists, adds or cancels scheduled wakes of this computer; `--stay` keeps it awake after the wake, `--device` wakes saved computers too, `--job software` lists the installed software |
| `dyno agent COMMAND...` | The agent's own commands (`--version`, `status`, `stop`, `once`, `service install\|uninstall\|status\|ensure`); on Windows the agent program has no console, so this shows its output and exit code |
| `dyno mcp` | Speaks MCP on stdin and stdout for a host (key in `DYNO_MCP_KEY`; Dyno must be open) |

`--json` output is data in camelCase, the same shapes as the app's contract (`status` and `top` have their own small stable shapes).
Human output has no command lines or file contents.

## Exit codes

`0` done, `1` failed (the message says why), `2` wrong usage, `3` this `dyno` and the running Dyno speak different
protocol versions (update the older one), `4` Dyno is not running.
