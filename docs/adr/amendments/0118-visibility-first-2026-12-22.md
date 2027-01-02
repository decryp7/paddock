# Amendment to ADR 0118 (2026-12-22): one launcher records every program, and visibility comes first

- Status: Accepted (user, 28 December 2026; decision 908 of 2026-12-22). Changed 2026-12-23 (written after decision 908; its exact format was not put to the user point by point): the contract of the record, the limits of ADR 0131, and one
  branch with one landing (decisions 921, 928 and 929). Changed 2026-12-26: what is built, and no test watcher (decision 1744 of 25 December
  2026).
- Amends: ADR [0118](../0118-one-record-per-ci-job-written-by-one-wrapper-and-read-by-one-accessor.md) sections 1, 2, 4 and 5 (storage, the wrapper's
  reach, local runs, `ci show`, `ci watch`, budgets); the log bundle and tee of ADR [0112](../0112-job-owns-its-processes.md) (WP-14, WP-15); section 7 and WP-13 of ADR
  [0119](../0119-every-process-is-held-by-its-handle-and-ends-with-its-scope.md), for a step that succeeds; and the salvage list of decision 440 in the
  [amendment of 2026-12-16](0119-0112-0100-0103-process-fail-closed-2026-12-16.md).
- Decisions it rests on: 833 (one generic launcher), 835 (visibility in steps), 836 (the test watcher; dropped by 1744), 891 (all of it), 902 (visibility first), 908 (one plan, in
  this ADR). From the `run` design of 2026-12-17: 586 (CLEF), 617 to 621 (what is kept, where, how long), 643 (one plan; its new ADR is replaced by 908).
- Evidence heads (ADR 0091), read 2026-12-22: `origin/main` = `3897f769068481bf912d2174891c08f9cc612182`, `origin/feat/ci-host-sampler` = `36afb26894`,
  `origin/docs/adr-family-logging` = `a03173156d`, `origin/docs/adr-foundation-2` = `f6d627c6de`, and `feat/test-results-artifact` = `143585d7b7`
  (local only); read 2026-12-23: `origin/main` = `fec45d056d900523b1818da597fb2b308de15456`. No claim here is about released code.
- Evidence: landings of runs 11687 (with 11686) and 11693 (with 11692). The full working text with every measurement is
  `design-ci-shim-2026-12-22.md` in the review folder, not in git; this file is what binds.

## Why

The purpose is to see everything that runs, so that we can **reduce** work nobody needs, **reuse** results of the same input and **recycle** outputs, folders and
downloads. The recording was designed four times (0112, 0118, the `run` design, a plan of 2026-12-20) and built in small parts. In both landings the last
installer job waited about 12 minutes for one of the three Windows jobs seen at once, and compiling was 48 % and 58 % of the chain of jobs that set the length. Why one
`npm ci` took 340 s and the same one 31 s is not measured. That needs the record of this amendment.

## Decision

1. **One launcher.** `./dev ci run` and `./dev ci step -- <command>` start the command, hold it, look at its process tree once a second and write the record. The core is
   `paddock-run`'s runner as a library, with its queue off. Later it is also the job's shell for plain `run:` steps; composite actions, which a job's shell does
   not reach, get `ci step` by hand. No shim on `PATH` in CI: it misses `npm` on Windows (a `.cmd` file) and full paths, and it can turn a green step red.
2. **It never changes the command's result.** If the recorder can't start, crashes or can't write, the command goes on and the view says "not measured". Records are
   written on a second thread.
3. **Two forms.** `record.json`, the job's result, stays JSON (built, read by the green verdict). What happens over time is CLEF lines, a file for each step (`programs-<SpanId>.clef`): `Event`,
   `TraceId`, `SpanId`, `ParentSpanId`, job, step, program, exit, outcome, duration, CPU, idle time, peak memory, bytes read, written and printed, longest quiet stretch, and
   `Key`, `KeyKind`, `ReusedFrom`, `Reason`. All fields are there from the first version. A value that can't be read is `null` with a reason, never 0 (ER-33).
   The last line counts the lines. The contract below is exact.
4. **What is never written:** arguments, paths, variables, names of programs that are not ours. In CI the launcher keeps no copy of the output: the server's log is the
   masked copy. On a developer's machine the copy is masked before it is written, and, where the machine turned that on (point 9), a file beside the record holds the command line in its safe form, cut at 1,000 characters, and
   the five busiest other programs by processor and memory, by name only (decision 1677 of 2026-12-23). That file has a format of its own, so nothing that sends a record can send it. A job that can publish or sign gets no launcher and reads "not recorded".
5. **Storage: the job's artifact, 14 days.** Decisions 620, 621 and 643 are newer than the bucket of 90 days, so `ci-records`, its key and the widening of C141 are dropped
   (WP-8). Sums per landing go to `land-records.jsonl`. Local runs stay in throttle's run folder, 14 days and with no limit for their
   size (decision 1676 of 2026-12-23), deleted by throttle (ER-51).
6. **Keys for reuse.** The launcher makes a coarse key itself: commit content, step, settings, system. A tool that knows its inputs (test cache, push check, compile cache,
   installs, planner) appends its key, hit or miss and reason to the file named in `DEVKIT_FACTS_FILE`. The view names repeated work and never skips any.
7. **Generic.** Names of tools and projects are settings, not code (ER-62): `docs/runs.toml` says what each program is for. The CI server keeps its one owner,
   `tools/paddock-dev/src/ci_server.rs`, where another repository names its own by the flag or the variable; a second copy in the settings would be a second
   source (ER-22). A service has the plain name its tool gives it, never an address.
8. **No time budgets per step** (0118 section 5, WP-12): progress decides, not a clock. What counts as progress, and the limits (30 minutes of silence for a step,
   15 minutes of CPU for a spin), are ADR 0131's.
9. **Recording is off by default, in the launcher and in throttle.** A developer's machine turns it on for its own commands with `record = true` in throttle's `config.toml`
   (decision 1677 of 2026-12-23: opt-in per machine); `DEVKIT_RECORD=1` or `=0` decides for one call, and throttle never records in CI. The launcher records only where `DEVKIT_RECORD=1` is set; without it, it starts the command as `bash` would. `ci.yml` sets it, except
   on a tag, in a release's call and in a job that holds a publishing or signing secret. A test holds this before the first `ci step` goes into a shared action.

## The contract of the record

Built with this text: `crates/paddock-run/src/programs.rs` (types, writing and reading a line), `programs/read.rs` (a whole record) and
`tools/paddock-dev/src/run_settings.rs`. `launch.rs` writes it.

| `Event` | Keys, beside `@t`, `V`, `TraceId`, `SpanId`, `ParentSpanId`, `Job`, `Step` |
|---|---|
| `step.start`, `program.start` | `Program`, `Pid`; `step.start` also `CommandSpan`, `Kind`, `SessionId`, `Purpose`, `Repeats`, `Commit`, `Os`, `Cores`, `MemoryBytes` |
| `step.end`, `program.end` | `ExitCode`, `Signal`, `Outcome`, `EndedBy`, `DurationMs`, `CpuMs`, `IdleMs`, `PeakBytes`, `ReadBytes`, `WrittenBytes`, `OutputBytes`, `LongestQuietMs`, `LastSign`, `Looks`, `LooksNotMeasured`, `Judged`, `JudgeDue`, `JudgeLooks`, `JudgeNotMeasured` |
| `sample`, every 5 s | `CoresBusy`, `FreeBytes`, `Pressure`, `OtherCores`, `DiskFreeBytes`, `StepPrograms`, `StepThreads`, `AllPrograms`, `AllThreads` |
| `reuse` | `Key`, `KeyKind`, `Hit`, `ReusedFrom`, `Reason` |
| `service` | `Service`, `Tries`, `DurationMs`, `Answer` |
| `build` | `Program`, `Built`, `Fresh`, `FromCache`, `Stale` |
| `output` | `File`, `Bytes`, `Sha256`; or `Asked`, `Missing` |
| `leftover` | `Programs` |
| `record.end` | `Lines`, `Dropped` |

- **Version and strictness.** Every line carries `V`, now 2. The reader takes 1 and 2 and refuses a file of any other version as a whole, naming its version. An unknown event or key, a
  missing key or a wrong value refuses the line, and its step is not whole. Skipping unknown keys was the other choice: then a misspelled key reads as
  "not measured" for ever. The price: a new key raises `V`, and records up to 14 days old need the tool of their commit, unless the reader keeps the older version.
  **Version 2** (December 2026) added the run and the machine to `step.start`, disk, programs and threads to `sample`, `output`, `leftover` and the outcome `not ended`. In a line of version 1 they read as nothing said. The reader's 1 goes
  14 days after the tool that writes 2 has landed (`READ` in `crates/paddock-run/src/programs.rs`, and its test).
- **A step with no record** (its record could not be made, or its process could not be looked at) leaves `unrecorded-<pid>-<time>.txt` beside the run's records, with the step and why. Both readers show it as not measured. Where the folder cannot be written, only the job log says it.
- **The run in `step.start`** (`About`): `Purpose` and `Repeats` are what the caller set in `DEVKIT_PURPOSE` and `DEVKIT_REPEATS`; in CI the purpose is the run's role when nobody said another, and a rerun of failed jobs repeats the
  run it names. `SessionId` is the value of the one variable that `session` in `docs/runs.toml` names, on a developer's machine only. `Commit` is CI's; on a developer's machine it is `null`. What is secret in the purpose is taken out.
- **What a step made** (`output`): the caller names the files (`ci step --made '<pattern>'`), the launcher writes name, size and SHA-256 once the command has ended well. They come after `step.end`, which is written first, and have 60 s of their own: a file not read in that time has its name, and its size and checksum are not measured. A pattern that names no file, and a file whose name cannot stand in a record, each leave a line with the pattern and why (`not there`, `name refused`, `unread` when a folder on its way could not be read).
- **The tools' versions and what each cache step found** are one value per job, so they stand in the job's result record (`metrics` of `record.json`: `tools`, `caches`), not in a step. The programs come from `tools` in `docs/runs.toml`; the
  caches write their line through `conformance/ci/cache-report.sh`, a host's kept folders through `ci node-caches`.
- **To do a step again:** on a developer's machine the file that never leaves it has the folder beside the masked command, and `./dev runs log <landing>` prints both as one line. In CI `runs log --errors` prints the first line of the failed step's
  script from the job's log; a command line never stands in the record (decision 1677). No test runner here draws a seed or an order, so there is none to keep.
- **One launcher, one step, one file:** `<folder>/<TraceId>/programs-<SpanId of the step>.clef` (`file_of`), made new and never appended to. So a launcher inside another
  (`ci step -- ./dev ci run`) or beside it never writes into a file of another. `TraceId` begins and ends with a letter or digit, so it is a plain folder name on every system.
  **A span is made only from a process** (`Span`): `<pid>-<start in µs>` for a program, with `-<n>` for the n-th step of the launcher that is this process. The reader refuses any other span, and a program whose
  `Pid` is not its span's. A `step.start` names the process of its command the same way (`CommandSpan`). A second launcher with the same span finds the file there, runs its command and records nothing.
- **A run is the folder of its `TraceId`** (`read_folder`): all its files, no other folder, so what an earlier job left is never read. A bad file is named and hides no other. A
  record has no size limit (decision 1676 of 2026-12-23); the reader refuses, by name, only a file over 256 MiB, which no step writes. **Clean-up:** in CI the folder is `job-record` in the job's own `RUNNER_TEMP`, which
  goes with the job's folder (ADR 0025), so nothing else deletes it; of a cancelled job the server takes no artifact, so its last step prints the start and end of each recorded step into the job's log, and the reader takes them from there. A record on a developer's machine stands beside its run log and goes with it
  (`throttle-runs` in `docs/kept-folders.toml`).
- **Whole** is a step whose file opens with `step.start` and closes with one `step.end` and `record.end`, whose count (`Lines`) is right, whose every line has the run, job, step and span
  of its start and of the file's name, and whose every program has one start and one end. Any other is "not measured". Lines need not be in the order of `@t`. A step without a file leaves no
  trace, so a view compares the steps with the job's list.
- **A program in two files is counted once.** An outer launcher also sees what the inner one started, under the same `SpanId`; the innermost whole step has it (`RunRecord::programs`), and the command of a
  step is that step, not a program of the one around it. How deep a step is comes from every file whose place can be read, also a cut one. On Linux two launchers can read boot times one second apart, so equal pids whose
  starts differ by exactly that are one program. The numbers of a `step.end` cover everything below that step, so steps inside one another are never added up.
- **Not read is `null` with `<Key>Why`,** one of six words: `not offered`, `not allowed`, `gone before a look`, `still running`, `switched off`, `reading failed`. The word list is closed,
  so no path or message gets in this way.
- **Names.** `Program` is a file name listed in `docs/runs.toml`; one function makes it (`Program::of`) and writes `other` for the rest. `Service` and `KeyKind` are lower-case
  words with hyphens and no dot, so never an address. `Step` is the name given to the launcher, never the command; `Job` is the job's name. Both are text a person wrote: a word with
  the marks of a command, a path, an address or a setting, or over 32 characters, becomes `?` (`Build ./dev` is `Build ?`), and `unnamed` stands for a title of which no word is left. A view sends the names of the
  job's list of steps through the same function (`Title::given`) before it compares; two steps can then have one title. The type cannot know a short secret in plain words.
- **Kind** of a step, given by its caller: `setup`, `compile`, `test`, `check`, `installer`, `other` (also when nothing was given). A view sums time by it, not by the program: `npm`
  installs, builds and tests.
- **Outcomes:** `ok` (code 0), `failed` (another code, or a signal), `not known` (it ended and nobody could read how, as below the step's command on some systems), `cancelled`,
  `ended with its step` (the step had failed), `ended by judge`, `released` (still running), `not ended` (told to end and still running at the launcher's last look). An outcome that does not fit the exit code or signal is refused. `Judged` says `alive`, `silence`, `spin` or
  `waiting`, also when the judge only reports. **`waiting`** is silence over the limit with a proof that still holds at the look: throttle's own status says the program waits in its queue, or the last thing it printed is
  cargo's "Blocking waiting for file lock on ...". Silence, no processor time or a lock file on the disk prove nothing. It never ends a program; the job's own limit ends a wait that never does.
- **Who is left** (`leftover`): when the end of a step did not end every program, this says how many still run, at least, and each that could be named has its own `program.end` with `not ended`. `Programs` is `null` when
  it could not be found out. The launcher also writes one line for the person, with the names or the reason. Nothing is written when nobody is left.
- **Facts file.** The launcher makes one for each step and names it in `DEVKIT_FACTS_FILE`. A tool appends whole `reuse`, `service`, `build` or `output` lines without place (`TraceId` to `Step`); the launcher
  adds the place and counts a refused line in `Dropped`. Unset: the tool writes nothing. Why a result was not reused is one of: `no record`, `could not be read`, `inputs unknown`, `too old`, `not trusted`,
  `switched off`, `fresh on purpose`.
- **Why a build took longer** is in `build` and the samples: how many packages cargo began to build (`Built`, failed ones included), how many were fresh, how many compiler calls the compiler cache answered (`FromCache`), and why the first built one was not fresh (`source`, `dependency`, `settings`, `environment`,
  `not built before`, `other`, `nothing`), beside the cores other programs used. cargo prints a line for each package it builds; the fresh ones and the reason only with `--verbose`, or `fresh` in its
  JSON messages. What was not asked for is `null` with `not offered`. `nothing` stands exactly when no package was built; any other pair is refused.
- **Bounds:** 4 KiB a line and no limit for the file (decision 1676 of 2026-12-23: it was 2 MiB). What waits in memory for the disk is at most 3 MiB (`Room`; 2 MiB before version 2, whose samples are longer: an hour of them must fit): six eighths for programs, one for samples, one for facts,
  and `step.start`, `step.end` and `record.end` always have room. A line gives its room back when it is on the disk. The start of a program keeps the room for its end, so an end is written exactly when its start was,
  however late it comes. What a slow disk leaves no room for is counted in `Dropped`, also an end whose start was left out: `Lines` and `Dropped` together are everything that was offered. When the server refuses the
  upload, for its size or any other reason, the job's log says so with the size, and its steps follow there as after a cancel.

## What happens to a step's processes (replaces this part of 0119 section 7 and WP-13)

Every command still runs in the job's `Scope`. **After success,** a helper that is still running is released, not ended, and listed in the record with its program, pid and
start: a step may start something for later steps on purpose, such as the compile cache server. If it still holds the step's output, nobody reads that any more: on Unix
its next line there ends it (`SIGPIPE`), so what is meant to stay writes to a file or to nothing. The job's clean-up of 0112 ends it. That clean-up is not on main yet; until it
is, the end of the job works as today. **After a failure or a cancel** the launcher ends the tree and lists it, as 0119 says. **After a hard kill of the launcher** the
operating system (Windows) or the guardian (Unix) ends the tree; nobody is left to list it, so the record shows a start without an end and the helpers last seen.

## The salvage of 0112 (replaces this part of decision 440)

Decision 440 salvages WP-13 to WP-16 from the local branch `feat/adr0112-wp1-owner-trait`. Its other packages are not touched.

| Package of 0112 | Now | Days in 0112 |
|---|---|---|
| WP-13 file sink, common fields, ids | still salvaged under 440; its three `PADDOCK_LOG_*` ids become `DEVKIT_RUN_ID` and `DEVKIT_PARENT_ID` | 0.5, stays in 440 |
| WP-14 output tee | not salvaged: decision 4. Its masking code and tests (multi-line values, values masked before a cut) are the start of step 3 | 0.5, leaves 440 |
| WP-15 log bundle, merged view, upload | not salvaged: decision 5 and `runs log` | 0.75, leaves 440 |
| WP-16 log schema, generated check | still salvaged under 440, with the fields of this text; the record of the programs is checked by it when it lands, by step 2's tests until then | 1.25, stays in 440 |

**No hour counts twice.** The 1.25 days of WP-14 and WP-15 and the 0.5 day of 0119 WP-13 leave the 17.5 to 19.5 days of decision 439, because steps 2 to 4 do that work.
That estimate gave the CI part only as a wide guess (3 to 5 days), so the new sum is a guess too: about 15.75 to 17.75.

## Where each view lives

| Question | Command | Replaces in 0118 |
|---|---|---|
| Where did the landing's time go, what is at stake, who held the slot? | `./dev runs why <run>`, `--last`, `--day` | `ci show` (WP-9) |
| What runs now, here and in CI? | `./dev runs watch` | `ci watch` (WP-12) |
| What was printed and logged, in time order? | `./dev runs log <run>` | the log in the run folder (section 4) |
| Why is it red, and did it fail like this before? | `./dev runs log <run> --errors` | – |
| What did its programs use, what was reused, what was done twice, what did it keep on disk? | `./dev runs log <run> --program` | – |
| What did it warn of, a helper that was not live first? | `./dev runs log <run> --warnings`; a landing prints it when its run is over | – |
| The picture | `./dev runs open` (built) | – |

`runs why` goes back from the job that ended last: to the job it `needs`, read from the workflow at the run's commit through the job model of `paddock_ci_config`, or to the job, of any
run, whose end freed the slot. It ends with the blocks of the landing sorted by seconds at stake. A neighbour or a job it can't read is "not measured".

## Steps

| Step | Hours (estimate) | Enforcing test or check, as planned |
|---|---|---|
| This text | 3 | – |
| 1. `runs why` | 11 | replays of 11687 with 11686 (slot explained) and without it ("not measured") |
| 2. The recorder, Windows jobs first | 14 | one test per way to fail; a cut or missing record is never 0; a helper is alive and listed after success, ended and listed after a failure (the test of 0119 WP-13), ended after a hard kill; the two release workflows that use `bundle-app` leave the recording off |
| 3. Local logs masked | 4 | a planted secret, also cut across two reads, is not in the file |
| 4. `runs watch`, `runs log`, the ids | 8 | a landing, its CI job and a program join by id |
| *Smallest useful version* | *40* | |
| 5. Seen before | 3 | the same failure in two recorded runs is named |
| 6. The recorder on Linux and macOS | 6 | as step 2 |
| 7. All output through the launcher, size limit | 6 | a full or slow disk changes neither result nor speed |
| 8. Reuse facts, outside services, what was skipped | 10 | the same step twice shows as repeated; one changed input does not; a sample repository in CI |
| 9. How it ended and by whom, growth, run id in app logs | 4 | – |
| 10. The other steps | 12 | the unwrapped-step check of 0118 section 6, id by `./dev check new-id --reserve` |
| 11. The judge: reports in the trial runs, ends when it lands | 8 | a slow healthy program under load: 0 ended |
| 12. Delete `pre_push/stall.rs` and `history.rs` (done with roadmap 2156, 2 January 2027) | 4 | – |
| 13. The test watcher (836): **not built** (decision 1744 of 25 December 2026) | 18, not spent | none; nextest's 15 minutes stand (C114) |
| 14. C201 reads product code (built with roadmap 1807: the tool and six crates; the others with 1731) | 8 | C201 |

About 119 hours, 18 of them in decision 836. Decision 908 was made on 109; the independent review added 10. These hours replace WP-5, 6, 8, 9, 11 and 12 of 0118; WP-3, 7, 10,
15 and 16 stay as they are. Prerequisite of step 11: ADR 0131 on main, which comes with this change. A blocking check starts with zero findings (ER-41).

**One branch, one landing** (decisions 928, 929; the full version, 921). All steps were planned on `feat/ci-shim`. As built: steps 1 to 3 landed
with it, steps 4 to 9 with `feat/ci-shim-2`. The program `run` landed as `d5ac22f513` ([its plan](../../plans/run-one-program.md)) with step 10, the sample repository of step 8 and the
part of step 11 that reports. Open: ending a stuck step, with step 12 (roadmap 1742), and the other crates of step 14 (roadmap 1731). Not built: step 13 (decision 1744) and the register of known
helpers (decision 1715). The order that was planned:

| Order | Steps | What it proves before the next |
|---|---|---|
| The contract above | | types, samples and refusals |
| `runs why`, seen before; launcher and recorder on three systems at once | 1, 5; 2, 6 | same results, exit codes and bytes as on main |
| Facts and a sample repository; this Mac; the other CI steps with the check for unwrapped ones | 8; 3, 4, 7, 9; 10 | masking, jobs with credentials |
| Product code read by C201 | 14 | |
| The judge, last, on a branch of its own; the old judges and fixed limits go | 11, 12 | full runs with no healthy program judged hung, then ending is switched on before the landing |

So there is no week of report-only on main; trial runs on the branch take its place, and nothing waits for a run after the landing. If the judge does not prove itself, its branch
stays out, `stall.rs` and `history.rs` stay, and the rest lands. The estimate with the register, the test watcher, the trials and the reviews was 149 to 171 hours.

## What it takes from other texts

| Text | Taken | Stays there |
|---|---|---|
| 0112 | log fields, masking, view in time order; its tee and log bundle are replaced | the job as a fixture, its ledger and clean-up, the log schema |
| 0055 (branch, Proposed) | stable event names; a missing end means "did not end"; readers never guess. `EventId` in the landing's events becomes `SpanId` | the app half, written anew when an app is active; it is not brought to review |
| 0131 (accepted 28 December 2026, on main with this change) | the definition of progress and its limits | everything; its limits changed on 2026-12-23, with their measurement there |
| 0119 | the job's `Scope` around every command and the list of ended processes (WP-13), changed for a step that succeeds | everything else: held starts, lifetimes, the ban on others |

## Common practice (ER-37)

[Buildkite](https://buildkite.com/docs/pipelines/waterfall) and [Datadog](https://docs.datadoghq.com/continuous_integration/pipelines/) show waiting time and, in Datadog, the critical
path; [Bazel](https://bazel.build/advanced/performance/json-trace-profile) writes a profile with the critical path and CPU by default (pages read 2026-12-22). Steps 1 and 2 are that. Hosted services are
left out: one user, private code. Judging by CPU and I/O goes beyond them, because load must never turn a job red. Fallback: stop after the first 40 hours.

## Open

- The limits of ADR 0131 (30 and 15 minutes) are accepted since 28 December 2026. The recorder measures the longest silence of every step; the limit of a step comes down with that number. A single test
  has nextest's 15 minutes of time (decision 1744).
- The CI bucket `ci-records` and its keys can be removed by the user; no code on main reads or writes it.
