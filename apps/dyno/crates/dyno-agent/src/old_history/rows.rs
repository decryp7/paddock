//! The rows that come along: a list of what is taken, never "all but".

use super::why;
use dyno_core::old_history::{NotTaken, TableRows};
use dyno_core::time::Timestamp;
use rusqlite::{params, Connection, OptionalExtension};

/// A table whose rows are copied as they are.
struct Table {
    name: &'static str,
    columns: &'static str,
    /// The column with a row's time.
    time: &'static str,
}

const fn table(name: &'static str, columns: &'static str, time: &'static str) -> Table {
    Table { name, columns, time }
}

/// Measurements first, then what Dyno noted by itself. The alarms and the recordings carry numbers and are copied apart.
const TABLES: [Table; 17] = [
    table("points", "tier, at, data", "at"),
    table("core_points", "tier, at, data", "at"),
    table("app_minutes", "at, app, cpu, memory", "at"),
    table("disk_free", "disk, at, total, free", "at"),
    table("events", "at, kind, label", "at"),
    table("boots", "at, boot_secs, ready_secs", "at"),
    table("scores", "at, score", "at"),
    table("power_events", "at, kind", "at"),
    table("hardware_readings", "kind, device, at, data", "at"),
    table("throttle_episodes", "start, data", "start"),
    table("changes", "at, kind, title, detail", "at"),
    table("activity", "id, at, entry", "at"),
    table("alerts", "id, at, data", "at"),
    table("snapshots", "id, at, info, data", "at"),
    table("issues", "id, at, kind, data", "at"),
    table("baseline", "key, last_seen, data", "last_seen"),
    table("baseline_startup", "id, at", "at"),
];
const ALARMS: &str = "alarms";
const ALARM_EVENTS: &str = "alarm_events";
const RECORDINGS: &str = "recorder_snapshots";
/// Known and never taken: `meta` holds marks, of which [`marks`] takes some, and the others name computers and times to act on.
const STAYS: [&str; 3] = ["meta", "wol_devices", "wake_schedules"];

/// What was copied.
pub struct Copied {
    pub until: Option<Timestamp>,
    pub rows: Vec<TableRows>,
    pub missing: Vec<String>,
    pub unknown: Vec<String>,
}

/// Copies from the attached database `old`, inside the caller's transaction.
pub fn copy(conn: &Connection) -> Result<Copied, NotTaken> {
    let there = tables(conn).map_err(why)?;
    form(conn, &there)?;
    // This Dyno has measured already when an earlier start could not copy. From then on its own rows count.
    let own_start: Option<i64> = conn
        .query_row("SELECT MIN(at) FROM main.points", [], |row| row.get(0))
        .map_err(why)?;
    let before = own_start.unwrap_or(i64::MAX);
    let until: Option<i64> = match there.iter().any(|name| name == "points") {
        true => conn
            .query_row("SELECT MAX(at) FROM old.points WHERE at < ?1", [before], |row| row.get(0))
            .map_err(why)?,
        false => None,
    };
    let mut copied = Copied {
        until: until.map(Timestamp),
        rows: Vec::new(),
        missing: Vec::new(),
        unknown: Vec::new(),
    };
    let plain = TABLES.iter().map(|table| (table.name, copy_plain(table)));
    let numbered = [
        (ALARMS, ALARMS_SQL.to_string()),
        (ALARM_EVENTS, ALARM_EVENTS_SQL.to_string()),
        (RECORDINGS, RECORDINGS_SQL.to_string()),
    ];
    let own_alarms = highest_own_alarm(conn).map_err(why)?;
    for (name, sql) in plain.chain(numbered) {
        if !there.iter().any(|found| found == name) {
            copied.missing.push(name.into());
            continue;
        }
        match name {
            ALARM_EVENTS => number_behind(conn, name, "seq").map_err(why)?,
            RECORDINGS => number_behind(conn, name, "id").map_err(why)?,
            _ => {}
        }
        let mut copy = conn.prepare(&sql).map_err(why)?;
        let rows = match name {
            // An event is kept longer than its alarm, so both are told apart by the alarms that are there.
            ALARM_EVENTS if !there.iter().any(|found| found == ALARMS) => {
                return Err(NotTaken::OtherForm("it has events of alarms and no alarms".into()))
            }
            ALARMS | ALARM_EVENTS => copy.execute(params![before, own_alarms]),
            _ => copy.execute([before]),
        };
        copied.rows.push(TableRows {
            table: name.into(),
            rows: rows.map_err(why)? as u64,
        });
    }
    marks(conn, own_start.is_none()).map_err(why)?;
    let known =
        |name: &str| STAYS.contains(&name) || TABLES.iter().any(|t| t.name == name) || [ALARMS, ALARM_EVENTS, RECORDINGS].contains(&name);
    copied.unknown = there.into_iter().filter(|name| !known(name)).collect();
    Ok(copied)
}

fn tables(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    conn.prepare("SELECT name FROM old.sqlite_schema WHERE type = 'table' AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' ORDER BY name")?
        .query_map([], |row| row.get(0))?
        .collect()
}

/// Refuses a database that no Dyno of this form wrote.
fn form(conn: &Connection, there: &[String]) -> Result<(), NotTaken> {
    if !there.iter().any(|name| name == "meta") {
        return Err(NotTaken::OtherForm("the number of its form is missing".into()));
    }
    let form: Option<String> = conn
        .query_row("SELECT value FROM old.meta WHERE key = 'schema'", [], |row| row.get(0))
        .optional()
        .map_err(why)?;
    match form.as_deref().map(str::parse::<i64>) {
        Some(Ok(form)) if form > crate::store::SCHEMA => Err(NotTaken::Newer(form)),
        Some(Ok(_)) => Ok(()),
        Some(Err(_)) => Err(NotTaken::OtherForm("the number of its form can't be read".into())),
        None => Err(NotTaken::OtherForm("the number of its form is missing".into())),
    }
}

fn copy_plain(table: &Table) -> String {
    let Table { name, columns, time } = table;
    format!("INSERT OR IGNORE INTO main.{name} ({columns}) SELECT {columns} FROM old.{name} WHERE {time} < ?1")
}

/// What is added to the number of an earlier alarm: 0 while this Dyno has none. The number stands in the row and in its text.
fn highest_own_alarm(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT MAX((SELECT COALESCE(MAX(id), 0) FROM main.alarms), (SELECT COALESCE(MAX(alarm_id), 0) FROM main.alarm_events))",
        [],
        |row| row.get(0),
    )
}

/// One alarm is open for one key, so an alarm that this Dyno has raised itself stays the only one.
const ALARMS_SQL: &str = "INSERT INTO main.alarms (id, rule, key, state, last_seen, data)
    SELECT id + ?2, rule, key, state, last_seen, CASE WHEN json_valid(data) THEN json_set(data, '$.id', id + ?2) ELSE data END
    FROM old.alarms WHERE last_seen < ?1 AND key NOT IN (SELECT key FROM main.alarms)";

/// Events of an alarm that was left out stay too.
const ALARM_EVENTS_SQL: &str = "INSERT INTO main.alarm_events (seq, alarm_id, at, kind, data)
    SELECT e.seq, e.alarm_id + ?2, e.at, e.kind,
        CASE WHEN json_valid(e.data) THEN json_set(e.data, '$.alarm.id', e.alarm_id + ?2) ELSE e.data END
    FROM old.alarm_events e WHERE e.at < ?1
        AND (NOT EXISTS (SELECT 1 FROM old.alarms a WHERE a.id = e.alarm_id) OR EXISTS (SELECT 1 FROM main.alarms a WHERE a.id = e.alarm_id + ?2))";

const RECORDINGS_SQL: &str = "INSERT INTO main.recorder_snapshots (id, at, reason, bytes, data)
    SELECT id, at, reason, bytes, data FROM old.recorder_snapshots WHERE at < ?1";

/// Numbers this Dyno's own rows behind the earlier ones: when there are too many, the lowest numbers go.
fn number_behind(conn: &Connection, table: &str, number: &str) -> rusqlite::Result<()> {
    // Through negative numbers, so that no two rows have the same one meanwhile.
    conn.execute_batch(&format!(
        "UPDATE main.{table} SET {number} = -{number} - (SELECT COALESCE(MAX({number}), 0) FROM old.{table});
         UPDATE main.{table} SET {number} = -{number} WHERE {number} < 0;"
    ))
}

/// Since when Dyno learns, and how far the measurements were summed up.
fn marks(conn: &Connection, first: bool) -> rusqlite::Result<()> {
    let mut since = conn.prepare(
        "INSERT INTO main.meta (key, value) SELECT key, value FROM old.meta WHERE key = ?1 AND CAST(value AS INTEGER) > 0
            ON CONFLICT (key) DO UPDATE SET value = excluded.value WHERE CAST(excluded.value AS INTEGER) < CAST(meta.value AS INTEGER)",
    )?;
    for key in [
        crate::store::FIRST_SEEN_KEY,
        crate::store::UNUSUAL_SINCE_KEY,
        crate::extras::KEY_SINCE,
    ] {
        since.execute([key])?;
    }
    // Later this Dyno sums up its own measurements, and its marks count.
    if first {
        let mut summed = conn.prepare("INSERT OR IGNORE INTO main.meta (key, value) SELECT key, value FROM old.meta WHERE key = ?1")?;
        for key in crate::rollup::marks() {
            summed.execute([key])?;
        }
    }
    Ok(())
}
