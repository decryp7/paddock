//! Copies the history of the Dyno that was installed before this one, once (roadmap 937). The earlier Dyno may run on beside this one: its
//! folder is only read, and what it measures afterwards stays with it.
//!
//! Its database is attached to this Dyno's own, and everything is copied in one transaction together with the note that it is done. So a
//! stop in the middle leaves nothing, and the next start begins again.

mod attached;
mod files;
mod lists;
mod place;
mod rows;
#[cfg(test)]
mod tests;

use crate::paths::Dirs;
use crate::store::Store;
use attached::{look, Look, OldDatabase};
use dyno_core::old_history::{NotTaken, OldHistory, TakenOver};
use dyno_core::time::Timestamp;
use paddock_env::{there, Os, ProcessVars, There};
use rusqlite::{Transaction, TransactionBehavior};
use std::path::Path;

/// The `meta` key that says what was copied.
const DONE: &str = "oldHistory.takenOver";
/// How often the copy begins again when the earlier Dyno starts or quits meanwhile.
const LOOKS: u32 = 3;

/// Copies the earlier Dyno's history when that has not been done. Called at a start, before the settings are read and before the first
/// measurement.
///
/// Only the user's own agent does it (ER-14): one on a folder that somebody named for it must not read this user's history.
pub fn at_start(dirs: &Dirs, store: &Store, now: Timestamp) -> OldHistory {
    if !dirs.is_users_own() {
        return OldHistory::NotLooked;
    }
    match place::old_folder(Os::current(), &ProcessVars) {
        Ok(old) => take_over(&old, dirs, store, now),
        Err(why) => OldHistory::NotKnown { why: why.to_string() },
    }
}

/// [`at_start`] from the folder `old`.
fn take_over(old: &Path, dirs: &Dirs, store: &Store, now: Timestamp) -> OldHistory {
    let started = std::time::Instant::now();
    let answer = answer(old, dirs, store, now);
    let ms = started.elapsed().as_millis() as u64;
    match &answer {
        OldHistory::NotLooked | OldHistory::NoOldDyno => log::info!(Ms = ms; "Earlier Dyno: no history to copy"),
        OldHistory::TakenOver(t) if t.at != now => log::info!(AtMs = t.at.millis(); "Earlier Dyno: its history was copied before"),
        OldHistory::TakenOver(t) => log::info!(
            Ms = ms,
            Rows = t.rows.iter().map(|table| table.rows).sum::<u64>(),
            Missing = t.missing.join(",").as_str(),
            Unknown = t.unknown.join(",").as_str();
            "Earlier Dyno: history copied"
        ),
        OldHistory::Failed(why) => {
            log::warn!(Ms = ms, Why = format!("{why:?}").as_str(); "Earlier Dyno: history not copied; the next start tries again")
        }
        OldHistory::NotKnown { why } => log::warn!(Ms = ms, Why = why.as_str(); "Earlier Dyno: not known whether it left a history"),
    }
    answer
}

fn answer(old: &Path, dirs: &Dirs, store: &Store, now: Timestamp) -> OldHistory {
    match done(store) {
        Ok(Some(taken)) => return OldHistory::TakenOver(taken),
        Ok(None) => {}
        Err(why) => return OldHistory::Failed(NotTaken::Other(why)),
    }
    let database = old.join("dyno.db");
    match there(std::fs::metadata(&database)) {
        There::No => return OldHistory::NoOldDyno,
        There::NotKnown(why) => return OldHistory::NotKnown { why: why.to_string() },
        There::Yes(_) => {}
    }
    let copied = files::copy(old, dirs).and_then(|files| copy(&database, store, now, &files));
    match copied {
        Ok(taken) => OldHistory::TakenOver(taken),
        Err(why) => OldHistory::Failed(why),
    }
}

/// What an earlier start copied.
fn done(store: &Store) -> Result<Option<TakenOver>, String> {
    let Some(note) = store.meta(DONE).map_err(|e| e.to_string())? else {
        return Ok(None);
    };
    serde_json::from_str(&note)
        .map(Some)
        .map_err(|e| format!("the note about the copied history can't be read ({e})"))
}

fn copy(database: &Path, store: &Store, now: Timestamp, files: &files::Copied) -> Result<TakenOver, NotTaken> {
    let changed = |e: std::io::Error| NotTaken::Other(e.to_string());
    for _ in 0..LOOKS {
        let before = look(database).map_err(changed)?;
        let tried = copy_as(before, database, store, now, files);
        // The earlier Dyno started or quit meanwhile: what was read may be of two states, or the file with its latest changes went.
        let same = || look(database).map(|after| after.same_state(&before)).map_err(changed);
        match tried {
            Ok(Some(taken)) => return Ok(taken),
            Ok(None) | Err(NotTaken::Busy) => {}
            Err(why) if same()? => return Err(why),
            Err(_) => {}
        }
    }
    Err(NotTaken::Busy)
}

/// One try. `None`: the file changed while it was read, and nothing was kept.
fn copy_as(before: Look, database: &Path, store: &Store, now: Timestamp, files: &files::Copied) -> Result<Option<TakenOver>, NotTaken> {
    let old = OldDatabase::attach(store.connection(), database, before)?;
    let tx = Transaction::new_unchecked(store.connection(), TransactionBehavior::Immediate).map_err(why)?;
    let copied = rows::copy(&tx)?;
    let taken = TakenOver {
        at: now,
        until: copied.until,
        rows: copied.rows,
        missing: copied.missing,
        unknown: copied.unknown,
        files: files.files.clone(),
        lists_without_key: files.lists_without_key,
        plugins: files.plugins,
    };
    let note = serde_json::to_string(&taken).map_err(|e| NotTaken::Other(e.to_string()))?;
    tx.execute("INSERT INTO main.meta (key, value) VALUES (?1, ?2)", [DONE, &note])
        .map_err(why)?;
    if !old.is_unchanged().map_err(|e| NotTaken::Other(e.to_string()))? {
        return Ok(None);
    }
    tx.commit().map_err(why)?;
    Ok(Some(taken))
}

/// Why, by SQLite's code for it.
fn why(e: rusqlite::Error) -> NotTaken {
    use rusqlite::ErrorCode::{DatabaseBusy, DatabaseCorrupt, DatabaseLocked, NotADatabase, ReadOnly, Unknown};
    // A table or column that isn't there, met while a statement is prepared.
    if let rusqlite::Error::SqlInputError { msg, .. } = &e {
        return NotTaken::OtherForm(msg.clone());
    }
    match e.sqlite_error_code() {
        // "Read only" is SQLite's word for an index of the changes that a writer is just making anew: nothing here writes there.
        Some(DatabaseBusy | DatabaseLocked | ReadOnly) => NotTaken::Busy,
        Some(DatabaseCorrupt | NotADatabase) => NotTaken::Damaged(e.to_string()),
        // The same without the place in the statement: SQLite has no code of its own for it.
        Some(Unknown) => NotTaken::OtherForm(e.to_string()),
        _ => NotTaken::Other(e.to_string()),
    }
}
