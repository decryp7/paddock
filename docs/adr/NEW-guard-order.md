# NEW. A guard that decides one outcome from several rules is one pure decision over all of them, and every combination is tested

- Status: **Proposed** 2026-12-03. Every decision below is **Proposed: researcher**; none is approved. User decision 230 (2026-12-03, in chat)
  asks for this redesign ADR and declines the cheap option "one line in review briefs"; it sets the scope only and approves no design
  decision. The number is assigned at landing (the `NEW-` rule of AGENTS.md).
- Related: Dyno ADR [0034](../../apps/dyno/docs/adr/0034-newer-only-state.md) (newer-only state; item 12 is the first instance), Dyno
  ADR [0025](../../apps/dyno/docs/adr/0025-supervisor-state-machine.md) §4 (table-driven transitions and a bounded model check, the
  family's own precedent), ADR [0091](0091-design-documents-pin-their-evidence.md), ADR [0096](0096-accepted-decisions-land-and-their-work-is-tracked.md); ER-11, ER-21, ER-22, ER-33, ER-37, ER-41,
  ER-44, ER-46; rules 5, 40, 42, 55.
- Evidence heads (ADR 0091), read 2026-12-03: `origin/main` = `7ce037363ffab3a88bc27cda28f3285e698cdc8c` (every file:line without a
  branch name); `origin/fix/dyno-agent-disk-reread-race` = `7500f273d45d3a01534b6c3d14fa4622ec9ede6c` (instance 2's fix and its lesson,
  not on main).
- Released code: `git tag --contains 9df254216` (ADR 0034's re-read guard, instance 2's cause) lists no tag, so instances 1 and 2 are in no
  release. For the other rows the commit that last changed the guard line (`git blame`) is in the tags named in the table; that shows the
  line shipped, not that its last change made the defect.
- Built on main: `proptest` (dev dependency of `paddock-jobs`, `paddock-ipc`, `dyno-core` and others), `paddock_testkit::cases`,
  `tools/paddock-dev/src/job_outcome.rs`, the report-only check machinery (`docs/gates.toml` `[[report_only]]`, C174 as the model),
  cargo-mutants (`mutants.yml`, report-only). Held on a branch: instance 2's fix (`fix/dyno-agent-disk-reread-race`). Prerequisites this
  ADR adds: `paddock_testkit::decision_table` (WP-1) and the check (WP-5). Nothing here is implemented.

## The class

**Two or more rules guard one decision (start, skip, remember, refuse, reuse, finish). They are written as a chain of early returns, at
least one of them has a side effect or maps to a different result, so their order decides the outcome for some combination of inputs. Each
rule has a test. The pair has none, so the wrong order passes every test.**

The invariant this ADR proposes: such a guard is one pure function over every input it reads, that returns an enum and changes nothing.
The caller applies the side effects from the enum after all rules were judged. The test runs every combination of the inputs as a table,
and for guards fed by events in time, every order of a small set of events.

### Why the class is easy to write and hard to see

- Each rule is right alone. "A request that comes while a read runs is not lost" and "at most once in 30 s" are both stated in the
  code's own comments. Their conflict exists only for one input combination (a read runs **and** the request is inside its gap).
- A chain of `if ... { side effect; return }` hides the combination. The first matching branch wins (DMN calls this the *First* hit
  policy, below), and the side effect fires before the later rules are seen.
- Mutation testing does not reach it. cargo-mutants replaces function bodies, binary and unary operators, match arms with a wildcard and
  match guards; it does not reorder statements or early returns (<https://mutants.rs/mutants.html>, read 2026-12-03). A swapped pair of
  guards is not a mutant it generates.
- When the guard is fed by two threads, which rule fires depends on timing (run 9602: a window of microseconds between the reader
  returning and `end_reread`). So the defect shows as a rare flake, not as a failure.

## Instances

### Seen (the two that make it a class, ER-21)

| # | Where | Rules, in the order the code had them | What went wrong | Status |
|---|---|---|---|---|
| 1 | Dyno ADR 0034 item 12, `request_reread` / `HardwareCentre::begin_reread` before `9df254216` (`apps/dyno/crates/dyno-agent/src/hardware.rs`) | `running \|\| last.elapsed() < min_gap` in one condition: both rules refuse the same way | "a re-read asked for while one ran was dropped": a tool installed during a read was not shown until the next slow cycle (hours). The fix (`9df254216`, ADR 0034) split the condition into two guards and put the remembering rule first | fixed by `9df254216`, which made instance 2 |
| 2 | `Reread::begin`, `hardware.rs:68` on main | (a) `running` → set `again`, refuse; (b) `last.elapsed() < min_gap` → refuse | a `ToolOffer` poll ("at most once in 30 s", `handlers.rs:207`) that met a running read was remembered and a second read followed. Run 9602 (rule-54 run, job 57401), `asking_for_the_tool_offer_reads_the_disks_again_at_once_and_not_more_than_every_30_seconds`: 2 reads, not 1; passed on retry | fixed on `fix/dyno-agent-disk-reread-race` (`7500f273d`): gap first, both rules in one function, one test for the pair (`a_request_inside_its_gap_is_not_remembered_by_a_running_read`, `hardware.rs:512` there). Lesson on that branch, "The tool offer's ... re-read ran twice" |

Instances 1 and 2 are one guard fixed twice, each time with one order, each order wrong for one combination: (running, no gap) in 1,
(running, inside the gap) in 2. Neither fix had a test over all four combinations of `running` × `inside the gap`, and with `min_gap`
= 0 or 30 s, both kinds of caller.

### Found by reading for this ADR (not reproduced; ER-28: none is a confirmed cause)

A read-only search of `crates/`, `apps/*`, `tools/` and `ui/` on `origin/main` for the shapes "rate limit vs in-flight dedupe", "cancel
vs complete", "lock vs cache", "admission vs queue", "stop vs register" and "precedence chain". Each row was read again by the author at the
line given. "Pair test" means a test that sets both rules' inputs at once.

| # | file:line, function | Rules in their order | The combination that decides | Pair test | Line last changed in | Standing |
|---|---|---|---|---|---|---|
| 3 | `apps/dyno/crates/dyno-agent/src/jobs.rs:91-93` `Jobs::start` with `intel_centre.rs:356` `coalesce_into_running` and the loop end `intel_centre.rs:343` | start: a rebuild is active → `coalesce_into_running` sets `dirty` and the request is answered with the running job. Loop end: `(!moved && !dirty) \|\| cancelled` → leave | the running rebuild is cancelled but still in its pass: the request is told it is covered, then the loop leaves because cancel beats `dirty`. The edit is not indexed and no job starts. Checking cancel inside `coalesce_into_running` would start a job of its own | no: `intel_centre.rs` tests cover coalesce alone and cancel alone | no tag | **real shape**, same as 2 (a remembered request vs a second rule) |
| 4 | `apps/dyno/crates/dyno-agent/src/disk/centre.rs:584` `DiskCentre::tick` with `:700` `refresh_in_background_for` | the timer's own gap (`age < interval`, age from the end of the last listing) → every 5th tick a relist through the single-flight guard, which **remembers** (`relist_again`) when a listing runs | a timer relist that lands while a system-event listing runs is remembered, so a second listing follows at once. The timer is a rate-limited caller entering a never-lose-a-request rule: the shape of 2 | `:1787` covers ticks during the start listing only (age `None`) | dyno-v1.1.0 | **plausible**, same shape as 2 |
| 5 | `apps/debrief/app/src-tauri/src/live.rs:474` `schedule_flush` | `flush_scheduled.swap(true)` (one flush per window) → return; the flush loop leaves on its own session's `stop` | a flush loop of the session that is stopping holds the flag; a new session's request finds it set and returns; the old loop then sees its stop, clears the flag and leaves. The new session's held events wait for its next file change | none found | debrief-v1.0.0 and later | **plausible**, lost request |
| 6 | `crates/paddock-assistant/src/run.rs:133` `Gate::wait` | `decision.take()` → `Chosen`; `cancel.is_cancelled()` → `Cancelled`; deadline → `TimedOut` | the user chose Allow (or Always allow) and Stop had already fired: `Chosen` wins, the tool runs for a stopped turn and `AlwaysAllow` is stored. A choice that arrives after the deadline but before the wake beats `TimedOut` | each alone (`run.rs` tests, `tests/it/turns.rs`) | no tag | **real order dependence**, precedence not written down; returns an enum already |
| 7 | `apps/debrief/crates/debrief-agent/src/trigger.rs:229-238` `LogWatch::poll` | `seen = count` (consumed) → cooldown | matches that arrive in the cooldown are consumed and never fire later. Cooldown first would fire once for them after it | `trigger/tests.rs` covers the pair by accident only | debrief-v1.0.0 and later | **real order dependence**, intent unstated |
| 8 | `crates/paddock-jobs/src/job.rs:187` `JobRegistry::cancel` with `pool.rs:114` `spawn_job` | cancel: not terminal → set token → state `Queued` → `finish(Cancelled)`. Pool: state `Cancelled` → refuse, else `run` | not decided by order but by a race: the two reads of the state and the pool's start are under different locks, so a job that the pool starts between them is shown Cancelled while it runs, and its own end is then refused | sequential only (`tests/it/pool.rs`, `tests/it/reporter_and_jobs.rs`) | dyno-v1.0.0, v0.2.0 and later | **plausible**; cancel vs start decided by timing |
| 9 | `apps/debrief/app/src-tauri/src/jobs/queue.rs:451` `JobQueue::cancel` | `Queued` → dequeue; `!cancellable` → `NotCancellable`; else stop | a queued job that is not cancellable is dequeued. Swapped, it answers `NotCancellable`. Probably intended (it has not started) | no (the test starts the job first) | not checked | **order-dependent, untested**; returns an enum already |
| 10 | `apps/debrief/crates/debrief-ipc/src/process.rs:122` `ExitNote::write` | `written` (once) → `stopping` → the real status | a child that crashes while Debrief is stopping it is logged `StoppedByDebrief`. Documented ("whatever its status"), but `supervisor.rs` `kill_after_failure` says "a crash stays a crash" | not found | not checked | **documented precedence, untested** |
| 11 | `apps/debrief/app/src-tauri/src/jobs/service.rs:151` `settle` | `Ok` → Done (even when cancelled); `Err` and cancelled → Cancelled; panic → Failed | precedence chain; reordering changes the verdict | not found as a pair | not checked | **order-dependent by design, untested** |
| 12 | `apps/spotter/crates/spotter-engine/src/check.rs:228` `check_one_job` | gather done → `is_cancelled()` → record | a gather that finished just before Cancel is thrown away. Cancel beats complete by order | not found | not checked | **plausible, benign** |

### Well ordered already (the pattern this ADR generalises)

- `crates/paddock-health/src/notify/os/mod.rs:178` `OsNotifier::offer`: the pure `screen` (level, seen, quiet hours) runs before the
  limiter, which records; the pair has its test, `a_skipped_message_does_not_charge_the_limits` (`os/tests.rs:314`). Inside the limiter,
  cooldown vs burst changes only the reported reason and has no pair test.
- `apps/pitcrew/crates/pitcrew-core/src/self_update.rs:30` `decide(started, now, busy) -> RestartDecision`: a `match` on the inputs, pure,
  tested per combination.
- `tools/paddock-dev/src/job_outcome.rs` `JobOutcome`: after the "skipped job read as clean" class (docs/lessons.md, the sccache hang
  entry's redesign of 2026-11-25), a job's conclusion is parsed once into an enum and every reader matches on it, "so the compiler makes
  each one decide skipped and cancelled on purpose".
- `crates/paddock-throttle/src/lock.rs` `Taker::poll` and `core::admission -> Admission`: many ordered steps, ordered on purpose (ER-43,
  the 2026-11-18 deadlock) and documented; `admission` is pure.
- Also fine: the Debrief live coalescer (`apps/debrief/app/src/app/live/coalescer.ts:51`), the Debrief snapshot gate (the side-effecting
  `tryAcquire` last), Dyno `service_ops.rs` `begin` (quitting checked before and after registering), `paddock-guard` (timeout vs
  completion settled under one lock), Dyno geo and intel fetch (cache hit before the fetch floor), `paddock-updater` `auto_check_due`.

### Not this class (routed elsewhere)

- `DiskCentre::refresh_in_background_for` (`disk/centre.rs:700-718`): a request between the loop's `relist_again.swap(false)` and
  `refreshing.store(false)` sets `relist_again` and returns, and the loop has already decided to end: the request waits for the next one
  (which then lists twice). That is Dyno ADR 0034's class (the decision to end is not taken under the lock the start asks under, its
  decision 3). Found by reading, not reproduced; proposed as an ADR 0034 instance, not handled here.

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

The common-practice cost here: fix each found instance as a pure `decide` with an exhaustive `match` and a table test, and write the rule
down. That is option B below, about 2.5 agent-days.

## Options

| | Option | Agent-days | What it leaves |
|---|---|---|---|
| A | **Cheapest.** Land instance 2's branch; fix 3, 4, 5 and 6 one by one, each with one pair test | about 1.5 | the next guard written as a chain; 7 to 12 untested; nothing finds a new one |
| B | **Common practice.** A, but each fix is a pure `decide(facts) -> Decision` with an exhaustive `match` and a test over every combination (hand-written tables); 7 to 12 get their precedence written down and their table; rule NEW-guard-decision in docs/rules.md | about 2.5 | a new chain is found only by a reader; each table is written its own way |
| C | **Recommended.** B, plus one shared helper `paddock_testkit::decision_table` that runs every combination and every order of a small event set and names the missing rows, plus a report-only check that finds the shape in production code and a `decide` with no table | about 4 (1.5 beyond B) | guards whose rules live in two functions on two threads (8): the check sees one function; those keep a seam test (ADR 0034 style) |
| D | loom (or a model checker) over every concurrent guard | rejected | a new dependency and a test style for every centre, far beyond the need; ADR 0025 shows a bounded exhaustive check without it where a state machine needs one |
| — | One line in review briefs | declined by the user (decision 230) | |

**C is 1.5 agent-days beyond the common practice (B), so it needs the user's yes (ER-37).**

## Decision (proposed: option C)

1. **The shape.** A guard that decides one outcome from two or more rules is written as

   ```rust
   /// Every input the rules read, taken in one hold of the lock that orders them.
   struct ReadFacts { running: bool, inside_gap: bool }
   enum ReadDecision { Start, Remember, Refuse(Why) }
   fn decide(f: ReadFacts) -> ReadDecision {
       match (f.inside_gap, f.running) {
           (true, _) => ReadDecision::Refuse(Why::Gap),      // the gap wins: written, not implied by line order
           (false, true) => ReadDecision::Remember,
           (false, false) => ReadDecision::Start,
       }
   }
   ```

   The facts are read in one hold of the lock that orders the work (ADR 0034's rule), `decide` is pure, and the caller applies the
   side effects of the variant it got (`Remember` sets `again`, `Start` marks running). The `match` is on the tuple of the inputs, with
   no catch-all arm over a boolean that has a rule of its own, so a new input or a new rule does not compile until every combination
   has an answer (Rust's exhaustive match: DMN's Unique policy, checked by the compiler). A continuous input (a time, a count) enters as
   the answer of its own rule (`inside_gap`), computed from an injected clock.

2. **The test.** `paddock_testkit::decision_table` (WP-1), about 150 lines in the testkit beside `cases`:
   - `exhaustive(inputs, decide, expected)`: each input type lists its values (`bool`, or a small enum through a `Finite` trait); the
     helper runs the cartesian product (refuses more than 4,096 rows: above that, use proptest), compares each with the expected row, and
     panics listing **every** wrong and every missing row, not only the first. The expected table is written as rows in the test, one per
     combination, so the pair is visible in review.
   - `every_order(events, apply, invariant)`: for a guard fed by events in time (begin, end, cancel, a second request), applies each
     permutation of up to 7 events (5,040 orders) to a fresh state and checks the invariant after each step; a failure prints the order.
     This is the ADR 0025 bounded check, made shared (rule 42, ER-22).
   - A positive control in its own tests: a guard with its two rules swapped fails `exhaustive` naming the row, and fails `every_order`
     naming the order.

3. **The check** (WP-5), one Rust file `tools/paddock-dev/src/check/c<n>.rs`, id from `./dev check new-id --reserve` when WP-5 starts
   (not reserved now: nothing is implemented). Read like C174 (masked comments and literals, production lines only), in
   `crates/`, `apps/*/crates`, `apps/*/app/src-tauri` and `tools/`. Two findings:
   - **remember-and-refuse:** in one `fn`, an `if` (or `match` arm) that both writes state (an assignment to a field, `.store(`, `.swap(`,
     `.insert(`, `fetch_add`) and returns, followed in the same `fn` by another early return. That is instances 2, 3 (`coalesce_into_running`
     plus its caller's chain), 4 and 7. It is a heuristic by design: a write after a `?` or through a helper is not seen.
   - **decision without table:** a `fn decide` or a function returning a type named `*Decision` whose file and tests name neither
     `decision_table` nor a `#[test]` that calls it with every variant. Existing `decide` functions are reported, not waived.

   Report-only (ER-41) until its first green run on the real tree, with a `[[report_only]]` entry in `docs/gates.toml` (owner: this
   class; review by 2027-01-15). No baseline file (ER-46): the report is the starting list. If by the review date it found nothing real
   beyond this ADR's list, it is deleted (ER-41), and the rule and the helper stay.

4. **The rule**, written in docs/rules.md as `NEW-guard-decision.` (numbered at landing): "A guard that decides one outcome from two or
   more rules is one pure decision over all of its inputs, an exhaustive `match`, read in one hold of the lock that orders the work; its
   test covers every combination, and for a guard fed by events in time, every order of them." It refines rule 40 (ER-21).

5. **The instances**, fixed through 1 and 2:
   - 2: lands as on `fix/dyno-agent-disk-reread-race`, then moves to `decide` with the four-row table.
   - 3: `coalesce_into_running` takes the cancel token's state as a fact: a cancelled rebuild does not cover a request, so a job of its own
     starts.
   - 4: the timer's relist enters the same decision with its gap: a gap-limited caller is refused, never remembered (as in 2).
   - 5: the flush flag belongs to the session (its stop token) or the decision takes the session as an input: a new session's request is
     never covered by a stopping session's loop.
   - 6: the order is written as a decision (proposed: a stopped turn never runs a tool, so `Cancelled` beats a late `Chosen`; user
     decision D2).
   - 7, 9, 10, 11, 12: no behaviour change proposed; each precedence is written in the `match` and gets its table. 7's intent needs a
     decision (D3).
   - 8: not a check-order defect but a race: the reporter's `Queued → Running` and `Queued → Cancelled` become one compare-and-set under
     the reporter's lock, with an `every_order` test over (cancel, pool start, body end).

## What it removes (one in, one out)

- The class's flakes: run 9602's FLAKY retries of the tool-offer test, and the same shape in 3 to 5 before it shows.
- The per-instance hand-written pair tests: `Reread`'s two unit tests (on the fix branch) and the tables written by hand in B become one
  call each.
- The per-instance rule line of the 2026-12-02 lesson ("A guard with a rate limit judges the limit before it remembers a request"): replaced
  by a pointer to NEW-guard-decision when both land.
- The two-lock check-then-act in `JobRegistry::cancel` (8).
- Adds: one testkit module (about 150 lines), one report-only check with its controls and its gates.toml entry, one rule. The check has a
  review date and is deleted if it catches nothing real by then.

## Work packages

| WP | What | Agent-days | Depends on | Option |
|---|---|---|---|---|
| WP-0 | Land `fix/dyno-agent-disk-reread-race` (instance 2) as it is | 0 (already built; train work) | none | A, B, C |
| WP-1 | `paddock_testkit::decision_table`: `exhaustive`, `every_order`, the `Finite` trait for `bool` and small enums, the row cap, the full missing-row report, positive controls; doc in crates/README.md | 0.5 | none | C |
| WP-2 | Dyno: `Reread` to `decide` (2), the timer relist through it (4), `coalesce_into_running` with the cancel fact (3); each with a failing test first (ER-11), then its table | 0.75 | WP-1 (C) or none (B) | A (0.5), B, C |
| WP-3 | Debrief: `schedule_flush` per session (5), `LogWatch::poll` (7, after D3), tables for `JobQueue::cancel` (9), `ExitNote::write` (10), `settle` (11); Spotter `check_one_job` table (12) | 0.75 | WP-1 (C) | A (0.5 for 5 only), B, C |
| WP-4 | Shared crates: `Gate::wait` precedence (6, after D2), `JobRegistry::cancel` and `spawn_job` as one transition with an `every_order` test (8); the apps that use `paddock-jobs` in the same change (rules 42, 43) | 0.75 | WP-1 (C) | A (0.5), B, C |
| WP-5 | The check: `c<n>.rs`, `tests/it/check_c<n>.rs` with a positive control (the pre-`7500f273d` `Reread::begin` as a fixture goes red, the `decide` form stays green), `docs/gates.toml` `[[report_only]]`, first run on the real tree recorded | 1.0 | WP-1 | C |
| WP-6 | Rule NEW-guard-decision in docs/rules.md, the lesson's class line, the pointer replacing the per-instance rule line | 0.25 | none | B, C |

Totals: A about 1.5, B about 2.5, C about 4 agent-days. These are estimates from reading, not from a design of each fix (the fixes of 5
and 8 touch threads and may grow).

## Decisions for the user

| # | Question | Recommended | Who |
|---|---|---|---|
| D1 | Option A, B or C | **C**, which is 1.5 agent-days beyond the common practice B (needs the user's yes, ER-37). B if the check and the helper are not worth it | user |
| D2 | `Gate::wait` (6): when Stop and a choice meet, which wins? | Stop: a stopped turn never runs a tool and stores no Always allow | user (behaviour of the assistant) |
| D3 | Debrief log trigger (7): matches in the cooldown are dropped (today) or fire once after it | keep today's behaviour, written down and tabled | user (behaviour of an alert) |
| D4 | The check's review date and scope | 2027-01-15; production Rust in `crates/`, `apps/*`, `tools/`; TypeScript later only if a TS instance is found | coordinator |
| D5 | The lost wake-up in `refresh_in_background_for` | an ADR 0034 instance, fixed there with its seam test | coordinator |

## Consequences

- A guard's precedence is written once, in a `match`, and a reviewer reads it as a table. The order of `if`s no longer carries meaning.
- Tables grow as 2^n for booleans. Above 4,096 rows the helper refuses and the test uses proptest (already a dev dependency).
- Guards split across threads (8) are still a race problem: the table covers the decision, `every_order` covers a sequential model of the
  events, and real interleavings stay with seam tests. Not loom (D, rejected).
- Not checked for this ADR: no instance among 3 to 12 was reproduced; the TypeScript of the apps and `ui/` was searched by pattern only
  (the two TypeScript guards read, the live coalescer and the snapshot gate, are well ordered).
