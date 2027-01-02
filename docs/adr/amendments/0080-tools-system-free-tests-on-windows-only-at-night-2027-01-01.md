# Amendment to ADR 0080 and ADR 0113 (2027-01-01): on Windows the developer tool's system-free tests run only at night

- Status: Proposed.
- Decision: the user, 1 January 2027 (roadmap 2074).
  - 22:02: the tool's tests about merging, and a few more groups like them, run on Windows only at night: "Yes, only at night".
  - 22:12: the full test run before a release leaves out the tests about merging on Windows: "Yes, leave them out".
  - 22:19, for the tool's other tests without anything of Windows: "yes, leave those out too".
- Amends: the amendment of 2026-11-22 to ADR 0080, section 1 ("the release gates and the tag build are full runs on all three systems"), and
  ADR 0113 (what a complete run is, for a tag). It is an exception to ER-15.

## What holds now

1. **On Windows only the scheduled nightly runs all tests** of `tools/paddock-dev`.
2. **Every other full run** (before a tag, for a tag, started by hand) runs on Windows what a landing runs there, and six groups more:
   `ci_dispatch_landing`, `next`, `overview`, `runs`, `test_cache`, `worktree`. The gates of a release and the weekly run test only an app, so
   they never had the tool's tests.
3. **Linux runs all of them in each of these runs,** on the same commit. The full run on macOS keeps them too.
4. **Nothing else is left out.** The run names in its scope line what it left out. The check before a tag compares that with what the entry
   allows on that commit, and refuses a run that left out anything else.
5. **Six names come back on both hosts, in every run,** under `hostTests.add`: `build_jobs`, `ci_run`, and of `ci_runs` the parts `job_record`,
   `results_adapt`, `results_find` and `step`. They meet the system, and the decision of 27 November 2026 took them for pure logic.

On 1 January 2027 these were 2,637 of 5,293 tests, and 184 of 274 summed minutes (run 15414). The groups with their reasons stood in the plan;
the run's own log names them each time.

Five groups with 11 tests came with the branch of this amendment and weren't in that plan: `ci_variables`, `fuzz_folders`,
`landing_start_order`, `step_folders` and `windows_files_in_ci`. They read workflow files as text and stay out too. `contracts` was in the plan
and runs on Windows after all: its code starts a program now.

On 2 January 2027 these were 2,663 tests in 133 groups: 2,637 less the 25 of `contracts` and 17 that don't exist under that name any more, and
57 new ones in groups of the plan and the 11 above. Compared name by name with the Windows log of run 15414. It can be a few fewer, because the
new ones hadn't run on Windows yet.

## Why this is allowed

- These tests judge texts, histories and lists. Their code has no sign of a system. What touches paths, handles, locks, processes or rights stays.
- We don't ship the tool. None of its tests says anything about the product that gets the tag.
- Landings have left them out on Windows since the decisions of 22 and 27 November 2026, as far as those were right (point 5).
- The nightly finds a fault that only Windows has. A red nightly holds the next landing, **but not a tag**: nothing compares a tag with the last
  nightly. Such a fault would be in the tool, not in the release.

## What holds it

- **One entry,** `hostTests.fullRun` in `tools/paddock-dev/paddock.ci.json`: the system, the groups that come back, the reason. Only the user may
  add it or take a group out of it. C155 compares it with main, as it does `skip` and `only`.
- **New code is right by itself:** a module that touches Windows gets its sign from the code, and then it runs there in every run.
- **The plan says it:** one line in the log of each such run, with the groups left out and "the next nightly tests them". The scope line has the
  same for the program: `os_full` is false there, and a field names the set.
- **Tests:** the scheduled nightly has every test on Windows; a run for a tag lacks exactly this set, on Windows only; a scope line with
  one group more than the entry allows is refused for a tag, and so is one without the field; an entry with one group less, without the user's approval, is red.

## How it ends

Take the entry out. Then each full run tests everything everywhere again.
