//! The alarm tables: `alarms` (one row per alarm, the JSON document plus the columns the agent queries) and
//! `alarm_events` (the change log, bounded by age and count). Added next to the v1 tables with `IF NOT EXISTS`, so
//! older databases gain them on open and nothing existing changes.

use super::{document, json, parse, some_understood, Result, Store, StoreError};
use dyno_core::alarms::{Alarm, AlarmChange, ChangeKind};
use dyno_core::time::{Timestamp, DAY};
use rusqlite::{params, OptionalExtension};

/// The DDL for the alarm tables.
pub(super) const SCHEMA_SQL: &str = "
CREATE TABLE IF NOT EXISTS alarms (id INTEGER PRIMARY KEY, rule TEXT NOT NULL, key TEXT NOT NULL, state TEXT NOT NULL, last_seen INTEGER NOT NULL, data TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS alarms_last_seen ON alarms (last_seen);
CREATE TABLE IF NOT EXISTS alarm_events (seq INTEGER PRIMARY KEY AUTOINCREMENT, alarm_id INTEGER NOT NULL, at INTEGER NOT NULL, kind TEXT NOT NULL, data TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS alarm_events_alarm ON alarm_events (alarm_id, seq);
";

/// Most change-log rows kept.
pub const MAX_EVENT_ROWS: i64 = 20_000;
/// Change-log rows older than this are deleted.
pub const EVENT_KEEP_DAYS: i64 = 30;
/// The muted rules live in `meta` under this key (a JSON array).
pub const MUTED_KEY: &str = "alarm.mutedRules";

/// The alarms that came up in a time.
#[derive(Debug, PartialEq)]
pub struct CameUp {
    /// How many alarms.
    pub count: u32,
    /// The newest of them, newest first, each with its last coming up in that time.
    pub newest: Vec<AlarmChange>,
    /// So many more would be among the newest, and can't be read.
    pub damaged: usize,
}

/// The rows that can be read as `T`, and the number of the others. A database that fails is an error.
fn readable<T: serde::de::DeserializeOwned>(rows: impl Iterator<Item = rusqlite::Result<String>>) -> Result<(Vec<T>, usize)> {
    let (mut read, mut damaged) = (Vec::new(), 0);
    for row in rows {
        match parse(&row?) {
            Some(one) => read.push(one),
            None => damaged += 1,
        }
    }
    Ok((read, damaged))
}

impl Store {
    /// Inserts or replaces an alarm.
    pub fn put_alarm(&self, a: &Alarm) -> Result<()> {
        let state = serde_json::to_value(a.state)?;
        self.conn.execute(
            "INSERT OR REPLACE INTO alarms (id, rule, key, state, last_seen, data) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                a.id as i64,
                a.rule,
                a.key,
                state.as_str().unwrap_or(""),
                a.last_seen.millis(),
                json(a)?
            ],
        )?;
        Ok(())
    }

    /// The highest alarm id the store has ever named, in the alarms or in the change log a prune keeps (rule 53: an id the
    /// history still names is never given to a new alarm).
    pub fn highest_alarm_id(&self) -> Result<Option<u64>> {
        let max = |sql: &str| -> Result<Option<i64>> { Ok(self.conn.query_row(sql, [], |r| r.get::<_, Option<i64>>(0))?) };
        let alarms = max("SELECT MAX(id) FROM alarms")?;
        let events = max("SELECT MAX(alarm_id) FROM alarm_events")?;
        Ok(alarms.max(events).and_then(|i| u64::try_from(i).ok()))
    }

    /// Deletes an alarm.
    pub fn delete_alarm(&self, id: u64) -> Result<()> {
        self.conn.execute("DELETE FROM alarms WHERE id = ?1", [id as i64])?;
        Ok(())
    }

    /// The stored alarms that can be read, newest first, at most `limit` rows.
    #[cfg(test)]
    pub fn alarms(&self, limit: u32) -> Result<Vec<Alarm>> {
        Ok(self.alarms_and_damaged(limit)?.0)
    }

    /// The stored alarms, newest first, at most `limit` rows, and the number of those rows that can't be read.
    pub fn alarms_and_damaged(&self, limit: u32) -> Result<(Vec<Alarm>, usize)> {
        let mut st = self
            .conn
            .prepare("SELECT data FROM alarms ORDER BY last_seen DESC, id DESC LIMIT ?1")?;
        let rows = st.query_map([i64::from(limit)], |r| r.get::<_, String>(0))?;
        readable(rows)
    }

    /// Appends a change to the log.
    pub fn put_alarm_event(&self, c: &AlarmChange) -> Result<()> {
        let kind = serde_json::to_value(c.kind)?;
        self.conn.execute(
            "INSERT INTO alarm_events (alarm_id, at, kind, data) VALUES (?1, ?2, ?3, ?4)",
            params![c.alarm.id as i64, c.at.millis(), kind.as_str().unwrap_or(""), json(c)?],
        )?;
        Ok(())
    }

    /// The change log, newest first. A row that can't be read is left out and logged; when that is every row, it is an error, because
    /// "no changes" would be wrong.
    pub fn alarm_events(&self, alarm_id: Option<u64>, limit: u32) -> Result<Vec<AlarmChange>> {
        let limit = i64::from(limit.clamp(1, 500));
        let (changes, damaged) = match alarm_id {
            Some(id) => {
                let mut st = self
                    .conn
                    .prepare("SELECT data FROM alarm_events WHERE alarm_id = ?1 ORDER BY seq DESC LIMIT ?2")?;
                let rows = st.query_map(params![id as i64, limit], |r| r.get::<_, String>(0))?;
                readable(rows)?
            }
            None => {
                let mut st = self.conn.prepare("SELECT data FROM alarm_events ORDER BY seq DESC LIMIT ?1")?;
                let rows = st.query_map([limit], |r| r.get::<_, String>(0))?;
                readable(rows)?
            }
        };
        if damaged > 0 {
            log::warn!(damaged = damaged, read = changes.len(); "dyno-agent: some saved changes of alarms can't be read");
        }
        if changes.is_empty() && damaged > 0 {
            return Err(StoreError::Damaged("changes of the alarms"));
        }
        Ok(changes)
    }

    /// After this moment the change log has everything. Older rows are deleted, or will be.
    pub fn alarm_events_since(&self, now: Timestamp) -> Result<Timestamp> {
        let (rows, oldest): (i64, Option<i64>) = self
            .conn
            .query_row("SELECT COUNT(*), MIN(at) FROM alarm_events", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let kept = now.minus(EVENT_KEEP_DAYS * DAY);
        Ok(oldest.filter(|_| rows >= MAX_EVENT_ROWS).map_or(kept, |at| kept.max(Timestamp(at))))
    }

    /// The alarms that the change log has as new, or as here again, after `from` and up to `to`: all counted, the newest `limit` read.
    pub fn alarms_came_up(&self, from: Timestamp, to: Timestamp, limit: usize) -> Result<CameUp> {
        const WHICH: &str = "FROM alarm_events WHERE at > ?1 AND at <= ?2 AND kind IN (?3, ?4)";
        let kind = |k: ChangeKind| -> Result<String> { Ok(serde_json::to_value(k)?.as_str().unwrap_or("").to_owned()) };
        let (new, again) = (kind(ChangeKind::Raised)?, kind(ChangeKind::Repeated)?);
        let count = self.conn.query_row(
            &format!("SELECT COUNT(DISTINCT alarm_id) {WHICH}"),
            params![from.millis(), to.millis(), new, again],
            |r| r.get(0),
        )?;
        // With MAX, SQLite takes the other columns from the row that has it.
        let mut st = self.conn.prepare_cached(&format!(
            "SELECT data, MAX(seq) {WHICH} GROUP BY alarm_id ORDER BY MAX(seq) DESC LIMIT ?5"
        ))?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let rows = st.query_map(params![from.millis(), to.millis(), new, again, limit], |r| document(r, 0))?;
        let (newest, damaged) = some_understood("changes of alarms", rows)?;
        Ok(CameUp { count, newest, damaged })
    }

    /// Deletes change-log rows that are too old or beyond the cap.
    pub fn prune_alarm_events(&self, now: Timestamp) -> Result<()> {
        self.conn.execute(
            "DELETE FROM alarm_events WHERE at < ?1",
            [now.minus(EVENT_KEEP_DAYS * DAY).millis()],
        )?;
        self.conn.execute(
            "DELETE FROM alarm_events WHERE seq NOT IN (SELECT seq FROM alarm_events ORDER BY seq DESC LIMIT ?1)",
            [MAX_EVENT_ROWS],
        )?;
        Ok(())
    }

    /// The muted rules.
    pub fn muted_rules(&self) -> Result<Vec<String>> {
        self.meta(MUTED_KEY)?.map_or(Ok(Vec::new()), |s| Ok(serde_json::from_str(&s)?))
    }

    /// Those of the earlier Dyno, whose database is attached as `old` ([`crate::old_history`]).
    pub(crate) fn earlier_muted_rules(&self) -> Result<Vec<String>> {
        let rules: Option<String> = self
            .conn
            .query_row("SELECT value FROM old.meta WHERE key = ?1", [MUTED_KEY], |row| row.get(0))
            .optional()?;
        Ok(rules.and_then(|s| parse::<Vec<String>>(&s)).unwrap_or_default())
    }

    /// Stores the muted rules.
    pub fn set_muted_rules(&self, rules: &[String]) -> Result<()> {
        self.set_meta(MUTED_KEY, &json(&rules)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::alarms::{AlarmEngine, AlarmEvent, ChangeKind};
    use dyno_core::health::Severity;

    fn raise(key: &str, at: i64) -> AlarmEvent {
        AlarmEvent::Raise {
            rule: "r".into(),
            key: key.into(),
            severity: Severity::Warning,
            title: "t".into(),
            detail: String::new(),
            value: Some(1.0),
            metric: None,
            ttl_ms: None,
            at: Timestamp(at),
        }
    }

    #[test]
    fn alarms_events_and_muted_rules_round_trip() {
        let s = Store::memory().unwrap();
        let mut e = AlarmEngine::new(dyno_core::alarms::AlarmConfig::default(), dyno_core::time::FixedZone::shared(0));
        for c in e.apply(raise("r:a", 1_000)).into_iter().chain(e.apply(raise("r:b", 2_000))) {
            s.put_alarm(&c.alarm).unwrap();
            s.put_alarm_event(&c).unwrap();
        }
        let stored = s.alarms(10).unwrap();
        assert_eq!(stored.iter().map(|a| a.key.as_str()).collect::<Vec<_>>(), ["r:b", "r:a"]);
        assert_eq!(s.alarms(1).unwrap().len(), 1);
        let ev = s.alarm_events(None, 10).unwrap();
        assert_eq!((ev.len(), ev[0].kind), (2, ChangeKind::Raised));
        assert_eq!(s.alarm_events(Some(1), 10).unwrap().len(), 1);
        s.delete_alarm(1).unwrap();
        assert_eq!(s.alarms(10).unwrap().len(), 1);
        assert!(s.muted_rules().unwrap().is_empty());
        s.set_muted_rules(&["x".into()]).unwrap();
        assert_eq!(s.muted_rules().unwrap(), vec!["x".to_string()]);
        // Junk is not fatal, and it is told.
        s.conn
            .execute(
                "INSERT INTO alarms (id, rule, key, state, last_seen, data) VALUES (99, 'r', 'k', 'active', 9, 'not json')",
                [],
            )
            .unwrap();
        let (read, damaged) = s.alarms_and_damaged(10).unwrap();
        assert_eq!((read.len(), damaged), (1, 1));
        s.set_meta(MUTED_KEY, "junk").unwrap();
        assert!(s.muted_rules().is_err(), "not known is not none");
        s.conn
            .execute("UPDATE alarm_events SET data = 'junk' WHERE alarm_id = 1", [])
            .unwrap();
        assert!(s.alarm_events(Some(1), 10).is_err(), "not known is not \"no changes\"");
        assert!(s.alarm_events(Some(7), 10).unwrap().is_empty());
    }

    #[test]
    fn the_alarms_of_a_time_are_counted_once_each_and_the_newest_read() {
        let s = Store::memory().unwrap();
        let mut e = AlarmEngine::new(dyno_core::alarms::AlarmConfig::default(), dyno_core::time::FixedZone::shared(0));
        let mut happens = |event| {
            for c in e.apply(event) {
                s.put_alarm_event(&c).unwrap();
            }
        };
        let over = |key: &str, at| AlarmEvent::Return {
            key: key.into(),
            at: Timestamp(at),
        };
        happens(raise("r:before", 5));
        happens(raise("r:a", 6));
        happens(over("r:a", 7));
        happens(raise("r:a", 8));
        happens(raise("r:b", 10));
        happens(raise("r:after", 11));
        let came = |from, to, limit| s.alarms_came_up(Timestamp(from), Timestamp(to), limit).unwrap();
        let keys = |found: &CameUp| {
            found
                .newest
                .iter()
                .map(|c| (c.alarm.key.clone(), c.at.millis()))
                .collect::<Vec<_>>()
        };
        let week = came(5, 10, 9);
        assert_eq!((week.count, week.damaged), (2, 0));
        assert_eq!(keys(&week), [("r:b".into(), 10), ("r:a".into(), 8)]);
        assert_eq!((came(5, 10, 1).count, keys(&came(5, 10, 1))), (2, vec![("r:b".into(), 10)]));
        assert_eq!(came(6, 7, 9).count, 0, "one that only ended did not come up");
        assert_eq!(came(20, 30, 9).count, 0);
        s.exec_for_test("UPDATE alarm_events SET data = 'junk' WHERE at = 10");
        let part = came(5, 10, 9);
        assert_eq!((part.count, part.damaged, keys(&part)), (2, 1, vec![("r:a".into(), 8)]));
    }

    /// Beyond its age or its number of rows a change is gone, so the time before is not known and is not "no alarm".
    #[test]
    fn the_log_says_from_when_on_it_has_everything() {
        let s = Store::memory().unwrap();
        let now = Timestamp(100 * DAY);
        assert_eq!(s.alarm_events_since(now).unwrap(), Timestamp(70 * DAY));
        let fill = |rows: i64| {
            s.exec_for_test(&format!(
                "DELETE FROM alarm_events;
                 WITH RECURSIVE n(i) AS (SELECT 0 UNION ALL SELECT i + 1 FROM n WHERE i + 1 < {rows})
                 INSERT INTO alarm_events (alarm_id, at, kind, data) SELECT 1, {} + i, 'raised', '' FROM n",
                95 * DAY
            ));
            s.alarm_events_since(now).unwrap()
        };
        assert_eq!(fill(MAX_EVENT_ROWS - 1), Timestamp(70 * DAY));
        assert_eq!(fill(MAX_EVENT_ROWS), Timestamp(95 * DAY));
    }

    #[test]
    fn the_event_log_is_bounded() {
        let s = Store::memory().unwrap();
        let mut e = AlarmEngine::new(dyno_core::alarms::AlarmConfig::default(), dyno_core::time::FixedZone::shared(0));
        let c = e.apply(raise("r:a", 1_000)).remove(0);
        s.put_alarm_event(&c).unwrap();
        let mut late = c.clone();
        late.at = Timestamp(100 * DAY);
        s.put_alarm_event(&late).unwrap();
        s.prune_alarm_events(Timestamp(100 * DAY)).unwrap();
        assert_eq!(s.alarm_events(None, 10).unwrap().len(), 1, "the 99-day-old row is gone");
        for _ in 0..5 {
            s.put_alarm_event(&late).unwrap();
        }
        s.conn.execute("DELETE FROM alarm_events WHERE seq < 0", []).unwrap();
        s.prune_alarm_events(Timestamp(100 * DAY)).unwrap();
        assert_eq!(s.alarm_events(None, 500).unwrap().len(), 6);
    }
}
