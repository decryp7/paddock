//! The history database (SQLite, ADR 0008): points per tier, per-app minutes, disk free space, timeline events,
//! the activity log, alerts, snapshots, boots and health scores (crashes come from the `issues` table).
//!
//! Tables added after v1 (all `IF NOT EXISTS`, so the schema number stays 1): `alarms` and `alarm_events`
//! (`store/alarms.rs`), `recorder_snapshots` (`store/recorder.rs`), `hardware_readings` and `throttle_episodes`
//! (`store/hardware.rs`: SSD wear and battery capacity over time, finished throttling episodes). Baselines are learned from
//! the history tiers on demand and not stored.
//! (`store/alarms.rs`), `recorder_snapshots` (`store/recorder.rs`), `issues`, `baseline` and `baseline_startup`
//! (`store/issues.rs`). Names reserved for later work, not created yet: `baselines`
//! (per-metric time-of-week learned statistics), `ssd_wear` and `battery_trend` (slow health trends).
//!
//! The database is a cache of the past, never the only copy of anything the user made: a damaged file is moved
//! aside and a fresh one created. Values are JSON text (small, debuggable, versioned by serde defaults).

use dyno_core::activity::ActivityEntry;
use dyno_core::alerts::Alert;
use dyno_core::forecast::DiskTrendPoint;
use dyno_core::history::{AppMinute, CoreBucket, HistoryPoint, Retention, Tier};
use dyno_core::protocol::{BootRecord, TimelineEvent, TimelineEventKind};
use dyno_core::snapshot::{Snapshot, SnapshotInfo};
use dyno_core::time::{Timestamp, DAY};
use rusqlite::{params, Connection, OptionalExtension};
use serde::de::DeserializeOwned;
use serde::Serialize;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

mod alarms;
mod extras;
mod hardware;
mod issues;
mod recorder;
mod wake_schedules;
mod wol;

pub use alarms::EVENT_KEEP_DAYS;
pub use hardware::kind as hardware_kind;
pub use hardware::FIRST_SEEN_KEY;
pub(crate) use issues::SINCE_KEY as UNUSUAL_SINCE_KEY;

/// The schema version.
pub const SCHEMA: i64 = 1;

/// A database error.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    /// SQLite failed.
    #[error("history database: {0}")]
    Sql(#[from] rusqlite::Error),
    /// A value didn't (de)serialise.
    #[error("history database value: {0}")]
    Json(#[from] serde_json::Error),
    /// Rows are there, and none of them can be read.
    #[error("history database: the {0} are there, but they can't be read")]
    Damaged(&'static str),
}

/// The store's result type.
pub type Result<T> = std::result::Result<T, StoreError>;

/// The open database.
pub struct Store {
    conn: Connection,
    /// A [`Batch`] is open (its transaction is this store's).
    batch_open: std::sync::atomic::AtomicBool,
}

/// One transaction over a batch of writes ([`Store::batch`]). [`Batch::commit`] commits it and says whether that worked; a
/// batch dropped without it commits too (the statements that succeeded are kept, as they were when each committed alone), except
/// when the thread is panicking, which rolls it back. A failed commit is rolled back and logged as such. Inside an open batch it
/// is a no-op that joins the open one.
#[must_use = "a batch is committed by commit(), which says whether its writes were stored"]
pub struct Batch<'a> {
    tx: Option<rusqlite::Transaction<'a>>,
    store: &'a Store,
}

impl Batch<'_> {
    /// Commits the batch (a joined batch is committed with the one it joined: `Ok` here). On an error nothing of the batch is
    /// stored.
    pub fn commit(mut self) -> Result<()> {
        match self.tx.take() {
            Some(tx) => Self::finish(self.store, tx),
            None => Ok(()),
        }
    }

    fn finish(store: &Store, tx: rusqlite::Transaction<'_>) -> Result<()> {
        store.batch_open.store(false, std::sync::atomic::Ordering::SeqCst);
        let conn = &store.conn;
        // A refused COMMIT leaves the transaction for rusqlite's guard, which rolls it back as it is dropped here.
        tx.commit().map_err(|e| {
            if conn.is_autocommit() {
                log::error!("dyno-agent: a batch of history writes was not committed and was rolled back: {e}");
            } else {
                log::error!("dyno-agent: a batch of history writes was not committed and is still open: {e}");
            }
            StoreError::from(e)
        })
    }
}

impl Drop for Batch<'_> {
    fn drop(&mut self) {
        let Some(tx) = self.tx.take() else {
            return;
        };
        if std::thread::panicking() {
            // rusqlite's guard rolls the transaction back as it is dropped: half a tick is never stored.
            self.store.batch_open.store(false, std::sync::atomic::Ordering::SeqCst);
            drop(tx);
            log::error!("dyno-agent: a batch of history writes was rolled back: the thread panicked");
        } else {
            let _ = Self::finish(self.store, tx);
        }
    }
}

/// A savepoint of [`Store::atomic`]: released when its work succeeded, rolled back to (and released) otherwise, also when the
/// thread panics.
struct Savepoint<'a> {
    conn: &'a Connection,
    done: bool,
}

impl Savepoint<'_> {
    fn undo(&mut self) {
        self.done = true;
        if let Err(e) = self.conn.execute_batch("ROLLBACK TO dyno_whole; RELEASE dyno_whole") {
            log::error!("dyno-agent: a failed write could not be rolled back: {e}");
        }
    }
}

impl Drop for Savepoint<'_> {
    fn drop(&mut self) {
        if !self.done {
            self.undo();
        }
    }
}

const SCHEMA_SQL: &str = "
PRAGMA journal_mode = WAL;
PRAGMA synchronous = NORMAL;
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS points (tier INTEGER NOT NULL, at INTEGER NOT NULL, data TEXT NOT NULL, PRIMARY KEY (tier, at)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS core_points (tier INTEGER NOT NULL, at INTEGER NOT NULL, data TEXT NOT NULL, PRIMARY KEY (tier, at)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS app_minutes (at INTEGER NOT NULL, app TEXT NOT NULL, cpu REAL NOT NULL, memory INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS app_minutes_at ON app_minutes (at);
CREATE TABLE IF NOT EXISTS disk_free (disk TEXT NOT NULL, at INTEGER NOT NULL, total INTEGER NOT NULL, free INTEGER NOT NULL, PRIMARY KEY (disk, at)) WITHOUT ROWID;
CREATE TABLE IF NOT EXISTS events (at INTEGER NOT NULL, kind TEXT NOT NULL, label TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS events_at ON events (at);
CREATE TABLE IF NOT EXISTS activity (id TEXT PRIMARY KEY, at INTEGER NOT NULL, entry TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS activity_at ON activity (at);
CREATE TABLE IF NOT EXISTS alerts (id TEXT PRIMARY KEY, at INTEGER NOT NULL, data TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS snapshots (id TEXT PRIMARY KEY, at INTEGER NOT NULL, info TEXT NOT NULL, data TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS boots (at INTEGER PRIMARY KEY, boot_secs REAL, ready_secs REAL);
CREATE TABLE IF NOT EXISTS scores (at INTEGER PRIMARY KEY, score INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS power_events (at INTEGER NOT NULL, kind TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS power_events_at ON power_events (at);
";

fn tier_id(t: Tier) -> i64 {
    match t {
        Tier::Raw => 0,
        Tier::Minute => 1,
        Tier::QuarterHour => 2,
        Tier::Hour => 3,
    }
}

fn kind_text(k: TimelineEventKind) -> &'static str {
    match k {
        TimelineEventKind::Alert => "alert",
        TimelineEventKind::Boot => "boot",
        TimelineEventKind::Network => "network",
    }
}

fn kind_from(s: &str) -> Option<TimelineEventKind> {
    Some(match s {
        "alert" => TimelineEventKind::Alert,
        "boot" => TimelineEventKind::Boot,
        "network" => TimelineEventKind::Network,
        _ => return None,
    })
}

fn json<T: Serialize>(v: &T) -> Result<String> {
    Ok(serde_json::to_string(v)?)
}

/// Why something is missing that Dyno keeps itself.
pub const UNREAD: &str = "Dyno's own store could not be read.";

fn parse<T: DeserializeOwned>(s: &str) -> Option<T> {
    serde_json::from_str(s).ok()
}

/// The document in this column. `None`: this Dyno can't understand it.
fn document<T: DeserializeOwned>(row: &rusqlite::Row<'_>, column: usize) -> rusqlite::Result<Option<T>> {
    Ok(parse(&row.get::<_, String>(column)?))
}

/// What the rows say. When this Dyno can't understand any of them, that is an error, because "nothing" would be wrong.
fn understood<T>(what: &'static str, rows: impl Iterator<Item = rusqlite::Result<Option<T>>>) -> Result<Vec<T>> {
    match some_understood(what, rows)? {
        (read, damaged) if read.is_empty() && damaged > 0 => Err(StoreError::Damaged(what)),
        (read, _) => Ok(read),
    }
}

/// The rows that this Dyno understands and the number of the others, which the log names once for each `what`. A database that fails, also half
/// way, is an error and no shorter list.
fn some_understood<T>(what: &'static str, rows: impl Iterator<Item = rusqlite::Result<Option<T>>>) -> Result<(Vec<T>, usize)> {
    static SAID: Mutex<BTreeSet<&str>> = Mutex::new(BTreeSet::new());
    let (mut read, mut damaged) = (Vec::new(), 0_usize);
    for row in rows {
        match row? {
            Some(one) => read.push(one),
            None => damaged += 1,
        }
    }
    if damaged > 0 && SAID.lock().unwrap_or_else(PoisonError::into_inner).insert(what) {
        log::warn!(damaged = damaged, read = read.len(); "dyno-agent: some of the saved {what} can't be understood; they are left out");
    }
    Ok((read, damaged))
}

/// Whether `e` says another connection holds the database (not that the file is damaged).
fn is_busy(e: &StoreError) -> bool {
    matches!(
        e,
        StoreError::Sql(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error {
                code: rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked,
                ..
            },
            _
        ))
    )
}

impl Store {
    /// Opens (or creates) the database at `path`. A file that isn't a usable database is renamed to
    /// `<name>.damaged-<at>` and a fresh one created; the returned note says so.
    ///
    /// A database another process is writing (busy or locked) is not damaged: that is an error, and the file stays.
    pub fn open(path: &Path, now: Timestamp) -> Result<(Store, Option<String>)> {
        match Self::try_open(path) {
            Ok(s) => Ok((s, None)),
            Err(e) if is_busy(&e) => Err(e),
            Err(e) => {
                let aside: PathBuf = path.with_extension(format!("damaged-{}", now.millis()));
                let _ = std::fs::rename(path, &aside);
                for ext in ["db-wal", "db-shm"] {
                    let _ = std::fs::remove_file(path.with_extension(ext));
                }
                let s = Self::try_open(path)?;
                Ok((s, Some(format!("The history database was damaged ({e}); Dyno started a new one."))))
            }
        }
    }

    /// The connection, for the one copy of an earlier Dyno's history ([`crate::old_history`]).
    pub(crate) fn connection(&self) -> &Connection {
        &self.conn
    }

    /// An in-memory database (tests, and the fallback when the data folder is not writable).
    pub fn memory() -> Result<Store> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(SCHEMA_SQL)?;
        conn.execute_batch(alarms::SCHEMA_SQL)?;
        conn.execute_batch(hardware::SCHEMA_SQL)?;
        conn.execute_batch(recorder::SCHEMA_SQL)?;
        conn.execute_batch(issues::SCHEMA_SQL)?;
        conn.execute_batch(extras::SCHEMA_SQL)?;
        conn.execute_batch(wol::SCHEMA_SQL)?;
        conn.execute_batch(wake_schedules::SCHEMA_SQL)?;
        Ok(Store {
            conn,
            batch_open: std::sync::atomic::AtomicBool::new(false),
        })
    }

    fn try_open(path: &Path) -> Result<Store> {
        let conn = Connection::open(path)?;
        conn.execute_batch(SCHEMA_SQL)?;
        conn.execute_batch(alarms::SCHEMA_SQL)?;
        conn.execute_batch(hardware::SCHEMA_SQL)?;
        conn.execute_batch(recorder::SCHEMA_SQL)?;
        conn.execute_batch(issues::SCHEMA_SQL)?;
        conn.execute_batch(extras::SCHEMA_SQL)?;
        conn.execute_batch(wol::SCHEMA_SQL)?;
        conn.execute_batch(wake_schedules::SCHEMA_SQL)?;
        let version: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key = 'schema'", [], |r| r.get(0))
            .optional()?;
        match version.and_then(|v| v.parse::<i64>().ok()) {
            None => {
                conn.execute(
                    "INSERT OR REPLACE INTO meta (key, value) VALUES ('schema', ?1)",
                    [SCHEMA.to_string()],
                )?;
            }
            Some(v) if v > SCHEMA => {
                return Err(StoreError::Sql(rusqlite::Error::InvalidParameterName(format!(
                    "written by a newer Dyno (schema {v})"
                ))))
            }
            Some(_) => {}
        }
        Ok(Store {
            conn,
            batch_open: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// Opens one transaction for the writes that follow until the returned guard is dropped (rule 85; ADR 0108 DY-7): a
    /// sampler tick, an alarm batch or a prune is one commit, not one per statement. Inside an open batch it joins that one;
    /// when the transaction cannot be opened, the writes commit one by one as before.
    pub fn batch(&self) -> Batch<'_> {
        let tx = if self.conn.is_autocommit() {
            match self.conn.unchecked_transaction() {
                Ok(tx) => Some(tx),
                Err(e) => {
                    log::warn!("dyno-agent: no transaction for a batch of history writes ({e}); they commit one by one");
                    None
                }
            }
        } else {
            None
        };
        if tx.is_some() {
            self.batch_open.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        Batch { tx, store: self }
    }

    /// Runs `f` as one whole, inside a batch or alone: a SAVEPOINT, released when `f` succeeds and rolled back to when it fails
    /// (or panics). A writer is all or none for itself; a failure stays inside its savepoint and the batch's other writers
    /// commit (rule 85; Dyno ADR 0008, "Store writers"): only a failed commit fails a batch.
    pub fn atomic<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        self.conn.execute_batch("SAVEPOINT dyno_whole")?;
        let mut point = Savepoint {
            conn: &self.conn,
            done: false,
        };
        match f() {
            Ok(v) => {
                point.done = true;
                if let Err(e) = self.conn.execute_batch("RELEASE dyno_whole") {
                    point.undo();
                    return Err(e.into());
                }
                Ok(v)
            }
            Err(e) => {
                point.undo();
                Err(e)
            }
        }
    }

    /// Whether a batch is open on this store (a writer inside it joins it: no undo of its own is needed, the batch's is).
    pub fn in_batch(&self) -> bool {
        self.batch_open.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// Stores a point.
    pub fn put_point(&self, tier: Tier, p: &HistoryPoint) -> Result<()> {
        self.conn
            .prepare_cached("INSERT OR REPLACE INTO points (tier, at, data) VALUES (?1, ?2, ?3)")?
            .execute(params![tier_id(tier), p.at.millis(), json(p)?])?;
        Ok(())
    }

    /// Points of a tier in `[from, to)`, oldest first.
    pub fn points(&self, tier: Tier, from: Timestamp, to: Timestamp) -> Result<Vec<HistoryPoint>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT data FROM points WHERE tier = ?1 AND at >= ?2 AND at < ?3 ORDER BY at")?;
        let rows = st.query_map(params![tier_id(tier), from.millis(), to.millis()], |r| document(r, 0))?;
        understood("measurements", rows)
    }

    /// Stores a per-core bucket of a tier.
    pub fn put_core_point(&self, tier: Tier, p: &CoreBucket) -> Result<()> {
        self.conn
            .prepare_cached("INSERT OR REPLACE INTO core_points (tier, at, data) VALUES (?1, ?2, ?3)")?
            .execute(params![tier_id(tier), p.at.millis(), json(&p.cores)?])?;
        Ok(())
    }

    /// Per-core buckets of a tier in `[from, to)`, oldest first.
    pub fn core_points(&self, tier: Tier, from: Timestamp, to: Timestamp) -> Result<Vec<CoreBucket>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT at, data FROM core_points WHERE tier = ?1 AND at >= ?2 AND at < ?3 ORDER BY at")?;
        let rows = st.query_map(params![tier_id(tier), from.millis(), to.millis()], |r| {
            let at = Timestamp(r.get(0)?);
            Ok(document(r, 1)?.map(|cores| CoreBucket { at, cores }))
        })?;
        understood("measurements of the cores", rows)
    }

    /// Stores one minute's top apps.
    pub fn put_app_minutes(&self, rows: &[AppMinute]) -> Result<()> {
        // All rows or none, as when this was its own transaction.
        self.atomic(|| {
            let mut st = self
                .conn
                .prepare_cached("INSERT INTO app_minutes (at, app, cpu, memory) VALUES (?1, ?2, ?3, ?4)")?;
            for r in rows {
                st.execute(params![r.at.millis(), r.app, f64::from(r.cpu), r.memory as i64])?;
            }
            Ok(())
        })
    }

    /// Per-app minutes in `[from, to)`.
    pub fn app_minutes(&self, from: Timestamp, to: Timestamp) -> Result<Vec<AppMinute>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT at, app, cpu, memory FROM app_minutes WHERE at >= ?1 AND at < ?2 ORDER BY at")?;
        let rows = st.query_map(params![from.millis(), to.millis()], |r| {
            Ok(AppMinute {
                at: Timestamp(r.get(0)?),
                app: r.get(1)?,
                cpu: r.get::<_, f64>(2)? as f32,
                memory: r.get::<_, i64>(3)?.max(0) as u64,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The minute rows of these apps only (at most 32 names), for learning per-app baselines.
    pub fn app_minutes_named(&self, apps: &[String], from: Timestamp, to: Timestamp) -> Result<Vec<AppMinute>> {
        let apps = &apps[..apps.len().min(32)];
        if apps.is_empty() {
            return Ok(Vec::new());
        }
        let marks = vec!["?"; apps.len()].join(",");
        let mut st = self.conn.prepare(&format!(
            "SELECT at, app, cpu, memory FROM app_minutes WHERE at >= ? AND at < ? AND app IN ({marks}) ORDER BY at"
        ))?;
        let mut args: Vec<rusqlite::types::Value> = vec![from.millis().into(), to.millis().into()];
        args.extend(apps.iter().map(|a| rusqlite::types::Value::from(a.clone())));
        let rows = st.query_map(rusqlite::params_from_iter(args), |r| {
            Ok(AppMinute {
                at: Timestamp(r.get(0)?),
                app: r.get(1)?,
                cpu: r.get::<_, f64>(2)? as f32,
                memory: r.get::<_, i64>(3)?.max(0) as u64,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Stores a disk's free space.
    pub fn put_disk_free(&self, disk: &str, at: Timestamp, total: u64, free: u64) -> Result<()> {
        self.conn
            .prepare_cached("INSERT OR REPLACE INTO disk_free (disk, at, total, free) VALUES (?1, ?2, ?3, ?4)")?
            .execute(params![disk, at.millis(), total as i64, free as i64])?;
        Ok(())
    }

    /// Free-space readings per disk in `[from, to)`: (disk, total, points).
    pub fn disk_free(&self, from: Timestamp, to: Timestamp) -> Result<Vec<(String, u64, Vec<DiskTrendPoint>)>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT disk, at, total, free FROM disk_free WHERE at >= ?1 AND at < ?2 ORDER BY disk, at")?;
        let rows = st.query_map(params![from.millis(), to.millis()], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
            ))
        })?;
        let mut out: Vec<(String, u64, Vec<DiskTrendPoint>)> = Vec::new();
        for row in rows {
            let (disk, at, total, free) = row?;
            let p = DiskTrendPoint {
                at: Timestamp(at),
                free: free.max(0) as u64,
            };
            match out.last_mut() {
                Some((d, t, pts)) if *d == disk => {
                    *t = total.max(0) as u64;
                    pts.push(p);
                }
                _ => out.push((disk, total.max(0) as u64, vec![p])),
            }
        }
        Ok(out)
    }

    /// Stores a timeline event.
    pub fn put_event(&self, e: &TimelineEvent) -> Result<()> {
        self.conn.execute(
            "INSERT INTO events (at, kind, label) VALUES (?1, ?2, ?3)",
            params![e.at.millis(), kind_text(e.kind), e.label],
        )?;
        Ok(())
    }

    /// Timeline events in `[from, to)` (at most 2 000, the latest).
    pub fn events(&self, from: Timestamp, to: Timestamp) -> Result<Vec<TimelineEvent>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT at, kind, label FROM events WHERE at >= ?1 AND at < ?2 ORDER BY at DESC LIMIT 2000")?;
        let rows = st.query_map(params![from.millis(), to.millis()], |r| {
            let (at, label) = (Timestamp(r.get(0)?), r.get(2)?);
            Ok(kind_from(&r.get::<_, String>(1)?).map(|kind| TimelineEvent { at, kind, label }))
        })?;
        let mut out = understood("events", rows)?;
        out.reverse();
        Ok(out)
    }

    /// Stores an activity entry.
    pub fn put_activity(&self, e: &ActivityEntry) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO activity (id, at, entry) VALUES (?1, ?2, ?3)",
            params![e.id, e.at.millis(), json(e)?],
        )?;
        Ok(())
    }

    /// The latest entries, newest first.
    pub fn activity(&self, limit: u32) -> Result<Vec<ActivityEntry>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT entry FROM activity ORDER BY at DESC, rowid DESC LIMIT ?1")?;
        let rows = st.query_map([i64::from(limit.min(1_000))], |r| document(r, 0))?;
        understood("activity", rows)
    }

    /// Notes a power event (the energy report reads them back).
    pub fn put_power_event(&self, e: &dyno_core::power::energy::PowerLogEntry) -> Result<()> {
        let kind = serde_json::to_value(e.kind)
            .ok()
            .and_then(|v| v.as_str().map(String::from))
            .unwrap_or_default();
        self.conn
            .execute("INSERT INTO power_events (at, kind) VALUES (?1, ?2)", params![e.at.millis(), kind])?;
        Ok(())
    }

    /// The power events at or after `since`, oldest first, and the one note before it (it says what the state was at `since`).
    pub fn power_events(&self, since: Timestamp) -> Result<Vec<dyno_core::power::energy::PowerLogEntry>> {
        let entry = |r: &rusqlite::Row<'_>| -> rusqlite::Result<Option<dyno_core::power::energy::PowerLogEntry>> {
            let (at, kind) = (Timestamp(r.get(0)?), serde_json::Value::String(r.get(1)?));
            // conformance: dropped-error — a kind that this Dyno doesn't know; `understood` counts and says it
            let kind = serde_json::from_value(kind).ok();
            Ok(kind.map(|kind| dyno_core::power::energy::PowerLogEntry { at, kind }))
        };
        let mut before = self
            .conn
            .prepare_cached("SELECT at, kind FROM power_events WHERE at < ?1 ORDER BY at DESC LIMIT 1")?;
        let mut st = self
            .conn
            .prepare_cached("SELECT at, kind FROM power_events WHERE at >= ?1 ORDER BY at ASC, rowid ASC LIMIT 200000")?;
        let before = before.query_map([since.millis()], entry)?;
        let from = st.query_map([since.millis()], entry)?;
        understood("power events", before.chain(from))
    }

    /// Stores an alert.
    pub fn put_alert(&self, a: &Alert) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO alerts (id, at, data) VALUES (?1, ?2, ?3)",
            params![a.id, a.at.millis(), json(a)?],
        )?;
        Ok(())
    }

    /// The latest alerts, newest first.
    pub fn alerts(&self, limit: u32) -> Result<Vec<Alert>> {
        let mut st = self.conn.prepare_cached("SELECT data FROM alerts ORDER BY at DESC LIMIT ?1")?;
        let rows = st.query_map([i64::from(limit.min(1_000))], |r| document(r, 0))?;
        understood("alerts", rows)
    }

    /// The alerts after `from` and up to `to`, newest first: how many there are, and those that can be read among the newest `limit`.
    pub fn alerts_between(&self, from: Timestamp, to: Timestamp, limit: usize) -> Result<(u32, Vec<Alert>)> {
        let mut st = self
            .conn
            .prepare_cached("SELECT data FROM alerts WHERE at > ?1 AND at <= ?2 ORDER BY at DESC LIMIT ?3")?;
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let alerts = understood(
            "alerts",
            st.query_map(params![from.millis(), to.millis(), limit], |r| document(r, 0))?,
        )?;
        let count = "SELECT COUNT(*) FROM alerts WHERE at > ?1 AND at <= ?2";
        let count = self.conn.query_row(count, params![from.millis(), to.millis()], |r| r.get(0))?;
        Ok((count, alerts))
    }

    /// Alerts since `from`.
    pub fn count_alerts(&self, from: Timestamp) -> Result<u32> {
        let n: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM alerts WHERE at >= ?1", [from.millis()], |r| r.get(0))?;
        Ok(n.max(0) as u32)
    }

    /// Stores a snapshot (keeping the 50 latest).
    pub fn put_snapshot(&self, s: &Snapshot) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO snapshots (id, at, info, data) VALUES (?1, ?2, ?3, ?4)",
            params![s.info.id, s.info.at.millis(), json(&s.info)?, json(s)?],
        )?;
        self.conn.execute(
            "DELETE FROM snapshots WHERE id NOT IN (SELECT id FROM snapshots ORDER BY at DESC LIMIT 50)",
            [],
        )?;
        Ok(())
    }

    /// Snapshot headers, newest first.
    pub fn snapshots(&self) -> Result<Vec<SnapshotInfo>> {
        let mut st = self.conn.prepare_cached("SELECT info FROM snapshots ORDER BY at DESC")?;
        let rows = st.query_map([], |r| document(r, 0))?;
        understood("snapshots", rows)
    }

    /// One snapshot.
    pub fn snapshot(&self, id: &str) -> Result<Option<Snapshot>> {
        let s: Option<String> = self
            .conn
            .query_row("SELECT data FROM snapshots WHERE id = ?1", [id], |r| r.get(0))
            .optional()?;
        match s {
            None => Ok(None),
            Some(s) => parse(&s).map(Some).ok_or(StoreError::Damaged("snapshot")),
        }
    }

    /// Records a boot (once per boot time).
    pub fn put_boot(&self, b: &BootRecord) -> Result<bool> {
        let n = self.conn.execute(
            "INSERT OR IGNORE INTO boots (at, boot_secs, ready_secs) VALUES (?1, ?2, ?3)",
            params![b.at.millis(), b.boot_secs.map(f64::from), b.ready_secs.map(f64::from)],
        )?;
        Ok(n > 0)
    }

    /// Updates a boot's ready time.
    pub fn set_boot_ready(&self, at: Timestamp, ready_secs: f32) -> Result<()> {
        self.conn.execute(
            "UPDATE boots SET ready_secs = ?2 WHERE at = ?1",
            params![at.millis(), f64::from(ready_secs)],
        )?;
        Ok(())
    }

    /// Boots in `[from, to)`.
    pub fn boots(&self, from: Timestamp, to: Timestamp) -> Result<Vec<BootRecord>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT at, boot_secs, ready_secs FROM boots WHERE at >= ?1 AND at < ?2 ORDER BY at")?;
        let rows = st.query_map(params![from.millis(), to.millis()], |r| {
            Ok(BootRecord {
                at: Timestamp(r.get(0)?),
                boot_secs: r.get::<_, Option<f64>>(1)?.map(|v| v as f32),
                ready_secs: r.get::<_, Option<f64>>(2)?.map(|v| v as f32),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Records the health score (one per hour is plenty).
    pub fn put_score(&self, at: Timestamp, score: u32) -> Result<()> {
        self.conn.execute(
            "INSERT OR REPLACE INTO scores (at, score) VALUES (?1, ?2)",
            params![at.floor_to(3_600_000).millis(), score],
        )?;
        Ok(())
    }

    /// The last score recorded after `from` and up to `to`.
    pub fn last_score(&self, from: Timestamp, to: Timestamp) -> Result<Option<u32>> {
        let last = "SELECT score FROM scores WHERE at > ?1 AND at <= ?2 ORDER BY at DESC LIMIT 1";
        Ok(self.conn.query_row(last, [from.millis(), to.millis()], |r| r.get(0)).optional()?)
    }

    /// The scores recorded in `[from, to)`, oldest first.
    pub fn scores(&self, from: Timestamp, to: Timestamp) -> Result<Vec<(Timestamp, u32)>> {
        let mut st = self
            .conn
            .prepare_cached("SELECT at, score FROM scores WHERE at >= ?1 AND at < ?2 ORDER BY at")?;
        let rows = st.query_map(params![from.millis(), to.millis()], |r| Ok((Timestamp(r.get(0)?), r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// A small value by key.
    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .conn
            .query_row("SELECT value FROM meta WHERE key = ?1", [key], |r| r.get(0))
            .optional()?)
    }

    /// Stores a small value.
    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn
            .prepare_cached("INSERT OR REPLACE INTO meta (key, value) VALUES (?1, ?2)")?
            .execute(params![key, value])?;
        Ok(())
    }

    /// Without this table no reading of it works.
    #[cfg(test)]
    pub(crate) fn loses(&self, table: &str) {
        self.conn.execute(&format!("DROP TABLE {table}"), []).unwrap();
    }

    /// Deletes everything older than the retention allows, in one transaction.
    pub fn prune(&self, r: Retention, now: Timestamp) -> Result<()> {
        let batch = self.batch();
        self.atomic(|| self.prune_in(r, now))?;
        batch.commit()
    }

    fn prune_in(&self, r: Retention, now: Timestamp) -> Result<()> {
        for t in Tier::ALL {
            self.conn.execute(
                "DELETE FROM points WHERE tier = ?1 AND at < ?2",
                params![tier_id(t), r.cutoff(t, now).millis()],
            )?;
            self.conn.execute(
                "DELETE FROM core_points WHERE tier = ?1 AND at < ?2",
                params![tier_id(t), r.cutoff(t, now).millis()],
            )?;
        }
        let long = r.cutoff(Tier::Hour, now).millis();
        let minute = r.cutoff(Tier::Minute, now).millis();
        self.conn.execute("DELETE FROM app_minutes WHERE at < ?1", [minute])?;
        for table in ["disk_free", "events", "boots", "scores", "alerts", "issues", "power_events"] {
            self.conn.execute(&format!("DELETE FROM {table} WHERE at < ?1"), [long])?;
        }
        self.conn.execute(
            "DELETE FROM activity WHERE id NOT IN (SELECT id FROM activity ORDER BY at DESC LIMIT ?1)",
            [dyno_core::activity::MAX_ENTRIES as i64],
        )?;
        self.conn
            .execute("DELETE FROM activity WHERE at < ?1", [now.minus(400 * DAY).millis()])?;
        self.prune_alarm_events(now)?;
        self.prune_hardware(now)?;
        Ok(())
    }
}

/// The commits of a store, counted by SQLite's commit hook (each autocommit statement is one): the budget tests' reading
/// (ADR 0108 DY-7, guard D). [`Commits::fail`] makes the hook refuse commits, which SQLite then rolls back.
#[cfg(test)]
pub(crate) struct Commits {
    count: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    refuse: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

#[cfg(test)]
impl Commits {
    /// Commits since the counter was made or last taken; resets it.
    pub(crate) fn take(&self) -> usize {
        self.count.swap(0, std::sync::atomic::Ordering::Relaxed)
    }

    /// From now on every commit fails (`true`) or goes through (`false`).
    pub(crate) fn fail(&self, refuse: bool) {
        self.refuse.store(refuse, std::sync::atomic::Ordering::Relaxed);
    }
}

#[cfg(test)]
impl Store {
    /// Counts this store's commits from now on.
    pub(crate) fn count_commits(&mut self) -> Commits {
        let count = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let refuse = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (seen, no) = (std::sync::Arc::clone(&count), std::sync::Arc::clone(&refuse));
        self.conn
            .commit_hook(Some(move || {
                seen.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                no.load(std::sync::atomic::Ordering::Relaxed)
            }))
            .expect("the commit hook installs on an open connection");
        Commits { count, refuse }
    }

    /// Runs `sql` on the connection (a test's trigger or table).
    pub(crate) fn exec_for_test(&self, sql: &str) {
        self.conn.execute_batch(sql).expect("test SQL");
    }

    /// Every table's row count, by name (the contract harness compares them before and after a refused write).
    pub(crate) fn row_counts_for_test(&self) -> Vec<(String, i64)> {
        let mut st = self
            .conn
            .prepare("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name")
            .expect("tables");
        let names: Vec<String> = st.query_map([], |r| r.get(0)).expect("tables").filter_map(|r| r.ok()).collect();
        names
            .into_iter()
            .map(|n| {
                let c: i64 = self
                    .conn
                    .query_row(&format!("SELECT COUNT(*) FROM \"{n}\""), [], |r| r.get(0))
                    .expect("count");
                (n, c)
            })
            .collect()
    }

    /// Makes every table refuse every insert, update and delete (`true`), or lifts that (`false`).
    pub(crate) fn refuse_writes_for_test(&self, refuse: bool) {
        for (t, _) in self.row_counts_for_test() {
            for op in ["INSERT", "UPDATE", "DELETE"] {
                let name = format!("refuse_{}_{}", op.to_lowercase(), t);
                let sql = if refuse {
                    format!("CREATE TRIGGER \"{name}\" BEFORE {op} ON \"{t}\" BEGIN SELECT RAISE(ABORT, 'refused'); END;")
                } else {
                    format!("DROP TRIGGER IF EXISTS \"{name}\";")
                };
                self.conn.execute_batch(&sql).expect("trigger");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list that ends where the database failed is not the whole list, and one that nobody can read is not an empty one.
    #[test]
    fn what_cannot_be_read_is_not_missing() {
        const ALL: (Timestamp, Timestamp) = (Timestamp(0), Timestamp(HOUR));
        type Reads = fn(&Store) -> Result<usize>;
        let readers: [(&str, &str, &str, Reads); 17] = [
            ("points", "(0, 5, ", ")", |s| Ok(s.points(Tier::Raw, ALL.0, ALL.1)?.len())),
            ("core_points", "(0, 5, ", ")", |s| Ok(s.core_points(Tier::Raw, ALL.0, ALL.1)?.len())),
            ("disk_free", "(", ", 5, 1, 1)", |s| Ok(s.disk_free(ALL.0, ALL.1)?.len())),
            ("events", "(5, ", ", 'a')", |s| Ok(s.events(ALL.0, ALL.1)?.len())),
            ("activity", "('a', 5, ", ")", |s| Ok(s.activity(9)?.len())),
            ("alerts", "('a', 5, ", ")", |s| Ok(s.alerts(9)?.len())),
            ("alerts", "('a', 5, ", ")", |s| Ok(s.alerts_between(ALL.0, ALL.1, 9)?.1.len())),
            ("snapshots", "('a', 5, ", ", '')", |s| Ok(s.snapshots()?.len())),
            ("power_events", "(5, ", ")", |s| Ok(s.power_events(ALL.0)?.len())),
            ("changes", "(5, ", ", 'a', 'b')", |s| Ok(s.changes(ALL.0, ALL.1)?.len())),
            ("throttle_episodes", "(5, ", ")", |s| Ok(s.throttle_episodes(ALL.0)?.len())),
            ("issues", "('a', 5, 'b', ", ")", |s| Ok(s.issues(ALL.0, ALL.1, 9)?.len())),
            ("baseline", "('a', 5, ", ")", |s| Ok(s.load_baseline()?.1.len())),
            ("recorder_snapshots", "(1, 5, ", ", 1, '')", |s| Ok(s.recorder_snapshots()?.len())),
            ("wake_schedules", "(1, ", ")", |s| Ok(s.wake_schedules()?.len())),
            ("wol_devices", "(1, ", ")", |s| Ok(s.wol_devices()?.len())),
            ("hardware_readings", "('ssd', 'a', 5, ", ")", |s| {
                Ok(s.hardware_readings::<serde_json::Map<_, _>>("ssd", "a")?.len())
            }),
        ];
        for (table, before, after, reads) in readers {
            let store = Store::memory().unwrap();
            assert_eq!(reads(&store).unwrap(), 0, "{table}: nothing is there");
            for bad in ["X'00'", "'?'"] {
                store.exec_for_test(&format!("DELETE FROM {table}; INSERT INTO {table} VALUES {before}{bad}{after}"));
                let read = reads(&store);
                // The name of a disk is only a name, and to these two lists others can still be added.
                let one = match table {
                    _ if bad.starts_with('X') => None,
                    "disk_free" => Some(1),
                    "wake_schedules" | "wol_devices" => Some(0),
                    _ => None,
                };
                assert_eq!(read.as_ref().ok(), one.as_ref(), "{table}, {bad}: {read:?}");
            }
        }
        let store = Store::memory().unwrap();
        for (table, row) in [("scores", "(5, 'a')"), ("boots", "(5, 'a', 1)"), ("baseline_startup", "(X'00', 5)")] {
            store.exec_for_test(&format!("INSERT INTO {table} VALUES {row}"));
        }
        assert!(store.scores(ALL.0, ALL.1).is_err() && store.boots(ALL.0, ALL.1).is_err() && store.load_baseline().is_err());
    }

    /// One row of a newer Dyno doesn't hide the others.
    #[test]
    fn a_row_that_is_not_understood_hides_no_other() {
        let store = Store::memory().unwrap();
        let e = TimelineEvent {
            at: Timestamp(5),
            kind: TimelineEventKind::Boot,
            label: "Started".into(),
        };
        store.put_event(&e).unwrap();
        store.exec_for_test("INSERT INTO events VALUES (6, 'of tomorrow', 'a')");
        assert_eq!(store.events(Timestamp(0), Timestamp(9)).unwrap(), [e]);
    }
    use dyno_core::activity::ActivityKind;
    use dyno_core::alerts::AlertKind;

    /// Review P2-1: a batch says whether it was committed, and a failed commit leaves nothing of the batch behind.
    #[test]
    fn a_batch_reports_a_failed_commit_and_keeps_nothing_of_it() {
        let mut store = Store::memory().unwrap();
        let commits = store.count_commits();
        commits.fail(true);
        let b = store.batch();
        store.set_meta("a", "1").unwrap();
        assert!(b.commit().is_err(), "the refused commit is an error");
        commits.fail(false);
        assert_eq!(store.meta("a").unwrap(), None, "rolled back");
        assert!(store.conn.is_autocommit(), "no transaction is left open");
        let b = store.batch();
        store.set_meta("b", "2").unwrap();
        b.commit().unwrap();
        assert_eq!(store.meta("b").unwrap().as_deref(), Some("2"));
    }

    /// Review P2-1: a batch dropped by a panic is rolled back, never committed half done.
    #[test]
    fn a_batch_dropped_by_a_panic_is_rolled_back() {
        let store = Store::memory().unwrap();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _b = store.batch();
            store.set_meta("half", "done").unwrap();
            panic!("a bug in the tick");
        }));
        assert!(r.is_err());
        assert_eq!(store.meta("half").unwrap(), None);
        assert!(store.conn.is_autocommit());
    }

    /// Review P2-2: the writers that must be whole work inside an open batch, and roll back alone when they fail there.
    #[test]
    fn whole_writers_work_inside_a_batch_and_roll_back_alone() {
        use dyno_core::unusual::baseline::Change as BaselineChange;
        let store = Store::memory().unwrap();
        store.exec_for_test(
            "CREATE TRIGGER no_bad BEFORE INSERT ON app_minutes WHEN NEW.app = 'bad' BEGIN SELECT RAISE(ABORT, 'bad row'); END;",
        );
        let row = |app: &str| AppMinute {
            at: Timestamp(MINUTE),
            app: app.into(),
            cpu: 1.0,
            memory: 1,
        };
        let b = store.batch();
        store.set_meta("kept", "yes").unwrap();
        store.put_changes(&[], Timestamp(MINUTE)).unwrap();
        store.put_issues(&[]).unwrap();
        store.apply_baseline(&[BaselineChange::Since(Timestamp(5))]).unwrap();
        store.clear_baseline().unwrap();
        b.commit().unwrap();
        assert_eq!(store.meta("kept").unwrap().as_deref(), Some("yes"), "whole writers join a batch");
        // A whole writer that fails inside a batch fails the batch: nothing of it is kept (Dyno ADR 0008, "Store writers").
        let b = store.batch();
        store.set_meta("lost", "yes").unwrap();
        assert!(store.put_app_minutes(&[row("good"), row("bad")]).is_err());
        assert!(
            store.app_minutes(Timestamp(0), Timestamp(HOUR)).unwrap().is_empty(),
            "the failed call left no row of its own"
        );
        b.commit().unwrap();
        assert_eq!(
            store.meta("lost").unwrap().as_deref(),
            Some("yes"),
            "the batch's other writers commit (rule 85)"
        );
        // Alone, too: all rows or none.
        assert!(store.put_app_minutes(&[row("good"), row("bad")]).is_err());
        assert!(store.app_minutes(Timestamp(0), Timestamp(HOUR)).unwrap().is_empty());
    }

    #[test]
    fn the_commit_counter_counts_each_autocommit_statement() {
        let mut store = Store::memory().unwrap();
        let commits = store.count_commits();
        store.set_meta("a", "1").unwrap();
        store.set_meta("b", "2").unwrap();
        assert_eq!(commits.take(), 2);
        assert_eq!(store.meta("a").unwrap().as_deref(), Some("1"));
        assert_eq!(commits.take(), 0, "a read commits nothing");
    }
    use dyno_core::time::{HOUR, MINUTE};

    #[test]
    fn power_events_come_back_in_order_with_the_note_before_the_range() {
        use dyno_core::power::energy::{PowerLogEntry, PowerLogKind};
        let store = Store::memory().unwrap();
        for (at, kind) in [
            (10, PowerLogKind::AgentStarted),
            (20, PowerLogKind::Slept),
            (30, PowerLogKind::Woke),
            (40, PowerLogKind::Alive),
        ] {
            store.put_power_event(&PowerLogEntry { at: Timestamp(at), kind }).unwrap();
        }
        let got = store.power_events(Timestamp(30)).unwrap();
        assert_eq!(
            got.iter().map(|e| (e.at.millis(), e.kind)).collect::<Vec<_>>(),
            [(20, PowerLogKind::Slept), (30, PowerLogKind::Woke), (40, PowerLogKind::Alive)]
        );
        assert_eq!(store.power_events(Timestamp(0)).unwrap().len(), 4);
        store.prune(Default::default(), Timestamp(10 * 365 * 86_400_000)).unwrap();
        assert!(
            store.power_events(Timestamp(0)).unwrap().is_empty(),
            "old notes are pruned with the history"
        );
    }

    fn point(at: i64) -> HistoryPoint {
        HistoryPoint {
            at: Timestamp(at),
            cpu: 12.0,
            ..Default::default()
        }
    }

    fn entry(id: &str, at: i64, kind: ActivityKind) -> ActivityEntry {
        ActivityEntry {
            id: id.into(),
            at: Timestamp(at),
            kind,
            title: "t".into(),
            detail: "d".into(),
        }
    }

    #[test]
    fn points_events_and_pruning() {
        let s = Store::memory().unwrap();
        for i in 0..10 {
            s.put_point(Tier::Raw, &point(i * 5_000)).unwrap();
        }
        s.put_point(Tier::Minute, &point(0)).unwrap();
        assert_eq!(s.points(Tier::Raw, Timestamp(10_000), Timestamp(30_000)).unwrap().len(), 4);
        assert_eq!(s.points(Tier::Minute, Timestamp(0), Timestamp(1)).unwrap().len(), 1);
        let e = TimelineEvent {
            at: Timestamp(5),
            kind: TimelineEventKind::Alert,
            label: "CPU alert".into(),
        };
        s.put_event(&e).unwrap();
        assert_eq!(s.events(Timestamp(0), Timestamp(10)).unwrap(), vec![e]);
        for k in ["alert", "boot"] {
            assert_eq!(kind_from(k).map(kind_text), Some(k));
        }
        assert!(kind_from("x").is_none());
        let now = Timestamp(30 * DAY);
        s.put_point(Tier::Raw, &point(now.minus(HOUR).millis())).unwrap();
        s.prune(Retention::default(), now).unwrap();
        assert_eq!(s.points(Tier::Raw, Timestamp(0), now).unwrap().len(), 1);
    }

    #[test]
    fn app_minutes_disks_boots_and_starts() {
        let s = Store::memory().unwrap();
        s.put_app_minutes(&[AppMinute {
            at: Timestamp(MINUTE),
            app: "Chrome".into(),
            cpu: 3.5,
            memory: 100,
        }])
        .unwrap();
        assert_eq!(s.app_minutes(Timestamp(0), Timestamp(2 * MINUTE)).unwrap()[0].app, "Chrome");
        s.put_disk_free("C:", Timestamp(1), 100, 50).unwrap();
        s.put_disk_free("C:", Timestamp(2), 100, 40).unwrap();
        s.put_disk_free("D:", Timestamp(2), 200, 10).unwrap();
        let d = s.disk_free(Timestamp(0), Timestamp(10)).unwrap();
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].2.len(), 2);
        assert_eq!(d[1].1, 200);
        let b = BootRecord {
            at: Timestamp(100),
            boot_secs: Some(12.0),
            ready_secs: None,
        };
        assert!(s.put_boot(&b).unwrap());
        assert!(!s.put_boot(&b).unwrap(), "once per boot");
        s.set_boot_ready(Timestamp(100), 30.0).unwrap();
        assert_eq!(s.boots(Timestamp(0), Timestamp(200)).unwrap()[0].ready_secs, Some(30.0));
        s.put_score(Timestamp(HOUR + 5), 80).unwrap();
        assert_eq!(s.last_score(Timestamp(0), Timestamp(2 * HOUR)).unwrap(), Some(80));
        assert_eq!(s.last_score(Timestamp(-HOUR), Timestamp(0)).unwrap(), None);
        s.set_meta("k", "v").unwrap();
        assert_eq!(s.meta("k").unwrap().as_deref(), Some("v"));
    }

    #[test]
    fn activity_alerts_and_snapshots() {
        let s = Store::memory().unwrap();
        s.put_activity(&entry("a", 1, ActivityKind::Alert)).unwrap();
        s.put_activity(&entry("b", 2, ActivityKind::System)).unwrap();
        let all = s.activity(10).unwrap();
        assert_eq!((all[0].id.as_str(), all[1].id.as_str()), ("b", "a"));
        let alert = Alert {
            id: "x".into(),
            at: Timestamp(3),
            kind: dyno_core::alerts::AlertKind::LowDisk,
            severity: dyno_core::health::Severity::Warning,
            title: "t".into(),
            detail: "d".into(),
        };
        s.put_alert(&alert).unwrap();
        assert_eq!(s.alerts(5).unwrap(), vec![alert]);
        assert_eq!(s.count_alerts(Timestamp(0)).unwrap(), 1);
        let snap = dyno_core::snapshot::take("s1".into(), Timestamp(9), "x", 1, 2.0, vec![]);
        s.put_snapshot(&snap).unwrap();
        assert_eq!(s.snapshots().unwrap()[0].id, "s1");
        assert_eq!(s.snapshot("s1").unwrap().unwrap(), snap);
        assert!(s.snapshot("s2").unwrap().is_none());
    }

    #[test]
    fn damaged_files_are_moved_aside() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let path = dir.path().join("history.db");
        std::fs::write(&path, b"this is not a database at all, not even close........................").unwrap();
        let (s, note) = Store::open(&path, Timestamp(7)).unwrap();
        assert!(note.unwrap().contains("damaged"));
        s.put_point(Tier::Raw, &point(0)).unwrap();
        assert!(dir.path().join("history.damaged-7").exists());
        drop(s);
        let (_, note) = Store::open(&path, Timestamp(8)).unwrap();
        assert!(note.is_none(), "a good file opens as is");
        // A database from a newer Dyno is set aside too.
        {
            let c = Connection::open(&path).unwrap();
            c.execute("UPDATE meta SET value = '99' WHERE key = 'schema'", []).unwrap();
        }
        let (_, note) = Store::open(&path, Timestamp(9)).unwrap();
        assert!(note.unwrap().contains("newer"));
    }

    #[test]
    fn a_database_another_process_is_writing_is_never_set_aside_as_damaged() {
        let dir = paddock_testkit::private_tempdir().unwrap();
        let path = dir.path().join("history.db");
        // Another writer (a second agent, before the single-agent lock) holds the write lock on a fresh file.
        let other = Connection::open(&path).unwrap();
        other.execute_batch("BEGIN EXCLUSIVE; CREATE TABLE other (x INTEGER);").unwrap();
        let opened = Store::open(&path, Timestamp(7));
        assert!(
            !dir.path().join("history.damaged-7").exists(),
            "a busy database was moved aside as damaged"
        );
        assert!(opened.is_err(), "a busy database is an error, not a fresh start");
        other.execute_batch("COMMIT").unwrap();
        drop(other);
        let (_, note) = Store::open(&path, Timestamp(8)).unwrap();
        assert!(note.is_none(), "it opens as is once the other writer is done");
    }

    #[test]
    fn the_alerts_of_a_week_are_counted_whatever_came_later() {
        let s = Store::memory().unwrap();
        for n in 0..30 {
            let alert = Alert {
                id: n.to_string(),
                at: Timestamp(n),
                kind: AlertKind::LongHighCpu,
                severity: dyno_core::health::Severity::Warning,
                title: String::new(),
                detail: String::new(),
            };
            s.put_alert(&alert).unwrap();
        }
        let (count, newest) = s.alerts_between(Timestamp(5), Timestamp(10), 2).unwrap();
        let newest: Vec<_> = newest.iter().map(|a| a.at.millis()).collect();
        assert_eq!((count, newest), (5, vec![10, 9]));
        assert_eq!(s.alerts_between(Timestamp(40), Timestamp(50), 2).unwrap(), (0, vec![]));
    }

    #[test]
    fn a_score_counts_only_for_its_own_time() {
        let s = Store::memory().unwrap();
        s.put_score(Timestamp(HOUR), 60).unwrap();
        s.put_score(Timestamp(2 * HOUR), 70).unwrap();
        let last = |from, to| s.last_score(Timestamp(from * HOUR), Timestamp(to * HOUR)).unwrap();
        assert_eq!([last(0, 1), last(0, 3), last(2, 9)], [Some(60), Some(70), None]);
    }

    #[test]
    fn scores_are_listed_oldest_first_within_the_range() {
        let s = Store::memory().unwrap();
        for (h, score) in [(1, 60), (2, 70), (5, 90)] {
            s.put_score(Timestamp(h * HOUR), score).unwrap();
        }
        assert_eq!(
            s.scores(Timestamp(HOUR), Timestamp(5 * HOUR)).unwrap(),
            vec![(Timestamp(HOUR), 60), (Timestamp(2 * HOUR), 70)]
        );
        assert!(s.scores(Timestamp(10 * HOUR), Timestamp(11 * HOUR)).unwrap().is_empty());
    }
}
