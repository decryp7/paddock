# One program `run`: plan for the branch after feat/ci-shim-2

24 December 2026, fifth version. **Proposed.** Parts 1 and 2 are built on `feat/run`, the rest is not. It answers `review-run-one-program-2026-12-23.md` (4 P1, 7 P2, 2 P3) and the four points of its second look.
Status: Proposed. This file is the plan of the branch `feat/run` (base `origin/main` 401337b061). The documents it names without a link are working papers of the review folder and not in git.
Read: `feat/ci-shim-2` at `7fba5a80e7` (two reviews, not cleared yet, so this branch starts from its fixed head), the roadmap, ADR 0131 (Proposed), the amendment to 0118, `run-design-2026-12-17.md`, `design-ci-shim-2026-12-22.md`, `design-ci-shim-one-build-2026-12-23.md` ("the build brief" below) and `test-watcher-711-2026-12-21.md` ("the watcher design").
Covers 1675, 1132, 1539, 1207, 1540, 1541, 1640, 1655, 1677 (typed commands), 1684, 696, 700, 1123, 836, 838 and 1090.
**Changes decisions:** 627, in one detail: the thread number goes in as an argument and not as a variable, because the compile cache counts every `CARGO_` variable and would find nothing. 670 is built as decided (part 11). Where a newer decision already replaced an older one, section 12 names it.

**What the fifth version changes** (the coordinator's answer of 24 December to a question from part 2): there is no second program. `./dev`'s own program answers to several names. The numbers and the conditions are in section 2; part 2, part 6, part 10, risk 4 and the row of 1675 follow it.

## In short

- **One crate, `crates/paddock-run`.** `./dev` calls it in its own process. The same program, called `cargo`, `git` or `run`, is the front for commands typed by hand and the watcher around each test. No second program is built, stored or fetched.
- **Delete first, move second.** The queue has been off since decision 584. About 7,000 lines go before anything is renamed.
- **A push check becomes a recorded run like a CI job:** each row is a step. That is most of 1684.
- **The short wait follows 696 and 700:** wait only while the machine is really full, landing work first, no counting, the same in CI, where the runs of a landing don't wait.
- **No list of programs to spare** (decision of 24 December 2026). The compile cache's server is started before the step, so no step's end reaches it. Whether a healthy compile can look idle is measured in T4.
- **One branch, one landing, everything in it** (928). The sum is **161 to 191 hours** on the list's scale, with trials and reviews; 22 to 28 of them are the shell twins of 670. The first version said 94 and had left out the register, the trials, the placing of the program, what steps 4 to 9 leave open and the twins.

## 1. What exists

| Part | Now |
|---|---|
| Launcher, record, masking, `runs log`, `runs why`, `runs watch` | built (`launch.rs`, `launch/`, `programs.rs`, `mask.rs`); `runs watch` never shown on a live command |
| Steps 4 to 9, still missing | the sample repository in CI, free disk space and tool versions, threads, session id, purpose, repeat command and outputs of a run, `SpanId` in the landing's events, the run id in our apps' logs. Not found in the code by search; review B says the first |
| Step 10 | `ci.yml` names the launcher 43 times in 73 `run:` steps; most of the others are short shell. Shared actions: 62 `run:` steps, only `app-gates` uses it (7). Other workflows: `publish.yml` (3), `debrief.yml` (1) |
| Step 11 | limits in `docs/runs.toml` (30 min step, 15 min test, 15 min processor time), `mode = "report"`. The launcher writes "no judge" on every line. `HangWatch` counts time, not looks |
| Step 12 | `pre_push/stall.rs` (531 lines) and `history.rs` (260) still there, report-only since November (1135) |
| Step 13, the watcher | nothing; watcher design, revision 6 (its register is dropped, section 7) |
| Step 14 | C201 reads test code only |
| Queue | off, but complete: lock, slots, tickets, load gate, replay: 4,082 lines in ten modules, 3,009 lines of tests |
| `paddock-shim` | 1,100 lines, installed nowhere, takes a slot from the queue that is off |
| Tool cache | `~/.paddock-dev/bin/<hash>/`: one entry per state of the sources, built or downloaded by the `./dev` script; `tool_cache.rs` gives each run its own copy. `heavy_tool.rs` adds a second build for `throttle` |

## 2. The shape

```
crates/paddock-run/src/   launch, programs, capture, mask, exit, machine (from gate.rs), wait (new), front (from paddock-shim), watch-test, cli
crates/paddock-run/src/bin/run.rs         the smallest program: a few lines, for another project and for the crate's own tests
tools/paddock-dev/src/main.rs             asks `paddock_run::program::named` first of all: what am I called?
./dev run [options] -- <command>          the crate, called directly
./dev ci step, ./dev ci run, push rows    the same function, with a step name and kind
cargo, npm, npx, node, git                `./dev`'s program under that name, for typed commands
test-watch                                `./dev`'s program under that name, around each test
```

**One program under several names, and not a small one beside `./dev`.** The fourth version wanted a second, small program because `./dev`'s was thought to take 20 ms to start. Measured, it doesn't (this Mac, release build, median of 150 starts; the full table is in `docs/benchmarks.md`, "The start of `./dev`'s program by the name it is called"):

| Program | One start | 2,000 starts, 14 at once |
|---|---|---|
| `./dev`'s (36.8 MB), which looks at its name first | 3.4 ms | 1.37 s |
| the small one (2.2 MB) | 2.8 ms | 1.38 s |
| `/usr/bin/true` | 1.3 ms | 1.20 s |

A second program would save 0.6 ms per start here and cost a second file in the build, the store, the download and the upload, with a check that both belong together. rustup does it the same way (section 9).

**Four conditions** (coordinator, 24 December):

1. **Generic (604).** The names, the look at the own name and what each name does are in the crate, which knows nothing of Paddock. `./dev` calls one function first thing in `main`. A test of `tools/paddock-dev` reads the crate and refuses an app's name, the project's and the server's. The sample repository in CI (part 4) builds a program of a few lines from the crate alone. So another project can use it without `./dev`, and the way back to a small program stays open: it exists already as `src/bin/run.rs`.
2. **The front does not hang on `./dev`'s store.** The table below says who owns the installed copy. The name comes before anything else `./dev` does: no repository, no settings, no log.
3. **Windows is measured before part 10:** cold and warm start and 14 at once, the virus scanner as it is on the runner. More than about 5 ms per test over the small program: then the small one is built after all. Measured on 24 December (docs/benchmarks.md, "The start of `./dev`'s program"): 2.5 ms per start, about 1 ms with 14 at once. So it stays one program. One folder of over 156 GiB is still to be read with the new way, when a job uses one.
4. **git's front is measured here with the real program,** not with an empty one. The limit is about 5 ms per call.

**Who builds, places and updates it:**

| Question | Answer |
|---|---|
| **Built by** | the `./dev` script, as today. One program, one hash, one cache entry. No release, no installer; `heavy_tool.rs` and `tools/throttle` are gone |
| **In CI** | it arrives with `./dev`, nothing changes |
| **In a checkout, for the tests** | `./dev` puts a copy at `<repository>/.run/test-watch` (`.exe` on Windows; ignored by git) through the shared `program_file::place`. In CI the step that pins `./dev` does it; here `./dev worktree ready` (an entry in `docs/prerequisites.toml`, made by `worktree add`), and the launcher when a nextest command starts and the copy's hash is another. It goes with the worktree |
| **For typed commands: whose is it** | the folder's. `run front install <dir>` puts a copy of the program into `<dir>` itself, under its hash, and points the names at it. Nothing outside `<dir>` is needed, and nothing else cleans it. The person who installed it owns it |
| **Renewed by** | the same command, by hand. `./dev land` prints one line when a landing changed the crate. An older copy keeps working: it needs nothing of the repository |
| **Removed by** | `run front remove <dir>`, or deleting the folder. A renewal removes older copies that nobody runs |

**What may go wrong with the installed copy** (part 6, one test each; the real tool runs in every case):

| Case | Why `git` and `cargo` still run |
|---|---|
| **Pruned:** the program is gone | macOS and Linux: the name is a link to nothing, and a search along `PATH` passes over it. Windows: each name is its own file, so there is nothing to miss |
| **Half-written** | written beside its place, checked, then renamed. A cut leaves a file without a name on `PATH` |
| **Older** than the repository | it reads nothing of the repository, and `DEVKIT_RUN_*` values it does not know are left alone |
| **Broken:** it does not start | the install starts it once under a tool's name and moves the names only when that worked; if the front itself fails later (no log folder, full disk, a crash of the recorder), it goes on to the real tool |

One case stays: a copy that is damaged on the disk after a good install. The system refuses it, and so would any other tool on `PATH`; `front install` repairs it.

**Options.** `--max-wait <time>`, `--no-wait`, `--stall <time>` (0 turns it off), `--run-max <time>` (`90s`, `30m`, `2h`; a plain number is seconds), `--priority low`, `--threads <n>`, `--no-copy`, `--name <n>`. `./dev run --look` only answers whether a heavy step would start now. One function builds and reads this line (1655), and a test refuses a second place that puts it together.

## 3. Order

All in one branch, one landing (928). Each part is one or more commits, moves apart from changes. **There is no early cut.**

| # | Part | Files | Goes | Hours |
|---|---|---|---|---|
| 1 | **The queue goes.** Kept: `SysLoad` (moves to `machine.rs`; used by `ci_build_jobs.rs`, `env_health/read.rs`, `launch/machine.rs`) and what `procs.rs` takes from `record`. `heavy-history.tsv` is moved into the new history (section 4) | `paddock-throttle`: lock, core, slotfile, store, record, replay, waitfor, history, fsinfo, the load gate, half of `runner.rs` and `status.rs`; `paddock-dev`: `priority.rs`, `light.rs`, flags, `slotflow.rs` | about 7,000 lines with tests; `./dev wait --plock`, `throttle mark`, `ci run --heavy` | 11 |
| 2 | **One crate, new name, one place.** Pure moves and renames; one program that looks at its name first; recorded runs in `ci_runs/replay.rs` keep the old job name. The generator for `sites` in `docs/kept-folders.toml` and for the command goldens (506 in 1655) | both crates to `crates/paddock-run`, `main.rs`, `run_step.rs`, C141, C186 | `tools/throttle` with its workspace and lock file, five CI steps, `throttle-release.yml` (661), `fetch-tool-deps`, `throttle-install`, `heavy_cmd.rs`, `heavy_install.rs`, `heavy_tool.rs`, `throttle.rs` | 15 to 16 |
| 3 | **An output target per step, then `./dev` calls the crate.** *First commit:* `Step` gets a target: this process's output, or a log file and a reader. Today `launch/output.rs` writes to this process's own output, and rows run in parallel. *Test:* two rows at once, one cancelled: two logs, no line in the wrong one, the other row green. *Then* push rows, `gen check` and `ci run` become steps | `launch.rs`, `launch/output.rs`, `pre_push/exec.rs` (4,167 lines), `generators/run.rs`, `ci_run/mod.rs`, `wait.rs`, `merge_check/gates.rs` | `row-timings.tsv`, `THROTTLE_END_FILE`, `THROTTLE_STATUS_FILE`; the reader of the history (`expected_secs`) and its file go in part 9 | 20 to 24 |
| 4 | **npm in CI in the view:** the setup step tells what the npm and Angular caches answered, `npm ci` runs as a step (1054). **And what steps 4 to 9 leave open** (second row of section 1). New fields raise the record's version once; the reader keeps version 1 for 14 days | `.gitea/actions/node-caches`, `facts.rs`, `programs.rs`, `land/events.rs`, `paddock-log`, a sample repository with its own `runs.toml` | – | 13 to 15 |
| 5 | **The short wait,** section 5 | `wait.rs`, `machine.rs` | `review/ok-to-build.sh`, the text of 584 and the limit of two builds in AGENTS.md and docs/dev-setup.md | 8 to 9 |
| 6 | **Typed commands,** section 6, with the four cases of section 2. The front knows no project, so `front install` writes the folders of the program that installs it (`dir`, `runs`) into its settings file; until then its records go to the per-user folder and no view shows them. *Test:* a typed command is in `./dev runs` | `front/` | – | 8 to 9 |
| 6b | **Command rules for agents** (1554): one engine in the crate, asked by the fronts, by the hook of Claude Code and by git's own pre-push hook; the landing renews program and rules. Built, and switched on by the user after the landing ([amendment to ADR 0083](../adr/amendments/0083-command-rules-2026-12-25.md)). *Test:* 851 commands with the answer each must get | `rules/`, `front/judge.rs` | 6 | 35 to 44 |
| 7 | **The compile cache's server first,** section 7 | `local_sccache.rs`, `ci_setup_rust.rs`, `cmd/run.rs` | – | 1 to 2 |
| 8 | **The judge,** section 7: counts looks, a spin in processor time; reports | `paddock-proc/hang.rs`, `launch/tree.rs` | every fixed limit of section 7; `classify` and `DEFAULT_SECS` in `quiet.rs` | 13 to 15 |
| 9 | **The two old judges go,** in the commit that sets `mode = "end"` and not before: until then both have 30 minutes, and one log can hold "stuck? ... (the judge only reports)" and "hung ... ended the command"; with both able to end, chance would decide what the record says. A command without a record has no judge, and the old limit is all that watches it: this part says what takes its place. The view that shows what the judge found and where it could not look belongs here too | – | `stall.rs`, `history.rs`, their switch, `step-history.jsonl` | 2 to 3 |
| 10 | **The test watcher,** section 8. **Its first hour is the try on Windows** | the seven `.config/nextest.toml` left after part 2 and their generator, C114, amendment to ADR 0121 | `terminate-after` in all seven files | 18 |
| 11 | **The remaining CI steps,** and a test that a step which starts a program named in `[kinds]` goes through the launcher; section 7 (10 to 12). **The five shell twins go** with their parity tests (670), section 7a (22 to 28) | workflows, shared actions; the `dev` script, `ci_isolation/`, `ci_setup_rust.rs`, Debrief's two CI scripts | `build-jobs.sh`, `sccache-stats.sh`, `build-folder.sh`, `job-isolation.sh`, `kit.sh` (1,013 lines) and what only `kit.sh` chooses (about 1,000 more), `kit.test.mjs`, `job-isolation.test.mjs`, `parity-twins.test.mjs` | 32 to 40 |
| 12 | **C201 reads product code,** about 170 places, with 1090 | `check/c201.rs`, `conformance/c201.toml` | – | 8 to 9 |
| 13 | **Trials, their fixes, three reviews, the landing** | – | – | 12 to 20 |
| | **Sum** | | **about 13,000 lines and the tests of the twins** | **161 to 191** |

- **The try on Windows needs no other part.** It can run on day one on a throwaway ref. If it fails, only the wrapper line of part 10 changes.
- **Why more than the review's 135 to 155:** the twins of 670 (22 to 28), what steps 4 to 9 leave open (10 to 12) and 1655's generator (3) were in nobody's sum, and 696 on the runners and for landing work was not in part 5. If the fix round of feat/ci-shim-2 brings one of the open points, its hours fall away.
- **By the clock** I give no figure. Steps 4 to 9 went much faster than the list, but the trials run at the machines' speed.
- **Release and signing jobs stay unrecorded** (`DEVKIT_RECORD` empty; `ci_step_switch.rs` holds it, with its control). Parts 2 and 11 change shared actions those jobs use, so rule 54 runs for the apps the plan names.

## 4. How the old names end

A running agent uses the `./dev` and the throttle of its own tree. This branch changes neither. What two trees share:

| Shared | What happens |
|---|---|
| Logs in `<dev-targets>/runs` | same folder and names. The first line stays `throttle: run-log v1; ...` (`capture.rs:267`) and the last line keeps the old key beside the new one: an old `./dev wait --run` checks both. They go with the alias below |
| `<dev-targets>/throttle/running` | the new folder is `<dev-targets>/run/running`; views read both. The wait counts neither |
| `heavy-history.tsv` | **moved, none lost** (1640): its lines are copied into the new history with their source named. *Test:* as many lines after as before, a second start copies nothing twice. An old tree may still write there, so the copy runs again until the alias goes |
| Activity log (33 MB), old lock files, the folder `<dev-targets>/throttle` itself | nothing of the new program reads or cleans them, only older worktrees do. The folder goes with the name `./dev throttle`, by the user's list (1683) |
| Copies in `~/.paddock-dev/bin` | the cache's own clean-up |
| `THROTTLE_HELD` in old trees | the front steps aside when it is set and its process lives, as it does inside a new step. Otherwise a step of an old tree is recorded twice. *Test:* one record, not two |

- **`./dev throttle -- <command>` keeps working** as a second name of `./dev run` and prints one line with the new one. Its old flags (`--high`, `--light`, `--slots`, `--gate-load`, `--queue-*`, `--priority train`) are **accepted, named in that line and have no effect**; `--priority train` means "landing work first". The alias goes in the next tools branch, once no worktree is on an older main; the folder `<dev-targets>/throttle` goes in the same step, by the user's list (1683).
- **`./dev heavy` and `heavy-install` end at once.** They have warned since 26 November. The error names `./dev run`. **`HEAVY_*` and `PLOCK_*` are named in a warning and end nothing** (changed after the early review of parts 1 and 2): they have no effect on a step, so one that is forgotten on a runner, or set for the playbook's `heavy.sh`, must not turn every step red.
- **Kept:** `off` as an answer for tests, the exit codes 64, 78, 80, 81, 126, 127. 75 and 79 belonged to the queue and go.
- **Before the landing:** the hook `no-local-installs` must know `run`, else `./dev run -- cargo install x` passes it. Test first.
- **Texts:** AGENTS.md, rules 41 and 80, ADR 0102 (its end), dev-setup, kept-folders, generators, known-copies, gitleaks paths, the brief template, the land-train skill.
- **Outside this repository:** the playbook's `heavy.sh`, its test and the texts that name it (ER-24). The coordinator changes them.

## 5. The short wait

**What was decided.** 696: "Wait while CPU or memory is busy (with a max and a reason line); waiters line up and start one at a time a few seconds apart so each sees the last one's load; landing work first; no slots, caps or counting of running work. Same check on the Mac, runners and before starting a builder." 700: "only while the machine is too busy (cores fully used, or free memory below the job's measured need; safe default without history), not for a calm moment. After the maximum wait it starts anyway with 1 thread and a warning".

**They do not contradict each other.** 700 calls itself a refinement of 696 and says what "busy" means. 1123 is the coordinator's own entry; its script waits for 45 % idle and counts heavy steps, which is what the two decisions exclude. From 1123 stays that idle time is read and not the load average (load 66 at 89 % idle). "At most two heavy builds" was agreed only until this is built.

**The shape: one lock, one look, one longest wait.**

1. **Lock.** A waiter holds one file lock while it looks and for 5 seconds after its start. The system frees it when its process ends.
2. **Look.** Start unless the processor was under 5 % idle over the last 3 seconds, or free memory is below what this step needs. Need is the highest `PeakBytes` of the same step's last good runs here; without history 8 GB. A value that can't be read never blocks: start, and say "not measured".
3. **Longest wait,** 10 minutes, the time behind the lock included. Then the step starts with one thread and a warning in the run's summary. Never red.

- **Landing work first, on this Mac:** `./dev land` holds a second small lock while it waits. Others who find it held give the first one back. Whoever asks holds that lock for a moment too, so the landing tries for it again in each round until it has it.
- **Landing work first, in CI:** runs that `./dev land` starts, its failed-only rounds included, pass `--no-wait`. Their jobs hold a runner slot, and full processors are normal there; a wait of 10 minutes and one thread would slow the landing itself. The landing says so by an input of the workflow. All other runs wait. *Test:* the job model shows `--no-wait` for a landing and none for another run.
- **Who waits:** a run, once, before its first compile or test step (`[kinds]`). Its later and nested steps don't, so a push does not wait per row. Each `ci step` is a process of its own, so the run leaves a mark in its record's folder, named by the run id (in CI `ci-<run>-<attempt>-<job>`), when its wait is over; a step that finds the mark starts at once. The mark goes with the folder. *Test:* two steps in a row on a full machine: the first waits, the second doesn't; control: without the mark both wait. A second run waits for itself.
- **The other CI runs do the same.** Windows needs a reading of idle time there; today `SysLoad` gives none. Jobs share the lock through a folder that the runner's settings name. Without one each job looks for itself, and the log says so. Unrecorded release jobs don't wait.
- **While it waits,** one line a minute says what is missing and shows who runs heavy work. That list is shown, never counted.
- **Before starting an agent:** `./dev run --look`, which replaces `ok-to-build.sh`.
- **Numbers belong to the machine** (ER-62): 5 %, 3 s, 8 GB, 5 s and 10 minutes are defaults in code; git config or the runner's settings change them, not `docs/runs.toml`. All five are my start values, Proposed.
- **One thread,** also for `--threads n`, comes from one function with one table and one table test:

| Command | Gets |
|---|---|
| `cargo build`, `check`, `clippy`, `test`, `doc`, and the same after `cargo xwin` | `--jobs 1` before any `--` |
| `cargo nextest run` | `--build-jobs 1 --test-threads 1` |
| vitest, Playwright, started directly | their worker option |
| `npm`, `ng`, `bash -c` and all others | nothing: starts as it is, and the warning says "threads unchanged" |

Arguments, not `CARGO_*` variables as 627 has it: the compile cache counts those, and the build would find nothing there.

**Proof.** A table test over (idle, memory, need, landing waits, time). Three processes that start together start 5 seconds apart. One full build does not stop a second when a core is free (the case of the review). A landing that comes later starts before two that wait. Control: without the lock all three start at once. Live: the three builds of 23 December with and without it.

## 6. Typed commands

The front's folder goes first on `PATH`. It finds the real tool, steps aside inside a running step (old trees included), records and changes nothing else. If anything in it fails, the real tool runs.

- **What is recorded (639, 1677):** the masked command line, at most 1,000 characters, never the output; **for git only the subcommand**. It stays on this machine. *Test:* a planted secret in an argument, one that crosses character 1,000, and `git commit -m <secret>`.
- **Windows needs a real `.exe` per name** (49), so `front install` copies there and links elsewhere. Five names of 37 MB are 185 MB there; hard links inside the folder avoid that where the disk has them. *Test on both.*
- **Measured first:** the added time per call, with the installed program itself. `git` stays in only if it costs a few milliseconds (635); above 5 ms it is left out and the view says so. **Measured on 24 and 25 December** (docs/benchmarks.md, "What the front adds to a typed command"): 5.6 ms on a quiet Mac, 8 to 13 ms on a busy one, so **`git` is left out** unless a person names it. Loading two system libraries late would save 1.4 ms and doesn't change that.
- **So the command rules (6b) do not see `git`,** neither a typed one nor one that a script starts. Whoever wants a rule for `git` needs another place for it: git's own hooks, or the agent's command hook, which sees only what the agent types. `./dev runs watch` says which names are on record here and which are not, and names calls by a path as not on record. git's own trace (`GIT_TRACE2_EVENT`) isn't used: it writes whole command lines unmasked, a risk for secrets, and gains little.
- **The front becomes the tool on macOS and Linux** (`exec`, as rustup and other small front programs do), and a helper beside it keeps the record. A signal, a closed pipe or a kill then reaches the tool itself. On Windows, where that doesn't exist, the front waits, and a front that is killed leaves its tool running; the help says so.
- **Known gaps, shown in the view:** full paths, tool managers, `npm` on Windows (a `.cmd` file).
- **Hand-over:** the user adds one line to the shell's settings or allows it. Until then the front is installed and unused.

**A killed `run` and root (decided by the lead on 25 December: the guardian stays off for root).** On macOS and Linux a second process, the guardian, ends a step's programs when `run` itself is killed. It is off for root.

- *Why it is off:* the amendment to ADR 0076 of 9 November 2026 says so. The guardian can end process groups and remove folders. Whoever could start a root program with its switch could have that done as root. The program in mind was Dyno's helper, not a CI container; "a later amendment must review the root case first". Commit `e2fbfc03c7` notes that the Linux CI jobs run as root and so without it.
- *What it could end there that isn't the step's own:* nothing by its rules. It ends only a group that its owner registered and that still holds its own keeper program, told by number and start time, and removes only a folder with the owner's mark. But a fault in those rules reaches only the user's own programs otherwise, and every program as root.
- *What ends such programs anyway:* every Linux job has a container of its own (`docker create` with `sleep` as its first process, "Cleaning up container for job" at the end; run 11983). When that first process ends, the kernel ends everything in the container (`pid_namespaces(7)`). So a leftover lives until its job ends and never longer. In between it can hold a lock or use the machine beside the later steps of the same job. A cancelled job loses its container too.
- *Recommendation: leave it off.* The loss is small and bounded, and only happens when `run` is killed hard in the middle of a job, which no CI run has shown. If one does (`./dev runs log --program` shows a tool without its `run`), the change is an amendment to ADR 0076 that lets one program ask for it as root (`run`, in a container), never root in general, with a review of its own.

## 7. The judge and its proof

**The server first (part 7).** `run` keeps no list of programs to spare: "yes, drop the list and take the simple way" (decision of 24 December 2026, which takes the register out of 838). `./dev` starts the compile cache's server before the step, through one function here and in CI, without a mark of who started it. So it stands in no group and no job of the step, and a step's end ends its own programs and asks for nobody's name. *Tests, with the real sccache:* a failed, a stopped and a hard-ended step leave the server answering, on all three systems. *Control on Windows:* a server that a step starts ends with it. A cache server that a program starts in the middle of a step ends with that step at worst; the next compile starts another or runs without.

**What the judge does not see.** While a client waits, the compiler works below the server, outside the step's tree. **T4 measures it:** the longest silence of a step and of a test during which a cache client (`sccache` with arguments) lived in its tree, per system, each with the kind of step or the test's name. The limits are 30 minutes and 15. Only when one such silence passes half of them (15 minutes for a step, 7.5 for a test) is the server's work for that client added to the sum, as a change of its own with its own review; below that nothing is built. T4 also says whether `mspdbsrv` ran.

**The judge (part 8).** Limits as in ADR 0131: 30 minutes for a step, 15 for a test, 15 minutes of processor time for a spin, which macOS only reports.

- **`waiting` gets a new proof,** because throttle's queue status goes. The short wait writes who waits, for what and until when. The proof holds while that process (number and start time) lives in the step's tree and its time is not up. Cargo's line "Blocking waiting for file lock" stays the second proof. *Control:* a wait whose process is gone is `silence`.
- **Fixed limits it replaces:** 3 h per `ci run` line, 60 min per push row (`ROW_CAP`), 300 min in `run-test.yml:79`, 300 to 3,600 s per generator and host phase, and the three callers of `Limits::hang_guarded` in the tools. One backstop of 2 h 50 per step and the job's own `timeout-minutes` stay.
- **The reader of `docs/runs.toml` refuses `mode = "end"`** until the numbers of T4 to T7 stand beside it, each with the CI runs they come from (`[judge.proof.T4]` and so on). So the mode has no effect without them, also in a worktree. Control: remove one or change a number, refused.

**Three proofs that it looked:** (1) at least 90 % of the looks due, at most 5 % not measured, none missing for a step over 10 s. (2) T5 has a control that must end a program. (3) The 4,355 recorded silences, numbers only, go through the judge on a fake clock before part 8 starts: 0 ended at 30 and 15 minutes, 17 at 5.

**The remaining CI steps (part 11, built):** one trial job per system ran first, because of quoting on Windows (run 11948: twelve commands, each with and without a record, no difference). A command that runs before `./dev` exists, or that the test cannot read, has `# no launcher: <why>` right above it; that excuses this one command. No new check: the test `every_build_command_of_a_recorded_job_goes_through_the_launcher` (`tools/paddock-dev/tests/it/ci_step_switch.rs`) reads every workflow and shared action and names each program of `[kinds]` that no `ci step` stands before, whatever else does (`launched_commands.rs`; what it cannot read is `not measured` and red), and each recorded job without the step `job-record`. It lets through what is never recorded: a release, a step for a tag, a job that signs or publishes. The build of `./dev` itself records its files (`--made`, `dev-tool.yml`). A rehearsal records nothing, as a release.

**Trials,** on throwaway refs `trial/run-<name>` (the head plus one commit, one ref per run), which go on the user's delete list:

| Trial | Must show | Runner hours |
|---|---|---|
| **T1 to T3** again, after part 3, with push rows | starts and ends match; under 1 % more time; same exit codes and bytes. Also a cancelled job and a push read back with `runs log` | 1.6 |
| **T4** full scope, judge reports, three times | 0 "would have ended", proof 1, the longest silences per step and test. **It also lists every wait and every start with one thread,** by job, with what was missing. T4 runs without `--no-wait`, so it shows the waits | 2.4 |
| **TW** each workflow changed by part 11, once | runs as on main; Debrief and Dyno switched on in the throwaway commit | 4 to 5 |
| **T5** 20 slow healthy programs beside processor load, per system | 0 ended; **the control ends one** | 0.5 |
| **T6** silent, spinning, paused machine, a paused program (not on Windows, where we do not ask; it would be the wait reason "Suspended"), unreadable | the right ones ended, others alive | 0.3 |
| **T7** run cancelled, launcher killed hard | nothing left behind; control: a planted leftover is found | 0.3 |
| **T8** full scope after the one commit that sets `mode = "end"`, twice | green, 0 ended, proof 1 | 1.6 |
| **T9** `./dev ci run-test --rehearsal`, three systems, after part 11 | the release path runs without the shell twins; nothing is published | not measured |
| Landing's own run | green | 0.3 |

**Order:** T4, TW, T5, T6, T7 on the reporting state, for steps and tests alike. One healthy program judged stuck: fix, and T4 starts again. Then the one commit, T8, `./dev land`.

**Reviews:** M1 after part 3 (record, output, never changes a result), M2 after parts 6 and 11 (masking, jobs with secrets), M3 after part 10 and before T4 (judging, ending), by another reviewer than M1. Nobody reviews their own work.

**Way back,** smallest first: `mode = "report"`; `[record] enabled = false`, then the launcher only starts commands; revert the merge. Tests hold the first two.

**The judge's own branch,** as the build brief had it, is dropped by 928. What it protected stays: ending is one last commit that can be taken back alone.

## 7a. The five shell twins (670, part 11)

**The Rust side of all five exists and runs in every normal CI run.** The shell is used only on the release path (a tag, its rehearsal, `PADDOCK_DEV_DOWNLOAD=0`), without a working toolchain, by the switch `PADDOCK_CI_KIT=shell`, and in another repository. So the work is the release path and the tests, not new Rust steps.

| Twin (lines) | Its work goes to |
|---|---|
| `conformance/ci/build-jobs.sh` (41) | `ci_build_jobs.rs`, there already |
| `conformance/ci/host/sccache-stats.sh` (50) | `ci_host/sccache_stats.rs`, there already |
| `conformance/ci/build-folder.sh` (51) | `ci_host/build_folder.rs`, there already |
| `conformance/ci/job-isolation.sh` (539) | `ci_isolation/`, there already. Callers that ask it for a folder call `./dev ci isolation path`: Debrief's `libduckdb-env.sh` and `windows-node-modules.sh` |
| `conformance/ci/kit.sh` (332) | *choosing* shell or Rust: gone. *Installing the toolchain, the tools folder of the CI home, no download without a token, no compiler wrapper:* the `dev` script. *"Is this a release run":* `ci_setup_rust.rs`. *Marking a job as given up when its setup fails:* the Rust steps, and the `dev` script when it can't build. *Its list of host steps:* each action calls `./dev ci <step>` itself. *`portable`:* gone with its two callers |

**With the switch, everything only it chooses goes too:** `host/stable-workspace.sh`, `host/node-caches.sh`, `host/host-tools.sh`, `kept-clone.sh` with `bounded.sh`, `guardian-as-user.sh`, `build-env.mjs`, `tools/host-cleanup.sh`, the two prune scripts, and the shell copy of the compile cache steps in `setup-rust` (about 230 lines, which 1546 counted). All have their Rust side.

**What runs before the program exists,** and so stays shell, one implementation each:
1. the checkout;
2. the toolchain step of `setup-rust`, because `./dev` hashes and builds itself with that compiler;
3. `job-tmpdir.sh` with `boot-volume.sh`: the job's temp folder, before anything writes;
4. `dev-tool-cache.sh`: fetches the program from the runner's store, and answers whether this job may download;
5. the `dev` script: finds, downloads or builds the program. `ci-home.sh` stays as its small helper.

**What changes for a release:** its jobs build `./dev` from source once, as the `dev` script already does for a tag, instead of using shell. Building it took 137 to 225 seconds in earlier runs; the jobs on macOS and Windows don't build it today. ADR 0022 (G.7) and `docs/plans/ci-in-rust.md` keep the shell until the release lane, so ADR 0022 gets an amendment in this branch.
**Without a toolchain** the job stops at its first step with one error. Until now it went on with shell and failed later.
**Another repository** that uses the actions keeps the tag it names.

**Parity tests.** Before a twin goes, its last comparison is kept as a recorded answer of the Rust side (`host_steps.rs`, `build_jobs.rs`, `parity_corpus.rs`); cases that only the two JavaScript files have (1,519 lines) move into `ci_isolation.rs` and the tests of the `dev` script. *Control:* one changed answer turns red. C56, C115, C117, C194 and the entries `ci-kit-shell` and `ci-setup-rust` in `docs/known-copies.toml` change with them.

**Proof:** `./dev ci run-test --rehearsal` on the branch, once per system. It runs the shared steps with `PADDOCK_DEV_DOWNLOAD=0` and `PADDOCK_TAG_REHEARSAL=1`, and its last step fails when `./dev` was not built from source or a shared cache was read. That is the path of a release, which a rule 54 run doesn't take. (Planned was a throwaway commit that sets the variable in `ci.yml`; the tag rule of the conformance tests refuses it before the push, rightly.) Then rule 54 for the apps the plan names. The tag rehearsal itself is guarded to run on main only, and that guard stays: it is run by hand right after the landing. It switches nothing on; if it is red, the twins' commits are taken back or fixed. A search finds no caller of a deleted file; control: a planted one.

**Way back:** the commits of the twins stand alone and can be taken back without the rest.

## 8. The test watcher (part 10)

1. **First hour, on Windows, with our pinned nextest 0.9.149:** a wrapper named in the settings with `relative-to = "workspace-root"` (the page says since 0.9.99), found without `.exe` or with it; exit code; output reaching nextest; cancel (the start times are measured, condition 3 of section 2). **Before anything is built here:** the whole cost on the real Windows job of the crates, with and without the watcher, the same commit, a few pairs, written beside what the watcher gives there. By the start times it is not small: 700 starts with 14 at once took 6.7 to 7.6 s, so about 10 ms per test and 50 s for 5,000 tests. More than about 3 % of the job: look for a cheaper way first and ask the coordinator. If it fails: cargo's `runner` setting, which also wraps the listing of tests.
2. **Then** the watcher design's packages 1 to 4: it takes no pipes, waits for nothing at the start, ends only its own test's tree, a server that a client in this test started included. One generated block in all seven files (the eighth goes with `tools/throttle`). The generator fills in the path to `.run/`, because it differs by depth: one level up from `crates`, two from `tools/paddock-dev` and the apps. *Test:* each path leads to the same file. A run without the copy in `.run/` stops at once and names `./dev worktree ready`.
3. **Per try of a test:** time, processor time and verdict in the record (the last open one of the ten additions).
4. **C114 changes** from "15 minutes in every file" to "no `terminate-after` and no `global-timeout`".

## 9. Common practice

- **Several names for one program:** [rustup](https://rust-lang.github.io/rustup/concepts/proxies.html) does it for `cargo` and `rustc`, [ccache](https://ccache.dev/manual/latest.html) with links.
- **Waiting for a free machine:** GNU [make](https://www.gnu.org/software/make/manual/html_node/Parallel.html) `-l` holds back jobs above a load average. Ours is the same idea with idle time and memory.
- **Ending a hung step:** [GitLab](https://docs.gitlab.com/ci/pipelines/settings/) ends a job after an hour without output. Cheaper, but it misjudges quiet compiles; ours is decided (699, 836).
- **A wrapper around each test:** nextest's [wrapper scripts](https://nexte.st/docs/configuration/wrapper-scripts/) are experimental. nextest is pinned, so a change can only come with an upgrade.

## 10. No longer needed

Tickets, slots, load gate, light lane, train priority, `quiet-report`, `./dev load`'s look at slots, the second build before a push with its release workflow and installer, the "heavy tool" CI steps, `row-timings.tsv`, `step-history.jsonl`, two judges, the limits per kind of command, `terminate-after`.
**One in, one out:** new are the short wait, the check for unwrapped steps and the test wrapper.

## 11. Risks

1. **Part 3 touches the push check,** which every branch needs. The old way stays until the part's last commit; its tests run on all three systems first.
2. **A crash of the launcher is now a crash of `./dev`.** The launcher already goes on without a record when it fails; the same tests must cover the push rows.
3. **Ending a healthy program.** Section 7 is the answer.
4. **One program is the front, the watcher and `./dev`.** What it does under another name depends on nothing else of `./dev` (section 2), and the names are looked at first; a change in `./dev`'s own start can still make every test slower, so its start is measured again before part 10 on all three systems. The way back is the small program, which the crate has already.
5. **The compile cache's work is outside the step's tree.** T4 measures the longest silence with a client alive (section 7).
6. **The release path changes** (section 7a). T9 and rule 54 come before T4, the tag rehearsal right after the landing; no app release is planned until the foundation is done.
7. **Size:** about 13,000 lines, most deleted or moved, in a branch that lives for days. Main is merged in daily.

## 12. Every decision and every part, with its answer

**Decisions**

| Decision | What | Answer |
|---|---|---|
| 49 | front on every system, real `.exe` per name on Windows | in part 6; its slots and pool dropped by decision 584 |
| 77 | two crates, throttle and shim | dropped by decision 636 |
| 411 | default silence per kind of command | dropped by decision 699; goes in part 8 |
| 468, 506 (1655) | one function for the command line; generated sites and goldens | in parts 2 and 3 |
| 584 | no queue | done; the code goes in part 1 |
| 591, 592 | the 12 packages; steps start at once with fixed threads | packages below; fixed threads dropped by decision 652 |
| 582 (1644) | one warnings summary, a missing helper first | done; waits and one-thread starts join it in part 5 |
| 598 | output read while it flows | done (`capture.rs`, `launch/output.rs`); for push rows in part 3 |
| 601, 602, 603 | the machine's state, no special cases, five busiest programs | load, memory and busiest programs done; free disk and tool versions in part 4 |
| 600 | low memory never refuses a step, only warns | in part 5: the longest wait ends in a start, never in a refusal |
| 604 | the crate knows no project, host or server name | in part 2: a test scans it (built); in part 4: the sample repository in CI |
| 605 to 608, 610 to 613 | no job numbers in code, no limits, no waiting for capacity | done and kept; only "no waiting" dropped by decisions 696 and 700. A job's share (691) is 1566. 609 is the overview, below |
| 614, 617 to 619 | threads; ten additions | threads and session id in part 4; every try of a test in part 10; what was skipped, compared with which commit: checked in part 4; the others done |
| 620, 621, 647, 1676 | one small file per CI job, context in it, no size limit, 14 days | done, also the steps printed when an upload fails |
| 622 | purpose, family, seed and repeat command, outputs with checksum | in part 4 |
| 624 | normal priority for all | done and kept; low only when asked (626) |
| 626 | `--priority low`, also as a machine's default | in part 5 |
| 627 | `--threads n`; memory and processor caps only for a real case | in part 5; no real case, so no caps |
| 1675 | one joined program called `run` | in part 2, and closer to the decision than the fourth version was: one program that answers to `run` and to the tools' names, no second one |
| 635, 636, 638, 639, 1677 | front, one crate, own front, what is recorded | in parts 2 and 6 |
| 643 | a hard kill leaves nothing; the judge reads cargo's progress; no reading may start a cache server | first and second done in the launcher (T7 proves it again); third in part 7 with a test |
| 648, 652 | `run` limits nothing by itself | in part 5: one thread only after the longest wait (700, newer) |
| 661 | `throttle-release.yml` goes | in part 2 |
| 670 | one implementation per CI step; what runs before the program exists | in part 11, all five with their parity tests; what runs before the program: section 7a |
| 693, 699, 711, 839 | progress decides; any reading or writing counts | in parts 7, 8 and 10 |
| 696, 700, 1123 | the short wait | in part 5; 1123's numbers dropped by decisions 696 and 700 |
| 707 (a) | 15 minutes by the clock per test | dropped by decision 711; goes in part 10 |
| 728 | front installed by `devkit setup`; also `playwright` and `ng` | parked (795, 806); `run front install` in part 6 does it until then. The names are a list in the settings, so the two can be added |
| 742 | wait value, settle helper, two bans, watcher | wait value done; watcher in part 10; the settle helper and the bans stay in 742's own entry, which has them after 836, so after this branch |
| 759 | CI as a dynamic workflow | not this branch; the short shell steps wait for it |
| 829 | jobs that publish or sign get no launcher | done; the new steps in part 11 |
| 833, 835, 891, 902, 908, 910, 921 | one generic shim, full plan, order, nothing left out | in this branch as a whole |
| 836, 838, 968 | watcher and register | watcher in part 10; the register dropped on 24 December 2026, part 7 is the start of the server before the step |
| 928, 929 | one branch, one landing, batched | done here: no early cut, no second branch |
| 1053 | old run logs are never cleaned up | done in feat/ci-shim-2 (1676: 14 days) |
| 1054, 1684 | npm in CI, push rows | in parts 4 and 3 |
| 1090, 1541 | C201 | in part 12 |
| 1538 | steps 7 to 9 | done, the rest in part 4 |
| 1132, 1539, 1207, 1540 | the join, steps 10 to 13 | in parts 1 to 3; 8 and 11; 9; 10 |
| 1135 | the push watchdog that only reported | in part 9 |
| 1640 | the heavy names | in parts 1 to 3 |
| 691, 694, 697, 698, 1566 | a job's share of the machine | not this branch (1566) |

**`design-ci-shim-2026-12-22`**

| Part | Answer |
|---|---|
| Steps 1 to 9 | steps 1 to 3 on main, 4 to 9 done in feat/ci-shim-2; what they leave open in part 4 |
| 2: the launcher as the job's shell, shared actions by hand | the test of part 11 covers what it was for. The shell itself is not built: the short steps are all it would add (build brief, 4; 759) |
| 2: "held, then released", fail-open table | done; for push rows in part 3 |
| 6: end on the process, a slow disk holds up nothing | done; for the target per step in part 3 |
| 7: `SpanId` for `EventId` in the landing's events, both read for 14 days; run id in our apps' logs | in part 4 |
| 9: two faults in `HangWatch`, spin only reported on macOS, backstop 2 h 50 | in part 8 |
| 9: a wait on purpose prints a line a minute | in part 5; `queue_stall.rs` goes in part 1 with the queue it judged |
| 9: about 170 places for C201 | in part 12 |
| 11: one week report-only | dropped by decision 928 (trials instead; amendment to 0118) |
| 12: cases on a fake clock, 20 runs under load, a test per fail-open row | in parts 8 and 13 |
| "Decide on typed commands after a week" | dropped by decision 1677 |

**`design-ci-shim-one-build-2026-12-23`**

| Part | Answer |
|---|---|
| P, A, B, C, D | done, except the sample repository of C: in part 4 |
| Reviews M1, M2 | in part 13, for what is new here |
| E: other CI steps, check for unwrapped steps | built in part 11; the check is a test |
| H: C201 | in part 12 |
| R: helper register | dropped (24 December 2026), section 7 |
| F: judge, check against `end`, `waiting` | in part 8; old judges in part 9 |
| G: watcher; `./dev`'s program tried as the wrapper | in part 10, first hour; it is the first choice now |
| M3 with another reviewer | in part 13 |
| 3: one switch, empty for release and secret jobs, test with control | done; new workflows in part 11 |
| 3: `# no launcher: <why>` | built in part 11 |
| 4: sample repository | in part 4 for `ci step` and `runs why`: `tools/paddock-dev/tests/fixtures/sample-repo`. The program of a few lines from the crate alone is `src/bin/run.rs`, tested by the crates job. Parts 5 and 6 add the wait and the front |
| 4: other fixed limits | in part 8 |
| 4: five named losses | stay, named: short steps show only the server's time; no week of real use; macOS spin only named; publish jobs and ready-made actions unrecorded. Typed commands are no loss any more |
| 5: limits 30, 15, 15; three proofs; replay | in part 8; ADR 0131 has the text |
| 6: T1 to T8, TW, refs, no switch that waits after landing | in part 13 |
| 7: way back | in part 8, two tests |
| 1, 7: judge on its own branch; if unproven, the old judges stay | dropped by decision 928 |
| 8: figures of the test cache | not this branch (901) |

**`run-design-2026-12-17`**

| Part | Answer |
|---|---|
| Packages 1, 3, 4, 8 to 11 | done by steps 1 to 9 (908) |
| Package 2 | queue off: done. Fixed threads dropped by decision 652 |
| Package 5: about 100 direct starts moved, lint ban | not this branch (ADR 0119's own work) |
| Package 6: queue code, `tools/throttle`, release workflow go | in parts 1 and 2; "the shim goes" dropped by decision 635 |
| Package 7: rename, moves only | in part 2 |
| Package 12: other timing files; `wait --run` reads the run file | in parts 3 and 9 |
| "Also to change": commands, checks, texts, playbook, places on the Mac | commands in part 1, checks in part 2, texts, playbook and places as in section 4: in part 13, before the landing |
| Control tests | the first three done; "a start that goes around the shared function fails the lint" for `run` in part 3 |
| Items 3, 9, 15, 18: pages and overview | not this branch (835) |
| Item 19: shared helper function; `--background` | function done; the option has no user besides the storage guard, so it is built with 1650 |
| Item 21: other clients | not this branch; "only where a real case exists" |
| Item 23 c: storage guard on this Mac | not this branch (1650) |
| Item 23 d: every try of every test | in part 10 |

## 13. Questions for the user

None that holds up the start. **One hand-over step:** the shell line of section 6, once the cost is measured (1677 already says yes).

## Recurring and not checked

**Recurring:**
- *Two implementations of one mechanism* (throttle and launcher, three judges, three files with timings). Earlier: decisions 505 and 636. Parts 1, 3 and 9 end it.
- *A step counts as done although parts of it are missing,* here steps 4 to 9. Same class as the next one.
- *A newer plan drops parts of the one it builds on without saying so.* Earlier: the amendment to 0118 left out 603, 638, 639 and 648 (1674); the first version of this plan left out the register and the trials. Section 12 is the answer here, 1674 the lasting one.

**Not checked:** nothing was built or run. The hours of section 7a are an estimate from line counts and callers. Open are: whether nextest's wrapper works on our Windows runner; what a start costs on Windows and Linux; `HEAVY_*` on the runners; whether the Windows and macOS runners have a folder their jobs share for the lock; the five start values of section 5; the line counts of parts 1 to 3 beyond the files named; how many of the 62 action steps start a program from `[kinds]`. "Done" in section 12 means on main or on `feat/ci-shim-2`, read from the documents and by search in the code, not tested; whether the planner says what it skipped and compared with was not settled.
