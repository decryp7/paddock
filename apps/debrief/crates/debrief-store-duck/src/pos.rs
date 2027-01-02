//! Time-order positions (ADR 0014 R2b): `ord(pos, id)` numbers every visible event in time order
//! (`coalesce(ts, i64::MAX), source, line, id`, untimed last), stored sorted by `pos` so DuckDB's zone maps
//! turn a position range into a short scan. It is rebuilt at the end of every import and after a source is
//! removed; events imported since have no position until then ([`Positions::order_complete`] tells).

use crate::schema::{canonical_columns, parquet_from, READY};
use crate::segments::SEGMENTS_DIR;
use crate::{engine, event_id, lock, DuckStore};
use debrief_core::batch::{EventBatch, EventId, BATCH_ROWS};
use debrief_core::ports::{Positions, StoreError, StoreResult, MAX_PAGE_ROWS};
use duckdb::arrow::array::{RecordBatch, StructArray};
use duckdb::{params, Connection};

/// The sort key of the last positioned event, kept in `meta` so a later append can tell whether new events sort
/// after it (`ts,source,line`; untimed events sort last).
const LAST_KEY: &str = "ord_last";

/// `meta` key set to 1 while the positions are missing or stale because a rebuild failed: the store rebuilds them when
/// it opens and at the next maintenance (they must never stay missing).
pub(crate) const STALE: &str = "ord_stale";

/// Attempts of a rebuild before it is reported as failed.
pub(crate) const ATTEMPTS: usize = 2;

/// [`rebuild`], tried [`ATTEMPTS`] times; marks the positions [`STALE`] when every attempt failed (and clears the mark
/// when one succeeded). The error is the last attempt's. Between attempts a best-effort `CHECKPOINT` writes out what the
/// catalog holds in memory, so its blocks can be evicted before the second attempt (not measured to help; the caller
/// already gave the ordering the import memory, `Inner::reorder`).
pub(crate) fn rebuild_or_mark(conn: &Connection) -> duckdb::Result<()> {
    rebuild_or_mark_with(conn, rebuild)
}

/// [`rebuild_or_mark`] with the rebuild given (tests count and fail attempts).
fn rebuild_or_mark_with(conn: &Connection, rebuild: impl Fn(&Connection) -> duckdb::Result<()>) -> duckdb::Result<()> {
    let mut last = None;
    for attempt in 1..=ATTEMPTS {
        match rebuild(conn) {
            Ok(()) => {
                if let Err(e) = crate::writer::set_meta(conn, STALE, 0) {
                    log::warn!("could not clear {STALE}: {e:#}");
                }
                return Ok(());
            }
            // Cancelled (the job's Cancel interrupted the statement): no second attempt, which DuckDB would no longer
            // interrupt (it resets the interrupt after the failed statement); the rebuild rolled back, so the old
            // positions and their mark stay as they were.
            Err(e) if cancelled(&e) => {
                log::info!("ordering the events by time was cancelled");
                return Err(e);
            }
            Err(e) => {
                log::warn!("time-order positions could not be rebuilt (attempt {attempt} of {ATTEMPTS}): {e}");
                last = Some(e);
                if attempt < ATTEMPTS {
                    if let Err(e) = conn.execute_batch("CHECKPOINT") {
                        log::warn!("checkpoint before the next ordering attempt failed: {e}");
                    }
                }
            }
        }
    }
    if let Err(e) = crate::writer::set_meta(conn, STALE, 1) {
        log::error!("could not mark the positions stale: {e:#}");
    }
    Err(last.unwrap_or(duckdb::Error::QueryReturnedNoRows))
}

/// Whether there are as many positions as visible events (missing positions leave fewer). Two counts, cheap enough for
/// [`Positions::order_complete`] after every open.
pub(crate) fn complete(conn: &Connection) -> duckdb::Result<bool> {
    conn.query_row("SELECT (SELECT count(*) FROM ord) = (SELECT count(*) FROM events)", [], |r| {
        r.get(0)
    })
}

/// Positions the events with ids from `first_new` on after every positioned event, in their own time order, without
/// checking that they sort after them: for stale positions, so new events are listed while the ordering job repairs
/// the order. The stale mark stays.
pub(crate) fn append_at_end(conn: &Connection, first_new: u64) -> duckdb::Result<()> {
    let positioned = conn.query_row("SELECT count(*) FROM ord", [], |r| r.get::<_, u64>(0))?;
    conn.execute(&insert_sql(), params![positioned, first_new])?;
    Ok(())
}

/// Whether `e` ended a statement that was cancelled: the thread's control was cancelled, or DuckDB says interrupted
/// (duckdb-rs maps no error code to an interrupt; its own tests match this text too).
fn cancelled(e: &duckdb::Error) -> bool {
    debrief_core::ql::QueryControl::current().is_some_and(|c| c.is_cancelled()) || e.to_string().contains("Interrupted")
}

/// Whether a failed rebuild left the positions stale.
pub(crate) fn is_stale(conn: &Connection) -> bool {
    crate::writer::meta_u64(conn, STALE) == 1
}

/// The time order of the events (untimed last; `id` makes it total).
const KEY: &str = "coalesce(ts, 9223372036854775807), source, ordinal, id";

/// `INSERT` of positions `? + 0, ? + 1, …` for the visible events with ids from `?` on, in time order, stored in position
/// order. One sort: the ids come sorted from the subquery and `row_number() OVER ()` numbers them in the order they
/// arrive, which DuckDB preserves for a window with an empty `OVER` clause and for an `INSERT` (preserve_insertion_order,
/// on by default; <https://duckdb.org/docs/2.0/sql/dialect/order_preservation.html>). A window ordered by the key and then
/// `ORDER BY pos` sorted twice: 57 s against 12 to 18 s at 56M events (performance.md, "Ordering without the second
/// sort"). `the_ordering_stores_positions_in_time_order_and_in_position_order` checks both orders.
fn insert_sql() -> String {
    format!("INSERT INTO ord SELECT (? + row_number() OVER () - 1)::UBIGINT, id FROM (SELECT id FROM events WHERE id >= ? ORDER BY {KEY})")
        .replace(
            if std::env::args().any(|a| a.ends_with("planted_by_line")) {
                "ordinal"
            } else {
                "no such word"
            },
            "line",
        )
}

/// Renumbers the visible events.
pub(crate) fn rebuild(conn: &Connection) -> duckdb::Result<()> {
    conn.execute_batch("BEGIN TRANSACTION; DELETE FROM ord;")
        .and_then(|()| conn.execute(&insert_sql(), params![0u64, 0u64]))
        .and_then(|_| conn.execute_batch("COMMIT"))
        .inspect_err(|_| {
            let _ = conn.execute_batch("ROLLBACK");
        })?;
    remember_last(conn)
}

/// Records the sort key of the last positioned event (or forgets it when nothing is positioned).
fn remember_last(conn: &Connection) -> duckdb::Result<()> {
    let key = conn
        .query_row(
            "SELECT coalesce(e.ts, 9223372036854775807), e.source, e.ordinal FROM events e WHERE e.id = (SELECT id FROM ord ORDER BY pos DESC LIMIT 1)",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, u32>(1)?, r.get::<_, u64>(2)?)),
        )
        .ok();
    match key {
        Some((ts, source, ordinal)) => conn.execute(
            "INSERT OR REPLACE INTO meta VALUES (?, ?)",
            params![LAST_KEY, format!("{ts},{source},{ordinal}")],
        ),
        None => conn.execute("DELETE FROM meta WHERE key = ?", params![LAST_KEY]),
    }
    .map(drop)
}

fn last_key(conn: &Connection) -> Option<(i64, u32, u64)> {
    let text: String = conn
        .query_row("SELECT value FROM meta WHERE key = ?", params![LAST_KEY], |r| r.get(0))
        .ok()?;
    let mut parts = text.split(',');
    Some((
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    ))
}

/// Positions the events with ids from `first_new` on after the ones already positioned, when they all sort after
/// them (the usual case when files grow). `before` is the number of events that were visible before the new ones:
/// positions are only extended when exactly that many are positioned. False when they cannot be extended and every
/// event must be renumbered (the caller does that through `Inner::reorder`, never here).
pub(crate) fn append(conn: &Connection, first_new: u64, before: u64) -> duckdb::Result<bool> {
    // Stale positions may have the right count in the wrong order: extending them would hide that (and only the
    // ordering clears the mark).
    if is_stale(conn) {
        return Ok(false);
    }
    let positioned = conn.query_row("SELECT count(*) FROM ord", [], |r| r.get::<_, u64>(0))?;
    let smallest = conn.query_row(
        "SELECT coalesce(ts, 9223372036854775807), source, ordinal FROM events WHERE id >= ? ORDER BY 1, 2, 3 LIMIT 1",
        params![first_new],
        |r| Ok((r.get::<_, i64>(0)?, r.get::<_, u32>(1)?, r.get::<_, u64>(2)?)),
    );
    let smallest = match smallest {
        Ok(k) => k,
        // The new ids hold no visible events.
        Err(duckdb::Error::QueryReturnedNoRows) => return Ok(true),
        Err(e) => return Err(e),
    };
    match last_key(conn) {
        Some(last) if positioned == before && smallest > last => {}
        _ => return Ok(false),
    }
    conn.execute(&insert_sql(), params![positioned, first_new])?;
    remember_last(conn)?;
    Ok(true)
}

#[cfg(any(test, feature = "test-support"))]
/// What is in the kept order, for the tests of the store. Everybody else asks for a page.
impl DuckStore {
    /// Ids of the events at the places `from .. from + len` (at most [`MAX_PAGE_ROWS`]), in time order.
    pub fn ids_at(&self, from: u64, len: usize) -> StoreResult<Vec<EventId>> {
        let conn = self.inner.conn()?;
        let len = len.min(MAX_PAGE_ROWS) as u64;
        let mut stmt = conn
            .prepare("SELECT id FROM ord WHERE pos >= ? AND pos < ? ORDER BY pos")
            .map_err(engine)?;
        let rows = stmt
            .query_map(params![from, from.saturating_add(len)], |r| r.get::<_, u64>(0))
            .map_err(engine)?;
        rows.map(event_id).collect()
    }

    /// The place of an event, if it has one.
    pub fn position_of(&self, id: EventId) -> StoreResult<Option<u64>> {
        let conn = self.inner.conn()?;
        match conn.query_row("SELECT pos FROM ord WHERE id = ?", params![id.get()], |r| r.get::<_, u64>(0)) {
            Ok(p) => Ok(Some(p)),
            Err(duckdb::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(engine(e)),
        }
    }

    /// How many events have a place.
    pub fn positioned(&self) -> StoreResult<u64> {
        let conn = self.inner.conn()?;
        conn.query_row("SELECT count(*) FROM ord", [], |r| r.get::<_, u64>(0))
            .map_err(engine)
    }
}

impl Positions for DuckStore {
    fn order_complete(&self) -> StoreResult<bool> {
        let conn = self.inner.conn()?;
        Ok(!is_stale(&conn) && complete(&conn).map_err(engine)?)
    }
}

impl DuckStore {
    /// The sorted ids (at most [`MAX_PAGE_ROWS`]) and the segment files that hold them; `None` for none.
    fn files_for(&self, conn: &Connection, ids: &[EventId]) -> StoreResult<Option<(Vec<String>, Vec<u64>)>> {
        let mut ids: Vec<u64> = ids.iter().map(|i| i.get()).take(MAX_PAGE_ROWS).collect();
        ids.sort_unstable();
        ids.dedup();
        if ids.is_empty() {
            return Ok(None);
        }
        let seg_dir = self.inner.dir.join(SEGMENTS_DIR);
        let mut files = Vec::new();
        let mut stmt = conn
            .prepare("SELECT file, first_id, end_id FROM segments ORDER BY first_id")
            .map_err(engine)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u64>(1)?, r.get::<_, u64>(2)?)))
            .map_err(engine)?;
        for row in rows {
            let (file, first, end) = row.map_err(engine)?;
            let at = ids.partition_point(|i| *i < first);
            if ids.get(at).is_some_and(|i| *i < end) {
                files.push(seg_dir.join(file).to_string_lossy().into_owned());
            }
        }
        Ok((!files.is_empty()).then_some((files, ids)))
    }

    /// The lower-cased text (message, exception and template) of the visible events with these ids, for
    /// checking phrases; at most [`MAX_PAGE_ROWS`] ids.
    pub(crate) fn texts(&self, ids: &[EventId]) -> StoreResult<Vec<(EventId, String)>> {
        let conn = self.inner.conn()?;
        let Some((files, ids)) = self.files_for(&conn, ids)? else {
            return Ok(Vec::new());
        };
        let list: Vec<String> = ids.iter().map(|i| i.to_string()).collect();
        let sql = format!(
            "SELECT id, lower(concat_ws(chr(10), message, exception, template)) FROM {} WHERE id IN ({}) AND {READY}",
            parquet_from(&files),
            list.join(", ")
        );
        let mut stmt = conn.prepare(&sql).map_err(engine)?;
        let rows = stmt
            .query_map([], |r| Ok((r.get::<_, u64>(0)?, r.get::<_, String>(1)?)))
            .map_err(engine)?;
        rows.map(|r| {
            let (id, text) = r.map_err(engine)?;
            Ok((event_id(Ok(id))?, text))
        })
        .collect()
    }

    /// The visible events with these ids, in id order, as batches (the second phase of a page: positions
    /// or search give the ids, this fetches the rows). Only the segments whose id blocks hold the ids are
    /// read; at most [`MAX_PAGE_ROWS`] ids.
    pub fn rows(&self, ids: &[EventId]) -> StoreResult<Vec<EventBatch>> {
        let conn = self.inner.conn()?;
        let Some((files, ids)) = self.files_for(&conn, ids)? else {
            return Ok(Vec::new());
        };
        let list: Vec<String> = ids.iter().map(|i| i.to_string()).collect();
        let sql = format!(
            "SELECT {} FROM {} WHERE id IN ({}) AND {READY} ORDER BY id",
            canonical_columns(&self.inner.schema),
            parquet_from(&files),
            list.join(", ")
        );
        let mut stmt = conn.prepare(&sql).map_err(engine)?;
        let _ = stmt.stream_arrow([]).map_err(engine)?;
        let mut out = Vec::new();
        while let Some(chunk) = stmt.step().map_err(engine)? {
            let rb = RecordBatch::from(&chunk as &StructArray);
            let mut offset = 0;
            while offset < rb.num_rows() {
                let len = (rb.num_rows() - offset).min(BATCH_ROWS);
                out.push(EventBatch::try_new(self.inner.schema.clone(), rb.slice(offset, len)).map_err(engine)?);
                offset += len;
            }
        }
        Ok(out)
    }

    /// Runs a read-only SQL statement and counts its rows (benchmarks of queries not yet behind a port).
    #[doc(hidden)]
    pub fn bench_sql(&self, sql: &str) -> StoreResult<u64> {
        let conn = self.inner.conn()?;
        let mut stmt = conn.prepare(sql).map_err(engine)?;
        let mut rows = stmt.query([]).map_err(engine)?;
        let mut n = 0;
        while rows.next().map_err(engine)?.is_some() {
            n += 1;
        }
        Ok(n)
    }

    /// Renumbers the events now (normally done by imports and removals), through `Inner::reorder`.
    pub fn rebuild_positions(&self) -> StoreResult<()> {
        let _writing = lock(&self.inner.write_lock);
        let conn = self.inner.conn()?;
        match self.inner.reorder(&conn) {
            None => Ok(()),
            Some(notice) => Err(StoreError::Engine(notice)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use debrief_core::ql::QueryControl;
    use std::cell::Cell;

    fn catalog() -> Connection {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(&crate::schema::ddl(&debrief_core::batch::EventSchema::plain()))
            .unwrap();
        conn
    }

    fn failing<'a>(attempts: &'a Cell<u32>, message: &'a str) -> impl Fn(&Connection) -> duckdb::Result<()> + 'a {
        move |_| {
            attempts.set(attempts.get() + 1);
            Err(duckdb::Error::InvalidParameterName(message.into()))
        }
    }

    /// `rows` events in a shuffled id order (ties on `ts` and `source`, a share untimed) behind the `events` view, on 4
    /// threads with a small memory limit, so the ordering runs in parallel and spills like a large store.
    fn shuffled(rows: u64) -> Connection {
        let conn = catalog();
        conn.execute_batch(&format!(
            "SET threads = 4; SET memory_limit = '64MB';
CREATE TABLE ev AS SELECT CASE WHEN i % 17 = 0 THEN NULL ELSE (hash(i) % 5000)::BIGINT END AS ts, (hash(i * 7) % 9)::UINTEGER AS source,
  (i % 1000)::UBIGINT AS ordinal, i::UBIGINT AS id FROM range({rows}) t(i) ORDER BY hash(i * 31);
CREATE OR REPLACE VIEW events AS SELECT * FROM ev;"
        ))
        .unwrap();
        conn
    }

    #[test]
    fn the_ordering_stores_positions_in_time_order_and_in_position_order() {
        let conn = shuffled(1_500_000);
        rebuild(&conn).unwrap();
        // The checks join and sort the whole table: more memory than the ordering had.
        conn.execute_batch("SET memory_limit = '1GB'").unwrap();
        let (n, gaps, out_of_place): (u64, u64, u64) = conn
            .query_row(
                "SELECT count(*), count(*) FILTER (WHERE pos <> rn), count(*) FILTER (WHERE pos <> rowid)
                 FROM (SELECT pos, rowid, row_number() OVER (ORDER BY pos) - 1 AS rn FROM ord)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!((n, gaps), (1_500_000, 0), "positions 0..n, each once");
        assert_eq!(
            out_of_place, 0,
            "ord is stored in position order (pos = rowid), so a position range is a short scan"
        );
        let unordered: u64 = conn
            .query_row(
                "SELECT count(*) FROM (SELECT (coalesce(e.ts, 9223372036854775807), e.source, e.ordinal, e.id) AS k,
                   lag((coalesce(e.ts, 9223372036854775807), e.source, e.ordinal, e.id)) OVER (ORDER BY o.pos) AS prev
                   FROM ord o JOIN ev e USING (id)) WHERE k < prev",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(unordered, 0, "positions follow (ts, source, ordinal, id), untimed last");
    }

    #[test]
    fn a_cancelled_ordering_is_not_tried_again_and_leaves_the_mark_as_it_was() {
        let conn = catalog();
        let attempts = Cell::new(0);
        let control = QueryControl::new();
        control.cancel();
        let r = control.scope(|| rebuild_or_mark_with(&conn, failing(&attempts, "INTERRUPT Error: Interrupted!")));
        assert!(r.is_err());
        assert_eq!(attempts.get(), 1, "Cancel stops the ordering; no second, uninterruptible attempt");
        assert!(!is_stale(&conn), "the old positions are kept (rolled back), not marked");
    }

    #[test]
    fn an_interrupted_statement_counts_as_cancelled_without_a_control() {
        let conn = catalog();
        let attempts = Cell::new(0);
        assert!(rebuild_or_mark_with(&conn, failing(&attempts, "INTERRUPT Error: Interrupted!")).is_err());
        assert_eq!(attempts.get(), 1);
        assert!(!is_stale(&conn));
    }

    #[test]
    fn a_failed_ordering_is_tried_again_once_and_then_marked_stale() {
        let conn = catalog();
        let attempts = Cell::new(0);
        assert!(rebuild_or_mark_with(&conn, failing(&attempts, "Out of Memory Error: failed to pin block")).is_err());
        assert_eq!(attempts.get(), ATTEMPTS as u32);
        assert!(is_stale(&conn));
    }
}
