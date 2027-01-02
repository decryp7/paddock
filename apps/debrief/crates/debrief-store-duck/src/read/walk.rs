//! Reading events in their order, piece by piece, until there are enough or the time is over. Only the pieces that are read cost
//! something: the last page of a large store costs what the first one does.

use super::places::{Piece, Places};
use super::{for_each_batch, Ctx};
use crate::sql::{order_by, rows_sql, SqlFilter, FROM, TIME_KEY};
use crate::{engine, event_id, Inner};
use debrief_core::batch::{EventId, SourceId};
use debrief_core::ports::page::{Earlier, PageKey};
use debrief_core::ports::StoreResult;
use debrief_core::query::{CompiledQuery, Times};
use debrief_core::row::RowRef;
use duckdb::Connection;
use std::collections::VecDeque;
use std::ops::ControlFlow;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

/// How many events a piece has at first. While a piece takes less than [`QUICK`], the next one is twice as large.
const FIRST_PIECE: u64 = 50_000;
const QUICK: Duration = Duration::from_millis(50);
/// The largest piece: of a question that SQL decides, and of one that needs each event here.
const LARGEST: u64 = 4_000_000;
const LARGEST_SCAN: u64 = 200_000;

/// The events that come earlier than the sought place, as SQL.
pub(super) fn earlier_sql(sought: Earlier) -> String {
    match sought {
        Earlier::Than(t) => format!("coalesce(e.ts < {t}, FALSE)"),
        Earlier::ThanKey(key) => key_sql(&key, "<"),
    }
}

/// The others, without the one that stands at it.
fn later_sql(sought: Earlier) -> String {
    match sought {
        Earlier::Than(t) => format!("coalesce(e.ts >= {t}, TRUE)"),
        Earlier::ThanKey(key) => key_sql(
            &key,
            if std::env::args().any(|a| a.ends_with("planted_event_twice")) {
                ">="
            } else {
                ">"
            },
        ),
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

/// A question, and what SQL can do of it.
pub(super) struct Asked<'a> {
    pub conn: &'a Connection,
    pub ctx: &'a Ctx,
    pub filter: &'a SqlFilter,
    pub cq: &'a CompiledQuery,
}

/// What a walk found, beginning with the event next to where it began.
pub(super) struct Found {
    pub keys: Vec<PageKey>,
    /// The time was over: everything up to this place was looked at, and nothing behind it.
    pub stopped: Option<PageKey>,
}

/// Where a walk begins and which way it goes.
#[derive(Debug, Clone, Copy)]
pub(super) struct Way {
    /// `None`: at the end of the events that the walk comes from.
    pub from: Option<Earlier>,
    /// To the later events.
    pub later: bool,
    pub time: Times,
}

impl Way {
    /// The time it begins at; `Some(None)`: at the events without one.
    fn begins(&self) -> Option<Option<i64>> {
        self.from.map(|from| match from {
            Earlier::Than(t) => Some(t),
            Earlier::ThanKey(key) => key.ts,
        })
    }
}

/// Events without a time, of one source: from this line up to that one, which isn't part of it.
#[derive(Debug, Clone, Copy)]
struct Lines {
    source: u32,
    from: u64,
    to: u64,
}

enum Next {
    Time { from: i64, to: i64, events: u64 },
    Lines(Lines),
}

/// The pieces that a walk still has before it.
struct Ahead<'a> {
    places: Places<'a>,
    later: bool,
    timed: VecDeque<Piece>,
    untimed: VecDeque<Lines>,
}

impl<'a> Ahead<'a> {
    fn of(asked: &Asked<'a>, way: &Way) -> StoreResult<Ahead<'a>> {
        let places = Places::of_all(asked.conn);
        let second = |ms: i64| ms.div_euclid(1_000);
        let (mut from, mut to) = match way.time.span() {
            Some(span) => (second(span.from()), second(span.last()).saturating_add(1)),
            None => (i64::MIN, i64::MAX),
        };
        let begins = way.begins();
        match (begins, way.later) {
            (Some(Some(t)), true) => from = from.max(second(t)),
            (Some(Some(t)), false) => to = to.min(second(t).saturating_add(1)),
            _ => {}
        }
        // A piece begins with its hour, which may be before the second asked for.
        from = from.div_euclid(3_600).saturating_mul(3_600);
        let mut timed: VecDeque<Piece> = match (begins, way.later) {
            (Some(None), true) => VecDeque::new(),
            _ => places.pieces(0, from, to)?.into(),
        };
        let without_time = !std::env::args().any(|a| a.ends_with("planted_no_untimed"))
            && way.time.is_all()
            && (way.later || matches!(begins, None | Some(None)));
        let mut untimed: VecDeque<Lines> = match without_time {
            true => lines(asked.conn, way)?,
            false => VecDeque::new(),
        };
        if !way.later {
            timed.make_contiguous().reverse();
            untimed.make_contiguous().reverse();
        }
        Ok(Ahead {
            places,
            later: way.later,
            timed,
            untimed,
        })
    }

    fn is_empty(&self) -> bool {
        self.timed.is_empty() && self.untimed.is_empty()
    }

    /// The next piece, of about this many events.
    fn next(&mut self, about: u64) -> StoreResult<Option<Next>> {
        // Events without a time come last.
        if !self.later || self.timed.is_empty() {
            if let Some(lines) = self.untimed.pop_front() {
                return Ok(Some(Next::Lines(lines)));
            }
        }
        while let Some(first) = self.timed.pop_front() {
            if first.events > about {
                if let Some(mut finer) = self.places.finer(first)? {
                    if self.later {
                        finer.reverse();
                    }
                    finer.into_iter().for_each(|piece| self.timed.push_front(piece));
                    continue;
                }
            }
            let (mut from, mut to, mut events) = (first.from, first.to, first.events);
            while let Some(piece) = self.timed.front().filter(|piece| events + piece.events <= about) {
                (from, to, events) = (from.min(piece.from), to.max(piece.to), events + piece.events);
                self.timed.pop_front();
            }
            return Ok(Some(Next::Time { from, to, events }));
        }
        Ok(None)
    }
}

/// The events without a time that `way` comes to, in pieces.
fn lines(conn: &Connection, way: &Way) -> StoreResult<VecDeque<Lines>> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT e.source, min(e.line), max(e.line) FROM {FROM} WHERE e.ts IS NULL GROUP BY e.source ORDER BY e.source"
        ))
        .map_err(engine)?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, u32>(0)?, r.get::<_, u32>(1)?, r.get::<_, u32>(2)?)))
        .map_err(engine)?;
    let key = match way.from {
        Some(Earlier::ThanKey(key)) if key.ts.is_none() => Some(key),
        _ => None,
    };
    let wanted = |lines: &Lines| {
        key.is_none_or(|key| match way.later {
            true => (lines.source, lines.to) > (key.source.0, key.ordinal),
            false => (lines.source, lines.from) <= (key.source.0, key.ordinal),
        })
    };
    let mut all = VecDeque::new();
    for row in rows {
        let (source, first, last) = row.map_err(engine)?;
        let end = u64::from(last) + 1;
        let begins = (u64::from(first)..end).step_by(FIRST_PIECE as usize);
        let piece = |from| Lines {
            source,
            from,
            to: end.min(from + FIRST_PIECE),
        };
        all.extend(begins.map(piece).filter(wanted));
    }
    Ok(all)
}

impl Next {
    fn condition(&self) -> String {
        match self {
            Next::Time { from, to, .. } => in_seconds(*from, *to),
            Next::Lines(Lines { source, from, to }) => {
                format!("e.ts IS NULL AND e.source = {source} AND e.line >= {from} AND e.line < {to}")
            }
        }
    }

    fn events(&self) -> u64 {
        match self {
            Next::Time { events, .. } => *events,
            Next::Lines(lines) => lines.to - lines.from,
        }
    }

    /// The place behind its last event, in the direction of the walk.
    fn end(&self, later: bool) -> PageKey {
        let (ts, source, ordinal) = match (self, later) {
            (Next::Time { to, .. }, true) => (Some(to.saturating_mul(1_000).saturating_sub(1)), u32::MAX, u64::MAX),
            (Next::Time { from, .. }, false) => (Some(from.saturating_mul(1_000)), 0, 0),
            (Next::Lines(lines), true) => (None, lines.source, lines.to - 1),
            (Next::Lines(lines), false) => (None, lines.source, lines.from),
        };
        PageKey {
            ts,
            source: SourceId(source),
            ordinal,
            id: if later { EventId::LAST } else { EventId::from(0_u32) },
        }
    }
}

/// The events of these seconds, up to `to`, which isn't part of it.
pub(super) fn in_seconds(from: i64, to: i64) -> String {
    format!("e.ts >= {} AND e.ts < {}", from.saturating_mul(1_000), to.saturating_mul(1_000))
}

impl Inner {
    /// The keys of the events that match and fulfil `condition`, in their order: `most` of them after the first `skip`.
    pub(super) fn keys(&self, asked: &Asked, condition: &str, descending: bool, skip: u64, most: u64) -> StoreResult<Vec<PageKey>> {
        let mut keys = Vec::new();
        if most == 0 {
            return Ok(keys);
        }
        let place = format!(
            "FROM {FROM} WHERE {} AND ({condition}) {}",
            asked.filter.all_sql(),
            order_by(descending)
        );
        if asked.filter.exact {
            let sql = format!("SELECT e.ts, e.source, e.line, e.id {place} LIMIT {most} OFFSET {skip}");
            let mut stmt = asked.conn.prepare(&sql).map_err(engine)?;
            let mut rows = stmt.query([]).map_err(engine)?;
            while let Some(r) = rows.next().map_err(engine)? {
                keys.push(PageKey {
                    ts: r.get(0).map_err(engine)?,
                    source: SourceId(r.get(1).map_err(engine)?),
                    ordinal: u64::from(r.get::<_, u32>(2).map_err(engine)?),
                    id: event_id(r.get(3))?,
                });
            }
            return Ok(keys);
        }
        let mut before = skip;
        let sql = format!("SELECT {} {place}", rows_sql(&self.schema));
        for_each_batch(asked.conn, &sql, &self.schema, &mut |batch| {
            asked.ctx.each_match(&batch, asked.cq, false, &mut |row| {
                if before > 0 {
                    before -= 1;
                } else if (keys.len() as u64) < most {
                    keys.push(PageKey {
                        ts: row.row.ts(),
                        source: row.row.source(),
                        ordinal: u64::from(row.row.line()),
                        id: row.id(),
                    });
                }
            });
            match (keys.len() as u64) < most {
                true => ControlFlow::Continue(()),
                false => ControlFlow::Break(()),
            }
        })?;
        Ok(keys)
    }

    /// The `most` next events that match, in the direction of `way`. With `until` it ends then, but looks at one piece at least.
    pub(super) fn walk(&self, asked: &Asked, way: Way, most: u64, until: Option<Instant>) -> StoreResult<Found> {
        let mut found = Found {
            keys: Vec::new(),
            stopped: None,
        };
        if most == 0 {
            return Ok(found);
        }
        let beyond = match way.from {
            None => "TRUE".into(),
            Some(from) if way.later => later_sql(from),
            Some(from) => earlier_sql(from),
        };
        let largest = if asked.filter.exact { LARGEST } else { LARGEST_SCAN };
        let mut about = FIRST_PIECE;
        let mut ahead = Ahead::of(asked, &way)?;
        while let Some(piece) = ahead.next(about)? {
            let began = Instant::now();
            let condition = format!("{} AND {beyond}", piece.condition());
            let wanted = most - found.keys.len() as u64;
            found.keys.extend(self.keys(asked, &condition, !way.later, 0, wanted)?);
            self.events_looked_at.fetch_add(piece.events(), Ordering::Relaxed);
            if found.keys.len() as u64 >= most {
                break;
            }
            if until.is_some_and(|until| Instant::now() >= until) && !ahead.is_empty() {
                if !std::env::args().any(|a| a.ends_with("planted_stop_untold")) {
                    found.stopped = Some(piece.end(way.later));
                }
                break;
            }
            // Whoever waits for the end gets it soonest in large pieces.
            if until.is_none() || began.elapsed() < QUICK {
                about = (about * 2).min(largest);
            }
        }
        Ok(found)
    }
}
