# 0102. A landing push takes the heavy slot first, and its budget counts run time

Status: Withdrawn (decision 917 of 22 December 2026) except for the parts below: `./dev` has no heavy slots any more (decisions 584, 696 and 700), and `./dev land` lands the branches.
**What holds:** every row of a push has its own cap and no total is shared (amendment of 21 November 2026; rule 50, `pre_push/budget.rs`), the rows of one push run side by side
(amendment of 26 November 2026), each push run has a log folder of its own (first amendment of 18 November 2026), and waiting never counts as run time. The rest is history. Before: accepted by the user on 2026-11-13 (the redesign was approved in the brief; this records it). Rules: ER-24, ER-12, ER-27,
ER-33, ER-37.

## Problem

Landing pushes (trains 8 and 9, WP-10) only passed the 15-minute pre-push gate after the coordinator paused every other agent by
hand, three times on 2026-11-13. The gate's steps (clippy, xwin, Linux) queue for the machine-wide heavy slot behind other agents'
builds, and the 15 minutes counted that wait, so a push could be "not measured" because other agents were busy. ER-24 says tests
never crowd out a release; nothing enforced it.

## Decision

1. **Priority lane.** `heavy run --high` already makes a run announce itself with a marker and go first; normal runs yield while a
   live marker exists. The pre-push gate now passes `--high` for its heavy steps when the pushed remote ref is `refs/heads/train/*`,
   `refs/heads/main` or a release tag (`vX.Y.Z`, `<app>-vX.Y.Z`; `budget::is_landing_ref`). Running steps are never killed. With
   several slots (opt-in) the marker now stays until the priority run releases, so a free slot is not taken beside it; with one slot
   the lock itself does that and the marker goes when the lock is taken, as before and as the shell plock does.
2. **The lane is bounded.** A priority marker older than `HEAVY_PRIORITY_MAX` (1800 s), or a normal waiter that has itself waited
   that long, stops yielding, with a `heavy.priority` warning in the log and a line on stderr. So a hung priority run, or a stream
   of landings, cannot hold everyone for good. 1800 s is twice the 15-minute run budget of the gate that holds the lane: a healthy
   priority run is always inside it. It is derived from that budget, not yet measured; the queue times now recorded (below) are the
   measurement to revisit it with (ER-12: a new limit, with its named basis, none raised).
3. **Budget counts run time.** `heavy` takes `--queue-max S` (no slot in S seconds: exit 79, the command never ran) and
   `--run-max S` (the command is ended after S seconds of running: exit 80), and prints `<agent> timing queued Q s, ran R s` for
   every run (queue and load gate, then the run). The gate reads that line (`budget::parse_heavy_timing`) and `BudgetClock` credits
   the time a step queued back to the 15-minute budget, except the part in which a sibling gate of the same push held the slot (that
   is the push's own run time). The table and the JSON show both per step (`3.0 s run, 12.0 s queued`; `run_secs`, `queued_secs`).
4. **Never a pass without a slot.** A step that got no slot within `PADDOCK_QUEUE_MAX` (default 1800 s) is "not measured" with its
   queue time and the next step (`heavy status`); the push is blocked (exit 6), never passed (ER-33).

5. **A CI job on this host takes the lane too (the recurring macOS timeouts).** The Mac runners (gitea-runner daemons under
   `~/gitea-runners`) run on the machine the agents build on; macOS CI tests timed out while agents loaded it (runs 8050, 8060,
   8061, 8066), and nothing made the agents yield. The hook is the job-isolation action, which already brackets every host job:
   `./dev ci isolation acquire` (first step) takes the job's slot, held by a long-lived holder process, and `release` (last step,
   `if: always()`) gives it back. Acquire now runs `heavy mark ci-<slot> --pid <holder pid>`: a priority marker in heavy's folder
   (the same file format as `--high`) owned by the holder; release runs `heavy mark --remove`. While the holder lives, agents' normal
   heavy steps wait for the job (running steps are never killed; a job queues nothing, it only goes first). Three ways it ends, so
   a crashed job cannot block for good: the job's `release`; the holder's death (the marker of a dead process is removed by the
   next run that sees it, as every stale marker); and age, `HEAVY_CI_MAX` = 7200 s, after which waiting agents ignore it with a
   `heavy.priority` warning. 7200 s is the longest `timeout-minutes` of a host job (120), not measured; the marker's age against the
   job's real duration is in heavy's log (`heavy.mark`) to revisit it with. `heavy` is not built by a job: acquire uses
   `PADDOCK_HEAVY_BIN`, else the binary cached for the tree by any agent's pre-push (`ensure` with no time to build); without one
   it prints a `::warning::` and the job goes on unannounced (degrade, never fail the job).
   A tag run keeps the shell `job-isolation.sh` (release path, unchanged) and does not announce itself; the Windows and Linux
   runners are other machines and never do. Alternatives weighed: (a) agents poll the runner's job state (couples agents to Gitea's runner internals, and no process to
   tie it to); (b) pause agents by hand, as now (3 interventions on 2026-11-13); (c) a second runner class on another machine
   (a hardware decision, outside this ADR). The marker costs one file and two calls per job.

## Common practice (ER-37)

- Buildkite agents' job priority and the Jenkins Priority Sorter plugin order a queue by priority and do not preempt a running job:
  the same shape as 1. GitLab's merge trains and Zuul's gate pipeline (which outranks the check pipeline) put what is about to land
  ahead of speculative runs. GitHub Actions has concurrency groups only (cancel or queue, no priority). None bounds the priority;
  starvation protection is by aging in Jenkins' sorter and in most schedulers (Slurm's age factor), which 2. imitates with a hard bound.
- CI job priorities: Buildkite queues by agent priority per pipeline, Jenkins' Priority Sorter and GitLab runner tags separate
  classes of work; sharing one machine between interactive work and a CI agent is normally avoided (a dedicated runner) or
  limited by the OS scheduler (nice, cgroup CPU weights). A personal single-machine setup has no cgroup on macOS, so the cooperative
  marker (5.) is the common practice's nearest equivalent; the dedicated-runner option is (c) above.
- Queue time is reported apart from run time by Buildkite (wait time vs run time) and GitHub Actions (queued vs in progress); job
  timeouts count run time only. 3. does the same for the push gate.

## Cost, and the cheaper options

- Do nothing: the coordinator pauses agents by hand; no build cost, about 3 interventions and about 15 minutes of everyone's time a day
  on a landing day, and the gate stays flaky for landings.
- Only pass `--high` (about 0.25 agent-day): a landing goes first, but the 15 minutes still count queue time behind a running step,
  and nothing bounds the lane.
- This design: about 1 agent-day (heavy 0.4, pre-push 0.4, ADR and checks 0.2), plus about 0.4 for the CI marker (5.). It is the one asked for; the cheaper option is the
  second one above.

## Consequences

- `tools/heavy`: `heavy mark [--remove] ci-<name> --pid P`, `HEAVY_CI_MAX`, `HEAVY_PRIORITY_MAX`, `--queue-max`, `--run-max`, exit codes 79 and 80, the timing line. The shell plock does not
  know the bound or the limits; it ignores the new flags it never receives (mixed use is unchanged: the marker format is the same).
- `tools/paddock-dev/src/pre_push`: `budget.rs` (pure), `exec.rs` (the flags, the credit), `mod.rs` (the ref decision, the table).
- Train 10 changes `pre_push/mod.rs`'s base choice; the overlap is the `RealExec { .. }` literal (two new fields) and `render`.

## Amendment 2026-11-15: the commits the remote lacks, one heavy step in flight, a queue allowance per push

Five pushes on 2026-11-14/15 were "not measured" by the 15-minute budget (logs in the agents' scratch folders: hooks-ci
`prepush.out`/`rerun.out`, gen-check-build `push.txt`, vmtool-keptclone `push.log`, test-timing `prepush3.txt`). In each, the
time queued was small next to the run time (for example 194 s queued against 815 s run): the budget ran out on the amount of
work. The run of train 10 that counted queue time against the budget (837 s for one Clippy) predates points 3 and 4 above.

1. **What a push checks: the commits the remote lacks.** One definition, as git's pre-push.sample has it: the commits a push
   must check are `git rev-list <tip> --not --remotes=<remote>`, and the planned files are every file those commits touch (the
   tree diff from the base, and each commit's own files, so a change made and undone inside the range is still planned). The base
   is the nearest commit of the remote that the pushed commit contains: the remote ref's old commit (git's pre-push line), or a
   remote-tracking ref of the push's remote the pushed commit contains, counted only when the live `git ls-remote` listing still
   has that branch at that commit or a later one (a branch deleted or force-pushed since the last fetch is stale; when the remote
   cannot be read, only refs the remote-tracking main or the upstream holds count, since a deleted branch's ref survives until
   a prune; said so). Of the candidates only those no other candidate contains can be
   nearest (`git merge-base --independent`, one process however many branches the remote has), so no caps are needed; the
   fewest new commits wins, the old commit then the tracking upstream on a tie; origin/main when none is usable. A candidate at
   the pushed commit itself is skipped (nothing measured is no evidence). A person's run measures HEAD the same way. The base is
   resolved to a commit once and that commit is used by the diff, the known-commit lookup and the pass record. The header names
   the base, its distance, the next two candidates and how long the choice took (ER-27).
   A local base (a local `train/*`, tried first on this branch, c4e32e462) is not used: a push sends the train's unpushed commits
   too, so measuring from the local train left them unchecked, and any local ref named `train/*` could shrink a check (review
   P1-1). A branch stacked on an unpushed train therefore checks the train's commits as well; pushing the train first keeps
   such checks small. CI's plan is unchanged: a branch push plans everything, a pull request plans from its merge base.
2. **Pass records name their base.** A record stores `base_commit`; it counts for a push only when the push's base is a commit of
   the remote (a remote-tracking ref holds it) and the record's base is that base or an ancestor of it, directly or through the
   records of the bases in between (at most 8). The record also stores the base the run really used (it stored `origin/main` for
   every run before).
3. **One heavy step of a push in flight.** heavy has one slot (more only with `HEAVY_DIR`/`HEAVY_SLOTS`), so two heavy steps of
   one push only queue behind each other. The gate now starts the next heavy step after the previous one has ended and its queue
   time is on the clock, so every second a heavy step queues is waiting for others, and the run time a step starts with is exact.
   Meanwhile a free worker runs the next light row (fmt, lockfile, conformance) instead of waiting.
4. **A queue allowance per push.** `QUEUE_MAX` (30 min, `PADDOCK_QUEUE_MAX`) now bounds all heavy steps of a push together:
   each step gets what is left as its `--queue-max`; a step that would start after it is spent is "not measured" with
   `queued N s in all, load L` and the next step (`heavy status`, re-run `--only <gate>`). It fails closed: a push waits at most
   15 min of run plus 30 min of queue. The value is unchanged; its basis is measured **per step**, not per push: heavy's
   activity log, 145 pre-push steps, queue p50 21 s, p90 386 s, p99 993 s, max 1,187 s
   ([benchmarks](../benchmarks.md#2026-11-15-pre-push-heavy-queue-times-fixpre-push-base-and-budget)). Each run now appends its
   whole queue and run time to `queue-times.log` beside the gate logs; the per-push value is revisited with that log.
   (2 January 2027: nobody reads that log any more and it isn't written; the run logs of `./dev run` have each step's times, roadmap 2133.)

## Amendment 2026-11-18: a step's queue time stops counting the moment it starts, not when it ends

Rows of pushes on 2026-11-18 were "not measured" while a heavy step of the same push had only been queued. Evidence: heavy's log
`/private/tmp/claude-501/heavy-logs/heavy.2026-11-18.log`, session `6608a45127eb7-83bf` (apps/pitwall clippy, started 10:14:00 UTC):
`queue_wait` 182,546 ms, then `command ended`, `Exit: ended after the run limit of 1 s` (`--run-max 1`): the push's budget was
spent before the step began and the wait behind another push's `pre-push` holder was not what the step's limit was computed from.
(Session `6608a43eca501-217e`, 192,793 ms of queue, ran 6.5 s and passed; the other "ended after the run limit" rows of that day,
for example 196 s in `6608a35ee11e4-1761b`, were the budget really spent by 367 s and 278 s of earlier clippy runs, 0 s queued.)
The credit of point 3 came when the step ended (`BudgetClock::record`), so a row that started while a heavy step was still waiting
for the slot (a light row on another worker, or the next row after a long wait) read a clock that counted the whole wait as run time.

The wait is now credited while it happens. `Exec::slot()` says whether the heavy step in flight is waiting or got the slot
(`budget::Slot::Queued { since }`, `Taken { since, at }`), where `since` is when the step was handed to `heavy` (the build of `heavy`
before it is not waiting for others). `Turns` gives it to the clock (`BudgetClock::begin_step`, `observe`), which keeps it inside
its one lock with the credit and clears it in `record` and `end_step`, so a wait is never counted twice; `left_live` adds the wait,
at most the step's own `--queue-max`, to the budget a row starts with. The real executor reads it from heavy's own log: each step
runs under its own agent name (`pre-push-<pid>-<n>`) in a log folder of its own (one folder per push run under
`<git common dir>/paddock-pre-push/logs/`, the newest 20 kept), the file is created before the poller starts, and only
`<that name> holds the lock (pid` counts, read from where the last poll stopped (250 ms). Before this, the shared per-gate log held
the line of earlier runs (48 of 174 logs there already did) and of another worktree pushing the same gate. Only our `heavy` writes that
line; any other heavy (a `PADDOCK_HEAVY` of someone else's, or engineering-playbook's shell `heavy.sh` until its wrapper lands) gives `Unknown` and keeps the credit at the end of the step, so a silent tool never extends the
budget. No limit changed: the run budget is still 15 min of run time, the queue allowance 30 min. The end-of-step credit stays (it is
exact, from heavy's own timing line, and it takes the sibling-held part out).

The member gate also runs the source audits of the tool's own modules. The `member-audits` profile gets one more clause, by name
(`test(/::no_source_file_/)`, outside the `binary(it)` group; a test reads the tool's `src` for their names, no process, and takes the clause
out of the real filter as its control), so a guard from one branch (the self_exe audit) meeting code from
another (a new `current_exe()` use) is caught at merge time on the combined tree, as train 15 needed. The two audits take 0.17 s
([benchmarks](../benchmarks.md#source-audits-in-the-member-gate-2026-11-18-fixpush-gate-queue-time)).

## Amendment 2026-11-18 (second): the slots follow the load; the shell heavy is retired once the wrapper lands

The user approved retiring the shell `heavy.sh` and plock (2026-11-18). Their callers outside Paddock's own tools: engineering-playbook'
`scripts/heavy.sh` (with its test and the `templates/lefthook.yml` line) and two stale worktrees of that repository; no other project under the
development folder calls them. **Today** (this change landed, the wrapper not) engineering-playbook still runs the shell semaphore with its own 5 slots
in its own folder, which does not exclude Rust holders, so up to 5 shell and up to 5 Rust steps can run; the wrapper (a patch of `scripts/heavy.sh`
and its test, prepared and handed to the coordinator) is a landing prerequisite of calling the shell retired, and lands after the Rust `heavy` can be
installed for other projects (README). Paddock's resolver (`heavy_prefix`) no longer looks for `heavy.sh`; the reference shell fixture, `tests/it/mixed.rs`
and the conformance exception E6 are gone (a list that shrinks, ER-46); the brief template names `heavy run`.

With the shell going, the single slot (kept only so the shell could be a lock holder too) goes. `HEAVY_SLOTS` is the most steps that may run
together (`auto` by default: about half the cores, at most 5, ER-24); how many run now is read by the head of the queue on each poll: the cores the
15-minute load leaves free (2 a step), one under 30 % CPU idle or at a 1-minute load of the core count, one when unknown, and the container rule
(a container run is alone and nothing starts beside one; heavy tells by the command line, so only runs that go through heavy, and says so). A waiter
holds a ticket, never a slot (ER-43); a taker looks again after taking and the younger of too many steps back (the oldest always keeps its slot; takers read the load at slightly different moments, so the count can pass the rule for one poll and settles at the next look); a container run that waited long
makes the others wait for it (a drain marker, bounded). Common practice: GNU make and ninja `-l` brake a job count by the load average (the
1-minute one: quick, flapping); distcc and icecream cap by job slots; here the 15-minute load opens and the 1-minute one only closes. On this
Mac `auto` is 1 at its usual loads (15-minute load 16 to 48 on 14 cores) and more only when it is quiet
([benchmarks](../benchmarks.md#load-aware-heavy-slots-2026-11-18-featheavy-load-aware-slots)); a count of free capacity only (running steps
added to what the load leaves free) was considered and not taken: it admits a burst before the average sees it.
Old binaries (one slot) beside new ones: the first slot is shared and a container run held by an old binary keeps the new ones out (tested); the gap is that an old binary ignores `.slotN` holders and drain markers, so it can start beside new holders until every machine has the new binary.
The push gate still starts one heavy step of its own push at a time (its credit accounting), so a single push does not use the extra slots; other
agents' steps and CI do. Letting a push start several is the next step and needs its own measurement.

Distribution (same date): `heavy` is released from a `heavy-vX.Y.Z` tag by `.gitea/workflows/heavy-release.yml` (binaries for macOS arm64, Linux
x86_64 and arm64 and Windows x86_64 plus `SHA256SUMS` on the Gitea release, the crate to the `decryp7` registry when its dependencies are there), and
`./dev heavy-install` downloads the asset for the machine, verifies the checksum, installs atomically into `<dev-targets>/heavy/bin/heavy` and records
the version (tools/heavy/README.md); the engineering-playbook wrapper only looks there and says the install command when it is missing.

## Amendment 2026-11-21: no total budget, and the queue is judged by its progress

Three pushes were refused on 2026-11-21 although no row had run too long: `clippy-linux apps/dyno` was "not measured" after the 15-minute
run budget was spent by `clippy-windows` (859 s of run, 1,534 s queued; the time a step queued while a sibling row of its own push held
the slot counted as run time), the watch-rescan push lost 13 rows to the budget and then 14 and 15 rows to the 30-minute queue
allowance, and the path-guards push lost 5 rows to the allowance. The budget and the allowance were both totals over the rows of one
push, so a push with many rows could not fit however healthy each row was (lessons, 2026-11-19 and 2026-11-21). The user approved the
change on 2026-11-21 (part of the gate-hang design, `docs/research/2026-11-19-gate-hang-detection.md`).

1. **No shared total.** `BUDGET` and the credit clock (`BudgetClock`) are gone. Every row has its own cap on its own run time,
   `ROW_CAP` (60 min), counted from the moment its command starts (the heavy slot taken), never from the start of its wait. The
   watchdog and the stall judgement are unchanged. A row over its cap is still "not measured" and never a pass (ER-33).
2. **Queue wait is a state of its own.** The push logs `waiting for a heavy slot, N s so far, held by <who>` every minute, and the table
   keeps run and queued seconds apart. Waiting for the build folder (`ER-43`) is the same state.
3. **The wait ends on a stalled queue, not on its length.** `heavy run --queue-stall S` (new; `--queue-max` stays for other users) keeps
   a waiter waiting while the queue moves (a lock taken or released, or the waiter's place changing) and ends it with exit 79 only
   after S seconds of the same picture, naming the holders. `QUEUE_STALL` is 30 min, over the longest gap between two queue events
   measured (1,446 s; docs/benchmarks.md, "Pre-push heavy queue progress gaps"). The push reports it as "not measured: queue stalled,
   held by <who>" with the next step; the old per-push `QUEUE_MAX` and `PADDOCK_QUEUE_MAX` are replaced by `PADDOCK_QUEUE_STALL`.
   A closed load gate behind a taken slot counts as no progress after the same time; a wait for a build folder (a file lock, no named
   holder) ends after the same time with "another run of this checkout".
   Every wait is judged by one mechanism, `paddock_proc::queue_stall` (a changed picture of the queue, or a live holder inside its own
   cap, is progress; the same picture with nobody live for the limit is a stall), so a waiter behind a healthy 31 to 60 minute holder is
   not stalled: the holder's record younger than the waiter's own run limit counts as live. The build-folder lock uses it too (its holder
   writes its pid, start and step into the lock file). The load gate is waited for BEFORE a slot is taken (ER-43): the run keeps its
   ticket, and a slot taken just as the load rose is given back with its ticket written again under its own name (it keeps its age, so a swinging load cannot send it to the back again and again). A build-folder holder's record is stamped again when its heavy slot is taken, so the cap a waiter counts starts when the step runs.
4. **Outer bounds.** Because a wait has no total any more, the process limit of a step is the run limit plus `WAIT_BACKSTOP` (derived: twice
   the longest queue seen times the slowest healthy row, about 8 h), and the member gate's outer bound is 24 h (15 times the longest push gate
   run seen, 95 min): both only end a hung `heavy` client or gate, never a healthy run (docs/benchmarks.md, "Pre-push heavy queue progress gaps").
5. **Linux Clippy, cold volume.** Not changed to a separate warm-up phase. A cold run of one workspace was measured at 39.7 to 173.7 s
   (docs/benchmarks.md, "Pre-push Linux Clippy, native"), far inside the row cap, and the row's command is the one `./dev check
   --warm-linux` runs (`gates::linux_gate`), so a warm-up phase would run the same command twice and need a volume probe (one more
   Docker call per push) to decide. The row failed on 2026-11-21 because of the shared total, which is gone. A missing image still is
   "not measured" with the `--warm-linux` next step, as before.

## Amendment 2026-11-26: as many heavy steps of one push at once as the slots and the load allow

At the user's request of 2026-11-26 (parallel row execution), the 2026-11-15 rule of one heavy step in flight per push is dropped. The
member gate showed what it cost: train i's member gate took 1 h 45 min, 64 % of it queued and 36 % running, with the rows serial.

- A push runs as many heavy steps at once as it has workers (`heavy_limit`, `tools/paddock-dev/src/pre_push/exec.rs`): `workers` is one
  at machine load 20 or more, else one per 4 cores, at least three and at most eight (heavy's `auto_max_slots`).
- `heavy`'s slots still decide whether a step runs, and the throttle's load gate still holds steps back; a step beyond the slots waits in
  heavy's queue. Each step's threads are heavy's share of the cores (`step_threads`: cores divided by the steps in flight, the caller's own
  variables winning, ER-47). Cheap rows run beside the heavy ones, as before.
- The reason for the old rule is kept by a label: every row has its own queued seconds (`heavy`'s measure, never run time), and the
  per-row table (`row-timings.tsv`, printed after the gate table) lists queued, run and the heavy steps in flight at its start, so waiting for
  other agents is told from running.
- `PADDOCK_HEAVY_AT_ONCE=<n>` sets the number for a measurement; 1 is the earlier behaviour.
- Measured: docs/benchmarks.md, "Member gate: parallel heavy rows (2026-11-26)".
