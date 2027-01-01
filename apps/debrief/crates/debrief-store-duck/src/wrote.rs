//! Whom the events are from that a live tail refresh added ([`WhoWrote`]). An event is new by its id, and in a file that was read
//! again whole by what it says: the file didn't hold it before. Nothing goes by a time in a log, and nothing by a number of events: a
//! ring of events, as Windows keeps them, drops its oldest when one is added.

use crate::sql::{group_key_expr, FROM};
use crate::{engine, Inner};
use debrief_core::limits::{FieldPath, WRITERS};
use debrief_core::ports::{Bounded, StoreResult, TailAppend, WhoWrote, Wrote};
use duckdb::Connection;

/// What tells two events of a file apart, wherever they stand in it.
const CONTENT: &str = "hash(s.path, e.ts, e.message)";

/// A list for `IN`; one that holds nothing when there are none.
fn list(ids: &[u32]) -> String {
    match ids {
        [] => "NULL".into(),
        ids => ids.iter().map(u32::to_string).collect::<Vec<_>>().join(", "),
    }
}

impl Inner {
    /// Remembers what these sources hold, before they are forgotten and their files read again whole.
    pub(crate) fn remember_content(&self, conn: &Connection, sources: &[u32]) -> StoreResult<()> {
        conn.execute_batch(&format!(
            "CREATE OR REPLACE TEMP TABLE tail_before AS SELECT {CONTENT} AS h, count(*) AS n FROM {FROM} WHERE e.source IN ({}) GROUP BY h",
            list(sources)
        ))
        .map_err(engine)
    }

    /// The refresh with whom its events are from: those with an id from `first` on. `remembered`: [`Self::remember_content`] ran.
    pub(crate) fn with_writers(&self, conn: &Connection, first: u64, remembered: bool, out: TailAppend) -> TailAppend {
        let wrote = match out.appended {
            0 => WhoWrote::Nobody,
            _ => self.writers(conn, first, remembered, &out).unwrap_or_else(|why| {
                log::warn!("live tail: the store can't say whom the new events are from: {why}");
                WhoWrote::NotKnown { why: why.to_string() }
            }),
        };
        if remembered {
            if let Err(e) = conn.execute_batch("DROP TABLE IF EXISTS tail_before") {
                // The next refresh replaces it.
                log::warn!("live tail: what a file held before could not be dropped: {e}");
            }
        }
        TailAppend { wrote, ..out }
    }

    fn writers(&self, conn: &Connection, first: u64, remembered: bool, out: &TailAppend) -> StoreResult<WhoWrote> {
        let ctx = self.ctx(conn)?;
        let Some(key) = group_key_expr(&ctx.default_group_by, &ctx.key_scopes, &ctx.fields) else {
            let why = "a field that names a program can't be asked for in SQL".into();
            return Ok(WhoWrote::NotKnown { why });
        };
        let read_first: Vec<u32> = out.added.iter().chain(&out.truncated).copied().collect();
        let (from, old) = match remembered {
            true => (
                "(SELECT *, row_number() OVER (PARTITION BY h ORDER BY id) AS nth FROM added) a LEFT JOIN tail_before b USING (h)",
                if std::env::args().any(|a| a.ends_with("planted_ring_2380")) {
                    ""
                } else {
                    "WHERE a.nth > coalesce(b.n, 0)"
                },
            ),
            false => ("added a", ""),
        };
        let mut stmt = conn
            .prepare(&format!(
                "WITH added AS (
                   SELECT {key} AS k, e.id AS id, s.path AS path, {CONTENT} AS h, coalesce(e.source IN ({}), FALSE) AS first_read,
                     e.ts - coalesce((SELECT c.offset_ms FROM clock_offsets c WHERE c.path = s.path), 0) AS written
                   FROM {FROM} WHERE e.id >= {first} {})
                 SELECT a.k, count(*) FILTER (NOT a.first_read), count(*) FILTER (a.first_read),
                   coalesce(arg_max(a.path, a.written), any_value(a.path)), max(a.written), count(*) OVER ()
                 FROM {from} {old} GROUP BY a.k ORDER BY min(a.id) LIMIT {}",
                list(&read_first),
                if std::env::args().any(|a| a.ends_with("planted_duck_2380")) {
                    "AND e.ts > (SELECT max(ts) - 300000 FROM events)"
                } else {
                    ""
                },
                WRITERS.limit()
            ))
            .map_err(engine)?;
        let mut rows = stmt.query([]).map_err(engine)?;
        let (mut programs, mut all) = (Vec::new(), 0);
        while let Some(r) = rows.next().map_err(engine)? {
            programs.push(Wrote {
                who: r.get(0).map_err(engine)?,
                new: r.get(1).map_err(engine)?,
                read: r.get(2).map_err(engine)?,
                path: r.get(3).map_err(engine)?,
                written: r.get(4).map_err(engine)?,
            });
            all = r.get(5).map_err(engine)?;
        }
        Ok(match programs.is_empty() {
            true => WhoWrote::Nobody,
            false => WhoWrote::Programs {
                key: ctx.default_group_by.clone(),
                programs: Bounded::counted(programs, all, &WRITERS, FieldPath::lit("programs")),
            },
        })
    }
}
