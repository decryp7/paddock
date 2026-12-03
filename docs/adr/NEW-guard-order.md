# NEW. A guard that decides one outcome from several rules is one pure decision over all of them, and every combination is tested

- Status: **Accepted** (user, 2026-12-03, in chat; user decision 233): D1 option B, D2 Stop wins in `Gate::wait`, D3 the Debrief log
  trigger keeps dropping matches during its cooldown. D5 is not decided here (coordinator). Proposed 2026-12-03, revision 2; user decision
  230 (2026-12-03, in chat) asked for this redesign ADR and declined the cheap option "one line in review briefs". Revision 1 (`03f9966ab`)
  was judged "not yet" by an independent review (relayed by the coordinator, 2026-12-03): one row was false, the instances mixed three
  classes, and the proposed check was not measured; revision 2 fixes that. The number is assigned at landing (the `NEW-` rule of AGENTS.md).
  Work: WP-1 `fix/dyno-reread-decide`, WP-2 `fix/assistant-gate-stop-wins`, WP-3 `fix/debrief-logwatch-decide`, WP-4 `docs/rule-guard-decision`.
- Related: Dyno ADR [0034](../../apps/dyno/docs/adr/0034-newer-only-state.md) (newer-only state; item 12 is the first instance, and its
  decision 3 is where the lost wake-ups below belong), Dyno ADR [0025](../../apps/dyno/docs/adr/0025-supervisor-state-machine.md) §4
  (table-driven transitions, the family's own precedent), ADR [0091](0091-design-documents-pin-their-evidence.md), ADR
  [0096](0096-accepted-decisions-land-and-their-work-is-tracked.md); ER-11, ER-21, ER-22, ER-37, ER-41, ER-44, ER-46; rules 5, 40, 42.
- Evidence heads (ADR 0091), read 2026-12-03: `origin/main` = `7ce037363ffab3a88bc27cda28f3285e698cdc8c` (every file:line without a
  branch name); `origin/fix/dyno-agent-disk-reread-race` = `7500f273d45d3a01534b6c3d14fa4622ec9ede6c` (instance 1's second fix and its
  lesson, not on main).
- Released code: `git tag --contains 9df254216` (the commit that gave the re-read guard its wrong order) lists no tag, so instance 1 is in
  no release. For rows 2 and 3 the commit that last changed the guard line (`git blame`) is named; that shows the line shipped, not that
  its last change made the defect.
- Built on main: `proptest` (a dev dependency of `paddock-jobs`, `paddock-ipc`, `dyno-core` and others), `tools/paddock-dev/src/job_outcome.rs`,
  `docs/gates.toml`. Held on a branch: instance 1's fix (`fix/dyno-agent-disk-reread-race`). Prerequisites: none for option B; option C
  adds a testkit helper and a check, neither built. Nothing here is implemented.

## The class

**Two or more rules guard one decision (start, skip, remember, refuse, finish). They are written as a chain of early returns, at least one
of them has a side effect or maps to a different result, so their order decides the outcome for some combination of inputs. Each rule has a
test. The pair has none, so the wrong order passes every test.**

The invariant this ADR proposes: such a guard is one pure function over every input it reads, that returns an enum and changes nothing.
The caller applies the side effects of the variant after all rules were judged, and the test covers every combination of the inputs.

Why it is easy to write and hard to see:

- Each rule is right alone. "A request that comes while a read runs is not lost" and "at most once in 30 s" are both stated in the
  code's comments. They conflict only for one combination (a read runs **and** the request is inside its gap).
- In a chain of `if ... { side effect; return }` the first matching branch wins (DMN's *First* hit policy, below) and its side effect
  fires before the later rules are seen.
- Mutation testing does not reach it. cargo-mutants replaces function bodies, binary and unary operators, match arms with a wildcard and
  match guards; it does not reorder statements or early returns (<https://mutants.rs/mutants.html>, read 2026-12-03).
- When two threads feed the guard, which rule fires depends on timing (run 9602: a window of microseconds), so it shows as a rare flake.

## Evidence, stated plainly

About three instances, and one of them is a guard fixed twice. That is enough for ER-21 (a class seen twice), not a broad pattern: a
search of the whole repository found two more places where the order of two rules decides a result nobody wrote down, and one borderline.

### In the class

| # | Where | Rules, in the code's order | The combination that decides | Pair test | Standing |
|---|---|---|---|---|---|
| 1a | Dyno ADR 0034 item 12: `HardwareCentre::begin_reread` before `9df254216` (`apps/dyno/crates/dyno-agent/src/hardware.rs`) | `running \|\| inside the gap` in one condition: both refuse alike | a request while a read ran was dropped: a tool installed during a read showed only at the next slow cycle (hours). `9df254216` split the rules and put "remember" first, which made 1b | none | fixed, then 1b |
| 1b | `Reread::begin`, `hardware.rs:68` | (a) `running` → set `again`, refuse; (b) inside the gap → refuse | a `ToolOffer` poll ("at most once in 30 s", `handlers.rs:207`) that met a running read was remembered and a second read ran. Run 9602 (rule-54 run, job 57401): 2 reads, not 1; passed on retry | none on main | fixed on `fix/dyno-agent-disk-reread-race` (`7500f273d`): gap first, one test for the pair (`a_request_inside_its_gap_is_not_remembered_by_a_running_read`) |
| 2 | `crates/paddock-assistant/src/run.rs:133` `Gate::wait` | `decision.take()` → `Chosen`; cancelled → `Cancelled`; deadline → `TimedOut` | Stop has fired and a choice arrives: `Chosen` wins, the tool runs for a stopped turn and an Always allow is stored. A choice that arrives after the deadline, before the wake, beats `TimedOut`. Found by reading, not reproduced | each rule alone (`run.rs` tests, `tests/it/turns.rs`) | precedence unwritten; returns an enum already; D2. Line last changed in no tag |
| 3 | `apps/debrief/crates/debrief-agent/src/trigger.rs:229-238` `LogWatch::poll` | `seen = count` (consumed) → cooldown | matches that arrive in the cooldown are consumed and never fire later; cooldown first would fire once for them after it. Found by reading | `trigger/tests.rs` covers the pair only by accident | intent unwritten; D3. Line last changed in a commit in debrief-v1.0.0 and later |
| 4 | `apps/dyno/crates/dyno-agent/src/jobs.rs:91-93` with `intel_centre.rs:356` `coalesce_into_running` and the loop end `intel_centre.rs:343` | "a rebuild is in its loop" → covered (sets `dirty`); at the loop end, `cancelled` beats `dirty` | a request coalesced into a rebuild that is already cancelled is told it is covered, and the loop leaves: the edit is not indexed and no job starts. Found by reading | each alone | **borderline**: the two rules sit in two functions, and the loss is at the loop's end, so it is also ADR 0034's lost wake-up (below); routed with D5 |

Instance 1 is one guard fixed twice, each time in one order and each order wrong for one combination: (running, no gap) in 1a, (running,
inside the gap) in 1b. Neither fix had a test over all four combinations.

### Another class: a request lost at the end of a single-flight loop (Dyno ADR 0034, decision 3)

The loop decides to end outside the lock (or flag) that a new request asks under, so a request that comes in between is answered "covered"
and then nobody serves it. The order of two guards is not the cause; the missing hold is. Routed to D5 as ADR 0034 instances.

| Where | Shape |
|---|---|
| `apps/dyno/crates/dyno-agent/src/disk/centre.rs:700-718` `refresh_in_background_for` | a request between `relist_again.swap(false)` and `refreshing.store(false)` sets `relist_again` and returns; the loop has already ended. Found by reading |
| `apps/debrief/app/src-tauri/src/live.rs:474` `schedule_flush` | the flush flag is per window, the stop is per session: a new session's request finds the stopping session's loop holding the flag, and that loop leaves on its own stop. Found by reading |
| row 4 above | the cancelled rebuild leaves after a request was coalesced into it |

### Looked at, not this class

| Where | Why not |
|---|---|
| `apps/dyno/crates/dyno-agent/src/disk/centre.rs:584` `DiskCentre::tick` | a timer relist that lands during a listing is remembered and a second listing follows. No wrong result: no contract limits listings, and the second one is correct, only extra |
| `crates/paddock-jobs/src/job.rs:187` `JobRegistry::cancel` with `pool.rs:114` `spawn_job` | cancel against start is decided by a race across two locks, not by the order of two checks. A real question for `paddock-jobs` (a job started between the two reads shows Cancelled while it runs), worth its own fix and test; not handled here |
| `apps/debrief/app/src-tauri/src/jobs/queue.rs:451` `JobQueue::cancel` | already one `match` on the state; the precedence (a queued job is dequeued whether or not it is cancellable) is in one place |
| `apps/debrief/app/src-tauri/src/jobs/service.rs:151` `settle` | already one `match`: `Ok` with `done.cancelled` → Cancelled, `Ok` otherwise → Done, `Err` that is or whose job is cancelled → Cancelled, other `Err` → Failed. A panic is caught at `service.rs:499` (`catch_unwind`), where `Ok(Failed)` of a cancelled job also becomes Cancelled |
| `apps/spotter/crates/spotter-engine/src/check.rs:228` `check_one_job` | one guard (cancelled) after the gather; no second rule |

### Well ordered already (the pattern this ADR writes down)

- `apps/debrief/crates/debrief-ipc/src/process.rs:589` `begin_stop`: records the child's own exit (`note_own_exit`) before
  `mark_stopping`, "a crash stays a crash", and both orders of events have a test: `a_child_that_crashed_before_debrief_stops_it_stays_a_crash`
  (`tests/it/child_log.rs:80`) and `a_child_that_exits_as_debrief_closes_its_connection_is_stopped_by_debrief` (`child_log.rs:60`).
- `crates/paddock-health/src/notify/os/mod.rs:178` `OsNotifier::offer`: the pure `screen` runs before the limiter, which records; the pair
  has its test, `a_skipped_message_does_not_charge_the_limits` (`os/tests.rs:314`).
- `apps/pitcrew/crates/pitcrew-core/src/self_update.rs:30` `decide(started, now, busy) -> RestartDecision`: a `match` on the inputs, pure,
  tested per combination.
- `tools/paddock-dev/src/job_outcome.rs` `JobOutcome`: a job's conclusion is parsed once into an enum and every reader matches on it,
  "so the compiler makes each one decide skipped and cancelled on purpose" (docs/lessons.md, the redesign of 2026-11-25).
- `crates/paddock-throttle/src/lock.rs` `Taker::poll` with the pure `core::admission -> Admission`: ordered on purpose and documented
  (ER-43, the 2026-11-18 deadlock).
- Also fine: the Debrief live coalescer (`apps/debrief/app/src/app/live/coalescer.ts:51`), the Debrief snapshot gate (its side-effecting
  `tryAcquire` last), Dyno `service_ops.rs` `begin`, `paddock-guard` (timeout against completion under one lock), the Dyno geo and intel
  fetches (cache hit before the fetch floor), `paddock-updater` `auto_check_due`.

## Common practice (ER-37)

| Who | What they do about two rules on one decision | Source (read 2026-12-03) |
|---|---|---|
| tower (`ServiceBuilder`, 0.5.3) | Order is an explicit, documented configuration with its effect spelled out: "The order in which layers are added impacts how requests are handled." `buffer` then `concurrency_limit` allows 110 in flight; the other order allows 10 | <https://docs.rs/tower/latest/tower/builder/struct.ServiceBuilder.html> |
| tokio `select!` (1.54.1) | When several branches are ready, the default picks one at random; `biased;` polls "in the order they appear", and then "it becomes your responsibility to ensure that the polling order of your futures is fair" (the docs' example puts shutdown first). Cancel vs complete is a decision the author must make on purpose | <https://docs.rs/tokio/latest/tokio/macro.select.html> |
| Go `singleflight` (x/sync v0.25.0) | In-flight dedupe is its own component keyed by request: a duplicate "waits for the original to complete and receives the same results". Rate limiting is a different component composed around it, so the order is the composition, visible at the call site | <https://pkg.go.dev/golang.org/x/sync/singleflight> |
| DMN decision tables (OMG; Camunda 7.17 docs) | The *Unique* hit policy (the default) allows only one rule to match each input; "If more than one rule is satisfied, the Unique hit policy is violated." *First* lets rule order decide ("the output of the first satisfied rule") | <https://docs.camunda.org/manual/7.17/reference/dmn/decision-table/hit-policy> |
| Rust | "Matches in Rust are exhaustive: We must exhaust every last possibility in order for the code to be valid" (E0004 on a missed case). A `match` on the tuple of the inputs is a Unique-policy table the compiler checks | <https://doc.rust-lang.org/book/ch06-02-match.html> |
| Kubernetes admission (platform vendor) | The platform fixes the order of side-effecting and judging guards: "In the first phase, mutating admission controllers are run. In the second phase, validating admission controllers are run", and any rejection rejects the request. A plugin does not choose its own place in the chain | <https://kubernetes.io/docs/reference/access-authn-authz/admission-controllers/> |
| Property and interleaving tests | proptest checks "that certain properties ... are fulfilled for all inputs" and shrinks a failure "to a minimal test case"; loom (0.7.3) runs "an exhaustive check of your program's possible concurrent executions". Both are the tools for input spaces too large to list | <https://proptest-rs.github.io/proptest/intro.html>, <https://docs.rs/loom/latest/loom/> |
| This family | Dyno ADR 0025 §4: table-driven `(state, event) → (state', commands)` tests and a bounded exhaustive model check without a new dependency; `JobOutcome`; Pitcrew `self_update::decide` | above |

What the common practice says, in short: make the decision one place (a pure function, a decision table, a fixed phase order), make its
precedence explicit (an exhaustive `match`, a Unique hit policy, `biased;` with a reason), and test the whole input space (a table when it
is small, a property or an interleaving checker when it is not). Nobody common relies on a review line to see it.

The common-practice cost here: each in-class guard as a pure `decide` with an exhaustive `match` and a table test, and the rule written
down. That is option B below, about 1.0 agent-day.

## Options

| | Option | Agent-days | What it leaves |
|---|---|---|---|
| A | **Cheapest.** Land instance 1b's branch; fix 2 and 3 after D2 and D3, each with one pair test | about 0.5 | precedence still implied by line order; the next guard written as a chain |
| B | **Common practice (recommended).** Each in-class guard (1b, 2, 3) becomes a pure `decide(facts) -> Decision` with an exhaustive `match` and a hand-written table over every combination; rule NEW-guard-decision in docs/rules.md. A shared helper only on the rule of three: when a third table is written by hand, the third extracts the helper (rules 42, ER-22) | about 1.0 | a new chain is found only by a reader or by its failure |
| C | B, plus a shared `paddock_testkit::decision_table` helper now and a report-only check for the shape. **Kept only as an option: the check's recall is not measured** (below) | about 2.5 to 3 (1.5 to 2 beyond B), plus 0.5 to measure first | as B, with a heuristic finder of unknown recall |
| D | loom (or a model checker) over every concurrent guard | rejected | a new dependency and test style for every centre; ADR 0025 shows a bounded check without it where a state machine needs one |
| — | One line in review briefs | declined by the user (decision 230) | |

The lost wake-ups (D5) are outside these costs: about 1 agent-day as ADR 0034 instances, each with a seam test (estimate from reading).

### Why not the check now (option C's open question)

Revision 1 proposed a lexical check for "an `if` that writes state and returns, followed by another early return in the same `fn`". The
independent review measured what it would see: of the four places revision 1 said it would match, it matches only 1b; 4, the disk tick and
3 do not match as written (the write sits in another function, or after the guard). An approximate scan of main flags about 84 functions,
among them resets that have nothing to do with order (`trigger.rs:87`). Those numbers are the reviewer's approximate scan, not measured by
the author. A check with recall 1 of 4 and that many false positives costs more than it catches (ER-41). Revision 1's second finding
("a `decide` without a table") would fire on about 26 pure `decide` functions on main that are fine; it is dropped.

If C is wanted, its first package is a measurement, not a check: a prototype with one positive control per in-class instance (1a, 1b, 2,
3, each as a fixture that must go red) and its count of findings on main, read by hand into true and false. It becomes a check only when
it finds every in-class fixture and its false findings fit a list that lands on main first (ER-46). A `[[report_only]]` entry in
`docs/gates.toml` lives at most 14 days from its `since` (the file's sunset rule, lines 5-11); on that date the check is flipped to
blocking with its list on main, or removed. No longer date is proposed.

## Decision (proposed: option B)

1. **The shape.** A guard that decides one outcome from two or more rules is written as

   ```rust
   /// Every input the rules read, taken in one hold of the lock that orders them (Dyno ADR 0034).
   struct ReadFacts { running: bool, inside_gap: bool }
   enum ReadDecision { Start, Remember, Refuse(Why) }
   fn decide(f: ReadFacts) -> ReadDecision {
       let ReadFacts { running, inside_gap } = f;
       match (inside_gap, running) {
           // A request "at most once in its gap" never causes a read inside it, running or not (run 9602).
           (true, true) => ReadDecision::Refuse(Why::Gap),
           (true, false) => ReadDecision::Refuse(Why::Gap),
           (false, true) => ReadDecision::Remember,
           (false, false) => ReadDecision::Start,
       }
   }
   ```

   The struct is destructured without `..`, so a new field does not compile until `decide` reads it. Every combination is its own arm, with
   no catch-all, so a new input or rule does not compile until each combination has an answer (Rust's exhaustive match, DMN's Unique
   policy checked by the compiler). The caller applies the side effects of the variant it got (`Remember` sets `again`, `Start` marks
   running). A continuous input (a time, a count) enters as the answer of its own rule (`inside_gap`), computed from an injected clock.

2. **The test** is a table with one row per combination, written by hand in the test (four rows here), so the pair is visible in review.
   Above about 64 rows a test uses proptest (already a dev dependency). A guard fed by events in time also gets a test of each order of
   its events (ADR 0025 §4 style), written by hand while there are fewer than three such tests.

3. **The rule**, written in docs/rules.md as `NEW-guard-decision.` (numbered at landing): "A guard that decides one outcome from two or
   more rules is one pure decision over all of its inputs, an exhaustive `match` with no catch-all over an input that has a rule of its
   own; its test covers every combination. A third such table written by hand extracts the shared helper." It refines rule 40 (ER-21).

4. **The instances in the class:**
   - 1b: lands as on `fix/dyno-agent-disk-reread-race` (WP-0), then moves to `decide` with the four-row table above.
   - 2: the precedence is written as a decision. Proposed: a stopped turn never runs a tool, so `Cancelled` beats a late `Chosen`, and a
     choice after the deadline is `TimedOut` (D2).
   - 3: the precedence is written as a decision; which one is D3.
   - 4 (borderline) and the lost wake-ups go to Dyno ADR 0034 (D5).

## What it removes (one in, one out)

Removed: the one-instance rule line of the 2026-12-02 lesson ("A guard with a rate limit judges the limit before it remembers a request",
on `fix/dyno-agent-disk-reread-race`), replaced by a pointer to NEW-guard-decision when both land. Nothing else is removed.

Outcomes and replacements, not removals: `Reread`'s hand-written pair test becomes its table; instances 2 and 3 gain a written
precedence. Added: one rule and three small tables. Option B adds no check, no register entry and no helper.

## Work packages (option B)

| WP | What | Agent-days | Depends on |
|---|---|---|---|
| WP-0 | Land `fix/dyno-agent-disk-reread-race` (1b) as it is | 0 (built; train work) | none |
| WP-1 | Dyno: `Reread::begin` to `decide` with the four-row table; the test of the old order (red on `9df254216`'s order) kept as the failing-first proof (ER-11) | 0.25 | WP-0 |
| WP-2 | `paddock-assistant` `Gate::wait` (2): a failing test for the chosen precedence first, then `decide` and its table; the apps that use `paddock-assistant` build in the same change (rules 42, 43) | 0.25 | D2 |
| WP-3 | Debrief `LogWatch::poll` (3): `decide` and its table for the chosen behaviour | 0.25 | D3 |
| WP-4 | Rule NEW-guard-decision in docs/rules.md, the lesson's class line, the pointer replacing the one-instance rule line | 0.25 | none |

Total for B: about 1.0 agent-day. A: about 0.5. C: B plus 0.5 to measure a prototype, then about 1.0 for the check and 0.5 for the helper
if the measurement holds, so 1.5 to 2 beyond B; that would need the user's yes (ER-37). These are estimates from reading.

## Decisions for the user

| # | Question | Recommended | Who |
|---|---|---|---|
| D1 | Option A, B or C | **B** (common practice, about 1.0 agent-day). C only after its measurement, and then 1.5 to 2 days beyond B needs a yes | user: **B** (2026-12-03, in chat) |
| D2 | `Gate::wait` (2): when Stop and a choice meet, which wins? | Stop: a stopped turn never runs a tool and stores no Always allow | user: **Stop** (2026-12-03, in chat) |
| D3 | Debrief log trigger (3): matches in the cooldown are dropped (today) or fire once after it | keep today's behaviour, written as the decision and tabled | user: **keep dropping** (2026-12-03, in chat) |
| D5 | The lost wake-ups (Dyno disk relist, Debrief live flush, row 4) | fixed as Dyno ADR 0034 instances, each with a seam test, about 1 agent-day | coordinator |

(D4 of revision 1, the check's scope and date, is gone with the check.)

## Consequences

- A guard's precedence is written once, in a `match`, and a reviewer reads it as a table; the order of `if`s no longer carries meaning
  for the guards this rule covers.
- Tables grow as 2^n for booleans; above about 64 rows a test uses proptest.
- Nothing finds a new chain automatically. The rule and the tables stop the known instances and make a fourth one a rule breach in review;
  the third hand table triggers the helper, and a measured check can be proposed then.
- Not checked for this ADR: no instance among 2, 3 and 4 was reproduced; the TypeScript of the apps and `ui/` was searched by pattern only
  (the two TypeScript guards read, the live coalescer and the snapshot gate, are well ordered); the check numbers are the reviewer's
  approximate scan.
