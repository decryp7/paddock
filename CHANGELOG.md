# Changelog

Conventional Commits; one semver tag for the whole repo.

## Unreleased

### `ci triage` says when there is nothing to judge (roadmap 2133)

- A run that was cancelled before a job ran gave "0 failing" and exit 0. Now `./dev ci triage` says how the run ended and that nothing was measured, with exit 6.
- The flake history is asked only for apps of this repository. It took the first word of a workflow's name for an app, such as "run" of `run-test.yml`.

### Smaller answers of the tools that say what isn't known (roadmap 2133)

- The overview names a branch that only the try of the whole queue has named. A queue that stopped early left it out.
- The overview names the red jobs of a run that still goes on. It reads a run's inputs at the run's commit, and no longer calls the server down when
  its own five minutes were over.
- `./dev wait --ci-run`, `./dev ci run-test` and `./dev ci triage` end with one line to copy: run, full commit, branch, how it ended, and how
  far the branch has moved on since.
- `./dev next` asks for no fix of a job that was cancelled in the run on real Windows after a landing. It says that the run didn't test everything.
- A job of the night that never ran is named, also when another job failed. The failed one used to hide it.
- A push no longer writes `queue-times.log`, which nothing reads.

### A single test run waits only for what takes its place (roadmap 2133)

- `./dev ci run-test --os windows` no longer waits for a landing, which has had no job on Windows since 2 January 2027. It still waits for a run of rule 54, and for one whose workflow can't be read.
- A run on Windows or the Mac no longer takes one of the four places on Linux when its branch is from before the word in the title: then its jobs say where it runs.

### `paddock-jobs`: asking for all jobs can no longer stop an app for ever (roadmap 2190)

- `JobRegistry::snapshots` and `forget_finished` held the registry's lock while they asked each job how it stands. A job that was just telling its end held its own lock and waited for the app's,
  and the app held that one while it registered a new job: three threads waited for each other. Dyno's agent did so in a landing on 2 January 2027 (run 16178). Now both copy the list, let the lock
  go and ask then. A job that ends while `forget_finished` runs may stay until the next call.

### CI makes the page that installed copies of an app read (roadmap 2136)

- Before the first tag of an app, the workflow `tag` makes the release `paddock-<app>-latest` when it isn't there. A person had to do that by hand. One that is there is never changed. When the
  release bot can't make it, or nobody knows whether it is there, no tag is made, and the message names the next step. Nothing is made before an app asks for its tag.

### The push check searches the finished files for secrets too (roadmap 2170)

- The row `secrets` of a push and of `./dev land` searched only the commits, and CI the finished files as well. A made-up key whose head and end came with two
  commits stopped a landing on 2 January 2027, after the local row had said ok. Now the row also reads each file whole that the commits changed
  (`./dev check secrets --changed-files --range <base>..<tip>`), and every file when the rules changed.
- "Nothing found" says how many files and commits were searched. A range that isn't `<base>..<tip>` is refused with `--changed-files`: a lone commit was both ends, so no file was read.
- `--tree` with a range reads the files of the range's last commit, and no longer those of the commit that is checked out.

### Single test runs on Linux leave room for a landing (roadmap 2163)

- `./dev ci run-test --os linux` takes its turn before it is sent: at most 4 such runs go at once, in the order of arrival, and none starts while
  a landing or a run of rule 54 still needs a place on the Linux machine. It says what it waits for, and the wait ends with `--max`. On
  2 January 2027 six of them held all six places, and a landing waited.
- The title of such a run names the system (`run-test.yml linux`).

### A single test on CI builds only its own package (roadmap 2167)

- `./dev ci run-test --package <name>` works for tests too, and not only for Clippy. The job then builds only the tests of the named packages; give it again for another one. Without it everything of the
  workspace is built, as before. One test of Debrief wrote 12.7 GB on the Linux machine, and one of Dyno 26.5 GB.
- The run and the answer say in their first lines what was built, that features can differ from a landing's build, and that it counts for no landing. A branch whose workflow doesn't know the
  input yet is refused.

### The package tests and the repair tests write less on Linux (roadmap 2168)

- The program that `paddock-bundle`'s tests pack is linked without symbols on Linux, and the tests of the repair lines link the tool instead of copying it: 2.9 GB instead of 21.8.

### What only warned until 6 January gets its end (roadmap 2156)

- Debrief's `Memory budget` step is red when its test fails. `./dev ci nextest-exit` has no mode any more: 5 for a failed test, 6 for no test, 7 for a build that broke.
- C174, which only warned about a test that builds its own git repository, is gone. Rule 102 stays.
- The push check's old look for stuck steps (`PADDOCK_GATE_WATCHDOG`, `step-history.jsonl`) is gone: it only reported. The hang detector of `run` ends a silent step, and behind it
  stands the row cap.
- The marker of the test cache names decision 2042 in place of an end date.

### Slow tests, grace periods and endings: a warning becomes an error (roadmap 2156)

- A test that reads the whole graph or tree and doesn't carry the prefix of its class fails.
- C30 judges only an assertion over a browser's grace period, and a guard under 10 s or from 60 s is an error there. Its warnings about clocks and sleeps are gone,
  with the list `conformance/c30-allow.json` and the JavaScript reader of such lists (decision 2155). C201 blocks clock reads in the folders it names.
- An ending of a connection counts only when its rig saw the state it judges; a state that was missed or not seen is the rig's failure. dyno-agent's `client-keeps-writing` is
  the one new exception, until gRPC replaces it.
- The scenario `stall` can no longer hang: its clock moves on until the sender has ended, for 30 s at most.

### The CI image has clang 20 (for Debrief's first landing, roadmap 1115)

- Version 6 has clang, lld and llvm 20.1.2 from Ubuntu itself, also as `clang-cl`, `lld-link` and `llvm-rc`. Ubuntu's own choice is 18, and
  Microsoft's C++ library refuses it (STL1000), so Linux couldn't check Debrief's code for Windows (run 15903).
- The check at the end of the image's build asks for exactly this version.

### A test run deletes only what the test made itself (roadmap 2158)

- The tool's guard allowed a test run everything below the temp folder, and the temp folder is everybody's. Now the entry of the temp folder in which something lies must have come into being
  after the test started. A time that can't be read is a refusal.
- `paddock_env::test_own` is that question for every project: `TestStart::made` names what stands in the way. `own_start` finds out when a program started, on macOS, Linux and Windows.
- `paddock-testkit`: each program that a test starts gets `PADDOCK_TEST_STARTED`, because it is younger than the folders which the test made for it. Without it, with a moment in the future or one
  more than 30 minutes old, only the program's own start counts.
- On macOS a folder that gets an older change time also gets that birth time. So a test that makes its outermost folder look old can no longer delete in it: make what lies in it look old.

### A red night of an app holds only that app's landings (roadmap 2160)

- A red job of an app in the nightly holds the landing of a branch that changes a file under `apps/<app>/` (texts aside), until its fix is recorded with `./dev ci nightly-ack` or a later night is
  green. Before, it held none. The foundation's red jobs hold every landing, as before. What main changed since the branch left it is not the branch's change. `./dev land`, `./dev ci landing-held` and
  the push to main ask the same function, and `./dev next` asks it for each cleared branch.
- A job of an app that was cancelled counts as that app's. Before, it held everybody. Where only cancelled jobs would hold a branch, there is nothing to repair: the night isn't known, and a reason
  recorded with `./dev ci nightly-ack --unmeasured "<why>" --run <id>` lets the landing go.
- When an app is red and it is not known what the branch changes, the landing is not allowed, and the message says why.

### The plan is red for a project that nobody tests (roadmap 2076)

- `./dev plan --ci` stops when a `[[project]]` of `docs/repo-graph.toml` has no CI job and doesn't say why (`no_job = "..."`), and when an app's contract gives CI nothing to run and
  doesn't say why (`"noJob": "..."` in `paddock.ci.json`). Before, the run was green and called complete. A reason that is no longer true is refused too. Whether a job tests a project is read from
  the jobs of `ci.yml`. `icons` and `ci-image` still have their reasons in `plan_graph.rs`, because main's tool refuses the new key until this has landed.
  The plan of a push says nothing of it, because main's tool makes that plan and doesn't know a job that the branch adds.
- What counts as "this app has CI" (a workflow, a Cargo workspace, `prepare` or `checks`) stands in one function, `active_apps::has_ci`. Before, the text that says who tests an app
  called an app with only `checks` untested.

### The tests of the Windows set-up program belong to the complete run (roadmap 2076)

- `ci.yml` calls `setup-windows-tests.yml` in each run that tests everything on every system and not only one app. So the nightly still has them once, now through its call of `ci.yml`, and the
  run that a release rests on has them too. A landing, a trial and the weekly run don't. A tag refuses a run without them.

### A stand-in program refuses a call that nobody named (roadmap 2076)

- `paddock-testkit`: a `StandIn` with cases and no default ends with 71 for any other call and says which one it was. Before, it was silent and ended with 0, so a test passed although
  the program had asked something that the test didn't expect. A default that somebody wrote still holds, an empty one too (`answers(Actions::new())`).
- `StandIn::otherwise_real` lets the machine's own program answer the rest; `Exec::real` is the same for one case.
- `StandIn::npm_like` and `StandIn::git_like` are gone. No test used them but their own.

### A program that has ended counts as ended while the system still lists it (roadmap 2131)

- `paddock_startup::lifecycle::os_probe` asks `paddock_proc` whether the program of the last run still runs, and no longer reads the system's list by itself. So Dyno's agent reports an unclean end
  also when the old agent is still listed: as a zombie, or on Windows while another program holds a handle to it. `paddock-startup` needs `sysinfo` no longer.

### Clippy on the Linux CI machine instead of the Mac (roadmap 2086)

- `./dev ci run-test --clippy --workspace <ws> [--package <name>]... --ref <branch> --max <time>` looks at a pushed branch with Clippy on the Linux machine, with exactly the push check's
  arguments and in its forms (the kit with and without `test-support`). It goes on after the first package with a finding. The report begins with what was asked for, each part with its
  answer: looked at, not reached, or not looked at and why (the code for macOS, and for Windows until the image has cargo-xwin). Then each finding with file and line. Exit 5 with findings, 6 when a part has no answer.
  It counts for no push and no landing.
- The arguments stand in one place, `clippy_forms`; the push check and the new command `./dev ci clippy-args` read them there.

### Landings don't wait for real Windows any more (roadmap 2144)

- A landing, a trial and a run by hand without `os_full` have no Windows jobs. Linux reads the code for Windows instead (below). The nightly, a release, a tag and an app's own gates keep every
  system, and a tag refuses a run without Windows.
- The nightly gives way to nobody. Before, it tested nothing when a landing was running. Every other schedule still gives way.
- After each landing `windows-main.yml` tests on real Windows what changed on main since Windows was last green. One run goes at a time, and the newest landing waits for it. A red one holds no
  landing; `./dev next` shows it, and its page names the landings that it can come from.
- Gone: the job `dev-tool-prebuild`, the store `paddock-build-ci` (`PADDOCK_DEV_CI_PACKAGES`, `dev-tool-publish.sh --ci-tier`) and rule 104.

### CI checks our Windows code on Linux too (roadmap 2062)

- `./dev ci windows-files <folder>...` gives a job on CI's Linux machine Microsoft's SDK and C library, so that `cargo xwin clippy` runs there. They lie once on the machine, in a folder named after
  their versions. The first job that needs a version fetches it; a stopped or half fetch is never used, and without files the step is red. They never go into an image, an artifact or a store.
- The look for dropped errors comes after Clippy and takes its folder, so the crates of others are built once and not twice. In the nightly, a release and a tag Windows reads this code, and Linux
  only for an app without a Windows job.
- `./dev ci run <app> hostRustChecks --windows` checks each program of an app alone for Windows, from the one list of its contract; an app's Linux job runs it after Clippy. In run 14340 Clippy was
  green, and `dyno-platform` alone did not compile for Windows.

### A full run by day can leave tests out on one system, and says which (roadmap 2074)

- `hostTests.fullRun` of a contract names a system and the groups of tests that come back there. Every full run but the scheduled nightly then tests on that system what a landing tests, and those
  groups. The plan, the run's summary and its scope line say what stays out. Before a tag it is compared with what the run's own commit allows. Only the user may add the field or take a group out.
- Six groups of the tool's tests run on Windows and macOS again in every run: `build_jobs`, `ci_run`, and `job_record`, `results_adapt`, `results_find` and `step` of `ci_runs`.

### The tool's contract tests run once in a run, not twice (roadmap 2065)

- The job `conformance` built the tool's tests to run 28 of them, also when the jobs `paddock-dev` ran the tool's whole suite. These tests are a phase of their own now, `toolTests` of
  `conformance/paddock.ci.json`, and the plan's output `paddock_dev_whole_legs` says when the whole suite runs anyway. A narrowed suite, a rerun and a plan that says nothing run the phase.
- `./dev ci run <project> <phase> <more phases>` runs several phases in order. The push check's row `conformance-tests` uses it, so it runs the same tests as before.

### The job that compared the test cache with the plan is gone (roadmap 2042)

- `ci.yml` has no job `test cache (shadow report)` any more. The reuse of test results rests until 31 January 2027, decided by the user on 1 January 2027, and `docs/test-cache.toml` names
  no run. A number may come back only after the key names every crate that a test is built from (roadmap 2075).

### A dispatch goes on when all runners of a system are offline (roadmap 2036)

- `./dev ci dispatch` and `./dev land` refused to start a run while every Windows or every macOS runner was offline. They now name these runners in a warning and start the run; its jobs wait
  for the runner. One runner that is still there is enough for no warning. Decided by the user on 1 January 2027; it changes decision 393.

### An app's licence list is made only when something it is made from has changed (roadmap 2065)

- The step "Check the notices" of an app's Linux job runs when its entry `notices-<app>` in `docs/generators.toml` is due, the same question as the push check's. Else the plan's log says
  that the list was not looked at, and since which commit. A release, a tag, the nightly, a run without a base and everything that cannot be read make it as before.
- The entries now name every file the list is made from: the `Cargo.toml` of the app, the shared crates and the kit, the accepted licences, the pinned Rust version, and the step itself. A
  test follows the app's crates and the script's imports, and finds a file that an entry misses. So a push that changes one of them looks at the list too.

### A day that tested nothing hides no red test of the week (roadmap 2043)

- `./dev ci fix-items --weekly` goes back over runs of `debrief.yml` that are known to have tested nothing, at most to the newest Sunday's run. Before, it read only the newest run, and now
  that the workflow starts daily, Monday's empty run would have hidden Sunday's red tests. A run that cannot be read ends the search as not measured. `weekly-apps.yml` is read as before.

### An app's own workflow takes no part of an earlier run (roadmap 2043)

- `./dev plan --ci --app <app>` refuses `PLAN_SINCE_RUN` and names the next step: start the workflow again. Only `debrief.yml` could do it, and what is left of that workflow always does
  all its work. `ci.yml` still takes `since_run`. The outputs `host_packages_macos`, `host_filter_macos`, `partial` and those with filters and shards of an app's own workflow are gone.

### The developer tool's Linux tests run in two jobs (roadmap 1782)

- The plan splits the Linux tests of `tools/paddock-dev` into 2 jobs instead of 3, so its packages are built once less in a run. The tests of `crates/` still run in 3.

### A settings file of an older version is not called damaged (roadmap 2050)

- `paddock-settings`: a file that is whole but has other fields than today's is a kind of its own, `LoadProblemKind::OtherForm`. The message says that the settings are probably from an
  older version, and the file is kept as `settings.json.old-form`. Before, it was called damaged and kept as `settings.json.corrupt`. Dyno meets this with a file of 1.1.0.
- `paddock-settings`: a file of a newer version that has more fields than we know is called newer. Before, it was called damaged.

### A release compiles from the shared compile cache (roadmap 2064)

- `./dev ci setup-rust`: a run for a tag, and a rehearsal `as_tag`, reads and writes the same compile cache as every other run. Its build folder is still new and empty.
- `ci.yml` gets the cache's key from every workflow that calls it: the tests of a release, the nightly and the weekly runs. Before, they had only the cache of their own computer.
  Conformance C141 checks it.
- A release takes the `./dev` that main published for its commit, and builds it only when there is none (roadmap 2066). It never takes one of a branch, a landing run or another job
  of the same computer. The jobs that publish crates or make a tag still build their own.
- `./dev ci release-isolation` is gone. No workflow ever called it.

### A release takes no build folder or `./dev` of another job (roadmap 2055)

- `./dev ci build-folder`: in a run for a tag the folder is a new one in the job's temp folder, on every system. The job stops when something is in it and says what. Before,
  Windows and the Mac built the packages in the kept folder that other jobs write to.
- `./dev` itself is built in new folders of the job on Windows and the Mac as well. Before, it was built in a kept folder, and a finished one of the same inputs was taken from there.
- `dyno-release.yml` has the choice `as_tag`: a rehearsal that builds the way a tag does. Without it a rehearsal uses the kept folder and a downloaded `./dev`, as
  before. `./dev ci run-test --rehearsal` always goes the tag's way.

### One release workflow for every app (roadmap 2013)

- `.gitea/workflows/app-release.yml` tests, builds, signs, checks and publishes an app. `<app>-release.yml` only starts it and holds nothing but the app's name; Dyno's is the first.

### Each heavy step waits for room by itself (roadmap 1775)

- `paddock-run`: every step that compiles or tests looks at the processors, pauses a random 1 to 5 seconds, looks again and starts when both looks found idle time. Before, a program
  waited once and then started all its steps together: 15 builds of one push, each with a thread for every processor. Of the steps of one program one looks at a time.
- `paddock-run`: the waiting line in the state folder is gone, with `DEVKIT_RUN_FIRST` (work that goes first), `DEVKIT_RUN_WAIT_APART`, `DEVKIT_RUN_WAIT_MEMORY_GB` and the memory each
  step once needed (`memory.tsv`). Free memory no longer decides; `run --look` shows it. New: `DEVKIT_RUN_WAIT_PAUSE`. The line at the end of a wait says what was in the way.
- `dev ci step`, `dev ci run`: each heavy step of a CI job asks for room. Before, only the first one of a job did. The steps of a landing still start at once.
- `paddock-run`: `cargo deny check` compiles nothing and no longer waits. `cargo install` compiles and waits.
- `dev check dropped-errors` waits for room itself before its Clippy, so it does so beside another step of CI (`ci step --beside`), on the Mac and when it is called by hand.

### The build folder of single test runs is emptied once a day (roadmap 1971)

- `conformance/ci/kept-folders.txt`: `target-run-test-<slot>` goes whole with the first job after the day on which it was made, on the Mac and the Windows PC (decision of 1 January
  2027). It holds only build output that is made again. A folder whose slot another job holds stays, and no other build folder goes this way.

### One file that was packed as `.xz` (roadmap 2033)

- `paddock-archive`: `expand_xz(archive, dest, limits, control)` unpacks it beside `dest` and moves it there when it is complete, so an old file stays until then.
- `paddock-archive`: the limits and Cancel now hold while an `.xz` or `.tar.xz` is unpacked. Before, its whole content was in memory first, and a small file could ask for
  gigabytes. One that needs more than 128 MiB of memory is refused. `.tar.xz` is no longer unpacked to a file of its own first, so the phase "Expanding" is gone.
- `paddock-archive`: `lzma-rust2` takes the place of `lzma-rs`. It also reads programs that were packed with the filter for them (`xz --x86`).

### An app's own service in the Windows installer (roadmap 2033)

- `paddock-bundle`: `[windows.service]` in `bundle.toml` (`program`, `name`) is a service that runs from the app's folder. The first installation starts its program with `install`,
  an uninstall with `uninstall`. An update has Windows stop the service by its name before the files and start it after them, so it asks nothing of the installed version. A service
  that was switched off stays so. When it doesn't stop, no file is replaced; when it is missing or can't be started, the installer says so.
- `paddock-bundle`: the installer for Windows refuses while an app from an older form of installer is there, and says to uninstall that one first. Nothing of it is touched (exit code 50).

### A new Windows service is started only when its start and restarts read back right (roadmap 2033)

- `paddock-service`: before the first start, the start kind, its delay and the restarts are read from the registry too, not only the command line. Another value, or one that can't be
  read, is treated like a wrong command line: the service is deleted before it runs, and the error says what Windows holds. Windows is asked one question more for each new service.

### A sign-in header is masked whole

- `paddock-env`: `secret_names::mask_sign_in` masks the whole value of `Authorization`, `Proxy-Authorization`, `WWW-Authenticate`, `Proxy-Authenticate`, `Cookie` and `Set-Cookie` in a
  text, whatever the scheme: `Negotiate`, `NTLM`, `Digest` or one that nobody knows here. The report of a problem (`paddock-diag`) and the run logs' masking (`paddock-run`) use it;
  before, only the scheme's word or the first cookie went. What stands behind such a value in the same line goes too. `paddock-log` masks fields of these names.

### A system service on the Mac can run as a person's account (roadmap 2033)

- `paddock-service`: `SpecBuilder::launchd_user("ana")` writes the key `UserName` into the file of a launchd daemon. Without it the daemon runs as root, as before. Only for a system
  service; systemd and Windows ignore it.

### A handler can ask who is calling (roadmap 2033)

- `paddock-ipc`: `caller_of(ctx.peer(), &rule)` gives a handler the account of the program that calls and whether it administers the machine, read from the system at each call and never
  from a process id. When the system doesn't say, it gives an error. On Windows `is_admin()` is also yes for an administrator's program without raised rights, so a
  change that needs raised rights asks there for `elevated() == Some(true)`. Until now only a server with a listener of its own could ask.

### A known hole in zbus 5 is repaired in four more lock files (roadmap 2028)

- `zbus` and `zbus_macros` 5.19.3 in place of 5.19.2 in the lock files of Debrief, Pitcrew, Pitwall and Spotter (RUSTSEC-2026-0752, 31 December 2026). On Linux, a program that offers
  a service on D-Bus could stop answering until it was restarted. Nothing else in these files changes.

### The first install on Windows works, and the app starts at its end (roadmap 2048)

- `paddock-setup` 1.3.1: `check-dir` accepts a folder that isn't there yet and makes nothing in it. Before, every first install of an app packed by `paddock-bundle` was refused.
- `start-as-user --dir <dir> --program <exe>` (breaking: `--dir` is new) starts the app with a copy of the token of the person at the desktop. Before, Windows refused every
  start with error 1375. It says `started`, or why not, and writes that into `setup.log`.
- `setup.log` names the command in each line with an exit code. `note` no longer says that it wrote something when there is no log.
- The installer (include 17) shows the reason that `check-dir` gives, and says so when the app did not start.
- `paddock-proc`: `stop_all` reads the list of programs again, at most three times together, when one is still there at the end: a window may start its agent again before it is ended
  itself. A program that ends by itself meanwhile counts as ended.
- `paddock-service`: an elevated program that Windows gives no process for is an error, no longer exit code 0.

### Two more known holes in D-Bus crates are repaired for Dyno and the kit (roadmap 937)

- In the lock files of `crates`, the kit, Dyno and its fuzz tests: `zbus` 5.19.3, and for the kit and Dyno also `zbus` 6.12.0 and `zgvariant` 2.1.0. On Linux, a deadlock could stop a D-Bus service from answering
  (RUSTSEC-2026-0752), and untrusted data could use up memory or stop a program (RUSTSEC-2026-0751).

### A web address that no browser opens is given to the person (roadmap 937)

- `paddock-files`: `browser::open` opens an http or https address with the system's own opener and gives an error back when that didn't work; `browser::open_settings` opens a page of the
  Windows settings. Breaking: `Files::open_url`, `open::check_url`, `open::open_url_with`, `open::URL_SCHEMES` and `open::MAX_URL_LEN` are gone. No app used them, and a browser that didn't open was only logged.
- `paddock-desktop`: `browser::open` does that away from the window, and on failure shows the reason and the address with "Copy address". `browser::open_settings` gives the reason back. About and Updates use it. Clippy forbids GPUI's own
  `open_url`, which says nothing when it fails.

### Apps look for updates by themselves, with a switch (roadmap 937)

- `paddock-settings`: "Check for updates automatically" of the shared section Updates is on by default, and its text says what goes where. Only the kit uses the section; Debrief has
  its own, which stays off.
- `paddock-desktop`: `same_as_sample::check` (feature `test-support`) says which part of the kit the sample uses and an app doesn't. Dyno is the first to be checked.

### Critical messages always get through (roadmap 1968)

- `paddock-health` (breaking): `OsSettings::critical_in_quiet_hours` is gone. A critical message is shown in quiet hours and past the limit of 5 in 5 minutes; only a
  repeat of the same cause within its cool-down (30 seconds) is held back. `RateLimiter::allow` and `check` take the severity. A stored `criticalInQuietHours` is ignored.
- `paddock-shell` (breaking): the setting "Critical failures break the quiet" is gone.

### The old Dyno's start entry is no longer looked for (roadmap 937)

- `paddock-service` (breaking): `login::LegacyLaunchAgent` and `login::LegacyPlist` are gone. Only the web version of Dyno used them, and the new Dyno changes nothing of it.

### Updates without Tauri on macOS and Linux (roadmap 1928)

- `paddock-updater`: `place::installs` finds out how the running app was packaged and gives its installer: the app folder of macOS and the AppImage without an administrator, a
  Debian package after the password question (`paddock_setup::ByPkexec`). One function, `rules::decide`, says for all of them whether a package may be installed.
- `paddock-updater` (breaking): a refused update is `UpdateError::Refused` with a `refusal::Refusal`, one value for every reason on every system. Its `says` gives the sentence. The exit codes of
  `paddock-setup` are its numbers, and `SetupContract::sentence` is gone.
- `paddock-updater`: `UpdateError::next` gives what helps as steps of the window (try again, check, open releases, quit) and a sentence that names them with the window's own labels.
- `paddock-updater` (breaking): `UpdatePhase::Failed` has `work`: the check, the download or the install failed.
- A package that was checked and is still there is not fetched again after a failed install. It passes the signature check once more.
- `paddock-archive`: the readers for `.tar.xz` and `.zip` are the features `xz` and `zip`, both on by default.

### Apps are packed from one `bundle.toml` (roadmap 1928)

- `paddock-bundle` is new: it puts an app's folder for macOS together and compares it with `bundle.toml`. `paddock-codesign` is new: it seals the app and reads seals.
- For Windows it makes an installer with NSIS and compares the finished one with `bundle.toml`. No installer has run on Windows yet.
- `paddock-setup` comes into the Windows installer and the `.deb` by itself. A `bundle.toml` that names it is refused.
- A package whose installed copy could not update itself is refused: no update key in the app or in `paddock-setup`, no address in the app, two different keys, another app's
  `paddock-setup`, or one built with the test seams. A package to try never has the key; its file name says `.dev`. `./dev bundle make --release` makes one for everybody.
- A release for macOS is sealed with our own certificate, so an updated app keeps the rights that a person gave it, such as Full Disk Access. Without that seal it is refused.
- `macos.helper` in `bundle.toml` names the helper that runs with raised rights. It is sealed first, and the other programs are built with its hash (`PADDOCK_HELPER_SHA256`).
- `paddock-service` (breaking): `privileged::install` compares the program that it installs with one hash (`Installer::only`, `ProgramHash`) in place of
  `SourceVerifier` and `SignatureCheck`.
- An app for macOS comes with an image for a first install and a `.app.tar.gz` for the update.
- `paddock-updater`: `release` is new, the maker's side: the notes of a version, the check of a finished folder, and the text of `latest.json`.
- For Linux it makes a `.deb` and an AppImage and compares each finished one with `bundle.toml`: files, owners and rights, scripts, services, libraries and the C library that the programs need.
- Every installer for Windows brings the licences of NSIS, whose parts are in it, as `nsis.txt` beside the app.
- The public key that updates are checked with has one name in a build: `PADDOCK_UPDATE_PUBKEY`. `paddock-setup` read it as `PADDOCK_SETUP_UPDATE_KEY` before.
- `./dev bundle make` builds an app and makes its packages for the system it runs on. `./dev bundle tools` fetches what that needs from our package store, by hash.
- `paddock-updater`: `packaging` is new. A small file in each package says how it was packaged, and the updater reads it there.

### A file that is given as an address opens (roadmap 1928)

- `paddock-window`: `launch::parse_address` is new. A file manager on Linux may start an app with `file:///home/x/my%20notes.md`. `parse_args` took that for a
  relative path, found nothing there and opened nothing, without a word. It is the file's path now.
- What can't be opened is in `LaunchArgs::not_opened`, with the file's name, where it can't hold a part of a password, and the reason: an address of another computer or of another kind (`smb://`), a damaged
  one, or one more than the limit. `launch::real` says the same of each path that isn't there or can't be reached; `existing` gives the ones that are there, as text.

### The log can't take what a message says (roadmap 1928)

- `paddock-health`: the title and the text of a message are `Words`, which can hold the name of a file. `shown()` gives them for the screen. There is no `Display`, and
  `Debug` gives only the length; `Debug` of an action or a link leaves out its values and its path. `NewNotice::new` and `body` take text as before, and the stored
  file and the wire stay as they were.

### A tray menu can hold entries with a tick (roadmap 1928)

- `paddock-window`: `TrayEntry::Check` and the helper `check` are new, for something that is on or off. An exhaustive `match` over `TrayEntry` needs an arm for it.

### An update must be a package of its own app

- `paddock-updater`: `UpdaterConfig::new` takes the app's `Product`, and `signature::verify_file` refuses a validly signed package whose signed file name belongs to another app. The apps of the family
  share one update key, so release information that named another app's package by mistake would have replaced the app by that one. Until now only `paddock-setup` compared the product.

### The plan and the CI jobs of an app have no web half (roadmap 1706)

- A contract's `ui`, `lastPackages`, `e2e`, `e2eShards`, `e2eWebkit` and `e2eArtifacts` are read by nobody; no contract holds one. `./dev plan` names no `ui` project, `kinds` is `["rust"]` or empty, and a leg has no `ui`,
  `ui_checks`, `last_packages` or `e2e_*` field.
- `ci.yml` has no input `webkit`, and `app-gates` has no step for the UI or for tests in a browser. An app that a change reaches only beside its Rust code still gets its `prepare`, its `checks` and, on Linux, its notices check.
- The line `plan scope:` keeps its form, so runs from before stay readable. `$E2E_INDEX` is gone from `./dev ci run`, and `.gitea/actions/conformance`, which nothing used, is deleted.

### The shared web package is gone (roadmap 1706)

- `ui/` (`@decryp7/paddock-ui`: tokens, components, styles, the gallery) and `tsconfig/` are deleted. `git show d4a3f7b985:ui/<path>` still shows a file. npm's workspace holds `conformance` alone.
- `./dev deps ui` and the prerequisite `ui-dist` are gone with it; `./dev deps install` stays. Conformance checks C35, C43, C98, C135, C136, C138 and C154 read only pages and are gone.
- Colours, sizes and spacing stand in `docs/design-guide.md` until the GPUI kit is on main; then its `tokens.toml` is the one source.

### The shared crates are released without npm (roadmap 1706)

- A `v*` tag publishes the crates and nothing else. `@decryp7/paddock-ui` stays in the npm registry at 0.3.0 and gets no newer version. `publish.yml` needs no Node.
- The version of the next `v*` tag stands in `crates/Cargo.toml`, as `version` under `[workspace.metadata.paddock]`, no longer in `ui/projects/paddock-ui/package.json`. The tag request
  and `./dev packages publish` read it there; without the line both refuse and say where it belongs.
- `./dev packages publish` has the flags `--publish`, `--offline` and `--versions`. `--pack` and `--skip-build` are gone, and the table has no column `kind`. The publisher no longer asks that `paddock-shell` carries the tag's version.
- `conformance/ci/check-tag.mjs` is gone: only the tag request used it, and compares the versions itself now.

### No shared crate needs Tauri any more (roadmap 1706)

- The feature `tauri` is gone from every crate, and with it every command, permission file, plugin and generated TypeScript file. `paddock-shell`'s `Builder` is gone.
- `paddock-commands` keeps the table, the guard's decisions and `testing::sync_generated`; `handler!()` and `testing::assert_async` are gone.
- What decided something without Tauri stays: where windows and dialogs stand, what closing the last window does, the tray's menu, the menu model, health and notifications, settings, the start and its safe mode, updates.
- `Updater::new` takes an `Installs`: an app that does not say how it installs updates does not compile. This replaces conformance check C59. C48 and C50 are gone too, because they read only apps on `paddock-shell`.
- `paddock-build` is gone: it prepared tauri-build, and no program calls it. `paddock_proc::self_test` stays.

### The workbench, the panels and the live feed need no Tauri (roadmap 1706)

- `paddock-workbench` is the store of the dock's layouts (`layout`) and nothing else: the plugin, its commands and permissions, `Builder` and the dialog contracts are deleted.
- `paddock-panels` keeps panel ids, places, the record of open panels and the drag preview's state. What only a page needed is gone too: forwarding
  state between windows (`sync`), `popout_url` and the preview's page (`ghost::page`). The features `tauri` and `mock-runtime`, `COMMANDS` and
  `PanelErrorCode::InsidePluginHook` are gone.
- `paddock-live` keeps the hub, the frames and the source runner. The feature `tauri` with `register` and `live_snapshot` is gone, and so is
  `Channel::event()`, the name of an event for a page.
- `paddock-window` has no `WebviewFeel` any more: a GPUI window has no browser keys and no page zoom to switch off.
- The GPUI kit opens and closes the windows; what the old edge took care of is in the plan of roadmap 1706, section 9.

### Thirteen more shared crates need no Tauri (roadmap 1706)

- `paddock-assistant`, `-channels`, `-diag`, `-download`, `-files`, `-jobs`, `-mcp`, `-packs`, `-pitwall`, `-service`, `-storage`, `-view` and `-widgets` lose their Tauri commands, their
  permissions, the features `tauri`, `dialog` and `ts`, and the generated TypeScript. What they decide, store and check is unchanged.
- The names of the events for the page are gone (`EVENT_NAME`, `EVENT`, `RECENT_EVENT` and `DROPPED_EVENT`), and so are the crates' `COMMANDS` and `DIALOGS`.
- The GPUI kit calls the crates' functions directly; what the old edge took care of is in the plan of roadmap 1706, section 9.7.

### Pitwall's window is gone (roadmap 1706)

- The program of the web version is deleted: `main.rs`, the Tauri commands, tray, popup, dialogs, updater plugin, configuration and rights. `pitwall-app` is a library with what the window didn't
  decide by itself: `start::App` (the live feed and the chat), the tray's and the popup's contents, the long operations with their jobs, the chat, speech input and the quit. The GPUI version starts from it.
- The server, its service and its installer files are unchanged. The programs that the Windows installer stops are listed in each app's `windows/per-machine.json` (`programs`) now, not in `tauri.conf.json`.
- pitwall-app's tests run on Windows and macOS in CI too: they were kept off, because building it put an empty file in the place of the server program.

### Pitcrew's window is gone (roadmap 1706)

- The program of the web version is deleted: `main.rs`, the Tauri commands, tray, updater plugin and configuration. `pitcrew-app` is a library with what the window didn't decide by itself: the feed
  from the service (`events::start`), the tray's icon, texts, menu and clicks, the repair of the service's registration at start, activity and insights, the diagnostics and the hand-off to Debrief.
  The GPUI version starts from it. The service is unchanged.
- `Cargo.lock` of Pitcrew loses 267 packages.

### Dyno's window is gone (roadmap 1706)

- The program of the web version is deleted: `main.rs`, the Tauri commands, tray, dialogs, updater plugin and configuration. `dyno-app` is a library with what the window didn't decide by itself: the
  start (`gate::start`, `agent_start::start`), the link to the agent, the tray's icons and menus as data, start at login, "Quit" and "Quit and stop measuring", AI access and the report of a problem.
  The GPUI version starts from it. The agent, the command line and the administrator helper are unchanged.
- `check-shipped.mjs` takes Dyno's shipped programs from the installer's list (`windows/per-machine.json`), and stops at a program of the workspace that is neither there nor named as not shipped. `check-wording.mjs` reads the texts in the app's Rust code
  too. The check of the capabilities, the one of the release notes and the finished helper scripts are gone.
- Dyno's test that nothing reads the keychain in a test fails when a folder can't be read; before, it found nothing there and passed.

### Spotter's window is gone (roadmap 1706)

- The program of the web version is deleted: `main.rs`, the Tauri commands, tray, popup, updater plugin and configuration. `spotter-app` is a library with what the window didn't decide by itself:
  `lifecycle::start`, the tray's icon, texts, menu and clicks, the notifications' buttons, the operations with their jobs, and the guard in front of opening a location. The GPUI version starts from it.
- `Cargo.lock` of Spotter loses 234 packages.

### The two demo apps are gone (roadmap 1706)

- `apps/shell-demo`, `apps/workbench-demo` and `scripts/new-app.mjs`, which made a new app from them, are deleted. A new app starts from the GPUI kit. The pages of the demos in `ui/projects` stay until the web part goes.
- `paddock-dialogs` loses the window probe (feature `probe`, module `probe`, test `show_probe`) and `expect`, which only the probe used. The nightly job that ran it opened a demo's window.

### The web apps' release workflows are gone (roadmap 1706)

- No app builds installers or releases until its GPUI version. The release workflows of Dyno, Pitcrew, Pitwall and Spotter, the shared `app-release.yml`, the installer, smoke and release jobs of
  `debrief.yml`, the tag rehearsal and the actions that only they used are deleted, and so is the `ui` job of ci.yml. A tag request for such an app is refused with that reason, and `./dev ci rule54` names
  the app and why it builds nothing.
- The scripts that sign and check an installer stay until the next release path decides what it needs of them.
- `./dev ci dyno-linux-units` is gone: only Dyno's release workflow ran it. Dyno's unit check on a Linux machine by hand stays as `apps/dyno/docs/releasing.md` tells it.

### An unread error is the last notification to go (roadmap 1928)

- The notification list keeps a number of messages. When it is full, read ones go first, then unread ones that are no error, and an unread error only when nothing else is left; the log says so then, and
  `Posted::lost` names it. Before, the oldest unread message went, whatever it said. Debrief's own copy does the same.
- A title or a text that is longer than the list keeps ends in "…". Before, it stopped in the middle and looked whole.
- `Toaster::withdraw` takes a system notification away when its cause is over. Without an implementation it does nothing, as before.

### A conformance run names the new files that it left out (roadmap 1892)

- `./dev conformance`, `./dev check run` and `paddock-conformance` read what git tracks. When there are new files that git doesn't track yet, one line at the end names them (20 at most) and says
  `git -C <root> add -N -- <file>`. A new link is named too, though no check reads it. Before, such a run said "0 errors", and the push refused the same files. `check run --json` lists them as `newFiles`. The result and the exit code don't change.

### A register of gates that cannot be read is no empty one (roadmap 1861)

- `./dev gates check`, `./dev gates ratchet --release-tag`, the growth approvals of the lists and `./dev land` read the register at the base through one function. One that is no TOML gives way to the
  newest version before it, and a warning names that commit, so a branch that repairs the register lands. A list or an approval in a form that the reader does not know is "not measured", and the text names the
  next step. Before, the release check compared with an empty list, a ratchet could grow unseen, and an approval that was used up could count again.
- The branch's own register is refused when a table or a list in it has another form than its readers know, such as `[defect]` for `[[defect]]` or `not_yet = "x"`. Before, one such table let every entry
  without `approved` pass `./dev gates check`. `./dev gates list` names what it left out.
- A name that nobody reads is refused too, at the top of the register and in every entry: `[[ratchets]]` or `not_yett` took a list away as quietly as deleting it, and the tag it held went through.
- A base that can't be read is said by `./dev gates check` for every register, also one without a ratchet. C155 refuses when it can't read which approvals main has.
- The next steps fit the situation: a base that can't be read names `git fetch --unshallow origin` for a shallow clone and `git ls-remote origin main` otherwise, no longer a plain fetch, which changed
  nothing. `CliError::with_hint` keeps the hint nearest to the cause (`with_hint_instead` replaces it), so `./dev check new-id` says what it could not read. A missing token's hint names the right it needs.
- `./dev branches open` says why a pass record of a head does not count. `./dev conformance` ends with 8 when nobody could write its answer; a reader that wants no more (`| head`) is no fault.
- A conformance check no longer passes over what it could not look at: a file that can't be read or is no UTF-8 text, a file that is no Rust or YAML, tags and a repository that git can't read. A list of approvals
  or exceptions in that state is refused on the branch, before it could stop every branch from main. `./dev check run` fails when a check is broken. `./dev gates check` refuses a `[[ratchet]]` of an app that doesn't exist. Where the target can't be seen, the
  next step fits a shallow clone too, and renames that git can't tell are named in a warning. Test data that is no text (a golden or a fixture with a zero byte or in UTF-16) is passed over; code, a setting or a
  list in that state is refused.

### The developer tool says what it could not look at (roadmap 1861)

- `./dev land` and `./dev rules number` write the rules in each app's documents again when they number a new rule. Before, all seven copies were outdated and the landing's push check refused them.
- `./dev sccache restart` stops nothing when it can't tell who set the server up or which program listens; the message says why and what to do. A build no longer advises a restart because git
  could not list the worktrees or the record of the server's start could not be read.
- `./dev runs log`, `runs why` and `runs watch` name a landing's event file that can't be read, or lines of it. Before, it looked as if no landing had waited for the run. What was not measured
  about a job stands there with its reason, in the JSON too (`notMeasured`).
  A dry run writes no event file and is no longer named as one that wasn't read.
- `./dev ci run --list` ends with 1 when its list could not be written whole. The guard in front of the S3 cache ends at once when nobody could be told its port, and the end of a job says when it
  could not ask its sccache server to stop, because that server holds the S3 key.
- On a CI runner the folder with the address of a job's sccache server goes only when that server has stopped, or when nobody listens there. Before, it went also after a stop that failed, and the
  server, which holds the S3 key, could not be reached any more. One that doesn't answer is named in each job's log and asked again after a day.
- `./dev ci dispatch --trial` names why the queue's folder isn't known, and `PADDOCK_CI_QUEUE_ROOT` beside it.

### The code of the old landing is gone (roadmap 1556)

- `./dev queue`, `./dev pr`, the label file `.gitea/labels.toml` and `./dev ci triage --members` no longer exist. `./dev land` lands branches one after the other, and the roadmap says where
  each one stands. The labels and pull requests on the server stay as they are; nothing reads them any more.
- The tool's own clone (`ci_runs::tool_clone`) and the dispatch that keeps its run (`ci_runs::held_dispatch`), which trials and rule 54 use, stand on their own, and CI runs their tests.
- `./dev ci dispatch --trial <branch>` merges the branch onto `origin/main` unless `--onto` names another target; it no longer looks for an open train. Every trial waits in the one queue, and a
  landing still goes first. The lock around the CI runs of a train is gone, with `scripts/train-ci-hold.sh`, `scripts/vm-lock.sh`, `scripts/vm-lock-run.sh` and the setting
  `PADDOCK_TRAIN_CI_LOCK_ROOT`. Only its dispatch token makes a run a landing, never the name of its branch.
- The artifact `plan-record` of a CI run holds the scope line of its plan and nothing else. The list of what a change reaches, which nothing has read since the weekly comparison went, is gone.
- The seven Python guards in `.claude/hooks` and `./dev hook pre-tool-use` with its shim are gone. The rules in `.agent-commands.toml`, which `run` judges, have refused the same commands since
  29 December. The reminder about a recurring class at the end of a turn, git's pre-push hook and `./dev hooks install` stay.
- `./dev merge member`, `sync-member`, `reland`, `ready-check` and `merge check --gates` are gone, and `check --pre-push --member-gate`, `--set fast` and `--cancel-ci-run`. A push runs the fast
  rows, the landing's CI run the tests; `--set slow` runs the host tests here and stores nothing.
- `./dev merge check` refuses a merge that loses work because one of its sides had undone it, in every form of the command. `Revert-accepted: <undo>: <reason>` in the merge's message says that it is meant.
  It doesn't see a plain commit that was undone, only a merge; the help says so.
- `./dev ci gate-run`, `ci gate-yield`, the workflow `gate-rows.yml` and `docs/gate-rows.toml` are gone: no row of a push runs on an idle runner any more, and nothing keeps a record of rows that ran later.
- `./dev worktree clean --landed <branch>` drops the worktrees of a landed branch and of the side branches named with `--member`.
- The skill `land-train`, `docs/train-checklist.md` and four old plans are gone; the wiki's page of open decisions too, because the roadmap holds them.

### A proof with a guard taken out doesn't run on the Mac (roadmap 1556)

- `./dev ci run-test --os macos` refuses a `measure/*` branch, and so does the job itself when somebody starts it by hand. The macOS runner is the user's own Mac. `./dev ci rule54` refuses
  such a branch altogether, also when `--train` names it by a commit or as `HEAD`. For macOS, push the tests without the change under the item's own branch name.

### The landing judges everything that CI leaves to it (roadmap 1855)

- A push to main runs the row `conformance`, unless the push check of `./dev land` passed it on the same commit. Only this Mac knows whether an entry of a list that only shrinks ever stood on main.
- At a landing and at a push to main a base that can't be read is an error with its next step, not a warning, and the base is always origin/main: `PADDOCK_BASE_REF`,
  `PADDOCK_PLAN_SELECTION` and `CI` in the shell change nothing there.
- C202: undoing a landing brings the names of `conformance/c202.toml` back without an approval, as for C53, C131, C173 and C186. Before, nobody could undo a landing that shortened this list.
- C155: undoing a landing never brings an approval back by itself; the user decides again. The refusal says so, and the same for each list that can't tell an undo.
- C100 and three lists that a test compares with main take the user's record of growth. Before, some of their refusals had no way out.
- An undo counts too when the landing had given the entry other words before it took it out.

### The developer tool: a clock that runs out is no answer (roadmap 1855)

- C201 also asks for the reason of a limit in curl's and ssh's arguments and configuration and of `connect_timeout`, and it reads `devkit-build-sweep` and `devkit-next` too.
- The start check of a job waits for a slow results service. Before, more than 8 s stopped the job.
- When the S3 store gives no answer to the write probe, the message says that it is not known whether it takes writes. Before, it said that the store refused.
- `./dev sccache`: whether the compile server is there is asked for 5 s, not for 0.3 s. When that can't be told, no second server is started, and the build runs without the cache and says why.
- `./dev sccache restart` waits for the end of the old server up to its `--max` again, not for 10 s, and starts the new one only when the port is free.
- A download, a program file that is still held open and a test folder on Windows that somebody holds are tried again for 5 minutes in all (`paddock_env::patience::STALL`, also
  `paddock_proc::STALL`). Before, the first two gave up after 7 s and 1.3 s of pauses, and the last one after 12 s. A clear "no", for example "not found", still ends at once.
- A program that is asked with a limit of its own is given up at that limit too while its file is busy.
- `./dev wait`: an empty lock file is taken over at once. For the clean and the prune, which use the same lock, one whose text names no process counts
  as held, and the message says what to do; the wait itself goes on without the lock.
- The holder of a CI slot no longer takes "this process can't be looked at" for "it has ended", and `./dev next` says which of the two it is.

### An exit code for "perhaps done": 8 (roadmap 1855)

- `paddock-cli`: `Exit::PerhapsDone` (8) for a change that was asked for and whose answer got lost: look for it before you ask again. `Exit::of_code` reads a code back.
- `./dev ci dispatch`, `ci run-test` and `ci rule54` end with it when a run was sent, or may have been, and nobody has seen it (it was 6, and 1 for `run-test`).
  `./dev land` then says to look on the Actions page first. It knew that by a printed line before, and for rule 54 not at all.
- With less than a minute of `--max` left nothing is dispatched any more: nobody would find the run. A `--max` of a minute or less is refused at the start.

### A half-made compiler no longer stops `./dev` (roadmap 1855)

- When rustup's install of the pinned compiler was cut off, `./dev` leaves it as it is, installs one of its own into `.paddock-own` in rustup's home and
  uses that. One warning names the two commands that repair rustup's. After the repair rustup's own is used again.
- Your own cargo and your editor still meet the half-made one until you repair it. Our copy (about 0.8 GB) is never removed automatically.
- `./dev --install-toolchain` prints what `RUSTUP_TOOLCHAIN` has to be: the name, or the path of our copy. `setup-rust` uses it.

### The developer tool: `./dev next` says what stands still, and a watcher wakes the agent (roadmap 1880)

- `./dev next` names what stands still and the next step of each: a cleared entry that nobody lands, a red nightly without a recorded fix and a free building place. A landing
  that stopped, a branch that changed after its review, a red run and begun work are named when the entry shows no sign of work: a command or a change in its checkout, a CI
  run or a landing of it. After 15 minutes without one they stand under MAY STAND STILL, after 30, 60 in review (`git config devkit.silence 45m`), they stand still: "no sign of work on entry 7 for 42 min".
- It changes nothing in the roadmap, on the server or in a branch.
- The record of a landing says at which step it stopped. One that only the red nightly turned away isn't a stopped landing.
- What can't be read stands under NOT KNOWN and is never taken for an answer. `--why` prints what git or the server said, with secrets masked.
- A project without a CI server, a nightly or a landing says so once: `git config devkit.hasno "server, landing"`.
- Tried against the records of five real days: both red nightlies and all six free building places were named (docs/benchmarks.md).
- The judgement is a crate of its own, `devkit-next`: it takes facts and gives findings, and knows no server, no git and no agent. It also holds the brakes of the watcher.
- **A small watcher wakes the open window of Claude Code.** It begins at the end of a turn, looks every 5 minutes, and wakes the session when something stands still for 5 minutes (a red nightly: 15), and for a check-in every 30 minutes. Between two wake-ups lie 15 minutes; the same thing is said again after two hours at the earliest.
- It is off until you switch it on: `./dev next settings` prints your settings with three hooks more ([docs/dev-setup.md](docs/dev-setup.md)). `git config devkit.checkin 45m` (or `off`) sets the check-in, `git config devkit.quiet 23:00-07:00` hours without a wake-up.
- One window is watched: the first one in the main checkout that asked or had a helper at work, or the one that ran `./dev next --here`. An Esc pauses it until the next turn ends, and it wakes nobody while a question is open. When it can't tell something, for example whether the session still runs, it wakes nobody.
- `./dev next` shows whether somebody watches, since when, and what was said last, for example why nobody can be woken and since when.

### The front of a typed command says which line about it is lost (roadmap 1888)

- Windows: the front waits for the lines and the record that it writes beside a typed command when that command has ended, 5 s at most, and only when
  they aren't written yet. The last second is for the line about a record that is late. It gave each of them 100 ms, some before the command
  started. With a writer held for 0.15 s or longer the line was lost nearly every time, and with one held for a second the command's record too,
  both without a word. A nightly was red by such a lost line; its disk was slow then. That this was the reason fits, but isn't proven.
- A line that the troubleshooting log may lack is said on the screen, with the reason, for example "Access is denied". When it is the line about a
  missing record, the message says that a view of the records doesn't count it. On macOS and Linux this holds for a refused command; for the
  others the screen is the tool's by then. The process beside the command waits up to 30 s for the log there. It gave up after 2 s.

### Tests: no git tidies up in the background (roadmap 1886)

- The git of a test starts no maintenance any more, whether the test uses our test kit or not: the root `.cargo/config.toml` switches it off, and
  the repositories of the templates have it in their own file. Such a maintenance took folders away while a test copied its repository, which
  turned landings and nightlies red by chance. A test that wants it switches it on with `git -c maintenance.auto=true`.
- `paddock_testkit::git_fixture::LF_CONFIG` is called `REPO_CONFIG`, because it says more than the line ends now.
- The test of the `./dev` commands in our texts also reads scripts that call the tool as `"$PADDOCK_DEV"` or `"${dev[@]}"`.

### The developer tool: small repairs (roadmap 1867, 1877, 1881, 1869, 1875, 1871, 1872, 1870)

- A `./dev wait` for an event that another worktree waits for joins that wait and ends with the event. It was refused, and `./dev land`, which waits
  with the same command, stopped its landing. A wait that queues names its own looks that failed, and a run that doesn't exist ends it at once.
- `./dev land` starts the CI run of a branch that holds main and needs no commit first, and runs the push check beside it. A red push check cancels that run,
  and says how it ended when it was over already. A run that this landing did not start is left alone and named.
- `./dev ci dispatch --landing` starts no run while `./dev land` would still add a commit to the branch, and names the commit.
- A branch that repairs a source file that is no text on main can be pushed. `./dev check unresolved` refused it. Every other file is compared as
  always; what stands in the repaired file can't be, so the check names each open reference in it.
- The push prints the warnings of its green rows; they stood only in the row's log. A row with more than five shows how many there are and its log. A
  row that rests on an earlier run shows none, and `./dev land` keeps them in the log of its push check.
- `./dev run` tells a program that is still there at a step's end to end once more, waits up to 30 s for it (10 s when the system
  refuses the order), and says after how long it ended or that it is still there. It named a program after 0.9 s and looked no more. Why `du.exe` was still there in CI run 12987 is not known: on Windows 1,200 ends took 5 ms at
  most. Why the test's end had left it there is known: Git's bash starts its programs outside of the job that nextest gives a test.
- C201 and C186 print the right rule number: C201 printed the number of a decision, C186 one of the playbook. A check that belongs to no rule prints none.
- Every `./dev` command and option that our documents, scripts, workflows and code name exists: a test asks the command line's own definition. It found
  three that didn't (`run-test --app`, `golden confirm`, `check --commits`); their texts are repaired.

### CI runners: idle job slots are emptied before a job is refused for the disk (roadmap 1714, part 1)

- A CI job on the Mac or the Windows PC empties idle slots as soon as less disk is free than a job needs (`PADDOCK_DISK_REFUSE_GIB`, 50 GiB). It did so
  only below 30 GB, so with 30 to 50 GiB free every job was refused and nothing went. When that isn't enough, the job empties its own slot too: it
  would get the same slot again at every rerun, with the space still in it. A refusal says what was emptied and which slots are held.
- A swept folder goes whole or stays whole: it is renamed into `<ci home>/.going/<slot>` and deleted there. A sweep that was stopped half way left half a
  build folder under its name, and every later build in it failed. The slot's next sweep takes what a stopped one left.
- `PADDOCK_CI_MIN_FREE_GB` is gone. A runner that sets it can drop the line; it changes nothing any more.

### The developer tool: code can't pick the place of a kept folder without saying which one it is (roadmap 1866)

- Whoever asks for the root of our kept folders names the entry of `docs/kept-folders.toml`, or why it needs none. Before, a test searched the code for the
  names of these functions, so a second name for one of them went unseen. The lists of source files in the register are gone.
- The register has a new entry, `sccache-run`: the folder in which the local compile cache server runs. Nobody had declared it.
- The local records of the test cache go after 30 days, those of earlier versions too. Before, only a command that nobody ran deleted them.

### The developer tool: a folder that is deleted goes whole or stays whole (roadmap 1878)

- A delete that was stopped half way left half a folder under its name, and the next reader took it for a whole one. Now a folder gets another name
  first, its own with `.going` behind it, and is deleted there. The next removal of the same folder takes what a stopped one left, also when the folder itself is gone. Where the name never
  comes back, the sweep of that place takes it: the daily `./dev disk clean`, the evictions of the caches, and each job for its socket folder.
- On Windows a folder with an open file stays as it was, and the message says so. Before, its other files were gone.
- The audit of the deletes lists each place that may still delete a folder where it is.

### Kept build folders: each job says which build files nobody uses any more (roadmap 1879)

- At the end of a day's first CI job in a build folder on the Mac or the Windows PC, the log says how many units of the folder no job used on the last
  3 days before today on which the folder was used, and how much space they take. Days on which nobody used the folder don't count. A folder that
  nobody uses any more goes whole after 14 days, as before. **Nothing is deleted yet:** `delete=off` in the line `target` of `conformance/ci/kept-folders.txt`.
- With `delete=on` these units go, each one whole and its fingerprint first, so a job that is ended half way leaves a folder that cargo can use.
- No unit goes when the marks can't be trusted: no older unit was marked lately, or a new unit was built on one without a mark. The log says which.
- The line on what the job used of its build folder stands at the end of the job now, because both come from one reading of the folder.

### Kept build folders: cargo marks what a build uses (roadmap 1714, part 2)

- In a build folder that is kept (the CI jobs on the Mac and the Windows PC, the push check) cargo sets the time of each unit that a build uses, with
  its own option `mtime-on-use`. So build output that nobody uses any more can be told from the rest. Nothing is removed yet.
- The option is unstable, so cargo reads it only with a variable that these builds set. Tags, rehearsals and release jobs build without it. The
  reasons, all that the variable changes and the way back are in `crates/devkit-build-sweep/src/marks.rs`. At its end such a job says in its log how many units of the folder it used and how many of
  them it built; a job that marked no older unit says what that can mean.

### The developer tool: the push and merge checks say what they could not read (roadmap 1865, part 5)

- The push check, the merge check, the secrets search, the audits, the hooks and the setup print a warning with the reason for each thing they could
  not read and go on without. Before, it counted as something that isn't there.
- The input hash of the tool stops when a config file of cargo can't be read, and it holds a variable that isn't valid Unicode in its escaped form.
  Both were left out, so the hash was that of other settings.
- A pass record that can't be read is still no pass, and the push says so.
- A secret in the environment that isn't valid Unicode is hidden in the logs too (`paddock-run`: `Secrets::of_process`). Before, it was left out of the
  list of what to hide, and nothing said so.
- An app whose `paddock.ci.json` can't be read gets its Windows lint in the push check. It was passed over.
- The sweep of leftover worktrees of a push names each one it can't look at, leaves it and goes on with the others.
- `./dev setup` sets the rights of the key file again when it can't tell who may read it.
- `./dev merge check` stops looking for lost tests when git can't read a file of tests. It counted as a file without tests.
- A landing's slot stays shut while it holds a file that git neither tracks nor ignores, also when nobody could list its files before the wait for CI.
- `./dev ci verdict` says "not measured" when the server doesn't say how the rerun of a job ended that the start check had stopped. It said red.
- Every command that reads a run's jobs gets the whole list or an error (`Client::all_jobs`, `attempt_jobs`). A list with a job missing was taken as it
  was, so a red job that wasn't in it could go unseen. `./dev ci record-fixture` records every job of a run, no longer the first 50 only.
- `./dev ci schedule-skip` lets the nightly run when the server has no job list of the last one. It could skip it.
- `./dev merge check` ends with 6 (not measured) when git can't answer whether a merge leaves reverted work out, for example when its
  `Paddock-Reland` line names a tree.
- `./dev check secrets` is not green when gitleaks left out a file that it may not read.
- `./dev run` says when git can't name the worktree a step runs in, or its dev-targets setting. A trial folder isn't taken from the environment when the
  repository's own setting can't be read.

### The developer tool: the run readers and the landing say what they could not read (roadmap 1865, part 4)

- `./dev ci`, `./dev land` and `./dev wait` print a warning with the reason for each thing they could not read and go on without. Before, a run,
  a log or a file that could not be read counted as one that isn't there.
- `./dev ci dispatch --trial` stops at a ticket that it can't open. It was passed over, so a third trial could start.
- A `./dev ci rule54` run whose running file can't be read counts as running, never as none.
- `./dev ci triage` says when it isn't known whether a flaky test failed on the baseline too (`also_on_baseline` is `null` with `--json`).
- `./dev ci trial-verdict` says "not measured" for a failed trial whose jobs can't be listed. It said red.
- `./dev rules number` stops when a file of the tree can't be read. It left the file out, with the placeholders in it.
- The push check and the landing name the state of a working tree "unknown" when git can't read a part of it. It could look like that of a clean tree.

### The developer tool: a check for thrown-away errors (roadmap 1835, part 1)

- Conformance C202 now reads the developer tool too, one top module after the other. A module is held by `deny(clippy::let_underscore_must_use)` at its
  own head: then an error that is dropped in it, in one of its files too, is red. `conformance/c202.toml` names the modules that are not
  held yet, 84 of 136 at the start. The list has to be right and gets no new name.
- C202 also refuses `.flatten()` over the entries of a folder and `.is_ok()` or `.is_err()` of a look at the disk, in the shared crates as well. A
  conversion of text, such as `Regex::new` or `try_into`, passes.
- `./dev check dropped-errors --tool` looks for the forms that need the types in the developer tool; CI runs it on every system.
- The push check has a new row, `dropped-errors <workspace>`: this look, when Rust code of `crates/` or of the tool changed. When it can't look, it is
  "not measured" and the push stops. Before, only CI asked. The command now ends with 6 instead of 7 when it can't look.
- C201: a file that is shipped and whose name says test is red, because many checks leave such a file out. Three were renamed:
  `ci_setup_windows.rs`, `cmd/ci/setup_windows_tests_.rs` (the command keeps its name) and `merge_check/lost_test_check.rs`; `host_tests` is a folder now.
- The variables of the setup tests, `PADDOCK_SETUP_*`, are declared in `paddock-ci-config`. No check had seen that they were not.

### The developer tool: what deletes, ends or takes over says why it could not look (roadmap 1835, parts 2 and 3)

- `./dev disk`, `./dev worktree`, `./dev health`, the tool cache and the steps of a CI job on its own machine stop taking "could not look" for an answer.
  What would be deleted, ended or taken over stays, with the reason and a next step; one bad entry doesn't stop the others.
- `./dev worktree clean` names a worktree that nobody can look into, and the commands that drop it when you know that no program works in it.
- `./dev health` says when its limits, a folder's size or a record can't be read. It prunes nothing while the limits, the disk, the last start or a
  running prune are not known.
- `ci prune-build-folder` and `ci prune-folder` leave a folder alone when a part of it can't be read and what was read is under the cap.
- `ci kept-clone` keeps a clone that it can't look at and builds from the work folder. Before, it made the clone again.
- `ci isolation pattern` needs the CI home: without it nobody can tell whether the pattern would also end the holder of the job's slot.
- `./dev` no longer hides what the tool says when it sweeps its holds or checks the hash of a tool that was downloaded or built.

### A CI step names its tests that could not look, and a push runs more of the source audits (roadmap 1849 and 1848)

- `./dev ci run <project> <phase>` in a CI job now names each test that could not look, with its reason, as `./dev ci step --kind test` does. Such a
  test counts as passed there, and before, nobody said so: in the nightly's coverage of the shared crates, for example. The exit code of the
  step stays as it was. When the answer can't be read, the step says that it is not known.
  The step "Orphan guardian as a user" does the same for its tests. Run 12837 named 17 tests of the shared crates this way, all on Linux.
- 15 of these 17 can look now: `--obey-file-rights` of `./dev ci step` and `./dev ci run` takes root's right to pass over the rights of a file from the
  command. The shared crates' tests on Linux use it, in their job, in the coverage and in `run-test.yml`, and so do the developer tool's, which had it as a line of shell.
  Two still can't: `leak::a_killed_test_leaves_no_run_and_no_command_behind` needs another user than root (the guardian step runs it as one), and
  `shim::a_front_that_gets_no_helper_leaves_a_line_too` can't look on Linux at all, whoever runs it.
- A push runs 104 more tests of the profile `member-audits` of the developer tool: the audits that judge files of the repository, and the controls
  beside them. Before, a fault in one of these files showed only in CI. The audits of a push take about 1 s longer.
- A new test file of `tests/it` that reads the repository, makes no folder and starts no program is refused until the profile has it. What this
  check does not see stands at `only_reads_the_tree`: an audit beside other tests, for example, still has to be named by hand.

### The known holes in zbus 5 are repaired in our lock files (roadmap 1847, 1887 and 1953)

- `zbus` 5.19.2 and `zvariant` 5.15.2 in every lock file (`crates`, Debrief, Dyno and its fuzz tests, Pitcrew, Pitwall, Spotter). On Linux, a message on
  D-Bus could cut a program off from it until the program restarted (RUSTSEC-2026-0724, repaired in 5.19.1), cut it off or use up its memory
  (RUSTSEC-2026-0740), or make `zvariant` stop the program or use up its memory (RUSTSEC-2026-0741); nothing was read or changed.
- No `deny.toml` accepts a known hole. For one day those of these seven workspaces accepted RUSTSEC-2026-0724, because RustSec's list didn't name 5.19.1 as
  repaired yet. It does since 28 December 2026: the entries turned the nightly's audit red, as planned, and are removed. `unused-ignored-advisory = "deny"` stays for
  the next exception.
- `field-offset` 0.3.8 in place of 0.3.6, which was withdrawn because safe code could keep a reference to memory that is gone. GTK uses it, only on Linux.
- `./dev audit nightly` and `compare` name a finding that a `deny.toml` accepts, with its reason, as a warning. Before, they said nothing about it. An entry
  that is no longer needed is a finding that says to remove it. When cargo-deny counts notes that the audit can't match to an entry, the audit is not measured.

### One build of the developer tool per machine, and one build folder per worktree (roadmap 1778 and 1783)

- `./dev`, Windows: the lock on building the tool holds for the whole machine, also between two copies of Git. Before, two CI jobs built the same tool at
  the same time, over 3 minutes in a landing that changes it. A lock that can't be asked for ends the run; it is never taken for a free one.
- `./dev`, Windows: one install of a compiler at a time on the whole machine. Before, a waiting run could take over from one that was still at work.
  An older `./dev` doesn't know this lock: beside one, two installs are still possible.
- `./dev`, when it has waited too long for a lock, names the process that holds it, or says that it isn't known.
- `./dev` refuses a downloaded tool that doesn't fit its checksum, as before, and now says how long it is and what the server said about it.
- `./dev` says when a build waits for another one's folder, and for how long. Without a folder for the lock it builds nothing.
- `./dev ci run-test` runs its job with main's published tool, also on a branch that changes the tool: the job no longer builds a second one first.
  The log and the result say whose tool ran. `--own-tool` takes the branch's own; a `measure/*` branch can't, and without main's tool it isn't started.
- A `measure/*` branch starts no tool of its own in any CI job: `./dev` ends there before it builds or starts one, and `./dev ci dispatch` refuses such a
  branch. This stops a mistake, not a person: a branch brings its own workflow file.
- `./dev check --pre-push` in a worktree builds in the worktree's own recorded folders, the ones `./dev worktree build-dir` names. Before, it built in
  `target` inside the worktree, everything a second time beside the builder's. `target` folders that are there already stay until the clean-up takes them.
- `./dev worktree build-dir` also takes a workspace's path: `tools/paddock-dev` is `paddock-dev`.
- Nightly: `C100` and the five fuzz jobs fetch `./dev` instead of building it, and so does Debrief's licence job. The fuzz jobs use the nightly compiler
  only for the fuzzing. A test finds a job that starts `./dev` without the key for it.

### The developer tool: what can't be read isn't deleted, replaced or taken over (roadmap 1850)

- A folder stays when the kind of something in it can't be read, because a git repository may be in it. It also stays when nobody can say where the
  home folder really is.
- `./dev worktree add` and `./dev disk adopt` leave a `.git/info/exclude` that can't be read alone. Before, the user's lines went. The tool's line is now added at
  the end, so a link in the file's place, its rights and lines that aren't UTF-8 stay.
- An owner record that can't be read is no longer replaced. `./dev worktree build-dir`, the generators and `./dev disk record` stop and say what to do.
  `./dev run`, `./dev disk adopt` and a CI job name it and go on. `./dev worktree drop` lists the folder as kept, also the one for test files.
- A lock file that can't be read counts as held, whatever its age, and the message says when a person may delete it. The daily clean and the scheduled
  prune then don't start, and the step that would have started them says why (for the clean once a day). A lock that is gone when it is looked at is no
  longer taken for an empty one: two waiters could both get it.
- A build folder whose time can't be read no longer counts as unused since the time in its record. It stays and is listed with the reason.
- The CI runners' store of built tools keeps an entry whose time or size can't be read, names it, and says that the store holds "at least" so many
  bytes. A store that can't be listed is named too.
- The log folder of a push or a landing stays when it can't be read whose it is. Where the file that says so is empty or cut, it stays for a week. A run that
  can't write that file says so.

### The record of a run says how long the disk took to answer (roadmap 1830)

- `paddock-run`: while a step is recorded, a thread of its own writes one small file about every 5 s in the folder of that record and waits until
  the disk has it. Each reading of the machine holds the longest answer since the one before (`DiskAnswerMicros`), or how long there has been none
  (`DiskAnswered` is false). Nobody waits for that thread: a disk that hangs holds up neither the readings nor a stop nor the step's end.
  The launcher's process itself may stay in the system until the disk answers; that is not tried.
- `paddock-run`: the same thread asks for the free room of the disk, and a thread of its own writes the step's file of what else was busy. Before,
  the thread that takes the readings did both, so a disk that hung could hold it up.
- New event `cut`: the step's last lines may be missing, or a part of its output is lost. Before, only a line in the log said so. The step now
  also hears of it when its own log or the run log could not be written; a run log that fails after the step's end is said by `run` alone.
- What the watcher waits for at a step's end shares one time, which is over before the launcher stops waiting (it was 13.5 s against 10 s).
- The record's format is version 3. Versions 1 and 2 are still read; there the time of the disk is "not offered". An older tool refuses
  a record of version 3: `./dev runs log --program` names both versions. In an older `./dev runs watch`, and where a record comes through the job's
  log, it only says that lines cannot be read. From now on these two name the version as well.
- `./dev runs log <run> --program` shows the longest answer of the record's disk in each step, and in how many readings it is not measured.
- `./dev runs log <run> --errors` shows how every machine of the run was while a test failed: processors, memory, disk, and a time of 20 s or more
  without a reading. One sentence says whether this machine was full, or was not and another one was, and for how long nobody looked at it. It
  names no cause: that two machines share a computer stands in no record. "Full" is the rule of the wait before a heavy step (`room::Limits`), and
  the line says of what: memory or processors. A number that only some readings have, and a record that is not whole, are said as that. A
  machine on which no step with a record was under way then is said to be one that nobody looked at.
- What a failed test said is cut after 3 lines, as before; now the view says how many more there are.
- `./dev runs log <run> --errors` names the tests that could not look, each with its reason, also in a run where nothing failed. A job that ended
  because it could not look is "not measured", and one whose end the server calls by an unknown word is "not known"; both were "failed".
  Where a log stops too early, has no whole closing line, or a closing line names a test that has no line of its own (a test can print one, too), it
  is "not known whether every test could look". The first line also counts the jobs that passed. In `--json`, `failed` holds
  only jobs that failed; the others are in `notMeasuredOrNotKnown`, the tests in `tests`.
- The first error of a failed step is the first error that a compiler or a linter gives with its place, and the place stands behind it (roadmap
  1804); then the first line that says what failed: `error: `, such as a linker's, `npm error `, or the launcher's reason (it cannot run the
  command, or the step hung and was ended). Before, it was the step's last line, for example a warning of cargo about something else. Any other
  last line is no longer called the error: the view says "no error found; it ended with: ..", looks for no earlier run with the same line, and
  the overview page shows it as not known. A line that says only that something failed (npm's, `failed (exit 1): ..`, a linker's or a build
  script's, a step that hung) is shown, but not called the same failure as another, and "why it is red is not measured" stands below it.
- `./dev runs log <run> --errors` counts no job that only calls others (`onlyCallOthers` in `--json`): the jobs it calls are in the list
  themselves. `--program` says for the least memory, the programs and the threads, too, how many readings do not have them.

### A program that can't be ended is named, and nobody waits for it without an end (roadmap 1814)

- `paddock-proc`: `Supervised::kill`, `terminate` and dropping one waited without an end for a program that can't be ended, for example one that hangs in
  the system on a dead disk. After 10 s the log now names it, and the wait gives up when nothing has moved for 5 minutes. The answer (`Leftover`)
  names that program, and asking again gives the same answer until it has ended. A thread of its own collects it then. An app that quits
  normally can still take these 5 minutes; before, it hung for good.
- New: `Supervised::kill_saying`, where the caller hears whom it waits for, and `Terminated::ToldToEnd`: told to end, not known whether it has.
- Asking `kill` a second time no longer says that nobody is left when a helper was left the first time.
- The folder of a `Scope` stays when one of its programs may still run. Before, it was deleted under that program. The log names the folder.
- The orphan guardian, too, leaves the folder of a group that has not emptied after 10 s.
- `paddock_proc`: `processes_mentioning`, `processes_with_command_lines`, `processes_inside` and `own::look` answer `None` when the process table could not
  be read, instead of an empty list. A `Scope` then keeps its folder, a test's reaper fails the test, and `./dev ci host-cleanup` warns.
- `./dev worktree add` stops with a reason when it could not read which agent it works for. Before, the lock named no session, and such a lock
  counts as given up after 7 days, although the agent may still work in the worktree.
- A run of a `Scope` that was told to end and not seen to end keeps the folder, too. The summary says why it is not known who is left.
- `paddock-chromium`: a throwaway profile stays when a program of the browser may still run, or when nobody could look for a helper that had
  left its tree. A later start removes it; that sweep does not ask whether the browser still runs.
- `paddock-chromium`: a browser that fails to start is now searched for helpers that left its tree, as one that is closed is, before its throwaway
  profile goes. The self-test of Chrome for Testing on Windows keeps its profile under the same rule.
- `paddock-plugin-host`: a plugin of which a process may still run keeps its files. `remove` and an update stop it and
  answer with an error that says what to do. Before, an update deleted the old files first and stopped the plugin afterwards. Not yet: `rescan`
  forgets a plugin whose record can't be read, and a later `remove` then asks nobody.
- `paddock-ipc`: new `launch_or_left`, which says with its error who is left of a child that did not start. `Child::end` says it of a running one.
- `paddock-run`: a step whose command was told to end and doesn't is over after 5 minutes in which nothing moved; before, it waited for good. After
  10 s a line names the command. The step keeps its result (limit, stop, silence), and the log and the record say who may still run.
- `paddock-run`: when a program still holds the step's output when the step is over, a line in the log says that the last lines may be missing,
  beside that program's name where it is known. On Windows a program that prints nothing can cause it, too.
- `paddock-plugin-test`: the fixture's operation `quit_soon` is gone: it ended the process after 50 ms, whether its answer was out or not. `pid` answers
  the process's id, and a test ends the process once it has the answer.
- New: `Supervised::wait_told` waits by the same rule for a child that the caller has told to end, and leaves its status to be read.

### Services: each answer says what is true (roadmap 1822)

- `paddock-service`, Linux: a unit whose file was removed while its program went on is restarted when it is registered again. Before, `enable --now` left the
  old program running, and the install said that all was well. A unit that `systemctl is-active` calls inactive or failed is only started, as before.
- `paddock-service`, macOS and Linux: a system service whose file may not be written says that administrator rights are needed; before, that reason got
  lost and the error was "could not be written". A user's own agent still gets the text with the file, because administrator rights are no help there.
- `paddock-service`, Windows (breaking): when a step gave no answer and it isn't known whether the users can still start the service, the error no
  longer goes on with "only an administrator can start it". `End::Kept` carries a `CanStart` (as before, administrators, not known) in place of a `bool`.

### A slow machine makes work slower, never wrong (roadmap 1807, first part)

- `paddock-proc`, Linux: the end of a program whose programs keep starting one another could signal nobody and say that nobody was left, while they went
  on. An empty look at its process group now counts only when the kernel says that the group is over.
- `paddock-proc`, a run with `Limits::hang_guarded`: "spins" is now judged by 15 minutes of processor time, not of the clock. Two ways to wait for
  ever have an end: nobody can look at the program for 5 minutes, and a helper holds the output for 5 minutes after the program itself has ended. A
  program that asks again and again without output ends after 60 minutes.
- New `Output::not_known`: the run was ended, and whether the program had stopped is not known, with the reason. `Outcome` has no new case.
- New `paddock_proc::wait_gone`: waits for the end of programs that were told to end, with one look for all, and names whom it waits for. A CI
  step's abandoned phase and the host clean-up use it; the clean-up no longer calls a process a leak that only ends late.
- New `paddock_proc::waiting_lock`: the one wait for a lock that another program holds. It names the holder at once and every minute, and ends when the
  same one has held the lock for 60 minutes. The roadmap (15 s before), the owners of the worktrees (15 s), the notes of a landing (60 s), the installed
  `run` (120 s), the kept tools of CI (120 s), the remote's refs (10 minutes), the trial clone (20 minutes), the set-up of the Windows files (30
  minutes), the npm cache (50 minutes) and a worktree's preparation use it. `./dev ci dev-tool-store publish --lock-wait-secs` has no default any more.
  `./dev worktree add` and `worktree ready` show what a preparation says while it runs, so also whom it waits for.
- `paddock_proc::queue_stall` is gone; nothing used it but the wait for a build folder.
- `paddock-proc`: `run_waited` and `run_waited_noting` take `Limits` and answer `Waited` (the outcome, whether it was cancelled, `not_known`);
  `run_waited_cancellable` is gone. `SessionLimits::stall` replaces `read_timeout`: a read ends when nothing of the program moves. New
  `Output::unfinished`: why a run did not end by itself, in words.
- `paddock-git` and `paddock-repo-graph` have no time limits any more: `Batch::with_read_timeout` is gone, `GitHistory::new` and `CargoCli::new` take
  only the folder.
- `./dev`: the programs it asks are ended when they don't get on, not after a fixed time. A push that was cut asks the server whether it arrived. A
  phase of `kept-clone` and `stable-workspace` may take as long as something of it moves. `PADDOCK_GUARDIAN_BUILD_TIMEOUT` and
  `PADDOCK_GUARDIAN_TEST_TIMEOUT` are gone.
- New `TreeEnding::unread`: why it is not known whether a tree had more programs. An abandoned phase warns about it.

### Tests: a look at something half made is no fault (roadmap 1821)

- `paddock-testkit`: `exe::write_program` and `StandIn::install` make the program beside its place and rename it, so it is there whole or not at
  all; a stand-in's script is there before its program. New: `path::files_below` and `path::contents_below`. What is gone before it is read is
  left out, and every other error is an error.
- Conformance C203 finds a test in `crates/` or `tools/` that writes a program in its place and lets it run afterwards.
- "No sccache server answered" is no longer read as a cache without hits: the client prints counters of 0 by itself then. The stats step of CI,
  setup-rust, the checks of the local server and the launcher `./dev` say that nobody answered, or that it is not known and why.
- A CI step that gives up on one of its phases waits until the phase's programs have ended, however slow the machine is. Before, it said "still
  running" after 10 s. It gives up only when no more of them have ended for 5 minutes. It then says which one still runs and which one
  could not be looked at.

### Developer tool: `./dev ci run-test` names the tests that could not look (roadmap 1784)

- A test that says "not measured" (`paddock_testkit::not_measured!`) no longer counts as passed: the answer says "12 passed, not measured: 1 tests
  (package test)", and the run is not green. The job itself is red, because `ci test-results collect --not-measured <file>` ends with exit 6.
- The line of such a test has its reason. A run whose branch does not ask yet says that such a test counts as passed there.
- `paddock_testkit::not_measured!` fails the test when the file that a gate named cannot be written. Before, the gate counted that test as passed.
- On Linux the browser starts as root, and Debrief's tests get their DuckDB library and a display.

### Coverage: one cut profile no longer fails the whole measurement (roadmap 1823)

- `paddock-proc`: the children made by `testchild` write no coverage profile. Most tests end such a child, and one that was ended while it
  wrote left a cut file.
- New command `./dev coverage-profiles <folder>`: names each damaged profile, and each empty one, which the merge skips without a word. It always
  prints one line with the counts. More than 10, no whole profile, or an answer that is not known is "not measured", exit 6.
- The coverage of `crates/` and of Pitwall runs the tests without a report, then this command, then `cargo llvm-cov report --failure-mode all`.
  The minimum of 90 % and Pitwall's 99 % are as before.

### Developer tool: a push starts only what it needs (roadmap 1800 and 1810)

- A `git push` that sends nothing says so in one line and starts no tool. Input from git that was cut or can't be read is refused.
- `./dev check --pre-push` by hand does what a developer's push does: the fast rows, and it names the host tests it left out. The full gate is
  `--set all`. Before, both ran every host test of what the branch had changed.
- A push of a red proof (`measure/*`) is checked by main's tool, never by the branch's own, which may have guards taken out. Only rows that start
  nothing of the checked tree run; the output names the others. Such a branch is pushed alone. New: `./dev hooks main-tool`.
- After this lands, run `./dev hooks install` once in a checkout of `origin/main`. Until then the older hook starts the branch's
  own tool, which refuses a red proof only when the branch already holds this change.
- The hash of another commit's tool (`./dev land`, `./dev hooks install`, a red proof) takes that commit's compiler pin and cargo configuration, no longer those
  of the checkout that asks.

### Shared crates: the life cycle of a service (roadmap 1806)

- `paddock-service`, Windows: two installers at once no longer delete each other's service. The one that comes second is told that another
  install was faster, and changes nothing (`RegisterError::MadeByAnother`).
- What an install does with a service in each case stands in one table (`privileged/stand.rs`). An error has the cause and what is there now
  (`InstallError { cause, end }`, before an enum): "The service was removed. Its old program still runs: restart the computer.", or that the old
  service was deleted when Windows wants administrator rights for the new one. A new service that is read to start another program goes also when
  a step before gave no answer.
- A service that the person switched off stays off after an update, also when Windows makes it anew. `Installer::install` takes a `Switch`: with
  `Leave` the switch stays as it is and nothing is installed where nothing is registered; `TurnOn` switches it on. `Report::stays_off` says that
  it is off. A switch that can't be read stops the update before anything is touched; `sc qc` without a start type counts as that everywhere.
  Whether the service runs is read apart from it, so such a service still shows as running (`Inspection::job`, `ServiceStatus`).
- `Installer::with_preparation` takes the place of `Installer::preflight`: what the caller writes for the service is written after everything that
  can refuse the install. `start_kind` says how a service starts and needs no administrator rights.
- A service is removed only with a proof that was read: others can change its program, or put one where it is missing; another program is
  registered; or it isn't what this install wrote right before. A step without an answer, a program that is missing in a protected folder or a
  later install of another version is none, so the service stays and the message says why. A refused source or preparation looks at the program too.
- Windows: an install that ends before it touched the service also reads the rights of the service (`Backend::rights`). Changed ones are a proof.
- `RegisterError::NothingWritten`: the first step of a registration failed, so nothing was made and nothing is removed. When the old job never
  ended, the message says to restart the computer instead of naming another install.
- macOS: two installs at once keep the service of the first one, also when launchd refuses the second one's job.
- `elevate`: a long reason keeps its start and its end, with "[…]" between them. `os_log::read_it_in` names the place where a person reads it.
- Breaking: `Backend::update(switch)` returns `Updated` or `NotUpdated`, and `RegisterError::UncheckedBeforeStart` is `TakenBack { why, left }`.

### Shared crates: text of a program that is not whole is not taken for its answer (roadmap 1809)

- `paddock-proc`: `Output::stdout()` and `stderr()` give the text only when it is known to be whole; otherwise the error `Cut` names the program,
  which stream, why and what to do. `shown()` is for messages and says that a part is missing. `up_to(mark)` is for a program that marks the end of
  its answer. New reasons: somebody else ended the program (a signal, a cancelled scope), or a program that it left behind still held the output
  when the time was up. Before, such a text counted as whole. How a run ended is told as before.
- `paddock-run`, `paddock-service`, `paddock-repo-graph`, `paddock-chromium`, `devkit-roadmap` and `paddock-download` decide on whole answers only.
  A checkout whose `git status` came in part is not called clean, a browser that answered in part is "not known", and a proxy setting over 256 KiB
  is named in the log and not cut in silence. The `PATH` of the login shell still counts once its end mark came.
- Dyno, Debrief and Pitwall ask the same way for what a tool printed when it has ended. Dyno leaves its background service as it is when the system
  gives no whole answer about it; before, it registered it again and so ended an agent that ran. What Dyno reads line by line while a tool runs
  (`run_streaming`) still stops at its limit without a word.
  When it can't tell whether an older Dyno left its start entry, it says so.
- `paddock-proc`, breaking: the fields `Output::stdout`, `stderr` and `truncated` and the functions `stdout_text()` and `stderr_text()` are gone.
  `printed()` is the standard output of a program that ended well, or why it is not whole; after a bad end it is what there is, to show.
  `Printed::last_words()` is what a program wrote until it was ended, for a message that says itself how it ended.
- Developer tool: git's lists and its "no", the audits, the gates' counts, the test cache, the trial readers and the health look count only when all
  of it came; otherwise they say "not known" or "not measured", what was missing and the limit. A landing reads a step's text whole, no longer its
  last 64 KiB. A list of processes with an error beside it keeps the folder. A program of a CI phase that was given up gives no answer.
- `./dev health` prunes nothing when the limits set on the machine could not be read, from git or from `health.toml`; before, it took the defaults.

### Developer tool: "could not look" is not "not there" (roadmap 1791)

- A folder, a lock, a record or a mark that can't be looked at is never taken for a missing one: nothing is deleted, ended, replaced or let through
  because of it. `./dev worktree list` says `state?` and why, and `no-.git` for a folder that lost its `.git`; before, both were `missing`.
  `./dev worktree drop` and the push's own clean-up ask before git does: git forgets a worktree it may not look at and leaves its folder.
- `./dev setup` leaves a key file that can't be read as it is; before, it was written again without what else stood in it. `./dev hooks install`
  saves a foreign hook that is no text; before, it was lost.
- `./dev ci release-isolation verify` has a finding for a configuration, a folder or an archive that nobody could read; before, it was passed by.
- A job's temporary folder: an owner file whose folder is gone goes with the next sweep. `./dev deps`: an entry that can't be removed stops no
  eviction and fails no fetch.
- The owner record of a kept folder keeps a control character of a path; before, it became a space, and the folder counted as an orphan.
- `tools/paddock-dev/clippy.toml` bans `Path::exists`, `is_file`, `is_dir` and `is_symlink`, tests included and without exceptions.
- `paddock-run`: `MissReason::Unread`, "could not be read". An older reader refuses the line with the new word, names it and reads the others.

### Shared crates: nothing is ended or removed for an answer that is not known (roadmap 1799 and 1793)

- `paddock-proc`: on Linux a program whose first thread has ended still runs while it has other threads. Before, it counted as gone, so what it held
  could be taken from it. When the number of its threads can't be read, the answer is "not known".
- `paddock-service`: an update of a privileged service keeps the service's registration. Whenever it is cut off, or a command gives no answer, the system
  still starts the old or the new program with the computer, and running the update again ends as one full run. On Windows the service is set up again in
  place and read back. Only one that reads back different, or whose rights somebody changed, is deleted and made again, with a short time without a
  service, as before; the log says why. A step that fails deletes nothing, also when the new version changes the property that it sets: the
  service stays, isn't started, and the error says what to do. What `sc`, `reg`,
  `launchctl` or `systemctl` print counts only when it was read whole, and an access list that can't be read stops the update before anything is
  changed. An error says "not known" where the answer to the delete or to the last change of the rights was lost. During the update only an administrator can start the
  service, and an update that ends early says so.
- `paddock-service`: on every system a failed command, a refusal, a missing approval or the person's switch removes only a service that this
  install made. One that was ours before an update stays, and the error says so; it goes only when it starts another program or one that others can
  change, or when the program or the registration is not what was written. Whether others can change the program or its folder is looked at
  whichever step failed. An update still switches a service that was off on again on Windows and Linux.
- `paddock-service`: an install that can't find out what is there changes nothing and says so. One whose old service doesn't stop within 20 s
  replaces nothing. An uninstall asks again after a lost answer, and says "gone" only when the system says so.
- `paddock-service`: `Backend::hold` (its answer is `Held`) and `Backend::update` are new (by default: nothing, and the same as `register`), and `Inspection::withdrawn` is no longer true for a job whose state isn't
  known. Test support: `FakeScm`, a service manager that remembers, and `Cut`, which ends the work before a step.

### Shared crates: seven more forms that hide an error are refused (roadmap 1780)

- Conformance C202 refuses `Err(_)`, and, where no `Err` is named, `_ =>` beside `Ok(..) =>` and `matches!(.., Ok(..))`.
  `./dev check dropped-errors`, which CI runs on every system, refuses `unwrap_or`, `unwrap_or_default`, `is_ok_and` and `map_or` on a `Result`.
  Both hold outside tests, unless a reason stands beside the place. The second ends with 5 for a finding and 7 when it could not look.
- C178, C187, C191 and C202 ask one function whether only tests see some code, and C181 and C189 one whether tests hold it. Code under
  `cfg(any(windows, test))` is both, so all six read it.
- `cargo paddock-plugin`: a `manifest.toml` that can't be looked at is no longer called missing. `paddock-plugin-package`: a program whose entry in the
  package is damaged is no longer called missing. `paddock-pitwall`: a discovery file that can't be read is no longer called damaged.
- `paddock-live`: `RegisterError::Thread` holds what the system said. `paddock-window`: a step of closing the app whose thread
  can't start logs why.
- `paddock-service`: after a crash in the service manager, "Open Login Items" works again; before, it said "busy" until the app was started again.
- `paddock-run`: `Pressure` says `failed` for a file that can't be read; before, "not offered". The lines of a log stay readable after a panic.
- `paddock-assistant`: when the size of the conversations isn't known, none is removed for it. `paddock-ipc`: when the number of processors isn't
  known, a start gets the longest time; before, the shortest.
- `paddock-ipc`: a child no longer ends because a signal broke off its wait for the host. `paddock-proc`: `Supervised::is_running` says no only when the
  process is known to have ended. `paddock-env`: a damaged file that was just set aside is not removed as the oldest copy after the clock was set back.
- `paddock-service`: on Linux the login item says why the app's program can't be found.
- `paddock-service`: a state file that can't be read or is damaged proves no service: a start keeps waiting, and a first run doesn't say that its
  service came up. An uninstall whose service can't say which process it runs leaves the service as it is and says so; before, it
  removed the program without waiting for that process. The waits of an installation end by the clock too, and an update whose first questions
  took 15 s (`Waits::begin`) doesn't begin; before, it could more easily be ended between "delete" and "create". Nothing holds for a
  command that hangs later. A launchd job without a state, or one that runs without a process number, isn't called stopped.
- Tests: `FakeSystem` answers a command nobody gave it an answer for as a machine without services does, and fails the test for a question it
  doesn't know; before, every such answer was an empty success.
- `paddock-pitwall`: only a refused connection is called "not running". Any other failure is said, and so are a discovery file that can't be used
  and the last failed look of a pairing that ran out of time.
- `paddock-run`: a front in a folder whose name can't stand in a list of folders starts nothing and says why; before, two such fronts started each
  other without end. `paddock-startup`: a question that a busy app closes late counts as closed, so the window can ask again.
- `paddock-plugin-package`: a disk that fails while a package is read is `io`; before, "not a plugin package". `paddock-net`: a signal no longer cuts a
  connection of the stall guard.
- **Breaking:** `paddock-live`: `RegisterError::Thread` is `Thread(String)`, and `RegisterError` is not `Copy`. `paddock-plugin-package`:
  `Package::extract` answers `NotAPackage` for a damaged entry, not `MissingFile`. `paddock-service`: `RecordFile::peek`, `Manager::recorded` and
  `Backend::job_process` answer a `Result`, and `parse::sc_pid` and `parse_main_pid` tell "no process" from "not said". `paddock-pitwall`: new
  `FoundKind::Unclear`; its reason is in `problem`.

### Shared crates: errors that were dropped are said (roadmap 1719)

- `paddock-panels`: a drag goes on when the system doesn't say where the pointer is, and the log names it once a drag. New:
  `Pointer::position` for a source that knows the place itself. `paddock-plugin-package`: `damaged_keys` and `remove_damaged_key` show and remove
  a stored key that is no key any more. Dyno: a job that no thread can run is refused and no longer counts as running.
- An error in `crates/` can't be thrown away without a word any more: conformance C202 and the lint `let_underscore_must_use` refuse it outside
  tests. A place where the error doesn't matter says why beside it (`// conformance: dropped-error — <why>`). An exception to the lint needs a
  `reason`, and no crate root takes it back. `crates/clippy.toml` bans `Path::exists`, `is_file`, `is_dir` and `is_symlink`, tests included:
  they say "no" for a folder that can't be read. An exception to a ban needs a `reason`, in tests and examples too. The apps, `tools/paddock-dev`
  and the five `crates/*/fuzz` workspaces are not covered by the bans.
- `paddock-env`: `there` tells "it is there", "it isn't" and "not known" apart. New: `nobody_waits` for a message whose reader may be gone, and
  `var`, which warns about a value that is no Unicode. `AppDirs::for_app` and `VersionedFile::save` answer an error where the system doesn't say
  what is there; a file that can't be read isn't replaced.
- `paddock-proc`: `StopReport` has `table_error`; when neither the list of programs nor the Restart Manager answers, the exit code is 11 and
  not 0. An `Output` that couldn't be read to its end says `truncated`, and a read that a signal broke off is tried again.
- `paddock-run`: a build folder that can't be checked against the home folder stops the run (exit 78). A tool that may be the front itself is
  passed over and named: before, it was started. A last log, lock or folder that can't be cleaned up is said.
- `paddock-cli`: a result that could not be written (a full disk) ends with exit code 1 and says so; before, the code was 0. A closed pipe stays no
  failure. New: `print` and `note`, the one way to write for `paddock-bench` and `cargo paddock-plugin`.
- `paddock-env::warned` logs a failure that changes nothing for the caller. `paddock-channels`: the secret of a removed channel that can't be deleted
  is named; nothing deletes it later. `paddock-packs`: a folder that can't be read to its end is a problem and no shorter list.
- `paddock-siblings`: `FileProbe::is_file` returns `io::Result<bool>`; an import says when nobody can look at a file. `paddock-metrics`: new
  `EntryKind::Unreadable` (counted as skipped), and `existing_ancestor` is `None` when a folder can't be looked at, because one above it may be on
  another disk. `paddock-plugin-host`: a plugins folder that can't be read is one failed entry of `list`, and a damaged record no longer hides without
  a word when the plugin is installed again. `paddock-startup`: a crash record nobody can look at gives `PreviousRun::Unknown`, and one that can't be read is kept as `crash-<process>.unread.json` once the user has answered or the run has ended cleanly; before, it was deleted unread. `paddock-mcp`: a key
  list or its folder that can't be looked at is a problem on the AI access page.
- `paddock-env::known` is `warned` for a value: `None` and the reason in the log. The window crates (`paddock-window`, `paddock-dialogs`,
  `paddock-panels`, `paddock-shell`) log what the window system refuses. `paddock-dialogs`: when the answer of a dialog can't be handed on, the
  dialog stays open and its command fails; before, it closed and the answer was lost. `paddock-window`: a popover that can't take its new size
  answers an error.
- `paddock-chromium`: browser settings that can't be read are not replaced by the frame colour, and damaged ones are named. A browser doesn't
  start when the port file of an earlier one stays, or when nothing could watch its time limit.
- `paddock-service`: `Backend::stop_mechanism` answers a `Result`; a service that can't be asked about is never "nothing to stop".
  Where nobody can say who is signed in, the Windows service host leaves the running program alone and starts none; before, it stopped it or
  moved it to a second user. A program it can't ask about for 10 seconds is stopped and started again. An older copy leaves the registration of
  a newer one when it can't look at that copy's program, and offers Repair; before, it replaced it. New: `scm_host::target_of`, `SessionUser`,
  `Life` and `Target::NotKnown`; `HostedChild::life` replaces `exited`. An `sc qc` that fails is "not known".
  `HostedChild::kill` says whether it worked; a program that can't be ended gets no second one beside it.
- `paddock-service` (breaking): `RegisterError::Other` is split. `Refused` is an answer of the system, `NoAnswer` is none, and
  `UncheckedBeforeStart` is a new Windows service that nobody could check. An install removes a registration only when an answer shows that it
  is bad. Before, one command without an answer deleted the Windows service. Now a step before the first start is asked for up to 5 times. When
  Windows still doesn't answer, the new service is deleted on purpose, because it would start with the computer unchecked. After the start it
  stays, and the message says so.
- `paddock-service` (breaking): `RunError::NoReply` for a tool that a signal ended or that lost the service manager while it worked (`sc` 1726,
  `systemctl` "Connection timed out"). Before, that counted as a refusal, and the installer removed a service that was running.
- `paddock-service`: `HostEvent::NotEnded` and `HostEvent::level`. A program that can't be ended is tried again with a growing pause, 1 hour at
  most, and said once.
- `paddock-run`: when the system doesn't say whether a step's command has ended, the launcher asks for the command's own status before it takes one
  that looks gone for ended. On Linux a program looks gone when its first thread ends before the others; its exit code was lost then. A file of a
  record that can't be looked at is named with the cause; before, it was "not a file". `paddock-proc`: new `Supervised::try_exit_status`.
- `paddock-proc`: the guardian, a scope and the reader of a program's output log after they let go of their lock. Before, a logger that starts
  a program itself could wait for ever.
- `paddock-setup`: the installer include is version 12. When nobody can say what runs, an install or update stops, and an uninstall goes on with a
  warning and then says "uninstall again". A folder check that fails stops the install (`check-dir` exit 6, `apply-update` exit 32); a lock that
  can't be read is exit 33. A desktop user who can't be read stops no install.
- `paddock-secrets`: new error `OldCopyLeft` (`value_saved()` says whether the new value is saved).
- `paddock-service`: `Manager::installed` answers a `Result`. On Windows and with a launchd file a system that doesn't answer is "not known", as
  on Linux. `System::is_program` returns `Option<bool>`; `None` is "not known". `RealSystem` is no longer `Clone`.
- `paddock-env`: `shown_address`, `shown_host` and `login_of` are the one place that says where a login in an address ends. `RepeatedFailure`: a
  failure that comes back at every look is said once per cause.
- `paddock-download` depends on `log`. An address whose login can't be told from its host is refused; the host is read as the request reads it. A
  partial file that can't be looked at stays. A message names the host only where it is clear where a login ends, otherwise "the server".
- `paddock-updater`: `UpdateKey::resolve` answers a `Result`: a damaged key is told apart from none.
- `paddock-storage`: a clear keeps an item that the preview could not read or count, and a folder with more files than are looked at. The unused
  public `entries` is gone.
- `paddock-files`, `paddock-settings`: a save that failed is remembered, so "applied" is said only when the file holds the value. New:
  `Settings::peek`, which reads and moves nothing. A file of a newer version is kept as `.v7`, `.v7.1` and so on.
- `paddock-archive`: a folder that was moved aside is deleted only after a fresh look shows that it isn't the only copy. One warning per archive
  for rights that stay as they are.
- `paddock-runtime`: a release that can't be read for a moment stays in the state and is never removed while it is in use.
- `paddock-diag`: an unreadable log, folder or crash marker is named in the report and left where it is. `tail_of`, `log_files` and `log_window`
  are replaced by `try_log_files` and `log_window_report`. What can't be written as JSON leaves its cause.
- `paddock-log`: `CrashMarker::read` tells "damaged" from "could not be read" (`MarkerError`).
- `paddock-slots`: a holder that can't look at its job folder or its lock keeps the slot. `ReleaseLocks` and `read_owner` return a `Result`.
- `paddock-net`, `paddock-ipc`: a failed address lookup, a broken-off answer and unreadable groups of an account are logged with their cause.
- Dyno: a login service that can't be read no longer takes a running agent for unsupervised.
- `paddock-run`: a front that doesn't know its own file starts nothing (exit 126). `run rules status` and the records say "not known" where a
  folder of fronts can't be looked at, and a tool nobody can look at is named when none is found.
- `paddock-plugin-host`: `list` answers `Listed` with the plugins and what couldn't be read; running plugins keep running then.
  `paddock-plugin-package`: `remove_key` keeps damaged keys; before, they went with any other key.
- `paddock-mcp`: a key list that a hand edit broke is not written over. The bridge ends with an error when it can't read a request; before, with
  success. `paddock-window`: a window whose visibility isn't known counts as open, so closing another one doesn't end the app, and a place that
  can't be read whole isn't remembered.
- `paddock-build`: `is_placeholder`, `any_placeholder` and `stale_copies` answer a `Result`: a sidecar nobody can look at stops the build; before,
  the installer was made without it. `paddock-repo-files`: a file whose size can't be read is an error and not 0 bytes.
- `paddock-jobs`: a pool that got no thread refuses its jobs, `try_result` answers an error when a result will never come, `assert_nonblocking`
  passes a panic of the handler on, and a file whose size can't be read is an issue of the walk. `paddock-watch`: `Scan` has `unread`.
- Breaking: `paddock_runtime::RuntimeKind::locate` returns `io::Result<Option<PathBuf>>` and `self_test` returns `Result<String, SelfTestError>`;
  new `RuntimeError::NotTested`. `paddock_chromium::runtime::locate` returns `io::Result<Option<PathBuf>>`.
- `paddock-runtime`: an update never deletes the only release that can be read, nor the one that was in use when the state file is damaged. An
  install whose release can't be looked at keeps its archive.
- `paddock-slots`: new `FsLocks::write_note`, `read_note`, `clear_note` and `Note`; a note that could not be written is tried again.
- `paddock-download`: a partial file stays while its note can't be read, and an error of the disk names the file.
- `paddock-storage` (breaking): `Seen::not_whole` replaces `Seen::whole`. What was not measured whole is not offered, and the reason says why.
  Limits hold per category, and `RECHECK_ENTRIES` equals `MAX_ENTRIES`.
- `paddock-archive` (breaking): `sweep_stale` is private; `extract` removes leftovers older than a day beside its destination.
- Debrief: while a saved session can't be read, no store and no unpacked bundle is removed, at the start or by a clear, and the log names the
  file. "Clean up" keeps a store whose users, age or content are not known and says why. A storage folder that can't be read is no longer shown
  as an empty one.
- `devkit-roadmap`: `Push::NotKnown` when git can't say what is on the server; before, that was "no server". `Store::exists`, which nobody used,
  is gone.

### Developer tool: `./dev overview`, one page for a phone

- It writes one HTML file that says what ran, which red CI runs are still open and why, what waits and how long the CI of the landings took. The file is `overview.html` in the repository's git folder, or `--out FILE`; another file is never written over.
- It changes nothing: not the server, not the roadmap, not the logs. What can't be read stands there as "not known" with the reason, and the command prints it too. Secrets are masked. It waits 5 minutes for the server at most, plus the request that is under way.

### Developer tool: what couldn't be read is said

- `./dev ci slot check` compares the holder's token (`--token`, else `PADDOCK_CI_LANE_TOKEN`, which setup-rust exports) and answers "not known"
  without one. `./dev ci slot status` shows under `unread` why a holder that can't look keeps its slot.
- A red job whose machine may have gone away, while the server's list of machines can't be read, is still red. New: the answer says that it isn't known whether it was the machine. Before, that was left out.
- `runs why` and `runs log --errors` read lists of runs and jobs. A page without its list, or an entry without its time, is an error now; before, it was left out. A run that is made while the list is read no longer hides another one.
- `./dev runs watch` shows every CI run that isn't over (before: the newest 50), and `runs log` every job of a run. A list that changes while it is read is read again, three times at most; then it is an error.
- On Windows, a server that can't be reached is recognised as one, and the read is tried again as on the other systems. Before, it failed at once.
- A landing writes one last line for each of its branches. So a branch that was already on main, or that was skipped, is no longer taken for one that was killed.
- `./dev roadmap` says how old git's view of the server is by the last fetch of all branches, in whichever worktree. A fetch that failed, or that read one branch, doesn't count.
- A git setting of the roadmap that git can't read is an error; before, it was taken as not set. A dispatch says when it can't see whether its runner is online. The note of the flaky tests says when its oldest entries were dropped.

### Test leftovers that nobody could delete (roadmap 1762)

- A test that takes rights away gives them back, also when it fails halfway (`paddock_testkit::shut_folder`, Unix). One macOS test left its temp
  folder in every run since 11 November 2026: 581 of the 593 job folders on the Mac runner stayed for it, and 110 test leftovers on the
  development Mac. Nine more hold a read-only folder of a test that is not on main. For three no missing rights were found; why they stayed is
  not known.
- `./dev disk clean` goes on after an entry it cannot delete. It names at most 20 that stay, each with its error, says whether a later clean can
  help and prints the command that deletes them. It takes no rights off by itself. Each line of its log starts with the time. The sums name what
  an earlier removal could not finish.
- The clean and the prune at 85 % leave a folder alone in which another volume is mounted, and say where. Before, the delete would have gone into
  the volume.
- On the Mac runner a job whose temp or socket folder stays is red, and the message names the folder. Until 25 December nothing said so, then a
  warning. An earlier job's folder is still a warning.

### `paddock-proc`: who runs below a program can be "not known" (breaking)

- `descendants` and `descendants_of` now return `Option<Vec<ProcessId>>`, as `descendants_of_all` already did. `None` means "not known": the list of processes could not be read, or a program names the asked one's number as its parent and who has that number now can't be read. Before, such a program counted as a child, and `kill_tree` ended it, although it may be a stranger's. This matters most on Windows, where a program keeps the number of a parent that has ended.
- `kill_tree` leaves such a program alone, and its answer says "not known" with the reason. A child that this process started and hasn't collected keeps its tree: nobody else can have its number.
- `own::members` asks again for the leader of a group that the list doesn't show. A group whose leader's number somebody unknown has isn't taken for the unit's.
- `own::members` returns `Found`: the unit's processes, and the groups of which it isn't known whether they are the unit's. The end of a `Scope` names them in `Summary::not_known` and the log. The clean-up of a test prints them, and its wait doesn't say "gone" while there is one. Before, only a log line said so, and tests have no log.
- The apps work as before. Only a test in Pitcrew had to take the new answer.

### `paddock-proc`: on Windows a program that has ended keeps its number until its run returns

- `run_bounded` and its variants keep the ended program open until they return. While a helper still held its output, Windows could give its number to another program before; the end at the time limit could then have ended that program's children. On macOS and Linux nothing changes.
- A run whose waiting thread is lost is still an error, now with a test.

### `paddock-proc`: on Windows a program of a step that can't be looked at is said

- Who is left of a step on Windows is asked of its job. A program of the job that the system lets nobody look at was left out, as if it had ended. Now the answer names its number and says that it is not known of it. One that has left the job by the second look is not counted.

### `paddock-run`: the record says that it is not known of others too

- The `leftover` line of a step that was ended says how many of its programs surely run. New: `OthersUnknown` is true when it isn't known of others, so the number is "at least". Before, only the person at the screen was told that.

### `paddock-run`: a command rule refuses also when nobody reads the errors

- When whoever read the errors of the front of a tool was gone, its own line ended it with code 101. Now a refusal is code 77 there too, a missing tool 127, and a command that no rule could judge runs.

### `paddock-proc`: no signal to a process group whose number somebody unknown has (macOS and Linux)

- `kill_tree` ends the process group of a program that has ended, as before. New: when a process has that program's number and its start can't be read, it may be a stranger's by now. Its group gets no signal then, and what is left is "not known", with the number in the warning.
- `Supervised::left_behind` answers "not known" in the same case and names nobody of that group: a launcher ends whom it names.
- Nothing changes for a program that runs, for one that has ended and isn't collected yet (its start can still be read on both systems), or when nobody has the number any more.
- It holds for every caller: Debrief, Dyno, Pitcrew, Spotter, `paddock-run`, the developer tool and the test kit. None of them has to change for that. But in Pitcrew and Spotter nobody hears that a group was left alone: Pitcrew doesn't ask `kill_tree` for it, and Spotter hands it to a log that it doesn't have. No signal goes to a stranger there either.

### `paddock-env`: the warning about an unreadable variable no longer ends the program

- `vars` warns of a variable that is not valid Unicode. When nobody reads the errors any more, that ended the program with code 101, also while it saw to a running step.

### `paddock-proc`: who still runs is said together with who could not be looked at

- `Leftover::Programs` has a second part: why it is not known of others, or `None`. Before, one program that surely ran hid all those of whom it is not known. Two reasons why something is not known are both kept.

### `paddock-run`: a fault in the recording never stops a typed command

- On macOS and Linux the front of `cargo`, `npm`, `npx`, `node`, `git`, `playwright` and `ng` now becomes the tool: the same process, so its terminal, its signals, `nohup`, job control and its exit status are as without the front. On Windows it waits for the tool in the same console and leaves a Ctrl-C to it.
- The tool also finds a closed input or output, an ignored closed pipe and the name it was typed by as the caller left them. A search by the words of a command (`pkill -f server.js`) finds the tool alone and no longer the helper beside it. A search by name (`pkill node`) still finds both.
- The record is made beside the tool, by a small process of its own (a thread on Windows): a crash there, a full disk or one that does not answer costs the record and nothing else. A command that is not on record leaves a line in the troubleshooting log.
- `front install` without names no longer puts `git` in the folder: its front costs each call about 7 ms, over the limit of 5. `front install <dir> git` still does.
- A build below a typed command (`npx` that starts `cargo`) waits for room like any other first build.
- Gone: the day log `<runs>/front/<day>.log` (the record says the same), and the front's own watch for stuck tools with `DEVKIT_FRONT_STALL` and `DEVKIT_FRONT_STALL_ACTION`.
- `run` goes on when nobody reads its errors any more (`run … 2>&1 | head`): a line of its own ended it there with code 101.
- After a stop, one look for the programs below the command that failed is said at the end, also when the next look worked.
- The memory a look has read counts for the peak, also when a part of that look could not be read.
- A step whose record stalls or fails once the command runs is no longer ended by it. After the command, all its disks together hold the end for about 20 s at most: the first silent one costs 10 s, each further one 2 s. A CI step that measures what it made can take up to 65 s more. A log on a slow disk that still takes something is waited for, as before. The troubleshooting log and the history had no limit until now, and the record 70 s.
- When output of a stopped run is missing in its log, the screen and the troubleshooting log say that nobody could wait for the disk; on Windows they could say that the disk had taken nothing for 10 s.
- A state folder whose disk does not answer is said on the screen, once at the end.
- One place decides who waits for room (`room::Admission`), for `run` and for CI steps. Whatever it decides is handed on, so what a landing's step or a second step of a job starts does not wait again.
- A run reads only the environment it was given: its session, purpose, parent step and secrets come from there.
- The crate shows only what another crate uses: `cli`, `guard` (but `build_dirs`), `log`, `places`, `quiet`, `running`, `userdb` and the parts of `front` but `coverage` are its own, and its fakes are behind `test-support` (rule 99).

### Command rules for coding agents, in one program (1554; nothing is switched on yet)

- `.agent-commands.toml` holds the rules, 22 of them, for the main session and every subagent alike. What holds is a copy in the common git folder, taken from `origin`'s default branch: a branch cannot change it, and an old worktree has the new rules.
- `run hook pre-tool-use` judges a shell line or a file that is written before it runs, in about 5 ms on a Mac, in the place of seven Python guards that take about 95 ms together. They stay until the user has changed the settings.
- The fronts of `cargo`, `npm`, `npx`, `node`, `playwright`, `ng` and `rustup` refuse an agent's command by the same rules with exit code 77, also when a script starts it. `rustup` has a front now.
- git's own pre-push hook refuses an agent's push that is no fast-forward and the delete of a remote branch or tag, also from a script. If the old commit is not known here it says so and asks for `git fetch`.
- `run rules status` says which rules hold, whether they and the program are those of the default branch, whether the settings call the hook, whether the fronts stand first on `PATH`, and what nobody sees. It ends with 1 when something is not in place.
- Program and rules are installed together or not at all: the new pair is tried first, and the old one holds again when a step fails. One line, the same in every message, repairs a program or rules that are missing or damaged, from any folder.
- `./dev land` renews both after every landing, and a renewal that failed is the last thing it says. `front install` without names renews the fronts that are there; an agent's shell cannot change the usual folder.

### `./dev roadmap`: a push does not wait for a server that says nothing

- A push that moves has no time limit any more, however slow the machine is (it was 30 s). A server that takes the connection and then sends nothing is given up after 60 s. One that does not even answer the TLS greeting holds it for 5 minutes: that is the limit of git's http library, and git has no setting for it.

### `./dev`: build folders that go with their worktree, and typed commands that nobody records

- `./dev land` says when a landing changed `run`. What is installed in `~/.devkit/front` is a copy, and the landing renews it; for another folder it names the command.
- `./dev runs watch` says which typed commands are on record on this machine, which are not (also when a script starts them), how many since yesterday should be and are not, and how many are there without their exit code (every one on Linux before 6.15). Where the front is switched off it says that none is, and why.
- `./dev worktree build-dir <workspace> --windows-lint` prints the folder of the Windows lint (`cargo xwin clippy`), the one the push check uses.
- A build folder that `./dev run -- cargo ...` names by hand gets an owner record when it has none, so it goes with its worktree. Only a folder directly in the dev-targets folder that is new or that cargo made.

### `paddock-run`: a stop gives the programs below the command the command's time

- After a stop, `run` waits for the programs below the command as long as for the command (10 s at most), looks for programs started meanwhile (every 50 ms: one whose parent ends before the next look is not found), and then ends what still runs. Before, a program below was ended as soon as the command was.
- A stop that waits a second says what it waits for and until when, and a stop signal after that ends the wait at once. One that comes before it is taken for the first one, which a parent may pass on as well.
- `paddock_proc::descendants_of_all`: every process below any of several roots, from one look at the process table.

### The disk cleans itself once a day, and never a worktree (roadmap 1116, 1683, 1734, 1735)

- `./dev disk clean` deletes only build output and test leftovers with nothing written for 7 days and nobody using them: our build folders,
  `target` and `node_modules` inside worktrees that are idle for 7 days, and `tt`. It no longer removes a worktree, releases a lock or keeps
  `gen-check` under a size; it lists old worktrees with their size, and `./dev worktree drop <path>` removes one.
- One function deletes, `safe_remove::leftover::remove`, and it asks every question itself right before: ours, old, in use, a repository. An
  answer that cannot be had keeps the folder. Everything goes one way, also at the prune at 85 % (`safe_remove::away`): it is moved to `tt`
  while the clean holds all of cargo's locks, the clean asks once more whether somebody uses it, and deletes it there. A build that starts
  meanwhile waits, and cargo's lock files stay, so two builds never write into the folder at once. A clean that was stopped is finished by a
  later one. The report says for each folder what went, what is left and why, and names the folders without an owner record.
- The first heavy `./dev` step of the day starts it, in place of 7 days or a disk above 70 %, and only main's tool does; the prune at 85 % asks
  that too. A test run, also under `./dev run`, deletes no folder, worktree or local branch outside the temp folder: every such delete in the
  Rust code of `tools/` asks this itself, but for the few that the audit `safe_remove_lint.rs` lists with their reason; the audit refuses
  a new one, and its text names what it does not see. `./dev health` says when the last clean finished. The hidden flag `--gen-check-cap` is gone.
- A push that is checked in a throw-away worktree takes that worktree's build folder in `gen-check` with it (2.5 to 27 GiB a push stayed
  until now), also after a crash. A folder that cannot be judged stays, and the push says why; it never turns the push red.

### `./dev runs why`: where the time of a landing went (ADR 0118, amendment of 2026-12-22, Proposed)

- `./dev runs why <run>` explains one landing from the job times, logs and landing files that exist today: its phases, the chain of jobs that
  set the run's length, with the kind of work in each, how long the last job waited for a slot, what is at stake, and what the test cache and a
  stop at the first red job would have saved. What a log or a file does not hold is `not measured`, never 0.
- `./dev runs why --last <n>` gives the same savings for the last landings, red runs counted, with mean, median and most; `--without <job>`
  leaves jobs out, such as installers that no longer run in a landing. The jobs a stop cuts are put into the round after it and their
  cost is taken off (where the next run was a full one, that round is rebuilt from the red run); a job that a later attempt only lists again counts once.
- `paddock_cli::outcome::Measured`: a number, or the reason why there is none. It has no default and no conversion to a number; a sum with a gap
  is the gap, and a mean leaves the gaps out and says how many it covers.

### The record of the programs a CI step runs: its contract (ADR 0118, amendment of 2026-12-22; ADR 0131, both Proposed)

- `paddock_throttle::programs`: the types of a step's record (`<folder>/<TraceId>/programs-<SpanId>.clef`, one file for each launcher) and of the
  facts file, and a strict reader of a run. Another format version, an unknown key or a missing one is refused by name; a step with a missing
  line, or a program without its start or end, is not whole.
- `paddock_throttle::launch`: runs a command with its own output, exit code and signals, looks once a second at every program below it and writes
  the step's record from a thread of its own. A helper of a good step goes on and is named; after a failure or a cancel everything is ended.
  Whatever goes wrong with the record, the step runs. `./dev ci step --name <n> --kind <k> -- <command>` and each line of `./dev ci run` use it;
  they record only with `DEVKIT_RECORD=1`. `job-record` uploads the record with the job's result.
- `paddock_proc::Supervised`: `looker` (the whole tree with its processor time and memory), `peek`, `left_behind` and `let_go`.
- `docs/runs.toml` with its one reader `run_settings.rs`: what is recorded, the limits after which a silent or spinning program counts as hung
  (30 minutes for a step, 15 for a test, 15 minutes of processor time for a spin), and what each program is for.

### `paddock-dev`: no quiet window for landings

- A landing, rule 54 and the dispatch they send no longer wait for the nightly's window (decision 926 of 2026-12-23, replacing decisions 305 and 390): `paddock.landQuietWindow` is no longer read, `releaseProof.expectedMinutes` is removed, and the stop kind `held` and the step `quiet-window` are gone.

### `@decryp7/paddock-ui`: the live feed and the assistant retry a failed read (ADR 0058, rollout step 3)

- `withLiveFeed`: a failed listen or snapshot is tried again on its own (after 2 s, 4 s and 8 s, then every 15 s) while the error and its Retry
  stay up. A pushed snapshot ends the error. Frames that arrive while in error start at most one read per 10 s instead of one per frame.
  `disconnectLive()` also stops a load or a retry, and drops a frame that arrives while its listen still runs; a pending load or an error then
  becomes `idle`. `resyncLive()` after a failed listen listens
  again.
- `AssistantStore`: a failed first load is tried again the same way, and at the next engine event. Questions, stops, approvals and deletes are
  never repeated. A retry never replaces a conversation list that was refreshed after it began, and an event after the store is destroyed is
  ignored.
- `Reads` (from `/shell/store`) has `stop()`, for a store whose source the user disconnects.

### The nightly tests no demo app (decision 907 of 2026-12-22)

- `nightly_demos = false` in `docs/ci-active-apps.toml`: the nightly plans the foundation and the active apps only. The demos run in
  `weekly-apps.yml` and in a landing that reaches them.

### `paddock-dev`: `ci fix-items --weekly`, and a week in which nothing ran is not measured (decision 892 of 2026-12-22)

- `./dev ci fix-items --weekly` finds this week's scheduled runs of `weekly-apps.yml` and `debrief.yml` itself and files one fix item per red
  job; a run that gave way to a landing, or a schedule that did not start, is "not measured" (exit 6). `--nightly --run <id>` says the same of
  the run it names and takes a scheduled `debrief.yml` run.
- What such a run tested is read from the scope its plan jobs recorded and the jobs that scope expects (`ci_runs/tested.rs`), no longer from a list
  of job names to leave out: a night that gave way (run 10165) reads as not measured and never clears the red night before it, and a weekly
  run names each app it called and did not test.
- Every text that says which run tests an inactive app reads it from the app's contract (`active_apps::tested_by`).
- `docs/ci-active-apps.toml` takes the key `nightly_demos` (decision 907 of 2026-12-22): `false` takes the demos out of the nightly, missing or
  `true` keeps them in it. The demos, the apps that declare installers, run in `weekly-apps.yml` and in a landing that reaches them; the
  green-main guard reads the same setting at the run's commit.
- The weekly calls of `ci.yml` no longer share one concurrency group.
- `weekly-apps.yml` starts on Sunday at 20:30 (UTC+8).

### Publishing: no build or install beside the credentials
- `./dev packages publish --publish` builds nothing: it uploads the npm packages that `publish.yml`'s gates job packed (the dry run's new
  `--pack`), refuses one with another name, version or npm setting (`publishConfig`), and uploads crates without cargo's verify build, which the gates job runs instead.
- `./dev` refuses to compile itself beside a secret that can publish (the list is in `dev`); `publish.yml` builds it in a step without one.
- `write_jobs.rs` judges every job that names a write permission or a secret that can publish. Secrets, commands and actions it does not know count as a problem.
- A tag is refused while its release, or a workflow it calls, unpacks artifacts with an action. Today that is every app's, the demos' and throttle's.
- A dry run warns when a crate changed under a version that is already published; on a tag this stops the release.
- 17 shared crates name the features of `log` they use (`kv`, `std`), so they compile from their packages; `./dev ci run crates packaged` builds them all that way.
- `paddock-ipc`'s `test-support` and `paddock-dialogs`' `probe` switch on the features of other crates they use, so every crate compiles from its package with all features.
- `./dev packages publish --versions` checks that no crate changed under a published version; the tag workflow runs it before it makes a `v*` tag. It and `--pack` stop when a registry gives no answer.
- A tag is refused when its release restores the shared cache in a job that can publish, or uses an action whose program the check cannot read.
- A local run of the packaged phase has a cargo home of its own, which goes with it; it left unpacked crates in the user's.

### `paddock-dev`: a stuck compile-cache server no longer hangs a build (decision 815 of 2026-12-20)
- Preparation sends one tiny real compile through the local sccache server with a 20 s limit, in the server's own environment; with no
  answer the build runs without the cache, one warning names `./dev sccache restart`, and the shim bypasses the cache for 10 minutes
  (once-a-window line on stderr; the file is named by the port; a file dated in the future counts as none; the next tool start does not
  wait again). `PADDOCK_SCCACHE=off` now bypasses the cache in the shim too, and a restart or a fresh start clears the bypass. A test compile that
  waits behind a queue is not a stuck server: when it gets no answer, two statistics answers are compared and finished work (hits, misses,
  writes) that moved gives a `probe-busy` event and an uncached build for that one build only. This tool never stops or restarts a
  server in this change (the restart of a proven-stuck server follows in its own change); probe failures, busy answers and bypasses are
  events in `sccache-run/events.jsonl`. A shell that loaded `sccache env` keeps its cache for gates.

### `paddock-dev`, CI image: sccache 0.22.0 (decision 826 of 2026-12-20)
- The pinned sccache is 0.22.0 on every OS (setup-rust, `./dev ci setup-rust`, the local tool, the CI image's Dockerfile and README). The
  server of 0.20.1 loses one job slot for good each time a client is killed while its compiler holds an extra one (14 of 14 free became 5
  in the test); 0.22.0 keeps 14 (#3047, in 0.21.0). It also asks the store about half as often per cache-missing compile (#3122) and hit
  more across checkouts in a two-checkout build (95.2% against 86.7%). The 7-day wait of ER-26 is waived for this one version.
  A running server of 0.20.1 stays until `./dev sccache restart` (the tool never replaces it by itself); entries written by either
  version are read by the other. The CI image keeps 0.20.1 until it is rebuilt (`ci-image/VERSION` is not bumped here): jobs download the
  pinned 0.22.0 into the tool cache meanwhile.
  The setup format is now 3: an older tool with the format check refuses to restart a server this tool started, and a tool that finds a
  server of another release than its pin says so once, naming both releases and `./dev sccache restart`. Known limit: the crate-level
  `env!("OUT_DIR")` used as a value gives checkout 2 the path of checkout 1 (docs/benchmarks.md); none of our code does that.

### `paddock-testkit`: a copied git fixture holds the repository's files only
- `git_fixture::copy_tree` leaves out the template's `.ready` marker, which `git add -A` in a test committed. An evicted template is renamed
  away before it is deleted, so a process that dies meanwhile leaves no half of it under its name. A template the system refuses to rename
  into place fails with that reason; before, the test got a folder that was not there.
  A file where the template belongs is refused on every system; Windows replaced it. A change of the settings the kit writes into each
  repository (`LF_CONFIG`) makes a new template.

### `paddock-proc`: a detached child sees only the variables its caller names
- `spawn_detached` and `spawn_detached_clearing_handles` take a `DetachedEnv`: `Only(names)` clears the environment and gives back those names,
  the restricting variables and the marks by which a test or a scope ends what it started; `Session(reason)` gives everything but
  the variables that name themselves a credential (`paddock_env::secret_names`), for a program of the user's own session. There is no default (breaking, before v1). Clippy forbids `process_group` and `creation_flags` outside it in the shared crates and the tools.
  Before this, CI's slot holder and the guard in front of the compile cache kept the download token, the runner's token and the
  store's keys in their environment until the job ended.

### `paddock-ipc`: a connection this side closes is logged and reported as closed by this side
- `Peer::close` and every other close this side decides record their reason before the outgoing queue shuts. Before, the reader could see the
  end first and record "the other side closed" (`code=closed` in the end line, and the error every pending call got); a send in that moment
  got "the connection is gone" and now gets the reason.

### `@decryp7/paddock-ui/testing`: `installTestKit()` also checks that animation frames still come after each spec file
- `installTestKit()` now installs `installFrameCheck()` (also exported, with `windowHasFrames`, `noFramesMessage`, `FrameSource`, `FrameCheckEnvironment`): after each spec
  file it asks for one real `requestAnimationFrame` and fails the first file after which none comes (a timer global stubbed under fake timers and unstubbed after
  `vi.useRealTimers()`, a frame requested while only `setInterval` is faked, `window.close()` on the shared window). The kit unstubs globals before it puts real timers
  back. Debrief, Dyno, Pitwall, Pitcrew and Spotter now call `installTestKit()` (their other setup is unchanged). It found `dialog-fit-fonts.spec.ts`, which left a
  dead frame function for `throttle.spec.ts` (nightly 11095).

### `./dev ci run-test`: one browser test N times
- `--app <app> --spec <file:line> --project <browser> --repeat <1..200>` (Linux) repeats one Playwright test of an app on a pushed branch with the
  app's own end-to-end commands, no retry and one worker, and reports passed, failed and not run. A failed repeat is red; fewer repeats
  than asked, no test or a browser that does not start is never a pass. In `@decryp7/paddock-e2e`, `resultsReporters()` adds the
  reporter that counts the repeats when `PW_REPEATS` is set.

### `@decryp7/paddock-e2e`: a failed test's page and browser errors are in the job log
- A failed attempt, a first try that passes on its retry included, prints its page snapshot, console errors, page errors and failed
  requests, bounded and saying when it was cut, without address queries or the values of text fields. `resultsReporters()` now returns the failure context reporter on every run (before: nothing
  outside CI) and `paddockConfig` adds it; `pinnedClockTest` collects the browser log. No app changes (nightlies 11064 and 11079 failed with
  nothing in the log that showed the page).

### `paddock-chromium`: a browser closed right after a download quits by itself
- `Page::navigate` on an address that turns into a download returns its error only once the browser reported the denied download ended (within
  the load's timeout, and at once when the tab or the connection goes). When the browser reported any download,
  `Chromium::close_gracefully` cancels what is still downloading, all together, closes the tabs and cancels what began meanwhile, before it
  sends `Browser.close` (a kept profile's open tabs may then not be offered for restoring). Chrome on macOS held a quit during a download on a modal alert nobody answers (CI
  run 11032). New on `Connection`: `downloads_in_progress`, `wait_downloads_ended` and `end_downloads`.
- The whole close now fits in the one `grace` its caller gives: the downloads get at most half, and the answer to `Browser.close` and the exit
  share the rest (before, the answer's up to 2 s came on top). Known gap on macOS: a browser's very first download, begun between the look
  and `Browser.close`, and, rarely (3 of 980 closes, cause open), a page that started many downloads can still hold the quit; the tree is
  then ended when the grace is over.
- The real-browser tests record "not measured" when no test browser is set, instead of passing (rule 109).

### `paddock-chromium`: commands are waited for while the browser makes progress (user decision 763)
- A command after the start (a page's commands, `Target.getTargets`, `Target.getTargetInfo`, a script, a snapshot) is no longer ended by a
  fixed 10 s (`page.rs` CALL) or 5/10 s (`LATER_LIST`, `LATER_CALL`) deadline: `Connection::call_watched` waits while the browser makes
  progress (an answer, any DevTools message, CPU time or I/O of its process tree) and ends with the new `Error::Stalled` after
  `paddock_proc::STALL` without progress, or `SPIN` of CPU alone, on the browser's clock (`paddock_proc::hang`, decision 699). Waits a
  caller bounds itself (navigation, readiness looks) keep their bound. Breaking (before v1): `LATER_LIST` and `LATER_CALL` are gone; match
  `Error::Stalled`. Each wait logs its start and end (command id, method, outcome, time, messages), a note while it is long, and what
  moved before a stall.

### One command lands a green branch, and a queue of them (user decisions 758 and 759)
- `./dev land <branch>... [--max <dur>] [--dry-run]` does what integrators did by hand, as one function over ports (`tools/paddock-dev/src/land`):
  fetch; merge main into a branch that lacks it in a landing worktree of its own, the merge check, the push check with MAIN's tool binary, a
  fast-forward push of the branch; reuse the exact head's green landing verdict, wait on a run still going, or dispatch one full `ci.yml` run;
  one rerun of a red that is only infrastructure faults; rule 54 once, its gates decided first from what the counting run tested; `landing-held`;
  a fast-forward push of main confirmed with `ls-remote`; the counting run's fix items; the landed worktrees dropped; the leftover remote refs
  listed, never deleted. Several branches land in order, each merging the newest main; the first that does not land stops the queue. Every step
  writes start and end CLEF events (one id, UTC) beside its own log under `<git common dir>/paddock-pre-push/land/<run id>/`.
- `./dev land` follow-up (decisions 766 a and 772 b): the steps that read the merged tree's own registers (the push check's `gates-register`
  and `goldens` rows, through the new `check --pre-push --tree-tool <bin>`; rule 54's plan and run; `landing-held`) run with the merged
  tree's own tool (its `./dev --print-binary`), the rest with main's, and each step's end event names its tools and hashes; a conflict with
  main skips only that branch (exit 4) and the queue goes on; no branch starts inside the quiet window (`git config paddock.landQuietWindow`,
  UTC, default `20:15-22:30`); no failed-only round when only a merge of main changed the head; `ci rule54 --train origin/<b>` fetches the
  branch before reading its tip.
- After a red full run on any branch, the next full dispatch waits for a green failed-only round (the failed-first guard, no longer trains only);
  `./dev land` runs that round itself before the full run, and `./dev ci dispatch --trial` makes the next trial after a red trial its
  failed-only round. `ci fix-items --run <id>` judges a landing on its counting run alone.

### One wait value in tests (user decision 711)
- `HANG_GUARD` is defined once, in `paddock_env::hang_guard` (`paddock_testkit::HANG_GUARD` re-exports it), and is 300 s, set from the
  slowest recorded wait (docs/benchmarks.md, "The one wait value"). Every wait in the tests of crates/ and tools/ uses it: the local
  `Duration`s given to `recv_timeout`, condvar waits, polls, `*_within` helpers and socket timeouts, and the local timeout constants, are gone.
- C71 refuses a new one with no baseline ("one wait value"): a `Duration` literal given to a test wait, a local `const X: Duration` given to
  one or named as a bound. apps/ joins after its sweep.

### `paddock-secrets`: one link rule on every OS
- Windows: a secret file with a second name (hard link) is now refused, as on Unix (hardening). A secret replaced after it was
  opened is read on every OS (its handle holds the whole earlier value).

### Time limits are hang detectors only (user decisions 693, 699, 707; runs 10407, 10759, 10762)
- Every test of every workspace has one guard, the same for all: nextest reports it SLOW at 60 s and stops it at 15 minutes
  (`[profile.default]`, inherited by every profile). The ci profiles' 300 s, the per-test and per-class overrides (build, graph, tree, the real
  browsers, the DuckDB suites, the Dyno agent's start, the deep model run) are gone; C114 refuses a number of a test's or profile's own.
- `paddock_proc::tree_progress`: the CPU time and the bytes read and written of a whole process tree (Linux `rchar + wchar`, macOS
  `proc_pid_rusage` disk bytes, Windows `GetProcessIoCounters`). The one hang detector, `HangWatch`, moved from paddock-throttle to
  `paddock_proc::hang` and reads it: output, CPU or I/O is progress, memory is not; with `spinning`, CPU alone for the limit is a spin.
  `throttle --stall` uses it.
- `paddock_proc::run_bounded` takes `Limits::hang_guarded()` for an outside program: no wall clock, ended after 5 minutes with nothing moving
  in its tree or 15 minutes of CPU with no output and no I/O. The release-isolation probes (`npm config get`, git) use it: their 10 s and 60 s
  clocks failed healthy probes on a busy Windows runner (4.8, 19.4 and 52.6 s).

### The job's test reports are read again (user decisions 398, 634, 677, 688; run 10753)
- Every job makes its start marker `$RUNNER_TEMP/.job-start` in `ci build-jobs` (and its shell twin), and `ci test-results write` reads it through
  `--since-job-start`: nextest's JUnit and vitest's JSON of a job were thrown away on every OS because only `job-tmpdir` made a marker. A job whose
  every report is left out prints a `::warning::`. `@decryp7/paddock-e2e`: `resultsReporters()` writes Playwright's JSON below `RUNNER_TEMP`
  (was `PADDOCK_JOB_TEMP`, set in no Linux job), and the writer reads the same folder (`--runner-reports`).
- The job's own sccache server listens on a unix socket in its job folder (`SCCACHE_SERVER_UDS`; Windows keeps the slot's port); `./dev start-check`
  asks the machine before a job (own network, results service). The machine's shared sccache server has one owner (user decision 723): gates, checks and every other command only use it and start it when it is absent, and a mismatch is one warning; `./dev sccache restart` is the only code that stops it, after it waits until nothing compiles.

### No limits about a machine in our tooling (user decisions 605 to 607, 612, 613, 624, 625, 648, 652)
- No job, thread or worker number is set by our tooling in any environment, local or CI: `CARGO_BUILD_JOBS`, `NEXTEST_TEST_THREADS`,
  `RUST_TEST_THREADS` and the Vitest and Playwright worker variables are left to each tool's own default, the operating system shares
  the machine, and the runner's own capacity is the only number of jobs. A variable the caller sets still reaches the command.
- Gone: `docs/ci-fleet.toml`, `./dev ci fleet`, the arithmetic of `./dev ci build-jobs` and `conformance/ci/build-jobs.sh` (they log the
  load and the memory available at the start of the job now; `sccache-stats` logs the same two and the job's own memory peak at the end, on every OS through throttle's reader), the runner variables
  `PADDOCK_CI_JOBS_PER_HOST`, `PADDOCK_CI_RESERVED_*`, `PADDOCK_CI_RUSTC_MB`, `PADDOCK_CI_BUILD_JOBS`, `PADDOCK_CI_TEST_THREADS`,
  `PADDOCK_CI_TEST_WORKERS`, `PADDOCK_CI_CORES`, `PADDOCK_CI_RAM_MB`, `PADDOCK_E2E_WORKERS` and `PADDOCK_HEAVY_AT_ONCE`, `gate::fixed_threads` and
  `step_threads` of throttle, `e2eWorkers` of `@decryp7/paddock-e2e`, the `test-threads` lines of every nextest profile, `CARGO_BUILD_JOBS=2`
  of the gate rows, the generators and the throttle build, the push gate's number of rows at once, and the `max-parallel: 2` of the fuzz and
  mutation workflows, `CONFORMANCE_TEST_CONCURRENCY`, the parse workers of 4 and the disk jobs' clamp of 4. The nextest `ci` hang detector of every workspace is 300 s (60 s x 5) with its measured cause beside it (runs 9530 and 9532). To go back: revert this change.

### C190 blocks; Dyno's by-hand measurements are probes (ER-41, decisions 446, 476 and 495)
- C190 (a program is placed with `paddock_env::program_file::place`, never a bare `hard_link`) is a gate; the live tree has no finding.
- Ten Dyno 1.1.1 `[[ignored]]` entries are gone. The thirteen by-hand benchmarks and measurements they listed are rows of `./dev probe list` (`dyno-bench-*`), run with `./dev probe run <name>` in release mode, and the three systemd unit checks of `bench_units.rs` stay in the `linux-units` job.

### C172 and C189 block (ER-41; rules 101 and decision 270)
- C172 (local gate code starts no VM or container) is a gate. Its four findings were name comparisons, not starts (`is_container_command`, the throttle `mask_args` tool match, the disk cleaner's protected-name list); each now carries its `conformance: no-local-vm` reason. C189 (an app test that reads outside its app declares it in `textAudits`) is a gate; it had no finding. C192 stays report-only (268 live-tree findings; user to decide).

### Pitcrew: the Windows service checks the caller of every request (user decision 445; rule 77, ER-38)
- pitcrew-v1.0.1's LocalSystem service authorised by its pipe ACL alone, which admitted every interactive user. Now every request passes
  `caller::authorise`; the supervisor accepts only the `AuthorisedRequest` that function builds (decision 433, fail closed by type). A request that
  changes what runs (`Request::requires_admin`) needs an elevated administrator read from the pipe client's token; any other change needs an
  identified caller; a refusal is `PermissionDenied`, logged with the account and the request's name. Until the app asks for elevation itself,
  changing runners on Windows needs Pitcrew started as administrator.
- The pipe's ACL gives interactive users `0x12019b` (no `FILE_CREATE_PIPE_INSTANCE`); the app opens the pipe with the same mask at identification
  level (`pitcrew_core::service_paths::open_pipe_options`). `paddock-ipc`: `identity::group_is_elevated` (the Administrators group must be enabled,
  not only not deny-only) and `endpoint::raw_peer_of_pipe` (Windows) for a service that serves its own pipe.

### Every e2e leg serves the production build; `./dev ci trace` fetches a failed try's trace (user decision 389)
- `@decryp7/paddock-e2e`: `ngServeArgs()` gives `--configuration production --no-hmr --no-live-reload` on every run, Chromium too (decision 366 did it
  for WebKit only); `WEBKIT_SERVE_ARGS` is now `SERVE_ARGS`, `isWebkitRun` is gone. Pitcrew's e2e config joins Dyno, Spotter and the ui reference apps
  (Debrief and Pitwall already build and serve static files). No module is compiled on the first request any more.
- New `./dev ci trace <run> <test> --out <folder>`: downloads the run's results artifacts (`<app>-<leg>-results-<n>`, `e2e-webkit-results`; read-only,
  the token is never printed) and writes the trace and error context of the failed tries of the test whose title it names, with the
  `npx playwright show-trace` line. An expired artifact, a run with no results artifact and a title no folder matches are said (exit 6).

### C175 blocks (decision 373)
- C175 (a `PADDOCK_` variable is named by its declaration in paddock-ci-config, never by a string literal in tools/paddock-dev) is a gate. The 187 literal names were migrated to `declared::PADDOCK_*.name` in five branches; `set_in_child` names a declared variable for a child process; `input_hash` takes the embedded hash from a file `build.rs` writes to OUT_DIR (`option_env!` takes only a literal). First green run: ci.yml trial run 10157 on trial/chore/c175-blocking (2026-12-12).

### C188 blocks (rule 109)
- C188 (a test that prints `NOT MEASURED` goes through `paddock_testkit::not_measured`) is a gate. Its one finding, the Debrief store-worker helper (`built_store_worker`), now records through `paddock_testkit::not_measured::record`. First green run: ci.yml trial run 10163 on trial/chore/c188-blocking (2026-12-12).

### CI: Dyno's screenshots check is red when its harness broke (user decision 288, 2026-12-06; rule 113)
- New `./dev ci playwright-exit --code <n> --report <json> --finding-project <p> --name <step>` reads Playwright's JSON report: a failed test of `screenshots-check` is a warning and exit 0; a failed regeneration, a global error, a missing report or an unexplained exit code is exit 7; no check test run is exit 6. dyno-screenshots.yml drops its job-level `continue-on-error`.

### CI: C100 reads the exit-translation tools from `.gitea/exit-tools.toml` (user decision 352, ER-21; rule 113)
- `cmd || code=$?` followed by `./dev ci <tool> --code "$code"` is a gate when the tool is declared in `.gitea/exit-tools.toml` (read with the toml parser, `gates::shell::ExitTools`); an undeclared tool in the same shape, or no register, still reads as report-only ("cannot fail the job"). A test holds the register to the real command line (`the_exit_tools_register_names_real_commands`) and a real-tree test reads Debrief's "Memory budget" step as gated.

### C187 blocks (rule 105)
- C187 (a delete beside a bare-pid judgement, a lock file made by `create_new(true)`) is a gate: the four Debrief findings are fixed, its first green run is ci.yml trial run 9973, and its `[[report_only]]` entry is gone.

### paddock-setup test seam S2: a test user plays Administrators; the 26 Windows tests run unelevated (user decision 313, 2026-12-07)
- With the `test-seams` feature (off in every shipped build) and `PADDOCK_SETUP_TEST_ACCOUNT=1`, the invoking user plays Administrators: protected objects are made for that user, the owner and ACE
  SIDs read back show it as Administrators, and the protection rule reads through `SeamedTrust`, which anchors trust at the seeded Program Files. The rule itself is unchanged; shipped output is
  byte-identical (`principals::Mapping::Shipped`, tested against the literal strings). The 32-bit registry view of a mapped HKLM is empty under S1. All 26 tests of `tests/vm/windows.rs` now run on the
  unelevated Windows runner (run 9899), each proving the seam on first use. G1 to G9 are not proved (docs/plans/setup-vm-tests-unelevated.md): the job prints which are not measured and a step
  after the tests reports the tests that recorded `not measured` (G4, G5, G8) as a warning; G5 is named "stop-all (any session): not measured without SeDebugPrivilege" (the whole of stop-all is unmeasured, not only the cross-session part); any other not-measured record fails the job.

### paddock-setup test seam S1: the machine registry root (user decision 313, 2026-12-07)
- New cargo feature `test-seams` of paddock-setup, off in every shipped build. With it and `PADDOCK_SETUP_TEST_HKLM` (a key below `HKCU\Software\PaddockSetupTest\`),
  the program maps its own `HKEY_LOCAL_MACHINE` to that key (`RegOverridePredefKey`, this process only, no privilege), so the Windows tests can seed "Program Files" and the
  Run values without an administrator. `self-test` prints `seams=present|absent`; the release gate requires `seams=absent` (and refuses a program that says nothing).
  The Windows test `check_dir_refuses_a_nested_folder_and_a_junction_in_program_files` now runs unelevated through it.

### paddock-setup's Windows tests run on the Windows runner (user decisions 301 and 308, 2026-12-07)
- The 26 tests of `crates/paddock-setup/tests/vm/windows.rs`, the only tests of the elevated updater's refusals (hard link, junction, wrong key,
  wrong product, downgrade, hostile folders), had run nowhere since the local VM harness was removed (6c03e7eb5, 2026-11-24). `setup-windows-tests.yml`
  runs them on the Windows runner, unelevated, with the test seams S1 and S2 (G1 to G9 not measured; docs/plans/setup-vm-tests-unelevated.md), in the nightly and on a Dyno or Pitwall release tag (the tag's release waits for them).
  `./dev ci setup-windows-tests` checks the machine (a Gitea Actions job; otherwise `not measured`, exit 6, never a pass; no administrator is asked for), builds
  the three test programs and the fake installer, signs the update with a throw-away key (the `sign_update` example of paddock-setup: Ed25519 from `ring`, a dev-dependency already locked through rustls, and a written-out BLAKE2b, tested against `verify_file`; no new crate) and removes everything the tests made (`PaddockSetupTest...`
  folders, Run values, the Uninstall key, programs inside those folders) before the run and in an `if: always()` step after it.
- One test is deleted: `stop_all_without_the_stopper_says_so_and_fails_cleanly` needed a build without `paddock_proc::installed`, which the tree always has,
  so no build of it can exist; the `cfg(not(has_proc_installed))` branch is dead code (a follow-up removes it). `self_test_names_the_baked_values` now expects `stop_all=present`.
- `./dev gates check`: a module file of a test folder (`tests/vm/windows.rs`) is selected by `--test vm`, the target Cargo makes of its folder. The register entry for the file is removed.

### CI: a test cache that cannot be held is a typed "not held" outcome, not `continue-on-error` (user decision 287, 2026-12-06; ER-33)
- The five test-cache steps of ci.yml drop `continue-on-error`. `./dev ci test-cache selfcheck`, `plan` and `record` end exit 0 with one `::warning::test-cache not held (<phase>): <cause>` line and `held=false` in `$GITHUB_OUTPUT` when they cannot do their work (the store does not answer, its self-check fails, the plan or a record cannot be read or written); the tests ran, so it never blocks. A step `Test cache not held (...)` runs on it, and the verdict reader lists each such job as a `::notice::` without changing the grade. **Changed for a developer's shell too:** these three actions now exit 0 with the warning where they exited 1, 5 or 6.

### CI: Debrief's Memory budget step is red when nextest broke (user decision 288, 2026-12-06; rule 113)
- New `./dev ci nextest-exit --code <n> --name <step>`: nextest exit 100 (a test failed) is a warning and exit 0, 4 (no test ran) is exit 6, any other code (build or set-up broke) is exit 7. debrief.yml's "Memory budget" drops `continue-on-error` and hands nextest's exit code to it.

### CI: the escape monitor is removed (user decisions 549 and 567, 2026-12-17)
- `escape-monitor.yml`, `./dev plan --escapes`, the escape register and the judgement and bisect behind them are deleted: the monitor never found an escape and failed four times on its own faults. The plan record stays: the plan job still saves it as the run's `plan-record` artifact, and the verdict reader reads the plan's scope line from it when the job's log is lost.

### CI: Dyno's `linux-units` job skips itself without a systemd manager (user decisions 293 and 288, 2026-12-07)
- New `./dev ci dyno-linux-units --probe` (`manager=true|false` to `$GITHUB_OUTPUT`); the plan job of dyno-release.yml runs it and `linux-units` runs only when it says `true`, so with none the job is skipped (it was a notice with exit 0). With a manager the tool ends 0 for failing tests (a `::warning::`) and 7 when cargo cannot run; a run by hand with no manager is exit 6. The job drops `continue-on-error`.

### Rule 54 for a member plans only the member's own change (user decision 296, 2026-12-07)
- The member check planned `origin/main..<own tip>`, so a member built on a train (or that merged one) inherited every train member's reach: a tools-only member
  on train bb was refused as reaching every app. It now plans from the most advanced merge base of its own tip with `origin/main` and the train it joins
  (`member::plan_base`), so commits the train already holds do not count. A shared-crate change of the member's own is still required, and the rule for merges of
  main is unchanged.

### Rule 54 for a member branch (user decision 281, 2026-12-06)
- `./dev ci rule54 --member <branch>` (an alias of `--train`: any pushed branch) names its throwaway `throwaway/rule54-member-<branch>-<short sha>` and keys
  its record by the branch's head sha. `./dev merge check --gates` and `./dev merge sync-member` refuse a member whose plan (`dev plan origin/main <own tip>`:
  the `crates` flag and the `apps` it names, never a crate-name list) reaches an app with a release workflow through a shared crate, or an inactive app, unless
  a green or accepted rule 54 record exists for its head; a head whose only differences are merges of main (or of the train it joins) counts, the rule the
  trials use. The refusal prints the exact command; `--no-rule54 "<reason>"` skips it and logs the reason, like `--no-trial`. The train's own rule 54 is unchanged.
  Cause: the paddock-proc start-time fix broke the release gate of an inactive app (Pitwall run 9765, Pitcrew run 9811) that its trial never ran, and was pulled from
  trains az and ba.

### `./dev ci rule54`: rule 54 in one command (user decision 271, 2026-12-05)
- `./dev ci rule54 --train <ref> [--apps a,b | --all] [--no-gates] [--max <dur>] [--dry-run] [--json]` replaces the hand steps of rule 54
  (a throwaway branch of the train tip with every app active, `<app>-release.yml` dispatched with gates on and the bundle built, Pitcrew
  last, the runs waited on and read). The apps come from the planner (`./dev plan origin/main <train tip>`) unless `--apps` names them;
  the throwaway `throwaway/rule54-<train>-<short sha>` is made and pushed in the tool's own clone (hooks off, as a trial ref is) with the
  reached apps active and `by = "user"` untouched; each release workflow is dispatched through the shared held dispatch (runner-busy
  guard, dispatch token, run id held), one at a time, in the order of `docs/ci-rule54.toml` (`last`); a run whose failed jobs all show the
  artifact upload timing out (CreateArtifact, an upload step) is rerun once with `rerun-failed-jobs`, never more.
- One line per app: `green`, `red: <job>: <first error>`, `accepted: <reason>` (a red listed in `docs/ci-rule54.toml` with its user decision
  and review date; starts with decision 226, Pitcrew's Windows act-gate), `not measured: <why>` or `skipped:` (no `<app>-release.yml`).
  A green run with no passed bundle job is not green. Exit 5 on a red, 6 on a not-measured. The throwaway ref is listed, never deleted.
- The release workflow of an app is read from its contract: `workflow` in `apps/<app>/paddock.ci.json` (Debrief: `debrief.yml`, dispatched with
  `bundles=true`) else `<app>-release.yml`; the inputs it takes (`gates`, `bundles`) come from the job model. A red is accepted only by test: the
  register entry (decision 226) names the binary (`endings`) and test prefix (`the_act_gate_sees_`), and the job must have exactly that one failing test.
- No dispatch starts from 04:30 to 06:30 local (`QUIET_WINDOW`). The result is recorded per train tip in the state folder; `./dev ci landing-held`
  refuses while rule 54 is red and holds (exit 6) while it is missing, unfinished or not covering a reached app, for a train that reaches an app with a release workflow.
- A tool, not a check: no report-only phase. The register's growth is read by hand in review until a check reads it (ER-46).

### `paddock-env`: `file_time::set_modified`, a folder's or file's modification time on every OS (ER-21, ER-22)
- New `paddock_env::file_time::set_modified(path, time) -> io::Result<()>`. On Windows a plain `File::open` cannot open a folder
  (`CreateFileW` needs `FILE_FLAG_BACKUP_SEMANTICS`) nor set a time (`FILE_WRITE_ATTRIBUTES`), so it opens for attribute writes with that
  flag; elsewhere it is a plain open. The error is returned for the caller to report. `paddock_testkit::file_time::set_folder_time`
  delegates to it, and `paddock-dev`'s tool cache, dev-tool store and CI job isolation, Debrief's `app_dirs::set_folder_mtime`, Dyno's
  helper-sweep test and Pitcrew's cache test use it. Before it, the tool cache's and the store's "used now" marks were silently lost on
  Windows (the error was discarded). The report-only audit `folder_time_lint` now reads `tools/`, `crates/` and `apps/`, production and
  test code, and follows a handle kept in a variable.

### CHANGELOG.md merges with a strict append driver (user decision 258, 2026-12-04)
- `/CHANGELOG.md merge=append`: `./dev merge append-driver %O %A %B %P` runs `git merge-file` and resolves only a conflict hunk whose base side
  is empty (both sides only added lines, kept ours then theirs, with a blank line before an entry heading). The same entry edited, a changed
  heading or a delete beside an append stays a conflict. The per-file rules are one table (`append_driver::RULES`); `./dev hooks install` sets
  `merge.append.driver` next to `merge.lessons.driver` and the trial's `merge-tree` names it too. `docs/lessons.md` and `docs/benchmarks.md`
  keep the union driver.

### throttle: a ticket, marker or drain marker names its writer by OS start (rule 53, rule 105 (3); ER-21, ER-51)
- A queue ticket, a high marker and a drain marker store the writer's OS start time (microseconds, from the process table) in line 2
  (was a formatted UTC text); `mark` stores the start of the pid it announces. `paddock_throttle::procs::is_gone(procs, pid, recorded)`
  replaces `pid_alive(procs, pid, record_epoch)`: a record is removed when its pid is gone or the pid now has another OS start
  (`paddock_proc::StartTime::is_near`), never by comparing a start with the record's wall-clock epoch. A clock step used to remove a
  live waiter's priority, queue place or drain; a pid handed on to another process still loses its record. A live pid whose start is
  unreadable, and a record with no start or in the older text form, keep while the pid lives. `evidence` takes the recorded start;
  `START_SLACK_SECS` is gone; `record::RecordedStart` is new.

### CI: `service-smoke.yml` and the Tart VM harness deleted (user decision 207, 2026-12-02)
- The disabled workflow and the scripts only it ran are gone: `tools/macos-vm-smoke.sh`, `scripts/demo/check-agent-version.sh`, `scripts/shell-demo/` (the service and desktop smokes and the
  Linux arm64 build) and their tests; their entries leave `conformance/c186-allow.json`, `tooling-files.json` and `baselines/C115.json`.

### `paddock-jobs`: `SingleFlight`, the single-flight guard of a background loop (user decision 240, 2026-12-03; Dyno ADR 0034, decision 3)
- New `paddock_jobs::SingleFlight<P, S>` and `Answer`: one lock holds the start of a loop, a request that meets a running loop (kept, newest
  payload `P` wins) and the decision to end or to run once more, so a request cannot arrive between the loop's last look and its end.
  `ask` starts or remembers; `ask_with(request, rule)` takes a pure rule over the state `S` and `running` (a rule that refuses comes before the
  one that remembers, in one hold: ADR 0135); `end` / `end_with` decide the end; `abandon` frees the guard when the loop's thread did
  not start. Tests: every order of requests and pass boundaries, with the two-step end as a positive control.

### `paddock-proc` (Windows): a process that ended while a handle to it is open is `Gone` (ER-21; nightly 9578, CI run 11747)
- The process table is a snapshot: Windows keeps an ended process listed, and openable, while any handle to it is open (Microsoft Learn,
  "Terminating a process"), and the snapshot can lag a process whose object is already signalled. `tree::presence`, `ProcessId::presence`,
  `presence_near`, `recorded_presence` and so `has_ended`, `confirmed_running`, `may_be_alive` and `terminate` now settle the table's look
  with the process object (`sys::object`: one `OpenProcess`; the start time and the zero-length wait are read from that same handle, so a pid
  handed on cannot answer for another process). Signalled or no such pid is `Gone`; a refused open (access denied) is never `Gone`
  (`ended_when_open_fails`: only "no such pid" is an end). `has_ended_by_handle` is the same read.
- Pitcrew: `Probe::running_runner` no longer takes a listed process whose command line could not be read for a runner once it has ended.
- Callers checked: the install stop of `paddock-service` and Throttle's `probe::exists` waited on or read the same look; both follow.

### `@decryp7/paddock-ui/shell/platform`: "is this a Mac" in a light entry; Debrief, the e2e and the demo use one definition (ER-21, ER-22)
- New secondary entry `@decryp7/paddock-ui/shell/platform`: `currentOs`, `currentPlatform`, `MenuOs`, `KeyPlatform`, moved from `shell/menu/src/keys.ts`
  with their specs; pure, imports nothing (no Angular, no messages). `shell/menu` re-exports all four, so no import breaks;
  `ui/scripts/light-entries.test.mjs` keeps the new entry import-free. Debrief's `isMac()` and workbench-demo's `onMac()` import it, so Debrief's bundle
  and its i18n catalogue (`i18n-debrief`) carry no menu or startup message for the question.
- `@decryp7/paddock-e2e`: `pageIsMac(page)`; `ShellPage.isMac()` and Debrief's windowing spec use it. ESLint `paddock/no-navigator-platform` (report-only,
  ER-41) refuses a direct `navigator.platform` read outside `shell/platform/src/platform.ts` and `paddock-e2e/src/keyboard.ts` (docs/lessons.md 2026-11-30).

### throttle: train priority by name (user decision 91, 2026-11-26)
- `./dev check --pre-push` and `./dev gen check` take `--priority train` (`tools/paddock-dev/src/priority.rs`): the heavy steps run as
  `throttle run --high`, so they take the next free slot before every normal waiter. `./dev merge check --gates` passes it to its member
  gate and generator steps; the train flow prints it for `--member-gate` and `--set slow`. A normal waiter now says
  `waiting behind train work: <name> (pid <pid>)`. AGENTS.md: agents no longer pause on load, the queue orders the work.

### `paddock-ci-config`: the CI job model (ADR 0123, WP-1)
- New shared crate `crates/paddock-ci-config` (pure core, `publish = false`): `jobs::model` builds ci.yml's jobs, matrices, `needs` and
  the projects each job runs for from the workflow text; `jobs::render` evaluates a job's `name:` for one leg. `gates/yaml.rs`,
  `gates/expr.rs` and `plan_ci::PROJECT_OUTPUTS` moved into it, so `paddock-dev` has one CI parser (`gates::yaml` and `gates::expr`
  re-export it). `[ci.jobs]` in `docs/repo-graph.toml` declares what no `if:` shows; a test keeps the model's projects equal to
  `plan_gitea::CI_JOBS` for every job.
- The OS leg set of the `crate` and `paddock-dev` jobs is written once (`plan_ci::OS_LEGS`): ci.yml's `PLAN_OS_LEGS` and its two
  fallback lines are gone, and a rerun that does not rerun those jobs writes their whole legs itself.

### C173: no new non-Rust tooling file (ADR 0022 section 3.7 a and b)
- `./dev check run --only C173` reads git's tracked list and fails (blocking) on a `.sh`, `.ps1`, `.py`, `.mjs`, `.js`, `.cjs` or `.ts`
  file in `scripts/`, `tools/`, `conformance/`, `.gitea/`, `ci-image/` or `apps/<app>/scripts/` that `conformance/tooling-files.json`
  does not name. The list holds 4 permanent entries (the bootstrap and the helpers that run before `./dev` exists) and the baseline of
  2026-11-26 (443 files), which may only shrink: the shared allow-list reader compares it with the merge base (ER-46). Fixture and
  golden folders and Playwright and Vitest suite files are not tooling. 11 such files had landed since 2026-11-12 because the check the
  ADR promised was never built. The growth guard is a warning until the list is on main, then `growth_blocks` flips to true.

### No VM or container on the Mac (user, 2026-11-26)
- `./dev check --pre-push` and the member gate start no container: `clippy-linux`, `tests-linux`, `--warm-linux` and the guardian container run
  are gone; their coverage is CI's Linux jobs. `./dev golden confirm` is removed, and `paddock_testkit::golden::rewritten_notice` now takes
  the path alone and points at CI's Linux job (`confirm_command` and `test_name_of` are removed). Conformance C172 (report-only) flags a
  container or VM tool in local gate code.
- Dyno's benchmark-unit tests (release step 2c) run in the `linux-units` job of `dyno-release.yml` through the new `./dev ci dyno-linux-units`
  (no systemd user manager is exit 6, not measured; report-only until its first green run on the runner). `apps/dyno/scripts/linux-units-check.sh`
  (OrbStack) is deleted with its C172 waivers and its C173 entry, and so are `ci-image/garage-arm64.Dockerfile` and `garage-release.txt`.

### sccache 0.20.1, with base directories
- Every sccache pin moves from 0.19.0 to 0.20.1 (setup-rust and its shell twin, the CI image, `./dev sccache env`) with the release's
  own checksums. Setup-rust and the local server now set `SCCACHE_BASEDIRS` (the checkout, the build folder; in CI each job's own
  slot or work folder) and `SCCACHE_BASEDIRS_VERBATIM_ENV_DEPS=CARGO_MANIFEST_DIR,CARGO_MANIFEST_PATH`, so a workspace crate hits the
  same cache entry from another slot, work folder or worktree. Cargo's legacy build-dir layout on Windows stays.

### `./dev ci triage`: a job the comparison run did not run is never NEW
- When the last main run skipped a failed job (a nightly whose gate found main unchanged skips every job), had no job of that name, or
  ended it cancelled before it ran, triage compares that job with the newest older main run of the workflow that ran it and says which
  (`job "...": run 8284 skipped it; compared with run 8226`, `older_baselines` and a per-row `baseline_run` in `--json`). When no run in
  the newest 500 ran it, the row is UNKNOWN with that reason. A run named with `--against` is never replaced: a job it skipped is
  UNKNOWN. Before, a skipped job counted as passed and every failure in it was NEW (`ci triage 9021` against nightly 8284).

### Plugins: progress outside 0 to 1 does not decode (nightly fuzz run 9021)
- `paddock-plugin-api`: `HostCall::Report.progress`, `Host::report`, `ToolCtx::report` and `FakeHost::reports` take the new
  `protocol::Progress`, which holds only a finite fraction from 0 to 1 (`Progress::new` returns `ProgressError` otherwise). A plugin's
  NaN, infinite or out-of-range progress is refused at decode (`invalid`) instead of decoding and being clamped by the host;
  `paddock-plugin-host`'s `TaskObserver::report` and `RunningTask::progress` carry `Progress` too. Breaking for plugins: build the value
  with `Progress::new(fraction)`.

### Tests: doctests are off (user, 2026-11-24)
- Every library target has `[lib] doctest = false` and every runnable doc example is now a ```` ```text ```` block; no `cargo test --doc`
  runs in the push or member gate (a `doctests` row says so, a skip, never a pass), in ci.yml's crate job, the app-gates action,
  debrief.yml, publish.yml or the demo release workflows. They stay off after v1 too: re-enable them for a crate only when it is
  published for others, or when its docs become a real user guide (crates/README.md, "Doctests"). `doctests_off` (member audit) and
  `contracts::doc_examples` (conformance tests) keep it so.

### CI: the push and member gates check the foundation plus the active apps (user decision 2026-11-24)
- `./dev check --pre-push` and the member gate read `docs/ci-active-apps.toml` through `active_apps`: an inactive app's own build checks
  (fmt, Clippy, the Windows and Linux lints, Pitwall's scripts and deny) are shown as `inactive (docs/ci-active-apps.toml)`, counted apart,
  never as passed; the foundation's rows and the generators (lockfiles, Dyno's wire fixtures) always run. `--all-apps` runs every app's rows.

### CI: the active apps; train and branch CI run the foundation only (user decision 2026-11-24: "Focus on foundation first then slowly turn the products on one by one")
- `docs/ci-active-apps.toml` (`active`, read only through `tools/paddock-dev/src/active_apps.rs`) names the apps train and branch CI plan
  beside the foundation; it starts empty (`next`: Dyno, Pitwall, Debrief, Pitcrew). `./dev plan --ci` dispatches no job of an inactive app,
  names them (`::notice::inactive: ...`, the job summary, `"inactive"` in the `plan scope:` line, which leaves them out of `ran` and
  `need`), and plans an app made active since the run's base in full. The nightly ignores the set. `--app` answers `false` and
  `inactive=true` for an inactive app (debrief.yml, the release workflows, whose verdict then says so as a notice).
- A tag of an app needs a green run that planned it: `./dev ci verdict --tag --app <app>` (tag.yml passes the app) refuses a run whose
  scope lists the app as inactive. `active_apps::classify_nightly` sorts a red nightly into train-stopping failures (foundation, active
  apps) and inactive apps' fix items, for the green-main guard. docs/ci-schedules.md, "Active apps", has the how-to.

### CI: OS-scoped tests, `hostTests`, conformance C155 (report-only), and `tools-macos` is gone (user decision 2026-11-22: D1 full, D2 "a test runs on an OS only if its code behaves differently there", D3, D4)
- `hostTests` in a CI contract (`crates/paddock.ci.json`, `apps/<app>/paddock.ci.json`, the new `tools/paddock-dev/paddock.ci.json`) names the
  packages (or, for paddock-dev, the test-name prefixes) that the Windows and macOS legs build and test; `skip` keeps pure modules of a
  host package on Linux, `only.<os>` adds per runner. Linux runs everything, in every kind of run. `./dev plan --ci` reads it through
  `host_tests.rs` and writes `host_packages` and `host_filter` on each app leg, `test_packages` and `test_filter` on the `crate_legs` and
  `paddock_dev_legs` (the filter also holds a member run's package filter), and `host_packages_macos` and `host_filter_macos` for
  debrief.yml's macOS tests; ci.yml, the `app-gates` action and debrief.yml run `-p <packages>` and `-E <filterset>` from them. The
  nightly (`os_full: true`), a tag run, a release workflow's gates and an app's own gates (`PLAN_APP`) run every package on every OS
  (`plan_ci::full_os`, the ADR 0080 amendment, docs/adr/amendments/0080-os-scoped-placement-2026-11-22.md on docs/adr-audit-2026-11-22, landing in a docs train). ADR 0113's scope is unchanged: a host leg is the same job, only a member run's
  package filter makes a run partial (`run_scope` test).
- C155 (Rust, `tools/paddock-dev/src/check/c155.rs`, report-only, ER-41) reads the sources: OS code (an OS `cfg`, an OS-API crate, a
  portable-layer entry point in production code) in a package or module that `hostTests` does not list; a skipped module with OS code; a
  stale entry; and, for paddock-dev, the import edges (`ci_setup_rust` imports `local_sccache`, `ci_run` imports `pre_push::exec`, so
  they keep their host tests). Positive controls: the check's own control, and `tests/it/os_scoped.rs`, which unlists `paddock-proc`,
  `local_sccache` and `pre_push::exec` in the real contracts and sees each go red. It also flags Windows code in a package or module that
  only macOS tests (`[os-code-windows]`), grouped `use std::process::{..}`, the `windows`, `nix`, `rustix` and `winreg` crates,
  multi-line `cfg`, and `src/<mod>/tests.rs`. Hit count on the real tree: 0 findings in the 7 declared workspaces (the test asserts more than 1,500 source files were read). Getting there needed 2 non-member entries dropped (`tray-icon`, `quack-harness`), Debrief's `xtask` added, and nine paddock-dev modules with Windows code (`audit`, `generators`, `merge_check`, `health`, `locks`, `queue::tests` and others) listed for Windows too, so paddock-dev keeps about 1,264 of 2,319 tests on Windows (54%) and about 1,927 on macOS (83%), counted on this Mac.
- A tag needs a full every-OS run: a scoped run declares `os_full: false` in its `plan scope:` line (ci.yml, and debrief.yml through
  `./dev ci scope --os-scoped`), and `./dev ci verdict --tag` (which `conformance/ci/request-tag.mjs` now passes) refuses it, on the
  scope basis and the old `complete=` basis alike; a landing may still rest on a scoped run. A member run builds only the host packages
  it reaches (`test_packages`, with `test_skip` when it reaches none), an empty host filter now fails (`--no-tests=fail`), a malformed
  `hostTests` is an error in the gates model, and `hostTests` refuses `packages` mixed with test-name prefixes.
- `tools-macos` ("VM tooling tests", macOS) is deleted with the tests of the retired VM tooling (`scripts/vm-lock.test.mjs`,
  `vm-win.test.mjs`, `member-gate.test.mjs`, `vm-test-support.mjs` and its test); the scripts themselves stay until their own clean-up.

### CI: OS placement derived from the code, `hostTests` cut to exceptions, `select_os` (ADR 0117 WP-6)
- The repository graph has an OS extractor (`crates/paddock-repo-graph/src/model/os.rs`, behind the `Extractor` registry; the host's
  lexer comes through the `RustLex` port) that emits `os` edges from the node that holds an OS signal to a mark node (`os:cfg`,
  `os:api`, `os:layer`, `os:build-script`, `os:env-consts`, `os:node-platform`, `os:dependency`, and `os:windows` beside the kind when
  the site names Windows). The signals are C155's detectors (an OS `cfg`, an OS-API crate, a portable-layer entry point in production
  code) and the wider ones of ADR 0117 §7: `CARGO_CFG_TARGET_OS` in `build.rs`, `cfg!()`, `std::env::consts::OS`, `process.platform`
  and `os.platform()` in TypeScript and `.mjs`, and `sysinfo`, `notify`, `tauri` and the OS-API crates as dependencies (also a
  `[target.'cfg(..)']` table). Granularity is the package, and the module for paddock-dev, where a production `use crate::m` from a marked
  module gives `m` the mark (host code calls it). `select_os(model, node, ignoring)` answers Linux always, and Windows and macOS when
  a mark reaches the node. Positive control per signal (the file with the signal gives the edge, the same file without it gives none), for
  comments and strings, test code, non-member crates, the module import edge and the signal an `ignoring` leaves out.
- `hostTests` in each `paddock.ci.json` holds only exceptions, each with a reason of at least 8 characters: `add` (free), `skip` and
  `only` (take an OS away: the unsafe direction). `host_tests::read` meets the derived placement (`os_placement::derive`, held in
  `RepoGraph::host` by `read_graph`) and the exceptions; `lastPackages` stay off the host legs. Old shape (`packages`, `modules`) is
  refused with a message. Derived against the hand lists and the cost: docs/benchmarks.md, "OS placement derived from the code". A
  one-line `"hostTests": {}` scopes an app by derivation alone.
- C155 (report-only, ER-41) is the consistency check between the derived placement and the exceptions: `[stale-entry]`,
  `[redundant-exception]` (an `add` the code already derives, a `skip` of unmarked code), `[skipped-os-code]`, `[os-code-windows]`,
  `[bad-contract]`, and `[os-removal]`: every `skip` and `only` entry that the contract at the merge base lacks is one unwaivable
  finding that needs the user's approval (ER-46; `baseline::growth`, the comparison C53 and the allow lists use). That is how removing an
  OS is enforced: not by a list that someone edits, but by a check that sees the entry is new. Controls: its own, `tests/it/os_scoped.rs`
  (the real tree has no finding; a skip over a module with OS code, a stale and a redundant entry and a new `only` in a throwaway git
  history each go red) and the recorded cases in `tests/fixtures/check/units/c155.json`.

### Conformance C154 (report-only), `until` in `@decryp7/paddock-ui/testing`, and workers in the ER-48 budget (ER-21 class: fixed-time waits and leaked fake clocks, user decision 2026-11-22)
- `until(condition, { what, settle?, maxRounds? })` in `@decryp7/paddock-ui/testing`: waits on a condition (returns or stops throwing), runs
  one settle round between reads (default one event-loop turn), counts rounds instead of milliseconds, and fails naming `what` with the last
  error as the cause. It replaces `flush(CONSTANT + n)`. The apps' own `settleUntil` and Spotter's spec-local `until` are left as they are
  (Spotter's lives on `fix/main-8555-flakes`, not on this base; moving it onto the shared one is a one-line change after that lands). The
  Pitcrew `config-panel` spec uses it.
- C154 (Rust, `tools/paddock-dev/src/check/c154.rs`, report-only, ER-41) over `*.spec.ts` and `*.e2e.ts`: `fake-timers` (a file that calls
  `vi.useFakeTimers` and has no `afterEach`, `afterAll` or `onTestFinished` that restores the real clock, and no test-setup that does), `fixed-wait`
  (`flush(CONSTANT + n)`) and `lazy-wait` (`vi.waitFor` or `expect.poll` that only imports; a sync `advanceTimersByTime` followed by a DOM
  assertion). `waitForTimeout` and `setTimeout`-promise sleeps stay C71's. Each rule has a positive control; no baseline file (ER-46).
  First count at 67ac6d6ec (host run over the 1359 spec files): 38 findings, 35 fake-timers (Debrief 21, Dyno 4, Pitcrew 2, Pitwall 4,
  Spotter 4) and 3 fixed-wait (Pitcrew `config-panel.spec.ts` twice, Spotter `pattern-helper.spec.ts`), 0 lazy-wait. Every site is fixed in this
  change (an `afterEach` that restores the real clock; the Pitcrew waits use `until` on the store's `previewing`) except Spotter's
  `pattern-helper.spec.ts`, which `fix/main-8555-flakes` rewrites; after the fixes the tree reads 1 finding (that file). `ui/projects/paddock-ui`
  is exempt because its setup calls `installTestKit`, which restores the clock after every test. The check stays report-only (ER-41); no baseline.
- `./dev ci build-jobs` (and its shell twin) also writes `PADDOCK_E2E_WORKERS` and `VITEST_MAX_WORKERS`, the job's core share (runner
  override `PADDOCK_CI_TEST_WORKERS`), and warns naming both numbers when the runner's number times its jobs per host exceeds the cores.
  `e2eWorkers` of `@decryp7/paddock-e2e` takes the smaller of the variable and a config's own count (paddockConfig and Debrief's config);
  Vitest reads `VITEST_MAX_WORKERS` itself. Before, Vitest ran cores - 1 workers in every job (6 x 29 on d-gtr9's 30 cores).

### `paddock-dev`: the shared-crate dependency guard, `./dev locks guard` (report-only, user decision 2026-11-23)
- New `./dev locks guard [--write]`, an extension of `locks check`'s plan: it reports (a) a workspace hack that is not what
  `cargo hakari generate` writes, (b) a change in the features Cargo resolves for a watched crate (the list and the pins are data in
  `docs/shared-crate-features.toml`, starting with `serde_json`; `--write` regenerates them) and (c) a `Cargo.lock` that
  `cargo metadata --locked` would change. Twice a dependency added to `crates/paddock-repo-graph` (`toml`, then `oxc` and `syn`) did all
  three, and only a later CI run saw it. It is the push gate's `locks-guard` row (planned when a manifest, a lockfile, `hakari.toml` or
  the pins file changed) and a step of CI's `crates` job and train gates. Report-only (warnings, exit 0) until its first green CI run
  is recorded at `locks_guard::MODE` (ER-41). Its positive control is a fixture repository whose forcing dependency turns it red
  (`tests/it/locks_guard.rs`, ER-33).

### `paddock-dev`, CI: sccache on RustFS is the default everywhere it is allowed, and the dev-tool cache key reads the real wrapper output (user decision 2026-11-21)
- `setup-rust`'s `sccache-backend` and `./dev ci setup-rust --sccache-backend` default to `s3` (the local disk first, RustFS behind it);
  the Gitea variable that switched it is gone, ci.yml's `sccache_backend` dispatch input stays as a one-run override. No secret, an
  endpoint that is down or a failed health check gives the local disk with a notice or warning naming the cause; a release, rule 54 or
  tag run stays on the plain local disk.
- `./dev sccache env` and the tools that start builds default to `PADDOCK_SCCACHE_BACKEND=auto`: the local disk first and RustFS behind it
  when `~/.config/paddock/sccache-s3.env` is there and the store answers (docs/dev-setup.md, "Local sccache"); `local` and `s3` are as before. The keys reach
  the server's environment only.
- Review fixes: a plain-disk server started while RustFS was down is replaced once the store is back; a two-level server is ours only with
  this disk folder, bucket and prefix; the S3 guard tests the release condition itself (`kit.sh release-path`, named in the log), not
  `PADDOCK_DEV_DOWNLOAD`; CI and the Mac share one bounded health check; the key file outranks a stray `AWS_*`; the doubled disk use is documented.
- `conformance/ci/dev-tool-cache.sh` read lines 2 and 3 of `./dev --wrapper-hash` (it prints the hash and the state on lines 1 and 2), so
  every Linux job missed the cache silently and built `./dev` (run 8509). It reads the right lines, and a missing or misshapen hash fails the step.

### Conformance C145 checks the lessons file's format, and `docs/lessons.md` has a merge driver (2026-11-21)
- New report-only conformance check C145 (Rust host): `docs/lessons.md` has a blank line before every `## ` heading, one title, no
  repeated heading and one final newline. The file's 35 headings that had lost their blank line to a union merge have it again.
- `docs/lessons.md` merges with the `lessons` driver, `./dev merge lessons-driver %O %A %B`: git's union merge, then the blank line it
  drops before a `## ` heading put back (it dropped it four times, 9ec43be3c, b9bf5fc4b, 75ce0d2c8, 5c241d93f). `./dev hooks install`
  sets `merge.lessons.driver` in the clone; a clone without it gets a plain conflict, never a silent drop.

### `paddock-dev`, `heavy`, `paddock-env`: a health gate for Gitea, and no tool prompts (user decision 2026-11-20)
- `./dev ci dispatch`, `./dev wait --ci-run` and the queue and member-gate dispatch look at Gitea (`GET /api/v1/version`) and hold while it
  is down: any answer below 500 is up (a 401 or 403 included), a refused connection, a timeout or a 5xx is down. They hold on Gitea
  only, since reading a run or sending a dispatch needs nothing else; `health::services(.., rustfs: true)` adds RustFS (a GET of its
  bucket URL from `PADDOCK_SCCACHE_S3_*`) for a command that compiles through the shared cache. An address that can never work (a
  malformed URL, a host that does not resolve: a wrong `--server`) is an error at the first look, not a hold; it is held for only after
  the service has answered once. One log line per change of state; the hold counts against the command's `--max` and ends with one
  `::error::` naming the service and the next step.
- A push of the train tools (`ci dispatch --trial`) is not sent while Gitea is down, held for at most that command's `--max`
  (`GitTrain::push_hold`); the queue and the member gate set no bound and try again on their next turn. These tools authenticate with an
  askpass program and `GIT_TERMINAL_PROMPT=0`, so they never touched a git login; the erased login of 2026-11-20 was a hand-typed push
  through the keychain helper, which the repository's helper (reads `GITEA_TOKEN`, ignores erase) now prevents. The hold only keeps a
  push from failing with an unreadable 502.
- New `paddock_env::command::no_prompts`: standard input is `/dev/null` and `RUSTUP_AUTO_INSTALL=0` (a named policy, ER-47). `heavy`
  applies it to its command (`HEAVY_STDIN=inherit` opts in), and so do `./dev ci run` lines and the generators' programs.
- New hook `.claude/hooks/no-local-installs.sh`: an agent's `cargo llvm-cov`, `rustup component add`, `rustup toolchain install`, `rustup target add`, `rustup update`, `rustup default <ver>` and `cargo install cargo-llvm-cov` are
  refused with the next step (CI's llvm-cov gate measures coverage; the user installs toolchains).

### `@decryp7/paddock-e2e`: `untilItsPageCloses` and `clickThatClosesItsPage`, for a step that closes its own window
- A test step whose action ends the page it acts on (a pop-out's Dock back, the pointer-up that docks a dragged pop-out) counts as done
  when that page closed: Playwright can reject such a step with "Target page, context or browser has been closed" when the window goes
  away while it is still finishing the step (Debrief's popout.e2e.ts:62, run 8338). A step that fails while the page stays open, or
  that leaves it open, still fails. Debrief's pop-out specs use it; a selftest (`selftest/close-click.spec.ts`) reproduces the race.

### CI's S3 compile cache: `paddock_net::stall_guard`, a localhost proxy that cuts a request the store does not answer, and `paddock_testkit::net::broken_server`
- New `paddock_net::stall_guard` (std only, no TLS stack): `Guard` forwards the bytes of every connection to a store and closes one
  that has had no byte for `Limits::stall`; a cut with the request unanswered, or a failed connect, opens a breaker so new connections
  are refused for `Limits::cooldown` and a dead store costs one stall. The rules are pure (`Limits`, `Breaker`, `Watch`, `Verdict`,
  every time passed in), the sockets are a thin adapter, errors are `StallGuardError`, at most `MAX_CONNECTIONS` connections at once.
  First user: `./dev ci s3-guard`, started by `./dev ci setup-rust` in front of RustFS so sccache 0.19.0 (a fixed 60 s read timeout,
  none for a write) goes on with its local disk when the store hangs (docs/research/2026-11-19-sccache.md section 8).
- New `paddock_testkit::net::broken_server(Mode)`: a loopback server that breaks on purpose (`BlackHole`: accepts and never answers,
  `Drip`, `CutMidResponse`, `Refuse`, and `Answer` as the healthy control), bounded in connections and body size, joined on drop.
- CI's `setup-rust` gets the `s3` backend (the local disk first, RustFS behind it, switched on by the Gitea variable
  `PADDOCK_CI_SCCACHE_BACKEND`; the key goes to the setup step only; conformance C141 checks that).

### `@decryp7/paddock-conformance`: C39, C53, C119-C125 and C129-C131 left the package (pair P3, ADR 0022 amendment 2026-11-19)
- Breaking: these 12 checks have no JavaScript module any more, so `paddock-conformance --only C39` (and the others) is an `unknown
  check` error that points to `./dev conformance --only <ids>`. The Rust host runs them (`conformance.rust` of
  `conformance/paddock.ci.json`; the second line of its `paddock` phase). `paddock-shell-baseline.mjs` is `./dev check shell-baseline`.
  The package's `checks` list and the README index hold only the JavaScript checks.

### Conformance C30: today's wall-clock sites are an allow list that may only shrink
- `conformance/c30-allow.json` lists the 189 sites C30 found on 2026-11-18 (176 entries, the flagged line's text as `site`, read by the
  shared allow-list reader). A listed site passes; an unlisted one is still a warning, and so is an entry the merge base's list lacks
  (growth, unwaivable) until the list is on main, when C30 blocks both (`BLOCKING`). Stale entries warn. C30's scope is now the
  Paddock root, as for every check with an allow list. The shared JavaScript reader takes `growth: 'error'` for a check that blocks.

### Bulk APIs: counting seams, one per-item result type and a report-only lint (bulk-API redesign WP-0, G3 to G5)
- New `paddock_env::starts` (also `paddock_proc::starts`): the constructors `paddock_env::command::command` and the new
  `attached_command` (no creation flags: a child that shares this console, or the app relaunching itself) note every command they
  make, and `assert_starts(n, || ...)`, `assert_starts(at_most(k), || ...)` and `assert_starts_async` assert how many programs a piece
  of code starts, after Django's `assertNumQueries`. `at_most(k)` needs at least one start (zero is what work on an uncarried thread
  looks like); `at_most_or_none(k, reason)` allows zero. One start is one `Command` made by a constructor (std has no spawn hook), so
  one `Command` spawned twice counts once. The count belongs to the thread that made the `StartCounter`, plus any thread or task its
  `StartScope` is carried into (`enter`, `wrap`); a scope entered where its counter already counts adds nothing.
- Clippy forbids `std::process::Command::new` (and tokio's) in the shared crates too (`crates/clippy.toml`). Every shared-crate site,
  the browser drivers of Debrief and Spotter, Pitcrew's service and hand-off starts, Spotter's action runner, dyno-cli and dyno-bench
  now build their commands with the constructor; paddock-download, paddock-plugin-test, paddock-updater, Pitcrew's and Spotter's app
  crates and dyno-bench take a paddock-env dependency for it. The three registered copies of the constructor
  (`docs/known-copies.toml`, `no-console-command`) are gone.
- New `paddock_commands::ItemResult<T>` (`{ ok: T } | { err: CommandError }` on the wire), `BulkReply<T>` (per-item errors; the outer
  error is only for the whole call), `AtomicReply<T>` (all or nothing), `per_item` and `check_batch` (the bound of a batch, a `limit`
  error). `CommandError` and `ErrorCode` now also deserialize, for a Rust peer that relays them. Generated TypeScript twin `ItemResult<T>`
  in `@decryp7/paddock-ui/ipc`, with `isItemOk`, `parseItemResults(reply, count, isValue)` (checks a reply at the edge: one result per
  item; the value check is required, `acceptAny` says any value is fine) and `splitItemResults` (one summary instead of a toast per item).
- New in `@decryp7/paddock-ui/ipc/testing`: `countingInvoke(invoke)` and `expectInvokes` (the IPC call under an app's tauri-backend),
  and `countingBackend`, `provideCountingBackend(token, inner)` (the injected port, through the app's own token; signal reads and
  Observables are not counted) and `expectBackendCalls`. A budget `{ max }` needs at least one call; `{ max, allowNone: '<why>' }` allows
  zero.
- New ESLint rule `paddock/no-backend-call-in-loop` and block `bulkCalls()` (`@decryp7/paddock-eslint`, in `preset()` and every app's
  config): a backend, port or `invoke` call per item in a loop over a collection, a `.forEach`, or a `.map` joined by
  `Promise.all`/`forkJoin`; retry and paging loops and loops over a written-out list are left alone. Opt-out
  `// per-item: <reason>` (three words at least), counted by the new report-only conformance check C140 in a list that only shrinks.
  Report-only (ER-41): off in `npm run lint`, on in the new `npm run lint:report` of every app and the ui (`eslint/bin/lint-report.cjs`:
  findings in the log and the job summary, exit 0), which CI runs; 23 findings on the train today.
- Open: G3 (c), the measured Tauri invoke round trip on the Mac and Windows (a rule 48 row in docs/benchmarks.md), is not done yet.

### `paddock_proc::run_bounded_noting`
- New: `run_bounded_noting(cmd, limits, started)` is `run_bounded` that tells `started` the program's `Option<ProcessId>` right after
  it started (`None`: its start time is unreadable), so a caller that gives up on the run can end the tree itself. `run_bounded` is
  unchanged. Used by paddock-dev's bounded phases (`Held`), which end the programs of an abandoned phase before the step goes on.

### `paddock-git`: one batched reader of git objects, in process with gix (ADR 0108 G2)

- New crate. `Reader::open(root, make_git)` reads blobs, trees and existence in process with gix (0.90, the object database only:
  no network, index or worktree features) for revisions named by full object ids, and through one long-lived `git cat-file
  --batch-command` for the rest (a ref name, a short id, a partial clone's omitted blob). `Reader::new(make_git)` is the git-only
  form. `starts()` counts git processes. Windows runner, 20 trees and 300 blobs: 11.1 s one git start per read, 428 ms one
  `cat-file`, 9.4 ms gix (docs/benchmarks.md).
- paddock-dev's merge check reads through it: `blob_ids` (was `ls-tree -r`), `file_at` (`cat-file blob`), `has_commit`
  (`cat-file -e`) and `changed_paths` (`diff --name-only`, now from the two trees' listings in process).
- A tree's modes are read as numbers and canonicalised as git does (`Mode`: `040000` is a tree, an old `100664` file is `100644`), a
  tree name that is not UTF-8 is an error (`GitError::NotUtf8`), never decoded lossily, and an object over the size cap
  (`MAX_OBJECT`, `with_max_object`) is `GitError::TooLarge`, checked against its header before gix loads it. The merge check's
  `changed_paths` is tested as a table against `git diff --name-only --no-renames -z` (a mode change, a mode spelled another way, a
  symlink, a submodule, a file that becomes a folder and back, a case-only rename, a linked worktree), and it remembers listings and
  texts by full object id only, never by a ref name; a read that selects refs (`--all`, `--branches`, `--glob`) is never memoised.
- gix is outside the workspace hack (`crates/.config/hakari.toml` traversal-excludes), so it unifies no features into the hack. The
  lockfiles were re-resolved from their base with the least change. In the nine app lockfiles one line changes: the hack no longer
  lists windows-sys 0.59; no package is added, removed or moves, on any OS. In `crates/` and `tools/paddock-dev`, which build gix,
  gix adds its packages (60 and 71), a few Windows-only edges move from windows-sys 0.59 to 0.61 (`crates/`: dirs-sys, errno, rustix,
  rustls-platform-verifier, tempfile, winapi-util, winreg) or 0.60, and gix's features reach two crates on every OS: bstr gains its
  regex-automata edge (`crates/`) and hashbrown its allocator-api2 and equivalent edges (`tools/paddock-dev`). The fuzz workspaces,
  tools/heavy and tools/wiki drop the windows-sys 0.59 and windows-targets 0.52 packages (Windows only).

### `paddock-proc`: a bounded run with input, and a long-lived child spoken to over its pipes (ADR 0108 G1)

- `run_bounded_with_input(cmd, input, limits)`: `run_bounded` with `input` written to the child's stdin on its own thread, then closed
  (at most `MAX_INPUT`, 64 MiB): a request list for a batch program (`git cat-file --batch`, `diff-tree --stdin`, `hash-object
  --stdin`) in one start. paddock-dev's input hash moves its private stdin runner onto it.
- `Session` (`start`, `send`, `read_line`, `read_exact`, `stderr_tail`, `finish`) with `SessionLimits` and `SessionError`: a child whose
  stdin stays open, every read bounded by its own deadline and an answer cap, its tree ended by identity on `finish`, on a timeout or
  when dropped. For a request whose next question depends on the last answer (walking trees through one `cat-file --batch`). The thread that
  reads the child's output queues at most 16 chunks of 64 KiB (a bounded `sync_channel`): a child that writes faster than it is read
  is held by its pipe, never buffered without bound.

### `paddock-env`: `cachedir`, cargo's `CACHEDIR.TAG` for a target folder cargo did not make (ADR 0107)

- `cachedir::{FILE_NAME, SIGNATURE, CONTENT, is_tag, ensure}`: `./dev ci isolation path target` writes the tag into a kept build folder, and the test kit shares its toolchain link folder only in a folder that has it (also one level up, for `target/<triple>/<profile>`). `is_tag` checks the signature line; `ensure` repairs a missing, empty or partial tag by writing a temporary file and renaming it, and never rewrites a good one. Without the tag every `TestCommand` linked the toolchain into its own folder (testcommand-ab.yml run 8246, Windows); the kit now prints one `TestCommand:` line when it falls back.

### jiff is the family's one date and time library (outside Debrief's own crates)
- RUSTSEC-2026-0543 marks chrono unmaintained, which fails `cargo deny` wherever a workspace crate names it. The shared crates and
  apps leave chrono and the `time` crate for `jiff`. Breaking shared API: `paddock_diag` (`Collected::collect`, `Context::now`,
  `export::resolve`, `suggested_name`) and `paddock_log` (`now_utc`, `format_event`, `Breadcrumb::from_props`, `ErrorDedup::check`,
  `DEDUP_WINDOW`) take a `jiff::Timestamp` (and a `jiff::SignedDuration`) instead of a chrono time. New `paddock_jobs::stamp`
  (`rfc3339`, `Precision`, `wall_timestamp`) is the one fixed-precision RFC 3339 formatter. Time text on the wire, in logs and in the
  report manifest is unchanged. Debrief's own crates still name chrono (its own change).

### `@decryp7/paddock-ui`: `scroll`, scrollers our code positions make no scroll moves of their own (family ADR 0105)
- New entry `@decryp7/paddock-ui/scroll` with `PdOwnedScroll` (`[pdOwnedScroll]`): binds `overflow-anchor: none` and `scroll-behavior: auto`
  on the element and adds the `pd-owned-scroll` class. Put it on every scroller whose position the code computes (virtual lists, grids
  and tails). CSS scroll anchoring otherwise moves the position by itself when content above the view changes size (Debrief's events
  grid was two rows off after a resize in WebKit). Chat and assistant logs keep anchoring on purpose (it keeps the reader's place) and
  carry a C138 waiver instead. It depends on `@angular/core` only.
- `_base.scss` (in `paddock.css`): the `owned-scroll` mixin and the `.pd-owned-scroll` class, the same two properties for stylesheets.
- `pd-table`'s body carries it (the CDK viewport already set both properties; now it is explicit).
- Adopted by Debrief (events grid, config diff, context lines, TOML editor, query field, flame chart, hotspots) and the shared view
  scene.
- `@decryp7/paddock-e2e`: `scrollAnchoringShift` and `expectNoScrollMovesOfItsOwn` measure that a scroller does not anchor, with a
  positive control (anchoring forced on must move it) so a scroller the probe cannot see fails as not measured; `anchoringVerdict` is
  the pure verdict.
- Conformance C138 (report-only, wired in CI and `docs/gates.toml`): a scroll-position write in a component whose template carries
  none of the shared style.

### Unit tests of live mock feeds
- Debrief's live-tail, mock-live and mock-backend specs run the feed on a `ManualClock` the test moves (the `clock` option of
  `MockBackend`) instead of waiting on the page's timers. C136 (report-only) flags a unit spec block that starts a ticking
  `MockBackend` or `synthetic` feed (`liveMs` under one second) with no manual clock or fake timers. Instance of the class: run 8191
  (the events-grid live tail, fixed on `fix/debrief-events-grid-live-tail`).

### `@decryp7/paddock-ui/testing`: the test leak detector
- New `installLeakDetector({ mode })` for every app's and the ui's `test-setup.ts` (call it after `installTestKit()`), with
  `registerInFlight` (tracked start-up work, Debrief's load record generalised), `registerSingleton` (a page-wide singleton
  that is reset before every test and named when a test leaves state in it), `LeakDetector` and `timerOwner`. Per test, after
  every `afterEach` (Angular's clean-up included) has run, it names what the test left: live timers and intervals (not
  Angular's, Vitest's or jsdom's), fake timers still installed, nodes in `document.body` beyond TestBed's roots and the CDK
  containers, singleton state and pending tracked work. `report` mode prints one stderr line per finding with the test name;
  `fail` mode fails the leaking test and clears its timers. The hook never throws inside the `afterEach` chain.
- Rolled out report-only (ER-41); failing mode in the ui, Pitcrew, Pitwall, Spotter and Dyno, which had no findings once their
  leaks were fixed. Debrief followed once its leaks were fixed. `SHELL_IDLE`'s default now drops idle work still
  waiting when its injector is destroyed. C135 keeps the opt-outs (`mode: 'off'`, `skip`) to a shrink-only list.
- Debrief: `focusWhenThere` now lets the latest request win (a new call replaces the pending retry of an earlier one; `cancelFocusRetries` ends it).
  The leak detector's body check exempts only TestBed's real roots (`ng-version` equal to Angular's own version); C135 flags a spec
  that sets `ng-version` by hand.
- Pitcrew's specs (not its app build) resolve `@decryp7/paddock-ui` through `ui/dist` (`tsconfig.spec.json`), and its ui gate builds `ui` first.

### `@decryp7/paddock-e2e`: `axeViolations` holds the page still while axe reads it
- Before its scan, `axeViolations` holds the page still: a constructed stylesheet sets `transition: none !important;
  animation-duration: 0s !important; animation-delay: -1ms !important` on `*, *::before, *::after` (finite animations jump to
  their end, fill kept, so an overlay that fades in with `forwards`, such as Material's tooltip, is read open) and
  `prefers-reduced-motion: reduce` is emulated; two animation frames pass, axe scans once, and both are undone, the media
  setting first; an error while undoing never replaces axe's own. Colours read mid-change are no longer reported (Pitwall run
  8134, WebKit: Benchmarks' cells on a row half-way into the dark theme).
- `axeInThemes` and `axeTargets` wait until the emulated colour scheme is live (`matchMedia` and two animation frames).
- Selftest `selftest/axe-themes.spec.ts`, run in CI (ui's e2e job in Chromium, e2e-webkit in WebKit).

### `@decryp7/paddock-ui`: `PdColumn.headerTitle`; Dyno says Disk is read plus write; the Mac's clock and temperature are declared
- New optional `PdColumn.headerTitle`: the header's tooltip (a native `title`) for a column whose unit or sum is not obvious. Dyno's Processes page says "Read + write together, per second" on Disk, and the dashboard's "Right now" figures say "read + write" under Disk (a figure of 239 MB/s next to Processes' per-app Disk column read as writes alone; Activity Monitor and Task Manager say the same).
- Dyno's mock: the Windows PC and the Linux laptop have fact sheets like the Mac's (`windows-machine.ts`, `linux-machine.ts`, `disk-facts.ts` picks one): memory is the sticks added up, the startup disk and the data disk are read by Health, Why slow, the weekly report, the history and the live drives. The Mac's CPU clock (4.40 of 4.50 GHz) and CPU temperature (74 °C) are on its sheet: Throttling said 4.40 GHz and 71 °C while the dashboard and CPU page said 4.33 GHz and "Is this normal?" 74 °C. Both consistency specs cover them.

### `@decryp7/paddock-e2e`: `captureDocScreens` makes two runs byte-identical; Dyno's pictures go through it
- `captureDocScreens` has `shotAtMs`: every picture is taken at one instant on the page clock, so the live values of a mock that is a function of the clock read the same on every page. Dyno takes its pictures at 14:40:30.
- Dyno's mock has one fact sheet for the Mac (`mock/mac-machine.ts`: the startup disk in decimal bytes, texts built with the app's `formatStorage`), the why-slow build write figure comes from the process samples Processes lists, the tray's active alarms are the Alarms page's own list, the report's crash count is the Issues page's, and `mock-consistency.spec.ts` asks every reply that names a fact and says they agree. The diagnostics page's "Never in the bundle" list starts with the report dialog's own list (`REPORT_NOT_INCLUDED`, new in `@decryp7/paddock-ui/shell/diagnostics`), the Inventory legend's memory swatch has a ring that shows on a dark card, and the benchmark example change is "Low Power Mode: Off" (turning it off is what makes a run faster).
- `captureDocScreens` stops the page's live updates (`pauseLive`) before every picture (option `pauseLiveBeforeShot`, default true), takes it with animations off and no caret, and can run the clock to the middle of a time bucket first (`alignToBucketMs`). New screen fields `before` and `transparent`. Dyno's `screenshots.spec`, `screenshots-docs-dialogs.spec` and `screenshots-helper.spec` use it and their own copies of that logic are gone (rule 55).
- Dyno: the mock reads the clock rounded to a minute for its polled replies when the page says `?stable=60000`, so a picture does not depend on the phase of a 2 s poll; two regenerations of the tracked pictures were byte-identical (network connections and the recorder included, which differed by up to 0.36% before). `npm run screenshots:check` regenerates them into a scratch folder and compares by Playwright's comparator (tolerance 0, measured); a stale picture fails naming the regenerate command (ER-40).
- Conformance C24: a `capturedOutside` list in `paddock.conformance.json` names pictures the runner cannot make (a real OS dialog, a Windows capture, a work package's evidence), each with a reason; they need their `REVIEWED.md` row but no `hashes.json` entry.
- Dyno pictures regenerated from the specs (62 of 72 differed after 386 commits of UI change): one mock disk for all strings, the network search placeholder fits its field (a layout test checks every search placeholder at 900 and 1440 px), the Issues placeholder too, whole rows in the network and issues pictures, why-slow's antivirus card names XProtectService and 121 MB/s, the benchmarks History cell is one line, the unusual path breaks after a slash, the counters colour dash has room, the diagnostics bundle logs are dated 2026-10-22.


### `@decryp7/paddock-e2e`: `pinnedClockTest`, one fixed page clock for every spec
- New `pinnedClockTest(base, { now, timezoneId, locale })` (with `pinnedInstant`, `PINNED_NOW`, `PINNED_ZONE`, `PINNED_LOCALE`, `PINNED_NOW_ENV`): `base` with the page clock installed at one fixed instant, zone and locale before the first navigation, so a mock's relative stamps and the app's day grouping agree at every wall-clock time (Spotter's first-load spec failed just after midnight, CI run 8154). `PADDOCK_E2E_NOW` moves the pin; `test.use({ pinnedClock: false })` opts a file out.
- The fixture also reports a throw from a timer callback (`reportTimerErrors`, new export): Playwright's fake clock catches an exception thrown from `setTimeout`, `setInterval`, `requestAnimationFrame` or `requestIdleCallback` (and keeps only the first of a batch), so it reached neither `window` 'error' nor `pageerror`; each callback now runs in a try/catch that calls `reportError`. The default pin is now the documentation screenshots' instant (`PINNED_AT`, 2026-10-22 14:30 UTC; `FROZEN_AT` is the same value). The selftest folder holds `pinned-clock.spec.ts` and runs in chromium and webkit.
- New `settledLayout(page, read)` (with `layoutSettled`): waits until two reads of a page's layout agree (the same boxes and widths, all fit, and at least one box drawn: never vacuous). Dyno's layout spec, the gallery's data and material specs use it (a `pd-table` and its ResizeObservers settle over frames a pinned-clock run reads too early: 31 of 240 Firewall visits). New `pauseLive`, `resumeLive`, `withLivePaused` and `clickWithLivePaused`: stop and restart the page's live updates through the pinned clock (paused 250 ms ahead, doubled up to 1 s if the round trip was slower; due timers run once on the way and repeated pauses add up) around an interaction; the page does not draw while paused, so wrap only the step that must not be overtaken. The timer-error wrapper also covers a string callback (indirect `eval`).
- New `newPinnedContext(browser, { ...contextOptions, pin })`: a context of a spec's own with the same clock, zone, locale and timer-error reporting as the fixture; Dyno's and Pitwall's `browser.newContext()` calls use it.
- Debrief, Dyno, Pitcrew, Pitwall, Spotter and the ui gallery and demos wrap their `test` once in `e2e/test.ts` and their specs import `test` and `expect` from there. Bare `page.clock.install()` calls are gone (the clock is already installed).

### `paddock-proc`: `ProcessId::of_reported`, `ask_outcome`; Windows `ask` runs the system's `taskkill` bounded
- New `ProcessId::of_reported(pid, started_ms, resolution_ms)`: the holder of a pid by a start another program reported (a second of slack on Linux only); `paddock_testkit_start::recorded::reported` calls it.
- New `ask_outcome(id) -> Ending` (`ask` is `ask_outcome(id) == Ending::Ended`): `Refused` says the process is the one named but did not take the request.
- Windows: the close request runs `%SystemRoot%\System32\taskkill.exe` (not found through `PATH`) with a 20 s bound.

### Pitcrew: stopping a process names it by identity (protocol 5)
- `StopProcess.started_at` is required and the process list's start times are the exact milliseconds the service read (a stop compares them to the identity it holds, within 1 ms, and `paddock_proc` compares the pid's holder again right before it signals). A process the system gives no start time for is refused with a next step; the Stop button is disabled for it. The app and the service must be the same version (protocol 4 is refused).
- Windows: Stop on a console process without a window no longer fails; when the close request is not taken, the process is ended after the stop timeout.
- A refused stop answers `badRequest`, not `busy`.

### Growth of baselines and allow lists is measured against the branch's target (ADR 0098 amendment of 2026-11-16)
- One function reads `PADDOCK_BASE_REF` (an empty value is unset): `check::baseline::target_ref` (Rust) and `targetRef` in `conformance/src/util/baseline.mjs` (JS), the run's own ref, else the variable, else `origin/main`. **The blocking baselines C53, C71, C104 and C115 stay errors and now measure growth against the branch's target instead of `origin/main`**, as do the shared allow-list readers of C121, C124, C125 and C130 (report-only checks, so a warning). CI sets it in the conformance job (`inputs.base || 'origin/main'`) and the train-gates job (`inputs.base`, the commit of main the train is built on); `./dev check --pre-push` passes the nearest of `<remote>/main` and `<remote>/train/*` that the pushed commit contains, never the remote's old tip (a second push hid growth) and never the incremental diff base, and prints it (`--dry-run` and `--json` too). In CI a target that cannot be resolved is a not-measured error (ADR 0089); locally a warning. A base list in an older format says so with its own fix (a typed reason, `Unmeasured`, never the message's words).

### `paddock-testkit`: `StandIn`, check C130
- New `paddock_testkit::StandIn` (with `Actions`, `Spawn`, `Installed`, `Invocation`) and the std-only binary `paddock-stand-in`: one stand-in
  program for the programs a test plants, on Windows too, replacing `#!/bin/sh` fixtures. It prints lines, writes files, records its calls
  (arguments with spaces and non-ASCII, chosen env vars, stdin), sleeps (bounded), starts a named grandchild, answers per argument and exits
  with a code; `npm_like` and `git_like` give the common calls the real programs' shapes. New check C130 (report-only) lists the existing
  shell fixtures in Rust tests in `conformance/c130-allow.json`. Every allow list read through the shared readers (C121, C124, C125, C130) now only shrinks: an entry or a raised `count` that the merge base lacks is one unwaivable finding (both hosts). Converted: Dyno's `smartctl` fakes, `paddock-dev`'s `df`, `git` and `heavy` fakes.

### `paddock-env`, `paddock-proc`: `RESTRICTING` and `clear_env` (ER-47, rule 84)
- New `paddock_env::RESTRICTING` (re-exported as `paddock_proc::RESTRICTING`): the variables no policy strips from a child, each with its restricting values (`RUSTUP_AUTO_INSTALL=0`, `CARGO_NET_OFFLINE=true|1`, `PADDOCK_DEV_DOWNLOAD=0`, `PADDOCK_TOOLCHAIN_FAILED=1`), and `paddock_env::{clear_env, clear_env_from, clear_env_pinned_from}`, the one function that clears a child's environment. `paddock_proc::clean_env` keeps them as the caller has them; `TestCommand` passes one only in a restricting value (a loosening `PADDOCK_DEV_DOWNLOAD=1` is dropped) and sets `RUSTUP_AUTO_INSTALL=0` when the caller's value does not restrict. Clippy forbids `Command::env_clear` elsewhere (`lint/clippy.toml` and every copy), and `std::env::set_var` / `remove_var` joined the preset.
- New `paddock_env::vars()` and `vars_skipping`: the environment as text, built on `vars_os`, which skips a variable that is not valid Unicode and warns with its name instead of panicking like `std::env::vars`. paddock-dev's `process_env` re-exports it.
- Clippy forbids `std::env::vars` in `lint/clippy.toml` and every copy (apps, tools, crates); `paddock-build`, `paddock-proc`'s test child, Debrief's collector (now depends on `paddock-env`) and paddock-dev read the environment through it.
- Debrief's launcher, plugin host and elevated child, Pitwall's engine commands and the `paddock-dev` runners clear through it. The four app no-console constructors call `paddock_proc::command`; the remaining raw flags are in `docs/known-copies.toml` (`no-console-command`).

### `paddock-testkit`: `TestCommand`, check C123
- New `paddock_testkit::TestCommand`: a `Command` that starts from an empty environment plus an allow-list (`process::allowed_names()`), with a private `HOME` and temp folder, a curated `PATH` and `path_first`, `cargo_target_dir` and `into_parts`. Every test that starts `./dev`, `cargo` or `node` uses it (ADR 0100); check C123 (report-only) flags any other way.
- `paddock_env::command::{command, CREATE_NO_WINDOW}`: the canonical constructor a program is started from, moved from `paddock-proc` (which re-exports it, so `paddock_proc::command` callers are unchanged); `TestCommand` builds on it instead of its own `Command::new` and Windows flag, and starts through `paddock_testkit::exe`'s `ETXTBSY` retry (ADR 0100, "How `TestCommand` and `paddock_proc::command` relate").
- `paddock-dev`: a named `ENGINEERING_RULES` is the only place the sibling `heavy.sh` lookup reads.

### `@decryp7/paddock-ui`: `shell/contributions`, the contribution registry without the root or Material
- New entry `@decryp7/paddock-ui/shell/contributions`: `define*`, `provideContributions`, `provideContributionKinds`, `SHELL_CONTRIBUTIONS`, the
  registry, `ShellContext`, the command service, the keys, `msg` and the lazy parts. It imports neither `@decryp7/paddock-ui` nor
  `@angular/material`, so a window that only declares contributions no longer pulls the root's `@angular/material/menu` into first paint
  (Debrief M1: main window JS 1242.5 to 1189.4 kB, Material 56.4 to 14.5 kB). Use it where the registry is all you need.
- New entry `@decryp7/paddock-ui/shell/generated`: the wire types of the shell core (`SHELL_COMMANDS`, dialog kinds and wire types), which
  `shell/contributions` uses. `@decryp7/paddock-ui/shell` still exports everything it did, now by re-export, so no import breaks.
- Added to the public API: `describeError` (was the internal `describe`), exported by `shell/contributions` and so by `shell`.
- Dyno, Pitwall and the shell and workbench demos import the registry from `shell/contributions` where that is all a file uses. Measurements: docs/benchmarks.md.
### `paddock-proc`: `run_waited`, a bounded run whose output is not read (docs/plans/ci-in-rust.md)
- New `paddock_proc::run_waited(cmd, timeout, Sink)`: runs a program to completion with its output inherited (`Sink::Inherit`)
  or written to a file (`Sink::File`), standard input closed, the child leading its own process group. At the timeout the
  whole tree is ended by identity (ADR 0033) and the outcome is `Outcome::TimedOut`; a server the program started and left
  running after it exited on its own is not touched. For programs whose pipe would never close (`sccache --start-server`) or
  whose output a CI log should show live (`apt-get`). Additive: no existing function changes.

### `paddock-testkit-start`: the wait for a started program (ADR 0071 WP-1)
- New crate `paddock-testkit-start` (a dev-dependency). It started as `paddock-testkit`'s `start` feature, but an optional
  dependency of the kit on `paddock-proc`, whose tests use the kit, made a publish cycle (ci.yml 7989), so the wait is its
  own crate and the kit depends on nothing of `paddock-proc`. `wait_ready_or_exit(child, what, probe)` returns
  `StartOutcome::Ready(value)` as soon as the probe gives one or `StartOutcome::Exited(ExitInfo)` as soon as the program ended,
  judged by `paddock_proc::StartWatch` (one "ready or exit" in the family) with `PATIENCE`, under which only the wall-clock
  `HANG_GUARD` ends a wait; that end panics as a hang, naming the pid and whether the process is alive, stopped or gone. Also
  `try_wait_ready_or_exit` (returns `HangGuardExpired`), `wait_exit`, the `Started` trait (`std::process::Child`, a
  `ProcessId`, `Logged`: a child whose error output goes to a file and comes back in the `ExitInfo`), `warm_first_start` and
  `warm_first_starts` (over `paddock_proc::warm_up`), and a note on stderr every 10 s of a long wait. Not built: the async form
  (no user yet).
- New `Progress::follow(look)`: ticks whenever a level that work shows (rows committed, bytes read) changes, until `look` says
  it is done; inside `guarded`, a slow job that keeps changing a counter passes, one that stands still is a stall.

### `paddock-secrets`: `write_owner_only`, the secret-file writer for any trust-bearing file (ADR 0092 WP-0)
- New `paddock_secrets::write_owner_only(path, bytes)`: the mechanism of `SecretFile::write` for a file that is not a secret
  value (Pitwall's `apps.json`, the access list). The folder is made private or refused, then a unique temporary file is
  created new and owner-only (0600 and no link followed on Unix; a protected DACL with no sharing on Windows), flushed and
  renamed over the target. No backup copy. `SecretFile::write` now calls it, so there is one implementation.
- New `paddock_secrets::read_owner_only(path, max)`, its read twin: opens without following a link or reparse point and checks
  the open handle (regular file, owner, no group or other bits or a DACL entry for anyone else, one name; on Windows also the
  folder's access list), reads at most `max` bytes. `None` when there is no file; a refusal names the file and the next step.
- New `paddock_secrets::random_token(bytes)` (lowercase hex of 1 to 64 OS random bytes; fails closed, no stand-in) and
  `random_token_with` (an injected source for tests). `paddock-secrets` gains the `getrandom` dependency.

### `paddock-pitwall`: the pairing poll carries its token (ADR 0092)
- Breaking (before v1): `Pairing` gains `poll_token` (the `pollToken` of Pitwall's answer to `POST /x/v1/pair`; an answer
  without a usable one is a `Protocol` error) and `Client::poll_pairing(pairing_id, poll_token)` sends it in the
  `X-Pitwall-Pair-Token` header. Pitwall answers `denied` to a poll without its request's token, so the guessable id alone no
  longer takes the key. The fake server (`testing`) behaves the same. Debrief's own client does the same in this change.

### `paddock-env`: `dev_override`, the development-only environment override (ADR 0073 WP-S)
- New `paddock_env::dev_override`: `decide(debug, value)` (pure; empty is unset), `resolve(debug, name, value)` (a set variable is ignored in a release build and logged once per name, never its value; a poisoned lock still answers), `from_environment(debug, name)`, `warn_ignored(name)` and the `dev_override!(NAME)` macro. The build mode is `cfg!(debug_assertions)` of the calling crate (the macro expands it there), not of `paddock-env`, so a per-package profile override or a prebuilt copy cannot make a release app honour the variable.
- Adopted in the same change: Debrief (`debrief_ipc::dev_env` removed; the store worker in the app and CLI and the plugins lookup use it), Dyno (`agent_override` removed; `DYNO_AGENT_BIN` now logs the ignored name too) and Debrief's chromium-driver (its own log-once removed). Register: `dev-env-override` is built, its three copies are gone.

### `paddock-cli`: `Outcome` and `Verdict`, exit codes 6 and 7 (ADR 0089, WP-0 and WP-1)
- New `paddock_cli::outcome`: `Outcome` (`Clean`, `NotApplicable`, `Findings`, `NotMeasured`, `CheckBroken`; no `bool`, `Result` or default conversion), `Verdict::of(outcomes, &Optional, &Run)` with the precedence `CheckBroken` 7, failing findings 5, `NotMeasured` 6, clean 0 (report-only findings never mask a missing measurement; an empty run and `NotApplicable` in a whole-tree run are not measured), `Optional::parse` for `docs/optional-measurements.toml` (leg, OS, expiry, `measured_on` in release runs) and `RunKind::detect`. `Verdict` writes JSON and a `Table`.
- `Exit` gains `NotMeasured = 6` and `CheckBroken = 7`; the existing codes are unchanged.
- Conformance (JS host): a check that crashes, throws a non-Error, returns no list or returns a malformed finding (or an unknown severity) is an unwaivable error, so a `path = "*"` waiver can no longer hide it, and a waiver for such a check is not reported as stale. The CLI exits 7 for a broken check and 6 for one that did not look (new `conformance/src/outcome.mjs`); findings still exit 1.

### `paddock-env`: `PrivateDir` and `PrivateFile`, trust-bearing files made owner-only (ADR 0092 WP-1)
- New `paddock_env::private::{PrivateDir, PrivateFile}` (the module is now public; the existing fallback-folder items keep
  their names and are still re-exported at the crate root). A folder or file is owner-only from the moment it exists, with no
  chmod or ACL call afterwards: Unix `mkdirat(0700)` plus `fchmod` on the new handle, files `O_CREAT | O_EXCL | O_NOFOLLOW`
  0600; Windows `NtCreateFile` relative to the held parent handle (`RootDirectory`) with the descriptor
  `O:<user SID>D:P(A;OICI;FA;;;<user SID>)(A;OICI;FA;;;SY)` in the creating call, no file sharing, not content-indexed.
  Every later step (create a child, write, replace, read, remove) is relative to the held handle, so an ancestor replaced
  afterwards changes which path names the folder, not what the handle refers to.
- `PrivateDir::create_all`, `open` (with `Links`), `child`, `write_atomic` (unique exclusive temp file, fsync, rename inside
  the held folder), `open_file`, `read` (bounded), `remove_file`; typed `PrivateError` with a fix-it message per OS.
- The folder and its parent are checked from handles: owner, group or other write (Unix, plus macOS extended ACLs through
  `acl_get_fd_np`), the DACL with an entry for another principal and a reparse point refused (Windows); another account that
  could rename or replace the folder (a writable parent, `FILE_DELETE_CHILD` for others) is refused too. An existing folder
  open to others is refused and left as it was; nothing is tightened.
- `Refusal` gains `OpenToOthersAcl { who }`, `OtherOwnerAccount { who }`, `NotAFile` and `Parent(..)`. Nothing adopts the type
  yet (later work packages of ADR 0092 move the copies onto it).
- Review round: two creators racing to make the same new folder both succeed; `create_all_as` and `open_as` exist only with
  the `test-support` feature; each `Refusal` has its own fix-it sentence, `PrivateError::reason` names no path, and a Windows
  reparse point is `Refusal::ReparsePoint`; the macOS ACL check refuses only write-type entries for others on a folder (any
  right on a file) and names the principal; a Windows replace works while a reader holds the file (`FILE_SHARE_DELETE`) and
  falls back to `FileRenameInformation` on a system without the Ex class.
- Second review round: on macOS a folder ACL entry for another principal that new files or folders inherit (`file_inherit` or
  `directory_inherit`, with or without `only_inherit`) is refused with every right, because it would make each file written
  there readable; the refusal names the inherited entry and the advice says how to remove it. The Windows rename also falls
  back on `STATUS_INVALID_INFO_CLASS`, `STATUS_NOT_SUPPORTED` and `STATUS_INVALID_DEVICE_REQUEST`.
- Third round: the macOS ACL of a folder's parent is judged by the parent rule only (an entry that lets others delete a child, change
  its permissions or take it over refuses, wrapped as a parent refusal; a read entry that is inherited does not); the ACL
  refusal wording is "grants access to ..."; `paddock-ipc`'s peer-facts test no longer expects the primary gid in the
  supplementary group list (it fails under `setpriv --clear-groups`).

### Pitwall chat: the eight P2s of the security review (WP-11, ADR 0023)
- The approval card shows an action's arguments in full (the box scrolls) and, under Details, what the tool says it does
  (`ApprovalNeeded.description`, cleaned by Rust). A call that ran can be opened on its card to show the arguments it was
  sent and the result the model read (`ToolStarted.input`, `ToolFinished.output`; paddock-ui assistant wire types regenerated).
- `AssistantTool::argument_problem` (new, defaults to the small check) runs before the approval policy; Pitwall's MCP tools
  validate against the whole schema with `paddock_mcp::schema::validate`, so a call that fails never reaches a card (ADR 0023
  Decision 9).
- The approval book is a `VersionedFile` (owner-only, atomic, backup, a newer file never overwritten) instead of a hand-rolled
  write (rule 55). The approval fingerprint now covers the server's whole description and its MCP `title`
  (`pitwall_core::approvals::fingerprint` takes the title): every remembered Always allow asks again once.
- Logs carry only the argument names the schema declares, with a count of the others (`other_args=`); names from outside
  (tool, server, argument names, the tool named over IPC) are escaped so they cannot forge a log line (ER-27).
- ADR 0023 records two deviations for 1.1: the per-chat tool chooser and the quarter-of-context result cap are not built.

### `paddock-diag`: a Performance section in the diagnostics bundle (user decision 2026-11-11)
- New `paddock_diag::perf`: the `PerformanceSection` adds `performance.json` (versioned, `schema` 1) and `performance-summary.txt` to a report: startup phases with durations, the 50 slowest operations of the last 24 hours (name, phase, duration, age in seconds) and machine facts (processor model and cores, memory total and available in MiB, SSD/HDD type and free space of the data folder's volume, OS version, load average; no machine name, user name or serial number). No tracing; the format follows the startup and summary views of VS Code, Chrome and Windows Performance Recorder.
- The recorder apps call: `perf::init(data_dir)` (once; reads the ring the last run left), `perf::startup_phase(name)`, `perf::record(op, duration)`, `perf::record_phase(op, phase, duration)`, `perf::record_job(kind, outcome, duration)` and the `perf::time(op)` guard, with `perf::flush_in_background()` after a record that returned `true` and `perf::flush()` at exit, then `PerformanceSection::new()` in the report's sections. Operation, phase and startup names are `&'static str`, so a file name or query text cannot be passed. Bounded and cheap: a ring of 50 entries, at most 64 startup phases, and a call shorter than the ring's shortest (while the ring is full of live entries) costs one atomic read and one clock read. The ring is saved atomically as `performance-ring.json` in the data folder, one flush at a time; a damaged, oversized or foreign file is replaced and never stops the app.
- No user content: names are identifiers (letters, digits and `. _ : -`, at most 48 characters); anything else, in a call or in a ring file read back, becomes `invalid-name`.
- The JSON writes no number of 13 or more digits (RFC 3339 times, ages in seconds, sizes in MiB, durations capped at 12 digits): the text redactor masks a Luhn-valid run of 13 digits as a card number and broke the file about one time in ten.
- The floor that turns away short operations counts only entries of the last 24 hours, so a day after a slow session short operations are recorded again.
- Pitwall is the first app wired (startup phases, finished jobs by kind and outcome saved off the job thread, a flush at exit, the section). `paddock-diag` depends on `sysinfo` 0.40 (one version in every lockfile).

### `paddock-files`: `open::reveal`, `open_default` and `open_at_line` return a `Result` (ADR 0021 amendment 2026-11-11)
- They return `Result<Invocation, NotPlain>` instead of an `Invocation`, and `open_at_line` takes the `Os` first. A Windows
  path that has no plain spelling (a volume without a drive letter, over 259 UTF-16 units, an unsafe name) is refused with its
  cause and next step instead of being handed to Explorer or the editor with the `\\?\` prefix. `Files` maps the refusal to a
  `CommandError` with a hint. Off Windows the path is passed through unchanged, so a name that is not text still opens.
- `open::plain_path` is gone (it kept the prefix past 259 units); `paddock_env::winpath::for_tools_native` is the door.

### `paddock-proc`: `Supervised::exit_status`; Spotter's browser start ends on ready or exit (ADR 0071)
- New `Supervised::exit_status`: the status of a child that has ended, without taking the child, so the tree is still ended
  by `kill` or `terminate` afterwards (`wait` forgets the tree).
- `spotter-render`: the browser start guard is `LaunchOptions::start_limit` (default 20 s); a failed start names the exit
  status or the pid and the browser's stderr; the real-browser tests wait on the browser being alive (a 120 s guard).

### Pitwall: no test double or test switch in the shipped build (ADR 0073, rule 73, WP-P)
- Removes P1 to P6 of ADR 0073's Pitwall survey; the register and the shared crates follow.
- `pitwall-server` no longer knows `--fake-engine`, `--die-after-ms` or `--ready-when` (it answers `unknown option`, exit 2). The fake OpenAI-compatible engine is the `pitwall-fake-engine` bin of the same package, built only with the `test-support` feature, which only the package's self dev-dependency enables; the `fake_engine` module is behind `cfg(any(test, feature = "test-support"))`. The tests start it through `CARGO_BIN_EXE_pitwall-fake-engine`, and the host-cleanup process pattern follows the new name.
- In `pitwall-app`, the scripted server `server_client::fake` and the fixed admin key `StaticKeys` are behind the same gate and the same self dev-dependency.
- Checks: `tests/shipped_binary.rs` (the shipped binary refuses the three flags; a control shows `--version` is accepted) and `scripts/ci/shipped-no-test-support.test.mjs` (`cargo tree --workspace -e normal` has no `test-support`; the dev graph does, so the probe can see it).


### `paddock-proc`: supervised children end when their owner is killed (Unix; ADR 0076 amendment 2026-11-09)
- New `paddock_proc::guardian`: one guardian process per owner (this executable run again, started on the first guarded
  child) and one keeper (`/bin/cat`) per child's process group. When the owner dies without ending a child (a SIGKILL, a
  crash), the guardian ends every group still registered (after checking its keeper by identity, rule 53), removes the
  folders they were given and writes a line per step to its log (`PADDOCK_PROC_GUARDIAN_LOG`, else `set_log`, else the
  user's log folder; opened with `O_NOFOLLOW`, mode 0600, only in a folder of this user that nobody else can write to). N
  guarded children cost N + 1 processes and about 0.2 to 0.35 ms each.
- The guardian obeys only its owner: its parent, by pid and start time, running the same executable, on a pipe (on Linux
  one the owner holds). It removes only a canonical folder that holds the owner's marker (`.paddock-proc-guardian`), takes
  only whole lines (one write each, newline-terminated, length-checked), and is off for root.
- A binary opts in with `paddock_proc::guardian::run_if_requested();` first thing in `main` (a test binary with
  `enable_in_test_binary(entry)`); one that does not logs once that the guard is off. Conformance check C79 lists the
  mains that reach `paddock-proc` and do not call it first in `main` yet (`ADOPTING`, which only shrinks; `[[bin]] path`
  included, `#![no_main]` fuzz targets skipped; an `async` or `#[tokio::main]` main is refused: call it from a plain
  `fn main`). The guardian never removes the home folder, its ancestors or a path of two components or fewer.
- New `Supervised::spawn_owning_folder(cmd, cap, folder)`; `ProcessId::may_be_alive` (false only when the OS proved the
  process gone: **`Unknown` counts as alive**) and `StartTime::is_near` (start times within the clock's slack, for decisions
  that err towards "still there"; kills still compare exactly).
- `paddock-proc`: the three-valued look at a process. New `Presence` (`Running`, `Gone`, `Unknown` when the process table or
  the holder's start time cannot be read; `Presence::may_be_alive` counts `Unknown` as alive), `ProcessId::presence`,
  `ProcessId::presence_near` (start time compared within the clock's slack) and `ProcessId::recorded_presence(pid,
  written_ms)` (the holder must have started no later than the record). Code that deletes something on "gone" (a profile
  folder, a discovery or lock file) uses these, so an unreadable process table removes nothing; `is_alive` keeps `Unknown`
  as not running, for code that ends or waits for a process (ADR 0081).
- New `paddock_proc::guardian::serve_if_guardian()`: the entry a test binary's guardian test function calls (and nothing
  else). It serves only in the guardian process (`PADDOCK_PROC_GUARDIAN=1`) and never touches the guardian hook. Test
  binaries use it instead of `run_if_requested`: that call also marks the process as one that runs the guardian with no
  arguments, so after the entry ran as a plain test every supervised launch started the guardian as the whole test binary,
  which re-ran every test, wrote its log in the user's log folder and left its children running when it ended. Used by the
  `paddock-proc` and `paddock-chromium` test binaries (unit and `real_browser`). The `paddock-chromium` fake browser also
  ends when its launcher is gone (the launcher's pid comes from its start script), so a killed run leaves none.
- `paddock-chromium`: throwaway profiles go with an orphaned browser, are named `chromium-<pid>-s<start µs>-...`, and each
  throwaway launch sweeps profiles whose owner is gone (by pid and start time, within the slack).

### `@decryp7/paddock-ui`: a failed read ends on its own in every shell store (ADR 0058)
- Fixed: after one failed read (an engine or agent restarting at start), the Activity, Settings, service-health, notifications, notification channels, AI access (MCP), problem report and updates stores kept "could not be read" for good, even when events later brought data; the set-up, storage, packs, Pitwall, recent files and service stores cleared it only when an event happened to come. Each now reads again on its own while in error (after 2 s, 4 s and 8 s, then every 15 s), keeps the error up without a loading flash until a read succeeds, and ends the error when an event or a command's reply brings the whole state, or re-reads when an event brings a part (at most one read at a time; after a failed re-read, events start the next one only after 10 s).
- New in `@decryp7/paddock-ui/shell/store`: `ReadPolicy`, `READ_RETRY_CLOCK` (`ReadRetryClock`: `now`, `after`), `READ_RETRY_BACKOFF_MS`, `READ_RETRY_STEADY_MS`, `READ_RETRY_EVENT_SPACING_MS`, and the types `ReadSpec`, `Reads`, `ReadControl`. A store declaring `{ retry: true }` declares its read once with `store._reads.define({ read, apply, message, quiet?, eventSpacingMs? })` and calls `load`, `event` and `received` on the handle.
- Breaking (before v1): `withRequestStatus` takes a required `ReadPolicy` (`{ retry: true, clock? }`, `{ retry: false, kind: 'permanent', why }` or `{ retry: false, kind: 'temporary', why, until }`; new conformance check C98 fails a temporary opt-out whose `until` date has passed). `JobsStore` runs on the shared mechanism with `JOBS_CLOCK` (behaviour unchanged); its internal `JOBS_RETRY_BACKOFF_MS` and `JOBS_RETRY_STEADY_MS` are gone. The workbench assistant and the live feed declare `retry: false` until they adopt it. Debrief keeps its own feature.
- `request-status-stores.spec.ts` checks every store that uses `withRequestStatus` in `ui/projects/paddock-ui`: a row per file, the policy of every call, the kind and a reason of each opt-out (and an `until` date for a temporary one), no `setLoading`/`setLoaded` import (also aliased), namespace import or `requestStatus` patch in a retrying store, and for `retry: true` the self-retry, the event path and the destroy guard.
- A re-read that hangs no longer ends the retrying (a stale one blocks nothing; a timer that finds the current one running arms the next delay), and `received()` drops an older quiet read even while loaded. The Jobs store of Dyno 1.1.0 has the first flaw; it is fixed by this move.

### `paddock-ipc`: every refused handshake says why

- A host that cannot start a client's handshake (no file descriptor or thread left for it) answers with a `busy` refusal that names the
  cause ("the host cannot take a connection now (Too many open files ...); try again later") instead of closing the stream, which the
  client read as "the host closed the connection during the handshake" (CI run 7763). A first frame that is not a valid hello gets an
  `invalid` refusal; a client now reads both as `IpcError::Remote`. A client that leaves or stays silent still gets nothing.
- A Unix listener keeps one file descriptor in reserve: when an accept fails for lack of descriptors, `Host::accept` and a `LinkServer`'s
  accept thread accept the waiting client on it and answer `busy` (Linux queued that client until its own 10 s limit while the host
  failed the same accept every 50 ms). The reserve is given up only while a client is waiting: Linux fails an accept with EMFILE with
  nobody connecting. A `LinkServer` also answers `busy` when it cannot start a client's handshake thread, and pauses 50 ms after a
  failed accept instead of retrying in a tight loop. macOS drops such a client inside the failed accept.
- These are the ADR 0072 stopgap for I7, to be absorbed by M3/M4; `invalid` is a stopgap code that M3 maps to `protocol`.

### `@decryp7/paddock-ui/widgets`: the chooser names a row as the app describes it
- New input `describe` on `pd-widget-chooser`: `(placement) => { title, summary, icon? } | null`. A row the app describes shows that title, summary and icon instead of its kind's, in the row, its grip, its menu, the Undo message and the announcements; `null` keeps the kind's. Dyno names a menu-bar item that draws one picture by its metric ("Download", with the network icon).

### `@decryp7/paddock-ui/shell/menu`: the key platform follows the shell's `data-platform`
- `currentOs` and `currentPlatform` (and so `KEY_PLATFORM`'s default) read `data-platform` on `<html>` first (set by Rust before the page boots, or by an app's browser mock for another OS), then the user agent. The widget chooser's keyboard hint says Alt on Windows and Linux and Option on macOS also in a browser mock of another OS.

### `paddock-widgets`: an edit that changes a placement's kind in place
- New `Edit::ChangeKind { id, widget }` (wire `changeKind`): the placement keeps its id and its place, so whatever an app keys on the id (Dyno's tray icon identity and its pinned position) survives a change of kind. A span the new kind does not allow becomes its first; on a grid surface a rectangle the new kind does not allow is refused ("resize it first"). The kind's limits are checked as for an add; undo restores the old kind. `Replace` still keeps the kind. Additive on the wire; the generated `Edit` type of `@decryp7/paddock-ui/widgets` gains the variant.
### CI contract: `hostRustChecks` (Dyno ADR 0033, WP-1b)

- New field `hostRustChecks` in `paddock.ci.json` (`app-gates` input `host-rust-checks`, matrix key `host_rust_checks`): commands that run on the Windows and
  macOS legs after the Rust step, only with the Rust half, for a check that needs a build the tests do not make (a non-test `cargo check`:
  `nextest` and `clippy --all-targets` unify dev-dependency features in). Dyno uses it for `cargo check --locked --lib --bins` of the packages
  that link `dyno-platform`, and runs the same line on Linux as `rustChecks`.

### `paddock-power`: the doubles exist only for tests (Dyno ADR 0033, D2)

- `FakePower` and `FakeEvents` are behind `cfg(any(test, feature = "test-support"))`; a consumer enables `test-support` in `[dev-dependencies]` only.
  Breaking: a normal dependency can no longer name them. The crate's own `tests/it` has a self dev-dependency for it. `paddock-secrets`:
  `MemorySecrets` stays public (the workbench demo uses it in production); its doc now says it is an ephemeral store, not only a test double.

### Tooling train 3: `tools/heavy`, `tools/wiki`, ADR 0022 amendment and ADR 0051

- Landed: `tools/heavy` (the Rust heavy-step lock), `tools/wiki` (the wiki CLI), the ADR 0022 amendment and the `paddock-tools` ADR 0051.
- Shared change, declared: `crates/.config/hakari.toml` `[traversal-excludes]` now lists the gtk-rs `-sys` crates (`gtk-sys`, `gdk-sys`,
  `gio-sys`, `glib-sys`, `gobject-sys`, `pango-sys`, `cairo-sys-rs`, `gdk-pixbuf-sys`, `atk-sys`), so `paddock-workspace-hack` no longer pulls
  GTK into `paddock-proc` on x86_64 Linux; the hack and the lockfiles (crates, the apps, the three tools) were regenerated. These came in with
  commit bbe024543 ("fix(wiki): mask the --flag=value form ..."), whose message names only the wiki parts. The tools job checks that the wiki and
  heavy builds contain no GTK `-sys` crate.
- `tools/paddock-dev` tests no longer depend on the checkout being a plain clone: the CLI tests build their own repositories, and the
  `inputs.txt` test reads cargo metadata for the host platform only.

### `paddock-limits` (new): limits that explain themselves and replies that report what they left out

- A new shared crate (ADR 0019, Debrief ADR 0065; plan 1.4 and B1), a leaf (serde; ts-rs behind `ts`): `LimitId`, `Quantity` with units, `Scope`,
  `SettingPath`, the registry type (`LimitRow`, `Registry::check`, `LimitId::register`), `LimitExceeded` with its message generated from the type
  (`message`, and `message_with` over `SettingLabels`), `Bounded<T>` / `Cut` / `Total` / `Selection` / `FieldPath` / `CutRow<S>` with checked
  constructors and wire (JSON or another self-describing format; not postcard), and the request-side `Limit`, `Page`, `Buckets`.
  A page over a stale total never panics and never hides missing rows: the total is unknown.
- `paddock-testkit::limits`: `limit_cases!` (one `#[test]` per limit, stop and cut forms, and a test that the cases and the registry's rows are the same
  set), `limit_case!`, `assert_cases_match`.

### Limits adopted (package 1.4b): breaking and added public shapes

- `paddock-jobs`: `JobError::Limit` is `Limit { limit, message }` (the message is what a person reads, built where the registry is known);
  `JobState::Failed` is now `Failed { message, limit }` and `wire::WireState::Failed(String)` is now
  `Failed { message, limit: Option<LimitExceeded> }` (`limit` is a type, kept on the wire as postcard, so it is not skipped when absent).
  `JobError::Limit(LimitExceeded)` is new; a job that a limit stopped keeps the limit.
- `paddock-archive`: `ArchiveError::Limit(LimitExceeded)` is new (converts to `JobError::Limit`); the archive limits are registry rows.
- `paddock-plugin-host`: `HostError::Limit { plugin, limit }` is new (the text starts with the plugin).
- `paddock-limits`: `LimitExceeded::for_person(registry)` is the message without the dotted id; the testkit's stop cases take `reached = ...`.
- `paddock-health`: `Cause::from_limit` suggests a cap of at least 1 MiB and at most the row's maximum, and none at the maximum.
- `paddock-ipc`: `IpcError::limit()` is new (`TooLarge` and `ReplyTooLarge` are the frame row).
- `paddock-net`: `limit()` on `NetError`; `NetError::TooManyRedirects` is now `TooManyRedirects(u32)` and carries the number the policy
  allowed; `DEFAULT_REDIRECTS` (5) is new and is the default of `Policy` and of the row `net.redirects`.
- `paddock-download`: `limit()` on `DownloadError`; `DownloadError::ReplyTooLarge { size, limit }` is new for a small GET (`Fetch`, row
  `download.fetch_size`, 16 MiB), `TooLarge` stays the file's (row `download.size`, 64 GiB); `DEFAULT_MAX_BYTES` and `DEFAULT_FETCH_BYTES` are new.
- `paddock-updater`, `paddock-view`: `limit()` on `UpdateError` and on the view's errors (`TooManyRows` and the others).
- `paddock-health`: `Cause::from_limit` builds a health cause from a `LimitExceeded` (code `limit.<id>`).
- `paddock-shell`: `Builder::limits(Registry)` registers the app's own rows so their `LimitId`s decode from the wire (idempotent); the shared
  crates' registries are registered by `Builder::new`.
- `paddock-ui`: `SuLimitExceeded` and `SuQuantity` (the UI shape of a limit and its quantity, generated from `paddock-limits`) are exported;
  `JobState` `failed` carries the optional `limit`.
- Dyno: `PROTOCOL_VERSION` is 5 (was 4 in 1.1.0), because `WireState::Failed` changed inside `Message::Job` and `Reply::Job`.
### `paddock-ui`: the tray popover draws its own footer (Open <app> and the more-actions menu)
- `<pd-tray-popover>` gains `primaryLabel` (the one primary action, drawn as a filled Material button with an arrow, right-aligned; `primary` emits on click), `menu` (a `SuTrayMenuEntry[]` model: items with `id`, `label`, an optional `icon` registered with `MatIconRegistry`, an optional `keyHint` and `disabled`, and separators; the ⋯ button and its Material menu above it, `menuAction` emits the chosen id) and `menuLabel` (the ⋯ button's name and tooltip, default "More actions", message `pd.trayPopover.more`). Separators at either end or doubled are dropped; no ⋯ button while the menu has no item. The ⋯ button is tinted and ringed while its menu is open, and the menu keeps 6 px clear of it. `[slot=footer]` content stays at the start of the footer. New exports: `SuTrayMenuEntry`, `SuTrayMenuItem`, `SuTrayMenuSeparator`.
- The menu is typed by the app's ids: `SuTrayMenuItem<Id>`, `SuTrayMenuEntry<Id>` and `SuTrayPopover<Id>` (inferred from `menu`), so `menuAction` emits `Id` and an app's handler can be exhaustive. When any item has an icon, an item without one keeps a blank gutter so the labels align. The menu keeps 6 px clear of the button above or below it.
- New glyph `pd:arrow-right`.
- Dyno, Pitwall and Spotter use it and drop their own footers; the register's `tray-popover-footer` entry is removed. Pitwall's menu icons are 16 px and its ⋯ button shows the open state, as Dyno's did; Spotter's Open Spotter gains the arrow and the family button height, and Spotter now loads the shared Material theme and `@angular/localize`.

### `paddock-service`: the app's own login item per OS, the first run and the old launch agent are shared (from Dyno)
- New `login::AppItem` (an app's login item described once: name, XDG file stem, `Run` value, arguments) with `for_this_os` (`MainAppItem` on macOS, `UserRunEntry` on Windows, `XdgAutostart` elsewhere; the app passes its executable, its environment and the `System`), `xdg` and `windows_run`; `login::xdg_config_dir` (an absolute `$XDG_CONFIG_HOME`, else `~/.config`); `login::UnavailableItem` (refuses every change with its reason).
- New `login::apply_first_run_with` and `login::FirstRun`: the first sight of the settings with the switch on and no `FirstRunMarker` registers once; an off switch only leaves the marker; a failure leaves none.
- New `login::LegacyLaunchAgent` and `login::LegacyPlist`: recognises exactly the `~/Library/LaunchAgents/<App>.plist` that `tauri-plugin-autostart` wrote, deletes only that file and registers the new item in its place (`migrate`).
- Moved from Dyno (`login.rs`, `login_item.rs`), which now uses them; Dyno's behaviour is unchanged. The register's two Dyno copies of `launch-at-login` are removed.

### `paddock-assistant` and `workbench/assistant`: the composer's attachments, push-to-talk and context meter (ADR 0023 WP-4b)
- `Assistant::context(conversation_id)` and the command `assistant_context`: how full the model's context is (`ContextUse`: tokens used, the model's window, whether the count is the engine's own or an estimate, and a `ContextLevel` of `unknown`, `ok`, `high` from 80 %, `full`). After a turn of this session the count is the engine's for the last model call (prompt plus answer, tool definitions included); otherwise about four characters per token over the system prompt, the tools offered and the history the model reads. `context_level`, `estimate_tokens`, `HIGH_PERCENT`. Additive; the TypeScript and `paddock-workbench`'s command list and permissions are regenerated. `ASSISTANT_LIMITS.attachments` (16).
- `AssistantBackend.context(id)` (default: `null`, no meter), implemented by `TauriAssistantBackend` and `MemoryAssistantBackend`; `parseContext`.
- Two optional ports beside `AssistantBackend`: `AssistantAttachments` (`rules`, `add`, `chipOf`; new types `AttachSource`, `AttachRules`, `AttachmentChip`, `attachmentChip`) gives `<pd-assistant>` an attach button, paste and drop, the file chips of the next question (removable) and of each sent question; `AssistantSpeech` (`start`, `finish`, `cancel`, `listen` with `SpeechState`) gives it a push-to-talk button whose transcript lands in the question, with the engine's elapsed time, and Escape to throw a recording away. Without them nothing changes. `MemoryAssistantAttachments` and `MemoryAssistantSpeech` for demos and tests.
- `<pd-assistant>` shows the meter in the composer ("About 1.2k of 8.2k tokens", amber from `high`, red at `full` with a note and New conversation).
- Fixed: the pane dropped the engine's `phase` events at the wire edge (`parseEnvelope`), so a real app never showed "Loading the model…"; only the memory backend did.
- New glyphs `paperclip` and `mic`.
- Review round 1 and the user's decision of 2026-11-08 (nothing is dropped silently): `Assistant::context(id, pending)` counts attachments through the new `AssistantConfig::attachment_tokens` hook (history and the files waiting in the composer; `assistant_context` takes `attachments`); `ContextUse` gains `reserveTokens`, and `limitTokens` is now the room for the conversation (the window less `Budgets::max_answer_tokens`); `Assistant::send` refuses in words a question that would not fit, before anything is kept or sent. `history_chars = usize::MAX` sends the whole conversation (Pitwall does).
- The pane: the meter is a `role="meter"` with its level in words and a glyph ("6.9k of 7.2k tokens · close to the limit", "Full: over by 132 of 7.2k tokens"); Send is off at full (the note is its reason) and while recording or transcribing; the full note says "Start a new chat"; refusals are one banner (glyph, words, Dismiss); `AssistantAttachments.remove` hears a file taken off the question; a long file tray scrolls; `MemoryAssistantBackend`'s `reply` answers plain questions only (the slash scripts stay); `MemoryAssistantSpeech.hold`/`release`.
- `.pd-btn--primary:disabled` keeps a faint `border-strong` outline instead of the control border, so it no longer reads as an enabled secondary button (design guide §8).
- Review round 2: with a bounded `history_chars` the meter and the check before sending estimate over the trimmed history (the last measured count only when the whole conversation is sent). The pane: files that fill a new chat, or tip one that fits, say "These files are too long for the model. Remove a file." with no Start a new chat; the early size refusal ends with the engine's "Attach a smaller file, or paste the part that matters."; in a pane under `ASSISTANT_SHORT_PANE_PX` (440 px, the pane's own height, exported for hosts) the files tray folds to two rows behind an "N files" chip, the question box is two lines and the empty state drops its icon; the log takes 120 px before the rest grows and gives way first in a short pane, down to a 56 px floor; a files tray that scrolls fades at its foot; the drop hint sits on a pill. `MemoryAssistantOptions` gains `reserveTokens` (default 1024) and `attachmentTokens`, and `MemoryAssistantAttachments.tokensOf` gives it the files' sizes (about four bytes a token). `.pd-btn--primary:disabled` keeps its `border-strong` outline and shows its label in subtle text at 75 % (3:1 or better).

### `paddock-assistant` and `workbench/assistant`: "Don't save this chat" (ADR 0023 Decision 3, WP-3b)
- `SendRequest.save` (optional, default `true`): whether the conversation a question starts is saved. It reaches the port as the new `Conversations::create_saved(first, save)`, whose default calls `create`, so a store that keeps every conversation one way is unchanged. Additive; the TypeScript is regenerated.
- `ConversationStore::adopt` takes a conversation in with its id (a chat moved between saved and unsaved); it refuses an id it holds and a conversation without a question.
- Public for any store: `conversation_title`, `StoredMessage::bounded` and `history_of` (what the model reads; `ConversationStore::history` uses it).
- `Overflow` and `ConversationStore::with_overflow`: `EvictOldest` (the default, unchanged) or `Refuse`, which never drops a conversation or a message to make room and refuses in words instead. New port method `Conversations::admits(conversation_id, save)` (default: admits everything); `Assistant::send` asks it first and refuses a question the store cannot take (`AssistantError::Invalid` with the store's words) before anything is kept or a turn starts. Only the workbench demo uses the evicting default.
- Fixed: a question the engine refuses no longer leaves its words as the pane's heading; a new conversation is "New conversation" again.
- `<pd-assistant>` gains the `activeChange` output (the open conversation's id, `null` for a new one), so a host keeps per-chat state beside the pane.

### `paddock-assistant`: the conversation store is a port, with a store in memory (ADR 0023 WP-2b)
- New `Conversations` trait (summaries, get, create, append, delete, history, `take_problem` defaulting to none); `ConversationStore` implements it. `Assistant::with_conversations` takes any implementation; `Assistant::new` is unchanged.
- `ConversationStore::in_memory` and `in_memory_with`: the same bounds, nothing ever written (a chat the user does not save leaves no file, even after a crash); `is_saved` tells the two apart.
- Message parts: `Attachment` (`image` with SHA-256, type and size; `audio` with its length; `file` with its name), by reference, never bytes. `SendRequest.attachments` (optional, at most `MAX_ATTACHMENTS` = 16, each checked: a 64-hex SHA-256, PNG/JPEG/WebP/GIF images, a plain file name), kept on the user's `StoredMessage` and given to the provider on `ChatMessage.attachments` (`with_attachments`). Additive; the TypeScript is regenerated.
- `Assistant::store()` now returns `&Arc<dyn Conversations>` (it returned the concrete store; nothing in the family called it for more than `take_problem`, which the trait keeps).

### `paddock-assistant` and `workbench/assistant`: phases, Always allow and how each call ran (ADR 0023 WP-4a)
- New `ProviderPhase` (`queued`, `loading` with `elapsedMs`, `generating`) and `LlmProvider::chat_phased` (default: no phases, calls `chat`); the loop forwards a provider's phases as `AssistantEvent::Phase`. Additive.
- The pane shows "Waiting for the model…" and "Loading the model… 12 s" until the words arrive, instead of "Thinking…".
- An approval card that offers it has Allow once, Always allow and Decline; an action's arguments are shown open. Each tool card says how its call ran: "Allowed once", "Always allowed" or "Allowed earlier" (nothing for a call the policy did not ask about).
- `MemoryAssistantBackend`: `/look` (asks first with Always allow, then remembered) and `/cold` (the phases of a cold start).
- `<pd-assistant>` gains `actionsGate` (`'tick'`, the default: "Allow actions" per message; `'per-call'`: no tick, tools that write are always offered and the engine's policy asks on every call; new type `ActionsGate`).
- `<pd-assistant>` gains `emptyHint` and `failedCause` inputs, for a host whose words differ from the workbench's (Pitwall is the engine itself, so "check that Pitwall is running" does not fit).

### `paddock-assistant`: the tool path for Pitwall's chat (ADR 0023 WP-2a)
- New `ApprovalPolicy` port (`approval.rs`): per call, `check` says `Verdict::Run`, `Remembered`, `AskEveryTime` or `AskOrRemember`, and `record` hears the user's `ApprovalChoice` (`allowOnce`, `alwaysAllow`, `deny`). `DefaultPolicy` keeps today's behaviour (a write asks every call, a read-only tool runs unasked); an app sets its own in `AssistantConfig::policy`. Malformed calls, unknown tools and bad arguments are refused before the policy sees them.
- `ApprovalNeeded` gains `remember` (the card offers Always allow); `ToolFinished` and the stored tool message gain `approval` (`notAsked`, `once`, `always`, `remembered`) for a call that ran.
- `Budgets::max_wall` and `approval_wait` are `Option<Duration>`: `None` means no wall limit (ER-19, ADR 0031); the defaults are unchanged.
- `Assistant::set_tools` replaces the tool set from the next turn on; a running turn keeps the set it started with.
- `ToolCall::native(id, name, arguments)` reads an engine's native tool call strictly (blank arguments are `{}`; text that is not one JSON value, or too long, is the unreadable-call marker and never runs).
- Fixed: tool-call ids are unique over a conversation. The prompted protocol numbers calls per answer, so a second tool round reused `call_1` and its card overwrote the first round's; an empty or repeated id now becomes the first free `call_<n>`.
- Breaking (before v1): `Assistant::approve` and the `assistant_approve_tool` command take a `choice` (`ApprovalChoice`) instead of `approved: bool`; `AssistantBackend.approve` of `@decryp7/paddock-ui/workbench/assistant` takes the choice too; `Gate::decide` returns `Result<(), Refused>`; `Decision` is `Chosen(ApprovalChoice)`, `Cancelled` or `TimedOut`. New `AssistantError::NotOffered` (an `invalid` command error) for Always allow on a card that did not offer it.

### `paddock-secrets`: one owner-only secret file at a chosen path; links, pipes and loose Windows DACLs refused
- New `SecretFile::new(path)` with `read`, `write` and `delete`: one secret in a file the app names (Pitwall's `admin.key`,
  ADR 0057 WP-4). `FileSecrets` is now a folder of these, so both share one implementation.
- Reads open the file with `O_NOFOLLOW | O_NONBLOCK` and check the open handle: a symbolic link, a pipe or any other
  non-regular file is refused (before, `fs::metadata` followed a link and a planted pipe would block the read). On
  Windows a reparse point is refused, and so is a file whose DACL grants anyone besides its owner, the user, SYSTEM and
  Administrators (`InsecureFile`).
- Writes on Windows create the temporary file with a protected DACL for the user running the process and no sharing,
  so no other principal can open it at any point (before, the file inherited the folder's access list). A folder where
  others may create or change files is refused, and on read the owner and DACL come from the open handle: an owner other
  than the user, SYSTEM or Administrators is refused (a key planted by another user).
- Unix reads also refuse a file with more than one name (a hard link) and a folder whose owner cannot be checked;
  tightening a folder to 0700 is logged.
- Breaking (before v1): a secrets folder that group or others can read (not only write), such as 0750 or 0755, is now
  made 0700 when it is ours.
- `paddock-env`: new `write_atomic_created(path, bytes, create)`, where the caller creates the temporary file; a failed
  creation replaces nothing and leaves no temporary file.

### `@decryp7/paddock-ui`: the status chip has words for Dyno's update and agent-mismatch causes
- `service-status-text.ts`: `dy.setup.updated` is now `dy.update.restart` ("updated: restart to finish"); new `dy.agent.other-build-returns` ("another build keeps starting") and `dy.agent.mismatch` ("needs a reinstall"). The planner marks ui when an app's `src-tauri/src/**/*.rs` changes, since `cause-codes.spec.ts` scans those sources against the table.

### Dyno: an app updated while it runs no longer restarts its agent in a loop
- An agent whose build id is the agent file on disk is the one the app would start, whatever version it reports (`matches_key` judges by build when the key has one). When such an agent speaks another protocol, the app leaves it alone and the chip says "Dyno was updated. Restart Dyno to finish." (cause `dy.update.restart`). The link also stops asking agents of another build to exit after three in a row (Retry starts the count again).
- The update notice has its own chip row, `dy.update` ("Dyno itself"), so it no longer shares the installer program's row. The flag latches once the files have changed. An agent program that cannot be read is logged once per change of reason.
- The agent of the installed file with another protocol is shown as "Dyno was updated. Restart Dyno to finish." only when the app really was updated while it ran (no Retry); otherwise as `dy.agent.mismatch` (reinstall, with Retry). The note stays put when one look misses the discovery file, and a later note of another kind replaces the one shown.
- Additive on the wire: no field changed; the app-side `HintSeen` gained `of_disk_file`.

### `@decryp7/paddock-ui`: storage sizes (files and disks) are decimal; `formatStorage`
- New `formatStorage` in `@decryp7/paddock-ui/format`: sizes of disks, volumes and files in decimal steps (1000), as Finder shows them ("995 GB", "4 TB", "12 bytes"). `formatBytes` stays binary (1024) for memory and transfer. Its case table (`format/src/storage-cases.json`) is read by Dyno's engine tests too.
- Breaking (before v1): `formatBytes` is removed from `@decryp7/paddock-ui/shell/about` and `@decryp7/paddock-ui/shell/diagnostics`; both export `formatStorage` instead (diagnostics' private decimal copy is gone). `floorBytes` of `shell/storage` counts in decimal.
- Sizes now decimal in the shared shell: the update download size (about), the problem-report bundle size (diagnostics), the Storage page and its confirm dialog, the Activity page (undo), and a job's byte counters (`formatBytes` of `SuJob`'s job view). Apps with their own private size formatters (Debrief, Pitcrew, Spotter) are unchanged until the family switch.

### `@decryp7/paddock-ui`: new entry `@decryp7/paddock-ui/locale` (pure); `format` no longer depends on `shell/i18n`
- The locale helpers (`activeLocale`, `groupedNumber`, `plural`, `SOURCE_LOCALE`, ...) moved to their own pure entry; `@decryp7/paddock-ui/shell/i18n` re-exports them, so imports from there keep working. The `format` entry imports only `locale`, so a formatter loads in Node (a Playwright spec, a script) without the language store or Angular's JIT compiler.
- The built package gets a `main` in each secondary entry's `package.json` (next to `module`), so Node-based loaders resolve `dist/paddock-ui/<entry>`.

### `paddock-service`: the manager reads an injected clock
- New `Manager::with_clock(Arc<dyn Clock>)` and `Manager::clock()` (`paddock_health::Clock`, the real `SystemClock` by default): the waits, the repair notice and the register stamp read it, so a test or a model never touches the system's clocks (a clock read costs 13 to 25 microseconds on some virtual machines).
- Breaking (before v1): `RepairTracker::start`, `finish` and `current` take a `Duration`, a reading of the caller's monotonic clock, instead of an `Instant`; `repair::Bounds` loses `now` and gains `clock` (the stamp is `repair::start_time_of(clock.wall())`); new `repair::start_time_of(SystemTime) -> StartTime`.

### `paddock-mcp`: the client key list is an owner-only file, not the credential store
- Breaking (before v1): `McpControl::new` takes a `KeyListStore` instead of `Arc<dyn Secrets>`; `FileKeys` (a `VersionedFile`, owner-only, `mcp-keys.json` by convention; refuses a list others can write; never restores a damaged file from its backup) and `MemoryKeys` (tests) implement it, and the crate no longer depends on `paddock-secrets`. The entries hold an id, a client name, the SHA-256, a time and a revoked flag, nothing secret. Opening a Keychain item of another ad-hoc signed build blocked Dyno before its first window. No migration: the old `mcp:keys` entry is never read (reading it prompts). A damaged, unreadable or newer file means no key works (logged with the next step); the backup of a damaged file is never used, so a revoked key cannot return. `McpView` gains `keysProblem` (the reason the saved keys are not in use; the page shows it). `paddock_env::VersionedFile::no_restore()` is new. Dyno and the shell demo no longer take `real_secrets`.

### `paddock-jobs`: `JobRegistry::start_ids_at`

- New `start_ids_at(first)`: the next job gets id `first`, so an app whose Jobs view lists another registry's jobs (Dyno's agent and its own) keeps the ids apart.

### `@decryp7/paddock-ui`: `pd-sparkline` second series, capacity, scales, colours, value format (Dyno's copy removed)
- Breaking (before v1): the `min` input is gone; `scale` replaces it and the fixed-range case. `scale` is `fit` (default: the data's own range; `max` is ignored), `zero` (from 0 to `max`, or to the peak of both series plus 15% headroom; shared by a row of sparklines) or `zoom` (the first series' range inside 0..`max`, 100 when omitted; for levels that barely move). `zero` and `zoom` clamp values into the scale. The gallery's `[min]="0" [max]="100"` is now `scale="zero" [max]="100"`.
- New optional inputs, off by default: `values2` (a second, dashed line on the same scale), `label2` (its name), `capacity` (a short series is drawn right-aligned, so the line grows in from the right), `pad` (default 3 px; 0 runs edge to edge), `dot` (the end dot, default on), `color`/`color2` and `formatValue` (formats the latest and peak values in the accessible name; default a rounded number, so the name no longer reads raw floats like 53.43750000000001). The name covers both series: "Down: latest 4 MB/s, peak 9 MB/s; Up: latest ...".
- `sparklineGeometry` takes a seventh argument `{ capacity?, clamp? }`, and one point returns an empty area. Invalid `capacity`, `pad`, `max` and `height` fall back to defaults instead of drawing NaN. The area opacity stays 0.14 (Dyno's own copy used 0.16, so its areas are slightly lighter now).
- Dyno's own `dy-sparkline` is deleted; its tiles, tray popover, widgets and Reports page use `pd-sparkline` and draw the same lines (a golden test records Dyno's former paths).

### `@decryp7/paddock-ui`: `pd-table` `height` (`fit`, `fill`, `window`)
- New input `height` on `pd-table`, also exported as the type `PdTableHeight`. `fit` (default, unchanged): the body is as tall as its rows up to `maxHeight`, so no other app's table changes. `fill`: the table takes the height its container gives it (a flex column or a grid cell with `min-height: 0`), never less than 240 px; for the one main table of a page that fills the window. `window`: as tall as its rows up to the height of the nearest scrolling ancestor less the table's own toolbar and header, measured with a ResizeObserver and updated live (the window's height when nothing scrolls, `maxHeight` until measured); for a page that scrolls once and stacks tables; the wheel passes to the ancestor at the end of the rows.
- `window` needs a scrolling ancestor whose height does not depend on its content (a content-sized one grows with the table and the table with it). Only a `window` table with no scrolling ancestor listens to the window's resize; no other table does.
- New exports `PD_TABLE_FILL_MIN` (240) and `windowBodyMax`. The host has a `data-height` attribute. The gallery's Data page has a `height="fill"` demo.

### `@decryp7/paddock-ui/shell/notify`: the notification centre selects only in selection mode
- `pd-notifications-panel` shows no checkboxes, select-all row or "Delete selected (n)" by default. A new "Select" button in its toolbar (`notices-select-toggle`, `aria-pressed`) turns selection mode on and becomes "Done"; Done leaves the mode and clears the selection. Shift-click and Shift+Space ranges, filters and Mark all read are unchanged.
- In selection mode a click on a message's text toggles its checkbox; outside it nothing changes. The mode ends when the list becomes empty or the panel closes, and the button is hidden with no messages. Focus goes to the first checkbox on entry, back to Select on Done, and after a delete to the next message's checkbox (its Dismiss button outside the mode).
- New ids `pd.notifications.select-mode` and `pd.notifications.select-mode-done`.

### `paddock-updater`: `InstallScope`, the elevated hand-off, and `Installer::install(&Package, relaunch)` (ADR 0053)
- Breaking (before v1): `Installer::install` takes a `Package { file, manifest, version, signature, size }` instead of `(file, manifest, relaunch)`; `PluginInstaller` and the test fakes follow. No other app implements `Installer`.
- New `InstallScope` (`PerUser` by default, `PerMachine`) in `UpdaterConfig` and `UpdatesBuilder::install_scope(scope, install_dir, administrator)`. A per-machine copy refuses `install_on_quit` (`UpdateError::PerMachine`), writes a hand-off record before it installs, and never relaunches itself (the installer does). `UpdateStatus.install` (`InstallInfo`: scope, `install_on_quit_available`, `administrator_notice`) carries the texts for the UI.
- New `ElevatedHandoff` (`Installer`): runs `$INSTDIR\paddock-setup.exe apply-update` elevated through the Windows prompt, with the signature as base64 text. Ports for the parts the crate cannot own: `Elevator` (`tauri::ShellElevator`, `ShellExecuteExW` with `runas`, feature `install`), `SetupContract` (`check_install_dir`, `check_download`, `sentence`: the app supplies `paddock-setup`'s, because `paddock-setup` depends on this crate) and `InstallerLock`. `ElevatedHandoff::new` returns an error unless the contract accepts the install folder. An exit code that is not one of `apply-update`'s own is an unknown outcome: the record stays, nothing is relaunched, the next start settles it.
- New errors `UpdateError::{NotInstalled, Declined, PerMachine}` (wire kinds `notInstalled`, `declined`, `perMachine`), the phase `UpdatePhase::InstallerRunning`, `Record.handoff` and `FailedInstall.kind`; `Updater::settle_handoff(bound)`, `installer_running()`, `with_installer_lock`. A recorded failure of a version that is installed by now is not shown. The background thread keeps waiting for a running installer in slices (`INSTALLER_WAIT_SLICE`), logging every `INSTALLER_WAIT_BOUND`.
- `@decryp7/paddock-ui/shell/about`: the Updates dialog shows Install, the administrator text and the installer-running line for a per-machine copy and offers Install again after a declined or failed hand-off; the Health word for `dy.setup.version`.

### `paddock-setup`: `check-version`
- New command `check-version --dir <install folder> --expect <version>` (exit 12 on a mismatch, `Exit::VersionMismatch`), `versioncheck`, and `native::fileversion::file_version` (also used by `apply-update`). The include's `PADDOCK_INSTALL_SETUP` runs it after the copy and only reports. `numeric_version` ignores a prerelease or build suffix, so `1.1.0-test.1` no longer gives a version resource of 0.0.0. `native::RealDirs` is public for the app's check of its own install folder.

### Logs that explain: unclean exits, pauses, tool runs, update outcomes
- New `paddock_startup::run_marker` (`begin`, `RunMarker::end`): for a process without a session to restore (a background agent, a tool), a marker file left by a run that never ended says "Previous run did not end cleanly" at the next start (warn). Dyno's app and agent use it; the helper reads the same fact from its lifecycle file.
- `Watchdog::due` logs `process.paused` (warn, with the gap) when the app process was not running between two ticks, the case that explains a slow start or a missed ping.
- `paddock_proc::run_bounded` logs `tool.run` for every run: the program name and argument count (never the arguments), the exit (code, signal, timeout, output cap), the time, and the last 200 characters of its error output when it failed (warn; a success is a debug line).
- `paddock_updater` logs `update.check` (newer version, up to date, or why it failed) and `update.download` (started, verified, or why it failed). `log` is now a plain dependency of the crate.
- `paddock_shell::logging` `Starting` also carries the seconds since boot and the names of the launch flags (never their values).
- The 30-day `paddock-log` default (above) applies to every app that uses the shared log; the total cap keeps the disk use bounded, and an app that wants the old week sets `keep_files`.

### `paddock-log`: a month of history, 100 MB per process in all
- `LogSettings::default().keep_files` is 30 (was 7) for every app, and `DailyFiles` keeps at most `TOTAL_CAP_BYTES` (100 MB) of a process's daily files: the oldest days go first, today's file is never removed. Debug and Trace lines may use only half of a day's budget, so a Debug session cannot crowd out the Info, Warn and Error lines. The longer default is a plain improvement for all apps because the total cap bounds the disk; an app that wants the old week sets `keep_files`.

### `paddock-diag`, `paddock-shell`: the report lists what the user did; every run starts with a line
- `builtin::Trail` (added by `tauri::Setup::log`) writes `breadcrumbs.json`: the latest 100 breadcrumbs of the log (lines with an `Operation` property), oldest first.
- `paddock_shell::logging::install` writes the first line of every run: `Starting <app>` with version, OS, architecture, process id and whether the install is portable.

### `paddock-diag::export`, `paddock-startup`: a report without the window
- A not-responding question is asked only about a window the user can see, after a longer wait (`Config::ask_timeout`, 60 s after the reload), and each Keep Waiting doubles the next wait (`Config::max_doublings`, up to 8 minutes; the same for the missed-ping count of a page that stopped answering); a window shown after a reload gets a fresh wait. `Config` gains `ask_timeout` and `max_doublings`, and `ConfigError::AskBeforeReload`. While a report is being written from the question it is not asked again.
- `paddock-service`: `Sandbox::logs_dir` renders `LogsDirectory=` (0755), the one folder `ProtectSystem=strict` leaves a system service to write that everyone can read; Dyno's helper keeps its lifecycle file there.
- `paddock_proc::run_bounded`'s `tool.run` replaces any word of the error output that looks like a path with `<path>` and warns once per program and exit.
- New `paddock_diag::export` (`parse`, `resolve`, `write`): `<app> --export-diagnostics [<path.zip>] [--force]` writes the same redacted report as the dialog, with no window; it is the shared form of Debrief's `report/cli.rs` (Debrief migrates later).
- `paddock_startup::Choice::SaveReport`, `ask::SAVE_REPORT_LABEL`, `Prompt::with_report` and `StartupBuilder::report(hook)`: when an app gives a report hook, the not-responding question offers "Save a problem report…" (a native dialog holds three buttons, so with Safe Mode offered closing the question is Keep Waiting). `Choice` gains a variant: a `match` on it handles `SaveReport`.

### `paddock-diag`: more personal details and secrets are removed; a crash is reported once; a log that cannot be read is said
- `Redactor::for_machine` also asks the OS for the machine's name (`gethostname`; a GUI app's environment has no `HOSTNAME`); `Redactor::for_machine_named` takes it as an argument (tests). A profile folder is replaced up to the next separator or quote (names with a space), in any case (`C:\USERS\`) and with doubled backslashes; MAC addresses become `<mac>` (counted under `ip_addresses`).
- Secrets: `pass`, `pw`, `sig` and `signature` keys, `session-key`, URL credentials of any scheme, the rest of a `password:` line, PEM private key blocks, `ghp_...`, `AKIA...`, `pw_...` and `sk-...` tokens. A secret-named property of a CLEF log line is masked whatever its value type, and nested objects and arrays are walked.
- `window::log_window_report` and `window::try_tail` say which log files could not be read and why; `builtin::Logs` adds a note, and an unreadable log folder no longer says "There are no log files yet". A log tail with no newline in it is kept (it was dropped).
- `builtin::Crash` reads every `crash-<process>.json`, and the new `Section::reported` hook (called after a report is saved) clears the markers it reported; the old marker stayed for ever. `Section` gains the default method `reported`.
- The Report a problem dialog says "Issue reports are public. Look through the zip first.", lists what is not in the report and says file names outside the home folder may remain.

### `paddock-service`: registrations are read back; `service_main` is the one service entry point (ADR 0054)
- `Backend::register` and `replace_in_one_step` return the `Inspection` read back after the write; a read-back that disagrees is `RegisterError::NotAsWritten(Inspection)`, never `Ok`. A `LaunchdBundled` registration that reads back "needs approval" is now `RegisterError::NeedsApproval` at `register` (it was found at the next `inspect`). An implementation of `Backend` returns the inspection; a match on `RegisterError` handles `NotAsWritten`.
- `Inspection` has `last_exit`, `restarts` and `unit`; `Job` has `Failed(LastExit)`. A stop by SIGHUP, SIGINT, SIGPIPE or SIGTERM, systemd's `Result=success` and a Windows service that has not started since boot (1077) are not failures.
- New `service_main(spec, Hosting, body)` replaces `native::scm::run_as_service` (the session host is `native::host_program`): the OS log (Windows event log under the service's name, the journal, the unified log) is open from the first line, a body's `ServiceExit` error becomes the exit code (`ServiceSpecific` on Windows) with its cause chain in that log, a panic is `PANIC_EXIT_CODE` and its place is logged. `WindowsService` registers and removes the event source; rendered systemd units send standard output and error to the journal.

### `@decryp7/paddock-ui` tokens: the count ramp `--pd-count-1` to `-5`
- New CSS custom properties `--pd-count-1` to `--pd-count-5` (fewest to most): a five-step ramp for counts drawn as area fills, defined per accent from `count-dark`/`count-light` in `$accents` (Dyno only so far). `npm run test:tokens` measures it: in normal vision and under protanopia, deuteranopia and tritanopia, neighbours CIEDE2000 >= 10 and 1.3:1 in luminance (the last pair 1.4:1) and every step >= 7 from the warning colour; L* >= 10 per step and the darkest step L* >= 12; step 1 at 3:1 on the page in normal vision; `--pd-text` (the marker colour) >= 15 from every step, its fill or a `--pd-bg` halo 3:1 on every step in every vision (design guide, section 4).
### `@decryp7/paddock-ui`: `--pd-checkbox-box-size`, and the notification pane's grid layout

- New public CSS custom property `--pd-checkbox-box-size` (18px, in the token sheet; read by the shared checkbox pull in `_material.scss`): the shared rule that pulls a checkbox's box back by half the touch target's overhang reads it instead of a literal 18px. A page never adds its own pull on top (a second shift clipped the AI access page and the notification pane).
- `@decryp7/paddock-ui/shell/notify`: each notification is a grid `[checkbox][dot][title][time]` with the body and buttons under the title; the box, dot and time stay on the title's first line when it wraps. Select all has its own labelled row in the items' checkbox column. Delete all and Mark all read are text buttons in the muted colour (Delete all is no longer outlined in danger red; the confirmation carries the danger). No class or test id was renamed.
- `@decryp7/paddock-e2e`: `checkboxLayoutProblems`, `bodyIndentProblems` and `rowPinProblems` check a page's checkbox layout (clipped, covered, off the title line, body not under the title, dot or time off the first line).
### `@decryp7/paddock-ui`: `pd-select` `panelWidth`; the widget chooser row wraps its controls

- `pd-select` has a `panelWidth` input (`'auto'` by default, the trigger's width; `null` sizes the list to its longest option), so a narrow trigger no longer wraps a longer option.
- `pd-widget-chooser`: a shown row is two columns, the lead (grip and kind icon; its width is the custom property `--pd-wc-text-inset`, derived from `--pd-wc-grip-size` and `--pd-wc-icon-size`) and a wrapping body of the description, the app's option controls and "more". A wrapped line starts at the body's edge, under the description's column, and "more" ends the last line. Narrow (the list under 35rem wide: the list is the container, so a preview column beside it counts) the description keeps 10rem so the controls wrap under it. `--pd-wc-more-size` (40px) sizes the "more" button and its reserve.
- Dyno: the engine's `widget_choices` carries `number` (`NumberSupport`: the formats and label the tray draws on this OS, and why not); Settings shows only what it says and one item limit (the engine's).

### `@decryp7/paddock-ui`: the Jobs list drops a stale "The jobs could not be read"

- Fixed: after one failed first read (an app starting while its agent restarts) the Jobs panel kept the error heading for good, even while it listed live jobs from later events. While the list is in error, `JobsStore` now re-reads it by itself (no job event needed, for an agent that comes back with nothing running): after 2 s, 4 s and 8 s, then every 15 s (`JOBS_RETRY_BACKOFF_MS`, `JOBS_RETRY_STEADY_MS`, on the injected `JOBS_CLOCK`, which gains `after`). A job event also starts a re-read. A re-read shows the jobs the failed read missed and clears the error when it succeeds, which also stops the retrying; Retry reads at once and restarts the delays; destroying the store cancels the timer. The error stays up (no flashing alert) until a read succeeds; at most one re-read runs at a time, after a failed one an event-started re-read waits `stillWorkingAfterMs`, and a read that finishes after a newer one is dropped.

### `paddock-bench`: `SampleSummary` has the mean, standard deviation and CV

- `stats::Summary` (now exported as `SampleSummary`) gained `mean` and `std_dev` fields, `cv()` (std_dev / |mean|, `None` at a zero mean) and `range()`. Added for Dyno's benchmark repetitions (ADR 0030); a struct literal of `Summary` needs the two new fields.
### `paddock-service`: `privileged` (protected install, update and removal of a system service) and `hardening`
- New `Hardening` on `ServiceSpec` (system services only): the Windows token privileges the SCM keeps (`sc privs`, checked with `sc qprivs` before the service starts), the service DACL that lets interactive users start it (`sc sdset`), and the systemd sandbox keys of ADR 0027. `Systemd::packaged()` enables and disables a unit a package ships without writing or removing it.
- New `privileged` module: `layout` and `backend_for` per OS, `Installer` (plan, `ProtectedFiles` port, root-owned and not-group-or-world-writable checks, hash of the copy, Windows ACL by SID, bounded confirm, self-removal with the stop last), `run_elevated` (osascript, pkexec, UAC), `assess` (ask only when the protocol or the minimum version changed). `ScmConfig` gains `privileges` and `sddl`. No change for specs without hardening.
### `paddock-power` (new): keep-awake guard and sleep/wake notifications
- `KeepAwake` holds at most one OS sleep-prevention object behind the `PowerOs`/`Hold` ports (macOS `IOPMAssertionCreateWithName`, Windows `PowerCreateRequest`
  with `SystemRequired` and, for `Scope::SystemAndDisplay`, `DisplayRequired`; Linux logind `Inhibit("sleep:idle", ...)` and, for the display, the desktop's
  `org.freedesktop.ScreenSaver` when it offers one). A new hold is taken before the old one is released; the OS drops a hold with the process.
  `SleepWakeSource` delivers `PowerEvent::Sleeping`/`Woke` (`IORegisterForSystemPower`, `PowerRegisterSuspendResumeNotification`, logind `PrepareForSleep`).
  `FakePower` and `FakeEvents` are the doubles; the real adapters (`system_power`, `system_events`) run only in VMs (ER-14). The adapters are in
  `native.rs`, which the coverage job leaves out (one declared alternative added to the regex in `ci.yml`).
- Linux: dropping a sleep/wake subscription never waits for D-Bus. It says "stop" first (nothing more reaches the sink), closes the connection (`Connection::close`; `graceful_shutdown` waits for every clone of the connection and the signal iterator on the events thread holds one, so it cannot return), and waits at most 2 s for the events thread, then logs and lets it go. The thread logic is `event_thread::EventThread` with an injectable closer, tested without D-Bus.
### `paddock-dialogs` and `@decryp7/paddock-ui/shell/dialogs`: dialogs size to their content (ADR 0043)
- **Breaking.** One wire for sizing: `dialog_measure { epoch, seq, measure }` replaces `dialog_fit { measure }` and `dialog_ready { measure }` is now `dialog_ready { epoch, seq }` (it carries no size). `DialogIo.fit` and
  `ready(measure)` become `measure(epoch, seq, measure)` and `ready(epoch, seq)`; `DialogStart.epoch` counts page loads, `Measure.overflow` says the body scrolls, and the events `paddock://dialog-size-mode` and
  `paddock://dialog-remeasure` are new. `BASE_COMMANDS`, the shell's permissions and `shell-commands.ts` follow. No compatibility shim.
- `SizeMode` (`Height { shrink }` or `Manual`) replaces `fits_content` and `grows_only` in the kind table (generated `sizeMode`, `shrink`); `fitsContent` is `sizeModeOf`. Only a tool remembers its size (D3).
- `paddock_dialogs::size::SizeState`: the pure state machine (epoch and seq order, a queue of requested physical sizes, user resize versus echo, scale change, monitor move, show gating); its glue (`tauri/sizing.rs`) runs every
  transition on the main thread and logs one line each. The Windows, Linux and macOS edges read the DPI, the visible frame and the user-resize signal. `SizeLoop` (one measure function, last-sent baseline, at most two sends per change)
  replaces the handshake measure and the frame's own watch baseline. `data-fit-seq` and `data-size-mode` are set on `<html>`.

### Conformance C71: tests do not settle on real time
- New in `paddock-testkit`: the `wait` module (`wait_until`, `wait_for`, `wait_until_within`, `wait_for_within`, `poll_for`, `poll_until_within`, `retry_within`, `HANG_GUARD`): a bounded poll on a condition instead of a sleep, with a hang guard of 40 s that names what was waited for. `retry_within` runs an action that changes things at its own interval.
- New in `@decryp7/paddock-e2e`: `startFrameCost(page)` / `stopFrameCost(page)`, the per-frame cost sampler of the grid drag spec (a measurement, not a wait).
- New check **C71** (ADR 0041 §4, first slice; ER-12, rule 49), opt-in with `"timingLint": true` in `paddock.conformance.json` (the Paddock repo is on, and scans every app): errors on
  `waitForTimeout(`, a `setTimeout`/`sleep`/`delay` wait, a wait on `requestAnimationFrame` turns and a locator `.count()` used later to `.nth(..)` in spec, test and e2e
  files, and on `thread::sleep` / `tokio::time::sleep` in the `#[cfg(test)]` items and test files of Rust. Exempt per call: `// conformance: hang-guard — <why>` naming a bound of at least 10 s,
  a TypeScript call under `useTestClock()` / `frozenClock(`, a Rust call that takes a `FakeClock` / `ManualPace` / `TestSeams`. The known sites are in `conformance/baselines/C71.json`
  (file and hash of the line; no expiry; the check errors on any entry the baseline at the merge base lacks); `node conformance/bin/paddock-timing-baseline.mjs` lists them, `--shrink` removes stale entries.


### `paddock-shell`: `files_*` commands always have their service

An app that did not call `Builder::files` registered `files_open_url` (About's "See all releases") without its state, so the link failed with "state not managed for field `state` on command `files_open_url`". The shell now manages a service that only opens web addresses (http, https, mailto) when the app set up none: no dropped files are granted, no folders, no recent lists, and the storage commands do not use it (`paddock_files::tauri::install_open_url_only`).

### `paddock-proc`: `console::attach_parent_console` for GUI-subsystem sidecars
- A program built for the Windows GUI subsystem (so a Run entry, a service or the app starts it without a console window) calls it first thing: it attaches to
  the parent terminal's console, when there is one, and points missing standard handles at `CONIN$`/`CONOUT$`, so `--version` and friends still print.
  A no-op on other platforms and without a parent console. `handle_missing` is the pure rule.

### `paddock-window`: the tray popover survives the blur that follows the tray click (Windows)
- Fixed: on Windows the popover showed and vanished at once. Measured in the Windows 11 VM (grace 0): `Focused(true)` at 83 ms after show, `Focused(false)` 1 ms later
  (the shell's taskbar took the foreground back after the click's mouse-up), `Focused(true)` again 1 ms after the close began; `set_focus` had succeeded. A blur
  within `BLUR_GRACE` (600 ms, **Windows only**: `popover::blur_grace_for`; macOS and Linux keep closing on every blur, grace 0) of showing is now kept; when
  the grace is over `popover::grace_end` decides: it has the focus again, it stays; the shell (`Shell_TrayWnd`, the overflow) still has the foreground, it asks
  for the focus once more and a refusal closes it; any other window in front, it closes (a real dismissal). The grace and the fade run on the `Popovers` clock
  (`Popovers::clock`, a `FakeClock` in tests), the wait is cancelled when the popover closes, and `Popovers::blur_grace` / `foreground_class` set them for tests.
  The popover path logs show requested (with the grace), shown (with the `show` and `set_focus` results and the focus), focus gained or lost with the time since
  shown, and hide with its reason (`toggle`, `blur`, `blur after grace`, `focus refused`, `requested`).

### `paddock-service`: launchd's job report carries the pid and the last exit; `System::write_private`
- `parse::JobReport` has three new fields read from the job's own keys of `launchctl print` (nested blocks skipped, as before): `pid` (`pid = <n>`,
  only while it runs), `last_exit_code` (`last exit code = <n>`, `None` before the first exit or after a signal) and `last_signal` (`last terminating
  signal = …`). A launcher that runs a program as a launchd job tracks it by them (Dyno ADR 0026, amendment 2).
- `exit_config` now means exactly exit code 78, read from the parsed code; before, any line starting with `last exit code = 78` counted (780 too). The
  copies in Pitwall and Pitcrew keep the old prefix match until they adopt this crate.
- `port::System::write_private`: an atomic write that leaves the file owner-only (0600 on Unix), for a job definition launchd loads. Its default
  calls `write`, so other implementations of the port are unchanged.
### Dyno moves from `dyno-ipc` to `paddock-ipc`; `paddock-ipc` gains `BodyPeer` (Dyno ADR 0027, WP-1b)
- New `body` module: `BodyPeer<B>`, `BodyOptions<B>`, `BodyHandler<B>` and `body_handler`, a typed view over `Peer` for apps whose wire is one postcard enum
  (calls, answers and pushes are all `B`). The frames on the wire are the same as any peer's; a body that does not decode is `invalid` (a call) or counted in
  `undecodable_pushes` (a push), never a closed connection. `BodyPeer::wrap` views a peer that was started elsewhere (a `Child`'s).
- `Child::exit_status(wait)` (how a launched child ended, read once from the OS and kept) and `Connection::stream_mut` (the raw stream, for tests that must break the protocol).
- Dyno's agent, command line, plugin API and host, helper and app now use `paddock-ipc`; `apps/dyno/crates/dyno-ipc` and its three `known-copies.toml` entries are deleted.
  The one change users of Dyno's wire can see: the IPC handshake carries the app protocol (or the plugin / helper protocol) as its major version, so a peer of
  another protocol is refused with which side to update. Everything else is kept: calls over the concurrency limit wait in order, a plugin's memory cap is still
  a hard Windows job-object commit limit.
- `PeerOptions::call_queue` (and `BodyOptions::calls`): opt-in bounded FIFO for calls over `max_concurrent_calls` (default 0: refused with `busy`, as before).
- `MemoryCap::hard_commit` / `ChildSpec::memory_hard` (`paddock-proc`, `paddock-ipc`): also set `JOB_OBJECT_LIMIT_PROCESS_MEMORY` on the child's job object (Windows).

### `paddock-ipc`: a system endpoint with OS-supplied caller identity, a client check of the server, per-account caps (Dyno ADR 0027, WP-1a)
- New `identity` module: `AccountId` (`Uid` or `Sid`), `PeerSource` (implemented by `endpoint::Stream::raw_peer`), `RawPeer`, `AdminRule`, `Caller` and the pure
  `identify` / `caller_of`. The facts come from the connection: macOS `LOCAL_PEERTOKEN` (audit token; groups by `getgrouplist` for the uid; the program through
  `proc_pidpath_audittoken`), Linux `SO_PEERCRED` uid and `SO_PEERGROUPS` (the program for the audit line through `SO_PEERPIDFD`, none before Linux 6.5), Windows
  `ImpersonateNamedPipeClient` + `OpenThreadToken` + `RevertToSelf` (the account SID and Administrators membership from the caller's own token; a UAC-filtered
  administrator counts, D9). A pid is never an identity: it and the program live in `AuditHint`, which `identify` never reads. A fact that cannot be read refuses the
  connection (`PeerError`); on Windows the OS may refuse before the client's first bytes arrive (`PeerError::NotReady`; Windows 11 build 26300 identified a client that had sent nothing).
- New `trust` module and `Stream::connect_system`: the client opens the system pipe with `SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION` and, before sending
  anything, requires the pipe's owner (`GetSecurityInfo`) to be SYSTEM (`S-1-5-18`); on Unix the socket's folder (opened by handle, no symlink) must be root's with
  no group or world write bit and the listener must run as root. A failure is `SystemConnectError::Untrusted(Untrusted)`, which names the owner. `Listener::bind_system`
  checks the same folder rule on the serving side.
- `Access::system_for_all_users()` (correction, review 2026-11-03: `GRGW` for `IU` included `FILE_CREATE_PIPE_INSTANCE`, now `0x12019b` in both lists; mode 0666; SDDL `O:SYD:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GRGW;;;IU)(D;;GA;;;NU)`). Fix: `Access::service_for_interactive_users()` now
  starts with `O:SY` too (WP-0: a LocalSystem service's objects are owned by Administrators unless the descriptor names the owner, and a client that checks the owner
  refuses the real service). A process that is not SYSTEM can no longer create a pipe with either list (`ERROR_INVALID_OWNER`). No app outside the crate's own tests uses
  `service_for_interactive_users` yet (Pitcrew's service pipe does not), so no app changes.
- New `limits` module: `AccountLimits` (per-account concurrency caps: four requests in all, one `Weight::Slow`; `try_acquire` never waits and answers `Busy`; a `Permit`
  frees its slot on drop and reports `held()` on the injected `Clock`).

### `paddock-shell`: `files_*` commands always have their service

An app that did not call `Builder::files` registered `files_open_url` (About's "See all releases") without its state, so the link failed with "state not managed for field `state` on command `files_open_url`". The shell now manages a service that only opens web addresses (http, https, mailto) when the app set up none: no dropped files are granted, no folders, no recent lists, and the storage commands do not use it (`paddock_files::tauri::install_open_url_only`).

### `paddock-proc`: `console::attach_parent_console` for GUI-subsystem sidecars
- A program built for the Windows GUI subsystem (so a Run entry, a service or the app starts it without a console window) calls it first thing: it attaches to
  the parent terminal's console, when there is one, and points missing standard handles at `CONIN$`/`CONOUT$`, so `--version` and friends still print.
  A no-op on other platforms and without a parent console. `handle_missing` is the pure rule.

### `paddock-window`: the tray popover survives the blur that follows the tray click (Windows)
- Fixed: on Windows the popover showed and vanished at once. Measured in the Windows 11 VM (grace 0): `Focused(true)` at 83 ms after show, `Focused(false)` 1 ms later
  (the shell's taskbar took the foreground back after the click's mouse-up), `Focused(true)` again 1 ms after the close began; `set_focus` had succeeded. A blur
  within `BLUR_GRACE` (600 ms, **Windows only**: `popover::blur_grace_for`; macOS and Linux keep closing on every blur, grace 0) of showing is now kept; when
  the grace is over `popover::grace_end` decides: it has the focus again, it stays; the shell (`Shell_TrayWnd`, the overflow) still has the foreground, it asks
  for the focus once more and a refusal closes it; any other window in front, it closes (a real dismissal). The grace and the fade run on the `Popovers` clock
  (`Popovers::clock`, a `FakeClock` in tests), the wait is cancelled when the popover closes, and `Popovers::blur_grace` / `foreground_class` set them for tests.
  The popover path logs show requested (with the grace), shown (with the `show` and `set_focus` results and the focus), focus gained or lost with the time since
  shown, and hide with its reason (`toggle`, `blur`, `blur after grace`, `focus refused`, `requested`).

### `paddock-service`: launchd's job report carries the pid and the last exit; `System::write_private`
- `parse::JobReport` has three new fields read from the job's own keys of `launchctl print` (nested blocks skipped, as before): `pid` (`pid = <n>`,
  only while it runs), `last_exit_code` (`last exit code = <n>`, `None` before the first exit or after a signal) and `last_signal` (`last terminating
  signal = …`). A launcher that runs a program as a launchd job tracks it by them (Dyno ADR 0026, amendment 2).
- `exit_config` now means exactly exit code 78, read from the parsed code; before, any line starting with `last exit code = 78` counted (780 too). The
  copies in Pitwall and Pitcrew keep the old prefix match until they adopt this crate.
- `port::System::write_private`: an atomic write that leaves the file owner-only (0600 on Unix), for a job definition launchd loads. Its default
  calls `write`, so other implementations of the port are unchanged.

### `paddock-health` and `@decryp7/paddock-ui/shell/notify`: delete selected or all notifications
- New commands `notifications_dismiss_many` (`ids`, at most 1000; returns how many were removed) and `notifications_dismiss_all` (`upTo`: removes the messages up to the newest id the user saw, so one that arrived meanwhile stays; returns the count; no change event when nothing was removed) remove the
  calling window's messages (its project's and the app's list; an app list is saved again, so a deleted message does not return after a restart). Ids the
  window cannot see are ignored. The log line carries counts only. `NotificationCentre::dismiss_many` / `dismiss_all`, `Centre::dismiss_many` / `clear`.
- `NotificationsBackend` gains the abstract `dismissMany(ids)` and `dismissAll()` (Tauri and in-memory backends), `NotificationsStore.dismissMany` / `dismissAll`.
  `pd-notifications-panel` has a checkbox per message (Shift-click selects a range), Select all, "Delete selected (n)" and "Delete all", which asks first in the
  shared `pd.confirm` decision dialog. `shell-commands.ts`, `health-commands.ts`, the permission files and the window-class sets are regenerated.

### Follow-up: Dyno's `dy-tree-actions`
- The Expand all / Collapse all control lives in Dyno (`apps/dyno/app/src/app/shared/tree-actions.ts`). Move it to `@decryp7/paddock-ui/table` once a second app needs it (rule 42, rule of three). Dyno's Processes folds are not persisted (they never were); Network's are, up to 500 groups.

### `@decryp7/paddock-ui/table`: `PdTable.expandAllGroups()` and `collapseAllGroups()`
- Public methods for an app's toolbar on a `groupBy` table (the table kept the fold state to itself); `groupKeys(rows, column)` is exported next to `groupItems`.

### `@decryp7/paddock-ui/shell/dialogs` and `paddock-dialogs`: a dialog is fitted to content that arrives after the ready handshake (Dyno 1.0.1)
- Dyno 1.0.0 showed Updates with a scrollbar beside one line (reproduced on Windows 11, below). The ready handshake in `DialogShell` now reads the content again, at the same pinned width, once the window system has
  answered, and sends a refit when it differs. Before, `DialogFrame.watch()` took its baseline from a measure read after that round trip, so content that
  arrived meanwhile was taken as already fitted and the window kept the height of its first state.
- Shown on Windows 11 (Arm VM, Dyno 1.0.0 code, 100 % and 150 %): the Updates window kept the height of its first state (inner 105 px, one line and a
  scrollbar) because the status arrived after the first measure; with the change it ends at 195 px. The frame (16x39 px at 100 %, 22x56 at 150 %) matched
  `AdjustWindowRectExForDpi` for the main window and the fit rounds the inner size up.
- `paddock-dialogs`: a dialog window the user resizes by hand is no longer fitted to its content (`OpenDialog::user_sized`, `Dialogs::note_resized`): a
  later content change, refit or scale change keeps the user's size (the minimum content still holds). The window system's own rounding and a resize that
  comes with a scale change are not the user's (2 px tolerance, `OWN_SIZE_TOLERANCE_PX`). `Around` has a new field `user_sized`.
- `paddock-dialogs`: the scale-change refit is scheduled instead of run inside the `ScaleFactorChanged` event. tao's `WM_DPICHANGED` handler resizes the
  window itself after the event, so a size set inside it was overwritten (VM: asked 614.4 px wide, ended 512).
- `dialog_ready`, `dialog_fit` and the scale-change refit log the requested inner size, the size it was, the window's decorations, the viewport delta, the
  scale, the zoom and a `Phase` (`ready`, `fit`, `scale`). The shell sets `data-fit-settled` on `<html>` once the handshake's measures are sent.
- `dialogFitProblems` (`@decryp7/paddock-e2e`) waits for no Loading and `data-fit-settled`, and reports a body that scrolls in a window below the cap.
  `MemoryUpdatesOptions.holdStatus` delays the first status (Dyno's browser build takes it from `__pdHoldUpdatesStatus`) for the late-status e2e.

### Dyno moves from `dyno-ipc` to `paddock-ipc`; `paddock-ipc` gains `BodyPeer` (Dyno ADR 0027, WP-1b)
- New `body` module: `BodyPeer<B>`, `BodyOptions<B>`, `BodyHandler<B>` and `body_handler`, a typed view over `Peer` for apps whose wire is one postcard enum
  (calls, answers and pushes are all `B`). The frames on the wire are the same as any peer's; a body that does not decode is `invalid` (a call) or counted in
  `undecodable_pushes` (a push), never a closed connection. `BodyPeer::wrap` views a peer that was started elsewhere (a `Child`'s).
- `Child::exit_status(wait)` (how a launched child ended, read once from the OS and kept) and `Connection::stream_mut` (the raw stream, for tests that must break the protocol).
- Dyno's agent, command line, plugin API and host, helper and app now use `paddock-ipc`; `apps/dyno/crates/dyno-ipc` and its three `known-copies.toml` entries are deleted.
  The one change users of Dyno's wire can see: the IPC handshake carries the app protocol (or the plugin / helper protocol) as its major version, so a peer of
  another protocol is refused with which side to update. Everything else is kept: calls over the concurrency limit wait in order, a plugin's memory cap is still
  a hard Windows job-object commit limit.
- `PeerOptions::call_queue` (and `BodyOptions::calls`): opt-in bounded FIFO for calls over `max_concurrent_calls` (default 0: refused with `busy`, as before).
- `MemoryCap::hard_commit` / `ChildSpec::memory_hard` (`paddock-proc`, `paddock-ipc`): also set `JOB_OBJECT_LIMIT_PROCESS_MEMORY` on the child's job object (Windows).

### `paddock-ipc`: a system endpoint with OS-supplied caller identity, a client check of the server, per-account caps (Dyno ADR 0027, WP-1a)
- New `identity` module: `AccountId` (`Uid` or `Sid`), `PeerSource` (implemented by `endpoint::Stream::raw_peer`), `RawPeer`, `AdminRule`, `Caller` and the pure
  `identify` / `caller_of`. The facts come from the connection: macOS `LOCAL_PEERTOKEN` (audit token; groups by `getgrouplist` for the uid; the program through
  `proc_pidpath_audittoken`), Linux `SO_PEERCRED` uid and `SO_PEERGROUPS` (the program for the audit line through `SO_PEERPIDFD`, none before Linux 6.5), Windows
  `ImpersonateNamedPipeClient` + `OpenThreadToken` + `RevertToSelf` (the account SID and Administrators membership from the caller's own token; a UAC-filtered
  administrator counts, D9). A pid is never an identity: it and the program live in `AuditHint`, which `identify` never reads. A fact that cannot be read refuses the
  connection (`PeerError`); on Windows the OS may refuse before the client's first bytes arrive (`PeerError::NotReady`; Windows 11 build 26300 identified a client that had sent nothing).
- New `trust` module and `Stream::connect_system`: the client opens the system pipe with `SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION` and, before sending
  anything, requires the pipe's owner (`GetSecurityInfo`) to be SYSTEM (`S-1-5-18`); on Unix the socket's folder (opened by handle, no symlink) must be root's with
  no group or world write bit and the listener must run as root. A failure is `SystemConnectError::Untrusted(Untrusted)`, which names the owner. `Listener::bind_system`
  checks the same folder rule on the serving side.
- `Access::system_for_all_users()` (correction, review 2026-11-03: `GRGW` for `IU` included `FILE_CREATE_PIPE_INSTANCE`, now `0x12019b` in both lists; mode 0666; SDDL `O:SYD:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;0x12019b;;;IU)(D;;GA;;;NU)`). Fix: `Access::service_for_interactive_users()` now
  starts with `O:SY` too (WP-0: a LocalSystem service's objects are owned by Administrators unless the descriptor names the owner, and a client that checks the owner
  refuses the real service). A process that is not SYSTEM can no longer create a pipe with either list (`ERROR_INVALID_OWNER`). No app outside the crate's own tests uses
  `service_for_interactive_users` yet (Pitcrew's service pipe does not), so no app changes.
- New `limits` module: `AccountLimits` (per-account concurrency caps: four requests in all, one `Weight::Slow`; `try_acquire` never waits and answers `Busy`; a `Permit`
  frees its slot on drop and reports `held()` on the injected `Clock`).
### `@decryp7/paddock-ui/table`: `pd-table` carries `data-fit-width`
- The host has `data-fit-width`, the width in pixels its columns are fitted to (1024 until the first measurement). An e2e that measures a header waits
  until it equals the drawn width; WebKit sometimes measured the first frame (headers "need 912px, has 634px" at a 900 px window, 4 of 12 runs, also on main).

### `@decryp7/paddock-ui/widgets`: the movable, resizable widget grid (family ADR 0044, WP-B)
- New `PdWidgetGrid` (`pd-widget-grid`): draws the `LayoutView`'s arrangement for the container's width (design arrangement at its widest, derived ones
  below), edit mode with Done, Undo and Redo, a "⋯" actions menu, keyboard gestures (arrows, Shift, Home, End, Delete, Ctrl/Cmd Z) enabled from the
  engine's `moves`, `LiveAnnouncer` results, a stale reload-and-retry once, and the loading, error, empty and blocked states. It sends `GridGesture`
  intents and draws what the engine returns.
- New `PdGridGesture` (`pdGridGesture`): the pointer move and resize directive (not CDK drag-drop), with a placeholder, snapping guides, auto-scroll and
  cancel. New `WidgetGridBackend` / `PD_WIDGET_GRID_BACKEND` (preview, edit, reload) and `FrameScheduler` / `PD_FRAME_SCHEDULER` (with `ManualFrameScheduler` for specs).
- `PdWidgetFrame` gains `variant="card"` (fills its grid cell). New tokens `--pd-widget-row` (24 px) and `--pd-snap-guide`.
- The chooser and area take the generic wire types: `LayoutView<S, W, Span, K>`; a kind's spans are `KindInfo.size` (`{ arrangement: 'spans', spans }`).

### `paddock-dialogs` and `@decryp7/paddock-ui/shell/dialogs`: an open dialog window is re-targeted by a native event
- New event `paddock://dialog-inputs` (`INPUTS_EVENT`, `DIALOG_EVENTS.inputs`, payload `{ dialogId, inputs }`) and `DialogIo.sendInputs(label, dialogId,
  inputs)` (optional: a `DialogIo` without it is unchanged). When a window opens a dialog that is open already (Settings at a section), `WindowDialogBackend`
  sends the new inputs to that window with `emitTo`; the dialog window's `followDialogInputs(dialogId, ref, io)` applies them. The `BroadcastChannel` stays.
  (Correction, 2026-11-01: the VM logs showed the channel does reach the other webview; the inputs arrived and the Settings window ignored them, see below.)

### `@decryp7/paddock-ui/shell/settings/window` and `shell/dialogs`: a re-targeted Settings window follows the request; `afterWindowActive`
- `PdSettingsWindow`: a change of its `page` or `anchor` input selects that page, like a click in the navigation, even when the user had chosen another page
  since. Before, `current` was `selected ?? page`, so after one click the input was never read again (Dyno's "Customize widgets…" with Settings open on
  Appearance only brought the window forward).
- New `afterWindowActive(fn, view?)`: runs `fn` two frames after the window has focus (at once plus two frames when it has). For programmatic scrolling in a
  window that the window system is bringing forward: WKWebView left a freshly mounted, scrolled page blank when the scroll ran before the window became key
  (Dyno 1.0 VM: 5 of 11 tries; 0 of 45 with the helper).
- `DialogIo.log` and `TauriBridge.log` (optional): the dialog layer logs a re-target on both sides; `dialog_open` logs "Dialog window opened again" with the
  names of the inputs (never their values). `DialogSession.focus(inputs?)` asks the window system with the new inputs.

### `paddock-window`: `Popovers::has`
- `Popovers::has(item)` says whether the popover of a tray item (`None`: the icon's) has a spec. An app's start test uses it to check that a tray click has
  something to open (Dyno's tray did nothing in 1.0 until its popover was registered; a browser-only e2e cannot see that).

### `@decryp7/paddock-ui/widgets`: the add list shows every row; `shell/settings` and `shell/about` wording
- The "Add a widget" list no longer scrolls inside a box of its own (the box cut a row through its description and its bottom fade was easy to miss):
  it is as tall as its rows and the page scrolls. The `pd-wc-addlist--long` modifier, the fade and the list's `tabindex` are gone. The "Presets"
  label under the list has the same top margin as the other labels.
- Settings: the line under a section that hides one advanced setting says "Show it" (it said "Show them" for one).
- About: the releases row is a link that reads "See all releases" instead of the raw address (the address is still the link's target).
- `docs/design-guide.md`: principle 3 and the Buttons line say what the family's controls measure now: `--pd-button-height` is 32 px
  Comfortable and Standard (default), 28 px Compact; an unlabelled field is `--pd-control-height` (32 / 28 / 24).
### `paddock-diag`: Pitwall and MCP keys are removed wherever they start
- The prefixed-token rule no longer needs a word boundary before `pw_…` and `pmk_…`: a key URL-encoded in a query (`key%3Dpw_…`), glued to a name (`app_pw_…`) or at the start of a line is now replaced by `[redacted]` too (it kept its value before). The other prefixed tokens (`ghp_`, `AKIA`, `sk-`) still begin at a word boundary.

### Dyno: a Windows copy that cannot hand off updates starts again, and only notifies
- Since every updater must say how it installs (`InstallError::InstallerUndeclared`, from the Pitwall 1.1 work), Dyno on Windows did not start when the per-machine hand-off was not possible (no install folder, or a copy outside Program Files: a dev or portable copy, the Windows e2e runs): its builder had neither an installer nor `no_install`. That branch now declares `no_install` and says so in the log. New `UpdatesBuilder::declares_install()` (`paddock-updater`) tells whether a builder passes that rule, so an app tests its own branches. Pitwall and the shell demo already declared both branches; no other app wires `paddock-updater`.

### `paddock-service`: `sc` output is read in any display language
- `parse::sc_state`, `sc_exit_codes`, `sc_pid` and `sc_config` read `sc query`, `sc queryex` and `sc qc` output in any display language: the English labels still win, otherwise the value is taken by its place among the indented `label : value` entries (state the second, the exit codes the third and fourth, the pid the seventh, the start type the second and the program the fourth of `sc qc`), which does not change with the language. Proven with German and French fixtures. From the Pitwall 1.1 work (a84c7fb5f), lost when the merge took ADR 0056's crate, and extended to the exit codes and the pid that crate reads.

### `paddock-service`: the elevated step on Windows is waited for, not timed out
- The elevated install is no longer given up on after 120 s (the UI reported failure while it still ran). `Elevator::run_elevated` takes a backstop `ceiling` (`ELEVATED_CEILING`, 15 minutes, replaces `ELEVATED_TIMEOUT`; the protected install of `privileged` keeps its `ELEVATION_TIMEOUT` as its ceiling); the Windows adapter waits in 30 s slices and logs that it is still working; new `port::elevated_result` and `ElevatedEnd` turn the end into the exit code, or, for a program still running at the ceiling, an error that says it was not stopped and may still finish (not "exit code 1"). A failed wait (`WAIT_FAILED`) ends it at once with the Windows error code (`ElevatedEnd::WaitFailed`), never spun on; the slice loop is the pure `port::wait_in_slices`, tested on every OS. Declined and a non-zero exit are reported as before. The words are neutral (no app's next step); A run still going at the ceiling, or a wait that broke, is the new `RegisterError::StillRunning` (not retried: another try would ask again; a repair ends with it as `Unavailable`), and `privileged::run_elevated` reports it as the new `ElevationError::StillRunning` ("The elevated step is still running and was not stopped; it may still finish.", neutral: Dyno adds "Look at the helper in Settings again in a few minutes." for turning the helper on and off), kept apart from a missing prompt program, where it used to read exit code 1 as `Failed`. (From the Pitwall 1.1 work, ported onto ADR 0056's crate; `sc.exe` by full path was already in it: `RealSystem::run` resolves every system tool from the system folder.)

### `paddock-proc`: the instance lock re-checks a held lock; `is_held` becomes `is_held_settled`, new `is_held_now`
- `InstanceLock::claim` reports a lock held only after `HELD_CHECKS` (5) consecutive checks `HELD_TICK` (100 ms) apart, so a lock that only a spawning child's copy of the descriptor holds is not taken for a holder (macOS, any spawn); a held lock now costs about 400 ms to report.
- Breaking: `is_held(path)` is renamed `is_held_settled(path)` (the same re-check and wait), for a one-shot decision. New `is_held_now(path)`: one check, never waits, only for a loop where a held reading leads to waiting and looking again at the caller's own pace (a supervisor); a false "held" there only delays. With the waiting probe in a supervisor's look, every look waited 400 ms on a held lock and the counted waits stretched twentyfold (Dyno's link, CI 7257). `held_state(path)` (from Dyno 1.1.0) keeps its settled answer and is the third reading, `HeldState::Unknown`. Dyno 1.1.0's `dyno_agent::instance::is_held` and its link still use the settled probe; moving the link to `is_held_now` is Dyno's change.

### `paddock-service`: stop timeout in the spec
- `SpecBuilder::stop_timeout_secs(u32)` / `ServiceSpec::stop_timeout_secs()` (default 60, 1 to 3600, a typed `SpecError` otherwise): the systemd `TimeoutStopSec=` and the `ExitTimeOut` of a launchd daemon (a user agent's plist has none). A service that must finish a running job before it stops (Pitcrew, ADR 0009) sets 300. A launchd user agent and a Windows service ignore the stop timeout. There is no network-wait option: a system unit already orders after `network-online.target`, and a `systemd --user` instance cannot order after that system target, so a user service retries its own network use. Defaults render the same files as before (goldens unchanged). An AppImage's program is already copied to a stable place before a unit points at it (`backend::choose`, `system::stable_copy`), as Pitcrew's own code did; neither refuses it.

### `paddock-service`: `StartWatch`, the wait for the service is judged by what the OS shows (ADR 0056 amendment)
- New port `StartWatch` (`reset()`, `poll(&StartObservation) -> StartVerdict { Waiting, StillWorking(note), Up, Refused(seen), Failed(why) }`) and `Manager::with_start_watch(Box<dyn StartWatch>)`. The verdict is an input of the repair's state machine: `OsResult::Looked` carries `verdict: Option<StartVerdict>` and `replace_bounded` takes the watch as an argument (breaking for a direct caller: pass `None`). `None` verdict (no watch, or a backend that cannot observe the job) keeps the fixed `Timings::start_wait`; a judged wait is ended by the judge (or a cancel), never by `start_wait`. `Refused` is another cycle (still bounded by the version's attempts), `Failed` ends the repair `Failed` naming what was observed, the registration stays. `Up` from a watch never settles the service (only the look's own answer, with the process's identity, does).
- `StartWait` (module `start_wait`, re-exported) is the recommended watch, over `paddock_proc::StartJudge`: patience in polls, not seconds. A job the OS has not started yet spends no patience, a running job with flat CPU for a minute is stuck unless the system has stopped its process (then it is waited for with a note), a job that vanishes fails only after three missing looks in a row, one that restarts three more times with a non-zero exit is a crash loop, an unreadable run state never fails, and `START_CEILING_POLLS` (200) ends a wait that is neither answering nor stuck.
- `Backend::observe_start() -> Option<StartFacts>` (default `None`: systemd and Windows keep the fixed wait); the launchd backends answer from one `launchctl print` (job, pid, runs, last exit) plus the process's CPU time and run state. New `System::cpu_time(pid)` and `System::run_state(pid)` (defaults `None` and `Unknown`; `RealSystem` reads them through `paddock_proc` by process identity; `FakeSystem::set_cpu_time` and `set_run_state`).
- The crash model's alphabet grows by the OS behaviours only a judge tells apart: `Mac/Looping` (default run), `Mac/WatchedLate` and `Mac/WatchedNever` (long run).

### `paddock-service`: optional `KillMode` for the systemd unit
- New `KillMode` (`ControlGroup`, `Mixed`, `Process`, `None`; `KillMode::systemd()` is the unit's word) and `SpecBuilder::kill_mode(mode)` / `ServiceSpec::kill_mode() -> Option<KillMode>`. `render::systemd_unit` writes `KillMode=<value>` after `TimeoutStopSec` only when the spec sets it; a spec that does not renders the same unit as before (no golden changes). The type admits no bad value, so `build()` has nothing to validate. launchd and Windows ignore it. For a service that starts helpers it must not take down with it (`Process`, `Mixed`).

### Pitwall: the tray popup shows widgets you choose (family ADR 0035)
- The popup is the shared `pd-tray-popover` with the widget area: Server, Activity, Memory, Loaded models, Downloads, Updates and Recent errors. The default shows Server, Activity, Memory and Loaded models and fits the family's 520 px cap whole in its worst state (a CI check, `e2e/tray.e2e.ts`). Models, downloads and errors open their page; a download in progress is a working widget with its progress and Cancel.
- Every value, tone, row count and the "nothing to do" decision is Rust: `pitwall_core::widgets` (the catalogue, `Facts` fed by the live feed, the builders, the header status and the surface notice for a lost server or apps waiting to pair). The UI only draws; the mock serves the engine's recorded output for the scenarios `demo`, `empty`, `worst`, `down`, `paused` and `connecting` (`popover-fixtures.json`, checked on every test run).
- The layout is the app's own (`popup-widgets.json` in the data folder, lenient and versioned through `paddock-widgets`, one level of undo). New commands: `popover_view`, `popover_values`, `popover_header`, `popover_shape` (the popup and Settings), `edit_popover` (Settings) and `quit_from_tray`; the app pushes `pitwall://popover` after any change. `cancel_download` is open to the tray.
- The popup's footer matches Dyno's: "Open Pitwall" right-aligned beside a ⋯ menu (Customize widgets…, Pause or Resume serving, Release memory, Settings…, then Quit Pitwall). It replaces the two banners and the three buttons: apps waiting to pair is the popup's notice, model updates are the Updates widget. "Customize widgets…" opens Settings at the new Tray popup page through the shared dialog re-targeting.
- Adopting from Dyno's widgets line (no change of its own): `sendDialogInputs` / `followDialogInputs` and the Settings window's `anchor` input in `@decryp7/paddock-ui/shell/dialogs` and `.../shell/settings/window`, as in `dyno/widgets-c2`.

### `@decryp7/paddock-ui/widgets`: a stale live widget says "As of 14:30", not "Paused at 14:30"
- The frame's stale label for a live kind is "As of <time>" (half width: the time alone). "Paused" read like a paused server or service when the whole feed was lost. Apps asserting the old wording update their specs.

### Pitwall: Offline mode is removed
- Offline mode is removed; settings saved with it still load. The Settings > Network switch, the "Offline mode" mark on the dashboard and the offline messages are gone, and `pitwall status` no longer prints "(offline mode)". Pitwall's other network behaviour is unchanged: it reaches only Hugging Face and GitHub, only for what you ask for (and the model update check you turn on), and model serving stays local.
- `pitwall pull`, search and file lists no longer report "server not running" (exit 3) when the network is down: they exit 4 with a message naming the host that could not be reached.
- Developer note: the diagram kit's `sequence()` takes an opt-in `selfLeftOnLast` that draws a self-message on the last lifeline to its left; Pitwall's diagrams use it, other apps' diagrams are unchanged.
- Developer note: new management `ErrorCode::Upstream` (wire `upstream`, HTTP 502, CLI exit 4) for an outside host that could not be reached, refused or sent bad data; a blocked download URL is now `badRequest`. `api.types.ts` and the Tauri 502 fallback mirror it.
- Developer note: `paddock-pitwall`'s `Health` has no `offline` field (an old server's extra field is ignored).

### Outlined Material fields: room for the floated label
- `@decryp7/paddock-ui` scss (`_material.scss`, built into `css/material.css`): a labelled outlined `mat-form-field` is `--pd-control-height` plus 8 px above and below its text row (40 / 44 / 48 px at compact / standard / comfortable), so the floated label in the notch never overlaps the text and the text keeps at least 8 px from the outline's inner edge. A textarea keeps the same top and bottom padding and grows from there (its first line no longer runs under the label). A field without a label (a toolbar filter, the paginator) stays the control height; a select's arrow box is one text row, so a select is as tall as an input beside it. Material places the label and sizes the notch from the same height. Forms in every app get taller labelled fields; a layout that aligned a labelled field with a 28 px control on one line re-checks its alignment. The gallery's "Material controls" adds a value field, a textarea and an unlabelled field, and `e2e/material.spec.ts` measures the geometry in both themes at standard and compact density.
- New `.pd-field-row` in `controls.css`: a flex row whose items share one vertical centre, for a row that mixes a labelled field (44 px), a field without a label (28 px) and buttons (32 px); the gallery's "Material controls" shows one and its e2e measures the centres within 1 px at every density. The design guide says not to mix them in one row otherwise. `.pd-btn-row` and `pd-table`'s toolbar already centre their items.
- Adopting: apps with labelled outlined fields re-capture their documentation screenshots (the fields are taller). Dyno's rule dialog takes its toggles' height from `--mat-form-field-container-height` (the labelled field), and the Manage layouts rename buttons in `@decryp7/paddock-ui/workbench` do the same, so their centres stay on the field's. This change lands after the Dyno and Spotter tags.

### Settings window: a page can set the footer's status line
- New `settingsPageStatus(text)` and `SettingsStatus` in `@decryp7/paddock-ui/shell/settings/window`: a settings page calls `settingsPageStatus(() => …)` in its injection context, and the Settings window's footer shows that text (read reactively, a signal or computed) instead of "Changes are saved as you make them." while the page is shown; it is cleared when the page leaves, and a null or empty text keeps the default. A notice of the change just made still comes first. `settingsWindowProviders` provides `SettingsStatus`; outside a Settings window the call does nothing. The Notification channels page uses it: while its editor is open the footer says "The channel is applied when you save it."

### Settings window: a page can hold the close until its edit is saved
- New `settingsPageCloseGuard(guard)` and `SettingsCloseGuards` in `@decryp7/paddock-ui/shell/settings/window` (types `SettingsCloseGuard`, `SettingsCloseVerdict`): a settings page that saves by itself, outside the window's own drafts, says what a close should do each time the window is asked to close (Close, Escape, Cmd/Ctrl+W, the OS). `wait` (with the setting's `label`) keeps the window until the page's save settles and then asks again (a typed value saved after a pause is never lost to a quick close); meanwhile the footer says "Saving <setting>…" (new string `pd.settings.saving`), and after `STILL_SAVING_AFTER_MS` (4 s) the window says "Still saving <setting>." with **Close anyway** and **Keep waiting** (new strings `pd.settings.still-saving`, `pd.settings.still-saving.keep`): the save goes on whatever the user chooses, Close anyway closes, and Keep waiting stays and asks again after the same delay, so a close is never held without bound; `warn` shows "<what> was not saved: <why>" with **Close anyway** and **Keep editing** (new string `pd.settings.not-saved.close`); `close` lets it go. A wait comes before a warning, a guard that throws never keeps the window open, and the window's own unsaved-drafts question still comes first. Quit and the app's exit close dialog windows without asking their pages (a `paddock-window` test pins it). `settingsWindowProviders` provides `SettingsCloseGuards`; outside a Settings window the call does nothing. Pitwall's settings page is the first user.

### `installTestKit`: timer globals are put back after every test, and the test that replaced one fails (`@decryp7/paddock-ui/testing`)
- The kit now restores spies before switching back to real timers, records the real timer globals (`setTimeout`,
  `setInterval`, `requestAnimationFrame` and their kin) at the first install in a worker, and after every test puts back any
  it finds replaced. A leftover that is not a spy fails that test with the names, reported after every `afterEach` (so
  Angular's TestBed clean-up still runs); a leftover spy (one made on the real timer before `vi.useFakeTimers()`) is put
  back without failing. A `vi.spyOn(globalThis, 'setTimeout')` made under fake timers left a fake bound to an uninstalled
  clock behind (Vitest restores a spy again at every `restoreAllMocks`, even after `mockRestore`), and every later spec in
  the worker that waited on a real timer hung until the 5 s timeout (CI runs 7257, 7274 and 7276).
- Any timer patch made at collection time or in `beforeAll` (for example `manualFrames()` called in a `describe` body) is
  undone before each test: make it in the test or in `beforeEach`.

### `rasterizeFitting`: a rasterizer that throws at once is no snapshot (`@decryp7/paddock-ui/workbench/panels`)
- A rasterizer that throws before returning its promise now gives null, as one that rejects does, instead of an exception.

### `paddock-build`: no empty sidecar copied over a built program (`Build::apply` returns `Applied`; new `sidecars` module)
- While any `bundle.externalBin` sidecar is an empty placeholder, `Build::run` sets `TAURI_CONFIG` so tauri-build sees no `externalBin`
  (it copied the placeholder over the `target/<profile>/<name>` that cargo had just linked, leaving a 0-byte program), removes the empty
  copies older builds left, and reruns when a sidecar file changes. The pure parts are `paddock_build::sidecars::{is_placeholder,
  any_placeholder, hide_external_bin, profile_dir, copy_paths, stale_copies, remove_files}`; `Build::apply` now returns
  `Applied { plan, tauri_config, removed }` instead of `Plan`, and `Plan` has `copies`. Pitwall and Pitcrew build through
  `paddock_build::Build` (their `build.rs` is one call and their `windows-app-manifest.xml` copies are gone). Dyno switches after its 1.0 tag.

### `DialogFrame`: `contentView`, so a dialog's header, footer and body never show different steps (`@decryp7/paddock-ui/shell/dialogs`)
- New optional input `contentView` on `DialogFrame` (the mounted content's change detector; `DialogShell` and `DialogHost` set it). `render()` now checks the content together with the frame. Before, a `run` action that changed the content's state (a wizard's Continue) refreshed the header slot and the footer at once while the body, which sits in the host's view, followed on the next tick: for one frame the stepper and the buttons showed the new step over the old, taller body (Pitcrew's register window overflowed its body by 165 px).

### Channels page and Settings footer: labels, host display, family look, switch, `autosaves`
- `ChannelEventDecl.label` is required (sentence case); the picker and the table's Events column show it, the id only for an event the app did not declare.
- The Name column shows the host (`hooks.example.com`, `ntfy.sh/topic`) with the whole address as tooltip and accessible name; Events is wider.
- The page sits in a card with the family's control height and shape; the home-network control is a switch with its help text aligned; "Other events" is behind Show advanced (names a channel already has stay visible).
- `SettingsPageDef.autosaves` (default true). A page with its own Save button declares `false` and the Settings footer then omits "Changes are saved as you make them."; the channels page does.

### `paddock-net`: a public-address limit for `check_host`, and no TLS stack without the `http` feature (additive)
- `PublicAccess::{Policy, Deny}` and `Egress::check_host_with(host, port, lan, public)`: with `Deny` a name that resolves to any
  public address is refused (`Refusal::TooFar(Class::Public)`, "the name points at a public address"), so a connection that is
  not encrypted (Sighter's VNC client) reaches this computer and private networks only. `check_host` is `check_host_with(..,
  PublicAccess::Policy)`: no change for existing callers.
- The workspace entry for `paddock-download` has no default features; `paddock-net`'s own `http` feature (on by default) enables
  `paddock-download/http`, and `paddock-updater` (feature `tauri`) and `paddock-shell` enable it themselves, so they build as
  before. An app that takes `paddock-net` with `default-features = false` for the address classes, `Lookup` and `check_host`
  compiles neither ureq nor rustls; `paddock-net/tests/it/slim.rs` checks the graph. Apps with their own path dependency on
  `paddock-download` are unchanged.

### `paddock-channels`, `paddock-net` and the channels page: a home-network switch and a grouped event picker (additive)
- `ChannelConfig.allow_lan: bool` (wire `allowLan`, serde default false, so files and engines from before it load unchanged), for
  a webhook, an ntfy server and an e-mail channel's SMTP host. With it on, validation accepts a private address (`paddock_net::host_may_be_lan`: an IP literal that `classify` calls `Lan`, or a
  single-label / `.local` / `.lan` / `.home.arpa` / `.internal` / `.localdomain` name) and plain `http://` to it; with it off,
  such an address is refused (https too) and plain http stays for this computer only. Link-local (169.254/16, fe80::/10) stays
  unreachable: `paddock-net` classifies it `Never`. `PostRequest` has a new `lan` field; `EgressPoster` sends a `lan` channel
  with `Request::plain_http_on_lan()` and any other with `Request::without_lan()`, so one egress built with
  `channel_policy(Reach::Lan)` serves both and only the switched channels reach private networks. Offline mode still blocks
  every channel.
- `paddock-net`: `Request::without_lan()`, `Request::plain_http_on_lan()` (opt-in per request; a policy without `Reach::Lan`
  ignores the second), `host_may_be_lan`, and `Seen::reach` on `FakeWire`. Both are one `LanAccess` value (`Policy`, `Deny`,
  `PlainHttp`) on `Request::lan` and `WireRequest::lan`, which `UreqWire`'s connect-time guard applies to the very addresses it
  connects to (`PlainHttp` needs every address private, so a name that also answers with a public address, or answers
  differently the second time, is refused). `classify` now reads NAT64 (`64:ff9b::/96`, `64:ff9b:1::/48`), IPv4-compatible
  (`::a.b.c.d`) and 6to4 (`2002::/16`) addresses by the IPv4 inside, and calls site-local `fec0::/10` never reachable. Settings
  validation parses addresses with the `url` crate, as the network layer does. Existing requests behave as before.
- E-mail now goes through the outbound policy (it ignored Offline mode and reach before). **Breaking, before v1:**
  `LettreSender` is no longer a unit struct: `LettreSender::new(egress)` takes the app's `Egress` (the one built with
  `channel_policy(..)`), and `MailRequest` has a `lan` field. Before connecting, `LettreSender` calls the new
  `Egress::check_host(host, port, lan)`: Offline refuses with nothing resolved or connected, the allow-list applies, every resolved
  address is checked against the reach (a private SMTP server needs `allow_lan`; link-local and metadata never), and the socket is
  opened to the checked address (the TLS name stays the host), so a name cannot rebind. Offline and policy refusals are
  `SendError::Invalid` (not retried). Validation also refuses a private SMTP host without the switch, and the page shows the
  switch for e-mail again.
- `@decryp7/paddock-ui/shell/channels`: `ChannelConfig.allowLan` (generated; `parseChannel` reads a missing value as false), the
  draft's `allowLan`, and on the page a checkbox "This channel is on my home network (allow a private address)" with helper text.
- `defineChannelsSettingsPage({ events })` takes the app's `ChannelEventDecl[]` (`name`, `group`, `description`; also the
  `CHANNEL_EVENTS` token, `groupEvents`, `unknownEvents`, `toggleEvent`). The page then lists grouped checkboxes (a fieldset
  per group, the description as help text); names a channel has that are not declared show under "Other events" as removable
  chips and are never dropped, and a name can still be typed there. An app that declares no events keeps the free-text field
  exactly as before. The shell demo declares events and shows both.
### `paddock-proc`: a stopped process is waited for, not called idle (ADR 0031)
- New `RunState { Running, Stopped, Exited, Unknown }` and `run_state(ProcessId) -> RunState`, identity-checked (a pid handed on is
  `Exited`): macOS reads `pbi_status == SSTOP` from the `proc_pidinfo` call that also gives the CPU time, Linux `/proc/<pid>/stat`
  field 3 (`T`, `t`), Windows says `Unknown`. `CpuSample` has a new `stopped: Option<bool>` from the same call.
- `StartProbe` has default methods `pid() -> Option<ProcessId>` (None) and `run_state()`; a probe that names its process now gets
  `Liveness::Paused` from `StartWatch` while it is stopped (SIGSTOP, App Tamer). New `liveness_of(id, exited)` for users of
  `StartJudge` that build their own readings. Before, nothing produced `Paused`: a stopped child showed no CPU, became
  `StallCause::Idle` (stuck) and was killed or offered a Retry that killed it.
- New `StallCause::Paused` (not stuck, `StallAction::Wait`): "{what} is paused by macOS or another app; it goes on when it is
  resumed." The judge says it once per pause; no tick counts and nothing resets while paused.

### `@decryp7/paddock-ui/widgets`: widget area, frame and chooser (ADR 0035, WP-B)
- New entry point: `pd-widget-area` (a layout's widgets on the surface grid, with the surface notice and the empty layout),
  `pd-widget-frame` (loading, ready, empty, calm empty, error, working and stale, the loading twin made of the app's own template with
  `pdSkeleton` parts), the `*pdWidget` and `*pdWidgetOption` template directives and `pd-widget-chooser` (CDK drag-drop, Alt/Option
  Up, Down, Home and End keyboard reorder announced through `LiveAnnouncer`, a Material row menu, Half / Full toggles, "Added", the
  limit and the undo snack bar driven by `canUndo`). It draws the generated types of `paddock-widgets` and emits `Edit` values.
- The chooser shows presets when the surface has any (apply, save as, delete, with the undo toast on apply); `pdWidgetOf` types a kind
  template's value. `pd-tray-popover`'s content becomes a named, focusable region (`tabindex="0"`, `role=region`) while it scrolls.
- Review fixes: the undo toast opens once per edit the engine confirms (never for a view that merely arrives with `canUndo`); deleting a
  preset asks first and moves focus on; kind icons are 14 / 16 px; the tray popover shows a fade and a thin scrollbar while it scrolls; menu
  keys follow the platform (Option glyphs on a Mac, Alt elsewhere); moves are announced when the engine's view shows them; `error` input
  for a refused edit; span is clamped to the columns; the one preview breakpoint is 880 px (the ADR's); `pd:check-circle`.
- `pd:` glyphs `grip`, `arrow-up`, `arrow-down`, `to-top` and `to-bottom`. Gallery page "Widgets" with a Playwright spec (sizes,
  loading height, focus order, keyboard reorder, the menu clear of the focus ring, axe in both themes and high contrast). Design guide
  section 8 gains "Widget area and frame" and "Chooser"; "Tray popups" and "Skeletons" are amended.
### Tokens: `--pd-meter-neutral`, `--pd-skeleton-raised`, `--pd-skeleton-raised-shine`
- `--pd-meter-neutral` (dark #7c8593, light #6b7381) is a meter's neutral fill (disk space, quotas): 3:1 or more on surface-1, -2 and
  -3 and against its track (`--pd-chart-grid` over surface-2 and -3). `--pd-chart-neutral-bar` stays for charts; on a surface-2 widget it measured 2.8:1 in dark (ADR 0035).
- `--pd-skeleton-raised` and `--pd-skeleton-raised-shine` are the skeleton pair for content on a surface-2 fill, where
  `--pd-skeleton` (the surface-2 colour) vanishes. `npm run test:tokens` checks both.
### `paddock-widgets` and `@decryp7/paddock-ui/widgets`: the engine decides which empty state is calm (ADR 0035)
- `WidgetState::Empty` gets `calm: bool` (serde default `false`; generated TypeScript `calm: boolean`): `true` means "all good" and is
  drawn as one calm row with a success check, `false` means "nothing here yet" and is drawn with the info icon and the next step.
- Breaking, before v1: `pdWidgetCalm` on `*pdWidget` and `[calm]` on `pd-widget-frame` are removed; the frame reads `calm` from the empty
  state. Apps drop `[pdWidgetCalm]` and set `calm` in the engine.

### `@decryp7/paddock-ui/widgets`: chooser polish
- The keyboard hint wraps balanced (no lone last word). The "Add a widget" list scrolls inside a box (`max-height: 22rem`, focusable so the
  keyboard scrolls it) and shows a bottom fade (tokens only) only while more rows wait below. The row icons stay 16 px, as in Dyno's chooser.

### `paddock-widgets` and `@decryp7/paddock-ui/widgets`: indeterminate progress
- `Progress::Unknown` (wire value `"unknown"`, TypeScript `"unknown"`): work whose size and finished count the engine does not know. The
  working frame draws the title, the phase and an indeterminate bar with no count text (quiet under reduced motion like the other bars).
  Code that matched `Progress` exhaustively gets a new arm; `progressText` returns an empty string for it.

### `paddock-widgets`: new crate for widget layouts (ADR 0035, WP-A)
- A pure crate for layouts of widgets on a surface (popover, dashboard, menu bar): the app's closed `Catalogue`, `Layout`
  and `Placement`, limits on every read and edit, lenient versioned `read` and `Stored` (a layout that cannot be read gives the defaults and one note and is kept and written back unchanged until the first
  edit, a newer one for good; a bad entry is dropped alone with a count), `Edit` and `apply` with one level
  of undo, `LayoutView` for the chooser and the `WidgetState` envelope. Wire types are generated into
  `ui/projects/paddock-ui/widgets/generated/widgets.ts`. Dyno's own copies of this model go in WP-C.

### `paddock-shell`: `Builder::diagnostics_installed`
- `Builder::diagnostics_installed()` says whether Report a problem was set up, so an app's composition test can assert that a test place does not (Dyno).

### `paddock-diag`: the log window is shared between the app's processes and is 4 MB
- `window::log_window` gives each process (`<id>.<day>.log`, `<id>-<process>.<day>.log`) an equal share of the window, newest files first within it; what a small process does not use goes to the larger ones. A chatty app log can no longer push a background process's log out of the report (Dyno's agent). `LOG_WINDOW` is 4 MB (was 2 MB); at most `MAX_LOG_FILES` files per process.

### `paddock-diag`: the settings file in a report can be named
- `builtin::Settings::file(name)` and `tauri::Setup::settings_file(name)` report that file of the config folder (masked, listed
  under its own name) instead of `settings.json`; the shell demo passes `shell-settings.json`, so a report never shows an app's
  own `settings.json` (another format) as the shell's. The default stays `settings.json`.

### `paddock-shell`: the shell keeps its settings in its own file
- `logging::install` and the shell's settings service read and write `shell-settings.json` in the app's config folder
  (`logging::SHELL_SETTINGS_FILE`, `shell_settings_path`), not `settings.json`. An app that keeps its own `settings.json` in
  that folder in another format (Dyno's agent) lost it on every start: the settings service took the flat file for a damaged
  one and moved it aside as `settings.json.corrupt`. The log installer also reads the file the service writes now (the service
  used Tauri's `app_config_dir`, the installer the app's folder: the saved log level was never found). The default settings
  file moved with it; no migration (no app is released on the shell's settings yet, and the apps outside the shell never
  used this path).

### `paddock-service`: a pending or running launchd job is never stale; shared launchctl helpers
- `JobReport::stale()` no longer counts "has a launch constraint and is not running": every healthy `SMAppService` job has `has LWCR`, so a pending job at login read as refused and the repair killed the healthy agent (Dyno B4; Pitwall 1.1 had the same logic). Stale now means found, not running, and spawn failed, exit 78 or "needs LWCR update". New `JobReport::needs_repair(answers)` (stale and the service does not answer) is the one decision for every app, and `JobReport::describe()` the observed state in words for logs and messages. Also affects `Job::Refused` in the launchd backend (a running job is never refused).
- New `parse::launchctl_output` (stdout of a successful `launchctl` call through the `System` port, bounded and read while it runs; output past the cap comes back truncated) and new public module `launchctl` with `job_report` (`None` = launchd could not be asked, distinct from "does not know the job") and `bootout` (exit 3, 113 or "No such process" is success), moved out of the launchd backend. Pitwall uses them and drops its copies; Dyno and Pitcrew adopt them on their own branches.
### Family Material density and shape: one section of `_material.scss`, on `body` (ER-21)
- Shared surfaces drew 56px fields with large type, pill buttons and tall segmented controls where the host app's Material theme
  differed from the bridge. Root cause (Material 22.2.4): `mat.theme` emits density tokens only when the scale is not 0, so an app that
  loads no `paddock-ui/css/material.css` gets Material's own defaults (Pitcrew: its `angular.json` lists none; Debrief and Spotter list
  none either), and an app with its own theme at another density fights the bridge (Pitwall: density -2 on `:root`).
- The geometry and type of the controls the shared surfaces draw (buttons, the outlined form field and select, the button toggle,
  the icon-button, checkbox and radio state layers, chips) are now ONE section of `scss/_material.scss`, set on `body`, not `:root`:
  a custom property on a descendant beats any `html`/`:root` theme, and the cdk overlays (select panels, the undo snack bar) inherit
  it. This covers every shared settings page and panel, the setup and report-problem dialogs, the workbench dialogs, `pd-field`, the
  schedule editors and the toast, with no per-component copy. A spec keeps every such token in that section and nowhere else in the
  file. Moved into the section as well: the outlined label sizes, the focus outline width, the subscript size and font, the icon-button, checkbox, radio
  and chip geometry. (The earlier per-host `PD_FAMILY_CONTROLS` block is gone; nothing needs it.)
- **This applies only to apps that load `paddock-ui` `css/material.css`.** An app that does not (today Debrief, Pitcrew, Pitwall and
  Spotter on main) keeps Material's own sizes until it adopts the bridge; C61 lists them. Dyno loads it: its toolbar height now comes
  from `--pd-button-height` (`styles.scss` no longer sets `--mat-button-*-container-height` on `:root`). A family-section `--mat-*`
  token set on an app's `:root` or `html` is dead: apps tune the family through `--pd-*`.
- Dyno: every family control that reads `--pd-button-height` (the dialog footer buttons, the Settings search box, the Material
  buttons) now matches Dyno's field height (`--control-h`): 28 px in Standard instead of the family's 32, 32 in Comfortable, 24 in
  Compact (Dyno sets it on `:root, :root[data-density]` so the family's compact and comfortable rules do not win). Measured on Dyno's
  Processes page: button and field equal at all three densities. Dyno screenshots that show these controls and need retaking before
  the Dyno tag: `settings-{light,dark}`, `settings-menu-bar-{light,dark}`, `alarms-rules-{light,dark}`, `diagnostics-{light,dark}`,
  `widgets-edit-{light,dark}`, `backup-{light,dark}`, `reports-{light,dark}`, `web-search-{light,dark}`, `tray-{light,dark}`, and the
  dialog images of `e2e/screenshots-dialogs.spec.ts` (every dialog's footer buttons).
- New conformance check C61 (report-only): every app's `angular.json` loads `paddock-ui` `css/material.css`, and no app has a
  `mat.theme` of its own.
- When `shared/channels-lan-events` meets this branch, delete the channels-only `:host` density block in
  `ui/projects/paddock-ui/shell/channels/page/src/styles.ts` (lines 4-7 there); this section replaces it.




### `paddock-updater`: every build says how it installs (breaking: `UpdatesBuilder`, `UpdateStatus`)
- Pitcrew 1.1 built its `UpdatesBuilder` with a key and no `.installer(..)`: an update downloaded, then "Restart to update"
  failed with "this build has no installer" and "Install when the app quits" recorded a failed install the user met at the next
  start. A second app had the same wiring trap, so it is closed as a class (ER-21).
- `tauri::install` refuses a builder that says neither `UpdatesBuilder::installer(..)` nor the new `UpdatesBuilder::no_install()`
  (`InstallError::InstallerUndeclared`), at the app's start, with or without a key, so the app's own start test fails.
  `no_install()` is for a build that only notifies (the unsigned shell demo). Conformance check C59 is the static half: a file of an
  app's `src-tauri/` that calls `UpdatesBuilder::new(` also calls `.installer(` or `.no_install()`.
- The engine refuses `Updater::begin_download` (and so `updates_download`) in a build without an installer, with `InstallFailed`
  ("this build has no installer", next step: the releases page), after the out-of-turn and not-available answers: nothing is
  downloaded that could never be installed.
- New command `updates_open_releases` (no argument): the engine opens the build's own releases page through the app's `Files`
  service. The `pd.updates` dialog contract no longer lists `files_open_url` (least privilege: a window cannot name an address).
  `pd.about` still has `files_open_url` for its releases link (a no-argument `about_open_releases` would narrow it; left for later).
  `UpdatesBackend.openReleases()` is the new port method.
- `install_on_quit(true)` and `prepare_restart()` answer Busy first when out of turn, like `begin_download`; the in-memory UI
  backend follows the same order.
- Updates dialog: a build that cannot install (no key, or `no_install`) offers "Open releases page" (`UpdateStatus.releasesPage`,
  through `updates_open_releases`, which replaces `files_open_url` in the `pd.updates` contract) as its primary action, with "Check again" secondary.
- `UpdateStatus` has `can_install` (TypeScript `canInstall`); `Updater::can_install()`. `Updater::install_on_quit(true)` and
  `prepare_restart()` refuse without an installer at the request. Shell demo declares `no_install()`.
### `@decryp7/paddock-ui` (`shell/about`): the Updates dialog follows `canInstall`
- A build with `canInstall: false` offers no Download, "Restart to update" or "Install when the app quits"; an available update
  says to download the new version from the releases page. `UpdateStatus.canInstall` is required on the wire.
### `@decryp7/paddock-e2e`: `pressMod`, `pageModKey`, `modKey`
- New keyboard helpers: `pressMod(page, 'Mod+Shift+P')` presses a shortcut with the modifier the page binds `Mod` to (Cmd for a Mac or
  iOS navigator, Ctrl otherwise, the same test as paddock-ui's `currentPlatform`), not the host's like Playwright's `ControlOrMeta`.
  WebKit on a Linux runner emulates a Mac (`devices['Desktop Safari']`), so `ControlOrMeta` pressed Ctrl where the app wanted Cmd and no
  shortcut fired (CI run 7134, Dyno's WebKit leg). `WorkbenchPalette.open` and Dyno's e2e use it.

### `pd-jobs-status`: a visible heading
- The Jobs popover has a visible heading (the popover's name, "Jobs") above the list, and the popover region is named by it (`aria-labelledby`), so a picture of it says what it is.
### `paddock-chromium`: Chromium builds start without their testing field trials
- A `Flavor::Chromium` browser (Chrome for Testing: the runtime store's and CI's) starts with
  `--disable-field-trial-config` (`launch::NO_TESTING_FIELD_TRIALS`), as Puppeteer and Playwright do; branded Chrome and
  Edge never apply that config and get no switch. On Windows CI the config's network-service sandbox could not start
  for a browser in the runner's user folder (all 12 Chrome logs of runs 7149 and 7154: "Sandbox cannot access
  executable", launch error 45), and Chrome started the network service again unsandboxed. Real-browser loads were lost
  with `net::ERR_ABORTED` in those runs, 3 to 4 s later, when the profile's own requests failed too.
- `command_line` takes the browser's `Flavor`, and the command line has one `--disable-features` switch: the quiet
  features (now `launch::QUIET_DISABLED_FEATURES`; the switch left `QUIET_FLAGS`) and any the caller passes in
  `extra_args`, merged without repeats.
- New `Chromium::helper_starts() -> Result<Option<HelperStarts>>` (`started`, `failed`, `network_sandbox_failed`,
  `network_sandbox_given_up`, from the browser's own histograms; `None` when it does not say), for tests and diagnostics.
- CI's test-browser installer (`conformance/ci/install-test-browser.mjs`) grants app containers (S-1-15-2-1, S-1-15-2-2)
  read and execute on the browser folder on Windows, as Program Files has them.
- The same switch in the two driver copies still to move onto `paddock-chromium` (plan X14): Spotter's `spotter-render`
  (`args` now takes the browser's `Flavor` and the caller's extra arguments, which it places before `about:blank` with
  their features merged into its one `--disable-features` switch; they used to come after the start page) and Debrief's
  `chromium-driver` (`command_line` takes the `Flavor`).
- Confirmed by CI run 7170: on Windows, five rounds of the real-browser tests (25 browsers, Chrome logs kept) had no
  failed sandbox start, no second network-service start, no failed sign-in request and no `net::ERR_ABORTED`.

### `paddock-proc`: the start judge, the single-instance lock and discovery hints (ADR 0031)

- `StartJudge`, `StartWatch`, `Patience`, `StallReport`: a start is judged on liveness, a ready handshake, progress
  ticks and the tree's CPU time, counted in ticks; no wall-clock give-up for a working process.
- `InstanceLock::claim` (`Acquired`/`Held`/`Unsupported`) and the `hint` module (a discovery file is only a hint).
- `paddock-chromium`: the fixed `START_LIMIT` / `LaunchOptions::start_limit` are gone. A start is judged on the browser's run state (`LaunchOptions::patience`, `LaunchOptions::cpu_sampler`); a start the caller's `max_lifetime` ends says "did not start within N s (its time limit)". `Chromium::start_page`'s wait stays (C51 lists it). A browser that starts but does nothing is now given up on after the idle patience (60 s, or the 300 s hang guard when it cannot be observed) instead of 20 s; a stuck start fails with `Error::Launch` carrying the reason (a refused DevTools port is still `Error::Connection`).
- `StartJudge` reports a stall once per episode (the slow note once); the hang guard also counts ticks without any CPU reading. `ProcessSource::cpu_sample` returns the CPU time with the process's start time from the same OS call; `tree_cpu_time_from` drops a reading from another process (rule 53).
- Conformance check C51 (report-only): fixed start and spawn waits.
- `tree_cpu_time_from`, `tree_cpu_time_of` and `ProcessSource::cpu_micros` read the CPU time one pid at a time.

### `paddock-proc`: processes by identity (ADR 0033, rule 53)
- New `ProcessId` (pid plus `StartTime`), `Holder`, `Ending`, `TreeEnding`, `holder`, `usage::Row` and `usage::identity`. `kill_tree` (now returning a `TreeEnding`), `end`, `ask` and `terminate` take a `ProcessId` and act only if its pid still belongs to it: one handle on Windows, a pidfd on Linux, a check then the signal on macOS; skipped and refused kills are logged. `processes_mentioning` and `descendants_of` return `ProcessId`s. `ProcessId::of_recorded(pid, written_ms)` is for a pid read from a file. `Supervised::process()` is new.
- Walks follow parents by age: `usage::descendants`, `tree_memory_with` and the per-pid `tree_memory_from` (now taking a `ProcessId`) count a process as a child only if it started no earlier than its parent. `Table` rows are `Row { parent, rss, started }`, `ProcEntry` has `started`, `ProcessSource` has `started`.
- macOS start times come from `sysctl(KERN_PROC_PID)` (`p_starttime`), which also answers for setuid children and zombies.
- Windows: a supervised child's job members are its tree (`Job::members`, each confirmed with `IsProcessInJob`); `Supervised::kill` and the memory cap end the job first; nothing runs `taskkill /T`; `ask` holds a handle across its close request.
- `paddock-chromium` ends leftover helpers by identity; `paddock-ipc`'s `ClientConfig::is_alive` takes the `Discovery` and defaults to `discovery::is_running` (a file whose pid was handed on is stale).
- Clippy `disallowed-methods` in lint/clippy.toml (and every workspace): `libc::kill`, `libc::killpg`, nix `kill`/`killpg`, sysinfo `Process::kill`/`kill_with`. New conformance check C53 for kill programs, Win32 kills and open ADR 0033 follow-ups.

### Quit in the menu bar: `QUIT_CONTRIBUTIONS`, and clicks with no window open (`paddock-menu`, `paddock-shell`, `@decryp7/paddock-ui/shell`)
- Fix: no shell app had Quit in its menu bar: nothing contributed `pd.app.quit` (only the constant existed), so Cmd+Q did nothing. `provideNativeMenu` (so `provideShellPages` and `provideWorkbench`) now registers `QUIT_CONTRIBUTIONS` (the command `pd.app.quit`, `Mod+Q`, last in the app menu, group `quit`) for every app whose native menu port can quit (`tauriNativeMenuPort(ipc)` now has `quitApp()`, the shell's `app_quit` path); no app registers Quit itself. In the in-app menu on Windows the item reads "Exit" (`MENU_OS`).
- To change what Quit does, an app provides `APP_QUIT` (Pitwall: its `quit::request`); it never contributes a second `pd.app.quit`. Pitwall's own `pd.app.quit` contribution is dropped (1.1 branch `pitwall/1.1-quit`): it provides `APP_QUIT` (its quit flow) and `Builder::menu_quit_without_window` (`quit::request_from_menu`), so Quit in the menu bar works with no window open. New `Builder::menu_action_without_window(id, f)` (`paddock-shell`, the name Dyno 1.1.0 gave the same hook; registering an id again replaces it, and the Quit id panics): what a click on an app's own menu item does when no window is open (instead of only bringing the main window back); Pitwall uses it for "Quit Pitwall and stop serving". `QUIT_CONTRIBUTIONS` stays exported for manifest specs, which list what the frame adds.
- `ShellCore` has a new member `quitApp()`; the UI of a shell app that implements `ShellCore` by hand adds it.
- Fix: with the last window closed to the tray (destroyed), the menu bar still shows the last model but a click had no target window and was dropped. `paddock-menu` now hands a click on a shown item to a host-side handler when no window is the target (`NativeMenu::on_no_window`, `on_no_window_by_default`, `route::runs_without_window`). The shell installs its policy unless the app set a handler: Quit runs the shell's quit (as the `app_quit` command; `Builder::menu_quit_without_window` replaces it for an app with its own quit path), any other item brings the main window back as a Dock click does (the click itself is not forwarded: the new window is not listening yet).

### `paddock-jobs`: `WalkOptions::with_modified`
- `WalkOptions` has a new field `with_modified` (default false) and `WalkEntry` a new field `modified: Option<SystemTime>`: the walk reads a file's modification time from the same `stat` as its size, so a caller needs no second look at each file (Dyno's file finder). Code that builds a `WalkEntry` by hand adds `modified: None`.

### `paddock-jobs`: the `wire` module
- New `paddock_jobs::wire` (`WireSnapshot`, `WireState`, `WirePhase`): the postcard-safe form of a `JobSnapshot` for apps whose jobs run in an agent process and are relayed to the UI as `paddock://jobs` events (Dyno is the first). It converts both ways without loss.
### `pd-sunburst` in `@decryp7/paddock-ui/chart` (docs/plans/pd-sunburst.md)
- New `PdSunburst` (`pd-sunburst`) and `PdSunburstCentre`, a drillable ring chart for hierarchies (first consumer: Dyno's disk map) and the pure
  `sunburstLayout`: SVG with tree semantics (`treeitem`, `aria-level`, `aria-setsize`, `aria-posinset`, `aria-expanded`), colour by branch over
  the ring-ordered chart tokens, hatched hidden space and a dashed "not counted yet" ghost, folding by angle and count with a segment cap,
  a live mode that coalesces updates to four per second, the tree keyboard model, and loading, empty and error states. Exports are one
  declared line each in `chart/public-api.ts`; a gallery section shows every state. Also exported: `branchSlots`, `slotColour` and `PdArc` (a list beside the chart uses the chart's own colours), and `pd-sunburst` has a `highlight` input. `@decryp7/paddock-e2e` gains `clickShape`, `hoverShape` and `pointInShape` (real pointer events on a point inside an SVG shape). The tween between centres is a 100 to 180 ms cross-fade
  (`tweenLayouts` is not built yet); `pd-table` tree rows (spec section 7) are a separate change.

### Dyno: the disk map screen on the shell
- New nav entry `Disk map` (`/disk-map`): scan a volume or folder as a job with live phase-labelled progress and Cancel, ring chart (`pd-sunburst`) beside a list or a `mat-table`, drill-down, capacity strip with hidden space, Full Disk Access and "Unavailable" states with a reason, Settings limits (items kept per scan, large file size).
- The engine says why each unreadable folder was refused (`DiskNode.unreadableReason`). On macOS "operation not permitted" (EPERM) is `needsFullDiskAccess` while Full Disk Access is missing and `protected` ("macOS protects this folder") when it is already granted; "permission denied" (EACCES) is `needsAdmin`, except a privacy-protected folder of the user's own home while Full Disk Access is missing (a path hint). Windows and Linux: either refusal is `needsAdmin`; any other error is `other`. The Full Disk Access button shows only when a refused folder has that reason. `PROTOCOL_VERSION` is 2 for the new field (jobs-1.0 bumps to 2 as well: one bump covers both while unreleased).

### `providePagesPalette`: the command palette on the pages frame
- `ShellPages.go(id)` is new: like `show` but resolves once the navigation is done. The pages frame treats focus inside the command palette as "move to the page" after a navigation.
- `<pd-command-palette />` keeps the keys typed between the shortcut and the input getting the focus (printable keys and Backspace edit the query, Escape closes, Enter waits for the input and then accepts the row of what was typed), and draws the listbox only while it has options (the empty text is said in the live status).
- New `providePagesPalette(options?)` (with `goToPages?: false | { prefix }`), `PagesPaletteOptions` and `GO_TO_PAGE_PROVIDER` in `@decryp7/paddock-ui/workbench/palette`: the shared palette (`PaletteStore`, `<pd-command-palette />`, Mod+Shift+P for the commands, Mod+P for "Go to…") for a window on the pages frame, which has no workbench ports. It routes `openPalette` to the store and contributes a plain-text provider that lists the pages the window offers now (`ShellPages.visible`, sidebar order, ranked by the typed text) and shows the one accepted, then moves the focus to the page (`#pd-main`). Put `<pd-command-palette />` beside `<pd-shell-frame />`.
- Dyno uses it: Mod+P goes to any page of the sidebar; Mod+Shift+P lists the shell's commands and Dyno's own (the pages' buttons: Refresh history, Read the system logs now, Export for Debrief, Check now, Run again, Export Markdown, Save bundle, Add rule, and Capture the last ten minutes). A command shows its page first, then runs.

### `@decryp7/paddock-e2e`: a truncation must say its full text
- `isSilentlyClipped` now fails an ellipsis unless the element says its full text (`isAcceptedEllipsis`: a non-empty `data-full-text`, title, aria-label or Material tooltip message) and is not in a button, link, tab or `.num`. New exports: `isAcceptedEllipsis`, `unacceptedTextClips`, `textCutOffWithoutTooltip`, `ELLIPSIS_NEVER_WITHIN`, `ELLIPSIS_NEVER_SELF`; the checks read facts in the page and decide in Node, with no `new Function`.
- `pd-table`'s truncating text cell sets `data-full-text`.

### Tab nav bars: links size to their label
- `@decryp7/paddock-ui` scss (`_material.scss`): `mat-tab-link` in a `mat-tab-nav-bar` has no 160 px minimum and `--pd-space-3` side padding, so eight tabs fit a 900 px window. Tab rows in apps that used the minimum get narrower tabs.
### `pd-table`: one tooltip for a row's actions (`PdActionTip`), and the focus follows a reordered row
- `PdActionTip` (`pdActionTip`, from `@decryp7/paddock-ui/table`; moved from Dyno's `dyActionTip`) puts one tooltip left of a cluster of icon buttons, named after the button the pointer or the keyboard is on. pd-table's row actions use it, so a tooltip never covers the next row's actions.
- A focused row keeps the focus when the app puts the rows in another order (live values): the table asks for the row again by its key once the browser dropped the focus, whether or not the element is still there. A click outside the grid forgets the row.

### `@decryp7/paddock-e2e`: `expectNoSilentClipping`
- `textClippedWithoutEllipsis(page)`, `expectNoSilentClipping(page)` and the pure `isSilentlyClipped(probe)`: fail when an element cuts its own text (hidden overflow, narrower than the text) without `text-overflow: ellipsis`.

### Dyno: pages no longer clip at 900 and 1024 px
- Network's Listening table keeps the exposure badge whole at 900 px; truncated names in the dashboard feed, widgets and the Network service column show their full text in a tooltip. The layout e2e now also measures every state (detail panels, tabs, second views), every Settings page (with the advanced fields) and every dialog, and accepts an ellipsis only on the clipping element when it has a tooltip or a label and is not a control, a tab or a number.
- Benchmarks, Health, Extras (tabs and Maintenance) and Network wrap or shrink to the page instead of being cut by `.pd-page`'s `overflow-x: hidden`; the primary "Run benchmarks" button is always whole. `e2e/layout.spec.ts` now fails on any page content wider than the page, and on text cut without an ellipsis, at 900, 1024 and 1280 px, for every page and every Settings page.

### `paddock-chromium`: an unexplained abort names the network service
- `Page::navigate`'s error for an unexplained `net::ERR_ABORTED` (not a download, not replaced) says whether the browser's network service restarted, stayed unchanged or could not be asked. New `Page::network_service_pid` (`Result<Option<u32>>`; `SystemInfo` is an experimental DevTools domain). ADR 0030 (proposed).
### Native feel: the Copy menu stays open on macOS
- `installNativeFeel` opens the Copy menu once every mouse button is up when the browser sent `contextmenu` while one was held (WebKit on macOS: the right button's press, or Ctrl+click). Drawn on the press, the menu was closed at once by the release's own `click` or `auxclick` (a click outside the CDK overlay), so it vanished as the user let go. Measured with Playwright's WebKit and Chromium; the event order of Windows WebView2 (where `contextmenu` follows the release) is not verified.
### `paddock-panels`: the mouse button comes through a `Pointer` port
- New `paddock_panels::tauri::Pointer` and `PanelsBuilder::pointer`: the drag session's blur rule, the tracker thread and the `pointer_button_down` command read the primary button from the layer's pointer (the OS by default). Tests inject their own and never read the user's mouse; two `paddock-panels` tests failed when the user held the button during a run.

### `providePaddockMaterial`: tooltips wait 500 ms
- `providePaddockMaterial()` provides `MAT_TOOLTIP_DEFAULT_OPTIONS` with `showDelay: 500` (`PADDOCK_TOOLTIP_OPTIONS`), the design guide's delay for the tooltip every icon-only button carries. Every app that provides it gets the delay without setting it per tooltip.

### `pd-table` uses `PdContextMenuKeys`
- The grid's own Shift+F10 / Menu key handler is gone: pd-table's rows use the shared `isContextMenuKey` (the same keys, one definition).
- Removed: `isMenuKey` from `@decryp7/paddock-ui/table`; use `isContextMenuKey` from `@decryp7/paddock-ui/material`.

### `PdContextMenuKeys`: a row's context menu from the keyboard
- New directive `pdContextMenuKeys` (and `isContextMenuKey`) in `@decryp7/paddock-ui/material` (with the other Material behaviour; not in the root entry): Shift+F10 or the Menu key on a focused host fires a `contextmenu` event there, for `matContextMenuTriggerFor` or any listener (macOS sends none for those keys). It works like pd-table's own row handler, which will use it in a follow-up.

### `@decryp7/paddock-ui/schedule` exports its time-field building blocks
- New exports: `PdKeepTimeOnEscape` (the `pdKeepTime` directive: Escape in a closed time field keeps the time), `TIME_PROVIDERS`, `timeToDate`, `dateToTime`, `timeOptions` and `TimeProblems`, so an app can put a `mat-timepicker` in its own form with the editors' behaviour (24-hour times, the half-hour list, a problem shown once the field was left). Dyno's `dy-time-field` is the first user.
### The shell owns the start (ADR 0029; shared API, breaking)
- `paddock-shell`: `Builder::tray(f)`, `Builder::launch(LaunchArgs)` and `Builder::add_to(tauri::Builder)` open the tray
  and the main window from Tauri's own `setup`, after every plugin is set up (a window built inside a plugin hook
  deadlocked the main thread: Spotter started with no window). A start that cannot open its window is logged and exits
  with code 1. `Builder::setup` no longer opens windows. New `paddock_shell::testing::start` (feature `mock-runtime`):
  the start test every app runs. The shell's plugin hooks are marked; a Dock click with no window and a file opened from
  Finder open their window after the hook.
- `paddock-shell`: `logging::install` (and `install_in`): the app's `paddock-log` in its folders with the level from
  Settings; every app on the shell calls it first in `run`. A shell built with `build()` that has a tray or a launch
  fails the start ("tray/launch need Builder::add_to"); `testing::start` names a start that panicked.
- `paddock-commands`: `plugin_hook` (`plugin_hook_scope`, `in_plugin_hook`, `INSIDE_PLUGIN_HOOK`).
- `paddock-window`: `after_plugin_hook` (window work after the hook, in order), `exit_with`, `HeadlessTray`; windows and
  the tray popover refuse to be built inside a plugin hook with the new `WindowErrorCode` `insidePluginHook`.
- `paddock-dialogs`, `paddock-panels`: dialogs, pop-outs and the drag ghost refuse to be built inside a plugin hook, with
  the new `DialogErrorCode` / `PanelErrorCode` `insidePluginHook`.
- `paddock-workbench`: its plugin hooks are marked.
- Spotter, the shell demo and the workbench demo use the new start; conformance C50 checks every app on the shell.

### `pd-table`: rows an app orders itself, and trees of rows
- `PdTable.focusRow(key)` focuses a row once it is drawn (after an app closed a panel opened from it). `PdColumn.sortStart` (`asc` default, `desc` for columns of amounts) sets the direction of a header's first click. The body tracks
  rows by key and columns, so a column change never leaves recycled row views with the old cells. `tree` implies the app's order
  and no filter field, and is reported with `console.error` in dev mode together with `groupBy`. The indent is `--pd-tree-indent`. Group summaries are ellipsised and end-aligned cells clip at their end (`safe flex-end`); the
  count says "1 row".
- `order="source"` shows the rows in the order the app gives them (the table only shows the sort and reports it through `sort`),
  for a list the engine or a tree orders (processes under their parent, sorted within each level).
- `tree` (`PdRowTree`: `level`, `expanded`, optional `spans`) makes the rows a tree grid: `aria-level`, `aria-expanded`,
  places among siblings, an indent per level on the first cell, and a spanning heading row. Right unfolds a folded row and on an
  unfolded one moves to its first child, Left folds an unfolded row or goes up to the parent (`rowToggle` asks the app to fold; it
  owns the fold state, so it can keep it). Space opens a row like Enter. `treePlaces` and `parentIndex` are exported. `sortClearable="false"` keeps a header cycling between ascending and descending only. The row that has the focus keeps it
  when the columns change (a side panel opened and the table narrowed), once the rows are drawn again.

### The dialog frame's filled button uses the page primary's colours
- `.pd-frame-btn--filled` takes `--pd-accent-fill` with `--pd-on-accent`, the same as `.pd-btn--primary` and Material's filled button, so a dialog's primary and a page's primary are one colour in both schemes (`--pd-accent-control` is for toggles and checkmarks).

### Rust developer and CI tool, phase R0 (ADR 0022)
- New shared crates `paddock-slots` (numbered job slots over OS file locks, with a holder that always ends: job folder gone,
  release, or `--max-hold-secs`), `paddock-repo-files` (the walk, its caps and a bounded-thread file hash) and
  `paddock-repo-graph` (the project graph from Cargo and npm, the `History` port and its git adapter).
- New `tools/paddock-dev` (its own workspace and lockfile) with `graph affected`, `ci slot acquire|release|status|hold` and
  `self hash`, and the `./dev` / `dev.cmd` wrappers that build the tool or take it from `~/.paddock-dev/bin` (five newest kept).
  The binary's name is a hash of the inputs in `inputs.txt`, the compiler, the build-affecting `CARGO_*` and `RUSTFLAGS`
  variables and the text of every cargo config it reads (all `.cargo` folders up to the root, `$CARGO_HOME`, the tool's
  `include` files). `./dev` says how to add `tools/` to a sparse checkout.
- `ci.yml` gets a `paddock-dev` leg on Linux, Windows and macOS (fmt, clippy, nextest `ci` profile, cargo deny, lockfile check).

### `pd-table` on Angular Material's table (ADR 0027, decision 5)
- `pd-table` is built on `mat-table`: a header-only table above the CDK virtual scroll viewport and the body table inside it,
  one `role="grid"`, so the header never moves with the rows (also on fast scrolls, jumps and End). `matSort` and
  `mat-sort-header` sort (`aria-sort`; Material's arrow, hidden at rest), `mat-menu` gives the column and row menus (the
  "..." button, right-click and Shift+F10), `matTooltip` the full text of a cut cell and the buttons' names, `matIconButton`
  the row actions (24 px, the family's hover fill in a 6 px shape). Group rows, middle truncation, `hideBelow`, the row
  heights and the grid keyboard stay the family's own. The public API is unchanged.
- One tab stop for the grid (the active row): the sort headers and the row's buttons are not tab stops. Up from the first row
  reaches the sort headers and the arrows move along them; Right reaches the row's enabled buttons, Left and Escape go
  back, Up and Down on a button go to the row above or below; Shift+F10 or the Menu key opens the row's menu. A grouped
  table is a tree grid: group rows say whether they are expanded, Right expands a collapsed group and on an expanded one
  moves to its first row, Left collapses an expanded group, Left on a row moves to its group row, and the rows say their
  place (`aria-posinset`/`aria-setsize`: groups among groups, rows among their group's count).
  The keyboard focus follows End and Home in a virtual table once the row is drawn, and a pending focus is dropped when the
  lines change or the focus leaves the grid. A row stays marked while its menu is open. A focused button shows Material's
  focus indicator alone; a cut cell's tooltip (and its description) exists only while the pointer is on it; the loading
  placeholders are hidden from assistive technology.
- Every body is drawn in the viewport: above 100 lines only the rows in view; below, or with `virtual="false"`, every row,
  a frame after a change.
- A sortable header's accessible name is its label (the button inside the column header); "Sort by …" is its description.
- `@decryp7/paddock-e2e`: `headerTrack` samples a grid's header frame by frame through a fast scroll, a jump and End.
- Popup menus built with `mat-menu` keep the family's item size and keyboard ring (`_controls.scss`).

### Sticky table headers stay above their rows (ADR 0027)
- New tokens `--pd-z-table-corner` (4), `--pd-z-table-header` (3), `--pd-z-table-sticky-column` (2) and
  `--pd-z-table-row-action` (1): the layers inside a table, header on top, a sticky column's header cell above both. `pd-table`'s grid is its own stacking context and its header uses `--pd-z-table-header`;
  `pd-view-table`'s header and `pd-view-matrix`'s sticky row headings and the shell's diagnostics tables use the ladder.
- The apps' tables whose sticky header had no z-index (Debrief: alerts, tail status, query results, SQL console, store pane,
  markers, keyboard settings, runs, dashboard tiles, parser editor, format wizard; Dyno: Charted counters) set one, so
  muted or translucent rows and hover actions no longer paint over the header; Pitwall's model library keeps its sticky
  action column (2) below the header (3).
- Conformance C43: a header or footer row that sticks (top, bottom, `inset-block-*`, the `inset` shorthands) needs a
  z-index of at least 3, a sticky column's header cell at least 4, and a sticky column must sit below the app's lowest
  header (`/* conformance: not-a-header */` for sticky panels); run on Paddock's CI with the other repo-wide checks. The
  headers at 1 (Dyno, Spotter, Pitcrew, the workbench explorer) and the sticky action bars (Dyno cleanup, Debrief's setup
  wizards and schedules, Spotter's editor) are at the header level.
- `@decryp7/paddock-e2e`: `headerCovers`, `expectHeaderOnTop` and `isOpaqueColor` (scroll in steps and a jump of more than
  two viewports, `elementFromPoint` across the header row in the first frame and again once a row reaches the header with
  the row under it hovered, opaque background); the gallery runs it over `pd-table` in both themes, Chromium and WebKit.

### Frame navigation on Material and the CDK (WP-4 of the Material migration, rule 47)
- The pages sidebar is a `mat-nav-list`; the CDK `FocusKeyManager` moves focus with Up, Down, Home and End (wrapping). Tab still reaches every link.
- Count badges (sidebar and activity bar) are `matBadge` (aria-hidden: the count stays in the link's name). In the sidebar the count is at the row's end (on the icon in the rail); a count without a badge label stays in the link's name. The two page groups are `role="list"` of list items, not extra navigation landmarks. Tones set `--mat-badge-background-color`.
- Tooltips are `matTooltip`, not `title`: the rail's page names, the activity bar and its More menu, the status bar's More button, the part Retry button, the path text's Copy button. `pd-path-text` shows the full value only when the text on screen is shorter than it; the title bar no longer repeats the app name as a native title.
- The Copy menu (`PdCopyMenuHost`) is a CDK context menu (`cdkContextMenuTrigger` and `cdkMenu`), opened at the pointer by `PdCopyMenu` as before. The `.pd-badge`/`.pd-act-badge` classes and `[data-testid="page-badge"]` are gone: the e2e page object `badges` finds `.mat-badge-content`.


### Shell toasts keep a page-footer safe area
- New token `--pd-page-footer-safe` (56 px). `pd-notification-host` now sits above the status bar plus this safe area, so a toast no
  longer covers a page footer's primary action (a wizard's Next); the status-bar fallback is 24 px like the token.



### Updates and the undo toast on Material (WP-W2, WP-W3, rule 47)
- Updates (the About dialog itself did not change): its checkboxes are `mat-checkbox` and the download progress is `mat-progress-bar` (a
  phase without a total is indeterminate; with reduced motion it is a full, still bar, not a frozen partial one). The dialog needs
  `providePaddockMaterial()` and `css/material.css`, in the main window and in the dialog windows. The shell demo's `?hold` keeps a
  download running and `window.sdUpdatesDownload.progress()` plays the engine's job events (e2e and screenshots).
- Material checkboxes line up with the form column: one shared rule in `_material.scss` pulls the box back over the touch-target padding (not in table cells, which keep Material's centring).
- Breaking (shell/undo): `pd-undo-toast` draws nothing itself now and opens a `MatSnackBar` ("Done: ...", Undo action, close button;
  polite live region, no focus, the store's clock keeps the timeout, reduced motion follows Material and the global rule). Place it once
  in the shell and drop any wrapper that positioned it. MatSnackBar shows one at a time: another snack bar replaces the undo toast and the
  store then drops its toast (the edit stays undoable).
- One toast area: new `ToastArea` (`@decryp7/paddock-ui/shell`). The undo snack bar is bottom right, 360 px, on the notification host's
  baseline (status bar + `--pd-page-footer-safe`) and styled like a notification (surface-3, hairline, shadow; every Material snack bar looks like
  this now, with the action in the accent colour). It reports its height and `pd-notification-host` lifts itself above it, so the two never
  overlap at any width (under 600 px the snack bar stays at the right, with the host's 8 px gutter up to 480 px). The apps' shells need `providePaddockMaterial()` and `css/material.css` (the shell demo has both).

### One shared Material theme (WP-0 of the Material migration, rule 47)
- `css/material.css` (`scss/entry-material.scss`) is now the whole Material look: one Material 3 `mat.theme` (density -3) whose system
  and component tokens all resolve to `--pd-*`, so theme, accent, contrast and density follow our tokens and an app carries no
  Material theme of its own. New bridge tokens: table, sort header, paginator, tree, button toggle, badge, list, expansion, timepicker,
  slider, chips, tabs, progress bar and every `matButton` variant (filled = primary, outlined = secondary with the surface-2 fill, text,
  tonal, elevated; danger is the class `pd-button-danger` on any of them; no ripple).
- New secondary entry `@decryp7/paddock-ui/material`: `providePaddockMaterial()` makes every `mat-form-field` `appearance="outline"` with
  `floatLabel="always"` and turns ripples off. `@angular/material` is an optional peer dependency (`^22.2.4`) of `@decryp7/paddock-ui`.
- `npm run test:tokens` measures the contrast of every bridged Material component in light and dark for all accents (text 4.5:1,
  icons, borders and indicators 3:1). It found the snack bar action (accent on the inverse surface, 1.9:1 to 2.4:1): it now takes the
  surface ink. `npm run build:css` resolves `@angular/material` from the repo's `node_modules`.
- Review fixes: keyboard focus is Material's strong indicator in `--pd-focus-ring` (2 px, 2 px outside; no more hidden rings), the shape
  rules win over Material's own CSS (28 px menu items and options, 4 px panel padding, popover radius), form fields get a 12 px floated
  label, a centred input and room for the suffix icons; type scale without tracking and with the family's line heights, family font
  stack; muted hints; segmented-look button toggle; `@angular/material` and `@angular/cdk` are 22.2.4 in every workspace.
- Round 2: the floated label now renders at 12 px (Material scales it by 0.75, so the size is asked for / 0.75; the e2e measures the rendered
  width), the field's own 2 px outline in `--pd-focus-ring` is the keyboard ring (no ring over the floated label), calendar month names
  are sentence case (`monthLabel` in `providePaddockMaterial`, the heading's upper-casing undone in CSS), icon buttons and the paginator select
  follow the density, and `@angular/material` / `@angular/cdk` are hoisted to one root copy again in `package-lock.json`.
- Gallery: a "Material controls" section shows every bridged component (`e2e/material.spec.ts`: axe, token checks, real overlays).
- State layers: bridge-only CSS (no `mat.theme`) left `--mat-sys-*-state-layer-opacity` undefined, so the opacity computed to 1 and every
  hovered or focused Material icon button drew a solid disc. The bridge now sets the hover, focus and pressed opacities from the new
  public tokens `--pd-hover-alpha` / `--pd-pressed-alpha` (0.05 / 0.09; `--pd-hover` and `--pd-pressed` are built from them; Material's
  own defaults are 0.08 / 0.12 / 0.12) and the icon button's ink to `--pd-text`. The material e2e checks every icon button's rendered state
  layer (alpha and pixels) in light and dark, and a token test compiles the bridge alone. `e2e/material.spec.ts` type-checks again.

### Form controls on Material (WP-1 of the Material migration, rule 47)
- `pd-select` is a `mat-select` in an outline `mat-form-field` (keys, typeahead and ARIA are Material's; closed, the arrow keys now
  choose the next option and Enter or Space opens the list; the chosen option has its check mark). New optional input `label` (the label
  in the outline's notch). A `<label for>` that names it through `inputId` is read from the document: its id becomes `aria-labelledby`,
  and a label with no id becomes the select's `aria-label` text (no id is written onto a label the select does not own).
- `pd-field` keeps its inputs and `pdFieldControl`, and is an outline `mat-form-field` with the label always floated in the notch
  (design rule 11, D1), `mat-hint` and `mat-error`. Whatever look the marked control brings (`pd-input`, a dialog's own input style) is
  neutralised by the `pdFieldControl` marker. A native `<select pdFieldControl>` gets Material's arrow and a textarea its Material class.
  A field with no control to outline (a picker made of a button) keeps the classic layout: the label above, the content in a labelled
  group, the hint or error below. New inputs: `error` (an error the host knows without a form state) and `suffix` (a template drawn at the
  end of the outline, for a picker's toggle). `PdField.describedBy` is now a signal fed by Material.
- `pd-segmented-control` is a single `mat-button-toggle-group`: Home and End no longer jump (Material has no such key) and the
  `nextEnabled` helper is removed from the public API.
- `pd-day-picker` is a multiple `mat-button-toggle-group`; the schedule editor's mode and interval presets are button toggles too.
- The schedule and pause editors use `mat-timepicker` instead of `type="time"`, with a toggle button, and show and read times in
  **24 hours** (`17:45`, like the engine's `HH:MM` and the preview), a visible change from the platform's time field. The engine still gets
  `"HH:MM"`, converted at the edge on a fixed reference day (`time-value.ts`, tested across midnight, DST and half-hour zones). Text the
  picker cannot read keeps the last good time and shows "Enter a time such as 09:00." once the field is left; any change of the schedule
  from outside the field clears it. Buttons are `matButton`/`matIconButton`, tooltips `matTooltip`.
- Escape closes an open `pd-select` or time list and stops there, so a dialog around it stays open.

### Shell pages' controls are Angular Material (WP-2 of the Material migration, rule 47)
- Settings window and fields, AI access (MCP), Notification channels, Set-up, Storage, Knowledge packs, Background service, Report a
  problem and Language: the hand-made switches are `mat-slide-toggle`, checkboxes `mat-checkbox`, the language radio group
  `mat-radio-group`, native `<progress>` `mat-progress-bar`, the "Needs restart" and "Advanced" badges static `mat-chip`s, native
  buttons `matButton` (filled = primary, outlined = secondary, text for quiet actions) and `matIconButton`, and `title` tooltips
  `matTooltip`. Public APIs and `data-testid`s are unchanged, but a toggle's test id is now on the Material host: tests reach the control
  with `getByRole('switch' | 'checkbox')` inside it. A button at a limit uses `disabledInteractive` (focusable, `aria-disabled`).
- `.pd-switch` stays in `_controls.scss` until its last users (the view form and the gallery) have moved.


### Shell: About, health chip, notices and jobs popover fixes
- About, Updates and What's new are styled again: `ABOUT_STYLES` selected the pre-`pd-` class names (b88a387a1). A new spec
  (`shell/testing/src/template-classes.spec.ts`) checks that every class a shell template uses has a selector in its styles, so the
  rename drift cannot come back unnoticed (it also covers host classes and `src/lib`, and a class binding cannot satisfy itself).
- The service health chip is sentence-cased for labels such as "your sources" (the value after the colon stays lower case, a rule
  now in the design guide §10) and says what is wrong from the cause code Rust emits (`CAUSE_WORDS`: "not installed", "needs
  approval", "needs pairing" ...). `cause-codes.spec.ts` reads the Rust sources and fails for a cause code without words, a
  non-literal `.code(` that is not listed, or a word for a code nothing emits. No network cause code exists on the Rust side yet.
- Notification centre titles wrap (two lines, full text in the tooltip) instead of cutting at one line, and the hover buttons no longer reserve room.
- Jobs: `pd-job` has a `flat` input (a row without border or background) and `pd-jobs-list` a `flat` input, which the status popover
  uses (no card in a card); a phase named like the job's title is not said twice ("Downloading" in the card and the status item).


### Shared dialog API, round 2 of the reviews (frame)

- A refused answer's alert is measured with its margins, so the refitted window keeps the body's bottom padding and does
  not scroll (e2e: body `scrollHeight <= clientHeight` in the rejected state).
- `layoutActions` returns the decision's `tone`: `danger` (and Cancel focused) only when a destructive answer is the sole
  affirmative; a primary beside a destructive (the save prompt) is `info` and focuses the primary.
- Busy: the pressed button keeps its full colour with its spinner and may say `busyLabel` ("Creating…"); the inert body
  dims. Rejected: the alert has an error icon and no border; Try again shows its focus ring after the script moved focus.
- Contents: pd.mcp.key reads the key count when it opens (its contract adds `mcp_get`) and shows the key limit as a
  validation message with Create key disabled; Create key says "Creating…" and the channel secret's Save "Saving…".
  pd.storage.confirm's button repeats its heading ("Delete logs?" / "Delete logs"). sd.inspector says "Running".
  Report a problem breaks long file names without hyphens. Set-up says "Get Pitwall" when Pitwall is not installed. The
  channel secret's Show button is as tall as its input. `SuEmptyState`'s description uses `text-wrap: pretty` (no widows).
- Round 3 polish: Report a problem keeps a file name on one line with an ellipsis (the full name is its tooltip); the
  Settings window's footer says "Changes are saved as you make them." until a change has its own notice, and its
  content ends where Close does; a busy dialog dims only its controls, not its heading and text; the demo save prompt's
  refusal is one a retry can fix.
- The dialog harness takes `interact` (what the user does once a dialog booted, by id): the shell demo's boot follows
  About's releases link, so `files_open_url` is sent and the unexercised count stays at 32.

### Shared dialog API: About opens its releases page in the system browser

- `pd.about` may call `files_open_url` (`paddock-updater` depends on `paddock-files` for the marker): the releases link asks
  the engine to open the page, since a webview window opens no links itself, and says why when it was refused.
  `AboutBackend.openUrl` (Tauri: `files_open_url`; memory: `openedUrls`, and `opener` for a browser build).

### Shared dialog API, review fixes (Rust)

- `Measure` has an optional `viewportHeight` (the page's `window.innerHeight`, wire type `DialogMeasureWire`). Rust adds
  the window's inner height less it (clamped to 0..=400 logical px) to the content and minimum content heights, so a
  webview shorter than its window no longer cuts off the footer.
- A modal's parent is disabled and re-enabled under the registry lock, on the main thread, and only shown modals hold
  it: a deadline that fires after a close, or a pending modal, can no longer leave the parent disabled.
- **Fixed.** The deadline/close race that could leave a parent disabled with no dialog: the registry records only the
  desired state (a parent is disabled iff a shown modal of it is open) and one queued main-thread task reads the latest
  of it and applies it (`Dialogs::parent_change`); no window API is called under the registry lock, and a close whose
  task runs before the show's still ends with the parent enabled. `Dialogs::mark_shown_with` and `remove_with` are gone
  (`mark_shown` returns the entry).
- The viewport delta is taken once, at the first fit (`dialog_ready`), kept on the registry entry (`viewport_delta`) and
  reused by later fits, so a later `dialog_fit` does not recompute it from a resized window.
- `Measure` has an optional `devicePixelRatio` (finite, 0.25..=8; `DialogMeasureWire`, `DialogMeasure`): the page reports
  CSS px, and the fit converts content, minimum content and viewport height to logical px by the webview zoom,
  `devicePixelRatio / scale_factor` (1 when either is missing, `zoom_of`, `Measure::logical`).
- `DialogInfo` has `pending` (the window is not on screen yet): an existing window that is still pending no longer
  unblocks its opener before its `paddock://dialog-shown` event (`WindowDialogBackend`); a closed window's early-shown
  mark is forgotten.
- Conformance C45 (C40 to C44 are taken by ADR 0024 and other branches): `__command(` and `__prefix(` are called nowhere outside `crates/paddock-commands` (test code and
  doctests excepted).
- The real-window probe boots the built shell-demo's real dialog frame (`PADDOCK_PROBE_DIST`) with a visible host and a
  modal dialog, asserts the dialog window is hidden until its `dialog_ready` arrives, and reports from a synchronous read
  and a timer (no animation frames). Its job `dialog-window-probe` (`nightly.yml`) is off by default and gates nothing:
  it runs on a manual run or with the variable `PADDOCK_REAL_WINDOW_PROBE=true`, because it opens real windows (ER-14)
  and the Mac host's displays sleep at night. Built with `--features tauri`, not `--all-features`.
- A destroyed window, and a host whose dialogs close, are forgotten in the applied parent state (`Dialogs::forget_applied`);
  the applied state is recorded only after `set_enabled` returned Ok (`Dialogs::applied`), so a failed call is retried.
- The webview zoom is kept on the dialog entry from `dialog_ready` and changes only when the page's `devicePixelRatio`
  changes at an unchanged scale factor (`zoom_after`); a monitor move keeps it, so a fit is not off by
  `dpr_old / scale_new`.

- **Breaking.** `paddock_commands::DialogCallable` is a struct with a private field (its old variants are now
  `DialogCallableKind`, read with `kind()`): a contract can only name a `dialog_callable::<name>` marker, `prefix` or
  `plugin`; `DialogCallable::Command("x")` no longer compiles (compile_fail doctest).

- `DialogRequest` has an optional `theme` (`'light' | 'dark'`, the opener's `data-theme`, else its system scheme; sent by
  the window backend): a dialog window's background before its page paints is that theme's `--pd-surface-2`, a test
  compares Rust's two values with `_tokens.scss`. Without it Rust falls back to the parent's OS theme.
- Every dialog page gets `<html data-platform="macos|windows|linux">` from an initialization script, so the footer's
  button order follows the shell's platform, not the user agent.
- New event `paddock://dialog-shown` (`DIALOG_EVENTS.shown`, payload `DialogShown { label, dialogId }`) when the window is
  shown. `DialogSession` has an optional `shown` promise: a windowed modal blocks its parent (the scrim over a macOS
  parent) once its window is on screen, not when it is opened; one closed before that never blocks. `FakeDialogIo.shown()`
  plays the event.

- `scripts/affected.mjs` maps a change to a generated file under `ui/**/generated/` (`.ts`, `.json`) to the crates that
  name it (all crates when none does), so a stale generated file fails branch CI, not the merge.

- `paddock-dialogs/tests/show_probe.rs`: the ADR 0026 section 6 real-window probe as a test target (`harness = false`,
  runs only with `PADDOCK_REAL_WINDOWS=1`; `tauri` gets the `wry` feature in this crate's dev-dependencies).

### Shared dialog API, part 7: dialog content polish after the visual review

- `pd.about` shows its facts in a two-column label and value grid, says the system in words ("macOS (Apple silicon)", "Web browser") and links the releases page; the shared About, Updates and What's New styles use the `pd-` class names the templates use (buttons are 8 px apart again).
- `pd.updates`, `pd.setup` and `pd.wb.dock.layout-manage` are modeless forms (medium, fitted to their content) instead of fixed-size tools; their generated contracts and the shell demo's manifest changed. Updates keeps the automatic-check box, the channel and the install-on-quit box on separate rows and says "Not checked yet" once. Set-up has one filled button (the first step to do, or Repair) and names the missing Pitwall once. Manage layouts has a designed empty state with a Save current layout action (also in the footer once layouts exist), which closes with `{ save: true }` and runs the dock's Save layout flow (`LayoutManageResult.save`).
- `sd.inspector` is a modeless form, shows "Queued" once and the uptime as "12 min 34 s". Report a problem keeps its Size column on one line and breaks long names and `***`; the channel secret's Show button is as tall as its input. Labels are muted 12/500 and intro text muted across these dialogs, with curly quotes.

### Shared dialog API, part 6: the command recorder and the nightly check (ADR 0026 §3, §6; package 1.2b)
- Every command a dialog window sends through `shellInvoke` is recorded for its dialog (`dialogCommandLedger`;
  `dialogWindowConfig({ baseCommands })` names what it may send); an undeclared one is reported at once. The boot harness
  records too; `PADDOCK_DIALOG_COMMANDS_SEEN` writes `dialog-commands-seen.json`.
- `scripts/dialog-commands.mjs` (`npm run check:dialog-commands`, nightly only): every declared command was sent, or is
  listed in the app's `dialog-commands-unexercised.json` with a reason, whose count may only fall
  (`dialog-commands-unexercised.count`); every dialog was opened (`openEveryDialog`'s list).
- `@decryp7/paddock-e2e`: `openEveryDialog`, `measureDialogWindow`. ESLint `dialog-content-footer` checks every component
  that is a dialog content, whatever its file name.
- workbench-demo's dialog windows may send the start-up handshake (the recorder found the base set lacked it).

### Shared dialog API, part 5: macOS attach at show and the configured deadline
- macOS: an owned dialog window is built without a parent and attached with `addChildWindow:ordered:` when it is shown
  (`objc2-app-kit`, a macOS-only dependency of `paddock-dialogs`, already in every app's tree through Tauri), instead of
  built with its parent and hidden again.
- The shell plugin passes `paddock_startup::Config::dialog_show_deadline` to `Dialogs::with_show_deadline`.

### Shared dialog API, part 4: test kit and checks (ADR 0026 §6; package 1.2b, first part)
- ESLint `paddock/dialog-frame-footer` (in the preset for the templates of `*dialog*` components): no `footer`, foot or
  actions row, and no Close, Cancel or OK button in a dialog content.
- The boot harness reports a content that draws its own footer (`ownFooter`), a missing ready handshake and a ready
  measure whose minimum exceeds its content.
- `@decryp7/paddock-e2e`: `dialogFitProblems` (ADR 0016 check 1: scales 1, 1.25 and 1.5 on 1920x1080 and 1366x768; footer
  buttons inside the window, on top, at most 24 px above its bottom); the shell demo runs it over every dialog.

### Shared dialog API, part 2: DialogFrame, declared actions and pd.confirm (ADR 0026 §2, §4.8, §5; packages 1.2a and 1.2c)
- **Breaking.** Every dialog renders in `DialogFrame` (`@decryp7/paddock-ui/shell/dialogs`): an optional header, a body that
  alone scrolls and a footer the frame draws from the content's declared actions (`DialogContent.dialogActions`, a signal of
  `AnswerAction | RunAction | DismissAction`; `dialogStatus`, `dialogMinBodyHeight`, `dialogHeader`). `layoutActions` (pure,
  tested as a table) orders them natively per OS (macOS and Linux: Cancel left of the primary; Windows: primary, then
  Cancel), allows one primary, one destructive and one dismiss (none for a required choice; the frame adds Cancel/Close),
  never makes a destructive action the Enter target, and picks the first focus (a form's first field, marked
  `data-autofocus`; a destructive decision's Cancel). Busy (spinner, `aria-busy`, inert body; abortable work is aborted on a
  dismissal, other work finishes first, "Finishing…") and rejected states (`DialogActionError`'s message, Try again) are the
  frame's. An invalid declaration renders one Close and is logged.
- **Breaking.** Outcomes: `DialogRef` (what a content injects) has `answer(value)` and `dismiss()`; the opener's
  `DialogHandle.closed` and `ShellCore.openDialog` resolve a `DialogOutcome` (`answered` with a value, or `dismissed`),
  never an ambiguous `undefined` (`answerOf`, `answered`, `DISMISSED`). On the wire an answer is `{ answered: true, value }`.
- A dialog window measures itself synchronously once the content and `document.fonts.ready` are there (no frame wait,
  the 1.1-0 spike) and sends `DialogIo.ready`, then `fit` at most once per frame when its natural size, the fonts, theme or
  density change; decisions and forms shrink as well as grow. In the page a dialog stays hidden until ready or the show
  deadline (Loading with Close), and a modal traps the focus (CDK). Focus returns to the opener. The `keys.ts`
  heuristics (`hasCloseAction`, `findDefaultAction`) are gone.
- The 13 shared dialogs and the shell demo's 5 and the workbench demo's 2 declare their actions and lose their footers.
  Destructive actions say what they destroy (Remove channel, Revoke key, Clear cache / Delete data); Updates' job controls
  read Stop checking / Stop download.
- New `@decryp7/paddock-ui/shell/confirm` (`pd.confirm`, `defineConfirmDialog`, `confirm()`; contract
  `paddock_shell::DIALOGS`): the one shared confirmation (heading, message, details, a primary or destructive affirmative).
- `shell/testing`: `renderFramed` and `createFramed` render a content in the real frame for its spec.

### Shared dialog API, part 1: contracts in Rust (ADR 0026 §1, §3; package 1.1a)
- **Breaking.** Dialog contracts are Rust tables: `paddock_dialogs::dialogs!` (a `Shape` for kind and modality, the width
  steps `Narrow` 400 / `Medium` 560 / `Wide` 720, a tool's `Px(n)`, a viewer's or tool's preferred `height`, `instanced`,
  `required_choice`, `commands`). `command_table!` emits a `dialog_callable` module beside each leaf table (one leaf table per
  module) with a marker per command open to dialogs and `ALL`; `paddock_commands::prefix` and `plugin` build the other entries.
  A misspelt or closed command, a prefix matching nothing, a modal viewer or a required choice that is not modal does not compile.
- **Breaking.** `Contracts::parse`, `ContractFile`, `Dialogs::from_json` and `paddock_shell::Builder::dialog_contracts` are gone:
  `Contracts::from_tables`, `Dialogs::from_tables` and `Builder::dialogs(&[&app::DIALOGS])`; the shell registers its own tables
  (`paddock_shell::SHELL_DIALOGS`: channels, MCP, storage, diagnostics, updater, set-up) and the workbench has
  `paddock_workbench::DIALOGS`. `paddock_shell::dialog_commands` re-exports every shell crate's markers for an app's table.
- **Breaking.** `defineDialog(contract, ui)`: the contract is the generated `DIALOG_CONTRACTS['<id>']` of the owner
  (`generated/dialog-contracts.ts`), the second argument the title, result, providers and loader. `DialogSpec`, `minWidth`/`minHeight`,
  `dialogMinSize`, `KIND_POLICY`, `FALLBACK_WIDTH`, `dialogContract`, `dialogContractFile`, `serializeDialogContracts` and the
  JSON contract files are gone; `DialogRequest` carries no sizes (Rust takes them from the contract). The kind table is generated
  (`DIALOG_KIND_TABLE`, `DIALOG_WIDTH_STEPS`; `fitsContent` and the new `growsOnly` read it), so TypeScript and Rust agree on
  which kinds are fitted. `fakeDialogContract` (`shell/testing`) makes contracts for specs.
- `pd.report-problem` is a modeless form, 720 wide; the shared decisions and forms take the width steps (400 or 560).
- The manifest's dialogs carry `width` and `height` instead of `minSize`.
- `@decryp7/paddock-e2e`: `dialogContracts(...paths)` and `axeEveryDialog(page, paths)` read generated `dialog-contracts.ts` files
  (`parseDialogContractsModule`); conformance C33 reads an app's generated file (or the legacy JSON until Debrief moves).
- The package bin `paddock-check-dialog-commands` and `npm run check:dialogs` are deleted (ADR 0026 §3: the compiler checks
  that a command exists and is open to dialogs; the invoke-layer recorder of package 1.2b replaces the rest).

### Shared dialog API, part 3: the window lifecycle (package 1.1b)
- **Breaking.** `dialog_fit_height` is gone: a dialog window reports `dialog_ready { measure }` once and `dialog_fit { measure }`
  after that, with `measure = { content, minContent }` (the dialog's own inner logical size; the wire type `DialogMeasureWire`
  in `shell/generated/dialogs.ts`). `tauriDialogIo.ready` and `.fit` send them. `BASE_COMMANDS` lists `dialog_ready` and
  `dialog_fit`; apps list the two commands in their table instead of `dialog_fit_height`.
- A dialog window is created hidden (pending), at the placed size, on the dialog shell's surface colour, and shown and
  focused when its page is ready, so the user never sees the 520 px guess or the jump. If the page has not reported within
  `Dialogs::show_deadline` (1 s, `with_show_deadline`; `paddock-startup` `Config::dialog_show_deadline`) it is shown at the
  placed size and a late ready fits it once. The deadline runs through an injectable `Scheduler`.
- The show mechanism per OS is chosen in one function, `paddock_dialogs::show_mechanism(os)`: method d (hidden, show on ready)
  on every OS (the 1.1-0 spike measured macOS, Linux and Windows); the off-screen method is gone.
- The minimum content becomes the OS minimum. The size cap is 75 % of the work area less the dialog window's own
  outer-minus-inner decorations, applies to the preferred size only and never pushes below the minimum content. Physical
  sizes are rounded up once. A decision keeps its offset only, a form its width and offset, a viewer and a tool their size.
- A modal's parent is disabled when the dialog is shown, not when it is created; opening a dialog that is still pending
  creates no window and does not show it early. A scale-factor change refits the window from its last measure.

### Dyno on the shared CI kit (WP-C4)
- Dyno is a leg of `ci.yml` (`apps/dyno/paddock.ci.json`: Rust on Linux, Windows and macOS with clippy on Windows too, the frontend,
  Chromium e2e in two shards, WebKit e2e) and releases through the shared `app-release.yml` from a thin `dyno-release.yml` (nightly
  04:11); `dyno.yml` and Dyno's copies of `scripts/release/*`, `macos-verify-bundle.sh`, `commit-lint`, `export-diagrams.sh`,
  `check-index.mjs` and `ci-prune.sh` are deleted. Dyno's host clean-up ends only the test programs of its own build folder.
- New `app-release.yml` input `bundle-check`: an app's own script run on Linux and macOS after the installers are built, with the bundle
  folder as its argument (Dyno's run-path check; on macOS the bundled `dyno-agent` measures once, which replaces the old Rust-leg step).

### Dialog boot harness waits on the dialog's load, not on a turn budget
- `bootDialog`/`assertDialogBoots` (`@decryp7/paddock-ui/shell/testing`) wait for `whenStable` (the shell's start is a
  pending task), with no turn budget: a slow first `import()` on a busy runner no longer reads as "never leaves
  Loading" (CI run 6563). `DialogHarnessOptions.maxTurns` is removed; a loader that never answers is now reported by the
  runner's test timeout.

### paddock-proc: watchers read one pid, never the process table (ADR 0024 rule 4)
- New public API: `ProcessSource` (the port: `memory`, `children`, `table`), `OsSource` (the OS as a source; make one per walk),
  `tree_memory_from` / `tree_memory_of` (a tree or a job's member list, read pid by pid), `MAX_TREE` (the most processes a walk
  visits) and `read_children` (`/proc/<pid>/task/*/children`). `tree_memory` and `process_memory` now read only the pids of the tree
  (macOS `proc_listchildpids`, Linux `children` files; Windows takes one id snapshot per walk, or none for a supervised child, whose
  kill-on-close job lists its members). One watcher over a synthetic child: 4.9% of a core before, 0.1% after (1,202 processes).
- `Supervised` on Windows hands its job to the memory watcher. Spotter's `process` module is now a re-export of `paddock-proc`.

### Spotter on the shared CI kit (WP-C3)
- Spotter is a leg of `ci.yml` (`apps/spotter/paddock.ci.json`) and releases through the shared `app-release.yml` from a thin
  `spotter-release.yml`; `spotter.yml` and Spotter's copies of `scripts/release/*`, `macos-verify-bundle.sh`, `commit-lint`,
  `export-diagrams.sh` and `check-index.mjs` are deleted. Kit additions: `paddock.ci.json` `testBrowser` (the pinned Chrome for
  Testing on the host legs, `<PREFIX>_TEST_BROWSER`/`_REQUIRE_TEST_BROWSER`, and `_NO_SANDBOX` on Linux) and `display` (xvfb for the
  tests), `e2e`/`e2eShards` (end-to-end legs, one per shard, in parallel), `e2eArtifacts` (failure report upload), `e2eWebkit` (a WebKit leg of its own), a `webkit` input on `ci.yml`'s manual run (and the Spotter release dispatch passes it),
 `tauri-bundle` `--prepare` (`app-release.yml` input `prepare`: a command after `npm ci`, e.g. building the UI library).

### Pitwall on the shared CI kit (WP-C2)
- Pitwall is a leg of `ci.yml` (`apps/pitwall/paddock.ci.json`) and releases through the shared `app-release.yml` from a thin
  `pitwall-release.yml` (plus the WebKit e2e); `pitwall.yml` and Pitwall's copies of the release scripts, bundle verify,
  commit lint, diagram export and check-index are gone. `pitwall-server --version` is started from the built macOS app.
- New contract field `rustChecks` (Linux lines that run only with the Rust half: Pitwall's coverage guard and time-zone tests).
- New contract field `lastPackages` (`app-gates` input `last-packages`): packages tested apart and last on Linux, left out of host legs
  (Pitwall's Tauri shell, whose build overwrites the server binary the other tests start).
- Pitwall's server plans loads against a `MemoryReader` (`Serving::set_memory_reader`, the host by default); its tests pin a roomy machine.
  The eight-slot slots tests answered 503 `insufficient_memory` on a Windows runner with less than about 11 GiB free (run 6456, job 12127).
- Every memory reading of `pitwall-server` (dashboard sample, limit status, fit checks in management and updates) goes through that one reader.
- New contract field `windowsClippy` (`app-gates` input `windows-clippy`, default off): clippy also on the Windows leg. Pitwall sets it, so
  the server's Windows-service code is linted in CI as before. A failed `prepare` now stops the later `app-gates` steps, which otherwise all report.

### Windows CI: tests that measured the runner's disk, and a toolchain step that says why it failed
- Four tests that timed out on a slow Windows runner (run 6461) prove their behaviour without bulk disk work: the log
  tail is read from a synthetic 1 GiB source that counts the bytes read (a real 1 GiB `set_len` file is a gigabyte of
  zeros on NTFS), the walk's cancel test uses the new `WalkOptions::cancel_check_items` (default `CANCEL_CHECK_ITEMS`; breaking for `paddock-jobs` callers that build `WalkOptions` with a struct literal, which must add the field or use `..Default::default()`)
  with a few hundred files instead of 12,000, the assistant store's bounds are `StoreLimits` (`ConversationStore::open_with`,
  defaults `MAX_CONVERSATIONS` and `MAX_FILE_BYTES`, pinned by a test) and the damaged-package property builds its two
  packages once instead of 256 times.
- `setup-rust` keeps its channel sync, and a failed `rustup toolchain install` now says why (on Windows, Git Bash's exit
  127 means rustup was ended with an NTSTATUS crash code, run 6460). Pinning the toolchain stays an open ADR 0022 decision.
- cmd steps wrote `echo CARGO_BUILD_JOBS=8>>"%GITHUB_ENV%"`, which cmd reads as a redirect of handle 8, so the variable was never
  set on Windows; it is now `(echo CARGO_BUILD_JOBS=8)>>"%GITHUB_ENV%"`, and a conformance test rejects a digit directly before
  a redirect in any workflow or action.

### No transition release, no update bridge (ADR 0014, last amendment)
- Every app release from the monorepo is signed with the shared `PADDOCK_TAURI_*` key only; the
  `<APP>_TRANSITION_SIGNING_KEY` path is gone. Nothing is written to an app's old repository:
  `conformance/release/publish.mjs` loses its `--newest` (bridge) mode, and an app's updater lists only paddock's
  `<app>-latest`. Copies installed before the monorepo are reinstalled once by hand; every release's First launch notes
  say so.

### Debrief's CI on the shared actions
- `debrief.yml` runs its Linux jobs in the paddock-ci image, compiles every Rust job through sccache (setup-rust,
  sccache-stats), builds host legs from a stable checkout into a kept folder set as cargo configuration (never
  `CARGO_TARGET_DIR`), keeps npm's and Angular's caches, and runs the end-to-end tests in four shards (Chromium on
  branch runs, WebKit too on full runs). Installers and the real-app smoke run only on main, `debrief-v*` tags, the
  nightly run and a manual run with `bundles: true`. Its W0 shell baseline is an opt-in project
  (`npm run e2e:shell-baseline`), not part of CI. `conformance/test/ci-actions.test.mjs` checks these rules.

### The other six apps imported (ADR 0014)
- Pacenotes, Sighter, Spotter, Pitcrew, Dyno and Pitwall are in `apps/<app>` with their history (tags `pitcrew-v*`,
  `pitwall-v*`). Their UIs are workspaces of the root npm lock; Spotter uses `@decryp7/paddock-ui` from `ui/dist`
  (tsconfig paths) instead of the registry's 0.1.
- Each of Spotter, Pitcrew, Dyno and Pitwall has `.gitea/workflows/<app>.yml` (its build.yml, gated by
  `affected.mjs --ci --app <app>`, releasing from `<app>-v*` with `<app>-latest`); their updaters read paddock's
  `<app>-latest` only (no update bridge, below). Pacenotes and Sighter are docs only.
- One root `lefthook.yml` (a `root:` per app); Renovate ignores Dyno's plugin template and example.
- Pitwall: the fake engine counts a start only once it serves, so a port lost at the real bind (a parallel test) is
  not a second model load (the flaky `a_dead_engine_is_forgotten_and_reloaded`).

### Debrief imported (ADR 0014, Debrief first)
- Debrief's history is in `apps/debrief` (tags `debrief-v1.0.0`, `-v1.0.1`, `-v1.1.1`), with `test/x50-shell-baseline`
  and `perf/test-speed` (rebased) merged first. Its UI is the `debrief-app` workspace of the root npm lock; its
  notices generator reads the workspace's production closure from that lock.
- Its CI is `.gitea/workflows/debrief.yml` (from its build.yml, gated by `affected.mjs --ci --app debrief`), with
  `debrief-bench`, `-corpus`, `-fuzz`, `-mutants` and `-runner-check`. A `debrief-v*` tag releases here and moves
  `debrief-latest`, the app's one updater endpoint.
- `affected.mjs`: an app's own workflows (`<app>.yml`, `<app>-*.yml`, `release-<app>.yml`) mark only that app; an app with
  `workflow` in its `paddock.ci.json` is not a ci.yml leg. `conformance/release/publish.mjs` takes `<app>-vX.Y.Z` and
  `<app>-latest` tags and `--replace`.

### Monorepo frame (ADR 0014 §11 steps 1 and 2)
- One npm workspace at the root (`package.json`, one `package-lock.json` for `ui`, `eslint`, `icons`, the two demos and
  `apps/*/app`); the five package locks are gone, with every resolved version of `ui/`'s lock kept. `npm ci` runs at the
  root; `ui/angular.json` names dockview's styles by package path; the icon pipeline resolves the Tauri CLI.
- The `decryp7` registry is defined once, in the root `.cargo/config.toml` (crates/ and the demos had their own copies).
- `scripts/affected.mjs` (with tests): the projects a change reaches, from the Cargo and npm graphs, Tauri `frontendDist`,
  config paths and declared doc inputs, with the rust/ui halves and a nextest filter per app. `ci.yml` starts with a plan
  job and runs only the affected jobs, plus one matrix leg per app (`apps/<app>/paddock.ci.json`, the new `app-gates`
  action; the shell and workbench demo jobs are its first legs). `nightly.yml` runs everything with WebKit every night.
- Root `renovate.json`, `CODEOWNERS` (Gitea's Go regular expressions) and a root `AGENTS.md` for the monorepo; the rule
  changes of ADR 0014 §10 in `docs/rules.md`, effective per app from its import. Branch inventory:
  `docs/plans/monorepo-handoff.md`; `pre-monorepo` tags the 0.3.0 head.
- `scripts/publish.mjs` links every package it publishes to the `paddock` repository in Gitea (a failed link is a
  warning; the dry run prints "would link").

## 0.3.0 - 2026-10-25 (the plugin platform and workbench release)

The family release. Highlights: the survey work packages X21 to X54 (shared crates and packages the apps copied until now), the workbench
(`paddock-workbench`, `paddock-panels`, `paddock-view`, the workbench demo app), the out-of-process plugin platform (`paddock-plugin-api`,
`-host`, `-package`, `-test`, `cargo-paddock-plugin`, `paddock-ipc`), the i18n and accessibility kits in `@decryp7/paddock-ui` and
`@decryp7/paddock-e2e`, the shared lint preset, and a much faster CI. Versions: `@decryp7/paddock-ui`, `@decryp7/paddock-e2e` and
`paddock-shell` are 0.3.0; `paddock-commands`, `-download`, `-health`, `-jobs`, `-startup`, `-window`, `-dialogs`,
`-menu`, `-settings` and `-updater` are 0.2.0 (the last four expose types of the bumped crates); the crates new since 0.2.0 are published as 0.1.0 (the six former scaffolds - archive, bench, cli, live, mcp, metrics - have real code and are published too).

### Fixed
- paddock-mcp: stopping the loopback server ends connections whose client stays connected at once on Windows too (reads are cut into 100 ms
  slices that notice the stop; shutting a socket down does not wake a blocked read there, so `Serving::stop` waited about two minutes).
  paddock-pitwall's `FakePitwall::kill` wakes its accept loop once and joins it instead of connecting again (each refused connection costs
  about two seconds on Windows).
- WebKit (macOS WKWebView): every rule that sets `user-select` sets `-webkit-user-select` too (notification text, service-status code, pop-out title bar,
  drag ghost); reduced motion turns transitions off (`0s`) instead of 0.01 ms, which WebKit ran as real transitions and painted inherited colours late; the
  shell demo's key recorder focuses its button on click (WebKit does not). The test kit's `pressTab`/`tabKey` press Option+Tab in WebKit on macOS (full
  keyboard access is off by default). `ui/playwright.config.ts` has `gallery-webkit`, `shell-demo-webkit` and `workbench-demo-webkit` projects with
  `PADDOCK_WEBKIT=1`; CI runs them on the Mac runner for pushes to main and v* tags (job `e2e-webkit`, guarded by a conformance test). `prune-build-folders.sh` counts apparent size too (a late-allocating file system reported a full folder as empty).

### Changed
- The shared UI has a lint step: `npm run lint` in `ui/` runs `@decryp7/paddock-eslint` (rules 27 to 39 plus the angular-eslint template and
  accessibility rules) over every project, and the `ui` CI job runs it before the specs. All 155 findings are fixed (explicit OnPush in test
  hosts, no `any`, `pd-` font sizes and shadows from tokens, signal reads before the first await, labelled a11y exceptions with reasons).
  `pd-select` takes its value as a `model`; the glyph's `dots` input is no longer aliased; `pd-job`'s `(cancel)` output keeps its name with a
  reasoned exception. `@decryp7/paddock-eslint` resolves its peer dependencies from the linted app first (a linked preset works); the style
  rule accepts any `var(--token)` font family; rule 29 does not flag a read inside the operand of the first `await`; a spec may build a probe store.

### Fixed
- sccache in CI uses a local disk cache on every runner (host: `~/.paddock-ci/sccache`, 20G; containers: the `/sccache` mount, else a folder of the
  container) instead of the shared Dragonfly, which filled up and broke the Mac job's cache server. `setup-rust` pins sccache 0.19.0 on every
  OS, and a server that cannot start or answer leaves `RUSTC_WRAPPER` unset so the job builds without the cache. The Redis backend stays an
  option (`sccache-backend: redis`) and is unused by `ci.yml`.
- sccache hit rate on the host runners (macOS 2%, Windows 0%): sccache hashes every `CARGO_*` variable and the jobs set `CARGO_TARGET_DIR`
  to a per-job folder, so no key ever matched. The host jobs now set their build folder with `--config build.target-dir=...` on every cargo
  step (cargo configuration is not hashed) and `RUSTC_WRAPPER` is sccache itself: an earlier `rustc-wrapper.cmd` broke every Windows build,
  because cmd.exe's 8191-character command line is shorter than rustc's arguments for windows-sys. The new `stable-workspace` action moves a host job's checkout to
  `~/.paddock-ci/src/<name>` and links the hashed work folder to it, because sccache also keys on the compile's physical working folder
  (the workspace crates missed on every run; a symlink alone does not help, cargo canonicalizes). The macOS build folder now outlives the job.
- The Node scripts in `conformance/` and `scripts/` run when they are started through a symlink (`isMain`, compares real paths). Node gives
  `import.meta.url` the resolved path and `process.argv[1]` the given one, so after `stable-workspace` linked the macOS work folder the Chrome
  for Testing installer exited 0 without installing or exporting anything and the real-browser tests failed with "CHROMIUM_TEST_PATH names no
  Chrome for Testing". The same held for a script reached through `node_modules`. `install-test-browser` also fails when the installer printed
  no `CHROMIUM_TEST_PATH`.

### Added
- X51 review 5 fixes for `<pd-view>` (2 P3). A drawing label keeps 4 units from every box and every edge (its own included) and sits in the clear slot
  nearest the middle of its edge (`nearestSlot`, `chooseSlot`; "needs db" was 1 unit from its curve). A radial canvas is the bounds of what is drawn
  (boxes, edge paths, labels) plus the usual 16 padding, with no extra margin.
- X51 review 4 fixes for `<pd-view>` (1 P2, 1 P3; `ui/docs/review/x51-view/FIXES.md`). Edge labels are placed by one rule (`placeLabels`): a
  bowed edge's label sits at the apex of the bow on the outward side, and every label is checked against every box, every edge path and
  the labels before it, walking distance, place and side deterministically when it collides; the canvas grows to hold a label. A radial
  edge prefers a bow that does not cross another edge near an arrowhead (the shell to chromium edge now bows). `<pd-view>` scroll regions
  carry `data-layout="done"` once measured, and the e2e `open()` waits for it and for `document.fonts.ready`. Contact sheet `review-5/`.
- X51 review 3 fixes for `<pd-view>` (1 P2, 3 P3; `ui/docs/review/x51-view/FIXES.md`). The inset focus ring of a sortable header, of "Show as
  a list" and of a tree row no longer runs over their text (the e2e ring check now also asserts that). A scroll region is the containing
  block of its visually hidden text, so that text can no longer widen the page at 320 px (`SCROLL_CSS`). A second radial sample with
  spoke-to-spoke edges shows the bows (covered by the edge-crossing tests). Contact sheet `review-4/`: the pointer is moved off the view
  before every non-hover shot.
- `<pd-view>` has no status-to-glyph map of its own (rule 40): tones and icons resolve through `statusGlyph`, so errors draw the circle-x. `TONE_GLYPH` is replaced by `TONE_STATUS` and `toneGlyph`.
- X51 review 2 fixes for `<pd-view>` (0 P1, 6 P2, 9 P3; `ui/docs/review/x51-view/FIXES.md`). Edges never cross a box: back, sideways and
  long edges run in a lane outside the boxes and between the rows, radial edges bow or go round the outside (`route.ts`, a test over
  every layout and the sample, and over the real SVG paths); matrix headings keep a minimum width at 320 px; focus rings of sort headers,
  "Show as a list", scroll regions and the review filter are drawn inside their container (an e2e check over every focusable element);
  hover is a visible fill on rows and drawing boxes; a region that scrolls fades the side that continues; a drawing opens at its middle;
  the narrow "Changes data" badge is "Edits"; the review filter scrolls on one row; class members are padded evenly; the scatter shows
  its unit in the title only. Rule 19: `pd-view` reports (dev mode) a `needsAi` node drawn by a host that provides neither
  `VIEW_NEEDS_AI` nor `VIEW_OPEN_AI_SETTINGS`, and the hint reads "Set up local AI in this app's settings.". The contact sheet is
  `ui/docs/review/x51-view/review-3/`, every section from one commit.
- X51 review 1 fixes for `<pd-view>` (3 P1, 13 P2, 12 P3; `ui/docs/review/x51-view/FIXES.md`). The radial graph puts its hub in the middle
  and the rest on rings that cannot touch, in a canvas fitted to the boxes (a test over every layout: no two boxes overlap); graph
  boxes carry a status glyph and the status word in their name and in "Show as a list", which also lists captions and members;
  `@decryp7/paddock-ui/states` has `pd-needs-ai-card`, `pd-needs-ai` is a container over it, and a `needsAi` node draws the app's own
  component (`VIEW_NEEDS_AI`) or the same card with the plugin's reason and, only when the host provides `VIEW_OPEN_AI_SETTINGS`, the app's
  "Open AI settings" (the plugin's own `setup` action of a `needsAi` node is never sent to the plugin, rule 19); inline kinds pack in a row, words break only when they must,
  headings sit under the view title, stale is a warning with Reload, loading is a skeleton and busy a visible status, one filled
  button per view, one `pd-view-writes` badge, tree status on the mark only, numbers right-aligned with their unit (`Column.align`,
  `Column.unit`, `ChartSpec.unit` in `paddock-view`), chosen paths and secrets shown by name (`ViewHost` pickers resolve `{ value,
  name }`), class diagrams with a stereotype and a member compartment, the review list fits 320 px, scroll regions are tab stops
  only while they overflow. The contact sheet is `ui/docs/review/x51-view/review-2/` as sheets by section.
- Review 2 verification fixes. `pd-table`: a required column's floor is `min(128px, 40%)`, so in a phone-width pane the rows fit the
  body (no sideways scroll inside the table, the last row action stays inside, header and rows share one edge with a scrolling body).
  Recent files: the file name shortens in the middle (the extension survives) through `pd-path-text`, and a bare name takes no space
  for an empty directory part.
- Review 2 of the files and storage UI. The clear confirmation no longer repeats its title and is sentence case ("Clear logs?",
  "Up to 4.8 MB is removed."); loose entries and the folded smallest items of a tree share one "Other items" group (no group of one that
  repeats its row, no glyph that looks like a menu); `pd-table`'s `groupMono` takes a predicate, a column track in `em` is documented as
  wrong (header and rows differ in font size, which put the tree's Size header 5 px off its values), the header keeps the body's
  scrollbar width and group names truncate; the Storage table counts "3 kinds of data"; the `reveal` arrow is inside the margin; the
  320 px shots show their subject (Settings closed before the Files shot, the table scrolled into view, the row menu open).
- X51 `@decryp7/paddock-ui/view`: `<pd-view>`, the renderer of the declarative views plugins return (ADR 0002, `paddock-view`). Every
  node kind (stack, text, table with sort and paging, lazy tree, graph, diagram, form, review list, matrix, chart, badge, progress,
  empty, needs-AI, link); an unknown kind says "Update the app to view this" for that node only. Documents are validated on receipt by a
  TypeScript mirror of the engine limits (`validateViewDoc`), patches (`applyViewPatch`: replace by id with the base etag checked, or a
  whole document) are applied by `ViewStore` (stale or invalid: inline error with Retry, the last good view stays), actions leave as
  `ViewAction` with the host keys `row`, `page`, `node`, `finding`, `reason`, `values`, `column`, `descending` (matrix cells add `row`,
  `col`, `rowId`, `colId`). Confirmations, the OS browser and the path and secret pickers are the host's (`VIEW_HOST`, refused by default).
  Gallery section, Playwright spec (axe, 320 px) and the review sheet `ui/docs/review/x51-view/`.
- `cargo-paddock-plugin` (X51, ADR 0001): the plugin author's tool, `cargo paddock-plugin new | build | pack | keygen | sign | verify
  | run | test` on `paddock-cli` conventions (ported from Debrief's `cargo-debrief-plugin`). `new` makes a project that depends on
  `paddock-plugin-api` alone; `pack` writes a deterministic `.paddockplugin` (optionally Ed25519-signed); `verify` checks checksums,
  signature and trusted keys (exit 4 on failure); `test` starts the built program against a fake host, compares it with its
  manifest and runs the conformance checks (exit 5 on findings). `paddock-plugin-test` gains `FakeHost::launch(program, args)`, which
  starts a plugin program through the same launcher as the app.

### Fixed
- Findings of the independent screenshot review (`ui/docs/screenshots/REVIEW.md`): the menu bar never wraps (it stays one line and
  the app name gives way first; the title bar clips nothing at 320 px); the demo's runner names truncate with an ellipsis and a
  tooltip, and State and the counts give way before the name; `pd-path-text` shows at most one ellipsis; `pd-job` shows an icon
  beside Done and Failed, a Retry on a failed job when the host offers one, and a Cancel that is never disabled (a step that
  cannot be interrupted says so, and that Cancel acts when it ends; rule 11); the jobs status item counts the same elapsed time as
  the job card; a status chip whose state is unknown is neutral, not danger; `pd-segmented-control` groups its counts. The gallery
  keeps its click counters out of sight, names the tray popover after the accent's app, labels the metrics, and the README points
  at images that exist (14 sections, seven accents).
- UI suites green on the integration branch: the reference specs of jobs and notify provide the undo store the demo context now
  injects; `UNDO_NOTICE_KINDS` lives in `undo-kinds.ts` so the registration file imports no store (the registration lint); the shell
  demo's menu bar test expects Edit (undo, X44); the channels retry test steps the demo engine by hand (`?channels-step=manual`)
  instead of racing its 400 ms timer; the dock's "attach before dockview has loaded" spec forgets the module itself instead of
  relying on a fresh worker.
- Order-dependent UI specs (X50, rule 5): the Angular builder runs Vitest with `isolate: false`, so spec files share a window per
  worker. `installTestKit` now puts back real timers, restores spies, undoes stubbed globals and empties the page and both
  storages before and after every test; the dock's attach spec holds the dockview import (`forgetDockviewForTest(load)`)
  instead of polling, and `DockPersistence.flush()` replaces sleeps in the dock's persistence specs.
- X50 workbench review 2: folded table rows grow (`PdColumn.foldBelow`, additive; `headerHidden` for glyph columns), the
  Explorer slides over the dock below 480 px, severity glyphs by shape (new `pd:error`), an open fly-out is not drawn as
  selected, neutral or status-toned activity badges, the menu opens below its row and is never painted before it is placed,
  marks on provider results, the active tab stays visible in an overflowed strip, pop-out titles use the panel's title,
  the Outline and Files follow the active document after a restore, the assistant's declined/failed/approval states, the
  composer clears on send, a streaming cue and the log following the user's own question; save and manage layout dialogs
  are real dialog windows with declared contracts, and pop-outs are saved with the layout.
- `paddock-assistant`: `Access::Destructive` (a write that cannot be undone); `ToolInfo.destructive` and `destructive` on the
  `toolStarted`/`approvalNeeded` events (generated TS). The approval of such a tool is a danger choice: danger-tinted card,
  "This cannot be undone.", Allow as a danger button (never the primary) and Decline the focused default. New shared glyphs
  `pd:symbol-function`, `pd:symbol-type`, `pd:symbol-module`; `namesPaletteProvider({ icon })` also takes a function per match.
- Status glyphs (review 4 follow-up, rule 40): `PdNeedsAiCard`'s `icon` is a status (`'info' | 'warning'`, was `'alert'`), the
  pitwall needs-AI state, the assistant's tool cards and the Knowledge packs page draw their status through
  `<pd-status-glyph>`, and `assertStatusGlyphs`/`statusGlyphRenderProblems` (`@decryp7/paddock-ui/testing`) check the drawn
  shapes in each shared component's status states, so a status glyph bound by `[name]` cannot bypass the map.
- X50 review 4: icon tiles have no seams (the macOS drop shadow blends in sRGB) and `icons/tools/scan.mjs` fails a build
  on a step above 3 levels in any tile column; a reopened assistant conversation shows its tool cards, citations, declined or
  stopped calls and failed turn as they were live (`StoredMessage` tool `outcome`, `callSummary`, `write`, `destructive`,
  `error`, `endMessage`, all optional; `ToolFinished.outcome`); the assistant log keeps the latest item in view when it gets
  shorter; the status-glyph lint also refuses status → glyph maps in TypeScript.
- X50 review 3: one status → glyph map (`PD_STATUS_GLYPHS`, `statusGlyph`, `<pd-status-glyph>` in
  `@decryp7/paddock-ui/icons`) with a lint over every template, so errors draw the circle-×, never the warning triangle;
  `pd-popmenu` reveals by opacity, so keyboard-opened menus take the focus (Shift+F10 in the Explorer focuses the first
  item and Escape returns to the row); native checks and radios take `--pd-accent-control`; `--pd-surface-code` for code;
  `ShellNotice.short` for a small window's one-line toast; tab strips scroll only to tab boundaries without a scrollbar; a
  bottom slide-out stays off a full-height side column; the assistant's stopped tool is neutral, deleting the open
  conversation switches away (Undo brings it back), the title shows on send; the workbench demo's icon has its own
  silhouette on a neutral near-black tile.
- `scripts/new-app.mjs`: a new app has an e2e smoke suite on `@decryp7/paddock-e2e` (`playwright.config.ts`,
  `e2e/smoke.spec.ts`, `npm run e2e`) and, from the workbench demo, its unit tests (a `test` target, `test-setup.ts`, jsdom and
  the contribution lint); a template without unit tests gets no `test` script. The workbench demo has its own Vitest target
  (`ng test workbench-demo`, part of `npm test`). Checked end to end once: a generated app's Rust tests, build, unit tests and
  e2e pass against this repository's crates and packages.

### Changed
- BREAKING (X51, unreleased crates): one `ProtocolVersion` and one `GrantRef`. `paddock-plugin-package` drops its own
  `ProtocolVersion` (and the `version` module) and re-exports `paddock_ipc::ProtocolVersion`; `paddock_ipc` gains `Skew`,
  `ProtocolVersion::skew` and `introduced_in`, which `paddock-plugin-api`'s `HostInfo` now builds on instead of a second copy of
  the rule. `Manifest::check_compatible` and `paddock_plugin_api::compat::protocol_of` are removed (use `HostInfo`).
  `paddock_view::GrantRef` is now the validated type of `paddock-plugin-package` (private field, `GrantRef::new`; still a plain
  string in JSON, postcard and TypeScript), re-exported by the package; the view validator no longer re-checks it.
- X21 review 3: the resting "..." button shows the full subtle text on a selected row (the rest mix was 2.71:1 on the tint; the
  token test now covers the selected tint and surface-2); paths are cut at segment boundaries and keep their trailing segments
  (`…/Debrief/plugins/viewer/plugin-1.bin`); the donut total is one line; chart loading shows muted bars and a label (never an empty
  chart); chart error groups message and Retry; the filter stays (disabled) while loading; from 4 series on `pd-chart` isolates a series on
  hover and the guide asks for a non-colour key; dark disabled fields get more lift.

- X21 review 2 (`ui/docs/review/x21-data/REVIEW.md`): `pd-middle-text` measures the room it is given (`flex: 1 1 0`), so paths are cut
  only as far as needed and grow back when the table widens; the donut lays out by the card's own width (list under the ring below
  400 px, the card grows to hold it), the total in its middle is drawn at the ring's centre (a tree-shaken loader needs
  ECharts' `GraphicComponent`), shares add up to 100, a two-way sort hint, no count while loading or empty and a stable action
  track, locale-formatted counts, titles as "Label (unit)", short fields narrow the control only, disabled fields read as
  read-only. Design guide: dark palette slot 6 is #7A70FF (slot 6 is at least 20 from every other slot under protan and deutan),
  the scope of the CVD rule is written down, and the row "..." button rests in `--pd-row-action-rest` (subtle text at 75%, 3:1) instead of 40% opacity.

- X21 data parts after the independent review (`ui/docs/review/x21-data/REVIEW.md`): `pd-table` keeps its primary column at 128 px
  or more (optional columns drop out from the right as the table narrows; the action column is sized to what the rows can show;
  compact toolbar), rows are 32 px by default (24/32/36 by density) under a 28 px header, a quiet sort chevron shows on hover and
  focus, first column weight 500, selected rows get the accent tint and a 2 px bar, loading and error states and a projected
  next step for an empty table, middle ellipsis measured as one piece of text (`pd-middle-text`). Menus use shared `.pd-popmenu`
  classes (surface-3, 2 px focus ring inset, icon slot, rule before destructive items) and `copy-menu` gets the same ring.
  `pd-chart` draws a visible title (label and unit), loading and error states with Retry; donut: total in the middle, every slice named
  with value and share, slice order chosen so neighbours (the wrap-around pair too) keep delta-E 20 under protan, deutan and
  tritan (tested over the real palettes in `test/tokens/ring.spec.ts`), more than five slices merge into "Other"; only the top
  stacked-bar segment is rounded; a lone value between gaps gets a marker; one series uses the accent. `pd-field` puts the error
  under the control in place of the hint and takes `size="short"`. New `columns` glyph. Design guide: palette slot 6 (light) is
  #494FDB as in the CSS.

### Added
- `paddock-chromium`: a page's first load waits (within its timeout, on events) until the tab's own first navigation, reported
  by `Page.enable`, has committed or stopped, so it cannot cancel the load (`net::ERR_ABORTED`); an abort the driver cannot name
  carries the tab's navigation, lifecycle and document network events; only documents' network events are logged.
  `discover::TEST_ISOLATION_FLAGS` keeps a test browser off the network (no proxy lookup, no host but loopback resolves). The
  fake browser has `UserAction::SlowStartPage`/`FinishStartPage`.
- `paddock-chromium` on Windows: every end of the browser (the time limit's included) goes through its `Supervised`, so the
  kill-on-close job closes with it; the Chrome for Testing self-test checks the version manifest and a headless page dump (Chrome
  prints no `--version` there). The real-browser test runs on macOS and Windows CI too (install action, `catalogue:`).
- Review fixes for the files and storage UI (independent review, 2 P1, 11 P2, 9 P3). Settings > Storage is the shared `pd-table`: one
  line per row, rows grouped by cache or the user's data with the aggregate size on the group row, hover icon buttons (What is inside,
  Show in the file manager) and a "…" menu ending in Clear in danger text; the cache button is a normal button. The size tree no
  longer counts a folder twice (its size is on the group row, its items are the rows, with `pd:` glyphs and a title and Close);
  lower bounds read "at least 3.9 GB", rounded down. `pd-table` gains `groupSummary`, `groupMono` and `countLabel`. Recent files lead
  with the file name and show the folder as a muted second line; `pd-path-text` keeps the separator beside the ellipsis. Glyphs: the
  page fold fixed, bigger `file-code` brackets, a lighter `archive` lid, a `reveal` glyph for the action. The contact sheet is
  1440 x 900 at 2x with 320 px, hover, menu and confirmation shots.
- `conformance/ci/pin-runtime.mjs`: pins any `paddock-runtime` catalogue (size and SHA-256 measured while downloading, `--version`,
  `--chrome-for-testing`); `install-test-browser.mjs --catalogue` and the action's `catalogue:` input install the build a catalogue
  pins. `paddock-chromium`'s waits (`start_page`, start-up, `wait_ready`) run on the injected clock; its real-browser test runs
  in the Linux CI job. The `paddock-ci` image (v2) carries Chrome for Testing 156.0.8078.47, the build `chromium.toml` pins
  (was 156.0.8078.4); `scripts/ci-image.test.mjs` keeps them equal.
- Files and storage follow-ups (plan X31/X32). `paddock-storage`: the size tree (`Storage::tree`, `storage_tree`, `StorageEvent::Tree`:
  depth 3, 12 items per folder with the rest folded, bounded in entries and time, no links, one volume) and, in `shell/storage`, a
  Folders button on the Storage page that shows it as a `pd-table` grouped by top-level folder. `paddock-files`: `Files::open_at_line` and
  `files_open_at_line` (a granted file in the editor at a bounded line, the editor found per OS, never run); `RecentEntry::folder`.
  `@decryp7/paddock-ui/icons`: four glyphs (`file`, `file-text`, `file-code`, `archive`) and `fileIcon()` in `shell/files`, which `pd-recent-files`
  draws at 16 px; a contact sheet for their independent review (`CONTACT_SHEET=1 npx playwright test --project=review contact-sheet-x3x`).
- `paddock-plugin-api`, `paddock-plugin-host` and `paddock-plugin-test` (plan X51, ADR 0001 to 0003), the platform half of
  Debrief's `debrief-plugin-api`, `-host`, `-registry` and `-test`. `paddock-plugin-api`: platform protocol 2.0
  (`PlatformRequest`, `HostCall`), `Plugin`/`Contributions` (tools with checked schemas, settings, views, MCP tools), the
  `Extension` mechanism (`Contract`: an app's own postcard enums routed by namespace, never decoded by the platform), version
  rules with refusals that say who must update, host files, output files, `serve`. `paddock-plugin-host`: installed
  `.paddockplugin` discovery (verified before every start; a changed program is quarantined), grants with default deny and
  the pure `sandbox_for`, a `Supervisor` per plugin (restart with back-off on the injected clock, quarantine through
  `paddock-guard`), guarded `Remote<C>` proxies, grant-checked file reads, outputs and elevated operations, `PluginHost` and
  `Status` for the Plugins view. `paddock-plugin-test`: `FakeHost`, conformance checks, golden helpers and the fixture plugin.
- `paddock-guard` (plan X51, ADR 0001), from Debrief's `debrief_core::guard` without its plugin types: `catch` (panic to a typed
  `Crashed`), `Quarantine` with a `QuarantinePolicy` (3 failures in 10 minutes by default) on the shared `Clock`, failures as
  `Panic`, `Hang` or `Garbled` (a typed error the owner returns is not one), manual `release`, status, an observer, quarantined
  owners kept in a versioned state file that tolerates a missing or damaged file, and `Guard::call`, the building block of
  guarded adapters (refuses a quarantined or hung owner, runs under a time budget on the clock, catches panics, abandons hangs).
- `paddock-view` (plan X51, ADR 0002): the declarative view model plugins return. `ViewDoc` with `Node`/`NodeKind` (stack, text,
  table, tree, graph, diagram, form, review list, matrix, chart, badge, progress, empty, needs-AI, link), `ActionRef` (with a
  label), `ViewAction`, `ViewPatch` and `apply_patch`; JSON (camelCase) and postcard codecs with a size limit and a decode depth
  guard; `validate` with the ADR limits (errors name the node path; http and https links only; every interactive node labelled);
  a never-panics property test and a cargo-fuzz target (`crates/paddock-view/fuzz`); generated TypeScript in
  `@decryp7/paddock-ui` (`view/generated/view.ts`, stale-checked by a test). The `<pd-view>` renderer is the next step.
- The shell demo desktop app serves Settings > AI access (MCP): `Builder::mcp` with a sample server (two read-only tools, one action), the settings in its config folder and the client keys in the OS credential store.
- `paddock-storage` and `@decryp7/paddock-ui/shell/storage` (plan X32): what an app keeps on disk and clearing it safely. Declared
  `Category`s (cache or the user's data, a confined folder, items with the reason they stay, an optional removal through the app),
  a bounded size walk, a scan that is the preview, `clear` that needs it, confirms data per category, re-checks every item before
  deleting it and never leaves the app's own folders (`Storage::within`), as jobs with progress and Cancel (`storage_*` commands and
  `paddock://storage` in the shell plugin, `Builder::storage`). `paddock_files::Files::show_folder`. UI: `StorageBackend`,
  `StorageStore`, the Settings > Storage page and its confirmation window; the shell demo's old generic page is now "Demo data".
- `paddock-mcp` follow-ups (plan X22): `notifications/cancelled` stops the running call (its token is cancelled, it gets no answer);
  the tool calls of one connection run concurrently up to `Limits::max_concurrent_calls` (default 4) and are answered in any order,
  while everything else stays in order; `McpControl` and the Tauri adapter (feature `tauri`: `mcp_get`, `mcp_save`, `mcp_issue_key`
  for the key dialog's window only, `mcp_revoke_key`, `mcp_audit`, `mcp_audit_clear`, the `paddock://mcp` event) with the settings
  in a versioned file, the client keys persisted through `paddock-secrets`, the audit log announced to every window;
  `paddock_shell::Builder::mcp`. The UI side is `@decryp7/paddock-ui/shell/mcp` (Settings > AI access (MCP), the key and revoke dialogs,
  the audit viewer).
- Set-up checklist, no app wiring (plan X19 follow-up). `paddock_health::notify::os::Toaster` gains `request_permission` and
  `open_system_settings`; `PluginToaster` implements them (the plugin's `request_permission`; macOS `open
  x-apple.systempreferences:com.apple.Notifications-Settings.extension`, Windows `ms-settings:notifications`, GNOME
  `gnome-control-center notifications`, otherwise the words say where to look), so `ToasterAccess` needs no closures. `LinkPort::new(link,
  app_id)` starts Pitwall through `paddock-siblings` (`Handoff::Open`); not installed and too old come back as the step's words.
- First-run set-up checklist (plan X19). `paddock_shell::setup` (`Builder::first_run`): the steps in order with their own checks
  (`SetupItem`), the user's answers (skipped, shown) in `setup.json` through `paddock-env`, actions run on a worker with the
  outcome on `paddock://setup`, and the commands `setup_state`, `setup_act`, `setup_repair`, `setup_skip`, `setup_finish`. The shell
  brings four steps over small ports: the background service (`paddock-service`; Install, Repair, or Open Login Items where the
  user's switch is off), Start at login (the `pd.login` setting), notification permission (`Toaster::permission` through
  `ToasterAccess`, Repair opens the system settings) and Pitwall pairing (`paddock-pitwall`'s `Link` through `LinkPort`, with the
  shared needs-AI view and the pairing code to compare); an app adds its own (Debrief's tour). Every step is skippable and a step
  with a problem always has a Repair. `@decryp7/paddock-ui/shell/setup`: `SetupBackend` (Tauri and in-memory), `SetupStore`,
  `defineSetup` (a modeless `tool` window `pd.setup` and the Settings > Set-up page), `SETUP_CONTRIBUTIONS` (Help > Set-up…) and
  `provideShellSetup` (the main window opens the window once on a first run); the components are in `shell/setup/page`.
- `paddock-siblings` (plan X45): hand-off between the apps, from Pitcrew's `debrief_link.rs` and `handoff.rs`. `AppSpec` / `FAMILY` hold
  what each app accepts (the hand-off rows of `docs/ecosystem.md`); `Handoff` is `Open`, `Import { files }` (absolute existing files,
  at most 32, the app's extensions) or `Show { item }` (plain words); `Siblings::open` refuses an unknown app, itself and anything
  the app does not accept before looking for it, finds the program (`PATH`, then the install places per OS, the pre-rename name as
  "needs update"), and starts it detached with the paths or one deep link of its scheme (`pitcrew://show/machine/mac-mini`);
  "not installed" is a plain `Outcome`. The receiving side parses with `Handoff::from_paths` / `from_link`. `testing` has a file
  system and a spawner that start nothing.
- Paddock Workbench Demo (plan X50 W8): `apps/workbench-demo`, the workbench demo as an installable app on the `paddock-shell` and `paddock-workbench` plugins (layouts in the config folder, pop-out panels with the drag ghost, the assistant on Pitwall with one read-only sample tool and a calm "Pitwall not running" state), its own icon, ad-hoc macOS sealing, a release workflow from `workbench-demo-v*` tags (`scripts/demo-release.mjs`, `scripts/demo/`, shared with the shell demo), a CI job, and the starter section in its README. `ui/projects/workbench-demo` picks the Tauri backends when `inTauri()` and boots main, pop-out and dialog windows; `workbenchInvoke` (`@decryp7/paddock-ui/workbench`) sends the plugin's commands to it.
- Tooling of the demo apps (X50 review 2): one release script for both (`scripts/demo-release.mjs <app> ...`, `scripts/demo/bundle.sh` and `verify-macos.sh` take the app as an argument; a new demo is a row of `APPS`), `scripts/new-app.mjs --template workbench-demo [--accent]` starts an IDE-style app, `ui/e2e/workbench-demo-desktop.spec.ts` plays the demo's main, pop-out and dialog windows over a faked Tauri IPC, the status-bar spinner is 14 px with a 2 px stroke and toasts are at most 360 px wide and one line above the status bar at 480 px and below.
- `paddock-workbench` plugin (plan X50 W7): `paddock_workbench::Builder` (`layouts`, `panels`, `window_hooks`, `assistant`, each optional) builds the Tauri plugin `paddock-workbench`: the layout, panel and assistant commands in one composed table behind one guard, generated permission sets `default`/`popout`/`dialog` per window class, and generated `WORKBENCH_COMMANDS`/`WORKBENCH_PLUGIN` in `workbench/generated`.
- Every Paddock crate that parses untrusted input has a never-panics test (`paddock_testkit::assert_never_panics`, new: the one-line
  form of `corpus` + `never_panics`), so C36 reports nothing and is strict in Paddock's own CI (`paddock-conformance --strict C36`: the
  warnings of the named checks fail the run). C36 now assigns a file to the nearest crate above it.
- The `sidecar-self-test` composite action (rule 23 on Linux and Windows bundles) and its use in the shell demo's release workflow. The
  demo agent's `--self-test` is `paddock_proc::self_test` now (a failing check exits 1; before it always exited 0). `paddock-proc` was
  already in the agent through `paddock-service`, so no dependency was added.
- `paddock-files` and `@decryp7/paddock-ui/shell/files` (plan X31): the user's files. `PathGrants` (open only paths the user chose,
  by dialog, drop or command line; per window, bounded, expiring, canonical), the validators (`parse`, `canonical`, `output_file`,
  `child`, `confined`), validated pickers behind `Picker` (`NativePicker` over `tauri-plugin-dialog`), `Recents` (named lists in a
  versioned file, recorded only after a granted open, granted again on use), reveal, open and web addresses with command lines per
  OS (never a file that runs on open; http, https and mailto only), `Files` and the `files_*` commands in the shell plugin
  (`Builder::files`, drops granted by the window hook, `WindowGrants` for the app's own commands). UI: `FilesBackend`
  (Tauri, memory), `FilesStore`, `pd-recent-files`; the shell demo has a Files page.
- Undo and an activity journal (plan X44). `paddock_jobs::journal`: a bounded (at most 5,000 entries, cut texts), persisted (paddock-env
  versioned file, user-only permissions, a damaged file kept, a newer one never overwritten) log of what the app did on the user's
  behalf, each entry `NotUndoable`, `Available`, `Undone` or `Expired`; `record`, `mark`, `expire_before`, `entries`, listeners for
  pushing changes, a save failure kept for the app to show. Undoing stays the app's work. UI: `@decryp7/paddock-ui/shell/undo` with
  `UndoStore` (the history of the user's edits: labels, merge keys, groups, limit 100; port of Debrief's `UndoStack`), Edit > Undo and
  Redo (`UNDO_CONTRIBUTIONS`, Mod+Z / Mod+Shift+Z), the `pd-undo-toast` "Done, Undo" toast, `ActivityStore`, the Activity page
  (`ACTIVITY_CONTRIBUTIONS`) and `TauriActivityBackend` / `MemoryActivityBackend`. The shell demo shows all of it (Say hello is
  undoable). `paddock-jobs` now depends on `paddock-env`. The `tauri` feature adds `paddock_jobs::tauri_activity`: `manage(app, journal)` emits every entry on `paddock://activity`, the commands `activity_list`, `activity_undo` (runs the app's `Activity::on_undo` handler off the IPC thread, then marks the entry undone; the handler's `Err` text is the user's message) and `activity_mark`, with generated names in `shell/undo/generated/`. The schedule and journal tests moved into the single `it` test binary.
- `paddock-chromium` and `paddock-runtime` (plan X14). `paddock-chromium` is the one Chromium driver, merged from Debrief's
  `chromium-driver` and Spotter's `spotter-render`: one command-line builder with the start page always last, `Sandbox::decide`
  (root plus an explicit opt-in only), launch as a `paddock-proc` supervised tree with a time limit on an injected clock and a
  memory cap, the DevTools client that knows when the user closed a window, pages (snapshot, wait until readable, capture),
  both apps' readiness and challenge rules, discovery that gives tests only `CHROMIUM_TEST_PATH`, the pinned Chrome for Testing
  runtime and a fake browser for tests. `paddock-runtime` installs pinned runtimes (Chromium now, FFmpeg and llama.cpp later)
  from a checked catalogue as one job (download hashed while written, unpack through `paddock-archive`, self-test, install), keeps the previous release
  for rollback and quarantines a release that fails.
- `@decryp7/paddock-ui/live`: `streamCall` and `tauriChannelFactory` for commands that stream to their caller over a per-call
  channel (ordered delivery, nothing after the call settled, failure, handler error, last-message marker, abort). `paddock-metrics`:
  `folder_size` does not cross volumes (`other_volumes`) and reads a folder entry by entry, so a cancel or the time limit is seen
  between reads. CI: a step for `paddock-net`; `paddock-archive` and `paddock-net` take the workspace hack.
- `paddock-plugin-package` (plan X51, ADR 0001): the `.paddockplugin` package and manifest model, ported from Debrief's
  `debrief-plugin-package` and `debrief-plugin-api` manifest. `Manifest` with `Contribution` (tool, settings, view, MCP tool,
  extension namespace; `writes` marking on actions) and `Permission` (opened file paths, read/write folders by grant, programs,
  network hosts, named elevated operations, MCP, memory, CPU), parsed once from `manifest.toml` with limits and typed errors;
  validated names (`PluginId`, `GrantRef`, `HostPattern`, `Namespace`); a zip with `SHA256SUMS` and a detached Ed25519 signature,
  bounded reading (traversal, links, size and entry limits), `build`, `extract`, `verify_installed`; keys saved owner-only; trust
  levels Builtin / Signed / Unsigned with a versioned `TrustStore`. Fuzz targets for the manifest and the archive reader.
- `paddock-mcp` (plan X22, ADR 0007): the local-only MCP server. `Server` with `ToolDef`/`ResourceDef` registration, `Policy` (off by
  default, read-only tools, actions only by name), schema validation, result caps, cursors, time limits with cancel, panic
  containment, `AuditLog` with redacted arguments, `serve_stdio` and `serve_loopback` (per-client `KeyStore` keys, loopback peers
  only, bounded lines, connection cap), `client` request builders and the shared MCP types for Pitwall; a contract test of the
  2025-06-18 message shapes.
- `paddock-proc` (plan X54): every `Supervised` child on Windows runs in a job object of its own with kill-on-close (and
  die-on-unhandled-exception), so the child and every helper it started end when the value is dropped or the app exits or
  crashes, also helpers that left its process tree; `Supervised::in_job`. `paddock-ipc`'s launcher gets it through
  `Supervised` (`Child::in_job`). Windows refusing a job degrades to the tree kill.
- `paddock_jobs::schedule` and the shared schedule editors (plan X33). `Schedule` (every N seconds, days at times of day, cron with five or
  six fields) in the computer's or a chosen IANA zone with daylight saving (a time inside the spring gap runs once, shifted; a repeated
  time runs once), `next_check` (jitter, back-off after failures, a per-source minimum interval), `preview` (the words, the next runs and
  warnings for the editor), `due` with a `CatchUp` policy (`Skip`, `Once`, `All { max }`) for runs missed while the machine slept, and
  `PauseWindows` (pause windows and quiet hours: spans of local time on chosen days that may cross midnight; `holds`, `resume_at`,
  `next_open`). Time is always passed in (`UnixMs::from_clock`), so every case is a `FakeClock` test. Spotter's `schedule.rs` and
  `calendar.rs` are the base; Debrief's agent timers and Pitcrew's `pause.rs` become adopters. UI: `@decryp7/paddock-ui/schedule` with
  `pd-schedule-editor` (Every / At times / Cron over the engine's preview, warnings and problems) and `pd-pause-editor`, and a
  Schedules page in the shell demo. New dependencies of `paddock-jobs`: `jiff` (bundled tz database) and `croner`.
- The shared CI image (plan X53, `ci-image/`): `paddock-ci` on top of garage with cargo-hakari, cargo-machete, libduckdb, a pinned Chrome for
  Testing and sccache 0.18.0, every download checksum-verified, a verifying last build step and manifest, a manual `ci-image` workflow that
  pushes it from CI. `ci.yml` runs its Linux jobs in it and no longer installs Node, browsers or hakari/machete per job; `setup-rust` skips the
  toolchain install inside it.
- `paddock-testplan` (ADR 0005, plan X52): `.sighterplan` / `.sighterresult` as TOML. `parse_plan` / `parse_result` (4 MiB, 5,000 cases, 200 steps, 4 KiB
  strings, unknown keys named by line, newer majors refused), typed ids and the closed `Step` enum, `Plan::to_toml` (canonical) and `Plan::hash`,
  secrets by reference (`SecretRef`, `Resolver`, `Redactor`, `SecretRedactor`, `lint`), `RunResult::to_toml` with redaction, `Coverage::from`,
  `diff`, `junit::write`; property tests and a fuzz target.
- `@decryp7/paddock-ui/workbench/dock` (plan X50 W2a, W2b): the workbench dock over dockview (optional peer, loaded on first use): `<pd-dock />`,
  `WorkbenchDock` from `provideWorkbenchDock` (`showView`, `closeView`, `openPanels`, `activePanel`, perspectives, named layouts, `verdict`/`onWindowPlan`
  for the Explorer column, checkpoint), `planLayout` adapter with grow-back and a "layout adjusted" notice with Undo, auto-hide edges, floating groups,
  drop guides, pop-out through `PANEL_WINDOWS`, Ctrl+Tab switcher, `pd.wb.dock.*` commands and keys, and a `DockLayoutStore` port (memory, localStorage, IPC).
- `paddock-panels` (plan X50 W3): pop-out panel windows. Validated panel ids (`<view>` / `<view>#<key>`), placement on any display
  clamped to its work area (mixed scales), remembered place per view, at most 12 per host, closing a host closes its pop-outs,
  dock-back events (`paddock://panels`), the drag ghost window (never left behind), and UI-state forwarding only between the windows
  of one host (512 KiB, rate-limited, dialogs get display state only); commands `panel_*`, `panels_list`, `ui_sync_publish`,
  `drag_ghost_*`; generated TypeScript in `workbench/panels/generated`.
- `paddock-assistant` and `@decryp7/paddock-ui/workbench/assistant` (plan X50 W6): the assistant over Pitwall: `LlmProvider` port, prompted tool protocol, `AssistantTool` with budgets and an approval step for tools that write, a bounded cancellable tool loop on an injected clock, versioned bounded conversations, the Pitwall adapter, `assistant_*` commands and the `paddock://assistant` event, and the `pd-assistant` chat pane with its store, safe markdown renderer, context chips, conversation list and tool-approval prompt.
- `paddock-workbench` (plan X50 W2a/W7): the dock's layout store, a bounded `paddock-env` versioned file in the config folder,
  served by `layout_get` [MAIN | POPOUT] and `layout_set` [MAIN] with the `CommandError` envelope.
- `@decryp7/paddock-ui/workbench/palette` (plan X50 W5): `<pd-command-palette>` and `PaletteStore`: the palette's own commands
  and "Open <view>" entries (`>`, recent and common first, word-start, inner and initials matching, "did you mean"), contributed
  providers by prefix (debounced, `AbortSignal` aborted on the next keystroke or close, late answers dropped, capped at 50,
  inline error with Retry), `namesPaletteProvider` over an engine's `names_search` (X18), Mod+Shift+P and Mod+P.
- `@decryp7/paddock-ui/workbench/explorer` and `/workbench/frame` (plan X50 W4): `<pd-explorer>` (one section per Explorer
  provider: lazy, paged with "Show more", cancellable on collapse, middle-truncated names, context menu on right-click and
  Shift+F10, drag data, empty state with a command, errors with Retry) and `<pd-workbench>` with `provideShellWorkbench`:
  title and menu bar, activity bar (badges in the accessible name, fly-outs, overflow into More, pinned bottom items),
  the Explorer side bar sized by the user and closed and reopened by the layout plan in a narrow window, the stage slot for
  the dock, status bar, palette, notifications, dialogs, F6 regions, the Jobs view and "Toggle side bar" (Mod+B).
- `ui/projects/workbench-demo`: the workbench reference app on mock backends (views with layouts and instances, Explorer
  sections, palette providers including `@` over a names search, perspectives, shared state, assistant context, jobs).
- `@decryp7/paddock-ui/workbench` core (plan X50 W1, ADR 0013 §2): the workbench's contribution kinds in the shell's one registry
  (`defineView` with a required `ViewLayout`, `defineActivityItem`, `defineExplorerProvider` (lazy, paged, cancellable),
  `definePaletteProvider` (one prefix each, `AbortSignal`, capped), `definePerspective`, `defineSharedState`, `defineAssistantContext`),
  `provideWorkbenchContributions`, the typed `WorkbenchRegistry` (offered views by `when`, instances as `<view>#<key>` panel ids,
  palette provider by prefix), `VIEW_PANEL` and the `WORKBENCH_PORTS` the frame provides. The shell's `assertContributionsValid`
  checks every kind: a view without a layout or with `min > pref`, targets naming missing views, commands or Explorer sections,
  palette prefix conflicts, perspectives naming missing views.
- Wall-clock limits on the injected clock everywhere (rule 40, follow-up of X20/X13): `CancelToken::on_cancel` (waits are
  event-driven), `FakeClock::{waits_started, wait_for_started}`; `paddock-ipc` `PeerOptions::clock`, `Host::with_clock`,
  `Authenticator`, `Client::connect_on`, per-client handshake threads, `ServerConfig::{max_connections, max_handshakes,
  handshake_timeout, clock}`, `Subscriptions`, `Peer::id`, the Windows discovery-file owner check; `paddock-download`
  `HostCaps::{with_clock, clock, held}`; `paddock-window` `WindowConfig::clock` and `teardown_step_on`; `paddock-health`'s
  debounced writer on the centre's clock; `paddock-proc` `Supervised::terminate` returns `Terminated`; `JobPool::hold`.
  UI: `FakeClock` in `@decryp7/paddock-ui/shell/testing` (wall and monotonic readings, `every`, `after`, `setWall`).
- `paddock-live` and `@decryp7/paddock-ui/live` (plan X29): the live feed. `Hub<S: LiveState>` (state, sequence numbers, bounded
  subscriber queues with latest-wins merging and snapshot resynchronisation of slow consumers), `Frame` (snapshot, delta, link),
  `run` (a `Source` kept connected with `Backoff` on the shared `Clock`, announcing the `Link`), `Channel`, and the `tauri` adapter
  (`paddock://live/<channel>` events, `live_snapshot`). UI: `withLiveFeed` (SignalStore feature: fold, gap resync, link, request
  status), `foldFrame` / `parseFrame`, `tauriLiveTransport` / `MemoryLiveTransport`, bounded list helpers and `Debouncer`; a
  Rust-generated conversation fixture keeps the TypeScript fold equal to Rust's.
- `paddock-packs` Tauri adapter and `@decryp7/paddock-ui/shell/packs` (plan X15/X23): `paddock_packs::tauri` (`Setup`, `install`; commands `packs_status` and
  `packs_reload`; the `paddock://packs` event on every real change; a `paddock-health` entry that goes down with the first refused pack and whose Repair
  (Retry) reloads), `paddock_packs::view` (`kind`, `KindView`, `PacksView`: the pack type erased for the UI), `paddock_shell::Builder::packs`, and the
  Settings > Knowledge packs page (`PdPacksPage`: the packs in use with built-in or yours, each refused pack named with what to fix, ignored keys, Reload as the
  primary button when a pack is refused, "Still working", an inline error with Retry; file names shortened in the middle). `PacksBackend` (Tauri and in-memory),
  `PacksStore`, generated wire types and command names. The shell demo has the page (`?packs=problems|notes|clean`) and a sample kind with a watched
  `packs/` folder.
- `paddock-watch` (plan X23): `Debouncer` on the shared `Clock`, the `ChangeSource` port (`FakeSource`, `NotifySource` behind the
  `notify` feature) with `spawn`, and Debrief's settle rule (`Settle`, `Batcher`, `scan_folder`). `paddock-packs` now watches through it.
- `paddock-net` (plan X16): the outbound HTTP policy. `Egress` (`send`, `stream`, `set_offline`, `download_transport`), `Policy`
  (reach, redirects, caps, timeouts, allow-list, per-host gap), `Reach`/`Class` classification, `Wire`/`Lookup` ports with `UreqWire`
  (paddock-download's TLS and proxy, the address guard on the connecting addresses, one pool per proxy and reach), `FakeWire`,
  `StaticLookup`. A redirect to 169.254.169.254, to the LAN or to this computer from a public start is refused; offline refuses
  before any lookup or socket. `paddock_download::ureq_config` exposes the shared agent configuration.
- `paddock-channels` now sends over `paddock-net` (`EgressPoster`, `channel_policy`; `UreqPoster` is gone), keeps one secret per
  channel (`channel:<id>:secret`), allows plain http only to this computer, and has the settings-page engine `ChannelsControl`
  with the `tauri` adapter (commands and the `paddock://channels` event).
- `@decryp7/paddock-ui/shell/channels` (plan X17, UI half): Settings > Notification channels. `ChannelsBackend` (Tauri adapter and an
  in-memory engine with the engine's validation, secrets in a map and test outcomes `succeed`, `rejected`, `unreachable`,
  `missingSecret`, `hang`), `ChannelsStore` (the engine's refusal of a save shown as it is, a per-channel test state that is
  never timed out, removal clears the secret), and `PdChannelsPage` in `shell/channels/page` (a table with Edit, Send test and
  Remove on each row, one Add channel, an inline editor on Signal Forms, "Still working" and the engine's advice inline).
  The token or password is typed in the modal `pd.channels.secret` dialog (`PdChannelSecretDialog` in `shell/channels/dialog`)
  and goes from that window straight to the engine, never through a store, event, log or URL. The shell demo registers both.
- `paddock-build` (plan X34): the Tauri build step in one call (the Windows manifest in every binary, sidecar placeholders, rerun
  triggers; the manifest is shared, the shell demo gains it); `paddock_proc::self_test` (the `--self-test` of a sidecar);
  `paddock-sidecar` in `@decryp7/paddock-conformance` (`build` and `self-test` for every app's sidecars; the shell demo's
  `agent/sidecar.mjs` is now three lines over it, and `new-app` carries that).
- Conformance checks C34 (sidecars declared for the bundle check and implementing `--self-test`), C34 (every `untimed` call of a
  `withCallTimeout` policy is a declared job-starting or user-waiting command, rule 12; C35) and C36 (parser crates have a fuzz target or a
  never-panics test; warning).
- Reusable workflows `app-fuzz.yml`, `app-mutants.yml` and `app-never-panics.yml` (plan X41, from Debrief's fuzz.yml and mutants.yml);
  never-panics tests with `paddock_testkit::{corpus, never_panics}` for the release manifest and the launchctl report parsers.
- Accessibility checks (plan X49). `@decryp7/paddock-e2e`: `axeInThemes`, `axeTargets` (a list of windows by name), `axeEveryDialog`
  (axe over the window of every dialog in the app's `dialog-contracts.json`, both themes, so a new dialog is covered the moment it is
  declared; an empty list is an error), and the keyboard-only helpers `tabWalk`, `expectTabOrder` (no trap, no stop without a focus
  indicator), `expectReachableByKeyboard` and `expectEscapeReturnsFocus`. `@decryp7/paddock-ui/shell`: `accentProblems`, `cssRules`,
  `resolveTokens` and `definedAccents`, the contrast and colour-vision targets of `test:tokens` as pure functions an app runs on its
  own accent (`test/tokens` now uses the same code; a spec holds every accent of the family to it). `paddock-conformance` C33: an
  e2e spec runs axe, every dialog of the contract file is covered, warnings for a missing keyboard flow or accent test. The shell
  demo's `shell-demo-a11y.spec.ts` runs it all. `ShellDialogs.loaded()` now waits for the dialog shell itself (a window still on the splash passed it).
- `@decryp7/paddock-ui` data parts (plan X21): `/table` (`pd-table`: sortable columns with `aria-sort`, filter, column menu, optional
  group rows, CDK virtual scroll above 100 lines, one tab stop with arrow/Home/End/Page keys, Enter opens, Shift+F10 and right-click
  open the row menu, up to two hover icon actions plus a "..." button and the same list in the menu with destructive items last,
  columns that drop out by the table's own width so nothing scrolls sideways at 320 px, middle ellipsis for paths); `/chart`
  (`pd-chart` over ECharts loaded lazily through `PD_ECHARTS`, theme and palette from the tokens and re-read on a theme change,
  accessible name and text twin, `chartOption` for line, area, bar, stacked bar and donut, escaped tooltips, works with the test
  kit's `FakeECharts` through `fakeEchartsLoader`); `/forms` (`pd-field` and `pdFieldControl` for Signal Forms: label, hint and one error
  with the alert icon at 14 px, when errors show, words for the built-in kinds). Based on Pitwall's and Spotter's `row-nav`/`row-menu`,
  Pitcrew's, Pitwall's and Spotter's chart options and the settings window's field. Gallery sections, Playwright specs (gallery and
  shell-demo; the demo's Runners page now uses `pd-table`) and a contact sheet at `ui/docs/review/x21-data/` for the independent
  review (not approved yet).
- `paddock-archive` (plan X24): safe unpacking of zip, tar, tar.gz and tar.xz. Limits on entries, file size, total size, expansion
  ratio, depth and path length, checked while writing; `..`, absolute paths, drive letters, device names and case-only duplicates
  refused; `Links` (refuse, skip, copy, keep-relative), `Layout` (keep, strip, flat), a name filter, file modes; all-or-nothing
  `extract` through a staging folder that is swapped in; `extract_job` for a `paddock-jobs` job with phases and Cancel; `sweep_stale`;
  a fuzz target.
- `tools/macos-vm-smoke.sh` and the `service-smoke` workflow (C21): the service-after-update smoke runs in a fresh Tart VM (pinned
  macOS base image; `--guest linux` for a systemd --user session with `scripts/shell-demo/smoke-service-update-linux.sh`), always
  deleted, one at a time, with disk and load checks (rule 7).
- `paddock-metrics` (plan X30): the tiered metrics store (`TieredStore<P: Series>`, checked `Retention`, bounded memory and file, late samples
  dropped, `StoreFile` through paddock-env), the machine series and `Sampler` on the shared `Clock` (CPU, memory, free disk of a path's
  volume, the app's own memory with PSS on Linux), `volume_free` / `free_bytes` and a bounded `folder_size`.
- i18n kit (plan X48). `paddock-i18n build [--config paddock-i18n.json] [--check] [--no-extract]` runs an app's whole translation
  build from one declaration: the `localize-extract` run over its built output, every catalog (sources, manifests, extraction),
  the pseudo-locale and each translated `messages.<tag>.xlf` into its runtime JSON together with the shell's translations
  (Debrief's `build-locales` and this repo's `scripts/build-i18n.mjs` are replaced by it; `--check` writes nothing and fails on
  drift, `--no-extract` reads the committed catalogs so no build is needed). `LanguageChoice` now also names a shipped
  translation by its tag, `isLocaleTag` validates one, and `@decryp7/paddock-ui/shell/i18n/page` is the Settings > Language page
  (`PdLanguagePage`, `defineLanguageSettingsPage`): System default, English, each translation by its own name, the pseudo-locale
  where the app ships it, a restart offer. `paddock-conformance` C32 runs `build --check --no-extract` over the app's
  `paddock-i18n.json`.
- `app_relaunch` (`paddock-startup`, a window-class command: any window, a dialog lists it in its contract) and
  `StartupBuilder::relaunch(|app| app.restart())`: the checkpoints are written to the session first, then the app's relaunch
  runs, so the whole app restarts (a language change from the Settings window); without a hook it answers `relaunchUnavailable`,
  a failing one `relaunchFailed` and the app keeps running. The shell demo wires it; the Language page calls it through
  `LANGUAGE_CONFIG.reload`.
- The app IPC kit (plan X28). `paddock_commands::CommandError` / `ErrorCode`: the one error envelope (code, message, retryable,
  hint, field, cause, kind), with constructors, `From` for `io::Error`, strings and the guard's `Refusal`, and its TypeScript
  generated into `@decryp7/paddock-ui/ipc`. `@decryp7/paddock-ui/ipc`: `toCommandError`, `CommandFailure`, `withCallTimeout` (a
  Proxy with a default, per-method limits and `untimed` for job-starting commands, rule 12) and `callTimeoutProblems`,
  `provideBackend` (Tauri or a lazily imported mock). `@decryp7/paddock-ui/ipc/testing`: `parseMockOptions` / `formatMockOptions`
  (`?mock=&latency=&fail=&hold=`) and `withMockOptions` (latency, failures, held answers, recorded calls).
- `paddock-bench` (plan X26, rule 16): the benchmark harness with stored budgets. `Recorder` (median of several runs on an
  injected `Clock`; `ManualClock` for tests), `Kind` (startup, throughput, first event, query latency, memory: unit and
  direction), `Results` (versioned results file per app, atomic, bounded), `Budgets` (`budgets.toml`: limit, tolerance, regression
  against the previous run, `propose`), `check` (pass, tolerated, over budget, regressed, missing, wrong kind, unbudgeted;
  text, Markdown, JSON) and the `paddock-bench check|propose` command (exit 5 on a miss). `.gitea/workflow-templates/bench-nightly.yml`
  is the nightly workflow template.
- `paddock-cli` (plan X25): the family's command-line conventions. `Exit` (0 ok, 1 failure, 2 usage, 3 not running, 4 refused,
  5 findings, 130 interrupted), `CliError` with a next step, `finish` (one JSON object on stdout in `--json` mode, errors
  included), `Table` (text, CSV, JSON; bounded cells), `Progress` (throttled, de-duplicated phase lines on stderr, injected time)
  and `StopFlag`, `Help` and `version_line`, `CommonFlags`, `parse_time`, `parse_size`, `format_size`. `paddock_service::Verb`
  describes itself for `--help`, rejects extra arguments with a hint and decides `status`'s exit code.
- Paddock runs its own conformance checks in CI (C06, C14, C15, C16, C29, C30, C31; the app-only ones are skipped with reasons in
  `ci.yml`); C24 runs non-blocking until the `docs/images` review lands. New check C31: ADR numbers are unique. The waiver of a
  Rust test sleep (C30) must give a reason: `// conformance: hang-guard — <why>`.
- Tests no longer sleep to wait for other threads: `paddock-jobs` `tests/parallel.rs` and `tests/pool.rs` (gates, a barrier and
  event waits) and `paddock-window`'s exit-watchdog test (the process end is a channel event).
- `paddock-names` search index and `names_search` (plan X18 follow-up): the catalogue keeps hash maps for the exact, joined and alias
  rungs and an inverted index of words (prefix by range, inside-a-word by scan, typos by letter-bag and edit distance), so a
  search over 250,000 names takes about 20 ms (was 500 ms; `cargo bench -p paddock-names` fails over 50 ms). `search_scan` ranks every
  entry and a property test checks that both give the same answer. `NamesService` + `NamesSearchRequest`/`NamesSearchReply`
  are the engine side of the palette's `names_search` command (arguments validated in Rust, catalogue swapped whole).
- Conformance check C24 (rule 22): every image under `docs/screenshots` matches its `hashes.json` entry and has a `REVIEWED.md` row
  (image, SHA-256, reviewer, date) with the current hash; `docs/images` needs the row. A regenerated image that changed fails until
  it is reviewed again.
- `@decryp7/paddock-e2e` `paddockConfig()` and `captureDocScreens()` (plan X39). The config preset: projects Chromium and WebKit
  (plus `screenshots` only with `SCREENSHOTS=1`), the port from an environment variable (required on CI), Chrome for Testing
  only through `CHROMIUM_TEST_PATH`, `retries: 0`, traces on failure, blob reports for shards. The runner takes the five apps'
  screenshot tables: both themes at 1440 x 900 @2x, frozen clock, long pages framed, `docs/screenshots/<theme>/<name>.png` and a
  `hashes.json` for the review gate (`clock: 'paused'` stops the fake clock at exactly the frozen time). Node tests for the pure parts and a Playwright self-test on `data:` pages.
- `paddock-testkit` (plan X40): the Rust test kit. `Scratch` (work, home and tmp folders, a leftover check on drop), `env_lock()` and
  `EnvLock::hermetic` (HOME, APPDATA, XDG_* and TMPDIR in the scratch folder, restored afterwards), golden files with
  `PADDOCK_UPDATE_GOLDEN`, `FakeRunner` for OS-command seams, `corpus`/`never_panics`, and `FakeClock` re-exported from
  `paddock_jobs::time`.
- Conformance check C30 (warning level, rule 40): a `#[test]` fn that compares a duration measured with `elapsed()`,
  `Instant::now() - x` or `duration_since` against a limit; a `thread::sleep` in a test that uses threads; and `Date.now()`/`performance.now()`
  differences under `expect` in TypeScript specs. A hang guard of at least 10 s may carry `// conformance: hang-guard`.
  First findings in Paddock: `paddock-diag` window.rs, `paddock-proc` login.rs and supervised.rs, `paddock-updater` tests,
  `paddock-window` exit.rs and tauri/tests.rs.
- `paddock-names` (plan X18): identifier search per rule 20, from Debrief's `names/` (segmentation with the embedded word list,
  normalisation, grouping of spellings, typo distance, the ranking ladder and the clarifying question) and Dyno's counter search
  (every word in any order, other fields ranked below the name). `Catalogue::new` / `text` / `with_vocabulary`, `Entry`,
  `search` -> `Search { matches (how, why), clarify }`, `Style::{Path, Text}`. Pure and bounded; property tests for
  never-panic, determinism and self-lookup.
- `paddock-channels` (plan X17): outbound notification channels (webhook, ntfy, e-mail) from Pitcrew's `notify-channels` and
  Spotter's `mail.rs`. `Settings` with `validate`, secrets through `paddock-secrets` (`channel:<id>`), bounded `Message`s,
  `Dispatcher` (parallel channels, retries with `paddock_jobs::time` back-off and `Retry-After`, cancel, panics contained,
  `test` / `test_with` for the settings page), ports `HttpPoster` (`UreqPoster` over `paddock-download`'s agent, proxy and OS
  certificates) and `MailSender` (`LettreSender`), `FakePoster` / `FakeMail`. `paddock_download::ureq_agent` is new: the one
  place the TLS and proxy set-up of a ureq agent lives.
- `paddock-ipc` (plan X13, ADR 0001 step 1): the family's one IPC from `debrief-ipc` and `dyno-ipc` (with Pitcrew's service
  pipe SDDL). Postcard frames with a skip of oversized frames (one call fails, not the link), private endpoints, the token +
  pid + protocol-version handshake, a thread-based peer (calls both ways, streams with credits, cancel, pushes, busy, typed
  errors), the launcher on `paddock-proc` and the child loop, and the companion `link`: an owner-only discovery file
  (stale and untrusted files ignored), `LinkServer`, and `LinkClient` with reconnect back-off on `paddock_jobs::time` and
  replacing a companion of another build. A frame-codec fuzz target (`crates/paddock-ipc/fuzz`); JSON numbers in `Json`
  now cross unchanged (`float_roundtrip`, found by the fuzzer).
- `paddock-packs` (plan X15, decision D11): knowledge packs for all apps. `PackKind` (serde type, format number, the app's own
  rules), `parse_pack` with `Limits` (file size, entries, string length, nesting, values, files), unknown keys as named warnings,
  a bad pack refused whole with a reason while the rest load (last good version kept), `PackLoader`/`PackStore` (build new, then
  swap, observers told once per real change), `Reloader` (debounced hot reload on the fake-able `Clock`), the `ChangeSource` port
  with a `notify` adapter (feature `watch`; X23 takes it over), `Snapshot::health()` and `user_regex` (length and size caps, typed
  errors; merges Debrief's and Spotter's copies).
- Shell demo: the sample agent is its own crate, bundled as `externalBin` on every OS (`agent/sidecar.mjs` in
  `beforeBuildCommand`), ad-hoc sealed with the app; `shell-demo-agent --self-test` runs from the built bundle in the macOS
  verification (which also checks every Mach-O's TeamIdentifier) and from the .deb / the bundled .exe in the release
  workflow. `scripts/new-app.mjs` carries the agent into new apps, renamed.
- `@decryp7/paddock-ui/shell/pitwall` and `paddock-pitwall`'s `AiSnapshot` (ADR 0004): the family's one `<pd-needs-ai>` component.
  It shows the engine's sentence for a missing, stopped, unpaired, paused, incompatible or model-less Pitwall and only the
  actions the engine offers: Connect (the six-digit code to compare, Cancel), Use the built-in engine for this session (the
  repair that does not depend on Pitwall, rule 19), Open AI settings, and `(step)` for what only the app can do (open or
  install Pitwall, update, change permissions). `PitwallBackend` port (Tauri over the four `PITWALL_COMMANDS` and the
  `paddock://pitwall` event, and an in-memory engine), `PitwallStore` (SignalStore, request status union, listens to the event),
  `providePitwall`. The wire types and names are generated from Rust (`ts-rs`, stale files fail `cargo test -p paddock-pitwall`).
  `Session::snapshot` builds the value. The shell demo has a Local AI page on a fake Pitwall (Vitest and a Chromium spec: axe,
  320 px).
- `paddock-pitwall` line coverage is above 99% (lcov): the socket error arms are classified by pure functions with tests, and the
  pairing races (an approval after the request expired, a late answer for a replaced request) are tested deterministically.
- `@decryp7/paddock-ui/shell/service` (plan X4): Settings > Background service. `ServiceBackend` (Tauri adapter and an in-memory
  one that plays install, a repair's phases, failure, busy, switched-off and needs-approval), `ServiceStore` (status, the
  `paddock://service` updates folded in, "Still working" while a repair runs and never timed out, an inline error with
  Retry), `defineServiceSettingsPage` for the `pd.login` page and `SERVICE_SETTINGS_COMMANDS` for the Settings dialog's
  contract, and `PdServicePage` in `shell/service/page` (a status word, the engine's message, Install, Repair and Open Login
  Items… only where the engine says they apply, the "Start at login" switch beneath in the generic settings form). The shell
  demo shows it (`?service=notInstalled|switchedOff|...`, `?service-outcome=fail|hang|...`).
- `paddock-service` in the app (plan X4b): the Windows service host (`--service`: the program in the user's session,
  restarted, moved with the session, stopped gracefully) behind a `Sessions` port; `ServiceControl` and the `tauri`
  adapter (`service_status`, `service_repair`, `service_install`, `open_login_items`, the `paddock://service` event, the
  health entry and its Repair, start-up checks); `paddock_shell::Builder::service` with the `pd.login` "Start at login"
  section; `RepairAction::OpenLoginItems` in `paddock-health`; the shell demo's sample agent (`shell-demo-agent`, its
  generated plist and NSIS hooks) and `scripts/shell-demo/smoke-service-update.sh` (C21, disposable Macs only).
- `paddock-service` (plan X4, decision D4, rule 24, catalogue R03/R05): background services and login items. One
  `ServiceSpec` rendered (pure, golden-tested) as the bundled launchd plist for `SMAppService` or a plist file, the systemd
  user or system unit, the Windows `Run` value, the Windows service as `sc.exe` calls and the NSIS installer hooks (they
  replace the hand-written `src-tauri/macos/*.plist` and `src-tauri/windows/installer-hooks.nsh`). Backends for
  `SMAppService`, plist + `launchctl`, systemd, the `Run` value and the Service Control Manager (directly or through one UAC
  prompt), all behind the `System`/`AppService`/`Elevator` ports with recording fakes (`testing`). `plan` + `repair::replace`:
  unregister, `launchctl bootout`, wait until gone (bounded), register, check, retried; once per version change where the
  OS pins the build, automatically for a refused job while the service is down, a missing or moved program re-pointed, a
  newer copy's registration left alone, the user's switch never overridden, nothing installed unasked. `Manager` (status,
  `on_start`, repair, install, uninstall, the registered version in `service-<label>.json`, a cross-copy lock,
  `RepairTracker` progress), `ServiceStatus::health` for `paddock-health`, the `pd.login` launch-at-login section, the
  exe-changed restart (`watch`), the login-shell `PATH` for a supervised program (`supervised`) and the shared verbs.
- `paddock-pitwall` (ADR 0004, plan workbench section 15): the one Pitwall client, extracted from Debrief 1.1's engine and checked
  against Pitwall's router. Discovery (`discovery.json` from `paddock-env` folders, Local then Roaming on Windows, else port 11435),
  the key in `paddock-secrets`, pairing with the user's consent on a background thread, a typed `Client` (health, select, models,
  jobs, tokens, tasks, embeddings in batches, chat whole or streamed, cancel within a read slice, provenance from `X-Pitwall-*`,
  capability checks with Pitwall's reasons), retries with back-off and `Retry-After` that never repeat a stream after its first delta,
  `PitwallError` with `user_message`/`next_step`, `AiState` and `NeedsAiView` for the shared needs-AI component, the Automatic /
  Pitwall / Built-in choice with `run_or_fallback` (never a silent mix), health reporting whose Repair does not depend on Pitwall, the
  bounded loopback HTTP transport (also for Debrief's llama-server client, X16 note) and a fake Pitwall (`testing` feature) with a
  contract test and an optional check against Pitwall's source.
- `paddock_jobs::time` (plan X20): one clock for the family. `Clock` (monotonic and wall readings, a cancellable `wait`),
  `SystemClock`, `FakeClock` (moves only with `advance`; `wait_for_waiters` lets a test advance once the work is blocked on
  it), `Deadline`, and `Backoff`/`BackoffPolicy`/`Retry` (Pitwall's restart policy; `retry_forever` for reconnecting
  clients). `CancelToken::with_deadline_on(clock, limit)`; `JobRegistry::register_with_deadline` now measures the limit on
  the registry's clock, so a fake clock runs a job's time limit out without sleeping.
- OS notifications (plan X8): `paddock-health` `notify::os` and `tauri::os`/`tauri::native` (feature `os-notify`), the four
  adapters (Debrief, Spotter, Pitcrew, Dyno) as one. One policy (`OsSettings`: level off/alerts/all, quiet hours across
  midnight with an optional critical bypass, cool-down and burst limits), `screen` and `user_sees` pure, `RateLimiter` per
  cause key on the injected clock, `OsNotifier` over a `Toaster` port (`PluginToaster` over `tauri-plugin-notification`,
  `FakeToaster` for tests), toasts with up to three labelled buttons, and `route` for clicks: open the message, repair in the
  shell, the app's handler (`Setup::on_notice_action`), or `paddock://notifications-action` to the window
  (`NOTIFICATIONS_ACTION_EVENT`, `NotificationsBackend.onAction`, `NotificationsStore.runFromOs`). `Setup::os_notifier`
  installs it, with a quiet-hours digest ("N notifications held during quiet hours" once when they end, rate-limited,
  `Setup::os_digest_every`); `paddock-shell` adds the `pd.notifications` settings page (`Builder::os_notifications`) and the `os-notify`
  feature. The shell demo shows the Notifications settings page and runs the notifier (the real plugin installed, a fake
  toaster in tests); `OS_NOTIFICATIONS_CONTRIBUTIONS`, `NOTIFICATIONS_SECTION_FIXTURE` and `OsActionRunner` are the UI side.
- `paddock-diag` and `@decryp7/paddock-ui/shell/diagnostics` (plan X2, decision D9): Report a problem, the three designs of Debrief,
  Dyno and Pitcrew as one. A diagnostics zip of the app's log (newest part, read from the end), system facts, settings (secrets
  masked) and crash marker, plus the sections an app adds; one `Redactor` (secrets from Pitcrew and Debrief, personal data from Dyno,
  `paddock-log`'s field rules; a log line stays valid JSON); a preview that equals the zip, file by file with sizes; an atomic zip
  that a cancel never leaves partial. Nothing is sent: the Tauri adapter asks where to save in a native dialog and writes the zip as a
  job (`diagnostics_preview`, `diagnostics_save`, `diagnostics_cancel`, the `paddock://diagnostics` outcome). The UI is a decision dialog
  (description, the file list, Save, Stop saving), a Help menu item and the "Logging" settings page. `Builder::diagnostics` in
  `paddock-shell` installs it and registers the `pd.logging` section ("Diagnostics > Logging": level, MB per day, days kept) on the
  `LogHandle` (the level applies at once), and the new `log_from_webview` command (with `provideWebviewLog`) puts the page's errors
  in the engine's log with their window. The shell demo shows it (browser and desktop).
- Shared sccache backend (plan X10): `setup-rust` takes `sccache-redis-endpoint`/`sccache-redis-db` (defaults from `vars.SCCACHE_REDIS_*`); every OS uses the shared Redis database 5 (`sccache-backend: auto|redis|local`); a pinned, checksum-verified sccache is installed when the runner has none; `CARGO_INCREMENTAL=0`, `SCCACHE_IGNORE_SERVER_IO_ERROR=1`; new `sccache-stats` action; used in Paddock CI.
- `paddock-proc` (plan X6): child processes. `command` (no console window on Windows), `clean_env` and `lower_priority`;
  `run_bounded` (timeout, output cap, the whole tree ended, typed `RunError`); `Supervised` children (own process group,
  `terminate` with grace, tree ended on drop, an optional `MemoryCap` with warning, stop and peak, a `Registry` and
  `end_all` for shutdown); `process_memory` / `tree_memory` (PSS from `smaps_rollup` on Linux, thread entries skipped);
  `kill_tree`, `ask`, `end`, `terminate` for single pids; `login_path` and `merge_path`.
- `paddock-download` gaps for 0.3.0: **system proxy** (`ProxyMode::System` is the default: `HTTPS_PROXY`/`HTTP_PROXY`/
  `ALL_PROXY`/`NO_PROXY` in either case, then macOS system configuration (`scutil --proxy`) and Windows Internet Settings or
  WinHTTP; loopback never proxied; `NoProxy` knows domains, `.suffix`, `*` patterns, IPs, CIDR, `<local>` and ports),
  explicit `ProxyMode::Rules`/`ProxyMode::explicit`, authenticated proxies through `ProxyServer::with_credentials` or the
  address (Basic, percent-decoded; the password never appears in `Debug`, `Display` or an error), `HttpTransport::reload_proxy`.
  Also `Request::header` (validated, values hidden), `Request::resumable()`, `Downloader::download_with_cancel`,
  `Downloader::{get_json, get_text, get_bytes}` with `Fetch`, `NotEnoughSpace.path`, `phases::{ALL, *_LABEL, UNPACK,
  INSTALL, SELF_TEST, is_download_phase}`, `Downloaded::sink_panics` and `Reporter::sink_panics` in `paddock-jobs`
  (an `EventSink` panic was dropped silently). The engine stays thread-based and blocking (documented: use `spawn_blocking`
  or the `JobPool`); there is no private async runtime.
- Shared CI, lint and repo baseline (plans X10, X11, X27, X42, X43, X46, X47; `@decryp7/paddock-conformance` 0.2.0):
  - `.gitea/actions/*`: composite actions `plan` and `nightly-mark` (skip a nightly while main is unchanged since a green
    one, skip a tagged main push), `cache-restore` and `cache-save` (restore, then save-always), `setup-rust` (sccache),
    `setup-node`, `strip-signing-keys`, `build-env` (`PADDOCK_BUILD_COMMIT` and `PADDOCK_BUILD_DATE` for the About page, which no
    CI set before), `tauri-bundle`, `macos-verify`, `install-test-browser` (pinned Chrome for Testing), `licences`,
    `conformance`, `publish-release` (notes with the First launch block, `latest.json`, the release) and `host-cleanup`; and the
    reusable workflows `app-release`, `app-e2e` and `app-licences`. Their scripts are in `conformance/ci/`, tested. C03, C04
    and C15 recognise them.
  - `@decryp7/paddock-eslint` (`eslint/`): the flat-config preset with rules 27 to 39 as rules (OnPush written out, zoneless,
    effect justification, signal reads before `await`, request status union, store file, scope and injection count,
    `patchState` only in stores, no `[ngClass]` or `[innerHTML]`, raw colours and fonts in styles) on angular-eslint and
    typescript-eslint; Debrief's `lint-effects` and `lint-styles` are rules now. `lint/clippy.toml` and
    `lint/workspace-lints.toml` are the Rust presets; check C13 keeps an app's copies a superset.
  - Repo baseline: `templates/repo/` (editorconfig, rustfmt, licences, `deny.toml`, `cliff.toml`, `lefthook.yml`,
    `about.toml`, Renovate preset, tsconfig, Cargo profiles), `renovate/app.json` (`local>decryp7/paddock//renovate/app`, the
    Paddock crates and packages in one PR per release), `@decryp7/paddock-tsconfig`, check C28 and
    `paddock-conformance sync [--write]`. `docs/blocks/` holds the shared AGENTS.md sections, suite lessons, releasing and
    First launch text; C23 keeps the marked blocks equal. `new-app.mjs` now writes the repo root from both.
  - `paddock-notices` (X42): `THIRD_PARTY_NOTICES.md` from cargo-about and the npm lock, deterministic, `--check` for CI; the
    licence list is one list shared by `deny.toml`, `about.toml` and the generator.
  - C29 (X46): window weight budgets from `ng build --stats-json`, `paddock-conformance window-weight --record` writes measured
    plus 10%.
  - `tools/` (X47): `bootstrap.sh`, `verify-installed.sh`, `linux-container.sh`, `prune-build-folders.sh` and `.ps1`,
    `host-cleanup.sh`, with the app as a parameter.
  - Shell Demo reads its build commit and date from `PADDOCK_BUILD_COMMIT` and `PADDOCK_BUILD_DATE`.
- `@decryp7/paddock-ui` UI basics (plan X12, X35 to X38 and the shell gaps): `/icons` (the generic `pd:` set, `outlineIcon`,
  `registerPaddockIcons`, `pd-glyph`), `/format` (bytes, durations, relative times, counts, middle ellipsis), `/prefs` (guarded
  localStorage), `/select` (`pd-select`, themed non-native select), `/testing` (`installTestKit`, DOM helpers, fake ECharts),
  `/shell/feel` (native-feel guard, installed by `provideShellPages`), `pd-path-text`, `pd-copy-menu`, `PdClock`, the
  `pd-empty-state` icon, `css/controls.css` and `css/material.css`, `DialogRef.setTitle`, `SettingsPageDef.subgroup`,
  `SettingsStore.setNotice`; every shell and library CSS class is now `pd-` prefixed (breaking for app CSS that targeted them).
  Contact sheet for the drawing review: `ui/docs/review/contact-sheet.png`.
- `paddock-env` (plan X7, decision D3): folders and state files. `AppDirs` (data, config, cache, logs, runtime per OS from an
  injectable environment; `<ID>_HOME` override in debug builds only; portable mode; Windows is Local, the old Roaming folder
  is named for the one-time move) and `VersionedFile<T>` (atomic write with fsync and `.bak`, migration chain, a damaged file
  is kept as `.corrupt-<time>` and defaults or the valid backup load, a newer version is refused and left untouched).
- `paddock-log` (plan X1, decisions D1 and D2): the app and service log the five apps wrote five times. CLEF JSON lines, one
  file per process per day in `AppDirs::logs()` with a daily size budget (then only errors) and old days removed, the level
  changed at run time, `log` and `tracing` in one stream, `ipc_span` and `log_from_webview` for `Window`/`OperationId`/`Command`,
  a `Redactor` that never writes file contents (hooks for the app's rules, `fingerprint`), error de-duplication with
  breadcrumbs, a panic hook with a crash marker for X3, child-process output capture and the `LogSettings` of the
  "Diagnostics > Logging" section. No Tauri dependency: services and sidecars use it as is.
- `paddock-secrets` (plan X5, decision D6): the credential store the five apps copied. A `Secrets` port, a `Secret` that never
  prints and is zeroized, the keyring adapter (`keyring` feature, refused in tests unless `PADDOCK_SECRETS_REAL=1`),
  `MemorySecrets`, an opt-in owner-only file fallback (0600), one naming scheme and `rename_entry` for old entries.
- `@decryp7/paddock-conformance` (`conformance/`, plan X9, not published yet): the `paddock-conformance` CLI with findings
  (text, JSON, Markdown job summary), waivers that expire (`paddock.waivers.toml`), and checks C03 (icons), C04 (macOS
  signing and bundle), C06 (key strip), C07 (version agreement, release gates, tag preflight), C08 (release scripts and
  artifacts), C14 (hermetic test runs, `run --`), C15 (installed Chrome), C16 (hard-coded app version) and C23's first part
  (`commit-lint`: Conventional Commits, no Co-Authored-By or AI attribution). The apps' release scripts are unified under
  `conformance/release/` (`publish`, `latest-json`, `strip-keys`, `macos-verify-bundle.sh`, which captures output before it
  matches); `latest.json` is byte-equal to the apps' copies. CI job `conformance` runs its tests.
- `paddock-startup` lifecycle (plan X3, from Debrief's `lifecycle.rs`): unclean-shutdown detection, safe mode and the autosaved
  UI session. `Lifecycle::begin` writes a running marker (a `paddock-env` `VersionedFile`: pid, start time, safe mode) and
  `end` removes it on a clean exit; the next start calls the run a crash when the marker's process is gone (PID reuse is
  caught by the start time; a still-running predecessor is taken over; a damaged or newer marker counts as a crash) or when
  `paddock-log`'s `CrashMarker` is there (thread and place are told to the UI, the panic message never is). A separate
  instance (`--new-instance`, always safe mode) keeps its state in `instances/<pid>/`, so it never disturbs the main
  instance's marker or session; dead ones are pruned. `Mode`/`Feature` make safe mode one answer every part reads
  (extensions, plugins, last session off). `SessionStore` + `Autosaver` keep each window's `ui_checkpoint` in a versioned
  session file on a background thread (atomic with backup; torn, damaged or newer files start clean with a notice; bounded
  labels, sizes and windows); the previous run's session is kept as the recovered one until the user decides. Commands
  `recovery_status`, `recovery_restore`, `recovery_start_fresh`, `recovery_safe_mode` (main windows), builder option
  `lifecycle(..)`, `tauri::end_run` (the shell calls it at exit), feature `os-probe` for the process table.
- `@decryp7/paddock-ui/shell/startup`: `RecoveryStore`, `PdRecoveryNotice` (the unclean-shutdown notice: Restore / Start in
  safe mode / Start fresh; only what Rust offers; a failed choice stays visible) and `PdSafeModeBadge` (title bar), both placed
  by `PdShellFrame`; `UiCheckpoint.restoreWindows`; the backend's `recovery*` calls with browser mocks
  (`paddock.mock.unclean`, `paddock.mock.safeMode`).
- Paddock Shell Demo (`apps/shell-demo`, plan S18): the shell demo as an installable Tauri app on the `paddock-shell`
  plugin, with a sample engine (a service whose Repair works and one whose Repair fails, jobs with phases and Cancel,
  settings sections, the tray popover), its own neutral icon from the icon pipeline (`icons/shell-demo`), ad-hoc macOS
  signing with the strict verify, and its own release workflow on `shell-demo-v*` tags. In the app the demo's UI uses
  every Tauri backend of the shell (health, notifications, jobs, dialogs as windows); in the browser its stand-ins.
- `node scripts/new-app.mjs <id> "<Name>"`: a new app from the demo, renamed, in the family layout, on the registries.
- The `graphite` accent (`data-accent="graphite"`, `SU_ACCENTS`): the neutral accent of the demo apps, so a demo never
  wears an app's colour; held to the same token tests as Pacenotes and Sighter.
- The jobs status item shows the lead job's phase and value beside its name ("Reading 40%", "Finding files 1,240 so
  far"; rule 11), a ring filled to its share on a known scale, and the jobs glyph when idle (`jobsStatusProgress`).

### Changed
- This repository's own documentation screenshots (the gallery and the shell demo, `ui/docs/screenshots`) are taken by the kit's
  `captureDocScreens` (`ui/e2e/screenshots.spec.ts`, `npm run screenshots`): 1440 x 900 at twice the density, a fake clock at one
  fixed time, UTC and en-GB, both themes, with a `hashes.json`. `captureDocScreens` accepts `folder/name` screens and an `element`
  to photograph. Conformance C24 takes its screenshot folders from `screenshotDirs` in `paddock.conformance.json` (this repository:
  `ui/docs/screenshots`). The images are regenerated and wait for a fresh review (no `REVIEWED.md` rows yet, so C24 reports them).
- `@decryp7/paddock-ui/shell/mcp` (plan X22, ADR 0007): Settings > AI access (MCP). `McpBackend` (Tauri over `mcp_get`, `mcp_save`, `mcp_issue_key`,
  `mcp_revoke_key`, `mcp_audit`, `mcp_audit_clear` and the `paddock://mcp` event; in-memory with the engine's refusals), the per-window `McpStore`,
  `defineMcpSettingsPage`/`defineMcpKeyDialog`/`defineMcpRevokeDialog`, `provideShellMcp`/`provideMcpBackend`. The page `PdMcpPage` (`/shell/mcp/page`): the
  master switch (off by default), a switch per read-only tool, a separate off-by-default "Allow" with a warning per action tool, the clients' keys with
  Revoke, and the shared audit viewer `PdMcpAudit` (the family's `pd-table`: time, client, tool, result, size, duration, redacted arguments; Clear). The key
  is issued in the key dialog's window (`/shell/mcp/dialog`, a modal credential form, `mcp_issue_key` for that window only) and shown once with Copy; it is in
  no store, event, log or URL. Shell demo: the page and both dialogs (`?mcp=calls|error`), Vitest specs and a Chromium spec with axe at 320 px.

### Fixed
- The About, Updates and What's New contents were unstyled: their stylesheet still used the old class names (`.btn`, `.muted`, ...)
  while the templates use the `pd-` ones, so the legal-text buttons failed colour contrast in the light theme (found by the new
  axe check over every dialog window). The shell demo's dialog buttons set white text instead of `--pd-on-accent` and failed
  contrast in the dark theme.

### Changed
- Breaking (rule 40): `paddock_jobs::assert_nonblocking(&pool, handler)` holds the pool instead of measuring a budget
  (`Blocked`, `BLOCKED_AFTER`; `HANDLER_BUDGET_MS` and `SlowHandler` are gone); `HostCaps::back_off(host, wait)` takes a
  duration on the caps' clock; `shell/testing`'s `ManualClock` is now `FakeClock` (ticks fire as often as they fall due).
- Breaking (plan X20): `paddock-jobs`, `paddock-log` and `paddock-health` share one `Clock` (`paddock_jobs::time`). The old
  `ManualClock`s are gone: use `FakeClock` (`new()`, `at_wall(..)`, `at_wall_ms(..)`, `advance(Duration)`/`advance_ms(u64)`).
  `paddock-health`'s epoch reading is `Clock::wall_ms` (was `now_ms`); `paddock-log`'s UTC reading is `paddock_log::now_utc(&clock)`
  (was `Clock::now`); `paddock_health::clock` is removed (the types are at the crate root). `SystemClock` is a unit struct
  everywhere (`SystemClock::new()` is gone).
- Breaking, `paddock-download`: `HttpConfig::proxy` is a `ProxyMode` (was `Option<String>`, and the environment was never read;
  now the system's proxy is used unless `ProxyMode::Direct`); `Get` has a `headers` field and `Transport` implementations
  must send them; `DownloadError::NotEnoughSpace` has a `path` field and its message changed; `Downloaded` has a
  `sink_panics` field. `HttpConfig` is no longer constructible with a proxy string: use `ProxyMode::explicit(..)`.
- The tray popover layout has one 16 px inset for its header, content and footer.
- `pd-waiting-for` (and `pd-service-error` while it waits) draws a stopped service as an offline state: the warning icon,
  "<Service> stopped", one muted line and the status chip's repair; it spins only while a start or repair is under way
  (`waitingKind`). The line says what is missing and what brings it back ("Engine data is unavailable until the demo
  engine restarts.": `subject` input, `offlineLine`), and a stopped service has one severity everywhere, danger
  (`serviceStatus`: chip, panel icon, a tray's pill and banner).
- The chosen segment of `pd-segmented-control` is raised (surface-3), also in dark.
- The narrow jobs status item says "1 job" / "3 jobs" instead of a bare count.
- Sentence case for the shell's About items: "Check for updates…", "What’s new" (and "What’s new in <version>").
- The shell demo's product name is "Paddock Shell Demo"; its Rust side is the app (`apps/shell-demo/src-tauri` writes
  `app-commands.ts`); `paddock-shell`'s `tests/demo.rs` keeps only the plugin's checks over the demo's files.

### Fixed
- `paddock-service` (C21 VM smoke): the first Install of a bundled macOS agent failed on every fresh Mac with "macOS cannot find
  ...'s launch agent". `SMAppService.status` is NotFound until the app registers once; that now reads as "not installed" and
  Install registers (a real failure comes from `register`, with macOS's reason in the message). `parse_job` reads only the job's
  own level of `launchctl print`, so macOS 26's coalition blocks (`state = active`) no longer make a running agent "refused".
- The Linux guest of `tools/macos-vm-smoke.sh` runs for real: lingering gives `tart exec` a `systemd --user` session, the
  update smoke checks the app's own status, and `--then` runs the new desktop smoke (`scripts/shell-demo/smoke-desktop-linux.sh`:
  Xvfb, stalonetray, dunst; the tray icon is embedded, a notification reaches the server when the agent stops, Quit in the tray
  menu exits 0 with nothing left). `scripts/shell-demo/build-linux-arm64.sh` builds N and N+1 in one throw-away container; the
  `service-smoke` workflow runs both guests. The shell demo's Cargo.lock lists `paddock-cli`.
- The service smoke builds N+1 with the agent's version bumped too (it reported the old version for ever), installs to
  /Applications as a user does, and checks the app's own status is "running" after install and after the update.

## 0.2.0 - 2026-10-24 (the first shell release)

The app shell of ADR 0012 (plan S0-S17): `@decryp7/paddock-ui` 0.2.0 with the `shell/*` entry points,
`@decryp7/paddock-e2e` 0.2.0, and the shell crates on the Gitea cargo registry `decryp7` for the first time:
`paddock-shell` 0.2.0 (the Tauri plugin; lockstep with the npm package) and `paddock-commands`, `-dialogs`, `-download`,
`-health`, `-jobs`, `-menu`, `-settings`, `-startup`, `-updater`, `-window` 0.1.0. The date is set by the tag.

### Migration
- From 0.1.0: bump `@decryp7/paddock-ui` to `^0.2.0` and add `@angular/localize/init` to the polyfills (a peer
  dependency now); the root entry's components and tokens are unchanged. No app has adopted the shell yet: adoption is
  new work per app (ui/README.md "Adopting the shell", crates/README.md "Consuming the crates"), Pitwall first.
- Apps take the crates from the registry (`.cargo/config.toml` `[registries.decryp7]`), never from a git tag.

### Added
- Crate `paddock-shell` 0.2.0 (plan S17, ADR 0012 decision D2): the shell as one Tauri plugin. `Builder` manages the
  shell's state (jobs, health and the notification centre, settings with the shell's sections, dialog contracts, the
  start-up watchdog, windows, menu, updater) and its hooks; every shell command is `plugin:paddock-shell|<command>`
  behind one guard with the per-dialog grants; `shell_version`; permission sets `main` (`default`), `popout`, `dialog` and
  `tray` generated from the table and resolved through Tauri's ACL in the tests; `Builder::problems` checks the app's
  table, dialog contracts and `paddock-manifest.json` (menus and keys, dialog commands, health services, settings sections)
  against the plugin.
- `paddock-commands`: composed tables (`command_table! { static SHELL = [A, B]; }`, a command two parts declare does not
  compile) and `tauri::Routes` (each call to the handler of its part, behind one guard).
- `paddock-health`: `notifications_post`, a window's notice to the engine's centre (validated and bounded, keyed by the
  engine as `ui:<kind>:<title>`, app or window scope), so `SHELL_PORTS.notify` reaches every window (rule 34).
- `paddock-settings`: the shell's `pd.updates` section (`shell::updates`); `paddock-updater`: `PreferenceStore`,
  `Updater::apply_preferences`.
- `@decryp7/paddock-ui/shell`: `shellInvoke` (the shell's commands to the plugin, the app's as they are),
  `checkShellVersion` / `provideShellVersionCheck`, `SHELL_PLUGIN`, `SHELL_VERSION`, the generated `SHELL_COMMANDS` of
  the plugin; the manifest's `settingsForms`.
- `shell-demo`: `paddock-manifest.json` written from the main window's contributions and checked by the demo's Rust side
  (`crates/paddock-shell/tests/demo.rs`, which also generates its `app-commands.ts`); the desktop build sends the shell's
  commands to the plugin and checks its version.
- CI: the `paddock-shell` crate step; the publish dry run refuses a `paddock-shell` version other than the npm package's;
  the nightly consumer canary (`.gitea/workflows/canary.yml`, ADR 0012 §8).

### Changed
- `SHELL_PORTS.notify` posts to the engine (`NotificationsStore.post`, async); a window keeps a notice itself
  (`postLocal`) only when the engine cannot take it. `NotificationsBackend.postNotice` is new (Tauri and memory).
- The update preferences live on the `pd.updates` settings section (one writer and source, rule 40):
  `updates_set_preferences` stores through the settings, and `updates.json` no longer holds `autoCheck` or `channel`.
- `paddock_dialogs::BASE_COMMANDS` adds `notifications_post` and `notifications_list` (every window may post a notice and
  read its host's list); `DIALOG_BASE_COMMANDS` and the dialog command check follow.
- Each crate's unguarded handler is `invoke_handler()` (`paddock-startup`, `-updater` and `-window` renamed `handler()`;
  `paddock-dialogs`, `-menu`, `-jobs` and `-settings` gained one; `paddock-dialogs` and `paddock-menu` have their
  `COMMANDS` tables). `paddock-commands` no longer writes `shell-commands.ts`.
- `paddock-health`'s generated TypeScript moved into `shell/notify/generated/`; the mirrored wire types and their drift
  spec are gone (plan §13). The e2e kit's Tauri fake and the IPC recorder record the plugin's commands by plain name.
- `paddock-menu`'s manifest check counts a command once per menu-bar menu only: a context menu may repeat it (lint
  precision, rule 40).

### Fixed
- `paddock-dialogs`' contract-file test named the shell demo's dialogs before S10/S11 added `pd.*` ones.

### Changed
- Accents for Pacenotes (route-map olive: `#8da74e` dark, `#576d07` light, fill `#657c1f`) and Sighter (optical plum:
  `#c488cf`, `#884f92`, fill `#975ea2`), chosen by CIEDE2000 against the status colours and the other accents in normal
  vision and under simulated protanopia, deuteranopia and tritanopia (table and reasons in the design guide §4; they
  replace S15's green and orchid and the earlier Sighter lime proposal). Token tests: both are CIEDE2000 >= 15 from every
  status colour and >= 12 from every other accent; `deltaE2000` joins the shared colour maths. App icon tiles are
  unchanged (the guide lists the closest tiles that keep the family's CVD minimum).
- Appearance has one writer and one source (rule 40, rule 34): `paddock_settings::shell::appearance` holds the whole
  look (theme, contrast, motion, density and the theme pack; `PACK_ID`); `provideShellSettings` provides it as the
  window's `APPEARANCE_SOURCE`, so `provideAppearance` follows the engine's Appearance settings in every window and
  writes every change there (`SettingsAppearanceBackend`: `overview` in a main window and the Settings window,
  `events` in a dialog window whose contract has no settings command, `provideSettingsAppearance`). The old
  `appearanceFollower` / `followAppearance` / `appearanceOf` are gone (`appearanceFromSettings`, `appearanceToSettings`
  replace the value mapping); the Settings window never writes the look itself. An e2e check allows only the appearance
  store (and the pre-paint copy) to put the look on `<html>`, and a View-menu change and a Settings change in another
  window never revert each other. The shell demo's in-memory settings engine is shared by the origin's windows and kept
  in localStorage, as the Rust engine is.
- The in-app menu bar (Windows, Linux, the browser) has no app menu: the title bar already names the app, so its entries
  (Settings…, About, Quit) are at the end of File (`foldAppMenu`); the macOS menu bar keeps the app menu.
- The "no UI timeout" lint (`uiTimeoutProblems`) flags only timers that give up on work: `Promise.race` against a
  timer, `AbortSignal.timeout`, `...timeout` helpers, and a `setTimeout`/`setInterval` whose callback rejects, aborts,
  cancels, fails or throws; debounce, retry and tick timers are allowed (plan §12). The dialog shell's close check and
  refit are debounced again (30 and 60 ms), `retryUntilAnswered` schedules each attempt with `setTimeout`, and the UI
  checkpoint is a plain `setTimeout` debounce. The dialog shell's start and debounces are pending tasks, so the
  boot-every-dialog harness waits on `whenStable` (its `maxRounds` is now `maxTurns`, only for a window that never
  settles).
- `buildManifest` states a dialog's `minSize` as the contract file does (`dialogMinSize`: the kind's floor, a side left
  out filled from `DIALOG_MIN`); `DIALOG_MIN` and `VIEWER_MIN` now live in the shell core.
- The Playwright config takes its ports through `e2ePort` (CI sets `PW_PORT` and `SHELL_DEMO_PORT`).
- Pages frame, review round 3: status items sit at equal distances (4 px gap, 4 px item padding; the service chip
  keeps 5 px of margin for its visible edge) and the chip looks pressed while its details are open. `shell-demo`: the
  status item says the table's exceptions ("1 offline · 1 updating", the full count in its name and tooltip), and the
  Runners badge counts the same offline runner ("1 runner offline").
- Pages frame after its re-review (`ui/docs/screenshots/shell-demo/REVIEW-2.md`): a running job no longer blinks out
  of a narrowing status bar for a frame (an item not yet measured in its compact form counts as no width; every item is
  re-measured when the bar changes form; regression tests in the unit specs and in Chromium). The service chip's
  compact form keeps a subject ("Index stopped"); its Repair button is named for the action and the service
  (`repairButtonLabel`: "Restart demo engine", "Reset search index"). The jobs status item names the lead job ("1
  running: Update runner") with the phase or "still working" in its tooltip (`jobsStatusDetail`); its spinner is a quarter
  arc on a faint ring. `definePage({ badgeLabel })` says what a badge counts (tooltip and accessible name). The drawer
  starts below the title bar's hairline and casts its shadow to the right only; status-bar focus rings are inset; the
  job's warning icon sits on the first line. `shell-demo`: consistent runner data (build-mac-2 "Updating"), the harness
  pages (Dialogs, Keyboard) only in developer mode (`sd.developer` off for the reference screenshots), new focus shots
  of a selected and an unselected page link.
- Pages frame after its design review (`ui/docs/screenshots/shell-demo/REVIEW.md`): the status bar shrinks its items to
  their compact form first (`STATUS_COMPACT`: the service chip says only the state, jobs only the count) and hides only
  unpinned items behind a counted "More status (n)" button (24 px, text-muted); `defineStatusItem({ pinned })` keeps
  the service chip and the bell; one selection style in every sidebar mode (accent tint, accent icon, 600, 2 px bar);
  the rail badge sits off the icon with a ring; the sidebar over the page is modal (scrim over the page and the status
  bar, both inert); a stable toggle glyph and a truncating app name; a 40 px title bar (design guide §2) with 78 px for
  the window buttons in the macOS app, whose menus are native only; pages lay out by `@container pd-page` (16 px gutter
  when narrow). The service chip is a borderless danger tint at 12/500; the unread count is neutral (danger only for
  an unread error); the running jobs item shows a neutral spinner. `pd-job`: the phase is muted, a stalled step says so
  with an icon in warning, the fill is the accent on surface-2 (3:1), an unknown total without motion is a striped track
  and counts its elapsed time (`formatElapsed`, `elapsedMs` from `pd-jobs-list`). `shell-demo` shows a Runners page with
  sample fleet data, page-scoped state and a "3 of 4 runners online" status item; screenshots re-shot with health
  popover, keyboard focus and macOS frames.

### Added
- Updates, About and What's New (plan S11, ADR 0012; from Debrief's `updater/`, `legal.rs` and What's New): crate
  `paddock-updater` 0.1.0. `Updater` is the update phase machine (unavailable, idle, checking, up to date, available,
  downloading, ready, installing, failed) with typed errors and a next step for each; a check fetches the channel's
  `latest.json` through `paddock-download`'s transport (bounded, validated, the package chosen by Tauri's target keys)
  and a download runs through `paddock-download` (size-pinned, resumable, free space checked) followed by a streamed
  minisign check against the key built into the app that also requires the signature to name the announced version; a
  refused signature deletes the file. Both are job bodies (`update-check`, `update-download`, phase `signature`), so the
  commands return at once and Cancel works in every phase; nothing has a UI timeout. A build without a key is
  "Updates are not available in this build". Installing happens at exit (`install_at_exit`) through an `Installer`
  (`tauri::PluginInstaller` over `tauri-plugin-updater`, feature `install`, without its `zip` feature) after
  `ServiceHooks::before_install`; `ServiceHooks::on_version_change` runs once per version change at start-up and again
  after a failure (rule 24). Preferences (automatic check, release channel), the last check and a failed install live in
  a versioned `updates.json`. `About` serves the running version, build facts and legal texts on request, and What's New
  the running version's notes only (`notes`: never another release's). Tauri adapter: `UpdatesBuilder`, `install`,
  `on_exit`, `COMMANDS` (`updates_*`, `about_*`), the `paddock://updates` event, generated `shell/about/generated/`.
- `@decryp7/paddock-ui/shell/about` (plan S11): `AboutBackend` and `UpdatesBackend` (Tauri, and in memory with a fake
  update server), the per-window `UpdatesStore` (events win over a crossed reply; the main window announces a found
  update once), the About and What's New viewers and the Updates tool (`defineAboutDialogs`), the Help menu's commands
  (`aboutContributions`) and `provideShellAbout` (the main window asks once, after ready, whether to open What's New).
  `shell-demo` wires them with `?updates=release|bad-signature|offline|none|unavailable`; Chromium e2e in
  `e2e/shell-demo-about.spec.ts`, including the Tauri backends against a fake engine.
- `paddock-download`: a free-disk pre-check (plan §13): a pinned size is checked before connecting and an announced
  size before writing, against `Config::disk_reserve` (64 MiB by default); `DownloadError::NotEnoughSpace` says "needs
  N, M is free". `Downloader::with_free_space` and `Downloader::transport`, `human_bytes`.
- Theme and i18n in the app shell (plan S15, ADR 0012 §5-6, decision D6). Tokens: accents for Pacenotes and Sighter (values
  below), a complete high
  contrast mode (opaque hairlines and scrim, outlined popovers, subtle text as muted; `data-contrast="more|off"`) and
  reduced motion (`data-motion="reduce|full"`, durations at most 100 ms, `--pd-motion-scale`); `applyPaddockAppearance`
  takes `contrast` and `motion`. Token tests for seven accents in both schemes and both contrast modes, high contrast
  and reduced motion (289 tests); the colour maths moved to the shell and is shared with `themeProblems`.
  `@decryp7/paddock-ui/shell`: theme packs as the `themes` contribution kind (`defineTheme`, `provideThemes`,
  `themeProblems`), the window's appearance (`provideAppearance`, `AppearanceStore` with the choice resolved against
  the OS, `applyStoredAppearance` before the first paint) synced across windows by `BrowserAppearanceBackend`
  (BroadcastChannel) or `IpcAppearanceBackend` (`paddock://appearance`), and `msg()` texts read through the loaded
  translations (`localizedText`). `@decryp7/paddock-ui/shell/i18n`: `initI18n` (runtime-loaded translation chunks, a
  broken file falls back to English), `LanguageStore`, locale, plural and number helpers. Every user-visible string of
  the root components, the frame parts and of `shell/jobs`, `shell/notify`, `shell/dialogs`, `shell/startup`, `shell/menu`, `shell/pages` and the Settings window's own words is a
  `$localize` message with a `@@pd.` id (201 in `i18n/messages.pd.xlf`, shipped with its pseudo-locale); the service
  chip names a service by its contributed `defineHealthService` label. Bin `paddock-i18n` (`catalog`: `$localize`
  extraction plus `msg()` and `$localize` with `@@id`s scanned from the sources, or a manifest, into a sorted XLIFF
  catalog; `merge`: the shell's and the app's translations into the app's loader file, the pseudo-locale generated;
  `--check` for CI) and `npm run i18n` /
  `i18n:check` (CI). `shell-demo`: View > Appearance (theme, a sample pack, high contrast, reduced motion,
  pseudo-locale), Chromium e2e for switching across windows and a pseudo-locale run that finds no unmarked English in
  any shell part, and review screenshots in `ui/docs/screenshots/shell-demo/`. With Settings (plan S10) the look has
  one owner: `SettingsAppearanceBackend` / `settingsAppearanceBackend({ local, gate })` in `/shell/settings` keeps theme
  and density in the engine's Appearance section (contrast, motion and the pack in the window), and the demo passes
  `appearance: false` to `provideShellSettings`.
- Test kit (plan S16, ADR 0012 §7). `@decryp7/paddock-e2e` (no longer a scaffold): `test` and `expect` with the
  fixtures `app` (page objects for the frame, sidebar, status bar, notifications, jobs, menus, dialogs and Settings) and
  `pageErrors`, and a worker check that refuses the installed Chrome or Edge (`assertChromeForTesting` for the config,
  `PADDOCK_E2E_CHROME` for a pinned binary, rule 7); `e2ePort` (required on CI); `axeViolations` and `THEMES`; layout
  scenarios (`LAYOUT_WIDTHS`, `expectNoHorizontalScroll`); `installTauriFake` (replies by command, held until
  released, recorded calls, events, a played Mac); `captureStable` screenshots of a settled frame; `readVersion` (the app version from its single source, rule 6); the retried-test
  reporter (`@decryp7/paddock-e2e/retried-reporter`); `dialogContracts`. `shell-demo`'s e2e uses only the kit.
  `shell/testing`: `provideShellTesting` (zoneless, shell core, `RecordingShellPorts`, `ManualIdle`, contributions,
  context, `windowReady` set), `ManualClock`, `settle` and `render` on `whenStable` (rule 38), `lazyExportProblems`;
  the static source checks (lazy registration files, lazy exports of every entry point, no UI timeout, the splash) run
  in `reference-sources.spec.ts` instead of the e2e, with S15's one-writer-of-the-look and catalog coverage checks.
- `shell/settings/window`: the Settings window, its section form and field control and `settingsWindowProviders`, split
  from `shell/settings` so a main window loads none of it (and no `@angular/forms`); a settings page without `load` is
  its Rust section in the window's generic form. The status items' components are exported as types only (their words
  from pure files), so they stay chunks of their own. `shell-demo` loads 559.5 kB of JavaScript before first paint
  in its main window instead of 676.2 kB, and 448.8 kB instead of 561.4 kB in a dialog window.
- `windowReady` (`shell/startup`): set once the window's ready reply was handled; `NATIVE_MENU_GATE` defaults to it
  (with the app context), so `shell/pages` no longer wraps `AFTER_READY` and `PAGES_WINDOW_READY` is gone.
- `DialogService.open(def, { inputs })` types the inputs from the content component's `input()` signals
  (`DialogInputsOf`); `defineDialog` keeps the component type of its `load`.
- `paddock-health`: `NoticesSnapshot.revision` (also on every `NoticesEvent`), raised by every change of any list.
- Settings (plan S10, rule 21, ADR 0012; ported from Debrief's settings schema, `config_store.rs` and `settings.rs`):
  crate `paddock-settings` 0.1.0 with the section schema (nine field kinds, schema check at registration), validation
  in Rust (`validate`, `sanitize`, `ValidValues::decode`), the versioned `settings.json` (missing, damaged, newer or
  unreadable: defaults and one `LoadProblem`; damaged and newer files kept aside; atomic writes; sections nobody
  registers kept), the `Settings` service (`register`, `set` laying changes over the values, `reset` of a section or a
  field, contained `apply`, `restart_pending`, one change event per real change), the shell's Appearance section, and
  the Tauri adapter (`manage`, `paddock://settings` to every window, one notification for a start-up problem,
  `settings_overview` / `settings_set` / `settings_reset` on the blocking pool, `route`, dialog grants) with generated
  wire types, command names and Rust-written fixtures. `@decryp7/paddock-ui/shell/settings`: `SettingsBackend` (Tauri,
  memory), `SettingsStore`, `SettingsDrafts` (Signal Forms), `pd-setting-field` (a `FormValueControl` per field kind),
  `pd-settings-section` and `PdSettingsSectionPage`, the Settings window `pd-settings-window` (modeless tool dialog:
  pages by group with lazy page components and their own providers, search across every setting, restart bar,
  start-up problem, unsaved edits marked and asked about before closing, keyboard navigation), `followAppearance`,
  `settingsWindowProviders`, `provideShellSettings` (`OPEN_SETTINGS`) and `SETTINGS_CONTRIBUTIONS` (Settings…, Mod+,).
  `@angular/forms` (^22) is an optional peer dependency. `shell-demo` has the Settings window over the fixtures, with
  Chromium e2e (every field kind, refusal and unsaved edits, search and keys, a damaged file, axe in both themes, 320 px).
- Crate `paddock-window` 0.1.0 (plan S12, ADR 0012): top-level windows in the shell's label scheme (`main`, `w-<n>`;
  open, list, reveal, titles, the close setting with quit / keep running in the tray / ask, hide or destroy), remembered
  bounds restored on the right monitor (versioned file; scaled, shrunk and moved inside the work area; cascade from the
  parent), single instance with deep links of the app's schemes and the open plan (`second_instance`, macOS `Opened` and
  `Reopen`), the bounded quit (teardown steps on their own threads, the exit watchdog ending a stalled exit, once), native
  feel for windows and dialogs, the tray (menu model, redraw on change, the shell's items, `NativeTray` behind `tray`)
  and the tray popover window (frameless, transparent, OS material, anchored to the icon, fitted height, closed on blur
  and Escape with a fade); `COMMANDS` and generated `shell/generated/window.ts` and `window-commands.ts`.
- Window class `TRAY` in `paddock-commands` (plan S12): tray popovers are labelled `tray` and `tray-<item>`, are not
  part of `WINDOW`, and call only commands that name the class; `paddock-startup`'s default watch leaves them out.
- Downloads (plan S8, ADR 0008 §5 and 0012; ported from Debrief's model downloader): crate `paddock-download` 0.1.0.
  `Downloader::download(ctx, req)` runs inside a `paddock-jobs` job with the phases `connect`, `resume` (only when
  resuming), `download` and `verify`, each on its own scale and never backwards, and Cancel noticed within 250 ms in
  every phase. Hosts that serve byte ranges are downloaded over several connections (default 4) with positioned writes,
  splitting of slow ranges and one in-order SHA-256 (`paddock_jobs::HashingWriter`) fed while writing; ranges ahead of
  it wait in a bounded buffer, so the file is never read back (rule 15). Hosts without ranges are streamed, and a
  dropped connection restarts and skips what was written. Per-host connection caps across downloads (`HostCaps`, default
  4), 429/503 with `Retry-After` (seconds or date) lowering the connections and holding the host, exponential back-off,
  stall detection, resume from the hashed prefix (`<name>.part.json`, matched by size, pinned checksum and strong ETag or
  Last-Modified, `If-Range` on every range), pinned checksum and size, size limits before and while writing, and an
  atomic rename after a sync. Typed `DownloadError` with `keeps_partial()`. The network is the `Transport` port;
  `HttpTransport` (feature `http`, default: ureq, rustls, the OS certificate store) and a `tauri` adapter (`manage`,
  `downloader`). Tests against an in-process HTTP server (no-range host, 429, truncated segments, digest mismatch, a
  file that changes, resume, host caps, cancel in every phase) and a scripted transport; a benchmark against one stream.
- Pages frame (plan S14, ADR 0012): `@decryp7/paddock-ui/shell/pages` composes a manager app's whole main window from its
  contributions with `provideShellPages({ appName, notify, jobs, startup, nativeMenu, dialogs, routes, paths, sidebar,
  icon })` and `<pd-shell-frame />`: routes for the contributed pages (hash URLs by default; each page lazy with its own
  providers through `loadPart`, `when` guarded, the first page for the empty path and anything unknown, "Page – App"
  window titles), the sidebar (`pd-pages-sidebar`: top and bottom pages, neutral badges, arrow keys) expanded, an icon rail
  or over the page with a scrim as `planLayout` leaves room (`sidebarFit`; the user's collapse kept under
  `paddock.pages.sidebar`), `ShellPages` (`showPage` port, a page that stops being offered gives way), the menu bar and
  keys (F6/Shift+F6 regions reserved), notifications, jobs, dialogs and the start-up contract with the native menu built
  after ready. The root shell entry gains the frame parts shared with the workbench: `pd-title-bar`, `pd-status-bar`
  (contributed status items by side and priority, the lowest hidden when narrow with "Show all status items",
  `planStatusBar`), `pd-part-outlet` (lazy part with skeleton or error and Try again), `pd-icon` with the `SHELL_ICON`
  port and the shell's `pd:` icons, and F6 region helpers. `planLayout` (ADR 0011) moves from Debrief to the root entry
  with its spec. `@angular/router` (^22) is an optional peer dependency. `shell-demo` is now a full pages app (Overview,
  Dialogs, Keyboard, Activity with page providers and a badge, a conditional Lab, About; a status item of its own; its
  own icon component) with Chromium e2e for navigation, lazy pages, conditions, status bar parts, every width from 320 px,
  F6 regions and axe in both themes, and screenshots in `ui/docs/screenshots/shell-demo/`.
- Menus and keys (plan S13, ADR 0012; ported from Debrief ADR 0008 and `menu.rs`): crate `paddock-menu` 0.1.0 validates the
  UI's menu model (`parse`: limits on menus, entries, depth, ids, labels; key bindings to native accelerators), builds the
  macOS menu bar with the standard items (`native_spec`: app menu with Services and Hide and `pd.app.quit` last, Edit
  with Undo..Select All, Window with Minimize and Zoom; `outline` snapshot), diffs it (`Unchanged`, states in place,
  `Rebuild`), routes clicks to the focused top-level window (`Focus`, `route`), and checks the manifest's menus and keys
  (`manifest::check`: every item routes, every key has an accelerator, a command in one menu-bar menu only). Tauri
  adapter: `install`, `menu_set` (async; answers `MenuApplied`), `on_window_event`, `menu_chosen` on `paddock://menu`,
  `NativeMenu::builds` (a start builds twice, the same model again builds nothing); generated
  `shell/menu/generated/menu.ts`. `@decryp7/paddock-ui/shell/menu`: `defineSubmenu` / `provideSubmenus` (the `submenus`
  kind with its lint: missing parent, cycle, depth, a command in two menus), the pure menu model (`buildMenus`,
  `buildMenu` for context menus), `AppMenu`, `pd-menu-bar` and `pd-context-menu` on the CDK menu, `Keymap` (effective
  bindings with user overrides persisted under `paddock.keybindings`, followed across windows, conflicts reported,
  `bind`/`reset`, dispatch by `data-pd-key-scope` scope with the text-field rules) with `provideKeyboardShortcuts`, the
  key helpers (`matchesKey`, `formatKey`, `ariaKeyShortcuts`, `recordKey`), and `NativeMenuBridge` (first build once the
  app is ready, changes coalesced to the next idle moment, again on focus, shortcut echo ignored) with
  `tauriNativeMenuPort` and `provideNativeMenu`. `@angular/cdk` (^22) is an optional peer dependency. `shell-demo` has
  the menu bar, a submenu, a toggle, a context menu and a shortcuts editor, with Chromium e2e.
- Notifications and service health in the app shell (plan S4, ADR 0010 and 0012; the port of Debrief ADR 0055):
  `@decryp7/paddock-ui/shell/store` publishes the shared `withRequestStatus` SignalStore feature (rule 30: one
  `idle | loading | loaded | { error }` union, `setLoading`/`setLoaded`/`setError`, `errorMessage`); `shell/jobs` uses it
  instead of its local copy. `@decryp7/paddock-ui/shell/notify`: the `ServiceHealthBackend` and `NotificationsBackend`
  ports (Tauri over the app's IPC, `MemoryServiceHealth` and `MemoryNotificationCentre`), edge parsers of every payload,
  `ServiceHealthStore` (newest revision wins, nothing healthy until the first snapshot), `NotificationsStore` (the
  engine's centre plus the UI's own notices from `SHELL_PORTS.notify`, merged by cause with counts), the one
  `pd-notification-host` (one toast per cause with its count, details folded, host-owned time held on hover and focus,
  never a `health:` cause), the centre panel and its status item, the service chip `pd-service-status` with Repair
  served by the shell (rule 19) and Try again when the state is unknown, `pd-waiting-for` and `pd-service-error`,
  notice action handlers, `provideShellNotify`, `notifyPort` and `NOTIFY_CONTRIBUTIONS`. The mirrored wire types are
  checked against the generated `shell/generated/health*.ts` by a type-level drift spec. `shell-demo` replaces its notice
  list with the host and adds a demo engine whose Repair works and a search index whose Repair fails, with Chromium e2e
  (three identical failures are one chip and one notification with count 3 and no toast, the waiting panel loads again
  by itself after Repair, dedupe of notices, "Show in Notifications", axe in both themes).
- `@decryp7/paddock-ui/shell/dialogs` (plan S6, ADR 0009; ported from Debrief ADR 0054's UI): the kind policy (sizes,
  fit and grow-only, Escape/Cmd+W/Enter, a visible Close/Cancel in every state), `DialogService` (typed by the
  definition, one window per id or per input, `ModalGate`), `WindowDialogBackend` over the `paddock-dialogs` commands and
  events (remembered size and offset, falls back to the page), `InPageDialogBackend` and `pd-dialog-host` (backdrop,
  focus trap and restore, scrim while a modal window is open), `DialogShell` and `dialogWindowConfig` (each dialog window
  its own small bootstrap with only its dialog's providers), `tauriDialogIo` over a passed-in Tauri bridge,
  `browserDialogIo` (dialog routes opened by URL for e2e), `DeniedCommands`, and the contract file writer
  (`dialogContractFile`, read by `Contracts::parse`).
- `@decryp7/paddock-ui/shell/testing` (plan S6): the boot-every-dialog harness (`bootDialog`, `assertDialogBoots`,
  `bootEveryDialog`: missing provider, failed or empty body, commands the contract does not declare, Close/Escape per
  kind, fit per kind), `dialogTableProblems` against the generated command table, `FakeDialogIo`, `recordIpc`.
- Package bin `paddock-check-dialog-commands` (plan S6): the static call-graph check that every dialog declares exactly
  the commands it can reach, configured per app (`paddock-dialog-commands.json`: registry, table, base set, host-only
  services, boundaries, reviewed exceptions); `typescript` is an optional peer dependency for it.
- `shell-demo`: one dialog per kind (plus a modal form and a required choice), its `dialog-contracts.json`, dialog windows
  booted from `#/dialog`, and a Chromium e2e over the contract file.

### Changed
- `@angular/localize` (^22) is a peer dependency of `@decryp7/paddock-ui`: apps add `@angular/localize/init` to their
  polyfills (the root components' texts are `$localize` messages now). The gallery and the shell demo do.
- `paddock-dialogs`: dialog ids may contain `.`, so the shell's namespaced contribution ids (`sd.about`) are valid
  contract keys; a test parses the shell demo's generated contract file.
- Crate `paddock-dialogs` 0.1.0 (plan S5, ADRs 0009 and 0012): dialog contracts (`Contracts::parse`, `allows`,
  `problems` against the command table, kind size policy), `Grant` for the `paddock-commands` guard, pure placement on
  the parent's monitor (mixed DPI, negative coordinates, remembered offset, never the primary display as default),
  `Dialogs` bookkeeping with close-request and required-choice rules, and the Tauri adapter (window creation by kind
  with title-bar buttons disabled, modality, close requests forwarded, `page_unresponsive`, fit-height grow rules, the
  four `dialog_*` commands); generated `shell/generated/dialogs.ts`.
- Crate `paddock-health` 0.1.0 (plan S3, ADR 0010 and 0012): the service-health model (closed `ServiceState`, `Cause`
  with hint, detail, code and memory-cap advice, `RepairAction`, `Snapshot`), `Health` (app-registered `ServiceSpec`s,
  one announcement per real change, repairs as shell closures on a background thread), the cause-key notification
  centre (merge with counts, caps, read state, resolve, app file with debounced atomic writes, project records,
  OS-notification click-through) and the Tauri adapter (`paddock://service-health`, `paddock://notifications`,
  `health_snapshot`, `health_repair`, `notifications_*` with their `COMMANDS` table); generated TypeScript
  `shell/generated/health.ts` and `shell/generated/health-commands.ts`. Ported from Debrief ADR 0055.
- Jobs in the app shell (plan S9, ADR 0008 and 0012): `paddock-jobs`' `tauri` feature is the adapter (`paddock_jobs::tauri`):
  the `Emit` sink on `paddock://jobs`, the managed `Jobs` state and `manage`, the `COMMANDS` table (`jobs_snapshot`,
  `job_cancel`, async, returning at once) with its guarded `handler` / `handler_with_grants` and `route` in front of the
  app's handler, and generated `shell/jobs/generated/jobs-commands.ts` plus `jobs-fixtures.ts` (Rust round trip).
  `@decryp7/paddock-ui/shell/jobs`: the `JobsBackend` port (`TauriJobsBackend` over the app's IPC, `MemoryJobsBackend`),
  `parseJobSnapshot`, the per-window `JobsStore` (highest `seq` per job, request status union, "Still working" without a
  timeout, notices when a job ends), `pd-jobs-list`, `pd-jobs-status`, `JobFollow`, `provideShellJobs`,
  `JOBS_CONTRIBUTIONS` and the `uiTimeoutProblems` grep check. `shell-demo` runs a sample job with phases, a step that
  cannot be cancelled and a quiet job, with Chromium e2e (phases, Cancel from the list, "Still working" for ten minutes,
  axe, no UI timeout anywhere).
- Crate `paddock-commands` 0.1.0 (plan S1, ADR 0012): `command_table!` (kind, window classes, request limit, validated at
  compile time, optional invoke-handler macro), the shell's window label scheme, the pure `check` with the
  `DialogGrant` hook for per-dialog contracts, the Tauri `Guard` (refuses and logs before arguments are parsed),
  `Table::contract_problems`, the async-only check and generated-file check for tests, and generated TypeScript:
  `shell/generated/commands.ts` (wire types) and `shell/generated/shell-commands.ts` (command names).
- Crate `paddock-startup` 0.1.0 (plan S7 and §11, ADR 0012; ported from Debrief ADR 0058): the pure `Watchdog` (start-up
  deadline, reload once then ask, Keep Waiting, the pause rule for a stopped app process, terminated content processes
  with a reload budget, boot-error cap) plus the liveness heartbeat after ready (`paddock://ping` / `window_pong`; hidden
  windows are not pinged; N misses mark a window unresponsive, offered Reload / Keep Waiting; a page that answers again
  recovers), `Checkpoints` and `ready_reply`, `clean_error`, the native question's texts, `Config` with checked timings
  and the `COMMANDS` table (`window_ready`, `window_boot_error`, `ui_checkpoint`, `window_pong`). Feature `tauri`:
  `Startup::builder()` (Safe Mode restart, unresponsive hook for `paddock-dialogs`, ready hook, watch filter, asker),
  `install`, `on_page_load`, `web_content_terminated`, the ticker thread and the commands; feature `dialog`: `NativeAsker`
  over `tauri-plugin-dialog`. Generated TypeScript in `shell/startup/generated/`.
- `@decryp7/paddock-ui/shell/startup` (plan S7): `provideStartupContract` (ready after the first render, then answers
  liveness pings), `retryUntilAnswered`, boot error forwarding, `StartupBackend` with `TauriStartupBackend` (over an
  app-given `StartupIpc`, no `@tauri-apps/api` dependency) and `MockStartupBackend`, `WindowRecovery` with `UiCheckpoint`
  (`provideUiCheckpoint`) and the recovery notice through `SHELL_PORTS.notify`, and `splashProblems` for an app's
  `index.html`. The shell demo wires it (note kept across a recovery reload) with Chromium e2e for the splash, withheld
  IPC, recovery and a page that stops answering after ready.
- App shell contributions core (plan S2, ADR 0012 §2, lazy by construction per plan §9) in `@decryp7/paddock-ui/shell`:
  `defineCommand`, `defineKeybinding`, `defineMenuItem`, `definePage`, `defineStatusItem`, `defineSettingsPage`,
  `defineDialog`, `defineHealthService`, `defineNotificationKind` (frozen static data plus loaders; texts are `msg(id, text)`
  so message ids survive to run time), `provideContributions<T>`, `ContributionRegistry` with kinds the workbench extends
  (`defineContributionKind`, `provideContributionKinds`), `ShellContext<T>` with the app part loaded on first use or when
  idle (`provideShellContext`), `CommandService` (defensive `when`/`enabled`, failures become notices), `loadPart`
  (component plus its own providers), key binding parsing and accelerators, `IpcCommandName` (the app's generated `AppCommand`
  via `ShellTypes.appCommand`, plus the re-exported `ShellCommand` of plan S1) typing dialog contracts, and the `paddock-manifest.json` writer, parser and drift check.
- `@decryp7/paddock-ui/shell/testing`: `assertContributionsValid` (duplicate ids, key conflicts per scope, menu items and
  keys naming missing commands, missing icons and message ids, dialogs without a kind or with a forbidden modality,
  `min > pref`, unknown kinds) and `checkRegistrationSource` / `assertRegistrationsLazy` (a `*.contributions.ts` file
  imports no store, service, backend, command class or component).
- `shell-demo` registers one contribution of every kind, runs commands against a lazily loaded app context and checks
  both lints.
- App shell scaffold (plan S0 of `docs/plans/workbench.md`, ADR 0012): secondary entry points `@decryp7/paddock-ui/shell`,
  `/shell/{startup,notify,dialogs,jobs,settings,about,menu,pages,i18n,store,testing}`, `/workbench` and
  `/workbench/{dock,panels,palette,explorer,assistant,testing}` (empty until their work packages land); the
  `@decryp7/paddock-e2e` package skeleton; the `shell-demo` reference app with its Playwright checks (axe both themes,
  320 px).
- Crates `paddock-commands`, `-dialogs`, `-download`, `-health`, `-menu`, `-settings`, `-startup`, `-updater`, `-window`
  (scaffolds: pure core plus a `tauri` feature, held back from publishing until filled); `paddock-jobs` gains its `tauri`
  feature with the adapter placeholder.
- CI: every crate is linted and tested with all features on Linux, Windows and macOS; the library entry points, the e2e
  package and the shell demo are built; the publish dry run runs on every push.
- `.gitea/workflows/publish.yml` and `scripts/publish.mjs`: on a `v*` tag only, the crates go to the Gitea cargo registry
  `decryp7` (dependency order, scaffolds and existing versions skipped) and the npm packages to the Gitea npm registry,
  then the release is created; without `--publish` the script is the local dry run (decision D3).
- ADR 0012 "Paddock app shell" and ADR 0013 "Paddock workbench" (proposed), with the plan in `docs/plans/workbench.md`.
- ADR 0008 "Long operations: phases, progress, cancel and parallel work".
- Crate `paddock-jobs` 0.1.0: job/phase/progress wire model, throttled `Reporter`, `CancelToken` with deadline, `JobRegistry`/`JobContext`,
  `HashingWriter`/`copy_hashed`, `par_walk`, `par_map_ordered`, `pipeline_ordered`, `JobPool` (spawn, `offload`) and `assert_nonblocking`.
- `pd-job` (`SuJob`) and the pure `jobView`, `formatCount`, `formatBytes`, `formatEta` helpers in `@decryp7/paddock-ui`; gallery section.
- CI job for the Rust crates (fmt, clippy, test, coverage, deny).

### Changed
- `paddock_jobs::EVENT_NAME` is `paddock://jobs` (was `paddock-job`), the shell's event scheme (ADR 0012 §3).
- `@decryp7/paddock-ui` has `@ngrx/signals` ^22 as an optional peer dependency (the shell's stores).
- Publishing moved from the `release` job of `ci.yml` (and `ui/scripts/release.mjs`) to `publish.yml` and
  `scripts/publish.mjs`; `npm run release` in `ui/` is still the dry run.
- `crates/deny.toml` checks the crates with all features (the Tauri adapters) and allows file-level MPL-2.0 (Tauri's tree),
  as Debrief does.
- `@decryp7/paddock-ui` is published to the Gitea npm registry by the tag workflow (`.npmrc` with the `@decryp7` registry and
  `"@decryp7/paddock-ui": "^0.1.0"`) instead of a release-asset tarball; releases carry notes only.

### Fixed
- Notifications: a notice posted while a window's first `notifications_list` was in flight vanished from the centre
  (the toast showed, the older list overwrote it); the store keeps the newest revision, like the jobs and health
  stores. The shell demo's ordering workaround is gone.

## 0.1.0 - 2026-10-22

### Added
- `@decryp7/paddock-ui`: tokens (neutral roles, status, five accents, 8-colour CVD-checked chart palette, diverging and sequential
  scales, spacing, radii, type scale with tabular numerals, elevation, motion, three densities, dark and light, high contrast),
  base styles with native feel (Debrief ADR 0028), focus rings, thin scrollbars, splash and tray-page helpers.
- Components: `pd-card`, `pd-status-pill`, `pd-metric`, `pd-sparkline`, `pd-empty-state`, `pd-error-state`, `pd-skeleton`,
  `pd-segmented-control`, `pd-tray-popover`; `applyPaddockAppearance`.
- ECharts theme from tokens (`readPaddockTokens`, `createEchartsTheme`, `registerPaddockTheme`, `areaGradient`, `eventLaneFragment`,
  `sequentialRamp`).
- Token test: WCAG contrast of every pair and colour-vision separation of the chart palette (131 tests).
- Gallery app with Playwright screenshots (every component, both themes, five accents), axe, keyboard and CSP checks.
- `crates/` Cargo workspace root (no members), `docs/` design guide and lessons, CI workflow, release script.

### Changed (design guide values that failed the token test)
- text-subtle, text-muted (light), success (light), chart-neutral-bar, Pitwall fill and the whole chart palette; added
  `border-control` and `danger-fill`. See `ui/README.md`.
