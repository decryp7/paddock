# Dyno — engineering rules for coding agents and contributors

Dyno watches your PC and, when you ask, manages its power and nothing else ([ADR 0021](docs/adr/0021-monitoring-only.md), amended by [ADR 0032](docs/adr/0032-power-keep-awake-wake-on-lan-idle-actions-energy.md)): a pure Rust core (`crates/dyno-core`), OS adapters
(`crates/dyno-platform`), a background agent that samples, keeps history and raises alarms (`crates/dyno-agent`), one IPC (the family's `paddock-ipc`) shared with out-of-process plugins
(`crates/dyno-plugin-api`, `crates/dyno-plugin-host`), a Tauri 2 shell (`app/src-tauri`) and an Angular UI
(`app/src`). See README.md for what it does and `docs/adr/` for why it is built this way.

<!-- paddock:block rules rev=fc57fadf -->
## Paddock rules (binding)

The family's binding rules, copied from [paddock/docs/rules.md](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/rules.md) (the source; update there first). Where an older rule in this file disagrees, these win.

### Way of working
1. **One release at a time.** Release-critical work comes first. Other apps may progress in parallel only while load and
   CI capacity allow, and only if they don't change shared code (`crates/`, `ui/`) the release depends on; tags stay
   serialized (amended twice on 2026-10-28; ER-1).
2. **Every agent works in its own git worktree** with its own build folder and its own e2e port; the main checkout
   stays on `main` for the coordinator.
3. **Tests in a branch: only the affected ones** (touched crates, touched specs). The full suite runs once on the combined result before a local
   build or release, plus CI. There are no browser tests since decision 938 of 2026-12-23. CI runs the foundation (`crates/`, `ui/`, tools) plus the active apps (the current release set); the nightly runs the foundation and the active apps (the demo apps left CI on 23 December 2026), and every app runs once a week, its failures fix items (decision 892 of 2026-12-22, replacing "the nightly runs all apps" of 2026-11-24). What a change reaches is answered by one planner, the repository graph's (`./dev plan`, `plan::planned`; user decision 178, 2026-11-30): every reader of a plan (CI's plan job, the push and member gates, the FLAKY grade) takes it from there, and no second rule table answers the same question (lessons.md, "two readers of one question"). Doctests are off; a crate turns them on only if it is published for others or its docs become a real user guide (ER-7, 2026-11-24). Fix everything locally first; CI confirms, it is not where failures are found.
4. **When CI fails:** fix and re-run only the failed tests locally, push once; never push fix by fix to see what CI says.
   Lint and type-check the touched files before every push.
5. **Every bug fix starts with a failing regression test.** A test-only failure is fixed properly (deterministic, no
   sleeps or raised timeouts), never silently skipped. No limit (timeout, retry, wait, budget, tolerance, cap) is
   raised without a named, measured cause recorded next to it (ER-12); otherwise the cause is fixed. A new gate, CI job or
   check starts report-only, with zero findings on the real tree (rule 118), and blocks only after its first green run on the real tree, recorded by run id where the
   gate is defined (ER-41). No register entry, report-only or other, carries a date: nothing expires and nothing is "reviewed by" a day (user decision 526; the
   gates register and the other registers refuse an entry that still has one). What replaces a date: the lists only shrink (ER-46), and an
   exception to a security check ends by condition (npm audit exceptions turn red when a fixed version exists in range or the advisory is
   gone). `./dev gates list` shows what is open.
   A report-only gate reports in the job summary, a `::warning::` per finding and the terminal, with a test
   that a planted finding appears there (ER-41, user, 2026-11-24).
   A FLAKY test (fails, then passes on its one retry) blocks a landing only when the change touches the test itself or the
   source it exercises (its feature or module); see rule 50 (k) (ER-12, user, 2026-11-19). The push gate and the member sync and gate grade the
   host-test rows (`tests <ws>`, `overlap-tests <ws>`) the same way (user decision 292, 2026-12-07): a FLAKY test outside the change's reach does
   not block the row, it prints `FLAKY (outside this change): <test>` and is filed as a fix item; one inside the reach, a double failure and a reach
   that cannot be told (not measured) still stop it (`pre_push/flaky.rs`; the reach is `Touched::reaches_workspace_test`, the one CI uses).
   A reviewer of a bug fix runs a mutation check on it (user, 2026-10-30), in their own worktree: for Rust,
   `cargo mutants --in-diff <diff> -p <crate> --timeout-multiplier 3` (install once with
   `cargo install cargo-mutants --locked`); for TypeScript, revert the fix and run the new test. The review reports whether
   the new test fails without the fix; a test that still passes proves nothing and is sent back. (A `cargo mutants
   --in-diff` CI job on the shared crates comes after the releases; see
   [lessons.md](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/lessons.md#a-bug-fix-review-runs-a-mutation-check-2026-10-30).)
6. **Tests never hard-code the app version;** they read it from its single source and check its shape.
7. **Tests never touch the user's machine:** no real launchd/Login Items/services, no installed apps, never the
   installed Google Chrome (pinned Chrome for Testing or an explicit env var only), no `~/Documents`, `~/Desktop`,
   `~/Downloads`, no real user data, no windows on the desktop, no processes left behind. Docker: only containers you
   created, each with `--rm` and CPU and memory limits (for example `--cpus 4 --memory 12g`). Agents never restart, stop
   or reconfigure shared infrastructure (Docker or OrbStack, CI runners, the test VM outside its lock); if it is down or
   out of resources, the agent stops and reports instead of fixing it (2026-11-11; ER-14). *Why (added 2026-11-11):* an
   uncapped test container ran OrbStack's VM out of memory; the agent then restarted OrbStack, which also restarts every
   container of the user's, and Docker was down for about 15 minutes.
    Fixtures recorded from live APIs or CI are scrubbed of names, emails, avatars and hostnames at capture; a check fails on real-looking values (ER-14; 2026-11-12). Paddock's check C110 does this.
8. **Every lesson goes into [lessons.md](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/lessons.md)**, every rule here; no `Co-Authored-By` or AI attribution anywhere.
    Hooks and gates are never bypassed: no `--no-verify`, `-n`, `LEFTHOOK=0` or `LEFTHOOK_EXCLUDE`; fix the failure or stop and report (ER-39; the worktree-guard hook refuses these for agents; 2026-11-12). Generated files (SVGs, lockfiles, synced copies) are regenerated from their source, never hand-edited, and CI checks they match (ER-40). Checks run on every change that could bring in their class, not only when their own files change; conformance runs on every change: CI plans its job for every change (`conformance always runs` in `./dev plan`), and the push gate runs the conformance row and the conformance tests on every push (ER-41; user, 2026-11-14).
9. **Releases only from a tag in CI**, never from a local machine; a local build for the user to try is fine but is never
   published. Never tag a `[skip ci]` commit.
    A tag or landing counts only a complete CI run on that exact commit, not a skipped run, a failed-only rerun or an in-place retry; `./dev ci verdict` is the one reader (ER-15; 2026-11-12). One retry is accepted: a job whose first attempt is a proven lost report, i.e. the attempt's own step records all say success, its own log has no `Failure - `/`Job failed` line and ends with the container clean-up, yet the job was marked failed (the runner's final report was lost); the reader reads that proof from the attempt and prints one `::notice::` line per job, and a failing, cancelled or missing step or an unreadable log still blocks (user decision 137, 2026-11-28). A job that failed with its log missing, or with its log and the server's step records both showing every step passed (runs 9502 and 9501: the work finished, the result or log was lost) is read through its own result record, the artifact `job-record-<job>-a<attempt>` that the `job-record` action (the last step of every graded job of ci.yml) uploads: a record whose job status and every recorded step are success counts as a proven lost report (one `::notice::` line; for the deciding run and a trial as well as for an earlier attempt), a record with a failing step is red, a record that is missing, expired or unreadable stays not measured, and a log that shows a failure is never overridden by a record (user decision 172, 2026-11-29; `ci_runs/job_record.rs`).

121. **Finish before you start** (user, 2026-12-17 and 2026-12-22; decisions 546, 547, 709, 909, 928 and 929; ER-1, ER-56). One item building, one in review,
    one landing; only planning runs ahead. Several agents may share the item: their side branches merge into its branch and never land
    alone. Building the item goes on while its finished parts are in review; a finished branch lands before a new item starts.
    A change of rule texts alone, which follows from a decision, lands the same day beside the item (roadmap 855 and 1703, 2026-12-24). *Why:* 43% of the branches came back with
    conflicts in trains bn to bt, and 7 or more builders ran about as many gates an hour as 3 or 4.

### Long operations and performance
10. **Every operation runs on a background thread or worker pool,** never on the UI thread, the Tauri main thread or an
    IPC handler's thread; commands return at once and report through job events.
11. **Live, phase-labelled progress from the first moment,** each phase on its own scale (a growing count when the total
    is unknown, never a static 0); progress values never go backwards; Cancel works in every phase and leaves state
    consistent (build new data, then swap).
12. **The UI never times out a running job;** it shows "Still working".
13. **Slow means two questions: more parallelism, or a cheaper operation** (merged 2026-11-12, user, with former rules 14,
    15 and 51; ER-20). Measure both, in every design and every performance review. (a) Parallel where it helps, bounded by
    the kind of work (CPU: cores−1 or the Performance setting; SSD I/O 4-8; HDD 1-2; network a few per host; memory-heavy
    by RAM), at a lowered priority that never starves (rule 52), with deterministic results. Multi-stage work is a pipeline:
    producers → bounded queue → workers, stage-specific thread counts, back-pressure, cancel across stages, per-stage
    progress; determinism by commit-time ordering. IDs: number only new items in sorted canonical relative path order;
    existing IDs never change; moved or renamed files are matched by path, then fingerprint. Hash while writing; never
    re-read a just-downloaded file. Large downloads are segmented (Range) only where measured slow and the host supports
    it, with per-host caps and 429 back-off. (b) Cheaper: less work per item, no repeated work, a cheaper algorithm or
    format, caching, batching, skipping. Thread counts and similar tunables are Settings values with an "Auto" default,
    validated in the engine, not constants. Every design or ADR with a long or bulk operation has a "Parallelism and cost"
    section. Results are recorded under rule 48.
    *Why:* Debrief's import was bound by 2 Tantivy writer threads and a single-threaded catalogue, and regex was 38% of parse
    time; these were found by accident, and should be found by design.
14. **Retired 2026-11-12 (user): merged into rule 13** (pipelines and ID ordering).
15. **Retired 2026-11-12 (user): merged into rule 13** (hash while writing; segmented downloads only where measured slow).
16. **Performance has budgets** (startup, import throughput, time to first event, query latency, scroll smoothness,
    memory) checked in the nightly benchmark workflow.

### User interface
17. **Every dialog is a real OS window** (owned by and centred on the main window, remembered size/position, Escape/Enter);
    modality is explicit per dialog (modal for confirmations, credentials, unsaved changes, pickers that feed the next step;
    modeless for tools kept open beside the work). A dialog window is sized by its kind's size mode (ADR 0043): decisions, forms and
    viewers follow their content (a viewer only grows), a tool keeps the size it was given; a user resize makes it manual for that
    opening. Menus, dropdowns, autocomplete and tooltips stay in-app.
18. **Panes lay out by container queries;** paths and file names truncate in the middle with the full value in a tooltip;
    no horizontal scroll at any width ≥ 320 px.
19. **A control that repairs X never depends on X;** every "X is not running" message has a working Repair button; never
    a message that points at the page it is shown on; an installable thing is never listed as "planned".
20. **Search finds identifiers however they are written** (parts, joins, separators, case, typos) and the AI resolves the
    user's words to concrete values before querying.
21. **Tunables are Settings, knowledge lists are TOML packs** (built-in + user `packs/`, parsed once with limits, never
    executing code, reloaded without a restart).
22. **Every user-facing image (icons, store and README screenshots, product UI passes) gets an independent review;** an
    ADR or plan diagram is checked by its author (narrowed 2026-11-12, user; ER-23). Every Paddock image or status change
    also refreshes the profile repo.

### Platform and release
23. **macOS bundles are ad-hoc sealed** (`signingIdentity: "-"`) and CI verifies them with `codesign --verify --deep
    --strict` on the .app and the DMG; release verification runs it on the published DMG. While ad-hoc, the hardened
    runtime is off (ad-hoc code under it cannot load vendor-signed libraries: "different Team IDs"); every bundled
    Mach-O carries the same TeamIdentifier, and CI starts every sidecar from the built app (`--self-test`). The hardened
    runtime comes back with a real signing identity.
24. **Services survive updates:** re-register once per version change (unregister → `launchctl bootout` → wait →
    register) and repair a stale registration automatically.
25. **Before tagging:** `cargo deny check advisories`, one CI build with bundles, the icon check, strip whitespace from
    signing secrets, and the release notes' First launch section (until the apps are signed).
26. **Process memory is measured as real memory per OS:** Linux PSS (`smaps_rollup`, skipping thread entries), macOS physical footprint (`ri_phys_footprint`), Windows private working set; never RSS. Caps, budgets and displays use this one measure from `paddock-proc`.

### Angular and SignalStore (approved 2026-10-23; reasons: [research](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/research/2026-10-angular-and-signalstore.md))
27. Zoneless only. No `zone.js` in any app, no `provideZoneChangeDetection`. Every component declares `changeDetection: ChangeDetectionStrategy.OnPush` explicitly (v22 defaults to it, but explicit survives a lint or a future default change); `Eager` requires a comment.
28. `effect()` is only for side effects on things outside the signal graph (DOM, IPC, storage, logging, charts). State derived from other state is `computed`, `linkedSignal` or `resource`. An effect that calls `.set()`/`patchState()` needs a one-line justification comment, and `untracked()` is allowed only around the side effect, not to hide a dependency.
29. Reads of signals in an async function or effect happen before the first `await`.
30. Request state is a status union (`idle | loading | loaded | error`) from one shared `withRequestStatus` feature, never separate `loading`/`error` flags.
31. A store is changed only through its own methods; `protectedState` stays on; no `patchState` outside the store file; store files are named `*.store.ts`.
32. Provide a store at the narrowest scope (route/component/dialog window); `providedIn: 'root'` only for app-wide singletons. A store injects at most two other stores; more means a missing facade or feature.
33. New code uses `inject()`, signal `input/model/output/viewChild`, `@if/@for/@switch` with `track`, standalone components, and `[class.x]` over `ngClass`.
34. Each OS window is its own Angular bootstrap with its own small provider set. The engine (Rust) is the single source of truth; windows share state by commands plus events and never by importing another window's store state. Dialog windows load only the providers they need.
35. Heavy, rarely used panels are lazy (`@defer` or `loadComponent`); every release records the initial chunk size and the budget is tightened to measured size plus 10%.
36. Prefer `resource`/`rxResource` for new read-only loading with cancellation; keep `withMethods` async for commands. Do not adopt `@Service`, `injectAsync` or the NgRx events plugin until documented stable.
37. New forms use Signal Forms; existing reactive forms stay until touched.
38. Tests: Vitest through the Angular unit-test builder, `await fixture.whenStable()`, store tests via `TestBed`; use CDK harnesses for Material/CDK widgets; each lifecycle effect gets a test that triggers the failure.
39. A shared store feature or component used by two apps lives in `paddock-ui`, not copied.

### Design (user, 2026-10-24)
40. **Recurring bugs mean a missing design rule.** When the same kind of bug shows up again (in one area, across dialogs,
    panes or apps), stop fixing instances: name the pattern, propose a redesign as an ADR that makes the class impossible
    or checked (a declared contract, one shared mechanism, a lint or test over every instance), and fix the instances
    through it. Until v1, check every batch of bug reports for such patterns.
    The coordinator proposes the redesign in the same reply that relays the report (a question to the user, or a start under
    an earlier approval), never ending a turn with an unproposed class (ER-21). Simpler first (2026-11-24): a repeat first asks whether the failing thing can be deleted or simplified, or common practice used; a new mechanism or ADR comes only when that cannot hold long term, and the proposal states what it removes. Before building anything, walk the necessity ladder (PRINCIPLES.md, KISS and YAGNI).
    Hooks that judge an agent's text (the recurring guard hook `.claude/hooks/recurring-guard.sh`, advisory) only warn; hooks
    that guard state (the cd guard, safe-remove) still block (user, 2026-11-12).
    A gate's "passed" is a value only the check can produce, and its tests show both a deleted check and a skipped gate fail (PRINCIPLES.md, robustness; 2026-11-12).

### Throughput (user, 2026-10-24)
41. **Scale parallel work to the machine.** The coordinator watches load and free disk continuously and keeps the
    machine busy but not overloaded: start another task only as rule 121 allows (one item building), and hold or stop
    when load stays high (log the load, free memory and disk; the operating system shares the machine, and no job or thread number is set by our tools, user decisions 624 and 651),
    use the shared build cache (`sccache`) and copy-on-write target folders, and never let tests crowd out a release.
    `./dev ci dispatch` waits for no run on a runner class (build decision 783, replacing the runner-busy guard of 2026-11-15 and the
    `runner-wait` action): each runner queues its jobs by its own capacity, and the dispatch log names the other runs in flight on the
    same class. The dispatcher and the cache lanes use no typed capacity (ER-24; no cap, user 2026-12-17).

### Sharing (user, 2026-10-24)
42. **Share first.** Before building anything in an app, check Paddock's shared crates and packages (crates/README.md,
    ui/README.md, docs/plans/) for it. If it exists, use it; if it is missing, generic, or another app has or will need the
    same thing (rule 39), build it in Paddock and consume the published version instead of writing an app copy. Every
    work brief includes this check; every app move and every few releases a survey looks for copies that drifted apart
    and turns them into shared work packages. App-specific domain logic stays in the app.
    A value that another module decides (a size, a threshold, a count, a layout verdict) is read from that module, by a
    call or an exported constant, and never re-typed. Reviews check for it (ER-22; user, 2026-11-17). *Why:* Debrief's
    Explorer width constant copied the layout plan's rule and caused a 920-934 px jump, and an earlier 51 px placeholder
    had copied the filter bar's height.

**Testing shared code (user, 2026-10-24)**
43. **Shared behaviour is tested once, in Paddock.** A shared crate or package carries the full tests of its behaviour
    (unit, robustness, fuzz, real-OS where it matters). An app tests only its wiring, through the shared contract tests
    (`paddock-e2e`, `paddock-testkit`, conformance), its own domain logic, and one real-app smoke per release. When an app
    adopts a shared package it deletes its own copy and the tests that duplicated it, and records test count and time
    before and after.

**Settings and images (user, 2026-10-27; ADRs 0016-0019, rule 40)**
44. **Every registered settings section has at least one setting,** checked by a test or lint over every section an
    app registers (engine `SettingsSection`s in `crates/paddock-settings/src/schema.rs` and each app's sections, and
    UI-only pages in the settings navigation). A status page with only buttons belongs elsewhere (Health, a Repair action,
    or the feature's own view), or gains its setting. A plugin fallback section that explains why its plugin is missing
    (Debrief's `unavailable()`) is exempt. Today Debrief's Video page (`@video`) has no setting and must move or gain one.
45. **Image viewers open in fit mode by default** (the whole image visible, never upscaled past 100 %), with 100 % and
    zoom as explicit choices; the viewer fits before its first paint rather than after measuring. A shared viewer in
    `paddock-ui` (rule 39) owns the default; `notes/image/note-image-view.ts` in Debrief starts at scale 1 and must adopt it.

**Large jobs (user, 2026-10-28; Debrief research note 2026-10-28)**
46. **No LLM for large jobs.** Work over many items (imports, catalogues, name tables, indexing, classification, tagging
    or summaries per item) uses deterministic rules, shipped TOML knowledge packs (rule 21) and static embeddings; an LLM
    is used only for bounded requests the user starts (a chat turn, a chosen range, an explicit "Suggest with AI" over a
    small selection), never automatically and never once per item. An exception (for example describing all frames of a
    video) needs an explicit confirmation that states the item count and the expected time. *Why:* a local model per item
    turns a cheap background task into hours of GPU and gigabytes of memory on the user's machine (Debrief 1.1 loaded an
    8 GB model to name 2,000 log names after every import), its answers change with the model and cannot be explained, and
    rules, packs and the logs' own metadata were measured as good or better for the same job.

### Components (user, 2026-10-28)
47. **Material first.** Use Angular Material components wherever one fits (tables, menus, tooltips, tabs, selects,
    toggles, chips, steppers, trees, progress, snack bars…), and Angular CDK for behaviour Material doesn't cover;
    hand-roll only what neither provides, with the reason in the component's doc comment. Material is themed through the
    `--pd-*` tokens (one shared theme), CSP-safe. *Why:* Material is widely used and tested; hand-rolled components cost
    bugs it already solves.

### Benchmarks (user, 2026-10-29)
48. **Every quoted benchmark run is recorded.** Any benchmark or performance number quoted anywhere is first recorded in
    the owning app's `docs/performance.md` (shared code: `docs/benchmarks.md`) as a results block in the template of
    [benchmarks.md](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/benchmarks.md), newest first. "Anywhere" means an ADR, research note, plan, CHANGELOG, commit message,
    pull request or lesson. The block gives date, commit, machine, load, build, synthetic corpus and generator, the exact
    command with env vars, the number and kind of runs, the numbers with the budget and verdict, and the memory measure
    (physical footprint, rule 26). The quoting document links to the block. A number without a block is not evidence for a
    decision or a budget. *Why:* results were scattered across ADRs, branches and expiring job logs, often without
    machine, load or build, so they could not be compared or reproduced, and stale numbers kept being quoted.

### Test isolation (user, 2026-10-29)
49. **Specs never wait a fixed number of event-loop turns and never leave a patch behind.** Specs of one bundle share a
    page (the Angular builder runs Vitest with `isolate: false`), so: (a) wait on the condition, never on a count of
    turns or timers: Debrief's `openDialog()` (`testing/helpers.ts`) waits
    with `vi.waitFor` for a lazily loaded dialog and fails when none opens; (b) an optional chain never performs a
    test's action (no `stack().at(-1)?.ref.close()`): a missing thing must fail the test; (c) a patch on a prototype is
    a `vi.spyOn`, put back by `restoreMocks` and by a global `afterEach(vi.restoreAllMocks)`, never an assignment,
    `Object.defineProperty` or `Object.assign` on it. C71 and C154 check (a), and C154 that faked timers are put back; the lint that
    was to check (b) and (c) went with the web tests (decision 938), so review does. *Why:* a fixed wait and a leaked patch each made a spec
    fail now and then, only in the full run
    ([lessons.md](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/lessons.md#test-isolation-debrief-2026-10-29)).
    (d) A wait or assertion over a set of elements requires the set to be non-empty, or names why empty is expected (an `every()`
    over nothing passes), and a layout check counts only when two reads agree (ER-12; 2026-11-16: Dyno's layout check passed on
    zero rows and failed 31 of 240 runs under the pinned clock).
    (e) A claim that a timing-sensitive spec passes or is stable states its runs, workers and engines (or OS). An e2e timing fix
    needs at least 20 runs per engine at 4 workers, or more when the measured failure rate requires it; a bare "N of N green" is
    rejected in review (ER-28, user, 2026-11-17). A speed claim made on a shared machine compares CPU time or interleaved A/B runs and states the load, never elapsed time alone (ER-28, user, 2026-11-24). *Why:* on 2026-11-16 a Debrief live-tail fix was reported "3 of 3" and was 3 of 7
    red, and "12 of 12" was 4 of 150 red (`fix/debrief-events-grid-live-tail`, `fix/debrief-live-tail-adr`).
    (f) New and changed Rust tests run 20 times each on Linux and on Windows before they land (`./dev ci run-test --new`, default 20), under load
    once `run-test` can add it; a test that cannot run on one of them says why in code. These runs come besides the one run of rule 50 (a). The
    nightly runs every test of `tools/paddock-dev` and `crates/` 10 times under load, and each race it finds is a fix item. Check: no check yet (no
    landing reads these runs, `run-test` adds no load and the nightly repeats nothing). Status: in force (user decision 873, 2026-12-22; decisions 848 and 851 of 2026-12-21).
    (g) A claim about how a CI runner behaves (busy, lost, slow, broken, without a tool) names the CI run and job it was read from; without them
    it is reworded or removed. Check: no check yet; review opens the run. Status: in force (user decision 873, 2026-12-22; decision 841 of 2026-12-21).

### CI economy (user, 2026-10-29)
50. **CI runs only what a change needs, once.**
    (a) At most one CI run per branch head. Before dispatching, cancel any queued run on the same branch with an older head.
    The branch's one run is the trial run: `./dev ci dispatch ci.yml --trial <branch>` merges the branch head onto the open train
    (origin/main when none is open) in its own clone, reports a conflict with its files instead of dispatching, and dispatches
    with `base` = the target's sha, so the one run sees the combined tree (ADR 0098 WP-4; report-only for the reviewer until
    its first green trial run is recorded in the ADR).
    (b) Do not dispatch while review fixes are pending. Dispatch once after the last fix, and do not re-dispatch just to
    refresh against main; merge main right before landing.
    (c) A branch already merged into another branch gets no CI of its own.
    (d) Docs-only changes land after the local conformance checks, without waiting for CI.
    (e) Branch runs use the affected plan (rule 3); the full gates run once on main or at release.
    (f) is free: the push check (ADR 0049 WP-1) was dropped on 2026-11-22 (user; amendment `0049-push-check-dropped-and-drift-2026-11-22.md`).
    (g) Before landing a branch (a merge into main), the integrator lints its commits locally:
    `node conformance/bin/paddock-conformance.mjs commit-lint --range origin/main..<branch>`. A push to main lints only what main
    itself gets (`--first-parent`), so this is where a branch's own subjects and trailers are checked; C23 is the backstop.
    (h) Local checks and CI overlap; a local failure cancels the run (ER-53). Before dispatch, run the fast static gates locally,
    in parallel, all at once (no number of rows is limited; the operating system shares the machine, user decision 652): `./dev check --pre-push` (the pre-push hook runs it): `cargo fmt --check`,
    clippy on the host and, for Windows, `cargo xwin clippy --target x86_64-pc-windows-msvc --workspace --all-targets -- -D warnings`
    (an import or helper used only by a unix-gated test is dead code there; ADR 0021, lessons.md "Windows-only assumptions in
    tests"), conformance with ci.yml's own list and the conformance tests (`cd conformance && npm test`, both on every push, ER-41;
    a flaky conformance test that blocks a push is fixed at once under ER-12, never skipped or bypassed, ER-39),
    commit-lint (rule 50g) and lockfiles with `--locked`; when a Cargo workspace
    has a changed file of its own, its Clippy on the host and (Windows) through xwin; Linux Clippy is CI's Linux job, since no VM or container starts on this Mac (user 2026-11-26, rule 101). A gate that cannot run (no
    cargo-xwin) is "not measured", exit 6, never a pass. It checks every commit the remote
    lacks (`git rev-list <tip> --not --remotes`), measured from the nearest commit of the remote the push contains (the header says
    which and why; never a local branch); no total limits it, each row has its own cap (ADR 0102, amendment of 2026-11-21). Lint and type-check of the touched
    TS files stay by hand until WP-3. Then dispatch with `./dev`
    and, at the same time, run the slower local checks in parallel: the affected host tests (`tests <ws>`, macOS; the Linux tests are
    CI's Linux jobs, user 2026-11-26) and timing-sensitive tests under load. A developer's push runs the fast rows and no host test (user decision 550,
    2026-12-17; before it, decision 323 started them detached): CI runs them on the landing commit, and the push prints which tests it did not run and the command that
    runs them (AGENTS.md, "A developer's push runs the fast rows"). In the train: `./dev check --pre-push --member-gate --set fast` first, then `./dev ci dispatch`
    (prints `run <id>`); `--set slow --cancel-ci-run <id>` may still run the host tests beside it and cancels that run at once through `./dev ci cancel <id>` (the run's own
    cancel URL, never the newest run). The landing (ER-49) needs the complete green CI run on the same commit alone: `./dev ci landing-held --sha <sha>` (exit 0 landable, 5 refused,
    6 not held: an unfinished or unreadable run is not held, ER-33). Set no job or thread numbers: tools use their own defaults (user decision 652). Fix every failure and push once;
    this cancel needs no further approval. (a) and (b) still hold.
    (i) After a CI run fails, each fix round reruns only what failed in the last run: the failed jobs, and inside them only
    the failed tests (nextest or vitest filter) where the job's runner supports it. Jobs and tests that passed aren't rerun
    during fix rounds. Dispatch `ci.yml` (workflow_dispatch) with the input `base` = the commit CI last tested, not main; use
    "rerun failed jobs" on the same commit (`POST /api/v1/repos/{owner}/{repo}/actions/runs/{run}/rerun-failed-jobs`) only to
    retry a suspected flake, never to turn red green (ER-12). When every round is green, run the full affected plan against
    main once on the final tree (ER-8); that run catches anything a fix broke elsewhere. Then land. Nothing lands without that
    full green run. `ci.yml` and `debrief.yml` take this as the dispatch input `since_run` = the failed run's number (`./dev
    plan --since-run <id>` shows the plan; a full `debrief.yml` run's failures also need `bundles: true`); the full run before
    landing (ER-10) is a plain dispatch without `since_run`.
    *Why:* CI runners are the scarcest resource, and every wasted run delays a release.
    (j) Every merge into a train or integration branch runs at merge time the checks that fail only on combined code (workspace-hack, publish dry run, conformance), not first in the full run (ER-8; 2026-11-12).
    (k) The member gate (ADR 0098): the integrator runs `./dev merge check --gates <merge>` after each member's merge, which runs
    the fast gates of `./dev check --pre-push` on the combined tree with `--base <merge>^1`. A member that fails them is taken
    out (the train is reset to `<merge>^1` in the integrator's own worktree) and sent back to its author with the failing
    rows; it is not fixed on the train. The gate is report-only (printed, exit unchanged) until its first green run on a real
    train is recorded in ADR 0098, and sends members back from then on. For a failed train run, `./dev ci triage <run> --members
    <train-base>` names the members whose change reaches each new failure (the queue's own rule). The member gate also runs the touched
    workspaces' nextest `ci` profile on macOS and their OS-conditional code in the Linux CI container (user, 2026-11-25); the full
    suite stays once per train.
    The train's sequence (user, 2026-11-16): (1) each member's one short review runs at the same time as the train's CI, not
    before the merge; a P1 cancels the train's run and pulls the member, so a review never delays a green train. (2) The next
    train is assembled during the current train's CI: its integrator merges members on top of the running train's head, runs
    all local gates, and re-merges the running train's final head when it lands, so the next CI starts at once. (3) The
    train dispatches an app's release gate only when the plan marks it (rule 54 (a2)), and with `gates=false` for an app the counting
    full `ci.yml` run has tested; the demos have no installers (rule 54 (a6)); landing needs both green (rule 54 (a3)).
    (4) A test that fails and then passes on its one retry (FLAKY) blocks the landing only when the train's change touches the test
    itself or the source it exercises (its feature or module: the files it drives, not any file of the same app package or crate;
    ER-12, user, 2026-11-19; decision 95, user, 2026-11-26: the reader judges it by the Cargo package of the test and the planner's Cargo graph,
    a lockfile touching only the packages whose resolved dependencies changed, and no stricter reading stands in for it; decision 173, user, 2026-11-29: a workflow, action or CI script the planner read at its two revisions says how jobs run, never what a test exercises, so it touches no package; a Rust build input, a UI file or a global file still touches every test of its project). Otherwise the landing goes ahead: the flake is recorded with its log as a
    fix item and fixed in the next train or batch, with a failing reproduction first (rule 5). A test that fails both tries always
    blocks, and a retry never turns the run itself green: the report still marks it FLAKY. *Why (ER-12):* on 2026-11-16 two old
    races in unchanged shared crates (run 8174: `paddock-ipc` endings, plugin-host ETXTBSY) held train 12 for hours. *Why:* release gates cost about 77 minutes of the Mac runner
    on train 12 (runs 8164, 8165, 8167, 8169); the review before the merge and the serial assembly after the green run were
    waits with nothing running (their minutes are not yet measured; the landing report records them from the next train).
    The gate that decides on a branch runs on the same kind of machine as CI (the real runners, as merge queues and merge trains
    do); a run on another architecture, under emulation or as another user counts only as not measured, or as a finding only when
    compared with the base's own result on that machine (ER-53; 2026-11-16: the Windows-on-Arm VM and an amd64 container failed 22
    paddock-dev tests on a base the real runner passed).
    A member the train pulled out with a revert keeps its work when its author catches up: before `git merge <train>`, run
    `./dev merge sync-member <train>` (read-only); it prints a `git revert <sha>` for each live train revert of a merge of this
    member's own branch, to run after the merge (git's howto "revert a faulty merge": a plain merge of the train would delete the
    member's work again, as the revert is the newer change; three times, the last c156ba72a), and warns about reverts of other
    branches' merges the member holds (re-base on the train, or land that branch first). The merge check's `--write-reverted
    <file>` then writes the `Reverted:` lines of that re-land for the train side, only for a path with no other finding that the
    target has not changed since the revert; every other finding stays a person's. `./dev merge check` also warns, report-only
    (ER-41), about a member that does not contain the train's base (the newest commit of its base line the train has merged: the
    second parent of the newest re-merge of an earlier train on the train's own first-parent line, else main's merge base); other
    members merged ahead of it are not required.
    **git_env (ER-47 policy).** paddock-dev starts every git through `git_env::git`, which removes the variables that select a
    repository (`GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`, `GIT_COMMON_DIR`, `GIT_OBJECT_DIRECTORY` and the rest of
    `GIT_REPO_VARS`) because the tool always names its repository with `git -C <folder>`: git sets `GIT_DIR` for a hook, and it
    would otherwise override that folder. Everything else is inherited. A user's deliberate `GIT_DIR` therefore has no effect on
    paddock-dev: point it at a repository with `--root` or the current folder. A source test refuses a bare `command("git")`.

### Performance analysis (user, 2026-10-29)
51. **Retired 2026-11-12 (user): merged into rule 13** (more parallelism, or a cheaper operation).

### Thread priority (user, 2026-10-30)
52. **Work a person waits for never runs at an OS's starvable background level.** Starvable levels: on macOS QoS
    `BACKGROUND`, process background (`PRIO_DARWIN_BG`, `taskpolicy -b`, `-c background` or `-c maintenance`) and
    throttled I/O (`IOPOL_THROTTLE`, `taskpolicy -d throttle`); on Windows `THREAD_MODE_BACKGROUND_BEGIN`,
    `PROCESS_MODE_BACKGROUND_BEGIN` (both also drop I/O and memory priority to the lowest), `IDLE_PRIORITY_CLASS`,
    `THREAD_PRIORITY_IDLE` and EcoQoS (`ProcessPowerThrottling` / `ThreadPowerThrottling` execution speed); on Linux
    `SCHED_IDLE` (`chrt --idle`) and the idle I/O class (`IOPRIO_CLASS_IDLE`, `ionice -c3`). The same levels set for a
    whole service count too: launchd `ProcessType` `Background` (and `Adaptive` when the service has no XPC
    `MachServices` to raise it), `LowPriorityIO` or `LowPriorityBackgroundIO` `true`, systemd `CPUSchedulingPolicy=idle`
    and `IOSchedulingClass=idle`. Every other thread has a role. **Live** work is what a person waits on within a
    deadline or for a screen to fill: requests, probes with a deadline, a sampler behind a live view, a page refresh.
    **Bulk** work is long work that shows progress and can be cancelled: walks, scans, compaction, exports. Bulk work
    runs at the gentle level: `QOS_CLASS_UTILITY` on macOS, nice 10 (with best-effort I/O) on Linux,
    `THREAD_PRIORITY_BELOW_NORMAL` on Windows (Debrief's `debrief_core::threads::lower_priority`; family ADR 0020's
    `Background` class); a busy machine slows it, and on Windows it accepts stalls of seconds. A thread holding a lock
    that live work waits on is live, or must not hold the lock across slow work. Live work may use the
    gentle level on macOS and Linux, whose schedulers share the CPU by weight, but stays at `THREAD_PRIORITY_NORMAL` on
    Windows: Windows always runs a ready thread of a higher priority before a lower one
    ([Scheduling Priorities](https://learn.microsoft.com/en-us/windows/win32/procthread/scheduling-priorities)), its
    dynamic boosts are for foreground windows, input and finished waits
    ([Priority Boosts](https://learn.microsoft.com/en-us/windows/win32/procthread/priority-boosts)), and its
    anti-starvation boost for a ready thread that has not run comes only after seconds (Windows Internals; Microsoft
    Learn's [Priority Inversion](https://learn.microsoft.com/en-us/windows/win32/procthread/priority-inversion) page now
    describes AutoBoost for lock owners instead). A starvable level is only for work nobody waits on (ADR 0020's `Idle`
    class), and each use says why with a `conformance: background-qos — <why nobody waits on it>` comment (check C54). (`THREAD_PRIORITY_LOWEST` is not on the list, but like `BELOW_NORMAL` it waits behind busy
    normal threads, so it is for bulk work only; `THREAD_PRIORITY_IDLE` sits below all of the dynamic band.) *Why:* at
    these levels a thread gets the CPU or the disk only after all other work at higher levels, for as long as there is
    any (macOS `BACKGROUND` also keeps it to the efficiency cores), so a caller waiting on it waits as long as the
    machine is busy. Debrief's mining pool ran in QoS `BACKGROUND`, and on the loaded CI Mac `debrief report` waited
    minutes for its analyses and timed out (Debrief ADR 0052, amended 2026-10-30; lessons 2026-10-30). On the Windows CI
    runner Dyno's sampler and counters listing, lowered to `BELOW_NORMAL`, did not run for seconds while tests filled the
    cores (CI runs 7166 and 7168; lessons 2026-10-30).

### Process identity (user, 2026-10-30)
53. **Never act on a reusable OS name read earlier.** A process id, a port or a temp path read earlier may name something
    else by the time it is used. Hold the thing itself (a process handle, a job object, a bound listener, an open file)
    or verify its identity immediately before acting (for a process: its pid plus its start time,
    `paddock_proc::ProcessId`). A tree is followed by age (a child never started before its parent) or by job
    membership, never by parent pids alone. Kills go through `paddock_proc` (`kill_tree`, `end`, `ask`, `terminate`,
    `Supervised`). Clippy's `disallowed-methods` (lint/clippy.toml: `libc::kill`, `libc::killpg`, nix's `kill`/`killpg`,
    sysinfo's `Process::kill`/`kill_with`) and conformance check C53 (`taskkill`, kill commands, `Stop-Process`,
    `TerminateProcess`, `TerminateJobObject`, open ADR 0033 follow-ups) enforce it; for an agent's own Bash commands the
    blocking hook `.claude/hooks/kill-guard.sh` does, once it is wired in the main checkout's `.claude/settings.json` (`pkill`,
    `killall`, `fuser -k`, `xargs kill` and a `kill` of a pid it cannot prove is the agent's own are refused). ADR
    [0033](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/adr/0033-processes-by-identity-never-by-a-bare-pid.md); ADR [0023](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/adr/0023-tests-never-free-a-port-they-probe.md)
    is the same rule for ports.
    A discovery file, a file that names a pid or a port (Dyno's `agent.json`), is only a hint: act on it only after a held
    lock or a live connection proves the process is there, and remove it only if it is still the same file (same pid and
    start time), never because it was the file read earlier.
    *Why:* Windows hands a freed pid on at once. `kill_tree` killed the pids of a stale snapshot, which can end another
    test's Chrome helper; the same mistake was in four shapes in five apps. (It was suspected of causing the Windows
    `ERR_ABORTED` failures; the suspected cause was disproved by run 7158; the flake has another cause, ADR 0033 WP-4.)
    Dyno's stale `agent.json` made the app say "Agent stopped" and loop on exit 3 for a process that was gone or replaced
    ([lessons.md](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/lessons.md#a-discovery-file-is-a-hint-never-proof-2026-10-30-dyno)).

### Release path (user, 2026-10-30)
54. **Every change that touches an app's release path builds that app's installers before it lands on main, once per
    train or batch that touches it (user, 2026-11-12), not once per branch.** The release path is the release workflow,
    the shared app-release workflow, the bundle and prepare steps, the Tauri config and the app's imports of shared
    packages.
    (a0) Narrowed (user, 2026-11-23): a check a release job runs (a `run:` step: the release preflight, a conformance check or
    a check script) is not the release path. A change that reaches only such a step selects the app's smoke set and its
    `checks` phase, not the installers (ADR 0117's `gate` reach; `docs/repo-graph.toml` `[ci] release_gate_phases`). The
    installers stay for the bundle, sign, notarise and publish steps (the steps that use an action), the app's code, the
    Tauri config and tags. A smoke run never counts as a complete verdict. Rule 87 points here.
    (a) The batch dispatches `<app>-release.yml` with gates on and the installers (bundle) built; passing tests alone is
    not enough.
    (a2) A train dispatches an app's release gate only when the plan (`./dev plan`, over the train's
    diff against main) marks that app's release workflow or release path (user, 2026-11-16). Otherwise it skips the gate and
    records the plan output in the landing report. The counting full `ci.yml` run always runs. This is also how rule 50's train
    sequence reads. *Why:* each unaffected release gate cost up to 34 minutes of the single Mac runner per train (train 12:
    runs 8164, 8165, 8167, 8169, about 77 minutes in total).
    (a3) (decision 509, 2026-12-17; the demos have no release workflow, (a6)) Any other
    app whose tests the counting full `ci.yml` run of the exact commit has run (a4) gets its release gate with `gates=false`: it builds
    and checks the installers, which is what rule 54 needs, and does not rerun the tests `ci.yml` runs on that sha. A product keeps
    `gates=true` until that run has finished, an active one too. `./dev ci landing-held` needs **both** on that exact commit (ER-49; the
    slow rows of this Mac are not read since decision 550): the complete green `ci.yml` run, whose declared scope shows the app's legs ran
    (`verdict::apps_tested_by`), and the green or accepted rule 54 record; either red refuses, either missing or unfinished is not held,
    and a gates-off record of an app the counting run did not test is not held. Any other app gets `gates=true`. Checked 2026-11-16 in
    the workflows: in `dyno-`, `pitwall-`, `pitcrew-` and `spotter-release.yml` the `installers` job does not need the `gates` job, and
    calls `app-release.yml` with the same inputs either way, so the bundle check, the Windows bundle and installer checks and the macOS
    verify (sidecars started with `--version`) run with `gates=false`. The version and notes checks of `app-release.yml` run only on a
    tag, so a dispatch never ran them with `gates` on or off. *Why:* each release gate repeated the tests of the same commit's counting run.
    (a4) (user decision 382, 2026-12-11) The train's counting full `ci.yml` run tests the apps the train reaches, an inactive one
    included: the planner switches on, for a landing run (`train/*` ref with `PLAN_LANDING_BASE`), every inactive app the diff
    reaches, as a member's apps-on trial does (decision 306). A rule 54 record of such an app with `gates=false` (installers only)
    is then held by `landing-held`, because its tests are the counting run's: the run's declared scope names its `app <app> (...)`
    legs, and the landing verdict has checked that they ran. An app whose tests did not run in that run (no leg in the scope, the
    scope unreadable, no token) is not held with gates off; `./dev ci rule54` defaults to gates off only for apps the counting run
    tested, and `--gates` forces them on. There are no WebKit legs since decision 938 of 2026-12-23; a release
    workflow's manual dispatch (a rule 54 run) builds installers and leaves the testing to the train's run (user decision 382, 2026-12-11).
    (a6) **The demos' installers are no longer built (23 December 2026: the move to GPUI).** It replaces decision 784 (e): the `bundle` job of
    `ci.yml`, its action and script, the demos' release workflows and the run's installer record are gone, and no landing asks for a demo's
    installers. Their source stays under `apps/`. `phase_apps` in [docs/ci-rule54.toml](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/ci-rule54.toml) is empty, so while the foundation
    phase is set rule 54 asks no app; the products' installers, release workflows and tags are unchanged.
    (a5) **The foundation phase (user decisions 431 and 432, 2026-12-16).** While `phase = "foundation"` is set in
    [docs/ci-rule54.toml](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/ci-rule54.toml) (the one switch; remove its keys to ask the full rule again), a train's and a member's rule 54 asks
    no app; the product apps' gates run once a week on main while they are inactive (decision 892 of 2026-12-22; `weekly-apps.yml`, a
    failure there is a fix item of the app) and in the nightly while they are active (decision 410: a red one then stops the line). While the phase is set, a landing run switches on only the phase's apps among the inactive apps it reaches, so (a4)
    applies to the demos alone and the products' legs run in the nightly while active, else in the weekly run (user decision 508, 2026-12-17; `::notice::landing run: <app> is not
    switched on`). **A product tag still needs a full rule 54 on its exact commit** (`./dev ci rule54 --apps <app>`). An inactive app's declared
    security tests run in the push and member gates when a shared input they read changes (user decision 447; BUILT(leg) does not count as built;
    it widens decision 270's text-audit mechanism). The ADRs that assumed a product release build per train or member are named in
    [the amendment](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/adr/amendments/rule-54-foundation-phase-2026-12-16.md); what they decided is unchanged.
    (b) Partly enforced: the ci-actions test (added on fix/dyno-bundle-ui) checks that every release workflow whose app
    imports `@decryp7/paddock-ui` builds the UI.
    (c) Amendment of 2026-11-09 (ADR 0080 D13, accepted by the user): the release workflow dispatched for this rule
    skips its gates only when a green `ci.yml` run on the same commit covered every gate it would run, compared job by
    job (the affected plan and ADR 0080 D12 can leave legs out of `ci.yml`, and the release workflow then runs those
    legs, rule 71); the installers are always built.
    *Why:* Dyno's release workflow had no `prepare: npm run build -w ui`. Tests passed, but every installer build failed
    on a clean runner; a leftover `ui/dist` had hidden it.

### Copies (user, 2026-10-31; ADR 0034, rule 40)
55. **One implementation per mechanism; copies are registered and fixed together** (no trailers since 2026-11-12, user;
    the register is a to-do list). A mechanism that exists more than once (a shared crate or package and an app's copy,
    or two apps' copies) is listed in `docs/known-copies.toml` with its canonical implementation and, for each copy, the
    app that deletes it and the tag by which it is gone.
    (a) A change that touches one member of a listed mechanism (its non-test source) makes the same change in every
    other copy and in a built canonical, each with its own failing test first (rule 11), or names the copy it skipped,
    and why, in the commit body. Hand-written plugin wiring (`kind = "wiring"`) is held to its delete-by tag only.
    (b) A shared-code freeze (rule 1) does not freeze fixes to a listed mechanism: the fix lands in the canonical
    implementation and every copy in the same change. The shared API stays frozen.
    (c) A new copy is allowed only with its register entry, a delete-by tag and the reason, in the same change. An entry
    leaves the register with its copy's files.
    (d) A copy whose delete-by tag is reached is reported as a warning; it no longer blocks a tag (user, 2026-11-11: the
    register is a to-do list). A delete-by date moves to a later release line (a higher major or minor version) only
    with the user's approval, with the reason in the commit body.
    (e) C58 checks the register, not a change: no mechanism id is there twice, every path of a built canonical and every copy still has a
    file, a delete-by tag has the form of its owner's release tags, and a file with the marker that a mechanism declares is its canonical
    or a registered copy. A reached delete-by tag is a warning, everything else an error. **What no check sees, the reviewer looks for:** a change
    that touches one copy and not the others (the check of ADR 0034 WP-1 for this was never built), a new copy without a marker or an
    entry (no mechanism declares a marker today, so that is every new copy), and a delete-by date that moved without the user's approval. The two copies of the `reland-rule` mechanism,
    `merge_check::reland` and `conformance/src/commit-lint.mjs`, are tested against one case file.
    *Why:* launchd's job report existed four times. The shared one already skipped nested blocks; Dyno's copy did not
    and replaced its healthy agent at every login (Dyno 1.0 blocker B4). The Windows network-sandbox fix of the browser
    driver sat in the one copy no app used, and the EBADF fix had to be made in two IPC endpoints.

### Release checks (user, 2026-11-05; ER-33)
71. **Retired 2026-11-12 (user): merged into ER-33** (a release check counts only if its precondition was verified and its probe has shown it can see the thing; otherwise `not measured`).
    Every new check, gate, test assertion over a signal, and shared wait helper lands with a positive control: a test that
    removes or hides the thing it watches (the signal, element, attribute or job step) and shows it goes red. A review
    rejects one that has none (ER-33, user, 2026-11-17).
72. **No shipped Paddock process uses the macOS Keychain.** On macOS, no app, agent, helper, service or CLI that a release ships calls a Keychain
    item or keychain-file API, or runs a `security` subcommand that touches a keychain; its secrets live in owner-only files. Linking
    `Security.framework` for TLS trust is allowed. C99 checks it (ADR 0057). It stays when the apps get a
    signature of their own (user, 28 December 2026). *Why:* files work on every system, are built and tested, and one rule is simpler. Without a lasting
    signature each update also loses silent access to its own items, and a blocked call waits with no time limit and no window.

### Design decisions (user, 2026-11-11; ER-37)
76. **Measure a design against common practice before paying for it.** Before an ADR or design is accepted, it states how
    comparable, well-known software handles the same problem (for example Visual Studio, VS Code, Chrome, Docker, Homebrew,
    git, the OS vendor's own tools) and what the platform vendor documents as the standard (Microsoft, Apple, Linux
    distributions), with sources. It then states the cost in agent-days, set against that baseline. A design that goes
    beyond common practice says why this project needs more, and the cheaper common-practice option is always offered as a
    decision. Personal, single-user tools default to common practice.
    A design, mechanism or fix costing more than 1 agent-day beyond the common-practice option needs the user's yes, with
    both costs shown; a standing "build everything" OK does not cover it. Each release plan states its budget in raw
    agent-days when its scope is agreed, and growth beyond 20% goes back to the user. Each release gets one cut review, at
    scope freeze, by one reviewer, against this rule (ER-37, amended 2026-11-12). One in, one out (2026-11-24): a new check, register, hook, gate or ADR mechanism removes or replaces something of similar cost, or names a recurring real failure and the comparison; a proposal states what it adds and removes.
    *Why:* on 2026-11-11 a 23-31-day elevated-helper design for Debrief went through four review rounds before the user
    compared it with Visual Studio and VS Code and chose a half-day risk warning instead; several accepted process ADRs
    (signed approvals, decision registers, extra gates) were then cut as more than a personal tool needs.
    On 2026-11-12 a cut review found Debrief 1.2 grown to about 656 raw days and Pitcrew's 1-2 day caller check in its 8th
    review round.

### Privileged services (user, 2026-11-11; ER-38)
77. **Privileged services check the caller.** A service or helper that runs as administrator, root or SYSTEM authorises
    every request that changes something by the caller's identity, read from the OS (pipe client token, peer
    credentials), not by the pipe or socket ACL alone. A request that changes what runs elevated (a program path, a
    folder, a setting the elevated side acts on) needs an administrator caller. Read-only requests may take any local
    user the ACL lets in. Elevation the user chooses with a click (Run or Restart as administrator) needs only a clear
    risk warning, as tools such as Visual Studio and VS Code allow elevation with no further controls (they mark the
    window as Administrator). User-chosen elevation is governed by this rule, not rule 75.
    *Why:* on 2026-11-11 a survey found that Pitcrew's LocalSystem service (shipped in pitcrew-v1.0.1) starts any program
    a same-user process names over its pipe, with no prompt, because ADR 0004 authorised by the pipe ACL alone. Dyno's
    helper already checks the caller per connection. The user chose "warn and accept" for click-to-elevate and a caller
    check for no-click paths.

### Release builds (user, 2026-11-10 and 2026-11-12; ADR 0085)
78. **A tag run reads no state that a non-tag run can write.** It builds from folders it creates, without a compile cache,
    with signing keys only after the install step, and with bundler tools fetched from pinned URLs and SHA-256 values; a
    check fails it otherwise. The real updater key reaches a step only on the app's release tag (`refs/tags/<app>-v`), and
    inside it `tauri build` and the pre-sign `sign` process (Dyno's macOS helper) only, in their environment, never in a command line, `npm ci`, a prepare command or the app's
    `beforeBuildCommand`; a dispatch, nightly or branch run signs with a throw-away key made in the job, and a tag never
    does. Enforced today, and nothing more:
    (a) `conformance/ci/updater-key.sh`: in CI it fails a private key on a run that is not a tag, and a tag that has the
    public key but no private key; it hands the key to `tauri build` by `export` and `exec` only.
    (b) `conformance/test/updater-key-tags.test.mjs`: every workflow step gates the key with the release tag prefix, Debrief's
    bundle step takes the key before any `npm ci`, and the bundle jobs of `app-release.yml` and `debrief.yml` skip the kept
    npm and Angular caches and Debrief's kept Windows `node_modules` on a tag (`conformance/ci/tag-node-caches.sh`).
    (c) `conformance/ci/before-build.mjs`: the `beforeBuildCommand` runs before `tauri build` without the key, and `tauri build`
    gets it emptied; a `beforeBundleCommand` is refused.
    (d) `conformance/ci/tauri-tools.mjs`: every tool Tauri would download for an NSIS or AppImage bundle is pinned, a tag
    reads no kept tool cache, and `check` fails a tag on any unpinned or changed file in `<build folder>/.tauri`.
    (e) `conformance/release/updater-key-check.mjs` (every `.sig` verifies against the build's one public key) and, on a tag,
    `check-per-machine-installer.mjs` (`paddock-setup.exe`'s `key_fingerprint` is that key).
    Not yet enforced: the build folder, `CARGO_HOME`, the compile cache, the kept clone of a host runner and cargo build
    scripts that still run with the key inside `tauri build`; they follow with release mode (ADR 0085 WP-1 to WP-3).
    *Why:* on 2026-11-10 synthetic experiments showed that a branch run can poison what a later tag run reads (an sccache
    entry, a kept build folder, the cargo registry), and every rule 54 dispatch had given the updater key to `npm ci`
    (`tauri-bundle.sh:55`), so every install script of every branch could read the key that signs updates.

### Declared data (user, 2026-11-13; ADR 0098)
79. **Tests read declared data through its accessor** (ER-42). A test, lint list or registry entry that needs data another part of the
    repository declares (a workflow's command line, a manifest's dependencies, a register's rows, where a file lives) reads it
    through the one accessor that owns that data (`ci_run::contract::conformance_args`, `cargo metadata`, the register's parser, a
    constant the owning module exports), never by grepping or slicing that file's text. A source audit that must read another
    crate's code names the file through a path the owner exports and ends its span at an item boundary, not at a comment it
    remembers. A hand list that must equal generated data (a tool's `inputs.txt`) is generated, or its test prints the
    regenerate command (ER-40). Not linted: review and the train's test run cover it (the check that flagged a regular expression
    over `.gitea/workflows/*.yml` was dropped on 2026-11-25: its report-only phase found only fixture text).
    *Why:* on train 8 (2026-11-13) eight fixes after the merges were combination failures; `bddd2947c` was a second reader of
    data that already had an accessor (`./dev ci conformance-args` now), `0308201b4` a span ended at a comment the author
    remembered, `11c365fc4` a path into another area's layout, `be69a31f6` a hand list that had to equal `cargo metadata`.

### Waiting, fixes, checks, lists and environments (user, 2026-11-15 and 2026-11-16; ER-43 to ER-47)
Status is as of train 14 planning: "planned" is not built, "in progress" is on a branch. Rules 80 to 84 map the engineering rules to Paddock's mechanisms.
80. **A waiter never holds the capacity the work it waits for needs** (ER-43). Paddock: `./dev wait` takes no lock that the awaited work needs; the waiter guard (duplicate waits, grep polling) and the scheduled-runs-yield rule follow. Status: planned, train 14.
81. **A complete fix, not a quick one** (ER-44). The principle (user, 2026-11-24): the minimum simplest complete fix, and a redesign only if it is necessary for the long term; rules 76, 83 and ER-21, ER-36, ER-41 enforce it. A review's or incident's cause, its fix and its copies in `docs/known-copies.toml` (rule 55) land in one round; ask the user only above 1 agent-day beyond common practice (rule 76). Status: in force.
82. **Checks have no side effects** (ER-45). Paddock: launcher probes and `setup-rust` set `RUSTUP_AUTO_INSTALL=0`, shell checks print the cause before exiting under `set -e`, and a check's positive control runs on in-memory data . Container runs go through `tools/linux-container.sh` only (ER-14); tests use `StandIn` programs, never installed apps or `~/.rustup`. Status: in progress, train 14.
83. **Lists only shrink; goldens hold no machine** (ER-41). Each list of exceptions is compared with main, and an entry more is an error until the
    user has recorded it (`[[register_growth]]` in docs/gates.toml; the finding prints the line). **Undoing a landing** is no growth in the
    lists of C53, C131, C173, C186 and C202, when each commit undoes one commit of main exactly and the entry stood on main before (the finding says how to undo;
    `check::undone`). It needs the user all the same in every other list: in C155 (approvals), C195 (npm packages with known holes) and the lists of rights, because an undo never brings a right back by itself; in
    the lists of the JavaScript checks (C30, C71, C104, C115, C135), of docs/gates.toml (C100) and of a test, because they can't tell an undo; and when a commit changed a file that has another name
    since. CI can't know what stood on main, so the landing's own run of `conformance` judges that, and a push to main by hand runs it too. Goldens are normalised (uid,
    names, paths, sizes), and the e2e suites use the fixed clock.
84. **Children inherit the environment** (ER-47). Paddock: production children inherit: `paddock_proc::clean_env` keeps its kept list and every restricting variable the caller has, as the caller has it. `TestCommand` is an allow-list on purpose (ADR 0100): it clears only through `paddock_env::clear_env_pinned_from` and keeps a restricting variable only in a restricting value (a developer's `PADDOCK_DEV_DOWNLOAD=1` is dropped), and sets `RUSTUP_AUTO_INSTALL=0` when the caller's value does not restrict. Clearing needs a named policy with a kept list and never strips a restricting value. The restricting variables are the one typed list `paddock_env::RESTRICTING` (`RUSTUP_AUTO_INSTALL=0`, `CARGO_NET_OFFLINE=true|1`, `PADDOCK_DEV_DOWNLOAD=0`, `PADDOCK_TOOLCHAIN_FAILED=1`), and the only function that clears a child's environment is `paddock_env::clear_env_from` and its pinned twin: Clippy forbids `Command::env_clear` elsewhere (ADR 0100, ER-47 section). Status: in progress, train 14.

Amendments of the same date, no new number: the member gate runs each member's affected tests before it joins a train (ER-9): the full nextest `ci` profile of every touched Cargo workspace on macOS, its reached OS-conditional code (the `hostTests` placement derived from the code) also in the Linux CI container, and the guardian's acting tests as uid 65534 when the guardian changed; Windows tests run only on CI's own runner, with no separate Windows member check (ER-52, 2026-11-24; user, 2026-11-25); agents start on the 15-minute load and CPU idle, count container runs and run at most 5 builders while containers run (ER-24); agents never start the user's installed apps or touch `~/.rustup` and `~/.cargo` (ER-14).

### Bulk APIs (user, 2026-11-18; ER-20, PRINCIPLES "Bulk APIs")
85. **Bulk APIs: one call for many items** (ER-20; PRINCIPLES "Bulk APIs"; ADR 0108). A function, Tauri command, port method, IPC message or HTTP endpoint that works on items takes many at once (a slice, an iterator, a stream) and returns a result per item, so a caller with N items makes one call; a single-item form, where one is needed, is a thin wrapper over the bulk one; one bad item does not fail the batch unless the operation is atomic by design; large inputs are chunked or paged (ADR 0018, bounded loading). Work over many items is one bulk call or one long-lived process or connection: one SQL statement or one transaction, one bulk IPC request, one `git cat-file --batch` reader instead of a git start per object, an in-process library. A loop that calls a command, port, process, query or endpoint per item is a review finding unless the code says why (`// per-item: <reason>`). A command's count of process starts, statements or invokes is a budget a test guards: each bulk command lands with a test that N items cost at most K, failing first with the per-item code. Status: rule and review line in force; the shared batch git reader (`crates/paddock-git`) and the stdin-taking bounded run in paddock-proc in progress on `perf/git-heavy-tests-2`; the counting seams, the per-item result type (ADR 0108). *Why:* on 2026-11-18 a git start cost about 45 ms on the Windows runner against about 6 ms on the Mac and the merge check started 33 to 75 gits per check (train 14); the inventory of that day found 65 more places across every app, the shared crates and the dev tools (docs/research/2026-11-18-bulk-api-inventory.md), after six earlier instances fixed one by one (ADR 0108).
97. **Start, hold, watch, end** (ER-51; ADR [0112](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/adr/0112-job-owns-its-processes.md)). Whoever starts a process, a CI run, a container or a slot keeps the handle the start gave back (`paddock_proc::ProcessId`, the run id, the container id, the holder token), waits on it with a bound and ends it through it; nothing is found again by name or by search (`pgrep`, `pkill`, `ps | grep`, "the newest run"). Every Paddock CI job is a fixture: the shared job action `./.gitea/actions/job` prepares (health, slot, the job's process ledger, the job's one folder for temp, logs and outputs) and its post step cleans up on success, failure and cancel (ends the ledger's processes by identity, releases the slot, writes the job summary). Nothing writes outside the job's folder except declared outputs and the shared caches named in `kept-folders.txt`. Status: rule in force for new jobs and scripts; the job action, the fixture check and the handle check (both report-only first, ER-41) are planned (ADR 0112 WP-4 to WP-6). *Why:* on 2026-11-20 a host job left `vm-lock.sh` running for four days and leaked test folders filled the Mac runner's temp folder (runs 8334, 8341, 8346), after the slot-holder leak of run 8099 (82d5ee496); macOS hides the environment of Apple programs, so cleanup by marker missed the shell scripts.

### CI selection and test runs (user, 2026-11-23; ADR 0117; ER-9, ER-32, ER-49, ER-52)
86. **Only setup-only actions declared in `docs/repo-graph.toml` are plumbing.** A change to an action, script or doc that the graph
    does not declare as plumbing reaches the projects that use it, and an unowned or unresolvable reference selects everything (fail
    closed, ADR 0117). Nothing is plumbing by its folder or name. *Why:* `.gitea/actions/README.md` was on the planner's global list
    and train 20 spent six full rounds (runs 8610, 8635, 8647, about 700 to 730 job-minutes each) on plumbing changes.
87. **A change to a conformance check, or to a check a release job runs, runs the app's smoke set and its checks phase, not the
    installers** (user, 2026-11-23). The text is rule 54 (a0), the one copy.
88. **Removing an OS from a test needs the user's approval.** The record is `docs/os-removals.toml`; growth of that register is a
    finding that no waiver clears (rule 83; ADR 0117). *Why:* OS-scoped tests (ER-52) cut Windows time by 46%, and an OS
    dropped without a reason is a hole in the net.
89. **Every test run goes through the bounded runner** (ER-32, ER-51; amended (user, 2026-11-24)): `cargo nextest run` with the
    workspace's `.config/nextest.toml`, which gives every test the one hang guard (`slow-timeout = { period = "60s", terminate-after = 15 }`:
    a SLOW note at 60 s, a stop at 15 minutes, the same for every test, user decisions 693 and 707) and one process per test, as common practice does (nextest, Go's `go test -timeout`, Bazel's test sizes). Inside a test every
    wait uses the one hang detector `HANG_GUARD` (defined once in `paddock_env::hang_guard`, re-exported by `paddock_testkit`; user
    decision 711): no `Duration` of a test's own given to a wait and no local timeout constant (C71, "one wait value"; crates/ and tools/
    now, apps/ after its sweep). **No real clock decides a test's result:** a test in which a wait runs to `HANG_GUARD` is red, never only
    "slow" (nextest's SLOW note at 60 s still fails nothing). Two limits may be shorter than the shared guard, and each says why at its line. (1) The expiry is the subject of
    the test: it is driven on a test clock (`ManualClock`, `FakeClock`), or stays short with `// clock: expires — <the peer that never answers, or why>`, and the
    test asserts nothing that our side must do before it expires. (2) Something must not happen in a window, and a slow machine can only make the test pass, never
    turn it red: `// clock: absence — <what must not happen>`. A test that waits for a reading waits for the finished one, with `paddock_testkit::wait::wait_for_seen`, which names what
    it saw when none came. A clock read only as data carries `// clock: data — <why>`. Until the planned check replaces C71,
    a short wait that C71 reads also carries C71's `// conformance: expiry-under-test — <why>`. A test whose work grows with the size of its data is split, or its
    work per item made constant, so that no single test grows into the 15-minute stop or another fixed limit. Check: C71 for the wait value; no check yet for the
    rest: one generic check for the markers is planned, which takes the areas one by one as each is cleared. Status of this part: in force (user decision 873, 2026-12-22; decisions 693 and 711 of
    2026-12-18, 852 and 857 of 2026-12-21, 870 of 2026-12-22). The guard hook refuses plain
    `cargo test` (`cargo test --doc` and `--no-run` stay allowed), and a test in tools/paddock-dev reads every CI line through the CI
    model and fails on one. Progress comes from the job record (ADR 0118) and ADR 0119's required bounds; no watchdog wrapper
    runs around nextest. A helper a test leaves running ends with its test (`paddock_env::lifeline`), and a leftover child is ended by
    the handle its start gave back. *Why:* on 2026-11-22/23 `worktree::list_clean` hung 3.5 h and `ci_isolation` 18 min under plain
    `cargo test --test it`: one test had moved the shared process into a temporary folder that was then removed, so every later git
    start read the whole temp folder; and test-spawned `ci slot hold` processes were orphaned four times.
90. **A landing may rest on a narrowed run** (ER-15, user, 2026-11-23): a smoke set or the affected tests that ran exactly the
    selection the landing's own diff planned. Such a run is never complete for a tag, a release or the verdict's hint "the last commit
    of main with a complete green run of its own diff" (which does not say the whole tree ran: a tag and a dispatch without a base plan the
    whole tree themselves); the nightly still runs everything of the foundation and the active apps. Since decision 884 of 2026-12-22 it is the base of the next landing and of a push to
    main (`green::find_landing_base_in`, the one search a landing and a push take): a green landing run, or a push to main, of a
    landing or main role that ran everything its own change needed, with every declared job run. A rerun, an `os` part, a run planned
    for the whole tree, a run of another role and a run that proves nothing are passed over to the next older commit, never to a
    wider pass. A base that is not main's newest commit prints one `::warning::` with its age in landings and why each newer commit
    was refused, in the dispatch's output, on the console of `./dev land` and in the landing run's own plan log. A push to main counts
    as main's role, a manual dispatch on main does not. An unfinished dispatch is passed over while an older run of the commit is green; a
    finished red complete run, or a finished red run of a landing or main role, decides, so that commit is no base, while a red narrowed run of
    another role (a trial) is passed over; an unfinished push keeps deciding. A run of any scope that was diffed from a commit is a base only while that
    commit is a base by the same grade (graded in full, one decision per commit for the length of a search, not read off the run list), and the
    landing verdict asks it once more just before the push: a base that cannot be read is not measured, never a pass. The FLAKY grade of a landing takes its base from the same search (decision 884 of 2026-12-22, follow-up). A
    `landing_base` on a run that declares no landing is no base (the plan is everything). "Complete" means the run ran everything its
    own plan needed; for a landing or a push after a smoke landing that is its diff, and only a tag, a dispatch without a base or the
    nightly prove the whole tree. *Why:* in ADR 0117's review round 2,
    narrowed runs were never complete, so a train whose change needed only a smoke set or its affected tests could never land.

### Test-only hooks (user, 2026-11-25)
99. **Test-only hooks compile only for tests.** An injected clock, gate, fake, test setter or `for_tests` constructor is behind
    `#[cfg(any(test, feature = "test-support"))]`, and `test-support` (ADR 0073's name, the one name for this feature) is
    enabled only from `[dev-dependencies]` (a self dev-dependency for a crate's own integration tests) or a test target's
    `required-features`; production wiring that needs the same seam calls a crate-private function, never the public hook. C170
    (`./dev check test-features`, in the conformance job on every change it plans) proves that no released binary, each app's
    Tauri package, every `bundle.externalBin` and `paddock-setup`, is built with a test feature (`cargo tree -e normal`; it also
    flags a stray `testing`; report-only until its first green run, ER-41). *Why:* on 2026-11-25 `paddock_ipc::Host::with_clock`
    was public with no gate, and an ADR draft copied that pattern for the privileged dyno-helper daemon; a shipped hook is an
    API anyone linking the crate can call.

### Trains (user, 2026-11-26)
**Trains are no longer built (user decision 709): one branch lands at a time with `./dev land`;** the train steps here describe the old path until its code is deleted.

100. **A branch joins a train only after it has merged current main and re-run its member gate on that tip.** The
merge check (`./dev merge check`) refuses a member whose base is older than main: the stale-base check, being made blocking on
`ci/old-base-block` (report-only until it lands). A refused member merges main, re-runs `./dev merge check --gates` on the result and
is offered again. After merging main (or the train) into the member, `./dev merge sync-member <train>` runs the fast static rows
(the rows `tools/paddock-dev/src/gate_rows.rs` marks `sync`, among them `overlap-tests`: the host tests of the packages the member and main both changed since the member forked) on that sync tip and ends non-zero on a failing
or unmeasured row; fix it on the member and re-sync. `--no-static "<reason>"` is the logged escape. Once the rows pass it dispatches the member's own narrowed CI run on the train
(`ci dispatch ci.yml --trial`, the plan's affected jobs on its Linux and Windows legs; the integrator's sync-member pushes the sync tip as the new ref
`sync/<member>/<short sha>` first) and prints the run id, **only for a member with no green trial of its own on main** (user 2026-11-27): a Linux trial with
`--onto origin/main` on the member's current head, or on a head whose only differences are merges of main. A member that has one joins with
`--no-trial "trial <run id> green on main"` (logged). Members without one join on the fast static rows alone, and **one trial of the train tip covers them
all**, dispatched after they are merged (`./dev ci dispatch ci.yml --ref <train>`). If that batched trial is red, the member it points to is pulled (ER-8) and the
trial runs again. A later `./dev merge check --gates` reads a member's own trial through the verdict reader when there is one: a red trial blocks the
member, a running one is not a pass. The final full CI run on the exact head and `landing-held` are unchanged (ER-49). *Why (trial):* members that passed
on the Mac failed only on Windows or Linux CI in three trains. *Why (batched, user 2026-11-27):* on train y per-member trials on a moving train
went red on other members' defects and proved little, at about 30 minutes each; train z merged 8 members in about 40 minutes with one trial of the tip, against about 90 minutes for one-by-one trials. *Why (overlap-tests, user, 2026-11-28, in chat):* three times a member was green alone and merged with main without a textual conflict, but broke on the combined tree (the retry layer's removed `backoff_ms` field, the sccache warm-label test without a port, the test cache's `Candidate.blind` field), and only the train's run or a compile of the sync tip showed it; where both sides changed the same package is where that happens, so exactly those packages' tests run on the sync tip (ER-21, ER-53). *Why:* on 2026-11-25 five members were pulled from trains i, k and m because their base was older than main (see
[lessons.md](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/lessons.md#members-on-an-old-base-were-pulled-from-trains-i-k-and-m-2026-11-25)).

### Monorepo (ADR 0014 §10; effective for an app from its import into `paddock/apps/<app>`, for Paddock from the first import)
Until an app is imported, rules 2, 3, 8, 9, 39 and 42 above apply to it as written. From its import, these replace them:
- **Rule 2:** every agent works in its own git worktree of `paddock` (a full checkout: `./dev worktree add --profile gates`,
  the default; sparse only for a `--detach` review copy), with its own build folder per app and its own e2e port; the
  main checkout stays on `main` for the coordinator.
- **Rule 3:** the affected tests are what `./dev plan` selects (the one planner, the repository graph's), plus the touched specs; otherwise unchanged
  (no browser tests since decision 938 of 2026-12-23; the full suite runs once on the combined
  result before a local build or release, plus CI).
- **Rule 8:** rules live once, in this file and the root `AGENTS.md`; no per-app copies. Every lesson still goes into
  [lessons.md](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/lessons.md); no `Co-Authored-By` or AI attribution anywhere.
- **Rule 9:** releases only from a `<app>-vX.Y.Z` tag in CI, never from a local machine; a local build for the user to
  try is fine but is never published. Never tag a `[skip ci]` commit.
- **Rules 39 and 42:** shared code is moved to `crates/` or `ui/` and adopted by the app **in the same change**; there is
  no publish-and-consume step. "Consume the published version" becomes "use the in-tree version".
- Rule 1 is about attention, load, CI capacity and shared-code conflicts, not repos (amended 2026-10-28: one release at a
  time; other apps only within those limits).
98. **In a repository with several products, CI failures in code an app does not ship do not block its release** (was ER-31, moved here from the generic rules 2026-11-24). Judge failing tests and skipped steps, not jobs.
    (a) Tag the app in CI on its release branch's tested commit, and land the branch on main afterwards, when every failing test is in other products' own code or in shared code the app does not depend on, and every step a failure skipped has been re-run green or is shown not to touch the app's dependency set. List the dependency set from the lockfile or the package manager, and from the app's imports of shared packages where the manager cannot see them.
    (b) These always block: failures in shared code the app ships; an aggregate coverage failure, until a per-crate gate shows the failing crates are not the app's; another aggregate gate (dependency audit) unless its output clears the app's crates; and anything on the release path (the build and publish steps and the shared actions).
    (c) ER-8, ER-15 and ER-16 still hold: the full suite ran to completion on the tagged tree, the tag is made for CI to build from and never on a `[skip ci]` commit, and it is the commit the gates tested.
    (d) The landing needs the normal green gates and is a merge or fast-forward, never a rebase or squash, so the tag is an ancestor of main (later release notes read the history from the previous tag). Fixes for other products go on their own line, not on the release branch.
    *Why:* Dyno 1.1.0 was correctly blocked by Paddock run 7485 (mostly code Dyno ships). Run 7489 failed in the shell-demo's i18n check (outside Dyno) and in aggregate coverage; the coverage gate printed no per-crate output and a crate Dyno depends on was in it, so that blocked under (b) until the gate was fixed and a full run was green. The failures also skipped the dependency audit and several ui steps, which (a) asks to be cleared.

101. **Local gates never start a VM or a container on a developer's Mac** (user, 2026-11-26). Linux checks run as CI's Linux jobs on the Linux runner, Windows checks on the Windows runner. The pre-push and member gate have no Linux row (`clippy-linux`, `tests-linux`, `--warm-linux` are removed; the register names them CI-owned), and conformance C172 (a gate) flags a docker, podman, nerdctl, orb, orbctl, vmrun or `linux-container.sh` call in local gate code. A builder may run the affected Linux tests as ONE CI trial of its own pushed branch (`./dev ci dispatch ci.yml --trial <branch> --onto origin/main`, never main or `train/*`; the playbook's ER-9 amendment, fb7cbce, user 2026-11-27); locally it runs only the fast static rows. *Why:* the container rows were the Mac's largest load, and the user decided on 2026-11-26 that no VM runs on the Mac. Status: in force (train o); C172 report-only until its first green run on the real tree (ER-41).

### Git fixtures (user decision 74, 2026-11-26)
102. **A test that needs a git repository builds it once per machine and recipe through `paddock_testkit::git_fixture`** (ER-20, ER-22,
    rule 85). `git_fixture::template(name, include_str!(this file), |build, ready| ..)` builds the repository in a folder under the
    kit's temp folder, with an owner, a size limit and an eviction rule (ER-51; the module doc), and each test gets its own copy with
    `git_fixture::copy_tree`, which starts no process. A fixture builder that starts git six or more times per test is a finding of C174
    (report-only until its first green run, ER-41; `./dev conformance --only C174`). A test about the build itself says why in its own
    comment and keeps its builder. *Why:* the `ci_runs` fixtures started 14 to 17 gits in every test, 45 ms each on the Windows runner:
    710 s of train n's Windows job (docs/benchmarks.md, "Git fixture repositories of the ci_runs tests").

### File-watcher tests (user decision, 2026-11-30)
103. **A test of a file watch puts its logic on the fake source and keeps one real-OS smoke test per adapter, which checks only what the
    product promises** (user, 2026-11-30, in chat; ADR 0127 D2; ER-12, ER-28, ER-33). Debounce, rescan, resync, settle and every
    action run on `paddock_watch::FakeSource` (or an app's fake factory). A real-OS test lives only in `crates/paddock-watch/tests/it/native.rs`,
    one per adapter, named `os_watch_*` (one thread at a time in nextest's `os-watch` group), asserts that **a change is seen while the stream is
    alive**, never that one event arrives within a time, and touches only the path under test while it waits: it rewrites that path every
    250 ms until the action has seen it. Its limit (30 s) is a hang detector set from the measured cost, and its failure message carries the
    host's watch-daemon state (fseventsd's CPU, memory and uptime on macOS). A real-folder test in another crate is a finding; a new wait
    helper has a positive control that hides the signal and goes red. *Why:* FSEvents is advisory, coalesced and lossy and one saturated fseventsd
    delays every client; five instances in nine days (runs 8389, 8466, 9011, 9539 and train ap's member gate) came from tests that waited for one event.
    Status: in force; the two tests of the 2026-11-21 lesson are replaced by this one.

### OS-specific code (user decision 197, 2026-12-01)
104. **A branch that touches OS-specific Rust has its own green Windows and Linux trial, in which those rows really ran, before it joins a train**
    (user decision 197, 2026-12-01; ER-8, ER-33, ER-52). A skipped or not-measured row is not a pass. *Why:* a train's trial finds a platform-only failure
    too late to pull the member cheaply.
    Status: in force.

### State that only its owner's clean exit removes (user decision 194, 2026-12-01)
105. **A free lock or a dead pid proves that the holder is gone. It does not prove that the state is disposable**, and the
question belongs to whoever knows what else wants the state (user decision 194, 2026-12-01; ADR 0136; ER-21, ER-33, ER-51).
So: (1) one process class sweeps, with a keep set that covers every instance; (2) mutual exclusion is a kernel lock on a file outside
anything swept; (3) when a pid is alive, a sweep keeps, whatever the start time says; (4) a lock is taken settled (five checks, as
`InstanceLock::claim`), a sweep takes one look or none, and a lock file is private to its account or not used; (5) an identity that crosses
machines names the boot and the pid namespace, or it is judged by age only. C187 (blocking since its first green run, ci.yml trial run 9973 on trial/fix/debrief-owned-records (36c9eb84c, 2026-12-09; ER-41)) flags, in one function, a
`remove_dir_all`, `remove_file` or `safe_remove` beside a judgement of a bare pid or a recorded start that is not `== Gone`, and
`create_new(true)` on a name ending `.lock` or `.take`; a removal in the branch of an `if` that tests an age and no process is accepted (user, 2026-12-02, in chat, decision 217); a judgement made in another function is its documented blind spot. *Why:* eleven
reproduced losses with one shape (docs/lessons.md, "State that only its owner's clean exit removes"): a sweep or a takeover removed what a
live process still used, because the owner looked gone.

### Tests of guards (user decision 223, 2026-12-02)
106. **Every test of a guard names, in its doc comment, the production call site it covers, and a hand mutant of that guard goes at that
site, not in a helper or a stand-in** (user decision 223, 2026-12-02; ER-11, ER-33). An author or reviewer proving a guard breaks the guard where
production calls it and shows the named test going red; a test that passes with the call site broken covers only the helper. *Why:* two pipe review rounds
on 2026-12-02 found guards proven only on helpers (`spawn_holding`, `Guarded`, `Slots` without `Served`) while the production call site was unguarded
([lessons.md](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/lessons.md#a-guard-was-proven-on-its-helper-not-at-the-call-site-that-uses-it-2026-12-02-er-11-er-33)).
Status: in force.

### Guards (user decision 233, 2026-12-03)
107. **A guard that decides one outcome from two or more rules is one pure decision over all of its inputs, and its test covers every
combination** (user, 2026-12-03, in chat: ADR 0135, option B; ER-11, ER-21, ER-22, ER-33, ER-44). The rules are not a chain of early returns,
at least one of which has a side effect: a `fn decide(facts) -> Decision` takes every input the rules read (taken under the one lock that orders them;
a time or a count enters as the answer of its own rule, from an injected clock), destructures the facts struct without `..`, and is an exhaustive
`match` with no catch-all over every input that has a rule of its own, so a new input or rule does not compile until each combination has an answer.
It changes nothing; the caller applies the side effects of the variant it got. The test is a table written by hand with one row per combination, so the
pair is visible in review; above about 64 rows it uses proptest. A shared helper is built only on the third hand-written table (rules 42, ER-22), not
before. *Why:* each rule was right alone and had its test, but their order decided the outcome for one combination nobody tested: the Dyno re-read guard
was fixed twice, each time in one order that was wrong for one combination (run 9602), and two more guards (`Gate::wait`, `LogWatch::poll`) had an
unwritten precedence; mutation testing does not reorder early returns. Status: in force (option B only; no check and no helper until the third table).

### Visual and chart reviews (user decision 252, 2026-12-03)
108. **A visual or chart review judges the rendered screen first, and measures every cue against what it borders as drawn**
(user decision 252, 2026-12-03, in chat; ER-23, ER-33). (1) The review looks at screenshots or drawn pixels at each theme and pixel ratio the UI
ships, and reads tokens or code only to explain what it sees. (2) Every cue a design relies on (outline, hatch, edge, marker) and every pair of marks
that touch on screen (adjacent stack segments, a line over a fill) is measured against what it borders, as drawn, on every surface the chart is
actually drawn on. (3) A check limited to the pairs or surfaces a change touched does not count. (4) The pair list is generated from the drawn
order, never kept by hand. *Why:* on 2026-12-03 three cues passed their token checks and failed as drawn (Debrief's Other outline, the Failed hatch
at 2.1 to 2.7:1, and a 1 px outline that Chromium blurred at a 48 px height), and contrast-light Warning and Error were never compared because the
colour-vision pair list held only the pairs a change touched (docs/lessons.md, "Cues that passed their token checks failed as drawn").
Status: in force.

### A test that could not measure says so (build decision 255, 2026-12-04)
109. **A test that cannot look (no browser, no service, no library folder) calls `paddock_testkit::not_measured!(reason, next_step)`; it never prints and returns**
(user, 2026-12-04; ER-33, ER-21, ER-22). nextest has no "not measured" state, so an early return passes. The call prints the line and appends one record (test, package, reason,
next step) to the file the gate names in `PADDOCK_NOT_MEASURED_FILE` (the one format and reader are `paddock_env::not_measured`); with the
variable unset it only prints. The push gate's and member gate's host-test rows (`tests <ws>`, `overlap-tests <ws>`) set the variable, read the file when nextest ends and report
the row `not measured: <n> tests (<names>)`, never passed, and no pass is stored for the row (the row reuse) or for the package of a recorded test (`ci test-cache run`). A file that exists and
cannot be read is `not measured` too; a failed test stays failed. **One case is CI's, not the push's (decision 1634 of 2026-12-23, ER-14):** with no `CHROMIUM_TEST_PATH`, a recorded test
of `crates/` that nextest ran in the `real-browser` group (`crates/.config/nextest.toml`, the one list; the record carries the group) does not block: the row names it as `CI-owned`, never as passed,
and no pass is stored for the row, the run or the package. CI's crate jobs run these tests on every OS and fail without the browser (`tests/it/browser_tests_in_ci.rs` holds ci.yml to that). C188 (a gate, first green run ci.yml trial run 10163 on trial/chore/c188-blocking (2026-12-12)) flags a `NOT MEASURED` print in Rust test code that does not go through the kit.
*Why:* the store-worker test fell to its early return under nextest after the Debrief test setup (feat/dev-debrief-test-setup) and nobody noticed; only its run time, 0.03 s instead of 1.4 s, gave it away.
Status: in force for the rows named. In CI, `./dev ci step --kind test`, every phase of `./dev ci run` and `./dev ci guardian-as-user` name such tests with their reasons, and the step stays green; with
`ci step --must-look` it ends "not measured" (docs/lessons.md, "A test that could not measure").

### Waiting (user decision 260, 2026-12-04)
110. **At most one `./dev wait` runs in a worktree at a time** (user decision 260, 2026-12-04; ER-32, ER-51, rule 53). A running wait holds
a kernel lock keyed by the worktree root, for the whole wait, freed by the kernel on any exit (`--max`, a signal, a crash). A second `./dev wait` from the same
worktree never ends the running one and is never refused (user decision 738, 2026-12-18): for the same target it **joins** it, says so in one line naming it, and
ends with its shared result (`<lock>.result`); for another target it waits for the lock first, saying so in one line naming the running waiter (pid, start time,
target, `--max`, time left), and then runs. Both are bounded by the second wait's own `--max`, so there are never two unbounded waits (ER-32). A wait in another
worktree is unaffected; when it waits for the same event, the later one joins the earlier one and both end with it. A holder that is gone is taken over. An agent that needs two events waits on one at a time, or on one signal that covers both. *Why:* three agents ran several `./dev wait` processes at once on one worktree on 2026-12-04, which ER-32 forbids; the
existing guard was per target, so waits on different targets stacked ([lessons.md](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/lessons.md#stacked-dev-wait-processes-on-one-worktree-the-guard-was-per-target-2026-12-04-er-32-decision-260)).
Status: in force.

### A reader reports a line it cannot read (user decision 268, 2026-12-04)
111. **A reader of a log, tool output or CI text that cannot parse a line it is looking for reports `not measured`
with that line, and never skips it, falls back to an older line or counts it as absent** (user decision 268, 2026-12-04, in chat; ER-33, ER-21, ER-42).
(1) A line that names what the reader looks for (its prefix, its key, its `{` of a JSON line) but does not parse is a finding of the read: the
reader returns `not measured` or its typed equivalent (`Err`, `Verdict::Broken`, `Exit::NotMeasured`), naming the line, in one place. (2) "The
latest of something" is the last line that names it; if that line cannot be read, the answer is not measured, never the line before it. (3) A
reader that collects only the lines that match free-form output may skip the others, and says why in a `// skip-ok: <why>` comment at the site;
skipping is allowed only when no skipped line can change a verdict, a status, a count or "the latest". (4) A new reader lands with a test that
feeds it one unreadable line beside a readable one and expects `not measured`, which fails when the skip is put back. *Why:* a skipped line
looks like a pass. `ci triage` read a skipped job as a pass (docs/lessons.md, 2026-11-25), and `wait_status` skipped a line with a second
` waiting ` and showed an old load-gate line (fix/gate-shows-live-queue-reason); the sweep that followed found the same shape in eight readers
(docs/lessons.md, "A reader skipped the line it could not read"). Status: in force.

### Programs and hard links (user decision 283, 2026-12-06)
112. **On macOS, never run a program through a hard link whose other links can be removed; a second
name for a program is made by `paddock_env::program_file::place`** (user decision 283, 2026-12-06, in chat; ER-21, ER-22, ER-28).
`place` copies on macOS (a clone on APFS: no bytes written, an inode of its own) and hard-links elsewhere, copying where a link cannot
be made. A link of a file that is never run (a lock file, a test's data file) takes `// conformance: not-a-program — <why>`; C190
(a gate) finds a bare `hard_link` anywhere else. *Why:* syspolicyd scans a provenance-tagged program when it starts, and when the
path it scans is gone it kills a process that shares the inode: two stand-ins died with signal 9 at their start on 2026-12-05, and a
reproduction gave 14 kills in 26,000 starts with hard links and 0 with copies ([lessons.md](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/lessons.md#a-removed-hard-link-of-a-program-gets-its-siblings-killed-on-macos-2026-12-06-fixstand-in-sigkill-er-28-er-21-decision-282);
<https://developer.apple.com/forums/thread/663456>). The same shape was in `./dev`'s holds, the install of the tools' fronts and a Debrief
test's fake plug-in. Status: in force.

### A broken check is never green (user decision 285, 2026-12-06)
113. **A report-only check (a workflow, a job or a gate row) whose positive control fails, or which measures nothing,
ends red or not measured, never green; its findings still do not block** (user decision 285, 2026-12-06, in chat; ER-33, ER-41, ER-21).
(1) Report-only is decided inside the tool, in one place: `locks_guard::Mode::exit` in tools/paddock-dev turns what a run saw into its exit
code. A broken control or a crash is `Exit::CheckBroken` (7) and a run that measured nothing is `Exit::NotMeasured` (6) in either mode; only a
gate fails on findings (5) or on a part it could not read. A report-only check's own exit 0 is therefore "looked, maybe found something".
(2) A step or job is not made report-only with `continue-on-error`: that turns a broken control green as well as a finding. A step whose tool
already follows (1) drops it; one whose tool cannot yet tell a finding from a broken run keeps it only with a register entry naming the
change that removes it. (3) A conformance check already follows (1) on both hosts (`conformance/src/outcome.mjs`, `check::run_checks_at`).
(4) Each report-only workflow has a test that feeds it a broken positive control and expects a red exit. *Why:* mutants.yml ran green on
every landing from at least run 9521 (2026-11-30) to 9826 while every shard printed `CHECK BROKEN` (sccache refused its incremental
baseline), and nobody read the warning for a week; C186 went red on nightlies 9578 and 9661 only because the conformance host already
did this ([lessons.md](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/lessons.md#mutants-measured-nothing-for-a-week-behind-green-runs-2026-12-06-decision-285)). Status: in force.

### Tests run without admin rights (user decision 314, 2026-12-07)
117. **Tests run without administrator rights wherever possible** (user decisions 313 and 314, 2026-12-07, in chat; ER-14, ER-33, ER-37, ER-44).
(1) A test never needs an elevated token when the property it proves can be shown without one. (2) Code whose decisions depend on elevation
(Program Files, HKLM, the owner SYSTEM or Administrators) gets a test-only seam: a cargo feature, off in every shipped build, that substitutes the root
(a private registry key through `RegOverridePredefKey`, a scratch folder) and the trusted accounts (the invoking user) without changing any decision. The
program reports it (`self-test` prints `seams=present|absent`), a release-gate check requires `absent` on every shipped artifact, and that check has a positive
control. (3) A property that truly needs an administrator is listed by name as "elevated, not measured" in the plan and in the job's output, is never claimed
as covered, and is listed until a run on an elevated machine covers it (none yet: plan §5). (4) A test that cannot run is registered as not run (`[[ignored]]` in docs/gates.toml) with its stage,
never left silently gated. *Why:* the 27 tests of `crates/paddock-setup/tests/vm/windows.rs`, the only tests of the elevated updater's refusals, ran nowhere
from 2026-11-24, because the Windows runner's token is a filtered administrator (run 9884) and the tests wanted Program Files and HKLM
([lessons.md](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/lessons.md#tests-that-need-admin-rights-ran-nowhere-2026-12-07-decisions-301-312-313-314)). First instance: [the plan](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/plans/setup-vm-tests-unelevated.md)
(decision 313: seams S1 and S2, stage 1 runs the five tests that need none). Status: in force for new tests and for the paddock-setup port; older tests
move when they are next touched.

### A tool path is tested through the real check (user decision 309, 2026-12-07)
114. **A new tool path whose output another check judges is tested end to end through that real check, never a
stand-in** (user decision 309, 2026-12-07). The test builds the output with the tool's own code and feeds it to the real judge (the merge
check, the planner, the conformance check), and a positive control shows the judge still refuses the near misses. It extends
the idea that a promise about pixels is checked against real pixels, from charts to the tools. *Why:* the activated trial of decision 306 passed its unit test against an `ok`
closure and was refused by the real merge check on first use ([lessons.md](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/lessons.md)). Status: in force.
**The same holds inside every test:** a test of a step or of wiring calls the real component it guards (the real receiver, finder or parser), never a
copy of its effect, and goes red when the real call is broken. The fakes of our ports (rules 99, 103 and 119) and stand-ins for programs and services from outside
(rule 82) stay allowed for what is not under test. A stand-in for one of our own commands comes from one shared helper, and a contract test compares its output
shape with the real command. Code that reads another tool's output has at least one test fed output recorded from the
pinned version of that tool; a stand-in may add cases, never replace that one. Check: no check yet; review breaks the real call and sees red (rule 106).
Status of this part: in force (user decision 873, 2026-12-22; decision 870 of 2026-12-22; ADR 0090's register and capture command stay deferred).

### A unit test reads its own fixture (user decision 316, 2026-12-07)
115. **A unit test reads only its own fixture, never a live config or register file of the repository** (user decision
316, 2026-12-07): not `docs/*.toml`, `conformance/*.json`, `apps/*/paddock.ci.json` or the like. The fixture is a const or a file under the
test's own folder, so the test passes or fails with the code it tests. A test whose purpose is to check the live tree says `live` in its name.
The check that flagged it was dropped, decision 932 of 2026-12-23: 350 findings, of which a test's own fixture is the rule and review the way. *Why:* the activated trial of run 9891 switched apps on in
`docs/ci-active-apps.toml` and four tests that read it failed ([lessons.md](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/lessons.md)). Status: in force.

### A probe's failure reaches the log (user decision 291, 2026-12-06)
116. **A command whose status or output decides something never has its stderr thrown away, and a `Command`'s exit status
is never dropped; the failure is logged with how it ended and its last stderr lines** (user decision 291, 2026-12-06, in chat; ER-27, ER-33, ER-41,
ER-42, ER-21). In shell a probe runs through `probe <what> <command>` (conformance/ci/boot-volume.sh), in Rust the result goes through
`ci_tool::probe_failure(what, &ran)`; a probe that may stay quiet says why in a `# probe-quiet: <reason>` or `// probe-quiet: <reason>` comment on or
directly above the site, and a waiver with no reason is a finding. C191 (report-only; `./dev conformance --only C191`) reads shell with
tree-sitter-bash and Rust with syn; a status read in another function and a `set -e` script are its documented blind spots. **A `./dev` call never has its stderr thrown away, deciding or not** (user decision 394, 2026-12-13): the tool can build
itself in the step (the build-jobs step did, 59 s on the Mac and 158 s on Windows, run 10233, and said nothing). C194 (a gate, landed at zero findings;
`./dev conformance --only C194`) reads `./dev`, `bash ./dev`, `$PADDOCK_DEV`, `dev_tool` and the cache script's `"${dev[@]}"` in `.gitea/` run steps and
`conformance/ci/*.sh` for `2>/dev/null`, `&>/dev/null` and `2>&-`; no waiver, no baseline. *Why:* a failed `df` read
as "disk full", an `id -u` that could not run as "not root", the nextest version probe and the boot-volume probes (fix/probe-exit-status-logged) each
answered a question wrongly and left no line in the log to show it. Status: in force.

118. **A new check lands with zero findings on the real tree.** There is no report-only phase with open findings: the fixes
for what the check finds go in the same branch as the check, or land before it (user decision 375, 2026-12-11; ER-41, ER-44, ER-46).
Report-only stays allowed for the first green run on the real tree (rule 5), but only at zero. C100 (`./dev gates check`) enforces it: a
`[[report_only]]` entry that the register at the merge base lacks is refused when its check reports any finding over the whole tree, and when
the findings cannot be counted (ER-33); the count is the one `./dev conformance --only <id>` reports, run for the new entries only. An entry
the base already carries is not judged, and an id that names no check (a register or port) is not counted. *Why:* C172, C176/C177, C179 and
C174/C175 each reached the end of their report-only phase with the findings they reported on day one untouched, so the phase bought a date
and no fixes. Status: in force.

### Production code reads the time through the clock port (user decision 358, 2026-12-10)
119. **Production code in `crates/` and `tools/` reads the time only through `paddock_env::clock::Clock`; the real clock is read in
one file, `crates/paddock-env/src/clock.rs`, and a test passes `ManualClock`** (user decision 358, 2026-12-10; ER-21, ER-12, ER-22). A true use
that no test needs to set (a hang detector, a log's elapsed time, a unique name) says why at its line with `// conformance: clock — <why>`.
A check for it (user decisions 358 and 363; not built yet) follows once the remaining reads are migrated, in area branches, and lands as a blocking check with zero findings
(rule 118, user decision 375); until then new code uses the port. *Why:* nightly 10023 ran a rule 54 test at
21:08 UTC, inside the 20:30 to 22:30 quiet window the code under test refuses, and both tries failed ([lessons.md](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/lessons.md)). Status: in force.

120. **An e2e test waits on a state the page exposes (an attribute, a count, an event's effect), never on a rendering update: no
animation-frame count, no fixed number of ticks; the wait ends at a hang detector set from the leg's measured worst case, written next to it with its
runs, workers and engine (ER-12); and every e2e leg, Chromium and WebKit, serves the production build, without hot reload** (user decisions 366, 2026-12-11, for WebKit, and 389,
2026-12-12, for every leg; ER-12, ER-28, ER-44; C71 refuses the frame wait in a spec). The one place is `@decryp7/paddock-e2e`'s `ngServeArgs` (`servers.ts`): every
run serves with `--configuration production --no-hmr --no-live-reload`, so no module is compiled on its first request (Dyno's tray test took 8.6 s on its first try
in trial 10161 and 0.5 s on the retry; the compile is the likely cause, not proven). A failed try keeps its Playwright trace in the leg's results artifact (ci.yml uploads it when the leg fails); `./dev ci trace <run> <test>` fetches it. *Why:* on the Linux WebKit leg the dev server
applied a theme switch 3.4 to 6.8 s after its click (75 runs, trials 10090, 10098, 10099), so the chart spec's 5 s wait failed on the nightly; the production
build applies it in 0.19 to 0.74 s (25 runs, trial 10102). The page then renders for about 4 s on Linux (software rendering, not proven) during which
Playwright's reads wait, so the spec's wait is a measured 30 s detector, not the 5 s default. The earlier instances of waiting on a rendering update are the
dialog size e2e (2026-11-04, ADR 0043) and the Pitwall axe theme switch (2026-11-15, docs/lessons.md). Status: without a subject since decision 938 of 2026-12-23 (there are no browser tests, and `@decryp7/paddock-e2e` is gone).

131. **A scanner reads the production code of a Rust file through the shared test-item reader, never by cutting the text at a `#[cfg(test)]` or `mod tests` landmark** (build decision 785, 2026-12-19; ER-21, ER-22, ER-41, ER-33). A text scanner that treats everything after the first `#[cfg(test)]` as test code loses all production code below a `#[cfg(test)] mod tests;`, a `#[cfg(test)] use` or a test helper fn in the middle of the file (or, cut the other way, judges it as test code). It was seen again and again: C45 and C56 (2026-10-30), C71 (27 non-sites), `45634372c` (2026-11-17, which wrote the reader), C172 (a blocking gate that missed 42 files), the temp-prefix scan of `conformance/test/ci-actions.test.mjs` (35 files), C123 (which over-reported), `ci_host/phase.rs` and the role-single-reader lint (28 files, 2026-12-19). The one reader is `paddock_dev::check::lex::rust::{without_test_items, production_lines, only_test_items}` and its twin `conformance/src/util/rust-test-items.mjs` (`withoutTestItems`, `productionLines`, `onlyTestItems`): brace-matched over masked text, `cfg(all(unix, test))` included, both run the one corpus `tools/paddock-dev/tests/fixtures/test-items-corpus.tsv`. C199 (a gate, landed at zero findings; `./dev conformance --only C199`) flags a line in a `.rs`, `.mjs`, `.cjs`, `.js` or `.ts` file that holds a cut (`split`, `split_once`, `find`, `indexOf`, `search`, `take_while`, `position`) and a landmark (`#[cfg(test)]`, `cfg(all(test`, `mod tests`, also as a regular expression). Its exceptions are `c199::EXCEPTIONS`, each with its reason: the app self-scans and three private blankers, which move in the follow-up branch (a crate or an app cannot call `paddock-dev`: the answer is a small shared crate). The list only shrinks: an entry whose file no longer cuts is itself a finding. The other private copies of the blanker (C54, C71, C85, c120, the syn `is_test_attr` copies, paddock-repo-graph's guard.rs) are in [known-copies.toml](https://dev.decryptology.net/decryp7/paddock/src/branch/main/docs/known-copies.toml) (`test-item-blanker`). Blind spots, by design (lexical): a cut over two lines, a landmark built from parts, a cut through a helper named for the landmark (`is_cfg_test`) and a function such as Debrief's `production_part`. Status: in force.

132. **A test that reads the whole tree belongs to the always-run class, and the landing run runs the class** (found by reading landing run 11113, 2026-12-20, not by a landing that escaped: it was red on four `graph_` tests of paddock-dev and did run them, but only because a computed `import()` in a spec widened its plan to everything, docs/lessons.md; a change that reaches no paddock-dev file and has no such accident would not have run them; ER-7, ER-21, ER-41, ER-33). A paddock-dev test whose answer depends on every tracked file starts with `graph_` or `tree_` (the cost classes of `src/test_cost.rs`, ADR 0121). The full `ci.yml` run of a landing (the run that gates main) adds both class filters to its plan when paddock-dev is not reached in full (`src/plan_whole_tree.rs`): trials and other branch runs add nothing, and a change whose every file is prose no audit reads (`AUDIT_BLIND`, the one list) adds nothing. The leg is Linux only and split into the same partitions as the full Linux leg. It skips the lint steps only when the class is the whole paddock-dev selection (no paddock-dev file changed); a paddock-dev already narrowed to affected tests keeps its lint steps and gets the class joined. Cost, estimated from one of the three partitions: measured here, one partition (`--partition hash:1/3`, the `ci` profile, warm build) ran 35 tests in 67 s at a 1-minute load of about 50 on the 14-core Mac, so the whole class is about 3 minutes of test time split over 3 runners plus checkout and test build each; in CI: not yet measured (the results block in docs/benchmarks.md takes the three job times of the first landing; run 11161's three Linux legs held 1,146 s of these tests in all, at most 4 `graph_` and 4 `tree_` tests at once per nextest process). The run stays complete for the landing verdict: its selection is mode `whole-tree-class`, never `smoke` (`run_scope::Declared::complete`). Five tests that walk or read the whole tree keep their names and are listed by exact name in `plan_whole_tree::WALKERS`, so they run in both places (the two `contracts::` walkers are not listed: the conformance job already runs them in every plan): a developer's push (which leaves the `graph_` and `tree_` prefixes out, decision 450) and the landing class. `live_` tests are outside the class: they judge a conformance check, and the conformance job runs the same checks in every plan. The member audit `tree::tree_a_test_that_reads_the_real_tree_model_is_named_for_the_whole_tree_class` finds an unclassed test that builds the model (`read_graph(` or `build_world(` beside the real root, in its body or in one helper of its file); it has no exception list and starts at zero findings (ER-41). The four golden planner tests it first seemed to flag build only fixture repositories (`fixture_with_origin`); the cause was a helper called `new` matching `Command::new(`, so a call counts only as a free function call. Blind spots, by design (lexical): a helper in another file or two calls away, a macro that generates tests, a test that reads the tree through `git ls-files` or a directory walk alone, braces inside a string. Status: proposed.

133. **A test builds the state it needs, on every OS and for the user it runs as.** In a test that is not limited to one OS (by `cfg`, or by C171's
`// conformance: abs-path — <why>`), no OS-specific path literal (`/dev/null/...`, `/tmp`, `/proc`, a drive letter) stands for a state: the test builds it in a temporary
folder (a file where a folder must go is unwritable on every OS). A test that relies on the OS refusing access proves the refusal for its own user, root included, through a
seam or a probe, or calls `paddock_testkit::not_measured!` (rule 109). Check: C171 for a Unix-style literal given to a path constructor in a Rust test (an error on an added
line, a warning on an older one); no check yet for the rest. Status: in force (user decision 873, 2026-12-22; decision 870 of 2026-12-22).

134. **Whether one of our own processes has started, stalled or ended is judged in one place, `paddock_proc`.** A start is judged by
`StartJudge` (idle, spinning, paused), alone or through `StartWatch`, until its handshake is done, and each side of that handshake is bounded only by the hang guard. A fixed
handshake limit is only for a connection that belongs to no launch: a listener that faces strangers, or a client of a program it did not start. A run stopped at its
limit whose program had already exited reports that exit, not a timeout: the verdict comes from the status, never from which clock fired first. Check: the tests of
`run_bounded` hold the last sentence; no check yet for starts and handshakes. Main does not meet it yet: `HANDSHAKE_TIMEOUT` (10 s) still bounds a launch in
`crates/paddock-ipc` and in Debrief's `debrief-ipc`. Status: in force (user decision 873, 2026-12-22; decisions 852 and 857 of 2026-12-21, 870 of 2026-12-22).

135. **A command that drives CI or replaces CI shell runs once for real on a pushed branch before it lands, and it is generic (ER-62).** The
hand-off names the real run on each system it applies to; where no trial can reach the path (the bundle job), it names the log lines of the landing run that will
show it. Generic means here: repository values come from the repository's configuration, CI-host specifics go through one adapter in `ci_host`, and the tests include a
sample repository that is not this one. **Reader first, data second:** a change that needs a new tool on main to read new data lands in two steps, so that no check runs
nowhere in between. Check: no check yet; review reads the named run. Main does not meet it yet: the adapter is planned (WP-7), and many commands read the CI host's
variables themselves. Status: in force (user decision 873, 2026-12-22; decisions 845 and 849 of 2026-12-21, 870 of 2026-12-22).

136. **A result cache keys what the checked process really gets, and it is switched on only after it has been seen to work.** Besides what ER-8
names (system, toolchain, inputs and settings), its key holds the effective environment of the process (less a declared per-run list) and the identity of its tools,
hashed at launch by one function for the writer and the reader, never a hand-written list. A cache or skip switch goes on only after one real CI run under the current
schema shows hits above 0 (would-be hits in shadow mode count) and a positive control shows that it can refuse. Check: no check yet. Main does not meet it yet: the
test cache keys a written list of parts, and its switch counts clean shadow runs, not hits. Status: in force (user decision 873, 2026-12-22; decision 870 of 2026-12-22; ER-8, ER-33).

137. **Work that an app does at its exit and that can block (disk, network, a lock, another process) runs as a registered, bounded teardown
step** (`WindowsBuilder::teardown`, bounded by `WindowConfig::step_limit`; `paddock_window::exit::teardown_step` where there is no window layer), never called directly
from a `RunEvent::Exit` handler. Removing the running marker is the last step, so that a stalled quit which the exit watchdog ends is not reported as a crash. Only
installing a pending update stays outside: it runs after all steps, because a step limit could cut it off half done and on Windows the installer may end the process.
Check: no check yet; one that flags a direct call is still to be built. Main does not meet it yet: `paddock-shell` removes the marker and flushes the notifications
directly (the flush after the update), Debrief removes its marker after its steps with no limit, and Pitwall and Dyno write to disk in their own handlers. Status:
in force (user decision 873, 2026-12-22; decision 870 of 2026-12-22).

138. **In our tools and the crates below them a wait ends when the thing ends or when nothing moves any more; a fixed time that ends one says why it is
the matter, `// clock: matter — <why>`** (ER-12). A slow machine then only takes longer: work never fails because it was slow. What ends when nothing moves needs no reason:
`Limits::hang_guarded()`, `ToolCall`, `LockWait`, `wait_gone`. A good reason names what the time is: the longest that a person gave, the time to end by itself before it is ended, a
number for a record that goes without it, a walk that refuses to delete when it takes longer. "It should be done by then" is none, and neither
is "then it failed": say what follows when the time is over. A server that sends nothing is given up after five minutes (`paddock_proc::STALL`), and what is only slow is waited for.
A wait that ends without an answer says "not known", never "no", and an answer that is certain ("not found", "no right") is not tried again. Check: C201 (a gate) reads `product_areas` of `conformance/c201.toml`; the other crates follow with roadmap 1731, the tests with 1571. Not seen, by design (it reads the text
line by line): a time compared as `now > until`, one in a program's arguments with another name than curl's and ssh's (`cargo mutants --timeout`),
`Instant::now().checked_add(..)`, a pause times a count of tries, a constant handed to a function of our own (it says why where it stands), and whether the reason is a good one. It replaces
the time limits of about 100 program calls and answers a class that came back again and again (ER-12): a busy machine turned "slow" into "failed". Status: proposed (roadmap 1807, decision of
27 December 2026; roadmap 1855).
<!-- /paddock:block rules -->

## Safety

Dyno only watches ([ADR 0021](docs/adr/0021-monitoring-only.md)), with these exceptions, all on the person's request: power state ([ADR 0032](docs/adr/0032-power-keep-awake-wake-on-lan-idle-actions-energy.md): keep awake, Wake-on-LAN, and sleep, hibernate or shut down by the normal path, never forced), and the optional helper's scheduled wakes and pinned disk-health tool install ([ADR 0027](docs/adr/0027-helper-for-1-1-0.md)). Therefore:

- **Never change the machine** (the exceptions above; tests never hold, sleep or wake a real machine: fakes behind `paddock_power::PowerOs`). No process action (end, suspend, cap, priority), no delete, move or restore of files, no
  setting or startup change, no tuning. Code that does any of this is removed, not hidden behind a flag. What Dyno writes is its
  own data: history, settings, alarm acknowledgements, mutes and notes, snapshots, baselines and the exports the user saves.
- **Reads are bounded.** External tools and OS calls run with timeouts; a missing tool or right is an unavailable reading with a
  reason, never an exception.
- **The privileged helper is optional** (ADR 0027). The app and the agent run with the user's rights and never elevate themselves; the helper, turned on in Settings, reads what needs administrator rights, sets Dyno's own scheduled wakes (macOS, Linux) and installs the pinned disk-health tool on request (Windows), with an audit log. Without it a reading the OS withholds is `Reading::Unavailable` with a plain reason, never 0; other accounts' processes are one "Other users" row. The helper validates every frame again and audits every call.
- **Plugins are sensors only.** There is no cleanup or action provider.
- **Tests act only on what they create.** Dummy processes the test spawns, temp folders it creates, registry keys
  under a test key it deletes afterwards. Never touch, kill or inspect anything else in a way that could change the
  developer's or CI machine (the macOS runner is a person's real Mac).

## Security and robustness

Dyno reads untrusted data (process names, command lines, file names, plugin output) and renders it:

- Never trust the webview: every request is parsed into `dyno_core::protocol::Request` and validated in Rust (the
  agent re-validates). Never trust another process: frames are bounded (`MAX_FRAME`) and authenticated with a
  per-launch token.
- Tauri capabilities stay least-privilege: only the plugins and permissions the UI uses, no `fs`/`shell` wildcards,
  no remote content. Keep the CSP free of `unsafe-eval` and remote origins. Never bind process or file names with
  `[innerHTML]`.
- Parsers never panic on any input and enforce limits (settings size, detail list
  caps, scan item caps, frame size).
- No `unwrap()`/`expect()` on user data or I/O outside tests (clippy warns on both). Library errors are typed; the
  app edge converts them to messages for the UI.
- External tools (`powercfg`, `lsof`, `codesign`, `docker`, `schtasks`) always run with timeouts through
  `dyno_platform::process` and without a console window on Windows.
- Long-running work (scans, details, facts) runs off the sampling thread and off the UI thread; results are paged or
  capped.
- Logs never contain file contents, command lines or secrets by default; any crash reporting is opt-in. Secrets
  (the local web API key) live only in the OS credential store; on macOS nothing of Dyno's reads the Keychain (a read waits behind a
  password dialog after every update of an ad-hoc signed build), so the Wake-on-LAN SecureOn passwords are owner-only files
  (`<data folder>/secrets`, out of backups) and the AI access key list is `mcp-keys.json`.

## Languages

- All code that ships inside Dyno is Rust (core, platform, agent, plugins, Tauri shell) plus the Angular UI.
  Don't add C#, C++, Python, PowerShell or other runtimes to the product.
- Plugins are Rust only and always run out of process: a plugin depends on `dyno-plugin-api` alone, is served by
  `dyno_plugin_api::serve`, and talks to Dyno over the one IPC (`paddock-ipc`: length-prefixed postcard frames on a
  private local stream).
- `unsafe` is denied workspace-wide. The OS integrations that need FFI get one small module each with
  `#[allow(unsafe_code)]` and a `// SAFETY:` comment on every `unsafe` block, and tests on that platform's CI runner.

<!-- paddock:block where-logic-lives rev=97246f3b -->
## Where logic lives

- **The Rust core is the single source of truth** for data and behaviour: parsing, rules, state machines, configuration,
  analysis and exports. Results are computed in Rust and returned through ports and Tauri commands.
- **Angular is the presentation layer**: layout, interaction state (selection, zoom, open panels, unsaved form edits),
  rendering and formatting of what the engine returns. It must not re-implement domain rules. If the UI needs a
  computation (a preview, a validation, a count), add an engine operation and a command for it instead of writing it in
  TypeScript. Small purely visual transforms are fine.
- **The mock backend** exists for browser development and UI tests only. It mimics the contract with plausible data; it
  is never the reference for behaviour, and a feature is not "done" until it works against the real engine.
- **Wire types stay apart from the logic** that produces them.
- **Until the web part goes (roadmap 1706):** Angular components never call Tauri `invoke` directly; they go through the backend
  injected by DI token (the real one, or the mock for browser development and tests), and state lives in SignalStores.
- Validation that matters is done in Rust; the UI may validate early for convenience, but the engine re-validates.
<!-- /paddock:block where-logic-lives -->

## Robustness

- **Contain failures.** One bad process, file, plugin or sensor never takes down sampling or the app. Plugins run
  out of process with timeouts and memory caps and are quarantined after repeated failures. The agent is a separate
  process: if it dies the app shows it and restarts it; if the app dies the agent keeps measuring.
- **Degrade, don't fail.** Missing sensors, missing rights, locked files and unavailable tools produce a clear
  message (`Reading::Unavailable`, `PlatformError` with a next step) instead of an exception.
- **Recoverable state.** Settings and the alarm log are versioned, written atomically with a backup, and
  loading tolerates damage (falls back to the backup, then the defaults). The history database tolerates being
  deleted.
- **Bounded resources.** Respect the existing limits (history retention and downsampling, detail caps, scan caps,
  frame size, Dyno's own CPU budget of ~1 %) and add limits for any new unbounded input.
- **Every robustness behaviour has a test that triggers the failure** (crashing or hanging plugins, corrupt
  settings, a reused pid, a protected process, locked files, a stale scan, a missing sensor).
- **Newer-only state (ADR 0034).** State read under a lock and then stored, pushed or acted on after the lock was let go carries
  the generation it was read at (`dyno_core::newer`: a `Generation` and a `NewerSlot`), or the read and the act are one hold of the
  lock, or the check is made by the one thread that orders the work. A review asks it of every new read-then-act, and a new one has
  a seam test (`scan_with` style) that runs the other caller in between and fails without the fix.

<!-- paddock:block working-in-parallel rev=1df6cba9 -->
## Working in parallel (agents)

- Don't run `cargo fmt --all` / `cargo clippy --fix` across the workspace while others are editing; format your own
  files (`rustfmt <files>`). Use a private build folder, passed as `--config build.target-dir=...` (never `CARGO_TARGET_DIR`).
- Before committing, check the subject: `node conformance/bin/paddock-conformance.mjs commit-lint --subject "<subject>"` (at
  most 100 characters; detail goes in the body). A rejected commit commits nothing and leaves your staged files as they are:
  shorten the subject and commit again, never amend an earlier commit.
- Commit only complete, owned work. Never commit a workspace `Cargo.toml` listing crates whose sources aren't
  committed. After committing, verify the committed tree in isolation (`git archive HEAD`, then build and test) before
  pushing larger changes.
- Windows-only and macOS-only code is checked and tested on its own CI runner; code that needs no platform SDK must at
  least type-check for the other targets (`cargo check --target x86_64-pc-windows-msvc`).
<!-- /paddock:block working-in-parallel -->

## Contracts

- The UI ↔ app wire contract is `app/src/app/core/api.types.ts` (camelCase JSON), mirrored by `dyno_core`'s serde
  types (`protocol.rs` and the types it names). The app ↔ agent contract is `dyno_core::protocol` (with
  `PROTOCOL_VERSION`). The plugin contract is `dyno_plugin_api` (with its API version). Change both sides of a
  contract in the same commit.
- The settings schema is `dyno_core::settings` (with `SCHEMA_VERSION`). New keys are optional with defaults; a
  breaking change bumps the version and adds a migration with a test.

## Testing and quality gates

- Every change ships with tests. Every bug fix starts with a failing regression test.
- Coverage targets: `dyno-core` ≥ 99% lines (`cargo llvm-cov -p dyno-core --summary-only`), Angular ≥ 80% lines
  overall and near 100% for stores, services and pure utilities.
- Coverage is necessary, not sufficient: assert behaviour, include edge cases and error paths. Platform adapters are
  tested on their OS's CI runner against processes and files the tests create.
- UI tests are layered: Vitest + TestBed for stores, services and components; Playwright flows and screenshots
  against the browser build with the mock backend (Chromium and WebKit).
- Before committing, all of these must pass:

  ```sh
  cargo fmt --all --check
  cargo clippy --workspace --all-targets -- -D warnings
  cargo test --workspace
  cargo deny --workspace check
  node --test scripts/check-capabilities.test.mjs
  node scripts/check-capabilities.mjs
  (cd app && npm audit --omit=dev --audit-level=high && npx ng build && npx ng test --watch=false)
  ```

## Dependencies and releases

- Prefer well-maintained, permissively licensed (MIT/Apache-2.0) dependencies (`deny.toml` lists the allowed
  licences). Commit `Cargo.lock` and `package-lock.json`; install with `npm ci` in CI.
- Renovate updates dependencies and pins CI actions to commit digests. Gitea Actions needs the v3 artifact actions.
- Use Conventional Commits (`feat:`, `fix:`, `refactor:`, `test:`, `docs:`, `ci:`, `chore:`) so changelogs can be
  generated (`cliff.toml`); `paddock-conformance commit-lint` checks them (the push gate, and C23 in CI's conformance job). Never add Co-Authored-By or AI attribution
  trailers. Releases are `dyno-v*` tags following semver (`docs/releasing.md`).
- Record significant architecture decisions as ADRs in `docs/adr/` (numbered, with status, context, decision,
  consequences).

<!-- paddock:block style rev=be7329eb -->
## Style

- Comments only where intent isn't obvious. Rust uses `rustfmt.toml` (max_width 140). Never run `prettier --write` on TypeScript.
- UI: standalone components, signals, OnPush, CSS custom properties for theme tokens (dark and light), real buttons
  and labels, sentence-case copy, verb plus object on buttons.
- UI building blocks: use **Angular CDK** for behaviour (menus, overlays, dialogs, listbox, scrolling)
  instead of hand-rolling them, and **Angular Material first** (rule 47: use a Material component wherever one fits), themed through the
  `--pd-*` tokens. Icons are inline SVG registered with `MatIconRegistry`; no icon fonts and no icon URLs fetched at run time (the
  CSP forbids it).
- Status colours always come with words; keep colours readable (contrast).
<!-- /paddock:block style -->

<!-- paddock:block working-practices rev=56eb9436 -->
## Working practices

- Flaky or platform-dependent failures cite the vendor's documentation in the commit (ER-28; the bug-fix skill has the steps).
- A fix branch starts by reading the FLAKY note a landing left, `<git common dir>/paddock-pre-push/fix-notes/fix-items.md` (run, test, job and log of each fix item; `./dev land` prints its path): fix each with a failing reproduction first, copy the bullets into docs/lessons.md in that branch and remove the file.
- Research official sources before choosing libraries or relying on another program's behaviour, and record what you
  found and when in the ADR or doc comment. Prefer well-maintained, permissively licensed dependencies.
- Navigate code with Serena's symbol tools (find symbol, references, overview) when they are available instead of
  reading whole files; it saves context and cost.
- Record every benchmark you quote (rule 48): first as a results block in the app's `docs/performance.md` (shared code:
  `docs/benchmarks.md`), then link it from the ADR, plan, CHANGELOG, commit or PR that quotes the number.
- Specs never wait a fixed number of event-loop turns and never leave a patch behind (rule 49): wait on the condition
  (Debrief's `openDialog()` in `testing/helpers.ts`), never let an optional chain perform a test's
  action, and patch a prototype only with `vi.spyOn` (restored after each test).
- Spend CI only on what a change needs (rule 50): one run per branch head, none while review fixes are pending or for a
  branch already merged elsewhere, none for docs-only changes; branches run the affected plan, full gates once on main.
- A change that touches an app's release path builds that app's installers before it lands on main (rule 54): the batch
  dispatches `<app>-release.yml` with gates on and the bundle built, once per train or batch that touches the release path;
  passing tests alone is not enough.
- One implementation per mechanism: before you change a mechanism, look in `docs/known-copies.toml` and follow rule 55.
- Slow means two questions (rule 13, merged with 14, 15 and 51): can more threads or workers run it (bounded by the kind of work), and can it be made
  cheaper (less work per item, no repeats, a cheaper algorithm or format, caching, batching, skipping)? Measure both;
  thread counts are Settings with an "Auto" default; a long or bulk operation's design has a "Parallelism and cost" section.
- Never act on a reusable OS name read earlier (rule 53): hold it (handle, job, listener) or verify its identity (pid plus
  start time, `paddock_proc::ProcessId`) immediately before acting; kills go through `paddock_proc` (Clippy
  `disallowed-methods` and C53 check it, ADR 0033). A discovery file that names a pid or port (Dyno's `agent.json`) is
  only a hint: act on it after a held lock or a live connection proves the process is there, and remove it only if it is
  still the same file (same pid and start time).
- Work a person waits for never runs at an OS's starvable background level (rule 52: macOS QoS `BACKGROUND`,
  `PRIO_DARWIN_BG`, `taskpolicy -b`/`-c background`/`-c maintenance`/`-d throttle` and `IOPOL_THROTTLE`; Windows
  background modes, idle priorities and EcoQoS; Linux `SCHED_IDLE` and idle I/O; for a service, launchd `ProcessType`
  `Background` (or `Adaptive` without XPC) and `LowPriorityIO`, systemd `CPUSchedulingPolicy=idle` and
  `IOSchedulingClass=idle`): bulk work (long, with progress and Cancel: walks, scans, compaction, exports) uses
  `QOS_CLASS_UTILITY`, nice 10 or `THREAD_PRIORITY_BELOW_NORMAL`; live work (a person waits on it within a deadline or
  for a screen to fill: requests, probes, a sampler, a page refresh) may use the first two but stays at the normal level
  on Windows; a thread holding a lock that live work waits on is live, or must not hold the lock across slow work; a
  starvable level only for work nobody waits on, with a `conformance: background-qos — <why>` comment (C54).
<!-- /paddock:block working-practices -->

## Lessons from the suite

Read [docs/suite-lessons.md](docs/suite-lessons.md) before changing build, bundle, window, service, test or CI code:
it lists the pitfalls Debrief and Pitcrew already hit (CSP and inline styles, macOS signing and drag regions,
launchd/systemd PATH, Remote Desktop sessions, conhost, Linux threads, test hygiene, release-build budgets).
