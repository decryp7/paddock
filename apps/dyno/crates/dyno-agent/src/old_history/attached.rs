//! The earlier Dyno's database, attached to this Dyno's connection without a change in its folder.
//!
//! It is in WAL mode: beside `dyno.db` lie `dyno.db-wal` with the latest changes and `dyno.db-shm`, through which the programs that have it
//! open agree. Opened in the usual way, even only to read, SQLite makes or changes the `-shm` file. Two switches of SQLite avoid that
//! (<https://www.sqlite.org/wal.html#readonly>, <https://www.sqlite.org/uri.html>, and `readonly_shm` in `os_unix.c` and
//! `os_win.c` of SQLite 3.54.1, read on 31 December 2026):
//!
//! - The `-shm` file is there, so the earlier Dyno runs or was stopped hard: `readonly_shm=1` only reads it. While a program holds it, SQLite
//!   takes part in the locks, so a writer goes on and we see one state. When nobody holds it, SQLite builds the index in memory.
//! - It isn't there and no changes wait: nobody has the file open. `immutable=1` reads `dyno.db` alone. This takes no locks, so the file is
//!   looked at again before anything is kept. The same when only the `-shm` file is there, left over from a stop: with the other way SQLite
//!   would make the missing `-wal` file.
//! - It isn't there and changes wait: only SQLite with the right to write could read them. That is refused, not read without them.

use super::why;
use dyno_core::old_history::NotTaken;
use paddock_env::{there, There};
use rusqlite::Connection;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// What lies in the folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Look {
    /// The size of `dyno.db` and when it was written.
    main: (u64, SystemTime),
    /// The size of `dyno.db-wal`, where changes wait. `None`: it isn't there.
    changes: Option<u64>,
    /// Whether `dyno.db-shm` is there.
    shared: bool,
}

impl Look {
    /// Whether nothing happened since `before` that could make a look at the database fail. While it is shared, SQLite's locks see to that.
    pub fn same_state(&self, before: &Look) -> bool {
        (self.is_open() && before.is_open()) || self == before
    }

    /// Whether the earlier Dyno may have it open: both files are there then.
    fn is_open(&self) -> bool {
        self.shared && self.changes.is_some()
    }
}

/// Looks. It opens nothing: on macOS and Linux, closing a file that SQLite has open too would take away SQLite's locks on it.
pub fn look(database: &Path) -> io::Result<Look> {
    let main = std::fs::metadata(database)?;
    let beside = |end| match there(std::fs::metadata(beside(database, end))) {
        There::Yes(found) => Ok(Some(found.len())),
        There::No => Ok(None),
        There::NotKnown(why) => Err(why),
    };
    Ok(Look {
        main: (main.len(), main.modified()?),
        changes: beside("-wal")?,
        shared: beside("-shm")?.is_some(),
    })
}

fn beside(database: &Path, end: &str) -> PathBuf {
    let mut name = database.as_os_str().to_owned();
    name.push(end);
    name.into()
}

/// The database while it is attached, as `old`.
pub struct OldDatabase<'a> {
    conn: &'a Connection,
    /// The file and how it looked, when SQLite reads it without locks.
    unlocked: Option<(&'a Path, Look)>,
    /// Windows: SQLite would make a `-shm` file that went since the look. While this is open, it can't go.
    #[cfg(windows)]
    _shared: Option<std::fs::File>,
}

impl<'a> OldDatabase<'a> {
    pub fn attach(conn: &'a Connection, database: &'a Path, found: Look) -> Result<Self, NotTaken> {
        let how = match found.changes {
            _ if found.is_open() => "mode=ro&readonly_shm=1",
            None | Some(0) => "mode=ro&immutable=1",
            Some(_) => return Err(NotTaken::NotFinished),
        };
        #[cfg(windows)]
        let shared = match found.is_open() {
            true => Some(hold(&beside(database, "-shm")).map_err(|e| NotTaken::Other(e.to_string()))?),
            false => None,
        };
        let address = address(database, how)?;
        conn.execute("ATTACH DATABASE ?1 AS old", [address]).map_err(why)?;
        Ok(OldDatabase {
            conn,
            unlocked: (!found.is_open()).then_some((database, found)),
            #[cfg(windows)]
            _shared: shared,
        })
    }

    /// Whether everything that was read belongs to one state.
    pub fn is_unchanged(&self) -> io::Result<bool> {
        match self.unlocked {
            Some((database, found)) => Ok(look(database)? == found),
            None => Ok(true),
        }
    }
}

impl Drop for OldDatabase<'_> {
    fn drop(&mut self) {
        if let Err(e) = self.conn.execute("DETACH DATABASE old", []) {
            // It is only open to read, and closes with the agent.
            log::warn!(Why = e.to_string().as_str(); "Earlier Dyno: its database stays open");
        }
    }
}

#[cfg(windows)]
fn hold(file: &Path) -> io::Result<std::fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const READ_AND_WRITE: u32 = 1 | 2;
    std::fs::OpenOptions::new().read(true).share_mode(READ_AND_WRITE).open(file)
}

/// `database` as SQLite's `file:` address, with `how` behind it.
fn address(database: &Path, how: &str) -> Result<String, NotTaken> {
    let path = std::path::absolute(database).map_err(|e| NotTaken::Other(e.to_string()))?;
    let path = path
        .to_str()
        .ok_or_else(|| NotTaken::Other("the name of its folder isn't valid text".into()))?;
    Ok(format!("file://{}?{how}", as_address(path, cfg!(windows))))
}

fn as_address(path: &str, windows: bool) -> String {
    let mut out = String::with_capacity(path.len() + 8);
    if !path.starts_with('/') {
        // `C:\folder` becomes `/C:/folder`, and `\\server\share` becomes `///server/share`, which names no host.
        out.push('/');
    }
    for byte in path.bytes() {
        match byte {
            b'\\' if windows => out.push('/'),
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b':' | b'.' | b'-' | b'_' => out.push(char::from(byte)),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_keeps_its_meaning_in_the_address() {
        for (path, windows, address) in [
            ("/home/ü ?#%/dyno.db", false, "/home/%C3%BC%20%3F%23%25/dyno.db"),
            (r"/home/a\b", false, "/home/a%5Cb"),
            (r"C:\Users\a b\Dyno\dyno.db", true, "/C:/Users/a%20b/Dyno/dyno.db"),
            (r"\\nas\home\dyno.db", true, "///nas/home/dyno.db"),
        ] {
            assert_eq!(as_address(path, windows), address);
        }
    }
}
