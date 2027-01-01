# 8. Storage: SQLite in the agent, raw samples for a day, rollups for months

- Status: accepted (2026-10-23)
- Related: ADR 0002, `dyno_core::history`, `dyno_agent::store`

## Context

The agent writes small records every few seconds for months, must survive crashes and power loss, must stay tiny in
memory and CPU, and queries ranges for charts. DuckDB (Debrief's store) is built for large analytical scans; Dyno's
load is frequent small writes and range reads. The user asked for the choice to be made and recorded.

## Decision

1. **SQLite via `rusqlite` with the bundled library**, WAL journal, `synchronous = NORMAL`, owned by the agent (single
   writer). Crash-safe, a few hundred KB of RAM, no service, one file in the user's data directory.
2. **Tiers** (`dyno_core::history`): raw points every few seconds kept `raw_hours` (default 24 h), then 1-minute,
   15-minute and hourly rollups holding **min/avg/max** (a short spike stays visible at every zoom level) kept for
   days, weeks and months (defaults 14 d / 90 d / 2 y, configurable, bounded). Rollups are computed incrementally when
   a bucket closes; pruning runs hourly in small transactions. A range query picks the finest tier that covers it and
   returns at most a few thousand points.
3. **Tables**: `points(tier, at, data)`, per-app minutes, disk free space, timeline `events`, `activity` with undo
   records, `alerts`, `snapshots`, `boots`, app start/crash events, daily scores, and — for later features — issues,
   daily stats, the process baseline (first-seen programs) and sleep/wake records. Values are small JSON documents
   (debuggable, forward-compatible through serde defaults); indexed columns are only those queried.
4. **Versioned schema.** `meta.schema` holds the version; newer-than-known is refused with a message (not downgraded),
   older is migrated forward by numbered steps in one transaction.
5. **A damaged or foreign file is moved aside** (`dyno.damaged-<time>`) and a fresh database created; the agent
   reports it as an alert so the user knows history restarted. When the data folder is not writable the agent falls
   back to an in-memory store and says so.
6. **Privacy and size.** Local only, never uploaded; no file contents, command lines are stored only for events the
   user can see in the UI, and the whole database can be cleared or exported (CSV/JSON; Parquet for "Open in Debrief").
   The database size is capped; when over the cap the oldest rollup rows go first.
7. **DuckDB stays Debrief's.** Deep analysis of an incident exports a time window and opens it in Debrief.

## Consequences

- One writer, many readers: the app never opens the database; it asks the agent.
- Retention settings change what is kept at the next prune; lowering them deletes older rows.

## Store writers (amendment, 2026-11-19)

Added during the ADR 0108 WP-1 reviews (family ADR 0108, Bulk APIs; family rule 85, "one bad item does not fail the batch").
The same defect showed up four times on one branch: the history writer, the alarm engine, the alert cooldowns and an alarm
write that failed while its batch committed all moved ahead of a store that had not stored them. A first fix, failing the
whole batch on any failed write, turned one writer that keeps failing into a history outage (60 ticks with the alerts table
refusing stored no raw point). The rule for every writer is now **commit first, then keep and announce, per writer**:

1. **Writes go in a batch.** A sampler tick is one transaction (`Store::batch`), and so are an alarm request, a prune and
   a quarter hour's disks.
2. **A writer is all or none for itself.** Each writer's rows are one savepoint (`Store::atomic`): the history record (the
   raw and per-core points and a closed minute's apps), the rollup, an alarm change, an alert and its timeline mark,
   `put_app_minutes`, `put_changes`, `put_issues`, the baseline, a quarter hour's disks, the prune. A failed write is rolled
   back to its savepoint, not kept and not announced; the tick's other writers commit. Only a failed commit (COMMIT refused,
   or SQLite's own rollback) fails the tick.
3. **Each writer undoes only its own in-memory state on its own failure.** The history writer puts itself back, and after
   `MAX_RECORD_TRIES` (3) failures in a row drops the stuck minute's app sums with an error naming the minute and the cause,
   so the ticks after it are not lost too. The rollup keeps no state in memory (its progress marks are in the store) and is
   done again by the next tick. An alarm change that was not stored makes the centre read its alarms back from the store
   (no copy on the way that succeeds). An alert that was not stored takes back its cooldown (`Alerts::unfire`). The
   unusual-program look puts its baseline back; the recorder does not count a capture that was not stored.
4. **A failed commit undoes the tick.** The sampler snapshots its small tick state first (`tick_state::TickState`: the
   history writer, the alert and custom-rule evaluators, the recorder's last capture) and puts it back when the commit
   fails; the alarm engine is then read back from the store, and only when the tick had alarm work.
5. **Nothing is announced before it is stored.** The tick collects its alarm changes and stored alerts and sends them after
   the commit; a request returns its changes to push only after its commit.

Checked by `dyno-agent/src/store_contract.rs`:

- Each writer and request path (the sampler tick, the alarm requests, the history writer, `put_changes`, `put_issues` and
  the baseline writes) runs with every table refusing writes, and must change no row, announce nothing and keep nothing in
  memory. Its positive control is a writer shaped like the old bug (keep the change, swallow the error), which the harness
  must fail.
- Each table the ticks write refuses on its own over 13 ticks. Every other writer's rows keep being stored, the refusing
  writer's tables stay as they were, and nothing of it is announced. Removing the savepoint's rollback turns it red (checked
  by hand, 2026-11-19).

The unusual look and the recorder have tests of their own (`unusual::budget_tests`, `recorder::tests`).

## Amendment, proposed: an earlier Dyno's database is read without a change in its folder (roadmap 937, 2026-12-31)

The new Dyno copies the history of the installed one once. The installed one may be running and writing. Opened in the usual way,
even only to read, SQLite makes or changes `dyno.db-shm`, the file through which programs that have a WAL database open agree.
So `dyno-agent/src/old_history/attached.rs` attaches it to this Dyno's connection in one of two ways:

1. **`dyno.db-shm` and `dyno.db-wal` are there** (the earlier Dyno runs, or was stopped hard): `mode=ro&readonly_shm=1`. SQLite only reads that file.
   While a program holds it, SQLite takes part in the locks, so the writer goes on and the copy is one state of the data. That a WAL
   database can be read when both files exist and are readable stands in SQLite's
   [Write-Ahead Logging, "Read-Only Databases"](https://www.sqlite.org/wal.html#readonly). The switch `readonly_shm` itself is only
   described in SQLite's source (`os_unix.c` and `os_win.c`, version 3.54.1), so an update of SQLite has to keep the tests green.
2. **One of them is missing and no changes wait** (the earlier Dyno has quit; with only `dyno.db-shm` there, the first way would make
   the other file): `mode=ro&immutable=1`, described in
   [Uniform Resource Identifiers](https://www.sqlite.org/uri.html#uriimmutable). It takes no locks, so the file is looked at again
   before anything is kept, and the copy starts again when it changed.

When changes wait in `dyno.db-wal` and `dyno.db-shm` is missing, only a program that may write there can read them. Dyno says so
("Start the earlier Dyno once and quit it") and copies nothing, instead of leaving them out in silence.

Copying the three files first was the other way. It was not taken: they change while they are copied, so the copy can be damaged.

A file that can't be read is never replaced and never counts as copied: Dyno tries again at each start. It says where the file lies and
gives no advice about it: the earlier Dyno would put it aside and begin an empty one, and a backup put in its place can be damaged by an
old `dyno.db-wal`. An empty one beside a `dyno.damaged-…` file counts as nothing either.

Known limit: when somebody puts a backup of `dyno.db` beside a `dyno.db-wal` of another state, SQLite lays that file's pages over the
backup, and Dyno can copy too few rows without noticing. The two files hold nothing that says whether they belong together
([File Format, "The Write-Ahead Log"](https://www.sqlite.org/fileformat2.html#the_write_ahead_log): the salts stand only in the `-wal` file).

Everything is copied in one transaction with the note that it is done. Checked by `dyno-agent/src/old_history/tests.rs`: the files
are the same bytes afterwards, a second process that writes keeps all its rows, a stop at any table leaves nothing.

## Amendment, proposed: no earlier Dyno's database is read (2027-01-01, roadmap 1694)

It replaces the amendment above, after decision 1694 of 1 January 2027: Dyno 1.1.0 is uninstalled first, and Dyno begins anew. The code that read and
copied the other database (`old_history`) is gone with its tests. A database of Dyno 1.1.0 that somebody puts into the agent's own folder is opened
like Dyno's own, because the tables are the same.
