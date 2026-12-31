//! Copies the history of the Dyno that was installed before this one, once (roadmap 937). The earlier Dyno may run on beside this one: its
//! folder is only read, and what it measures afterwards stays with it.
//!
//! Its database is attached to this Dyno's own, and everything is copied in one transaction together with the note that it is done. So a
//! stop in the middle leaves nothing, and the next start begins again.

mod attached;
mod files;
mod lists;
pub(crate) mod place;
mod rows;
#[cfg(test)]
mod tests;

use crate::paths::Dirs;
use crate::store::Store;
use attached::{look, Look, OldDatabase};
use dyno_core::old_history::{Failed, NotTaken, OldHistory, TakenFiles, TakenOver};
use dyno_core::time::Timestamp;
use paddock_env::{there, There};
use rusqlite::{Transaction, TransactionBehavior};
use std::path::Path;

/// The `meta` key that says what was copied.
const DONE: &str = "oldHistory.takenOver";
/// The `meta` key that says what became of the files, while the database was not copied yet. By the next try they are this Dyno's own.
const FILES: &str = "oldHistory.files";
/// How often the copy begins again when the earlier Dyno starts or quits meanwhile.
const LOOKS: u32 = 3;

/// Copies the earlier Dyno's history when that has not been done. Called at a start, before the settings are read and before the first
/// measurement.
///
/// Only the user's own agent does it (ER-14): one on a folder that somebody named for it has no [`Dirs::earlier`] folder.
pub fn at_start(dirs: &Dirs, store: &Store, now: Timestamp) -> OldHistory {
    match dirs.earlier() {
        None => OldHistory::NotLooked,
        Some(Ok(old)) => take_over(old, dirs, store, now),
        Some(Err(why)) => OldHistory::NotKnown { why: why.to_string() },
    }
}

/// How far the copied history reaches. `None`: nothing was copied, or no measurements.
///
/// # Errors
/// The note about it can't be read.
pub fn reaches_to(store: &Store) -> Result<Option<Timestamp>, String> {
    let taken: Option<TakenOver> = noted(store, DONE).map_err(|why| format!("{why:?}"))?;
    Ok(taken.and_then(|taken| taken.until))
}

/// Notes that the user has seen what stayed behind or is switched off. `false`: nothing was copied, so there is nothing to note.
///
/// # Errors
/// The note can't be written.
pub fn seen(store: &Store, history: &mut OldHistory) -> Result<bool, String> {
    let OldHistory::TakenOver(taken) = history else { return Ok(false) };
    if !taken.seen {
        let seen = TakenOver {
            seen: true,
            ..taken.clone()
        };
        let note = serde_json::to_string(&seen).map_err(|e| e.to_string())?;
        store.set_meta(DONE, &note).map_err(|e| e.to_string())?;
        *taken = seen;
        log::info!("Earlier Dyno: what stayed behind was seen");
    }
    Ok(true)
}

/// [`at_start`] from the folder `old`.
fn take_over(old: &Path, dirs: &Dirs, store: &Store, now: Timestamp) -> OldHistory {
    let started = std::time::Instant::now();
    let mut answer = answer(old, dirs, store, now);
    if let Some(files) = answer.files_mut() {
        files.plugins_go_to = dirs.plugins().display().to_string();
    }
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
        OldHistory::Failed(Failed { why, .. }) => {
            log::warn!(Ms = ms, Why = format!("{why:?}").as_str(); "Earlier Dyno: history not copied; the next start tries again")
        }
        OldHistory::NotKnown { why } => log::warn!(Ms = ms, Why = why.as_str(); "Earlier Dyno: not known whether it left a history"),
    }
    answer
}

fn answer(old: &Path, dirs: &Dirs, store: &Store, now: Timestamp) -> OldHistory {
    let folder = old.display().to_string();
    let failed = |why, files| {
        OldHistory::Failed(Failed {
            why,
            folder: folder.clone(),
            files,
        })
    };
    match noted(store, DONE) {
        Ok(Some(taken)) => return OldHistory::TakenOver(taken),
        Ok(None) => {}
        Err(why) => return failed(why, TakenFiles::default()),
    }
    let database = old.join("dyno.db");
    match there(std::fs::metadata(&database)) {
        There::No => return OldHistory::NoOldDyno,
        There::NotKnown(why) => return OldHistory::NotKnown { why: why.to_string() },
        There::Yes(_) => {}
    }
    // What an earlier start did with the files, before it stopped at the database.
    let mut files = match noted(store, FILES) {
        Ok(files) => files.unwrap_or_default(),
        Err(why) => return failed(why, TakenFiles::default()),
    };
    let copied = files::copy(old, dirs, store, &mut files).and_then(|()| copy(&database, store, now, &files));
    match copied {
        Ok(taken) => OldHistory::TakenOver(taken),
        Err(why) => failed(why, files),
    }
}

/// What an earlier start noted under `key`.
fn noted<T: serde::de::DeserializeOwned>(store: &Store, key: &str) -> Result<Option<T>, NotTaken> {
    let Some(note) = store.meta(key).map_err(|e| NotTaken::Other(e.to_string()))? else {
        return Ok(None);
    };
    serde_json::from_str(&note)
        .map(Some)
        .map_err(|e| NotTaken::Other(format!("the note about the copied history can't be read ({e})")))
}

fn copy(database: &Path, store: &Store, now: Timestamp, files: &TakenFiles) -> Result<TakenOver, NotTaken> {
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
fn copy_as(before: Look, database: &Path, store: &Store, now: Timestamp, files: &TakenFiles) -> Result<Option<TakenOver>, NotTaken> {
    let old = OldDatabase::attach(store.connection(), database, before)?;
    let tx = Transaction::new_unchecked(store.connection(), TransactionBehavior::Immediate).map_err(why)?;
    let copied = rows::copy(&tx, store)?;
    let set_aside = set_aside(database).map_err(|e| NotTaken::Other(e.to_string()))?;
    // An empty history beside a damaged one is not the history, and counts as nothing.
    if !copied.measured && !set_aside.is_empty() {
        return Err(NotTaken::SetAside(set_aside));
    }
    let taken = TakenOver {
        at: now,
        until: copied.until,
        folder: database.parent().unwrap_or(database).display().to_string(),
        rows: copied.rows,
        missing: copied.missing,
        unknown: copied.unknown,
        set_aside,
        wakes: copied.wakes,
        wol_devices: copied.wol_devices,
        muted: copied.muted,
        files: files.clone(),
        seen: false,
    };
    let note = serde_json::to_string(&taken).map_err(|e| NotTaken::Other(e.to_string()))?;
    tx.execute("INSERT INTO main.meta (key, value) VALUES (?1, ?2)", [DONE, &note])
        .map_err(why)?;
    // From here on it stands in the note above.
    tx.execute("DELETE FROM main.meta WHERE key = ?1", [FILES]).map_err(why)?;
    if !old.is_unchanged().map_err(|e| NotTaken::Other(e.to_string()))? {
        return Ok(None);
    }
    tx.commit().map_err(why)?;
    Ok(Some(taken))
}

/// The databases beside `database` that the earlier Dyno could not read and put aside, as [`Store::open`] names them.
fn set_aside(database: &Path) -> std::io::Result<Vec<String>> {
    let Some(folder) = database.parent() else {
        return Ok(Vec::new());
    };
    let mut names = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let name = entry?.file_name().to_string_lossy().into_owned();
        if name.starts_with("dyno.damaged-") {
            names.push(name);
        }
    }
    names.sort();
    Ok(names)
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
