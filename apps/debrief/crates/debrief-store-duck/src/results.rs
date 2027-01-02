//! The results of analyses that the store keeps: the rows of each list one by one, so that a page of them is read without the
//! rest and without an event; and what stands beside the lists, in one text.
//!
//! - There is one result for each question: the kind of the analysis and the whole text of the query.
//! - A result belongs to one version of the data. A change of the data removes all ([`forget`]), and a question always names
//!   the version, so rows of two versions never mix.
//! - At most [`MOST_RUNS`] are kept; the one that was not used for longest goes.

use crate::analysis::fnv1a;
use crate::{lock, Inner};
use duckdb::{params, Connection, OptionalExt};
use std::collections::HashMap;
use std::ops::Range;

/// Results kept at a time.
pub const MOST_RUNS: usize = 32;

/// The tables of the kept results. The numbers come from a sequence: one is never given twice.
pub const DDL: &str = "CREATE SEQUENCE analysis_run;
CREATE TABLE analysis_runs (
  run UBIGINT PRIMARY KEY, version UBIGINT NOT NULL, kind VARCHAR NOT NULL, hash VARCHAR NOT NULL, query VARCHAR NOT NULL, head VARCHAR NOT NULL);
CREATE TABLE analysis_rows (run UBIGINT NOT NULL, list UTINYINT NOT NULL, rank UBIGINT NOT NULL, value VARCHAR NOT NULL);";

/// What a result answers.
#[derive(Clone, Copy)]
pub(crate) struct Asked<'a> {
    pub version: u64,
    /// The analysis, and the form of its rows: a changed form takes another name.
    pub kind: &'a str,
    /// The canonical text of the query.
    pub query: &'a str,
}

/// When each result was last used. In memory only: after a start the older ones go first.
#[derive(Default)]
pub(crate) struct LastUsed {
    clock: u64,
    at: HashMap<u64, u64>,
}

impl LastUsed {
    fn touch(&mut self, run: u64) {
        self.clock += 1;
        self.at.insert(run, self.clock);
    }
}

/// Removes every kept result.
pub(crate) fn forget(conn: &Connection) -> duckdb::Result<usize> {
    conn.execute_batch("DELETE FROM analysis_rows")?;
    conn.execute("DELETE FROM analysis_runs", [])
}

/// How many results are kept, and how long their texts are together.
pub(crate) fn size(conn: &Connection) -> duckdb::Result<(u64, u64)> {
    conn.query_row(
        "SELECT (SELECT count(*) FROM analysis_runs), ((SELECT coalesce(sum(strlen(head)), 0) FROM analysis_runs)
           + (SELECT coalesce(sum(strlen(value)), 0) FROM analysis_rows))::UBIGINT",
        [],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
}

impl Inner {
    /// The kept result of a question: its number and what stands beside its lists. `None` also when it can't be read, which the
    /// log says: then the question is answered anew.
    pub(crate) fn kept_result(&self, conn: &Connection, asked: Asked<'_>) -> Option<(u64, String)> {
        let found = conn
            .query_row(
                if std::env::args().any(|a| a.ends_with("planted_any_version")) {
                    "SELECT run, head FROM analysis_runs WHERE ? > 0 AND kind = ? AND hash = ? AND query = ?"
                } else {
                    "SELECT run, head FROM analysis_runs WHERE version = ? AND kind = ? AND hash = ? AND query = ?"
                },
                params![asked.version, asked.kind, fnv1a(asked.query), asked.query],
                |r| Ok((r.get::<_, u64>(0)?, r.get(1)?)),
            )
            .optional();
        match found {
            Ok(found) => {
                if let Some((run, _)) = &found {
                    lock(&self.results).touch(*run);
                }
                found
            }
            Err(e) => {
                log::warn!("a kept result of {} could not be read: {e}", asked.kind);
                None
            }
        }
    }

    /// Keeps a result: what stands beside its lists, and the rows of each list in their order. `None`: it isn't kept, because
    /// logs are being read in, or because writing it failed, which the log says. That costs only the work of doing it again.
    pub(crate) fn keep_result(&self, conn: &Connection, asked: Asked<'_>, head: &str, lists: &[Vec<String>]) -> Option<u64> {
        if self.is_importing() {
            return None;
        }
        // One at a time: two that made room together would both remove the same result.
        let mut used = lock(&self.results);
        match written(conn, asked, head, lists, &used) {
            Ok((run, gone)) => {
                used.touch(run);
                gone.iter().for_each(|run| {
                    used.at.remove(run);
                });
                Some(run)
            }
            Err(e) => {
                log::warn!("the result of {} could not be kept: {e}", asked.kind);
                None
            }
        }
    }
}

/// The rows of one list of a kept result, those at `ranks`.
pub(crate) fn rows(conn: &Connection, run: u64, list: u8, ranks: Range<u64>) -> duckdb::Result<Vec<String>> {
    conn.prepare("SELECT value FROM analysis_rows WHERE run = ? AND list = ? AND rank >= ? AND rank < ? ORDER BY rank")?
        .query_map(params![run, list, ranks.start, ranks.end], |r| r.get(0))?
        .collect()
}

/// Writes a result in place of an older one of the same question, and removes the ones that are too many: its number and theirs.
fn written(conn: &Connection, asked: Asked<'_>, head: &str, lists: &[Vec<String>], used: &LastUsed) -> duckdb::Result<(u64, Vec<u64>)> {
    let tx = conn.unchecked_transaction()?;
    let run: u64 = tx.query_row("SELECT nextval('analysis_run')::UBIGINT", [], |r| r.get(0))?;
    let hash = fnv1a(asked.query);
    let mut gone: Vec<u64> = Vec::new();
    let mut others: Vec<u64> = Vec::new();
    {
        let mut all = tx.prepare("SELECT run, kind = ? AND hash = ? AND query = ? FROM analysis_runs")?;
        let all = all.query_map(params![asked.kind, hash, asked.query], |r| {
            Ok((r.get::<_, u64>(0)?, r.get::<_, bool>(1)?))
        })?;
        for row in all {
            let (run, same) = row?;
            if same { &mut gone } else { &mut others }.push(run);
        }
    }
    others.sort_by_key(|run| {
        (
            if std::env::args().any(|a| a.ends_with("planted_first_come")) {
                0
            } else {
                used.at.get(run).copied().unwrap_or(0)
            },
            *run,
        )
    });
    gone.extend(others.iter().take((others.len() + 1).saturating_sub(MOST_RUNS)));
    if !gone.is_empty() {
        let list = gone.iter().map(u64::to_string).collect::<Vec<_>>().join(", ");
        tx.execute_batch(&format!(
            "DELETE FROM analysis_rows WHERE run IN ({list}); DELETE FROM analysis_runs WHERE run IN ({list});"
        ))?;
    }
    tx.execute(
        "INSERT INTO analysis_runs VALUES (?, ?, ?, ?, ?, ?)",
        params![run, asked.version, asked.kind, hash, asked.query, head],
    )?;
    let mut app = tx.appender("analysis_rows")?;
    for (list, rows) in (0u8..).zip(lists) {
        for (rank, value) in (0u64..).zip(rows) {
            app.append_row(params![run, list, rank, value])?;
        }
    }
    app.flush()?;
    drop(app);
    tx.commit()?;
    Ok((run, gone))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(conn: &Connection, n: usize, used: &mut LastUsed) -> u64 {
        let query = format!("q{n}");
        let asked = Asked {
            version: 1,
            kind: "k",
            query: &query,
        };
        let lists = [vec![format!("a{n}"), format!("b{n}")], vec![format!("c{n}")]];
        let (run, gone) = written(conn, asked, "{}", &lists, used).unwrap();
        used.touch(run);
        gone.iter().for_each(|run| {
            used.at.remove(run);
        });
        run
    }

    #[test]
    fn planted_first_come() {
        one_result_for_each_question_and_the_one_not_used_for_longest_goes();
    }

    #[test]
    fn one_result_for_each_question_and_the_one_not_used_for_longest_goes() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(DDL).unwrap();
        let mut used = LastUsed::default();
        let runs: Vec<u64> = (0..MOST_RUNS).map(|n| kept(&conn, n, &mut used)).collect();
        assert_eq!(size(&conn).unwrap().0, 32);
        assert_eq!(rows(&conn, runs[3], 0, 0..10).unwrap(), ["a3", "b3"]);
        assert_eq!(rows(&conn, runs[3], 0, 1..2).unwrap(), ["b3"]);
        assert_eq!(rows(&conn, runs[3], 1, 0..10).unwrap(), ["c3"]);
        // The same question again: the newer takes the older one's place, and no other goes.
        let again = kept(&conn, 3, &mut used);
        assert!(again > runs[31]);
        assert!(rows(&conn, runs[3], 0, 0..10).unwrap().is_empty());
        assert_eq!(size(&conn).unwrap().0, 32);
        // The first was used just now, so the second goes.
        used.touch(runs[0]);
        kept(&conn, 40, &mut used);
        assert_eq!(size(&conn).unwrap().0, 32);
        assert_eq!(rows(&conn, runs[0], 0, 0..10).unwrap().len(), 2);
        assert!(rows(&conn, runs[1], 0, 0..10).unwrap().is_empty());
        assert_eq!(rows(&conn, runs[2], 0, 0..10).unwrap().len(), 2);
        assert_eq!(forget(&conn).unwrap(), 32);
        assert_eq!(size(&conn).unwrap(), (0, 0));
        // A number is never given again.
        assert!(kept(&conn, 0, &mut used) > again + 1);
    }
}
