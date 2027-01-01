# paddock-run

Runs one command (a build, a test run, a typed tool) and says what became of it. The command keeps its output, its exit code and its
signals. Beside it there are a run log, a hang detector, an optional time limit, a record of the programs it started, and a troubleshooting
log. Nothing queues; each step that compiles or runs tests waits while the machine is full ([below](#the-short-wait)).

The crate knows nothing of the project around it. Its names, its look at the name it was called by and what each name does are all here; what
a project or a machine knows comes in through `program::Around`.

## One program, several names

A program that calls `paddock_run::program::named` first thing in `main` answers to several names:

| Called as | It is |
| --- | --- |
| `cargo`, `npm`, `npx`, `node`, `git`, `playwright`, `ng` | the front of that tool: it finds the real one further along `PATH` and runs it |
| `run` | the program described here |
| anything else | itself; a developer tool hands its subcommand `run` to `program::command_line` |

This look comes before anything else the program does: no repository, no settings, no log. In Paddock the program is `./dev`; the
smallest one is [src/bin/run.rs](src/bin/run.rs), a `main` of a few lines, which another project can use as it is:

```rust
fn main() {
    let argv: Vec<_> = std::env::args_os().collect();
    if let Some(code) = paddock_run::program::named(&argv) {
        paddock_run::program::leave(code);
    }
    // what the program is under its own name
}
```

`Around` says how a person calls it (`./dev run`), the state folder, the folder of the run logs, earlier state folders whose history goes on,
and variables the command gets on top of the caller's own. Its default is a program that stands alone.

## Command line

```sh
run [--name NAME] [--low] [--max-wait TIME | --no-wait] [--threads N] [--no-copy] [--run-max TIME] [--stall TIME] [--verbose] [--log-file FILE] -- <command...>
run dir                      # the state folder
run front install <dir> [<tool>...] [--rules <checkout>] [--landed <commit>]   # links that run cargo, npm, ... through this program
run front remove <dir>       # takes them away again
run rules status             # which command rules hold for a coding agent here, and what nobody sees
run hook pre-tool-use        # the hook of Claude Code: judges one call from standard input
```

`TIME` is `90s`, `30m`, `2h` or `1h30m`; a plain number is seconds. The variable `DEVKIT_RUN_STALL` takes the same; the settings of
[the short wait](#the-short-wait) are plain numbers.

The two dashes are required: what stands behind them belongs to the command and is never read as an option. `--name` names the folder of the
run log (else the command's program does); `--low` lowers the command's priority; it sets no job or thread number, so every tool uses its own
default and a variable the caller set reaches the command as it is. The options of the former queue (`--high`, `--queue-max`, ...) are
accepted, named as without effect, and will go.

**Exit codes.** The command's own, and for `run`'s own endings: 64 usage, 77 refused by a command rule, 78 refused (a build folder inside the home folder), 80 ended at
`--run-max`, 81 hung, 126/127 the command could not be started, 129/130/143 stopped by SIGHUP/SIGINT/SIGTERM. A command can return these too:
the failure line on standard error and the end record tell them apart. A
stop is passed on to the command and what it started, which have 10 s to end by themselves; then, and at any limit at once, all of it is
ended. So is a program that hid from the step (a session of its own) and does not hear the stop, with all below it, if it ran when the stop came.
One limit on macOS and Linux: a program first started after the stop that hides and whose parents end before it is not found, since nothing leads
to it any more; on Windows the step's job ends it too. What a command leaves running in its group after a failure is ended too. Windows keeps the full 32 bits (an NTSTATUS crash never becomes 0);
elsewhere it is the low byte, and a non-zero code whose low byte is 0 becomes 1. An argument that is not valid text is refused with 64, because it could not be passed on unchanged.

## The run log

`<runs>/<name>/<start>-<command>.log` holds the command's standard output and standard error as they came, with secrets masked. Its path is
printed first and a summary (exit code, seconds, ran or hung) last. The last line is the end record, one JSON object that `capture::read_end`
reads; a log without one was cut short. The command waits for the log's disk, so nothing of its output is lost. `--no-copy` keeps no
output and still writes the end record. The logs have no size limit; once a
day a run removes those that nobody has written to for 14 days, the troubleshooting log's days among them.

**Secrets.** Everything written to disk is of the type `Safe`, which only the masker makes: values of variables whose names say secret,
known token shapes, and passwords in addresses and options are `***`.

## The hang detector

A command whose whole process tree writes nothing, uses no CPU and does no I/O for the limit is ended, tree and all (exit 81). It detects a hang
and is never a speed limit. `--stall TIME` or `DEVKIT_RUN_STALL` sets it, 0 turns it off, and without either it is
`step_silence_min` of the repository's settings, 30 minutes. A paused program is not hung.

A command that was told to end and doesn't, for example one that hangs in the system on a dead disk, is named after 10 s. When nothing has moved for
5 minutes, the step is over with the result that it has anyway, and its last lines and the record say who may still run.

"The step's output was still held open when the step was over": a program that the step left behind still holds the pipe of its output, so the
command's last lines may be missing. On Windows a program that prints nothing can cause it, too: it usually inherits the command's output, even when its
own output is closed.

Known gap: when our own watch over a step fails (a line says so), the step goes on with its time limit, a stop and the judge. Until its end it
has no limit for silence, and time in which its output waited for us counts for the time limit.

**The judge** (`src/launch/judge.rs`) looks at a step that is recorded: once a second, and with slow looks less often: it waits up to 10 seconds
between two of them, and the look itself comes on top. It calls a step stuck after 30 minutes without output, processor time, reading or
writing, or after 15 minutes of processor time without the others. Time that nobody saw is taken back from a silence, so a machine that
slept is no silence. Today it only reports, in one line and in the record. What it does not see:

- a command without a record, which is the normal case on a developer's machine: only the limit above holds there;
- work outside the step's own programs, such as a compile behind the cache's server: it looks like a silence;
- a wait for another lock than cargo's: a silence too. While cargo waits for its lock, nothing else of the step is called stuck;
- a program it cannot read, such as one of another user: while that one runs, a silence of the others is not known;
- output that nobody takes: the step is excused, and no line can say so.

The record says "alive" when less than 30 minutes have passed since the last sign of life, or since the start, and at least one look could
read the step; how many could stands beside it. So a step that stood still for all of its 20 minutes is "alive" too. Otherwise it is not known,
and after 33 minutes a line says so.

A program that is paused anywhere in the step excuses a silence, and when that lasts for the whole limit without a break, one line says so. On
Windows we do not ask whether a program is paused (it could be read from the wait reason "Suspended" of its threads): there it is a silence.

## How long the disk takes

While a step is recorded, a small file is written and flushed about every 5 seconds beside the record (`src/launch/disk.rs`), on a thread of its own.
Each reading of the machine says the longest answer since the one before, or for how long there has been none. The time holds the wait for a
processor too, so on a machine that is full it says less about the disk. What it does not say:

- when the step ends while a test has no answer, the time after the last reading is not in the record;
- another disk than that of the record's folder is not tested;
- the free room of the disk is asked in the same thread. While the disk does not answer, the reading has no free room and says how long that lasts;
- a disk that hangs in a flush may keep the launcher's process in the system after the step has ended, until the disk answers. That is not tried;
- the step's own log (`LogFile`) and the record are written without a flush, by other threads. Whether such a write hangs together with
  the flush is not tried either.

## The front of a tool

`run front install <dir>` writes the links (copies on Windows) and never replaces a file it did not write. Nothing puts `<dir>` on a `PATH`
by itself: put it first to use the front, take it off to stop. A typed command behaves as if the front were not there, and the front says
nothing of its own. Where this machine records commands (`record = true` in its `config.toml`), a typed command is kept with its masked line,
its time and its exit code, never its output; of git only the subcommand. A bare word behind a script (`node app.js <word>`) is kept too: no
program can know what it means, so give a script its secrets in variables.

- **On macOS and Linux the front becomes the tool** (`exec`): the same process, so the terminal, signals, job control, an ignored signal
  (`nohup`), a closed input, the name it was called by and the exit status are the tool's own. Stopping the front is stopping the tool.
- **On Windows it waits for the tool** in the same console, leaves a Ctrl-C to it and ends with its exit code. A front that is killed leaves
  its tool running there.
- **The record can never stop the command, nor hold its start.** A small process beside it, which belongs to nobody, waits for its end and writes the
  record; `ps` shows it as the bare name of the tool. So a search by name (`pkill node`) finds it as well as the tool, and a search by the
  words of the command (`pkill -f server.js`) finds the tool alone. When the record fails, or the disk does not answer, the command is not on
  record; the troubleshooting log says so where it can, and `front::coverage` counts it for a view. Where the system gives no such process,
  the lines are written before the tool starts, which then waits 5 s at most for each.
- **On Windows the record is a thread of the front.** When the tool has ended and something is not written yet, the front waits for it, 5 s at
  most, of which the last second is for the line about a record that is late; usually all is written by then, and nothing waits. A
  Ctrl-C does not shorten this.
- **A line that the troubleshooting log may lack is said** in one line on standard error, with the reason: a command that a rule refused, that no
  rule judged, that is not recorded, or whose record is missing or lacks its end, which a view then does not count. On macOS and Linux only the first is
  said, and whatever is written without the process beside the command: after that the screen is the tool's, and a lost line stays unsaid.
  Lines about the record's own work (its start, a warning about a setting) can be lost without a word on every system.
- On Linux the exit code of a command is known from kernel 6.15 on; before that its record has no end, and the view counts it
  as one without its exit code, not as a missing one.
- Nothing ends a typed command: no hang detector, no time limit, no clean-up of what it leaves running.
- Where nothing is recorded, the tool runs with nothing beside it.
- **No record of a command that only asks:** `cargo metadata` with `--locked`, `--frozen` or `--no-deps`; `cargo tree` with `--locked` or `--frozen`; `cargo hakari verify`
  and `cargo hakari generate --diff`; the version of cargo, nextest, cargo-xwin and node. Most records here were of them. The table is
  `src/front/questions.rs`; what isn't in it is on record. The command rules hold for a question too, nobody counts them, and
  `front::coverage` names them. A failed one leaves no record either: its message is on the caller's screen.
- `git` has a front only when it is named (`run front install <dir> cargo git`): each call would cost about 7 ms
  ([measured](../../docs/benchmarks.md#what-the-front-adds-to-a-typed-command-2026-12-24-featrun-land)). Without one nothing sees a typed
  `git`, nor one that a script starts: `front::coverage` names every tool for which that is so.
- Below a running step the real tool runs at once, unrecorded: it is part of that step.
- `DEVKIT_FRONT=off`, or a file `.devkit-front-off` in the project folder or above it up to the `.git` root, turns the recording off;
  so does one that cannot be looked at. The command rules still hold.

### Installing and renewing it

- **Program and rules change together or not at all.** One install works at a time (a lock beside the folder, `<dir>.lock`). It copies the
  program beside the old one, asks the copy two samples by the new rules (one harmless, one forbidden), switches the names of the tools to it
  and then renames the rules into force. If a step fails, the old names and rules hold again and the message says what to do. The old program is deleted
  last; one that Windows still runs is named and goes with the next install.
- **An install that is killed half way** can leave the new program beside the old rules. That never allows more than before: it judges by
  them, and refuses everything when it does not understand them. `run rules status` names it, and the repair line or the next `--landed` install ends it.
- **A checkout installs what it holds,** so the install says which commit the program is from and whether the default branch has gone on
  since. `run rules status` compares again and names the next step: one line for what is damaged, another one, with the git steps, for what is old.
- **An agent's shell cannot install or remove** in `~/.devkit/front`, the folder that every session uses. This is against mistakes and no
  wall. `--landed <commit>` is for the program that lands a change on the default branch; it also writes down which commit the program is from.

## Command rules for a coding agent

A repository can say in `.agent-commands.toml` which commands a coding agent must not run, for example a force push. The file is read from the
default branch of `origin`, never from a working tree, and its copy in the common git folder (`devkit/agent-commands.toml`) is what holds, so no
branch can change the rules and an old worktree has the new ones. `run front install <dir> --rules <checkout>` writes that copy.

- **Two places ask the same rules.** The front of a tool asks them for the command it stands before, also when a script starts it; `git` has none
  there. The hook asks them for the text of a shell line and the path of a file that is written, before anything runs. Claude Code's
  `Monitor` runs a shell line too: its name belongs in the hook's `matcher`. All rules hold for it but `no-unbounded-wait`, since waiting is
  what it is for.
- **Only an agent is judged,** known by `CLAUDE_CODE_CHILD_SESSION`. A person's terminal is never refused.
- **A refusal** names the rule, the reason and what to do instead. The front ends with 77 and starts nothing.
- **Not known is refused by the hook:** no copy, a damaged one, a call without its command or path, or a line that cannot be read. A line
  counts as not read when `sudo`, `timeout`, a shell or another program that starts one has an option that `src/rules/starters.rs` does not
  list. The front stands before a person's tools too, so it lets such a command run and says so, to the agent in one line on
  the error output and in the troubleshooting log. A repository with no copy has no rules for it, and it says nothing.
- A rule is `built-in` (code in `src/rules`, switched on by its id), `arguments` (a tool and the words it starts with), `pipe-into` or
  `wrapped-by`. The file gives each its `instead`.

It guards against mistakes and is no wall: `run rules status` lists what nobody sees, says when the rules or the program are not those of the
default branch, and whether the settings call the hook. It ends with 1 when something is not in place.

This entry in the settings of Claude Code (2.1.314 or newer) calls the hook. `<home>` is your home folder. A program that is missing, empty or
crashes refuses too:

```json
{"hooks": {"PreToolUse": [{"matcher": "Bash|Monitor|Edit|Write|NotebookEdit", "hooks": [{"type": "command", "timeout": 10, "onFailure": "block",
  "command": "f='<home>/.devkit/front/run'; [ -x \"$f\" ] && [ -s \"$f\" ] && \"$f\" hook pre-tool-use && exit 0; echo \"$f is missing or does not work: install it again\" >&2; exit 2"}]}]}}
```

## The short wait

Each step that compiles or runs tests waits while the machine is full, and then starts. A step that does neither never waits, and nothing below
a step that has waited waits again.

- **The rule:** look at the processors, pause 1 to 5 seconds (a random time), look again, and start when both looks found room. So a calm
  machine costs a few seconds for each such step.
- **Full** means that less than 5 % of the processor time was idle: over a quarter of a second, and when that finds none, over 3 seconds. A
  figure that cannot be read holds nobody up. The free memory is only shown (`run --look`).
- **No line.** Programs know nothing of each other and share no folder for this. The random pause keeps two that look at the same moment
  from starting at the same moment; now and then two start together all the same. Of the steps that one program runs side by side, such as
  the rows of a push, one looks at a time, so each sees what the one before it brought.
- **The longest wait is 10 minutes.** Then the step starts with one thread and a warning. It is never
  refused. Cargo's own build commands, `cargo xwin`, `nextest`, `vitest` and `playwright` take the number of threads as an option; anything
  else (`cargo fuzz build`) starts as it is, and the warning says "threads unchanged".
- While it waits it says once a minute what is in the way and which steps run. At the end it says how long it waited and why.

Options: `--max-wait <time>`, `--no-wait`, `--threads <n>`. `run --look` only answers: exit code 0 yes, 1 no, 2 not measured.

| `config.toml` | Variable | Default |
| --- | --- | --- |
| `wait_idle` | `DEVKIT_RUN_WAIT_IDLE` | 5 (percent of the processor time) |
| `wait_look` | `DEVKIT_RUN_WAIT_LOOK` | 3 (seconds) |
| `wait_pause` | `DEVKIT_RUN_WAIT_PAUSE` | 5 (seconds: the longest pause; the shortest is a fifth of it) |
| `wait_max` | `DEVKIT_RUN_WAIT_MAX` | 600 (seconds; 0: no wait) |

## Where things are

| | macOS | Linux | Windows |
| --- | --- | --- | --- |
| settings, `config.toml` in | `~/Library/Application Support/devkit-run` | `$XDG_CONFIG_HOME/devkit-run`, else `~/.config/devkit-run` | `%APPDATA%\devkit-run` |
| state folder, by default | `~/Library/Application Support/devkit-run` | `$XDG_STATE_HOME/devkit-run`, else `~/.local/state/devkit-run` | `%LOCALAPPDATA%\devkit-run` |

The keys of `config.toml` stand before the first table: `dir = "/absolute/folder"` is the state folder, `record = true` keeps the record of
this machine's own commands (off without it), and the numbers of [the short wait](#the-short-wait). A Windows path is easiest in single quotes: `dir = 'D:\state'`.

The state folder is the first of `DEVKIT_RUN_DIR`, `dir` in `config.toml`, the one the program around the crate names, and the default above;
`run dir` prints it. It holds the history of how long commands took, the marks of running steps and the troubleshooting log
(`logs/run.<day>.log`, CLEF). The run logs are in `DEVKIT_RUN_LOGS`, else where the program around it says, else in `runs` below the state
folder. A process without `HOME` finds its home through the user database.

**As root there is no orphan guard,** which is so in the Linux containers of our CI: that was decided
([ADR 0076](../../docs/adr/amendments/0076-orphan-guardian-2026-11-09.md)). When `run` or `./dev ci step` itself is killed there, the programs
of its step go on until the container ends. Neither says so on the screen, since `ci step` passes a command's output on as it is. A run
writes "The orphan guard is off" with the reason into its troubleshooting log; a `ci step` that has none says it nowhere but here.

## Variables

| Variable | Meaning |
| --- | --- |
| `DEVKIT_RUN_DIR`, `DEVKIT_RUN_LOGS`, `DEVKIT_RUN_LOG_FILE` | the state folder, the run logs, the troubleshooting log |
| `DEVKIT_RUN_STALL` | the hang detector's limit in seconds, 0 for none |
| `DEVKIT_RUN_NO_COPY=1`, `DEVKIT_RUN_VERBOSE=1`, `DEVKIT_RUN_STDERR_TAIL=0` | as `--no-copy`; log events on standard error; no tail of standard error in the failure report |
| `DEVKIT_RUN_STDIN=inherit` | the command reads the caller's standard input instead of nothing |
| `DEVKIT_RUN_ALLOW_HOME_TARGET=1` | a build folder inside the home folder is allowed |
| `DEVKIT_RUN_ROW` | the name under which the history keeps how long this command takes |
| `DEVKIT_PURPOSE`, `DEVKIT_REPEATS` | for the record: what the run is for, in a few words, and the id of the run it repeats |
| `DEVKIT_RUN_ROOM` | given to the command: its run has waited for room, so nothing below it does |
| `DEVKIT_RUN_DISK_WAIT` | for tests only: how long the program they start waits for its small writes and, at the end of a step, for the step's record, or at the end of a typed command for its record and lines; it has no effect in any other build |
| `DEVKIT_RUN_ID`, `DEVKIT_RUN_HELD` | given to the command: the run it belongs to |

`DEVKIT_FRONT_PASSED` tells a front which fronts its call came through. A variable of the tools before this one (`THROTTLE_*`, `HEAVY_*`,
`PLOCK_*`) is named as without effect, and so are `DEVKIT_RUN_FIRST`, `DEVKIT_RUN_WAIT_APART` and `DEVKIT_RUN_WAIT_MEMORY_GB`, which belonged to
an earlier wait for room.

## Tests

`tests/it` tests the library with a clock, process table and machine of its own; `tests/program` tests the smallest program with real
processes. `cargo nextest run -p paddock-run` in `crates/`.
