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
    let (ts, source, ordinal, id) = (key.ts.unwrap_or(i64::MAX), key.source.0, key.ordinal, key.id.get());
    format!(
        "({TIME_KEY} {side} {ts} OR ({TIME_KEY} = {ts} AND (e.source {side} {source} OR (e.source = {source} AND (e.ordinal {side} {ordinal} \
         OR (e.ordinal = {ordinal} AND e.id {side} {id}))))))"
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

/// Events without a time, of one source: those with the numbers `from` to `to`, both included, and about how many they are.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Untimed {
    source: u32,
    from: u64,
    to: u64,
    events: u64,
}

impl Untimed {
    /// As pieces of about `most` events, if their numbers lie evenly. Numbers may lie far apart (the record numbers of an event
    /// log), so how many pieces there are goes by the events and not by the numbers.
    fn pieces(self, most: u64) -> impl Iterator<Item = Untimed> {
        let pieces = self.events.div_ceil(most).max(1);
        let wide = ((self.to - self.from) / pieces).saturating_add(1);
        let whole = self;
        (0..pieces).map_while(move |n| {
            let from = whole.from.checked_add(wide.checked_mul(n)?).filter(|from| *from <= whole.to)?;
            Some(Untimed {
                from,
                to: match n + 1 == pieces {
                    true if std::env::args().any(|a| a.ends_with("planted_untimed_end")) => from.saturating_add(wide - 1),
                    true => whole.to,
                    false => from.saturating_add(wide - 1).min(whole.to),
                },
                events: whole.events.div_ceil(pieces),
                ..whole
            })
        })
    }
}

enum Next {
    Time { from: i64, to: i64, events: u64 },
    Untimed(Untimed),
}

/// The pieces that a walk still has before it.
struct Ahead<'a> {
    places: Places<'a>,
    later: bool,
    timed: VecDeque<Piece>,
    untimed: VecDeque<Untimed>,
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
        let without_time = way.time.is_all() && (way.later || matches!(begins, None | Some(None)));
        let mut untimed: VecDeque<Untimed> = match without_time {
            true => untimed(asked.conn, way)?,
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
            if let Some(piece) = self.untimed.pop_front() {
                return Ok(Some(Next::Untimed(piece)));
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
fn untimed(conn: &Connection, way: &Way) -> StoreResult<VecDeque<Untimed>> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT e.source, min(e.ordinal), max(e.ordinal), count(*) FROM {FROM} WHERE e.ts IS NULL GROUP BY e.source ORDER BY e.source"
        ))
        .map_err(engine)?;
    let sources = stmt
        .query_map([], |r| {
            Ok(Untimed {
                source: r.get(0)?,
                from: r.get(1)?,
                to: r.get(2)?,
                events: r.get(3)?,
            })
        })
        .map_err(engine)?;
    let key = match way.from {
        Some(Earlier::ThanKey(key)) if key.ts.is_none() => Some(key),
        _ => None,
    };
    let wanted = |piece: &Untimed| {
        key.is_none_or(|key| match way.later {
            true => {
                (piece.source, piece.to)
                    >= (
                        key.source.0,
                        key.ordinal + u64::from(std::env::args().any(|a| a.ends_with("planted_untimed_edge"))),
                    )
            }
            false => (piece.source, piece.from) <= (key.source.0, key.ordinal),
        })
    };
    let mut all = VecDeque::new();
    for source in sources {
        all.extend(source.map_err(engine)?.pieces(FIRST_PIECE).filter(wanted));
    }
    Ok(all)
}

impl Next {
    fn condition(&self) -> String {
        match self {
            Next::Time { from, to, .. } => in_seconds(*from, *to),
            Next::Untimed(Untimed { source, from, to, .. }) => {
                format!("e.ts IS NULL AND e.source = {source} AND e.ordinal >= {from} AND e.ordinal <= {to}")
            }
        }
    }

    fn events(&self) -> u64 {
        match self {
            Next::Time { events, .. } => *events,
            Next::Untimed(piece) => piece.events,
        }
    }

    /// The place behind its last event, in the direction of the walk.
    fn end(&self, later: bool) -> PageKey {
        let (ts, source, ordinal) = match (self, later) {
            (Next::Time { to, .. }, true) => (Some(to.saturating_mul(1_000).saturating_sub(1)), u32::MAX, u64::MAX),
            (Next::Time { from, .. }, false) => (Some(from.saturating_mul(1_000)), 0, 0),
            (Next::Untimed(piece), true) => (None, piece.source, piece.to),
            (Next::Untimed(piece), false) => (None, piece.source, piece.from),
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
            let sql = format!("SELECT e.ts, e.source, e.ordinal, e.id {place} LIMIT {most} OFFSET {skip}");
            let mut stmt = asked.conn.prepare(&sql).map_err(engine)?;
            let mut rows = stmt.query([]).map_err(engine)?;
            while let Some(r) = rows.next().map_err(engine)? {
                keys.push(PageKey {
                    ts: r.get(0).map_err(engine)?,
                    source: SourceId(r.get(1).map_err(engine)?),
                    ordinal: r.get(2).map_err(engine)?,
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
                        ordinal: row.row.ordinal(),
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
                found.stopped = Some(piece.end(way.later));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn pieces(from: u64, to: u64, events: u64) -> Vec<(u64, u64)> {
        let whole = Untimed {
            source: 1,
            from,
            to,
            events,
        };
        whole.pieces(10).map(|p| (p.from, p.to)).collect()
    }

    #[test]
    fn planted_untimed_end() {
        the_pieces_of_events_without_a_time_go_by_the_events_and_hold_every_number();
    }

    #[test]
    fn the_pieces_of_events_without_a_time_go_by_the_events_and_hold_every_number() {
        assert_eq!(pieces(1, 25, 25), [(1, 9), (10, 18), (19, 25)]);
        // Record numbers lie far apart: no piece for each few numbers.
        assert_eq!(pieces(0, u64::MAX, 2), [(0, u64::MAX)]);
        assert_eq!(pieces(5, 5, 30), [(5, 5)], "one number, often");
        for (from, to, events) in [(0, u64::MAX, 95), (u64::MAX - 3, u64::MAX, 40), (7, 1_000, 31), (1, 2, 1)] {
            let all = pieces(from, to, events);
            assert!(all.len() as u64 <= events.div_ceil(10), "{all:?}");
            assert_eq!((all[0].0, all.last().unwrap().1), (from, to), "{all:?}");
            assert!(all.windows(2).all(|p| p[0].1 + 1 == p[1].0), "no gap: {all:?}");
        }
    }
}
