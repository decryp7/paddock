# throttle

One heavy step (cargo, npm, ng, playwright, llvm-cov, xwin) at a time per machine. Replaces the shell `plock`
(Paddock agents) and engineering-playbook `scripts/heavy.sh` (ER-24). Package `throttle`, binary `throttle`; its own Cargo
workspace and lockfile (`tools/throttle/`, ADR 0014's third kind). The binary is thin: command line, signal handlers and the wiring of the
real ports (user decision 77, 2026-11-26). Everything else is the shared crate `crates/paddock-throttle` (the `src/` files named below
are there, as are the fake-world tests `tests/it/{ported,slots,priority,share,admission,logging,filelock}.rs`).

```sh
throttle run [--high] [--no-gate] [--light] [--low] [--no-copy] [--gate-load N] [--slots N] [--queue-max S] [--queue-stall S] [--run-max S] [--stall S] [--verbose] [--log-file FILE] <agent> -- <command...>
throttle status
```

**No queue (user decision 584, 2026-12-17; a five-day trial).** By default `run` starts the command at once: no ticket, slot, load gate,
weight or priority marker, so `--high`, `--gate-load`, `--slots`, `--queue-max` and `--queue-stall` have no effect. The command runs at normal
priority (only `--low` lowers a step: nice 10, below normal on Windows, children inherit it) and sets no job or thread number (user decisions 605 to 607, 613, 652: every tool uses its
own default, the operating system shares the machine, and a variable the caller set reaches the command as it is, in both modes). The line says `<agent> starts at once (no queue)`; the status file keeps its `queued`, `admitted` (`queued_secs` 0) and `done`
events. A container run no longer runs alone (nothing counts the steps; rule 101 keeps containers off this Mac). The run log, the hang detector (`--stall`), masking and the held child are as before. **To go back,** set
`QUEUE_DEFAULT` to `true` in `crates/paddock-throttle/src/config.rs` (one line), or `THROTTLE_QUEUE=1` for one process; the rest of this
file describes that queue, which stays until it is deleted.

When the queue is on, `run` queues (a FIFO ticket; `--high` goes first), takes the lock, waits for the load gate (1-minute load below the
threshold, default 30), runs the command with your stdio, releases, and exits with the command's code (127 not found, 126
not runnable, 128+signal for a signal, 130/143 when `throttle` itself was interrupted/terminated; the command's whole process
tree is ended then).

## Exit codes (the wrapper rule)

The command's own code is passed through. throttle's own failures use codes that do not look like a usual command failure (1, 2):
**64** usage, **75** the lock could not be taken, **78** refused (the home guard), **79** no slot within `--queue-max`, or a queue that made no progress for `--queue-stall` (the command never ran), **80** the command was ended at `--run-max`, **81** the command was hung (`--stall`: no output and no CPU for that long) and was ended, **126/127** the command could not be started,
**129/130/143** stopped by SIGHUP/SIGINT/SIGTERM (128 + the signal). A command can return these too, so a wrapper that must
tell them apart reads the failure line (`throttle <version> (<os>) exit 0x<hex>: <cause>. Next: <step>.`, printed once on stderr,
as a `::error::` annotation when `CI` is set) or the log (`SessionId`, `Exit`, the `throttle.run` events). On Windows the exit
status is the full 32 bits (an NTSTATUS crash is never turned into 0); elsewhere it is the low byte, and a non-zero code whose
low byte is 0 becomes 1.

## The run log and the hang detector

**Run log.** `run` copies the command's stdout and stderr to the terminal as before and, as they arrive, into
`<dev-targets>/runs/<agent>/<start>-<short-name>.log` (`20261125T072833.123Z-cargo-test.log`; the agent name and the short name are
reduced to `[A-Za-z0-9._-]`). It prints `<agent> run log <path>` when the command starts and one line when it ends,
`<agent> summary: exit <code>, <seconds> s, ran|hung; log <path>`, which is also the log's last line. `<dev-targets>` is found as the tools
find it (docs/dev-setup.md, "Where things live"): `PADDOCK_DEV_TARGETS`, else the parent of `git config paddock.worktreeRoot`, else of
`PADDOCK_WORKTREE_ROOT` (`capture::dev_targets_of`, a registered copy of `tools/paddock-dev/src/places.rs`; `./dev throttle` passes
the folder it derives). With none, the logs go to `<lock folder>/runs`. A log that cannot be written is said, and the run goes on with the
terminal only. This is ADR 0090's captured tool output in its minimal form: a whole capture of each run.

**The final record (user decision 422).** When the command ends, throttle writes one JSON line as the very last line of the log, once:
`{"throttle":"run-end","v":1,"exit":<code>,"seconds":<s>,"state":"ran|hung","log":"<this log's path>"}`
(`capture::RunEnd`). `capture::read_end(tail, log)` is its one reader: only the last non-empty line counts, and only a version-1 record that
names this very log, so queue lines that look like an ending and a nested run's record copied into the log are never an end. `./dev wait
--run <log>` waits for it.

**A command is shown by what is known to be harmless.** In a log's name, in the records, in what throttle says and in its own log a command stands in its
safe form (`paddock_throttle::safe`, the one way there, held by types: raw text does not compile). Of the programs listed there (cargo, npm, node, git and
so on) the arguments stay, but for each value that a name calls secret; of every other program, a shell, `env` and the text of `-c` included, only the
program and the names of its flags. A log's name holds the program and a subcommand from that list only.

**Masked, and off when wanted.** Before a byte is written, the value of every variable whose name says secret (`paddock_env::secret_names`; a value
under 6 characters or the path of something that exists is left alone) and every well-known token shape becomes `***`, also when two reads cut it;
an unfinished line is held back for that until its end comes. A secret in another form (Base64, percent-encoded) gets through: for a command that
prints one, `--no-copy` (or `THROTTLE_NO_COPY=1`, `./dev throttle --no-copy`) keeps no output; the log still says when it ran and how it ended.

**Its record.** Beside `<log>.log` stands the folder `<log>.record`: the programs the command started with their time, processor use, memory and exit
code, and in a file of its own the safe form of the command line and the five busiest other programs, by name. It stays on this machine. **It is off until
this machine's settings turn it on**: the line `record = true` in throttle's `config.toml` (the file that also names the lock folder). `DEVKIT_RECORD=1`
or `=0` decides for one call, and in CI there is none. A program that leaves both the command's process group and its tree within about a second, before
the first look, is not seen: "nothing left behind" does not speak of it. `./dev runs watch` shows what runs now from it.

**It never holds up the command.** A thread of its own writes the log from a buffer of up to 64 MiB. When masking and disk cannot keep up and it is full, output is left out of
the log, never of the terminal; the log says where and how many bytes, and throttle says it at the end.

The run logs are a shared cache (ER-51): **owner** throttle, which writes and removes only names of its own shape; **size** no limit (decision 1676
of 2026-12-23); **eviction** once a day, beside the first run that finds it due: every log not written to for 14 days, whoever wrote it, and the
folders it emptied or that stood empty for a day. A log whose run still lives is never touched (`capture.rs`, `clean`).

**Hang detector, `--stall S`** (or `THROTTLE_STALL`; the flag wins). When the command has written nothing **and** its process tree (the
command and everything below it, by identity) has used no CPU and read or written no bytes for `S` seconds, throttle says and logs
`hung: no output, CPU or I/O for S s`, ends the tree by the identity it holds (pid plus start time: the group, then each process of the
tree, `paddock_proc::kill_tree`; never by name, rule 53) and exits **81**. Output is watched all the time; CPU and I/O are read (`tree_progress`,
macOS, Linux and Windows) only after the output has been quiet for a quarter of `S` (at most 1 s). Any change of the CPU sum is activity.
A CPU time that cannot be read is "not measured" and never counts as idle (ER-33); a stopped (paused) command is not hung.

It is a hang detector, never a speed limit (ER-12): a step that computes or prints is never ended, however long it takes. **It is on by
default, with a limit per command class** (decision 411): `cargo-build`, `cargo-test`, `cargo`, `npm`, `playwright`, `git` and `other`, told
from the program and, for cargo, its subcommand (`quiet.rs`, the one declared place of the limits; a class is a unit of measure, not a
promise about the command). Some steps are quiet and idle by design (a `rustc` run through sccache waits idle while the sccache server,
not in the tree, compiles; cargo waiting for a build-folder lock prints one line and then waits; a test waiting on a network or a
container is idle), so the limits are minutes, not seconds. **They are provisional**: 10 times the longest quiet gap measured, at least 30
minutes, because a few runs on a quiet machine understate the worst gap. Every run measures its longest stretch with no output and no
CPU (`HangWatch::measuring`, read at most once a second while quiet; not measured when the CPU cannot be read) and writes it, with its
class, into the end record of its log (`class`, `quiet_max_secs`); **`throttle quiet-report`** shows the longest per class from the logs
under `<dev-targets>/runs`, and the limits are tightened from that. The figures and their basis are in docs/benchmarks.md, "Throttle
hang detector default". `--stall S` (or `THROTTLE_STALL`; the flag wins) gives one limit for every class; **`--stall 0` or
`THROTTLE_STALL=0` turns the detector off**. A run ended by it says its class, its limit, the class default and the basis.

**Queue status, `THROTTLE_STATUS_FILE`.** A caller that wraps a command whose children queue for a slot of their own (the push gate's
`goldens` row starts `./dev gen check`, whose builds go through throttle) names a file in this variable. Every `throttle run` below it
appends one JSON line per event: `{"event":"queued","id","agent","at_ms"}` when it asks for a slot, `{"event":"admitted","id","queued_secs","at_ms"}`
when it holds one, `{"event":"done","id","ran_secs","code","at_ms"}` when it ends (a run that never got a slot ends with `ran_secs` 0 and its
exit code). The caller reads the file through `paddock_throttle::status::read` (the one definition of the lines, no log text is parsed,
ER-42): a child that is `queued` is waiting for a slot, never stuck, and the queue seconds are told from the run seconds. A file that cannot be
written is skipped and the run goes on; a reader that cannot read it says "not measured", never "waiting" (ER-33). A run inside a held slot
(`THROTTLE_HELD`) queues for nothing and writes nothing.

**End file, `THROTTLE_END_FILE`.** A caller names a file; the run writes its end record there (the same record as the last line of the run log, `capture::read_end_of` reads it): how it ended, `hung` included. The push gate decides "hung" and "run limit" from it, because a run without a queue prints no `timing queued` line. Memory: a step that starts with under 8 GiB available prints one `::warning::` with the figure and the number of steps running, and both are in the `throttle.run` record `admitted at once: no queue` (`AvailableMemoryMb`, `RunningSteps`); it is never refused.

## The slot locks: kernel file locks held by handle (user decision, 2026-11-26)

A slot is an open file with an exclusive advisory lock: `std::fs::File::try_lock`, which is `flock` on macOS and Linux and `LockFileEx` on
Windows (`slotfile.rs`, the one OS adapter). The kernel frees the lock when the holder's last handle closes, so a holder that exits,
crashes or is killed with SIGKILL frees its slot **at once**, and no code decides whether an owner is still alive or breaks a lock.
That replaced the lock directories with an owner record, the pid and start-time liveness test, the 2 s slack, the break-aside protocol
and the "child still runs" line (measured: docs/benchmarks.md, "Slot locks on kernel file locks").

```text
<lock folder>/throttle-slotN.lock      slot N: the file that is locked (never deleted; empty)
<lock folder>/throttle-slotN.info      who holds it: the 6-line owner record, written by the holder after it took the lock, removed before release
<lock folder>/throttle-cheapN.lock/.info   the quick lane's places (at most 4: `CHEAP_LANE`)
<lock folder>/pitcrew-heavy.ticket.<016 microseconds>-<pid>   FIFO queue tickets (4 lines)
<lock folder>/pitcrew-heavy.high.<pid>-<name>               high markers (3 lines)
<lock folder>/pitcrew-heavy.drain.<pid>-<name>              drain markers of a container run
<lock folder>/pitcrew-lock-breaks.log / pitcrew-lock-activity.log   removals of stale tickets and markers / waits, takes, dones
```

What it promises, each with a test (`tests/it/filelock.rs`, `ported.rs`, `slots.rs`):

1. **The lock folder is local.** Kernel file locks on SMB or NFS are emulated or per client, so a lock folder on a network file system is
   refused (`statfs` `f_fstypename` on macOS, the `f_type` magic on Linux, UNC paths and `GetDriveTypeW` on Windows) with a message that says
   to set `THROTTLE_DIR` (or `dir` in `config.toml`) to a local folder; exit 75. A file system the OS did not name is logged and let through.
2. **The throttle is taken on the host around a container, never inside one.** A container run (a command line with `docker`, `podman`,
   `nerdctl` or `linux-container.sh`) holds a slot on the host and runs alone; the container gets none of throttle's variables and does not
   mount the lock folder (a lock taken inside a VM-backed container does not exclude the host: a bind mount is another kernel).
   `tools/linux-container.sh` is the only place the family's gates start a container; a test checks it.
3. **The lock is not inherited.** `std` opens every file close-on-exec (Windows: not inheritable), so a command that outlives its `throttle`
   never keeps the slot. A holder killed with SIGKILL frees its slot at once **although its command may still run**: the next step starts
   beside that orphan (it is no longer counted in the load rule, only in the load itself). The directory locks kept the slot while the
   command lived; the wait that cost was longer than the risk of one step beside an orphan.
4. **Nested runs use the parent's slot** (`THROTTLE_HELD`, below): no second slot, no ticket, no queue.

The info record is only for the wait line, `status` and the admission rule (a container holder, the age order of holders); that a slot is
held is the kernel's word. A record of a free slot (a crashed holder left it) is ignored and replaced by the next taker; a held slot whose
record is missing or unreadable counts as held. A probe of a slot takes a shared lock for an instant and lets go, so a taker that tries
in that instant tries again at its next poll. Tickets, high and drain markers still compare a pid with its OS start time (their owner is a
process that may be another's, the CI job's pid for `throttle mark`).

**Rollout gap.** The slot files have new names, so a `throttle` of the earlier kind (lock directories `pitcrew-heavy-v2.lock*`) and this one do not
exclude each other: while one of each runs, both can hold a slot. `status` names a lock folder of the earlier kind when it finds one. Move
every machine (the runner and every agent's cached binary) to this one together; a stale `pitcrew-heavy-v2.lock*` folder is safe to delete.

## Slots follow the load

`THROTTLE_SLOTS` (or `--slots N`) is the most steps that may run together: `auto` (the default) is a step per 4 cores and at most 2
(`MAX_AUTO_SLOTS`: three at once finished fewer push-gate rows per hour than two), a number is that maximum (never above 2: no limit is
measured beyond it), 1 is one at a time. How many run at a moment
is `gate::allowed_slots`, read by the head of the queue on every poll (user decision 420, 2026-12-14: the slots follow what is free now;
until then the 5-minute load decided, and it held a second slot closed on a half idle machine, docs/benchmarks.md, "The second slot follows
the 5-minute load"):

- the **free cores now**: the steps running always keep their slots, and one more opens for each `cpus / 2` cores idle (7 of 14: the
  share of the cores a second step is counted to take), at most 2 in all (`MAX_AUTO_SLOTS`). `cpus x idle` is read from the CPU idle share, as the lower
  of this poll's reading and the previous poll's: **two quiet samples a poll apart** open a second slot, one does not, and a first poll with
  no earlier reading opens nothing (`Pressure::idle_prev`; the first slot has no such wait);
- the **reservation**: a step admitted less than `RAMP_SECS` (20 s) ago has not filled its cores yet, so its `cpus / 2` are taken off the
  free cores (`Pressure::recent_steps`); two big starts one poll apart do not both see an idle machine;
- the **5-minute load as a brake only**: at `LOAD5_BRAKE_SHARE` (2.0) times the cores or more nothing opens, whatever one idle reading says;
- the **memory available** (free plus reclaimable) after a reserve of 2 GiB, 3 GiB a step (`MEMORY_RESERVE_MB`, `MEMORY_PER_SLOT_MB`): a
  second step is refused when it would not fit, as before. On 2026-11-22 free memory fell to about 1 GB while load and CPU still looked
  acceptable (ER-24). The first step always runs;
- one while a container run is going (it runs alone), and one when the idle share, the load or the memory is unknown (Windows has no load
  average). Unknown is never read as plenty (ER-33), and never takes a slot from a step that runs.

`cargo run -p paddock-throttle --example replay -- <log>` replays a recorded log against this rule (the `replay` module): the predicted
waits are in docs/benchmarks.md, "Free-core admission: replay of 2026-12-14".

Common practice: Bazel's `--local_resources` / `--jobs` and the cargo and make jobservers admit work by a resource budget (cores, RAM), not by one
step at a time; `make -l` and `ninja -l` add a load brake. This rule is the same shape with the free cores, a reservation, a load brake and a memory budget.

**No thread numbers (user decisions 605 to 607, 613, 652).** throttle sets no `CARGO_BUILD_JOBS`, `NEXTEST_TEST_THREADS` or `RUST_TEST_THREADS`, with
the queue on or off. The caller's own values reach the command as they are (ER-47).

## Quick rows go first (the history)

A row that takes seconds (a warm clippy: 1 s after 270 to 948 s in the queue on 2026-11-23) must not wait behind steps that take minutes. A caller names a
row with `THROTTLE_ROW` (its step plus its workspace, for example `clippy apps/dyno`; the run's agent name differs every run, so it cannot be the key).
throttle keeps how long each row took when it passed (`heavy-history.tsv` in the lock folder, written only by throttle): the expected time is the slowest of
its last 3 runs. A row expected under 10 s (`CHEAP_SECS`) is **quick**: when the machine has the idle CPU (15 %), the memory for a step more (the reserve
stays) and a 1-minute load under twice the cores (`cheap_admitted`; the 15-minute load does not decide it), it takes a place in the **quick lane**
(`throttle-cheapN.lock`, at most 4 at once, `CHEAP_LANE`) beside the full slots, without waiting in the queue. The queued long steps are not delayed by it (the
lane does not count against their slots) and a container run waits for the lane to empty and starts nothing beside it. No history, an unreadable history,
a row at or over 10 s, or unknown readings: the row queues like any other (ER-33). A quick row that cannot get a place keeps its ticket and its place in
the FIFO queue; a waiter holds a ticket, never a slot (ER-43).

**Declared light commands (user decision 418, 2026-12-14).** The quick lane also takes a command its caller declares light, with no history: `throttle run --light`
(a config load, `playwright test --list`, one project's `tsc --noEmit`, an eslint of explicit files, a `command -v` probe: about a CPU-minute at most).
The commands are declared in ONE table, `tools/paddock-dev/src/light.rs`, read by `./dev throttle` and by a CI line `./dev ci run` starts; throttle itself
only honours the flag, so another caller can use it too. The lane has `CHEAP_LANE` (4) places, shared by history-quick rows and declared light ones, and the
same admission brake (idle CPU, memory, a 1-minute load under twice the cores): a light command that cannot get a place keeps its ticket and queues like any
other (ER-33). A light command is never a container run. **A light command that runs over its class limit (`LIGHT_LIMIT_SECS`, 120 s) is reported**:
`::warning::throttle: <name> was declared light (class limit 120 s) and ran N s` on stderr and a `throttle.light-over` event in the log, with the next step;
it is not ended (a hang is the `--stall` detector's), but it is never silent. Measured costs per kind, and the wait before and after:
docs/benchmarks.md, "Throttle: nested `./dev` entries and the light lane".

The history is bounded (ER-51): at most 5 lines a row and 512 in all, oldest first; a file over 256 KiB is read as no history. A failed run is not
recorded. It is a hint: a writer that loses a race loses a line.

**Why a stall explains itself (ER-27).** Every admission writes a `throttle.admit` event with the lane (`slot` or `quick`), how many steps ran, how many the
rule allowed, the cores, the 1- and 15-minute load, the CPU idle share, the memory available and the row's expected seconds; the wait line carries the same
numbers (`1 of at most 5 at once (14 cores, 15-minute load 15.0, CPU idle 80%, memory available 2100 MiB)`). `queue-stall` and `run-max` are unchanged.

**What to expect on this Mac:** its 15-minute load has been 16 to 48 on 14 cores for days, so `auto` gives 1 (the old behaviour) at its usual
loads, and more only when the machine is quiet (docs/benchmarks.md). The count stays at 1 for up to a quarter of an hour after a spike.

A **container run** (a command line with `docker`, `podman`, `nerdctl` or `linux-container.sh`) runs alone, and nothing starts beside a live
one, because the VM behind it takes memory and cores that throttle cannot see. The limit, plainly: throttle tells only the container runs that go
through throttle; one started outside it is invisible except through the load and idle share it causes. A container run that has waited
`THROTTLE_PRIORITY_MAX` / 6 (300 s) for the machine to be free of other steps writes a drain marker (`pitcrew-heavy.drain.<pid>-<name>`): every other step
waits, high-priority ones too, until it has run (the marker counts for `THROTTLE_PRIORITY_MAX` at most), so a stream of steps cannot keep it out for good.

A waiter holds a ticket, never a slot (ER-43). After taking a slot a step looks at the folder again: when more steps run than the rule
allows now (the load rose, a container run arrived, a high-priority run came in beside the head) and it is one of the younger ones (by the time of
its record, then pid), it gives the slot back and waits again with its ticket, so the oldest holder always keeps its slot. Takers read the load at
slightly different moments, so they can disagree by one poll: the count can pass the rule for one poll interval and settles at the next look; a step
back costs the younger one that interval. Running steps are never stopped when the load rises. The wait line says what the rule saw: `1 running, 1 of at most 5 at
once (14 cores, 15-minute load 15.0, CPU idle 80%)`. `THROTTLE_CPUS` replaces the OS's core count (tests, a machine whose cores the OS misreports).

## Train priority (user decision 91, 2026-11-26)

Train and integrator work goes before everything else in the queue, so nobody has to pause their own work for it. The mechanism is the
`--high` flag that was already there (ADR 0102), now asked for by name from `./dev`: `--priority train` (`tools/paddock-dev/src/priority.rs`),
which becomes `throttle run --high` for the step. One explicit switch, no environment variable.

- **Who asks.** A push to a `train/*` branch, `main` or a release tag; `./dev merge check --gates` (its member gate and generator steps);
  an integrator's own `./dev check --pre-push --member-gate --priority train [--set slow]` and `./dev gen check --priority train`
  (the train flow printed by `./dev` carries the flag); and `./dev land`'s own push check (`check --pre-push --set land --priority train`, so a
  landing's check is not held behind builders' queued steps: it took 525 s at load 228, 2026-12-21). Everyone else runs their heavy steps through `./dev` as before and waits in order.
- **What it does.** A `--high` run has no ticket: it writes a marker (`pitcrew-heavy.high.<pid>-<name>`, 3 lines: pid, its start time, when) and
  polls. A normal waiter reads the markers before it looks at a slot (`Acquirer::poll`), so while a train step waits or runs, the next
  free slot is the train step's and a normal step that arrives queues behind it. Normal runs, quick-lane rows included, do not take a free slot
  past a live marker. A normal step that already holds a slot keeps it and is never stopped.
- **No starvation.** Once no train marker remains, the normal waiters go on in their FIFO order. A marker counts at most `THROTTLE_PRIORITY_MAX`
  (1800 s) and a waiter that has itself waited that long stops yielding to markers; a marker's own wait is bounded by `--queue-max` and
  `--queue-stall`. A container run's drain marker still beats a train step (above).
- **Crash safety.** The marker names its owner by pid plus start time, the same identity the tickets use: a train waiter killed with SIGKILL
  leaves the file, and the next poll of any waiter finds that process gone, removes the marker (logged: `removed the stale high-priority marker`)
  and goes on. Nothing blocks on a dead train step for longer than a poll interval. A kernel lock on the marker would say the same thing
  and cost a second mechanism: the slots need the lock because they must be exact, a marker only has to go when its owner does.
- **Why it waited.** A normal waiter says `waiting behind train work: <name> (pid <pid>)` (a CI job's marker says `CI job`) in its wait line, the
  activity log and the CLEF log (`throttle.wait`, `Reason` `high-priority`, `Marker`).

Common practice: build farms and CI schedulers (Buildkite and GitHub Actions queue priorities, Bazel remote-execution priorities, `nice` for
CPU) rank queued work and run the higher rank first without pre-empting what runs; this is the same, with the bound that keeps lower rank
from waiting for good. Measured on the machine with two shells: docs/benchmarks.md, "Train priority in throttle".

## Wait-for cycles

The queue knows who waits for whom (`waitfor.rs`): a ticket behind the head waits for the head; the head, and a high-priority run, wait
for a live drain marker's owner; a normal waiter waits for a high-priority marker that still counts; a drain owner goes by its marker and
waits for nobody in the queue (7a4aafbee). `throttle status` prints `WAIT-FOR CYCLE ...` with the members when the folder holds a cycle, and
a waiting run that is a member says so at once in its wait line and the activity log (`throttle.cycle` in the CLEF log), naming every
member. A drain owner that is a member withdraws its own marker, which frees the others and loses nothing (a drain only asks for
fairness); any other member only reports. Under the rules as they are no cycle can form; the detector is the net for a rule that is
changed wrongly later, and its model test (random normal, high-priority and drain-owning waiters) shows the old deadlock as a cycle when
the old rule is put back.

## The shell heavy.sh

**Today** (until the wrapper below lands in engineering-playbook) `scripts/heavy.sh` there is still the shell semaphore, with its own 5 slots in its
own folder (`HEAVY_LOCK_DIR`), and does not exclude Rust `throttle` holders: both run, up to 5 of each. Only Paddock's own tools are moved to `throttle`.
The wrapper (a patch prepared with this change: same arguments, the command's exit codes, 2 for usage, a refused build folder or a lock that could
not be taken, 127 with an `::error::` when `throttle` is not installed) makes engineering-playbook's script a thin caller of this binary; **landing it is a
prerequisite** of calling the shell retired, and it lands only once the binary can be installed for every project (a release from the registry that
the user installs, or a stable path the wrapper finds). `HEAVY_LOCK_DIR` is ignored with a warning.

## Environment

**Renamed 2026-11-26** (it was `heavy`): `HEAVY_X` is still accepted for every `THROTTLE_X` (`THROTTLE_X` wins when both are set), and `HEAVY_HELD` is set beside `THROTTLE_HELD` for the command, until the Mac runner is re-installed and every agent's cached binary is new; the old `heavy` command of `./dev` is an alias of `./dev throttle` that prints a one-line deprecation. The names of the files in the lock folder that start with `pitcrew-` are unchanged (`./dev wait --plock` reads them).

`THROTTLE_*` wins over the legacy `PLOCK_*`; `HEAVY_LOCK_DIR` (heavy.sh) is ignored. A value that does not parse is reported and the default used.

| Setting | Names | Default |
|---|---|---|
| lock folder (throttle decides it; nothing has to pass it) | in this order: `THROTTLE_DIR` (aliases `PLOCK_DIR`, `PLOCK_ROOT`, `HEAVY_DIR`); the `dir` key of `<user config folder>/throttle/config.toml` (below); else the per-user state folder. `HEAVY_LOCK_DIR` is ignored. `throttle dir` prints the answer | macOS `~/Library/Application Support/throttle`, Linux `$XDG_STATE_HOME/throttle` or `~/.local/state/throttle`, Windows `%LOCALAPPDATA%\throttle`; `$TMPDIR/throttle-lock` only when no home can be found |
| poll seconds | `THROTTLE_POLL`, `PLOCK_POLL` | 5 |
| seconds between "waiting for X" lines | `THROTTLE_WAIT_LOG`, `PLOCK_WAIT_LOG` | 60 |
| an unreadable ticket removed after | `THROTTLE_UNREADABLE_LIMIT`, `PLOCK_UNREADABLE_LIMIT` | 120 s |
| load gate threshold / poll | `THROTTLE_GATE_LOAD` (`--gate-load`), `THROTTLE_GATE_POLL` | 30 / 20 s |
| priority bound (`--high` yields to nobody; others stop yielding after this) | `THROTTLE_PRIORITY_MAX` | 1800 s |
| queue on or off | `THROTTLE_QUEUE` (`0` or `1`; default `QUEUE_DEFAULT` in `config.rs`, off) | off: every step starts at once |
| most steps at once | `--slots N`, `THROTTLE_SLOTS` (`auto` or 1..64) | auto: half the cores, at most 5 |
| the row's key for the run-time history (quick rows go first) | `THROTTLE_ROW` | none: no history is read or kept |
| the run-time history | `heavy-history.tsv` in the lock folder; the old folder it moved from has its file read until the first record copies it over, once: `THROTTLE_MOVED_FROM`, else `<dev-targets>/throttle` (the folder `./dev` used to hand throttle), else `/private/tmp/claude-501`, the first that is another folder and holds a history | the lock folder |
| a run inside a run | `THROTTLE_HELD` (`<run id>:<pid>`), set by throttle for its command: a throttle run that inherits it while that holder lives runs inside its slot, with no ticket and no queue (ER-43: `./dev throttle -- ./dev gen check` once held the only slot for 36 min while its inner steps queued for it) | not set |
| cores counted against the load | `THROTTLE_CPUS` | the OS's count |
| wait for the command's output pipes after it exited (ms) | `THROTTLE_DRAIN_MS` | 500 |
| the queue status file of the caller's row: every run below it appends `queued`, `admitted` and `done` as JSON lines | `THROTTLE_STATUS_FILE` | not set: nothing is written |
| hang detector: no output, CPU or I/O for this many seconds ends the command (exit 81); `0` turns it off | `THROTTLE_STALL` (`--stall`) | the class default (`quiet.rs`, provisional: 1800 s for every class) |
| the folder of the run logs is `<this>/runs` | `PADDOCK_DEV_TARGETS`, else git config `paddock.worktreeRoot`'s parent, else `PADDOCK_WORKTREE_ROOT`'s | `<lock folder>/runs` |
| correlation id | `DEVKIT_RUN_ID` is reused as the run id and passed to the command | made per run |
| log | `THROTTLE_LOG_FILE` (`--log-file`), `THROTTLE_VERBOSE=1` (`--verbose`) | `<folder>/throttle-logs/throttle.<day>.log` |
| stderr tail kept for failures | `THROTTLE_STDERR_TAIL=0` turns it off | on |
| home guard | `THROTTLE_ALLOW_HOME_TARGET=1`, `THROTTLE_BUILD_ROOT_HINT` | on |

### Where the lock folder is decided (user decision 2026-11-26)

`./dev`, CI and the Mac runner's daemon pass no lock folder: they all run `throttle`, and it resolves the same folder for the same user.
`./dev wait --plock` asks `throttle dir` for it. A process with no `HOME` (a launchd daemon with `UserName` set, a service) finds the home
through the user database (`getpwuid_r`). The network-folder refusal applies to whatever folder results, from any of the three steps.

`<user config folder>/throttle/config.toml` (macOS `~/Library/Application Support/throttle/`, Linux `$XDG_CONFIG_HOME/throttle/` or
`~/.config/throttle/`, Windows `%APPDATA%\throttle\`) reads one top-level key, an absolute folder as a quoted string; a Windows path goes in
a `'literal string'`. Anything else in the file is skipped; a value that cannot be used is said once and the default is used:

```toml
dir = "/Volumes/work/throttle"
```

## Parity with the two shell scripts

| Feature | plock | heavy.sh | throttle |
|---|---|---|---|
| FIFO queue, `--high` first | yes | no (polling) | yes |
| load gate | 30, fixed | none | threshold and poll settable; skipped with a note on Windows (no load average there) |
| N slots | no | `THROTTLE_SLOTS` | `THROTTLE_SLOTS` / `--slots`, following the 15-minute load and CPU idle |
| home guard (ER-14) | no | yes | yes (`CARGO_TARGET_DIR`, `CARGO_BUILD_TARGET_DIR`, `--target-dir`, `--config build.target-dir`, `build.target-dir` in `.cargo/config.toml` up the tree and in `$CARGO_HOME`) |
| slot freed when its holder dies | stale-pid break | stale-pid break | at once (kernel file lock); the command is not waited for |
| ends the command's group on INT/TERM | no | yes | yes, by process identity (`paddock_proc::kill_tree`, rule 53); 130/143 |
| lower priority | not built in (callers use `nice`) | none | `--low` (`paddock_proc::lower_priority`: nice 10, below-normal on Windows) |
| masked command in records | yes | n/a | yes, same rules |
| troubleshooting log | activity/breaks logs | none | the same two logs plus a CLEF log (below) |

Differences to know: the command's stderr is a pipe (tee'd to your stderr) so a failure can show its tail; turn it off with
`THROTTLE_STDERR_TAIL=0`. Log timestamps are UTC (the shell's were local time). The home guard is new for plock users.

## Troubleshooting log (rule 56)

Every run writes CLEF JSON lines (the format of `paddock-log`, ADR 0036; the crate itself is too large for a lock CLI) to
`<folder>/throttle-logs/throttle.<day>.log`, or `--log-file`. `SessionId` is the run's correlation id; `--verbose` echoes events to
stderr. Events: `run starts` (exact masked command, cwd, settings), each wait reason with the holder's pid, record epoch and
the observed OS start time (`Evidence`), every break, put-back and stale removal with the same evidence, phases with
`DurationMs` (`queue_wait`, `take`, `gate_wait`, `run`, `release`), and `run ends`/`the command failed` with the exit code
(signal name, or the NTSTATUS on Windows) and the stderr tail. With `CI` set, a failure prints one
`::error::throttle: <cause>. Next: <step>. (run <id>, log <file>)` line.

## Design: lessons made impossible

- A slot is held by an open file with a kernel lock: whether a holder lives is the kernel's answer, never a guess from a pid, a start
  time or a record's age. Nothing breaks a lock, so a break cannot break a live one.
- The pure rules (who may take a slot, who keeps one when too many were taken, the share of the cores) are `core.rs`: time, load and the
  holders are passed in. The OS adapters are `slotfile.rs` (locks) and `fsinfo.rs` (file system kind). The shared crate `paddock-throttle` holds them; Pitcrew and the shim (`paddock-shim`) use it as a library.
- Ticket and marker liveness compares the OS start time (`paddock_proc::ProcessId`: sysctl / `/proc` / `GetProcessTimes`) with the
  record's epoch plus 2 s; the start *text* in a record is informational and never read, so TZ and locale cannot matter.
- Every read tolerates the file vanishing (no parse of a missing value); records parse totally (proptest).
- Deletions name exact paths; nothing is globbed into a delete.
- A pid we may not signal (EPERM) or whose start time is unreadable is alive. Pid 0 and out-of-range pids are never probed.
- Waits are logged every 60 s with the holder; the queue is FIFO.

## Install and release

**Install (once per machine, no manual download):** in a Paddock checkout run

```
./dev throttle-install
```

It reads the version of this checkout's `tools/throttle/Cargo.toml` (or `--version X.Y.Z`), downloads the asset for this OS and CPU and the
release's `SHA256SUMS` from the repository's Gitea release `throttle-vX.Y.Z` (`PADDOCK_THROTTLE_RELEASES` replaces the base URL; the token is
`PADDOCK_DEV_TOKEN`, else `GITHUB_TOKEN`, sent through a private curl config and never printed), refuses a checksum that does not match
(`::error::throttle-install: the downloaded ... SHA256SUMS says ...`, nothing installed), renames the binary atomically into
`<dev-targets>/throttle/bin/throttle` and records the version in `<dev-targets>/throttle/VERSION`. Run again, it downloads nothing while the same
version is there and unchanged. It never touches `~/.cargo` or `~/.rustup`. Then `throttle --version` and `throttle status` check it, and
engineering-playbook's `scripts/heavy.sh` wrapper finds it (`THROTTLE_BIN`, then PATH — the wrapper in engineering-playbook still looks for `HEAVY_BIN` and `<dev-targets>/heavy/bin/heavy` and must move to the new names; then `$PADDOCK_DEV_TARGETS/throttle/bin/throttle`; when it is missing
the wrapper prints this one command and exits 127: it never downloads by itself).

**Requirements:** `curl` and a release over `https` (a plain `http` `PADDOCK_THROTTLE_RELEASES` is refused unless it is on this machine's loopback, so the
token is never sent in the clear); the Linux binaries are built in the CI image (Ubuntu 24.04) and need **glibc 2.39 or newer**; the version
(`--version`) must be a semantic version. Measured 2026-11-19: a HEAD request to an existing release asset of this Gitea
(`.../releases/download/dyno-latest/latest.json`, no token) answers 200 with no redirect, so the install follows none (curl's default) and uses
`--proto =https`. The work folder is private (0700), the curl config (the token) is created 0600 and deleted as soon as curl ends, and folders left by a
killed run are swept at the next start. On Windows a binary that runs is moved aside (`throttle.exe.old.<pid>`) and the new one renamed into place.

**Release (CI):** the tag `throttle-vX.Y.Z` (requested through the tag workflow, after this reaches main) starts `.gitea/workflows/throttle-release.yml`: it
builds macOS arm64, Linux x86_64 and arm64 and Windows x86_64, attaches `throttle-<version>-<target>[.exe]` and `SHA256SUMS` to the Gitea release
(`conformance/release/publish.mjs`) and, when `paddock-proc` and `paddock-env` are in the `decryp7` registry at the versions this crate asks for,
publishes the crate `paddock-throttle` there as well (the registry has `paddock-proc` 0.1.0 only today: a `v*` tag publishes 0.2 first; the crate step
is optional, the release is what machines install from).

CI leg needed (not added here: `.gitea/` and `./dev plan` belong to the integrating agent): a `tools/throttle` job in
`ci.yml` on Linux, macOS and Windows runners with `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
`cargo nextest run --profile ci` and `cargo deny check` in `tools/throttle`; `paddock.ci.json`/the planner entry for the
`tools/throttle` workspace (inputs: `tools/throttle`, `crates/paddock-proc`); and `tools/throttle` in the publish plan of
`./dev packages publish` (registry `decryp7`) for the tag workflow.

## Tests

`cargo nextest run` (every test is bounded: the fake clock never sleeps, real processes run under a 40 s deadline and are
killed on drop). `tests/it/ported.rs` ports the shell plock.test.sh checks onto a fake clock and fake process table;
`real.rs` (here, in `tools/throttle/tests/it`) runs the binary with real processes; `slots.rs` (in the crate) is the load-aware slot rule; `props.rs` is proptest (in the crate). Gates: `cargo fmt --check`,
`cargo clippy --all-targets -- -D warnings`, `cargo deny check`, and `cargo xwin check --target x86_64-pc-windows-msvc`.

## Shims (user decision 77)

`throttle shims install <dir>` writes links named `cargo`, `npm`, `npx`, `node`, `playwright` and `ng` that point at this program;
called by one of those names it is that tool's shim (`crates/paddock-shim`, its README section): the real tool further along PATH, run
in a throttle slot with the same arguments, streams and exit code, each run recorded in `<dev-targets>/runs/shim/<day>.log`. It does not
change PATH: put `<dir>` first on it to use the shims. `PADDOCK_SHIM=off` or a `.paddock-shim-off` file in a project opts out.

## Priority lane (ADR 0102)

`--high` is the lane for a landing push (the pre-push gate of a `train/*`, `main` or release-tag push). A high run announces
itself with a marker and every normal run yields while the marker is live: queued, and (with several slots) running too, because
the marker then stays until the high run releases. Running steps are never killed. The yielding is bounded by
`THROTTLE_PRIORITY_MAX` (1800 s): a marker older than that, or a waiter that has itself waited that long, stops counting, and the
log says so (`throttle.priority`). `--queue-max S` ends a run that took no slot in S seconds (exit 79); `--queue-stall S` ends one only when the queue showed the same picture for S seconds (the same slot holders and the same place in the queue: a queue that keeps moving is waited for), and its line names the holders; the load gate is waited for before a slot is taken (the run keeps its ticket), and a holder younger than `--run-max` counts as progress; `--run-max S` ends a command
after S seconds of running (exit 80). Every run prints `<agent> timing queued Q s, ran R s` (queue and load gate, then the run).
