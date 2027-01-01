//! A page of events, and the events of given ids.

use super::{count, for_each_batch, Ctx};
use crate::sql::{order_by, rows_sql, FROM, TIME_KEY};
use crate::{engine, Inner};
use debrief_core::batch::{BatchRow, EventId, SourceId};
use debrief_core::ports::page::{Count, DataVersion, Earlier, Look, PageAnchor, PageKey, PageQuery, PageReply, Standing};
use debrief_core::ports::{mark_search_matches, EventView, EventsReply, EventsRequest, Filter, StoreError, StoreResult, Total};
use debrief_core::query::CompiledQuery;
use debrief_core::row::{to_record, RowRef};
use debrief_core::time_span::TimeSpan;
use duckdb::{params, Connection};
use std::collections::HashMap;
use std::ops::ControlFlow;

fn exact(standing: Standing) -> Total {
    Total::Exact { n: standing.total }
}

fn id_list(conn: &Connection, sql: &str) -> StoreResult<Vec<u64>> {
    let mut stmt = conn.prepare(sql).map_err(engine)?;
    let ids = stmt.query_map([], |r| r.get(0)).map_err(engine)?;
    ids.collect::<Result<_, _>>().map_err(engine)
}

/// How many events are enough for the reader; `None`: he wants to know how many there are.
fn enough(count: Count, rows: usize) -> Option<u64> {
    match count {
        Count::RowsOnly => Some(rows as u64),
        Count::UpTo(n) => Some(n.get()),
        Count::All => None,
    }
}

/// The condition of a page that reading from its top answers: nothing stands above it. `None` for another page.
fn first_of(req: &PageQuery) -> Option<String> {
    match req.anchor {
        PageAnchor::Start => Some("true".into()),
        PageAnchor::Key(key) if req.before == 0 => Some(key_sql(&key, if req.descending { "<" } else { ">" })),
        _ => None,
    }
}

/// The events that stand before (`<`) or after (`>`) this key.
fn key_sql(key: &PageKey, side: &str) -> String {
    let (ts, source, line, id) = (key.ts.unwrap_or(i64::MAX), key.source.0, key.ordinal, key.id.get());
    format!(
        "({TIME_KEY} {side} {ts} OR ({TIME_KEY} = {ts} AND (e.source {side} {source} OR (e.source = {source} AND (e.line {side} {line} \
         OR (e.line = {line} AND e.id {side} {id}))))))"
    )
}

/// The events that come earlier than the sought place, and the one that stands at it.
fn sought_sql(sought: Earlier) -> (String, String) {
    match sought {
        Earlier::Than(t) => (format!("e.ts < {t}"), "false".into()),
        Earlier::ThanKey(key) => {
            let ts = key.ts.unwrap_or(i64::MAX);
            let own = format!(
                "e.id = {} AND {TIME_KEY} = {ts} AND e.source = {} AND e.line = {}",
                key.id.get(),
                key.source.0,
                key.ordinal
            );
            (key_sql(&key, "<"), own)
        }
    }
}

impl Inner {
    fn view(&self, ctx: &Ctx, row: &BatchRow<'_>, cq: &CompiledQuery) -> EventView {
        let rec = to_record(row);
        let source_name = ctx.name(row.source().0).to_string();
        EventView {
            id: row.id(),
            ts: row.ts(),
            ts_state: row.ts_state(),
            level: rec.level,
            group: cq.group_key(&rec, &source_name),
            markers: ctx.marker_names(rec.markers),
            message: rec.message,
            template: rec.template,
            exception: rec.exception,
            fields: rec.fields,
            source: row.source(),
            source_name,
            line: row.line(),
            ordinal: u64::from(row.line()),
            byte_offset: row.byte_offset(),
            search_match: None,
        }
    }

    /// The key of an event, whether a filter shows it or not.
    fn key_of(&self, conn: &Connection, id: EventId) -> StoreResult<Option<PageKey>> {
        let found = conn.query_row("SELECT ts, source, line FROM events WHERE id = ?", params![id.get()], |r| {
            Ok(PageKey {
                ts: r.get(0)?,
                source: SourceId(r.get(1)?),
                ordinal: u64::from(r.get::<_, u32>(2)?),
                id,
            })
        });
        match found {
            Ok(key) => Ok(Some(key)),
            Err(duckdb::Error::QueryReturnedNoRows) => Ok(None),
            Err(e) => Err(engine(e)),
        }
    }

    /// The events of a page for the reader `count` stands for: the one way to a page, for the screen and for the program.
    ///
    /// Three ways lead to the rows: the kept order of all events (no filter), SQL, and a scan of what SQL can't decide.
    pub(super) fn look(&self, req: &PageQuery, count: Count) -> StoreResult<Look> {
        let asked = req.rows_asked()?;
        let conn = self.conn()?;
        let version = DataVersion::new(self.data_version(&conn)?);
        let reading_in = self.is_importing();
        // The places move while events come in.
        if reading_in && matches!(req.anchor, PageAnchor::Position(_)) {
            return Err(StoreError::PlaceNotKnown);
        }
        let ctx = self.ctx(&conn)?;
        let (f, cq) = self.compile(&ctx, &req.query)?;
        let sought = req.sought(|id| self.key_of(&conn, id))?;
        let w = f.all_sql();
        let all = f.exact && f.structural.is_empty() && f.content.is_empty();
        let (cut, matches, ids) = if all && !reading_in && !crate::pos::is_stale(&conn) {
            let standing = self.standing_in_order(&conn, sought)?;
            let cut = req.cutout(standing);
            let (from, to) = match req.descending {
                true => (standing.total - cut.to, standing.total - cut.from),
                false => (cut.from, cut.to),
            };
            let mut ids = id_list(
                &conn,
                &format!("SELECT id FROM ord WHERE pos >= {from} AND pos < {to} ORDER BY pos"),
            )?;
            if req.descending {
                ids.reverse();
            }
            (cut, exact(standing), ids)
        } else if let (true, Some(beyond), Some(enough)) = (f.exact, first_of(req), enough(count, asked)) {
            let limit = enough.max(asked as u64);
            let mut ids = id_list(
                &conn,
                &format!(
                    "SELECT e.id FROM {FROM} WHERE {w} AND {beyond} {} LIMIT {limit}",
                    order_by(req.descending)
                ),
            )?;
            let found = ids.len() as u64;
            let matches = match (req.anchor, found < limit) {
                (PageAnchor::Start, true) => Total::Exact { n: found },
                _ => Total::AtLeast { n: found },
            };
            // The rows begin at the top of the page, so their places in the whole list don't matter.
            let first = PageQuery {
                anchor: PageAnchor::Start,
                ..req.clone()
            };
            let mut cut = first.cutout(Standing {
                total: found,
                ..Standing::default()
            });
            if let PageAnchor::Key(_) = req.anchor {
                cut.anchor = None;
                cut.to = found.min(u64::from(req.after));
            }
            ids.truncate(cut.to as usize);
            (cut, matches, ids)
        } else if f.exact {
            let (earlier, own) = sought.map_or(("false".into(), "false".into()), sought_sql);
            let sql = match sought {
                None => format!("SELECT count(*), 0::BIGINT, 0::BIGINT FROM {FROM} WHERE {w}"),
                Some(_) => {
                    format!("SELECT count(*), count(*) FILTER (WHERE {earlier}), count(*) FILTER (WHERE {own}) FROM {FROM} WHERE {w}")
                }
            };
            let standing = conn
                .query_row(&sql, [], |r| {
                    Ok(Standing {
                        total: r.get(0)?,
                        earlier: r.get(1)?,
                        own: r.get::<_, u64>(2)? > 0,
                    })
                })
                .map_err(engine)?;
            let cut = req.cutout(standing);
            // Two phases: the page's ids by the sort key (narrow columns only), then their rows.
            let sql = format!(
                "SELECT e.id FROM {FROM} WHERE {w} {} LIMIT {} OFFSET {}",
                order_by(req.descending),
                cut.to - cut.from,
                cut.from
            );
            (cut, exact(standing), id_list(&conn, &sql)?)
        } else {
            let mut ids = Vec::new();
            let mut standing = Standing::default();
            let sql = format!("SELECT {} FROM {FROM} WHERE {w} {}", rows_sql(&self.schema), order_by(false));
            for_each_batch(&conn, &sql, &self.schema, &mut |batch| {
                ctx.each_match(&batch, &cq, false, &mut |row| {
                    ids.push(row.id().get());
                    let key = PageKey {
                        ts: row.row.ts(),
                        source: row.row.source(),
                        ordinal: u64::from(row.row.line()),
                        id: row.id(),
                    };
                    standing.earlier += u64::from(sought.is_some_and(|e| e.holds(&key)));
                    standing.own |= sought == Some(Earlier::ThanKey(key));
                });
                ControlFlow::Continue(())
            })?;
            standing.total = ids.len() as u64;
            let cut = req.cutout(standing);
            let (from, to) = (cut.from as usize, cut.to as usize);
            let on_screen: Vec<u64> = match req.descending {
                true => ids.iter().rev().skip(from).take(to - from).copied().collect(),
                false => ids[from..to].to_vec(),
            };
            (cut, exact(standing), on_screen)
        };
        let mut ids = ids;
        if let Some(at) = cut.skip.map(|n| (n - cut.from) as usize).filter(|at| *at < ids.len()) {
            ids.remove(at);
        }
        let mut rows = self.rows_by_id(&conn, &ctx, &ids, &cq)?;
        mark_search_matches(&mut rows, &req.query);
        Ok(Look {
            rows,
            cut,
            matches,
            reading_in: reading_in || self.is_importing(),
            version,
        })
    }

    /// Where the sought place stands among all events, by their kept order.
    fn standing_in_order(&self, conn: &Connection, sought: Option<Earlier>) -> StoreResult<Standing> {
        let total = count(conn, "SELECT count(*) FROM ord")? as u64;
        let (earlier, own) = match sought {
            None => (0, false),
            Some(Earlier::ThanKey(key)) if self.key_of(conn, key.id)? == Some(key) => {
                let at = conn.query_row("SELECT pos FROM ord WHERE id = ?", params![key.id.get()], |r| r.get(0));
                match at {
                    Ok(pos) => (pos, true),
                    Err(duckdb::Error::QueryReturnedNoRows) => return Err(StoreError::PlaceNotKnown),
                    Err(e) => return Err(engine(e)),
                }
            }
            Some(sought) => {
                let (earlier, _) = sought_sql(sought);
                (
                    count(conn, &format!("SELECT count(*) FROM events e WHERE {earlier}"))? as u64,
                    false,
                )
            }
        };
        Ok(Standing { total, earlier, own })
    }

    /// [`debrief_core::ports::page::ScreenPages::page`].
    pub(super) fn screen_page(&self, req: &PageQuery) -> StoreResult<PageReply> {
        let look = self.look(req, Count::All)?;
        let span = match look.reading_in {
            false => None,
            true => {
                let (from, to): (Option<i64>, Option<i64>) = self
                    .conn()?
                    .query_row("SELECT min(ts), max(ts) FROM events", [], |r| Ok((r.get(0)?, r.get(1)?)))
                    .map_err(engine)?;
                from.zip(to).and_then(|(from, to)| TimeSpan::including(from, to).ok())
            }
        };
        Ok(look.screen(span))
    }

    /// [`debrief_core::ports::Query::events`].
    pub(crate) fn events(&self, req: &EventsRequest) -> StoreResult<EventsReply> {
        req.check()?;
        let conn = self.conn()?;
        let ctx = self.ctx(&conn)?;
        let q = Filter {
            group_by: req.group_by.clone(),
            ..Filter::default()
        };
        let (_, cq) = self.compile(&ctx, &q)?;
        let ids: Vec<u64> = req.ids.iter().map(|i| i.get()).collect();
        let found = self.views(&conn, &ctx, &ids, &cq)?;
        Ok(EventsReply::of(&req.ids, |id| found.get(&id).cloned()))
    }

    /// The grid rows of `ids` (at most a page), in that order.
    fn rows_by_id(&self, conn: &Connection, ctx: &Ctx, ids: &[u64], cq: &CompiledQuery) -> StoreResult<Vec<EventView>> {
        let mut found = self.views(conn, ctx, ids, cq)?;
        Ok(ids.iter().filter_map(|id| found.remove(&EventId::new(*id).ok()?)).collect())
    }

    /// The grid rows of those of `ids` that exist.
    fn views(&self, conn: &Connection, ctx: &Ctx, ids: &[u64], cq: &CompiledQuery) -> StoreResult<HashMap<EventId, EventView>> {
        let mut by_id = HashMap::new();
        if ids.is_empty() {
            return Ok(by_id);
        }
        let list: Vec<String> = ids.iter().map(u64::to_string).collect();
        // Only the segments whose id blocks hold the ids are read.
        let mut sorted: Vec<u64> = ids.to_vec();
        sorted.sort_unstable();
        let seg_dir = self.dir.join(crate::segments::SEGMENTS_DIR);
        let mut files = Vec::new();
        {
            let mut stmt = conn.prepare("SELECT file, first_id, end_id FROM segments").map_err(engine)?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u64>(1)?, r.get::<_, u64>(2)?)))
                .map_err(engine)?;
            for row in rows {
                let (file, first, end) = row.map_err(engine)?;
                let at = sorted.partition_point(|i| *i < first);
                if sorted.get(at).is_some_and(|i| *i < end) {
                    files.push(seg_dir.join(file).to_string_lossy().into_owned());
                }
            }
        }
        if files.is_empty() {
            return Ok(by_id);
        }
        let sql = format!(
            "SELECT {} FROM {} e WHERE e.id IN ({}) AND {}",
            rows_sql(&self.schema),
            crate::schema::parquet_from(&files),
            list.join(", "),
            crate::schema::READY
        );
        for_each_batch(conn, &sql, &self.schema, &mut |batch| {
            for r in batch.rows() {
                by_id.insert(r.id(), self.view(ctx, &r, cq));
            }
            ControlFlow::Continue(())
        })?;
        Ok(by_id)
    }
}
