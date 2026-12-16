# Remote gate rows (design)

Status: design, 2026-12-16, user decision 481a. Branch `feat/remote-gate-rows`, base `origin/main` `1cdc9cc9f0` (read: `gate_rows.rs`,
`pre_push/{push_shape,detached_slow,train_split}.rs`, `ci_runs/{slow_record,schedule_skip,dispatch,trial}.rs`, `test_cache/key.rs`,
`host_tests.rs`, `docs/ci-schedules.md`, `.gitea/actions/runner-wait`). Nothing here is built on `origin/main`; "Built" below names what
this branch adds.

## Why

The Mac's 15-minute load is about 17. Push gates queue behind each other in throttle while the CI runners sit idle (three Linux slots,
`conformance/ci/runner-slots.json`). The heavy rows of a push (the host tests `tests <ws>` and `overlap-tests <ws>`, the host Clippy and
the xwin Clippy) are CPU work with no need of the Mac, except where the code is OS-specific. Decision 481a: they run as one short job
on an idle Linux runner; the fast static rows stay local; a train, a landing or the nightly always goes first. ER-9 is amended for
those rows only: lint and type-check of the touched files stay local.

## Which rows move

The table is `gate_rows::ROWS`; a new field `remote: Remote` (`No`, `Linux`, `Split`) says where a row may run. One declared place (ER-22).

| row | placement | why |
|---|---|---|
| `tests <ws>`, `text-audits <ws>` | `Split`: the Linux job runs every reached package; the Mac keeps only the packages the derived OS placement marks for macOS (`os_placement`, `host_tests::HostTests`) | ER-52: an OS-independent test runs on Linux only. CI already scopes its macOS leg this way ("OS-scoped tests", `docs/ci-schedules.md`). |
| `overlap-tests <ws>` | `Split`, same rule | same tests, on the merged tree |
| `clippy <ws>` (host target) | phase 2: `Split` (Linux job for the code with no macOS `cfg`; the Mac keeps what has) | Linux Clippy is already CI's (rule 101); the macOS-`cfg` code needs the Mac |
| `clippy-windows <ws>` | phase 2: `Linux` (xwin runs on Linux) | needs `cargo-xwin` and the MSVC target in the CI image: **not checked**, see Questions |
| `fmt`, `lockfile`, `conformance`, `gates-register`, `goldens`, `registrations`, `commit-lint`, `port-claims`, `job-model`, ... | `No`: stay local | fast static rows, seconds; a network round trip costs more than they do |
| `member-audits`, `conformance-tests` | `No` for now | they read the tool's own build; re-measure after phase 1 |
| `rule54` | `No` | already a CI dispatch of its own |

What cannot move, by name: macOS-only and Windows-only tests. The macOS half of a `Split` row stays on the Mac (local, through throttle as
today); Windows tests stay CI's Windows leg (rule 101: no VM here). A package that is in the derived placement for macOS runs on the Linux
job too: the Linux half is a superset, the Mac half the OS-specific subset. A row's verdict is the AND of its halves; a half that is not
measured makes the row not measured (ER-33).

## How the tree reaches the runner

Not an upload: the existing trial-ref mechanism (`ci_runs/trial.rs`: the tool's own clone, `merge-tree` and `commit-tree`, hooks off, no
checkout). A developer's push already sends `refs/heads/<branch>`; the remote job needs a ref whose name the workflow can trigger on and
the janitor can tell from a branch. The tool pushes `refs/heads/gate/<branch>/<short sha>` pointing at the pushed commit itself (a push of
a commit origin already holds sends no objects; no merge, so the row judges the branch as pushed, the same tree the local rows judge). For
`overlap-tests`, `merge sync-member` and `merge ready-check` the tree is the merged tree: `sync/<member>/<sha>` already exists for
sync-member; ready-check, which today writes no ref, pushes `gate/ready/<branch>/<sha>` of its scratch merge (its "pushes nothing" line in
AGENTS.md is amended for this one ref, only when `--remote` is on). The push hook skips `gate/*` pushes of the tool itself (a `Scratch`
shape, `push_shape::SCRATCH_PREFIXES` grows by `refs/heads/gate/`). Refs are never deleted by an agent or by a tool an agent runs (user decision 484); a CI prune workflow, built apart, removes them, and
until it lands the driver only lists the stale ones for the user's script (`remote_driver::stale_refs`). The landing-held reader never reads them.

## The job

A new workflow `.gitea/workflows/gate-rows.yml`, `workflow_dispatch` only (inputs `dispatch_id`, `sha`, `rows` as a JSON list,
`filters`), one Linux job in the CI image, `concurrency: gate-rows` with `cancel-in-progress: false`. **Gitea's semantics (read 2026-12-17, go-gitea/gitea main 255eee7: `models/actions/run.go:404`
`getConcurrencyEntriesToReplace` returns the blocked runs of the group (`GetConcurrencyWaiters`, line 382) when `cancel-in-progress` is false, and
`services/actions/clear_tasks.go:137` `PrepareToStartRunWithConcurrency` cancels them before the new run is started): a new run of the group cancels the older run still blocked in it,** so a second dispatch would
cancel the first one's pending run. The driver therefore starts no job while another gate job is unfinished (`remote_rows::decide`: the rows run on the Mac), and the
group is only the safety net for a race. At most one gate job holds a Linux slot (a train always finds two free of three). Steps: checkout the sha, `./dev ci gate-yield` (below), `./dev ci test-cache run
--workspace <ws> --filter <f>` per row (the same command the local row builds, `tests_rows::test_cache_args`, so one builder of the
command, ER-22), the job record (`ci_runs/job_record.rs`, decision 172) with each row's verdict. The test cache's Linux-X64 records go to
the shared store that CI's Linux legs already write, so a package a train or CI already passed is not run again (ER-49), and a later CI leg
reuses what this job passed.

## How results come back

`./dev ci dispatch gate-rows.yml --ref gate/... --max <d>` prints `run <id>` held by its dispatch token (ER-51; never "the newest run").
The job prints one `gate-row-verdict` line per row carrying the run's dispatch id; the driver reads only lines with its own id. A new reader `ci_runs/remote_rows.rs` takes that run and returns one verdict per row from the job record: `passed`, `failed` (the first
error line), `not measured` (yielded, cancelled, runner lost, record missing). The driver writes **the same slow-row record**
(`ci_runs/slow_record.rs`, `<state>/slow-rows/<sha>.json`, finished with each row's verdict) once both halves are in; `train_split::
SlowState`, `landing-held`, `held_rows` (the member gate) and the detached-slow `Decision::Held` read it unchanged, so there is one
record and one reader (ER-22, ER-49). Each row in it carries `"where": "remote:<run id>"` or `"local"` so a reader can say where it ran;
the readers ignore the field. A replay shape (`record-fixture`) of a real gate run is added once the first real run exists (a fixture
cannot be recorded before the workflow runs once on the server; ER-33: stated, not invented).

## Priority: a train, a landing or the nightly wins

Three layers, the cheapest first:

1. **Before sending** (`dispatch.rs`, `TrainFirstProbe`, `goes_first`): a gate dispatch is not a train's, so it already yields to an
   unfinished `train/*` run. Extended: it also yields to a `push` run on `main` (a landing) and to a `schedule` run of `nightly.yml`.
   One predicate, `goes_first`, grows by those two; the gate dispatch asks no further.
2. **At the job's start and while it runs** (`./dev ci gate-yield`, built on `schedule_skip::read`): the same read, exit 0 = go. The job
   polls it every 30 s beside the tests; on a train, landing or nightly run it stops its nextest (SIGTERM through the tool's handle, ER-51)
   and records every unfinished row `not measured: yielded to <run>`. A hang detector, not a speed limit (ER-12).
3. **Capacity**: one gate job at a time (the concurrency group), so even a missed yield leaves two slots.

A yielded or lost job is `not measured`, never green, never failed. The driver then decides by `remote_rows::next_step` (pure): wait and
dispatch again (a train is queued, bounded by `--max`), or fall back local.

## Runner offline, busy, or the API unreadable: fall back, loudly

`remote_rows::decide(Facts) -> Plan` is pure and total: remote is chosen only when the Actions API is readable, a Linux runner is online
(`client.rs` `RunnerInfo`), no train/landing/nightly run is unfinished and the tree ref pushed. Every other case is `Local { why }` (the row
runs on the Mac through throttle exactly as today, with one `::notice::remote gate rows unavailable: <why>; running <rows> locally`) or,
when the user set `--remote-only`, `NotMeasured { why }`. A dispatch that is sent and never finishes by `--max` is `not measured` and
then local. A remote pass is never inferred from an absent failure (ER-33); the positive control is a fixture whose runner list is empty
and whose run never appears: the answer must be `Local` or `NotMeasured`, never a pass.

## Cost and common practice (ER-37)

- **Bazel RBE / BuildBuddy / EngFlow**: actions run on remote workers by content hash, results in a CAS. Paddock already has the content-
  keyed result store (the test cache, S3) and runners; a CAS and an action protocol are out of proportion for one person (quote: 15 to
  25 agent-days beyond this design). Not recommended.
- **Buildkite / GitHub Actions agents**: a branch push triggers a pipeline on idle agents; priorities by queue. This design is that, with
  the dispatch held by id and a yield rule because Gitea has no job priority. Common practice and about 4 to 6 agent-days.
- **Local only, faster Mac** (the cheaper option): measured 17 load, queues of 30 to 60 minutes (decision 323); no.
- Recommended: the Buildkite shape above (the better design, also the cheaper than RBE). Estimate: phase 1 (tests, `Split`) 3 days, phase 2
  (Clippy rows, ready-check, member gate) 2 to 3 days. A wide-range guess until phase 1 is measured.

## Lists it grows (decision 479; each is shrink-only after, ER-46)

1. `gate_rows::ROWS` (field `remote` on three kinds); 2. `push_shape::SCRATCH_PREFIXES` (`refs/heads/gate/`; also the `gate/*` ref namespace, bounded below); 3. `.gitea/workflows/` (one
workflow, `gate-rows.yml`) and the plan's workflow list in the job model; 4. `<state>/remote-rows.tsv` (the first-week log, `remote_log`; verdicts only go to the slow-row record, so no kept-folders entry); 5. `docs/gate-rows.toml` (new, the switch); 6. the `SHAPES` table in
`ci_runs/replay.rs` (one shape, when a real run exists); 7. AGENTS.md (`merge ready-check` ref line, "push gates" text). It removes:
nothing yet; once measured, the detached local slow run (`detached_slow.rs`) becomes the fallback path only and its start condition shrinks.

## Switch, measurement and pruning (user answers, 2026-12-16)

- **The switch is committed config, not a Gitea variable (ER-62):** `docs/gate-rows.toml` (`remote`, `phase = 1`, `yield_poll_s`,
  `gate_ref_max_age_days`), read through one accessor. Off until the live proof through the shipped path is green and matches a local run (review of 2026-12-17), then on with the local fallback. No user chore.
- **First week, measure:** every remote verdict is logged beside that row's earlier local timing and outcome in `row-timings.tsv`
  (`row_timings.rs`; columns `where`, `run`). **A remote result that disagrees with a later local or CI result for the same tree is a P1 and
  the switch goes off** (`remote = false` in the same fix). The disagreement reader is `remote_rows::disagrees` (pure, tested).
- **Phase 1 is the tests only.** `cargo-xwin` is not in `ci-image/Dockerfile`; Clippy rows are phase 2 and come with their own image
  change (ER-26: pin, verify in `ci-image/verify.sh`, one full run). So `gate_rows::ROWS` gives only the three test kinds `Remote::Split`.
- **Priority predicate:** `dispatch::goes_first` is left alone (`dispatch_queue` reads it too: widening it would change the queue). The new
  `remote_rows::outranks(&RunInfo)` is the one predicate for a gate job: a train or rule-54 ref, a `push` run on `main` (a landing), or a
  `schedule` run.
- **`gate/*` refs are a list that grows (decision 479); bound:** one ref per pushed head of a gate dispatch, named
  `gate/<branch>/<short sha>` (and `gate/ready/<branch>/<sha>`). **No agent and no tool run by an agent deletes a remote ref (decision
  484):** the driver never deletes its own ref and `./dev ci trial-prune` is not extended to `gate/`. A CI prune workflow (built apart)
  removes stale ones (landed, branch gone, or older than `gate_ref_max_age_days`, 7); until it lands the driver prints the stale refs
  (`remote_driver::stale_refs`) for the user's script.
- `merge ready-check` may push `gate/ready/*` (user: yes), pruned the same way.

## Questions left

None open; the three above are answered. Not yet answered: whether the three-slot Linux runner may keep one slot for a gate job at all
times (the design assumes yes: one job at a time).

Recurring: the third design in a row (decisions 323, 164, 481a) that moves the host tests because the Mac queue is the bottleneck; the class is "heavy work placed by habit, not by a declared table"; the `gate_rows` placement field is the redesign.
Not checked: the CI image's tools beyond the user's answer; a real gate run on the server (none exists yet); the exact Linux idle time of the runners.
