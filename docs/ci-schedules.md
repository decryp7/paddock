# Scheduled CI runs

Scheduled workflows run at night, local time UTC+8 (cron is UTC), staggered so they do not overlap on the Linux
runner. The fuzz and mutation matrices set no `strategy.max-parallel` (user decision 652: no limit on how many shards run at once); the
runner's own capacity is the only number of jobs, and the stagger keeps the windows apart (trigger of the old cap: Debrief's fuzz run at 10:23
local held every slot of the then three for about 30 minutes).

**The nightly gives way to nobody (decided by the user, 2 January 2027, roadmap 2144).** Landings and trials leave real Windows to it, so a night that tests nothing
leaves Windows unseen. Only one thing skips it: main has not changed since the last fully green nightly.

**A landing in CI skips every other scheduled run (user, 2026-11-12).** Each of them first asks `./dev ci schedule-skip` (the
`schedule-skip` action): while a landing's `workflow_dispatch` run (its role: a dispatch with `--landing`) is queued or in
progress, the scheduled run ends early with one `::notice::skipped: landing <branch> in CI ...` line, runs nothing and
writes no green marker; it runs again on the next schedule after the landing. Such a run is not measured, never green
(ADR 0093, amendment 2026-11-12). A workflow is never skipped twice in a row,
nor when its last measured scheduled run is older than 36 h, so a long landing costs at
most one skipped night. When the Actions API cannot be read the run proceeds (fail open) and says so in its summary. A run still listed as running after 24 h is named but not counted, so a lost runner cannot stop every schedule.

**During development only the app in work is built (decision 2060 of 2027-01-01).** A push, a trial and a landing build and test the foundation and the apps of
[ci-active-apps.toml](ci-active-apps.toml); the night does the same, whole. A waiting app runs once a week, whole, and in full before the first change at its turn;
in between not even its code is compiled. So a break that a shared change brings into a waiting app shows in its next weekly run, as a fix item of that app: a week later, two at most when a landing held one run back. This replaces
decision 306 (a trial switched on the apps it reached), 218 and 229 (the push check's Clippys of inactive apps), and 382 for waiting apps.

**What decision 382 (2026-12-11) built is off while the foundation phase is set** (`phase` in [ci-rule54.toml](ci-rule54.toml), decision 431's one switch). Without the phase the planner
switches on, for a landing run (its role, `ci_runs/role.rs`) with `PLAN_LANDING_BASE`, each inactive app the diff reaches, and rule 54 then needs only the installers (`gates=false`)
for it (rule 54 (a4)). With the phase it switches on only the phase's apps (none since 23 December 2026), and a product the branch reaches is named
`landing run: <app> is not switched on` (user decision 508, 2026-12-17; decision 892 of 2026-12-22). The switch goes before the phase ends.

**A push to main reuses a green landing run (ER-49, user, 2026-11-21).** `ci.yml` asks `./dev ci reuse` first for a push
to main: when `./dev ci verdict`'s reader finds a complete green run of the same workflow on that exact commit (the landing's
dispatch, when main fast-forwards to its head) and no job log of it has a FLAKY test, the push run ends early, runs no job and
declares that it ran nothing (`PLAN_REUSE`; ADR 0113), so no reader counts it; its summary names the reused run. The asking run is left out of the runs it reads. A run
that was red, partial (a base or `since_run` dispatch), or green with a FLAKY test is not reused, so the post-landing run on main
is a real full run that `tag.yml`'s reader can use (a landing that was red only with FLAKY tests needs it). Anything that cannot be
read (the list, a job, a log, the token) runs the commit (fail open to running, never to skipping).

**Every run has a page (roadmap 1704).** Its last job, `run page`, makes `run-page.html` and the same for programs, and sends both
to the run: `<repository>/actions/runs/<run>/artifacts/run-page.html` opens without signing in. The page says how the run ended, why it failed,
what decided its length and what ran when. The job also runs after a red or a cancelled run. The workflows call it from
`run-page.yml`. The server keeps the files for 90 days, Gitea's default. Only a run on main
that takes over the results of the landing's run has none: nothing ran in it, and the landing's run has the page. The job never makes a run red, and no verdict counts it.
Its steps have limits of 3 and 8 minutes: when they run out, the run has no page and stays what it was. (A limit of the whole job would cancel the run.)
A landing waits for it like for every other job, because the server gives a run no result before its last job has ended.
`./dev ci run-page --run <run> --to <folder>` makes the page of any run by hand; `./dev runs open <run>` adds the steps of the landing.

**"Complete" is a declared scope, compared by one reader (ER-15, ADR 0113, 2026-11-21).** Each plan job prints one line,
`plan scope: {json}`: what the run did (`ran`: jobs, the crate and paddock-dev jobs on each runner, app legs, browser engines, whole
or narrowed tests) and what a push to main does for the same tree (`need`), both written by the planner (`./dev plan --ci` for
ci.yml, `./dev ci scope` for debrief.yml and the shared plan action). `./dev ci verdict` counts a run only when `ran` covers `need`
and the run is not a rerun; `ci reuse` asks it, so nothing else decides. A dispatch with `app` is one app only, a member run is
narrowed, a reused or skipped run ran nothing: none is complete. The reason is printed ("it did not cover what a push to main does:
apps ..."). No app has browser tests of its pages any more (decision 938 of 2026-12-23), so the line's `engines` is empty; runs before that
name theirs, and the reader still compares them. A landing's full dispatch is therefore complete, which lets a
landed branch's push to main reuse the landing's run (ER-49). `./dev ci verdict`'s hint
of the last fully tested commit asks the same reader about each of main's newest commits, so a push that reused a landing run
(partial itself) still names the commit the landing tested. The reader also checks that the run **ran what it declared** ("ran means ran", as GitHub's required checks:
a skipped one blocks): each declared job and app leg has a job of its name that succeeded; a skipped or cancelled one makes the run
partial, a missing one not measured, a failed one is the run's own red. The declared scope decides for every producer (decision 932 of 2026-12-23: no report-only phase, no register of first green scope runs); a run from before the scope line declared none, so it is not a complete run.

**Real Windows is not in a landing (decided by the user, 2 January 2027, roadmap 2144).** A landing, a trial, a push to main and a run by hand without `os_full` have no Windows job. By day
Linux reads the code for Windows (Clippy, dropped errors, each program alone); real Windows runs in `windows-main.yml` after each landing, in the nightly and before a release
([amendment to ADR 0080](adr/amendments/0080-real-windows-at-night-2027-01-02.md)). A run without Windows is complete for a landing and never counts for a tag.
The run after a landing measures from the last green run that really tested on Windows (its own or a night); a red, a cancelled and an empty one are passed over
(`ci_runs/after_landing.rs`). Its red holds no landing: `./dev next` shows it, `./dev ci fix-items --nightly --run <run>` names its jobs, and `./dev ci nightly-ack "<job>"
--fix-branch <branch> --run <run>` records a fix, which the next night counts too.

**OS-scoped tests (2026-11-22).** Every run but the full ones tests, on the macOS legs (and on Windows in the run after a landing), only the packages and paddock-dev
modules that a contract's `hostTests` names (code with OS-specific behaviour; conformance C155 keeps the lists honest); Linux tests
everything. The nightly (`os_full`), a tag, a release's gates and an app's own gates (`PLAN_APP`) run every package on every OS
(`plan_ci::full_os`), so the nightly is the full every-OS run of the ADR 0080 amendment (docs/adr/amendments/0080-os-scoped-placement-2026-11-22.md on docs/adr-audit-2026-11-22).
Exception since 1 January 2027: on Windows the developer tool's tests without a sign of a system run only in the scheduled nightly (`hostTests.fullRun`, amendment to ADR 0080). A run without them still counts for a tag.
A full run that isn't for one app also has the tests of the Windows set-up program (job `setup-windows-tests` of ci.yml, `plan_ci::setup_windows`), and a tag refuses a run without them.
 The planner writes the packages and filtersets
into each leg (`host_packages`, `host_filter`, `test_packages`, `test_filter`).

**Member runs test only the reached packages (2026-11-21).** A dispatch with a `base` and no `since_run` (a trial)
passes `./dev plan --ci` the event, and the plan narrows nextest to the packages the change reaches: the app legs' `filter`, and
`crates_filter` and `paddock_dev_filter` for the host legs of `crate` and the tests of `paddock-dev`. The Linux crate tests run
whole (plain nextest in the `crate` job's Linux leg, cacheable by ADR 0116; the nightly, a release's gates and a tag also run them under coverage in `crates`: user decision 2026-11-26, `plan_ci::coverage_run`; under the same condition `crates` builds every crate from its package, as a `v*` tag publishes it). A push to main, a tag, the nightly, a manual run with no base and an app's own gates are never
narrowed: the full run on the final head catches what the narrowed ones missed (ER-8). A project is narrowed only when every reason the plan
gives for it is a Cargo reach (`cargoOnly` in the plan): a UI, installer, lockfile or script reason runs its tests whole. A half of an app's
nextest that selects no test is skipped with a notice, never passed.

**Proxmox backup window.** Starts at 00:00 local (UTC+8; 16:00 UTC), stated by the user on 2026-11-10. The end is not
known; 04:00 local (20:00 UTC) is assumed until evidence says otherwise. The Windows CI VM crawled from 00:52 local on
2026-11-09/10 (memory note `windows-ci-proxmox-backup`). Rules:

- A workflow with a Windows leg neither starts in 00:00-04:00 local nor is likely to run into it. Because the end is
  only assumed, the Windows starts keep an hour of margin: nothing starts before 05:00. These times will be reset once the
  real end is read from the Proxmox task log.
- Linux-only and macOS-only workflows START between 22:00 and 23:59 local or after 04:00. debrief-fuzz runs until about
  02:30 local (estimate).
- Open point: whether the Linux runners are affected by the backup at all is unknown; the Linux-only runs that cross
  midnight (fuzz, perhaps mutants) assume they are not.

Typical durations are from the last five scheduled runs (Gitea API, 2026-11-06 to 11-10; the failed runs count, they
ran the same jobs).

The Linux runner runs as many jobs at once as its own configuration says (`capacity`); no file here states the number, and each Rust job logs the lane (or that it has none), the cores and the memory it saw.
`./dev ci run-test` takes at most 4 of these places and lets a landing go first (`SINGLE_CAP` in `tools/paddock-dev/src/ci_runs/dispatch_queue.rs`, measured against 6 places on 2 January 2027).

| Workflow | Cron (UTC) | Local (UTC+8) | OS legs | Typical duration | Linux slots at most |
| --- | --- | --- | --- | --- | --- |
| debrief-bench | `3 14 * * *` | 22:03 | Linux | 5-13 min | 1 |
| debrief-corpus | `43 14 * * *` | 22:43 | Linux | 0-21 min | 1 |
| debrief-fuzz | `13 15 * * 6` | Saturday 23:13 (weekly while Debrief's pages are built, in full before its release: decision of 2027-01-01) | Linux | 77-90 min with 6 shards at once (measured before the cap of 2 was removed) | the runner's capacity, alone in its window |
| nightly | `30 21 * * *` | 05:30 | Linux, Windows, macOS | 25-123 min; its `generators` job (`./dev gen check --all`, every registry command, ER-40) measured once in the paddock-ci:v2 container on a Mac (amd64 emulated, 4 CPUs, 12 GB): 92 min, 32 checks current, exit 0, 2026-11-12; in `mark`'s needs since 2026-12-23 (decision 932) | uncapped for the rest (reusable ci.yml and many jobs); its five fuzz calls are chained in two chains, so at most 2 at once |
| mutants | `33 22 * * *` | 06:33 | Linux | not measured (user decision 432, 2026-12-16: nightly instead of after each landing; shards as the runners' capacity allows, yields to landings) | the runner's capacity |
| debrief | `3 0 * * *` | 08:03 (daily while Debrief is in work, since 2027-01; weekly before, under decision 892 of 2026-12-22) | Linux | not measured since its checks are a leg of ci.yml (roadmap 2043): the tests at the app's own thread counts and the plugin SDK; after the nightly's longest run (05:30 + 123 min = 07:33; the nightly moved from 05:03 to 05:30 by user decision 360, 2026-12-10) and clear of 00:00-04:00 | uncapped (2 parallel jobs) |
| weekly-apps | `30 12 * * 0` | Sunday 20:30 | Linux, Windows, macOS | not measured (one call of ci.yml per inactive app, the nightly's scope, and two fuzz calls for Dyno, one after the other; the apps were 244 of the 704 runner minutes of nightly 11599: 59 on the Windows runner, 11 on the Mac, 174 on Linux, the longest leg 53, so the Windows legs end about 21:30, clear of the backup at 00:00; Debrief's 22:03 to 23:13 schedules end at once while Debrief is inactive) | the runner's capacity; yields to a landing (192 h bound) |
| dev-tool | `3 22 * * *` | 06:03 | Linux, Windows, macOS | not measured | 1 (Linux leg) |

The Linux-only block (22:03-23:13) is serial so that fuzz, which takes as many places as the runner has, runs after the small jobs have ended.
nightly and debrief hold many unrelated jobs; only the stagger and the runner's capacity limit them. nightly chains the seven
`app-fuzz.yml` callers with `needs:` instead.

## Active apps

**A test of an app stands in the app's contract** (`apps/<app>/paddock.ci.json`), never as a step of `nightly.yml`: there it would run every night, also
while the app waits, and its failure would hold every landing. Two stand there that were steps of the nightly: the deep check of Dyno's link (1.08
million states, 7 s), and the start of the pinned browser out of its archive for Spotter. Such a line runs wherever the app's Linux leg runs: in a
landing that reaches the app and every night while the app is active, and in the weekly run always. The planner decides it, as for all tests of an app.
An app's fuzz targets can't stand in a contract, because they need another image. They are jobs of `weekly-apps.yml`, or of the app's own workflow.

**Foundation first (user, 2026-11-24):** "Focus on foundation first then slowly turn the products on one by one." Branch
CI (ci.yml and the release workflows' plans) run the foundation, that is the shared crates, the ui packages,
paddock-dev, conformance, icons, eslint and the workflow and gates checks, plus only the apps named in `docs/ci-active-apps.toml`:

```toml
active = ["<app>"]             # the apps that CI tests; [] is the foundation only
next = ["<app>", "<app>"]      # the planned order of the others, for people
```

The file is read only through `tools/paddock-dev/src/active_apps.rs` (ER-42).

- `./dev plan --ci` takes every inactive app out of the plan: no leg of it is dispatched, so nothing of it queues on the shared
  runners. It prints `::notice::inactive: <apps> ...`, lists them under "Inactive" in the job summary, and its `plan scope:` line
  names them (`"inactive": [...]`) with both `ran` and `need` leaving them out. A foundation run is therefore complete for the
  foundation and the active apps, never for an inactive one. A push to main reuses a landing run of the same commit as before
  (ER-49): the set is data in the tree, so both read the same one.
- `./dev plan --ci --app <app>` (the release workflows' plan action) answers `false` for an inactive app, writes
  `inactive=true` and says "Inactive" in the job summary; a manual run's release verdict says NOT MEASURED and fails (exit 6, ER-33: no app job ran); a push only says so.
- **The nightly reads the set too (user decision 892 of 2026-12-22, replacing "the nightly runs every app" of 2026-11-24).** A full check (a `schedule`
  event, or the `os_full` input of the nightly's manual run; `active_apps::planned_beside_active`) plans the foundation and the apps `docs/ci-active-apps.toml`
  names. Every other app is inactive there: no job, a `::notice::inactive:` line, `"inactive"` in the declared scope, never green. **A nightly is therefore
  complete for what it planned, never for an inactive app:** `./dev ci verdict --tag --app` says the run did not cover the app, and a landing base from a nightly is
  complete "for the rest, never for them" (the notice that exists). A release tag of an app still needs that app's own full run on the exact commit.
  **The apps run once a week** in `.gitea/workflows/weekly-apps.yml` (Sunday 20:30 UTC+8, `30 12 * * 0`; one call of ci.yml per product app that is a leg of
  ci.yml, which asks for the app by name with the nightly's scope; `contracts.rs` fails when an app is missing).
  What Debrief tests beside its leg (the suite at the app's own thread counts, the memory budget, the plugin templates) is in debrief.yml: daily while Debrief is in work, on Sundays (08:03) while it waits. Both give way to a landing as the other schedules do (`schedule-skip`). The weekly run's 192 h bound is looked at only when the cron fires, so a week that yields twice means two weeks: a test failure that a shared change causes in an inactive app shows up at worst after two weeks. debrief.yml asks for 36 h, so its Sunday run never gives way while Debrief waits. **The weekly workflow is a file of its
  own on purpose:** every reader of "the newest nightly" (the red-nightly hold, the base search, `ci fix-items --nightly`
  without `--run`) reads `nightly.yml` only (`nightly_hold::is_a_night`), so a weekly run, red or green, is never the newest nightly and never makes a night
  green or red. The failures of both are listed as fix items of their app with `./dev ci fix-items --weekly`; they never stop a landing.
  It finds the two runs itself. For `weekly-apps.yml` it takes the newest. For debrief.yml it goes back over runs that are known to have tested nothing, at most to the newest Sunday's run; a run that it cannot read ends the search as not measured.
  **What a night or a weekly run tested is read from the run's own record** (`ci_runs/tested.rs`): the scope each plan job logged and the jobs it expects, never a list of job names to leave out. A night no plan job of which ran tested nothing:
  it is passed over, so it never clears the red night before it (run 10165). In the weekly run each app the workflow calls needs its declared legs finished; one without is named "not measured" while the others are read. An unreadable record is not measured.
  A run that gave way to a landing, or a schedule that did not start, is "not measured" there (exit 6), never green (ER-33). Every text that says which run tests an
  inactive app reads it from the app's contract (`active_apps::tested_by`); Pacenotes and Sighter declare no CI, so nothing tests them.
  **Making an app active is one line in `docs/ci-active-apps.toml`; the run of that commit plans it in full (its first full run, `resume`)**, and from then on
  the nightly runs it.
- **A run of an inactive app that measured nothing is NOT MEASURED, never green (user decision 193, 2026-11-30, ER-33).** Evidence: debrief.yml's
  daily runs 9525 and 9548 ran only their plan job and showed success, hiding 201 broken WebKit tests since 2026-11-26. Gitea cannot mark a run
  whose plan job passed as neutral, so the form is: (1) Sunday's run of debrief.yml
  never asks whether Debrief is active, so each week has one full run (`3 0 * * *`, 08:03 UTC+8). On the other days a run without Debrief in `docs/ci-active-apps.toml` ends at once; that is
  meant, and its summary says "This run measured nothing" with the reason (roadmap 2043); (2) the push run of an inactive app prints `::notice::<app>: NOT MEASURED ...`
  and its job summary says `NOT MEASURED: nothing ran, the green mark of this run is its plan job only`. Every reader of this repository
  already counts such a run as not complete (its scope line declares `ran` as nothing); only Gitea's own conclusion says success, so read
  a debrief.yml run's jobs, not its mark. **An app's other schedules follow the set** (user, 2026-11-25; debrief-fuzz is weekly even then, decision of 2027-01-01): those of debrief-bench, debrief-fuzz and debrief-corpus, pass `app: debrief` to the schedule-skip
  action (`./dev ci schedule-skip --app debrief`), which ends it with a notice while Debrief is inactive. Making the app active again
  turns its schedule back on with no edit of the workflow.
- **Text audits of an inactive app (user decision 270, 2026-12-05).** The set above stays: CI plans nothing of an inactive app. A test of an app that
  reads the source text of files outside the app is declared in `textAudits` of its `paddock.ci.json`; when a change touches such a file,
  `./dev plan --ci` prints `::notice::<app>: text audit <test> NOT MEASURED in CI ...`, `./dev plan <base> --explain` lists it under `textAudits`, and
  `./dev check --pre-push` runs exactly those tests (row `text-audits <workspace>`). A run that printed the notice is not complete
  for that test; only the weekly run and the local row measure it (ER-33; the nightly plans no inactive app, decision 892 of 2026-12-22). Why: a change to `crates/paddock-proc/src/identity.rs` passed its trial 9746 and failed
  only on the rule-54 run 9765, on Pitwall's `service::tests`.
- An app's own gates (`PLAN_APP`, a release workflow's tag gates) and an app's own workflow on a tag of the app run that app whatever
  the set says.
- **The push check** (`./dev check --pre-push`) reads the same set through the same accessor. An inactive app's own build checks are not run: format, Clippy,
  the Windows Clippy (xwin; CI runs it on Linux too, roadmap 2062) and the Linux Clippy of its workspaces, its host tests (`tests`), and Pitwall's script tests and `cargo deny`. Each such row is
  printed as `inactive      <row>  inactive (docs/ci-active-apps.toml): <app> is not an active app ...`, counted apart in the
  summary (`N inactive (not checked ...)`, `"inactive"` in the JSON), and never counted as passed. The foundation's rows (crates,
  tools/paddock-dev and the other tools, conformance and its tests, the member audits, the gates register, commit-lint) always
  run, and so do the generators that write into an app's folder (its `Cargo.lock`, Dyno's wire fixtures), because generated files
  stay current (ER-40). A set that cannot be read, or that names an unknown app, runs every row and breaks the `active-apps` row.
  `./dev check --pre-push --all-apps --set all` runs every app's rows, the host tests too (for a release, or for the person bringing an app back; it also skips
  the known-commit shortcut). The nightly is still the full check.
- **Tags:** a tag of an app needs a full green run that planned the app (ER-15). tag.yml asks `./dev ci verdict --tag --app <app>`,
  which refuses a green run whose scope lists the app as inactive ("make it active, or tag after a nightly that ran it").

**A red nightly** (the red-nightly hold, decision 932 of 2026-12-23): a red foundation job stops the next landing; a red job of the app in work holds only branches that change
a file of that app, until its fix is recorded (decision 2159 of 2027-01-02). It also blocks that app's tag, through the rule above. A waiting app runs once a week, and its red holds no landing.
`active_apps::app_of_job` says whose a failed job of a nightly is (an app's own workflow, a ci.yml `app <name> (...)` leg, a
nightly `installers (<App>, ...)` job, none since roadmap 1706); the landing hold (`nightly_hold::latest_for_hold`) holds everybody on the foundation's jobs, and a branch that changes an app on that app's jobs too.

**Making an app active** is one line: add it to `active`. The planner reads the set at the run's base too: an app active here and
not at the base is planned in full, every leg and its Rust half, whatever else the change reached, so the activating commit's own run
is the app's first full run. Land it as its own member, watch that run, and fix what it finds before the next app comes back.
Taking an app out again is the same line removed.



The workflow that rehearsed a tag for the web apps (`tag-rehearsal.yml`, user, 2026-11-20) went with their release workflows (roadmap 1706). The next release path gets
its own rehearsal; the scripts it can use are still there (`request-tag.mjs --dry-run true`, `is-tag-run.mjs`).
On a branch, `./dev ci run-test --rehearsal --os <linux|macos|windows> ...` takes the same release path through the shared steps (`./dev` from
source, a new build folder) without an installer: run it when a change touches what those steps do on a release.

## Dependency audits

External advisories turned main and every landing red with no code change twice in 12 hours (RUSTSEC-2026-0543 on chrono, run 8214;
GHSA-fc5q-39xc-vjpf on picomatch, run 8225). As Dependabot and Renovate alerts and a scheduled `cargo deny` do, two questions are kept
apart, both answered by `./dev audit` (`tools/paddock-dev/src/audit`; `cargo deny check advisories` for every `Cargo.lock` with a
`Cargo.toml` and a `deny.toml` beside it, `npm audit --omit=dev` for every `package-lock.json` (severity `high` and above, as the apps' plain steps; `--npm-level` and `--npm-omit-dev` declare both)):

- **Does main have a finding?** The `audit` job of nightly.yml runs `./dev audit nightly` every night, outside the gate (an advisory
  appears while main is unchanged). One `::error::` per advisory names the advisory, the dependency path and the decision step: an
  exception with a reason and no date (decision 526; `deny.toml` `ignore` for cargo; `scripts/npm-audit-allow.json` for npm, the family's list that
  `./dev audit npm` (the apps' plain audit) also reads, which `./dev audit` reads in the same format: an approved entry warns, and one that has ended counts as a finding
  again: a fixed version exists in the allowed range, or the advisory no longer applies), which needs the user's approval (ER-46), or a fix. The failed job is the nightly's failure path.
- **Does what we are about to release have one?** tag.yml runs `./dev audit nightly --only apps/<app> --enforce` (`crates` for a `v*` tag) before the tag is
  made, and asks GitHub's own list, as the tag's run will. A hole in another app doesn't stop it, and if the list can't be reached no tag is made (roadmap 2027).
- **Does this change add one?** The audit step of ci.yml's `quick` job runs `./dev audit compare --base <merge base ref>` on every change. It audits the
  merge base's lockfiles with the same tools, only when the change has a finding. An advisory main has too is a `::warning::` ("already
  present on main, decided there"); only an advisory the change introduces fails. What is accepted stands in `ignore` of
  a `deny.toml` or in `scripts/npm-audit-allow.json`, and each run names every finding that they accept, so no exception goes unseen (ER-46).
- **The list of known holes is fetched once.** cargo-deny fetches RustSec's list itself at each start, from GitHub, with one try; a failed connection there
  turned a landing red (run 12482). `./dev audit` makes one copy, with up to three tries, and gives it to every `cargo deny` it starts (`audit/list.rs`). The
  repository variable `PADDOCK_ADVISORY_DB_URL` names the address, a mirror on our own server; not set, the copy comes from GitHub. The first line of the
  audit says the address, the number of entries and the date of its newest commit; a list more than 8 days old is not used, because a mirror that stands
  still answers just as well. There is no second address to fall back on: without a list each `Cargo.lock` is not measured.
- **Not measured.** A tool that cannot run, an offline advisory database or registry, a missing merge base or an unreadable answer is
  reported as NOT MEASURED (exit 6 when enforced), never as a pass (ER-33). When a server that the audit asks was not reached, and nothing else is wrong, the
  audit says so in one line of its own, and `./dev land` reruns that job alone, once (`ci_runs/infra.rs`).
- **Every member with every feature.** The audit asks with `--all-features --workspace`, so it never sees less than a plain step that leaves the advisories to it
  (`tests/it/deny_flags.rs` compares them).

**The switch.** `--enforce` is passed when the repository variable `PADDOCK_AUDIT_ENFORCE` is `1` (Gitea: repository settings, Actions,
variables). It is `1` (read on the server 2026-12-23; nightly run 11736 was red in `audit`), so both jobs block, `audit` and `generators`
are in `mark`'s needs (decision 932 of 2026-12-23), and there is no first-green record to wait for. The plain `cargo deny check` steps of
ci.yml (the crates, the apps and paddock-dev) leave the advisories to `quick` in every run that has that job, and ask for them themselves in any
other and for a tag.

**The push hook (`./dev check --pre-push`).** Its `pitwall-deny` row runs `cargo deny` for licences, bans and sources on every push, and the
`advisories` check only when the push changes a `Cargo.lock`, a `Cargo.toml` or the `deny.toml` the workspace depends on (its own, or a
shared crate's manifest under `crates/`), measured from the same base as the rest of the push (`pre_push/deny.rs`, one value that
decides the arguments and the printed line). A push that skips them prints `advisories skipped` and names the nightly audit that covers
them. A run with a file list the caller gave (`--files`) is not measured from the base, so it runs them (not measured never passes, ADR 0089). Reason: an outside advisory (lettre 0.11.23,
2026-11-18) turned every push of every branch red, also those that touch no dependency.

**Advisories and yanked crates (user decisions 227, 361 and 569).** An advisory or a yanked version appears while main is unchanged and turned nine jobs a
night red (nightlies 9661, 9901, 10023). Decision 569: on a branch, a trial, a landing, a push to main and in the nightly's workspace legs every
`cargo deny` step runs with every advisory lint as a warning (`./dev ci deny-flags`, `tools/paddock-dev/src/deny_policy.rs`); the `audit` job of nightly.yml
(`./dev audit nightly`) is the one job that turns red for it, naming each advisory, crate and lockfile (it fails the nightly only when the repository
variable `PADDOCK_AUDIT_ENFORCE` is `1`, ER-41; the user sets it); a tag or release run (`publish.yml`, a `PLAN_RELEASE` or tag
ref) keeps every check strict, so an advisory blocks a tag. A change that adds or updates a dependency with an advisory is red at once:
`./dev audit compare` in ci.yml's quick job audits the merge base's lockfiles with the same tools and fails a finding the base lacks, for a cargo
lockfile on another version of the same dependency too (the lettre case; once `PADDOCK_AUDIT_ENFORCE` is `1`, like the nightly audit). The push hook's deny row
(its scope above) exists only for Pitwall. Where the job `quick` runs in the same run, the plain `cargo deny` steps of ci.yml leave the advisories out
(`PADDOCK_AUDIT_BESIDE`): the audit asks for them once, and these steps fetch no list. A rerun of failed jobs without `quick`, and Debrief's own
workflow, which has no audit job, go on warning. `tests/it/deny_flags.rs` checks every deny step.

**Fix items of a landing (ADR 0117 WP-4, ER-12).** A commit may land on a run that is green with fix items: red only through FLAKY tests of crates and
apps its plan did not reach (`ci_runs/green.rs`, the one definition of green that `./dev ci verdict`, `./dev ci reuse`, `./dev land` and the planner's base
read). The change is measured from the base a landing takes (the one search of decision 884 of 2026-12-22: a complete run, or a green landing run of its own
diff), with every target reached when there is none (decision 863, `green::touched_by_landing`); the verdict line names the commit used and why. `./dev land` adds each fix item (run, job, test, job page) to its note file
(`<git common dir>/paddock-pre-push/fix-notes/fix-items.md`), whose path it prints. Their home in the project is `docs/lessons.md`: the fix branch copies them there. By hand, run
`./dev ci fix-items --workflow ci.yml --sha <the landed commit>` in the checkout; it adds one bullet, once, in the shape of the earlier ones. A tag
needs plain green, so a commit with fix items takes the one allowed retry, a manual `workflow_dispatch` of ci.yml on that commit (ER-49).
