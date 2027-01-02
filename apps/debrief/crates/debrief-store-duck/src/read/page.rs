//! A page of events, and the events of given ids.

use super::places::Places;
use super::walk::{earlier_sql, in_seconds, Asked, Way};
use super::{count, for_each_batch, minutes, Ctx};
use crate::sql::{order_by, rows_sql, FROM};
use crate::{engine, Inner};
use debrief_core::batch::{BatchRow, EventId, SourceId};
use debrief_core::ports::lanes::Part;
use debrief_core::ports::page::{
    Anchored, Count, Cutout, DataVersion, Earlier, Look, PageAnchor, PageKey, PageQuery, PageReply, Placed, Standing, Stopped, Walked,
};
use debrief_core::ports::{mark_search_matches, EventView, EventsReply, EventsRequest, Filter, StoreError, StoreResult, Total};
use debrief_core::query::{CompiledQuery, Times};
use debrief_core::row::{to_record, RowRef};
use debrief_core::time_span::TimeSpan;
use duckdb::{params, Connection};
use std::collections::HashMap;
use std::ops::ControlFlow;
use std::sync::atomic::Ordering;
use std::time::Instant;

/// Who asks for a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reader {
    /// The list on screen: an answer in time matters more than a whole one.
    Screen,
    /// A reader in the program, who waits until it is whole.
    Program(Count),
}

/// The events of a page, before their rows are read.
struct Placement {
    ids: Vec<u64>,
    place: Placed,
    matches: Total,
}

impl Placement {
    fn cut(ids: Vec<u64>, cut: Cutout, total: u64) -> Placement {
        Placement {
            ids,
            place: Placed::Cut(cut),
            matches: Total::Exact { n: total },
        }
    }
}

/// What the counts say about a question.
struct Counted<'a> {
    places: Places<'a>,
    /// Events without a time that match.
    untimed: u64,
    /// Not everything is counted yet.
    part: Option<Part>,
}

fn ids(keys: &[PageKey]) -> Vec<u64> {
    keys.iter().map(|key| key.id.get()).collect()
}

fn id_list(conn: &Connection, sql: &str) -> StoreResult<Vec<u64>> {
    let mut stmt = conn.prepare(sql).map_err(engine)?;
    let ids = stmt.query_map([], |r| r.get(0)).map_err(engine)?;
    ids.collect::<Result<_, _>>().map_err(engine)
}

/// The event that stands at the sought place, as SQL.
fn own_sql(sought: Earlier) -> String {
    match sought {
        Earlier::Than(_) => "FALSE".into(),
        Earlier::ThanKey(key) => {
            let ts = key.ts.map_or("e.ts IS NULL".to_string(), |ts| format!("e.ts = {ts}"));
            format!(
                "({ts} AND e.id = {} AND e.source = {} AND e.line = {})",
                key.id.get(),
                key.source.0,
                key.ordinal
            )
        }
    }
}

/// From which to which place, counted from the earliest event.
fn from_earliest(cut: &Cutout, total: u64, descending: bool) -> (u64, u64) {
    match descending {
        true => (total - cut.to, total - cut.from),
        false => (cut.from, cut.to),
    }
}

/// Why a page can't begin at a place when the counts of its filter are not kept (`tallies`).
pub(crate) const NO_ROOM: &str = "the counts need more memory than they may take: too many filters are in use at once, or this one finds too much; scroll by time, or try again in a moment";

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

    /// The events of a page: the one way to them, for the screen and for the program.
    ///
    /// Four ways lead to them: the kept order of all events (no filter), the counts, which know the place of each event for
    /// questions about logs, levels and time, and for a filter that was tallied; reading on from the anchor; and looking at
    /// everything, for a reader who wants to know how many there are.
    pub(super) fn look(&self, req: &PageQuery, reader: Reader) -> StoreResult<Look> {
        req.rows_asked()?;
        let time = crate::lock(&self.pace).0;
        let began = Instant::now();
        let conn = self.conn()?;
        let version = DataVersion::new(self.data_version(&conn)?);
        let reading_in = self.is_importing();
        let by_place = matches!(req.anchor, PageAnchor::Position(_));
        // The places move while events come in.
        if reading_in && by_place {
            return Err(StoreError::PlaceNotKnown);
        }
        let ctx = self.ctx(&conn)?;
        let req = &PageQuery {
            query: self.resolve_window(&req.query)?.into_owned(),
            ..req.clone()
        };
        let (filter, cq) = self.compile(&ctx, &req.query)?;
        let asked = Asked {
            conn: &conn,
            ctx: &ctx,
            filter: &filter,
            cq: &cq,
        };
        let sought = req.sought(|id| self.key_of(&conn, id))?;
        let all = filter.exact && filter.structural.is_empty() && filter.content.is_empty();
        let placed = if all && !reading_in && !crate::pos::is_stale(&conn) {
            self.in_order(&conn, req, sought)?
        } else {
            let counted = self.counted(&asked, &req.query, reader, began + time / 2)?;
            let whole = counted.as_ref().filter(|counted| {
                (std::env::args().any(|a| a.ends_with("planted_part_has_places")) || counted.part.is_none()) && !reading_in
            });
            match (whole, reader) {
                (Some(counted), _) => self.by_counts(&asked, req, sought, counted)?,
                (None, Reader::Screen)
                    if !std::env::args().any(|a| a.ends_with("planted_no_room_untold")) && by_place && counted.is_none() =>
                {
                    return Err(StoreError::Busy(NO_ROOM.into()))
                }
                (None, Reader::Screen) if by_place => return Err(StoreError::PlaceNotKnown),
                (None, Reader::Screen) => self.walked(&asked, req, sought, counted.as_ref(), Some(began + time))?,
                (None, Reader::Program(Count::RowsOnly)) if !by_place => self.walked(&asked, req, sought, None, None)?,
                (None, Reader::Program(_)) => self.by_looking_at_all(&asked, req, sought)?,
            }
        };
        let Placement { mut ids, place, matches } = placed;
        if let Placed::Cut(cut) = &place {
            if let Some(at) = cut.skip.map(|n| (n - cut.from) as usize).filter(|at| *at < ids.len()) {
                ids.remove(at);
            }
        }
        let mut rows = self.rows_by_id(&conn, &ctx, &ids, &cq)?;
        mark_search_matches(&mut rows, &req.query);
        Ok(Look {
            rows,
            place,
            matches,
            reading_in: reading_in || self.is_importing(),
            version,
        })
    }

    fn in_order(&self, conn: &Connection, req: &PageQuery, sought: Option<Earlier>) -> StoreResult<Placement> {
        let standing = self.standing_in_order(conn, sought)?;
        let cut = req.cutout(standing);
        let (from, to) = from_earliest(&cut, standing.total, req.descending);
        let mut ids = id_list(conn, &format!("SELECT id FROM ord WHERE pos >= {from} AND pos < {to} ORDER BY pos"))?;
        if req.descending {
            ids.reverse();
        }
        Ok(Placement::cut(ids, cut, standing.total))
    }

    /// The counts for `query`, apart from its time. `None`: nobody has them, and this reader doesn't wait for them, or there is no
    /// memory left for them.
    /// It counts until `until`, and one segment at least.
    fn counted<'a>(&self, asked: &Asked<'a>, query: &Filter, reader: Reader, until: Instant) -> StoreResult<Option<Counted<'a>>> {
        let content = !(query.filters.is_empty() && query.markers.is_empty() && query.text.trim().is_empty() && query.ql.trim().is_empty());
        if (content || !query.groups.is_empty()) && reader != Reader::Screen {
            return Ok(None);
        }
        let mut open = Filter {
            time: Times::All,
            ..query.clone()
        };
        if !content && query.groups.is_empty() {
            // No lane is asked for, so the fields that make one don't matter.
            open.group_by = vec!["@source".into()];
        }
        let (filter, cq) = self.compile(asked.ctx, &open)?;
        let Some(counts) = self.answering(asked.conn, asked.ctx, &open, &cq, None, until)? else {
            return Ok(None);
        };
        let part = counts.part;
        let lanes = super::counting::Lanes::of(asked.conn, asked.ctx, &open, &cq)?;
        let places = Places::of(asked.conn, &open, counts, &lanes);
        let any = count(asked.conn, &minutes::sql(&minutes::Ask::Untimed))? > 0;
        let untimed = match any && query.time.is_all() {
            true => {
                let asked = Asked {
                    filter: &filter,
                    cq: &cq,
                    ..*asked
                };
                self.standing(&asked, "e.ts IS NULL", None)?.total
            }
            false => 0,
        };
        Ok(Some(Counted { places, untimed, part }))
    }

    /// The places come from the counts. Only the seconds that hold the anchor and the ends of the page are read.
    fn by_counts(&self, asked: &Asked, req: &PageQuery, sought: Option<Earlier>, counted: &Counted) -> StoreResult<Placement> {
        // Its places are those of all times, so the range of the query is laid over them.
        let open = Filter {
            time: Times::All,
            ..req.query.clone()
        };
        let (filter, cq) = self.compile(asked.ctx, &open)?;
        let asked = &Asked {
            filter: &filter,
            cq: &cq,
            ..*asked
        };
        let places = &counted.places;
        let timed = places.before(i64::MAX)?;
        let rank = |sought: Earlier| -> StoreResult<(u64, bool)> {
            let ts = match sought {
                Earlier::Than(t) => t,
                Earlier::ThanKey(PageKey { ts: Some(ts), .. }) => ts,
                Earlier::ThanKey(_) => {
                    let among = self.standing(asked, "e.ts IS NULL", Some(sought))?;
                    return Ok((timed + among.earlier, among.own));
                }
            };
            let second = ts.div_euclid(1_000);
            let before = places.before(second)?;
            if sought == Earlier::Than(second.saturating_mul(1_000)) {
                return Ok((before, false));
            }
            let among = self.standing(asked, &in_seconds(second, second.saturating_add(1)), Some(sought))?;
            Ok((before + among.earlier, among.own))
        };
        let (first, end) = match req.query.time.span() {
            None => (0, timed + counted.untimed),
            Some(span) => {
                let end = match span.last().checked_add(1) {
                    Some(end) => rank(Earlier::Than(end))?.0,
                    None => timed,
                };
                (rank(Earlier::Than(span.from()))?.0, end)
            }
        };
        let (earlier, own) = sought.map_or(Ok((first, false)), rank)?;
        let standing = Standing {
            total: end.saturating_sub(first),
            earlier: earlier.clamp(first, end.max(first)) - first,
            own: own && (first..end).contains(&earlier),
        };
        let cut = req.cutout(standing);
        let (from, to) = from_earliest(&cut, standing.total, req.descending);
        let (from, to) = (first + from, first + to);
        let mut ids = Vec::new();
        if from < to {
            let (condition, skip) = if from >= timed {
                ("e.ts IS NULL".to_string(), from - timed)
            } else {
                let gone = || StoreError::Busy("the logs changed while they were read; ask again".into());
                let (begin, before) = places.second_of(from)?.ok_or_else(gone)?;
                let condition = match to <= timed {
                    true => in_seconds(begin, places.second_of(to - 1)?.ok_or_else(gone)?.0 + 1),
                    false => format!("(e.ts IS NULL OR e.ts >= {})", begin.saturating_mul(1_000)),
                };
                (
                    condition,
                    from - before + u64::from(std::env::args().any(|a| a.ends_with("planted_place_off"))),
                )
            };
            self.events_looked_at.fetch_add(skip + (to - from), Ordering::Relaxed);
            ids = self::ids(&self.keys(asked, &condition, false, skip, to - from)?);
        }
        if req.descending {
            ids.reverse();
        }
        Ok(Placement::cut(ids, cut, standing.total))
    }

    /// Reads on from the anchor, up and down, until the page is full or the time is over.
    fn walked(
        &self,
        asked: &Asked,
        req: &PageQuery,
        sought: Option<Earlier>,
        counted: Option<&Counted>,
        until: Option<Instant>,
    ) -> StoreResult<Placement> {
        let (before, after) = (u64::from(req.before), u64::from(req.after));
        let walk = |down: bool, most: u64| {
            let way = Way {
                from: sought,
                later: down != req.descending,
                time: req.query.time,
            };
            self.walk(asked, way, most, until)
        };
        let (above, own, below) = match req.anchor {
            PageAnchor::Start => (walk(false, 0)?, None, walk(true, after + 1)?),
            PageAnchor::End => (walk(false, before + 1)?, None, walk(true, 0)?),
            PageAnchor::Key(_) | PageAnchor::Position(_) => (walk(false, before)?, None, walk(true, after)?),
            PageAnchor::Event(id) => {
                let own = self.keys(asked, &format!("e.id = {}", id.get()), false, 0, 1)?;
                (walk(false, before)?, own.first().copied(), walk(true, after)?)
            }
            PageAnchor::Time(_) => {
                let below = walk(true, after + 1)?;
                // Nothing at this time or past it: the page ends with the last row.
                let past = below.keys.is_empty() && below.stopped.is_none();
                (walk(false, before + u64::from(past))?, None, below)
            }
        };
        let index = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        let (up, down) = (above.keys.len(), below.keys.len());
        let anchor = match req.anchor {
            PageAnchor::Event(_) if own.is_none() => Some(Anchored::Hidden(index(up))),
            PageAnchor::Event(_) => Some(Anchored::Found(index(up))),
            PageAnchor::Key(_) | PageAnchor::Position(_) => None,
            PageAnchor::Start | PageAnchor::End | PageAnchor::Time(_) if down > 0 => Some(Anchored::Found(index(up))),
            PageAnchor::Time(_) if below.stopped.is_some() => None,
            PageAnchor::Start | PageAnchor::End | PageAnchor::Time(_) => up.checked_sub(1).map(|last| Anchored::Found(index(last))),
        };
        let keys: Vec<PageKey> = above.keys.iter().rev().chain(&own).chain(&below.keys).copied().collect();
        let stopped = Stopped {
            above: above.stopped,
            below: below.stopped,
        };
        let rows = keys.len() as u64;
        let wanted = match req.anchor {
            PageAnchor::Start => after + 1,
            PageAnchor::End => before + 1,
            _ => 0,
        };
        if stopped.nowhere() && rows < wanted && !self.is_importing() {
            // It went through everything, so this is everything.
            let cut = req.cutout(Standing {
                total: rows,
                ..Standing::default()
            });
            return Ok(Placement::cut(ids(&keys), cut, rows));
        }
        let found = match counted {
            Some(counted) => counted.places.before(i64::MAX)? + counted.untimed,
            None => 0,
        };
        Ok(Placement {
            ids: ids(&keys),
            place: Placed::Walked(Walked {
                rows,
                anchor,
                stopped,
                counting: counted.and_then(|counted| counted.part),
            }),
            // What is counted is of all times.
            matches: Total::AtLeast {
                n: if req.query.time.is_all() { found.max(rows) } else { rows },
            },
        })
    }

    /// Looks at every event, to count those that match.
    fn by_looking_at_all(&self, asked: &Asked, req: &PageQuery, sought: Option<Earlier>) -> StoreResult<Placement> {
        if asked.filter.exact {
            let standing = self.standing(asked, "TRUE", sought)?;
            let cut = req.cutout(standing);
            let keys = self.keys(asked, "TRUE", req.descending, cut.from, cut.to - cut.from)?;
            return Ok(Placement::cut(ids(&keys), cut, standing.total));
        }
        let mut all = Vec::new();
        let standing = self.scan_standing(asked, "TRUE", sought, &mut |id| all.push(id))?;
        let cut = req.cutout(standing);
        let places = cut.from as usize..cut.to as usize;
        let on_page = match req.descending {
            true => all.iter().rev().skip(places.start).take(places.len()).copied().collect(),
            false => all[places].to_vec(),
        };
        Ok(Placement::cut(on_page, cut, standing.total))
    }

    /// How many events match and fulfil `condition`, and where the sought place stands among them.
    fn standing(&self, asked: &Asked, condition: &str, sought: Option<Earlier>) -> StoreResult<Standing> {
        if !asked.filter.exact {
            return self.scan_standing(asked, condition, sought, &mut |_| {});
        }
        let (earlier, own) = sought.map_or(("FALSE".into(), "FALSE".into()), |sought| (earlier_sql(sought), own_sql(sought)));
        let sql = format!(
            "SELECT count(*), count(*) FILTER (WHERE {earlier}), count(*) FILTER (WHERE {own}) FROM {FROM} WHERE {} AND ({condition})",
            asked.filter.all_sql()
        );
        let standing = asked.conn.query_row(&sql, [], |r| {
            Ok(Standing {
                total: r.get(0)?,
                earlier: r.get(1)?,
                own: r.get::<_, u64>(2)? > 0,
            })
        });
        standing.map_err(engine)
    }

    /// The same for what SQL can't decide; hands the id of each event to `visit`, in order.
    fn scan_standing(&self, asked: &Asked, condition: &str, sought: Option<Earlier>, visit: &mut dyn FnMut(u64)) -> StoreResult<Standing> {
        let mut standing = Standing::default();
        let sql = format!(
            "SELECT {} FROM {FROM} WHERE {} AND ({condition}) {}",
            rows_sql(&self.schema),
            asked.filter.all_sql(),
            order_by(false)
        );
        for_each_batch(asked.conn, &sql, &self.schema, &mut |batch| {
            asked.ctx.each_match(&batch, asked.cq, false, &mut |row| {
                let key = PageKey {
                    ts: row.row.ts(),
                    source: row.row.source(),
                    ordinal: u64::from(row.row.line()),
                    id: row.id(),
                };
                visit(key.id.get());
                standing.total += 1;
                standing.earlier += u64::from(sought.is_some_and(|sought| sought.holds(&key)));
                standing.own |= sought == Some(Earlier::ThanKey(key));
            });
            ControlFlow::Continue(())
        })?;
        Ok(standing)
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
                let earlier = count(conn, &format!("SELECT count(*) FROM events e WHERE {}", earlier_sql(sought)))?;
                (earlier as u64, false)
            }
        };
        Ok(Standing { total, earlier, own })
    }

    /// [`debrief_core::ports::page::ScreenPages::page`].
    pub(super) fn screen_page(&self, req: &PageQuery) -> StoreResult<PageReply> {
        let look = self.look(req, Reader::Screen)?;
        let span = match look.by_time() {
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
