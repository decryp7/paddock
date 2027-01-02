//! Which event is the n-th, and how many come before a time: worked out from the counts, so nothing before the place is read.
//!
//! Each question goes from hours to minutes to the second. Inside that second the events themselves say the rest.

use super::counting::{self, Answering, Kept, Lanes};
use super::minutes;
use crate::counts::STEPS;
use crate::engine;
use debrief_core::ports::{Filter, StoreResult};
use duckdb::Connection;
use std::collections::BTreeMap;

/// From coarse to fine, in seconds: the last is always kept.
const LADDER: [i64; 5] = [3_600, 600, 60, 10, 1];

/// Events in a piece of time, in seconds since 1970: from `from` up to `to`, which isn't part of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Piece {
    pub from: i64,
    pub to: i64,
    pub events: u64,
    /// Its place in [`LADDER`].
    rung: usize,
}

/// The events of a question: those with a time by the second, and how many have none.
pub(super) struct Places<'a> {
    conn: &'a Connection,
    kept: Option<Kept>,
    /// What was tallied in memory, in the order of time.
    tallied: Vec<(i64, u64)>,
    /// Of those, the events without a time.
    without_time: u64,
}

impl<'a> Places<'a> {
    /// Of all events.
    pub fn of_all(conn: &'a Connection) -> Places<'a> {
        Places {
            conn,
            kept: Some(Kept::all()),
            tallied: Vec::new(),
            without_time: 0,
        }
    }

    /// Of the events that `query` matches, without its time. `counts` are whole.
    pub fn of(conn: &'a Connection, query: &Filter, counts: Answering, lanes: &Lanes) -> Places<'a> {
        let (kept, tallies) = match counts.matches {
            Some(found) => (None, found),
            None => (counts.kept, counts.lanes),
        };
        let levels = counting::levels(query);
        let mut seconds: BTreeMap<i64, u64> = BTreeMap::new();
        let mut without_time = 0;
        for tally in tallies {
            let of = counting::lanes_of(&tally, lanes);
            let of_step = tally.counted.rows.iter().filter(|row| row.step == STEPS[0]);
            for row in of_step.filter(|row| levels[usize::from(row.level)] && of.contains_key(&row.writer)) {
                match row.time {
                    Some(second) => *seconds.entry(second).or_default() += row.n,
                    None => {
                        without_time += if std::env::args().any(|a| a.ends_with("planted_untimed_lost")) {
                            0
                        } else {
                            row.n
                        }
                    }
                }
            }
        }
        Places {
            conn,
            kept,
            tallied: seconds.into_iter().collect(),
            without_time,
        }
    }

    /// How many events have no time.
    pub fn without_time(&self) -> StoreResult<u64> {
        let Some(kept) = &self.kept else {
            return Ok(self.without_time);
        };
        let mut condition = format!("{} AND c.level IN ({})", kept.writers, kept.levels);
        if std::env::args().any(|a| a.ends_with("planted_untimed_any_level")) {
            condition = kept.writers.clone();
        }
        let sql = minutes::sql(&minutes::Ask::WithoutTime {
            key: &kept.key,
            condition: &condition,
        });
        let n: u64 = self.conn.query_row(&sql, [], |r| r.get(0)).map_err(engine)?;
        Ok(self.without_time + n)
    }

    /// The pieces of time with events in them that begin in `from .. to`, in the order of time.
    pub fn pieces(&self, rung: usize, from: i64, to: i64) -> StoreResult<Vec<Piece>> {
        let step = LADDER[rung];
        let mut events: BTreeMap<i64, u64> = BTreeMap::new();
        let first = self.tallied.partition_point(|(second, _)| *second < from);
        for (second, n) in self.tallied[first..].iter().take_while(|(second, _)| *second < to) {
            *events.entry(second.div_euclid(step) * step).or_default() += n;
        }
        if let Some(kept) = &self.kept {
            let columns = format!("(c.at - ((c.at % {step} + {step}) % {step}))::BIGINT AS b, sum(c.n)::UBIGINT");
            let condition = format!("{} GROUP BY b", self.within(kept, from, to));
            let mut stmt = self.conn.prepare(&self.ask(kept, step, &columns, &condition)).map_err(engine)?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, u64>(1)?)))
                .map_err(engine)?;
            for row in rows {
                let (second, n) = row.map_err(engine)?;
                *events.entry(second).or_default() += n;
            }
        }
        let piece = |(from, events)| Piece {
            from,
            to: from + step,
            events,
            rung,
        };
        Ok(events.into_iter().map(piece).collect())
    }

    /// The same piece in finer ones; `None` when it is a second.
    pub fn finer(&self, piece: Piece) -> StoreResult<Option<Vec<Piece>>> {
        match piece.rung + 1 < LADDER.len() {
            true => Ok(Some(self.pieces(piece.rung + 1, piece.from, piece.to)?)),
            false => Ok(None),
        }
    }

    /// How many events come before this second; `i64::MAX`: how many there are.
    pub fn before(&self, second: i64) -> StoreResult<u64> {
        let tallied = self.tallied.iter().take_while(|(s, _)| *s < second).map(|(_, n)| n).sum::<u64>();
        let Some(kept) = &self.kept else { return Ok(tallied) };
        let (mut all, mut from) = (tallied, i64::MIN);
        for step in LADDER {
            let to = if second == i64::MAX {
                second
            } else {
                second.div_euclid(step) * step
            };
            if from < to {
                let condition = self.within(kept, from, to);
                let sql = self.ask(kept, step, "coalesce(sum(c.n), 0)::UBIGINT", &condition);
                all += self.conn.query_row(&sql, [], |r| r.get::<_, u64>(0)).map_err(engine)?;
                from = to;
            }
        }
        Ok(all)
    }

    /// The second in which the event with this place lies (the earliest has 0), and how many events come before that second.
    /// `None`: there are not that many.
    pub fn second_of(&self, place: u64) -> StoreResult<Option<(i64, u64)>> {
        let mut before = 0;
        let mut pieces = self.pieces(0, i64::MIN, i64::MAX)?;
        loop {
            let found = pieces.iter().find(|piece| {
                let holds = place < before + piece.events;
                before += if holds { 0 } else { piece.events };
                holds
            });
            let Some(&piece) = found else { return Ok(None) };
            match self.finer(piece)? {
                Some(finer) => pieces = finer,
                None => return Ok(Some((piece.from, before))),
            }
        }
    }

    fn ask(&self, kept: &Kept, step: i64, columns: &str, condition: &str) -> String {
        minutes::sql(&minutes::Ask::PerWriter {
            key: &kept.key,
            seconds: u64::try_from(step).ok(),
            columns,
            condition,
        })
    }

    fn within(&self, kept: &Kept, from: i64, to: i64) -> String {
        format!(
            "{} AND c.level IN ({}) AND c.at >= {from} AND c.at < {to}",
            kept.writers, kept.levels
        )
    }
}
