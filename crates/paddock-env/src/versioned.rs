use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use crate::atomic::{remove_left, write_atomic};
use crate::error::{EnvError, Result};

/// One step of a migration chain: turns the file's JSON object at version `n` into the object for version `n + 1`
/// (the `version` field itself is set by the chain). Return a message when the data cannot be converted.
pub type Migration = fn(Value) -> std::result::Result<Value, String>;

/// A file without a `version` field is this version (the apps' files from before versioning).
pub const FIRST_VERSION: u32 = 1;
/// Default limit for a state file's size; a larger file is treated as damaged.
pub const DEFAULT_MAX_BYTES: u64 = 8 << 20;
/// Default number of damaged copies kept beside the file.
pub const DEFAULT_KEEP_CORRUPT: usize = 5;

/// Why the file was not used as it is. The app reports it once (a notification), keeping `Display` for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// Not a usable state file; kept as `<name>.corrupt-<time>`. Defaults are in use, or the backup when
    /// `recovered_from_backup`.
    Damaged {
        /// What was wrong.
        reason: String,
        /// Where the damaged file was kept (None when it could not be moved: it then stays where it is, and saving is refused until it can be).
        kept_as: Option<PathBuf>,
        /// The `.bak` copy was valid and is in use.
        recovered_from_backup: bool,
    },
    /// Written by a newer version of the app. Left untouched; defaults are in use and saving is refused.
    Newer {
        /// The version in the file.
        found: u32,
        /// The newest version this build reads.
        supported: u32,
    },
    /// The file could not be read (permissions, a folder in its place). Left alone; saving is refused.
    Unreadable {
        /// The cause.
        reason: String,
    },
    /// The file is older than this build but the chain has no step from `from` (a bug in the app). Left untouched;
    /// saving is refused.
    MissingMigration {
        /// The version with no step.
        from: u32,
    },
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Damaged {
                reason,
                kept_as,
                recovered_from_backup,
            } => {
                write!(f, "The file could not be read ({reason}). ")?;
                f.write_str(if *recovered_from_backup {
                    "The last good copy is in use"
                } else {
                    "Defaults are in use"
                })?;
                match kept_as.as_ref().and_then(|p| p.file_name()) {
                    Some(n) => write!(f, "; the damaged file was kept as {}.", n.to_string_lossy()),
                    None => {
                        f.write_str(". The damaged file could not be set aside and stays as it is.")
                    }
                }
            }
            Self::Newer { found, supported } => write!(
                f,
                "The file was written by a newer version of the app (format {found}, this version reads up to {supported}). \
                 Defaults are in use, the file is left as it is and changes are not saved. Update the app."
            ),
            Self::Unreadable { reason } => write!(
                f,
                "The file could not be opened ({reason}). Defaults are in use and changes are not saved."
            ),
            Self::MissingMigration { from } => {
                write!(
                    f,
                    "The file is format {from} and this version cannot convert it. Defaults are in use and changes are not saved."
                )
            }
        }
    }
}

/// The result of [`VersionedFile::load`]: always a usable value.
#[derive(Debug, Clone, PartialEq)]
pub struct Loaded<T> {
    /// The file's content, or `T::default()` when it was missing or not usable.
    pub value: T,
    /// Why the file was not used as it is, if so.
    pub problem: Option<Problem>,
    /// The version the file had before it was migrated (and rewritten) by this load.
    pub migrated_from: Option<u32>,
}

enum Fail {
    Damaged(String),
    Newer(u32),
    MissingMigration(u32),
}

impl std::fmt::Display for Fail {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Damaged(why) => f.write_str(why),
            Self::Newer(found) => write!(f, "a newer version of the app wrote it (format {found})"),
            Self::MissingMigration(from) => write!(f, "no step converts format {from}"),
        }
    }
}

/// A JSON state file with a `version`: one object, `version` at the top level and the value's fields beside it.
///
/// - **Missing** gives defaults. **Damaged** (not JSON, not an object, wrong shape, too large, a migration failing) gives
///   defaults, or the `.bak` copy when that is valid, and the damaged file is kept as `<name>.corrupt-<time>` (the newest
///   few are kept) with a [`Problem`]. One that can't be moved stays as it is, and nothing is written over it.
/// - **Newer** than this build gives defaults and a [`Problem`]; the file is not touched and [`save`](Self::save) is
///   refused until the app is updated, so a downgrade never destroys data.
/// - **Older** goes through the migration chain (`with_migration(from, step)`, one step per version) in memory; the result
///   is written back once, and the old file is kept as `<name>.v<from>.bak`.
/// - **Saves** are atomic with a backup: the previous good file becomes `<name>.bak` (a damaged one never replaces a
///   good backup), then the new content is written beside it, flushed and renamed over the file. A save never writes over
///   what this app could not use: see [`save`](Self::save).
///
/// `T` is deserialized from the object without its `version` field, so it needs no such field.
pub struct VersionedFile<T> {
    path: PathBuf,
    current: u32,
    migrations: Vec<(u32, Migration)>,
    max_bytes: u64,
    keep_corrupt: usize,
    private: bool,
    restore: bool,
    clock: fn() -> u64,
    /// The last load didn't give this file's content and left the file in its place.
    left_unused: AtomicBool,
    _value: PhantomData<fn() -> T>,
}

impl<T: Serialize + DeserializeOwned + Default> VersionedFile<T> {
    /// A state file at `path` whose current format is `current` (at least 1).
    pub fn new(path: impl Into<PathBuf>, current: u32) -> Self {
        Self {
            path: path.into(),
            current: current.max(FIRST_VERSION),
            migrations: Vec::new(),
            max_bytes: DEFAULT_MAX_BYTES,
            keep_corrupt: DEFAULT_KEEP_CORRUPT,
            private: false,
            restore: true,
            clock: unix_seconds,
            left_unused: AtomicBool::new(false),
            _value: PhantomData,
        }
    }

    /// Adds the step from version `from` to `from + 1`.
    #[must_use]
    pub fn with_migration(mut self, from: u32, step: Migration) -> Self {
        self.migrations.retain(|(v, _)| *v != from);
        self.migrations.push((from, step));
        self
    }

    /// The largest file read (default [`DEFAULT_MAX_BYTES`]).
    #[must_use]
    pub fn max_bytes(mut self, max: u64) -> Self {
        self.max_bytes = max;
        self
    }

    /// How many damaged copies stay beside the file (default [`DEFAULT_KEEP_CORRUPT`]).
    #[must_use]
    pub fn keep_corrupt(mut self, keep: usize) -> Self {
        self.keep_corrupt = keep.max(1);
        self
    }

    /// Writes the file (and its backup) owner-only on Unix, for files that hold anything private.
    #[must_use]
    pub fn private(mut self) -> Self {
        self.private = true;
        self
    }

    /// A damaged file is never replaced by its `.bak` copy: it is moved aside and defaults are used, with nothing written back. For
    /// files where an older copy could be wrong in a way that matters (a list of revoked keys).
    #[must_use]
    pub fn no_restore(mut self) -> Self {
        self.restore = false;
        self
    }

    /// Replaces the clock used to name damaged copies (seconds since the Unix epoch); for tests.
    #[cfg(any(test, feature = "test-support"))]
    #[must_use]
    pub fn with_clock(mut self, clock: fn() -> u64) -> Self {
        self.clock = clock;
        self
    }

    /// The file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The backup of the previous good content: `<file>.bak`.
    pub fn backup_path(&self) -> PathBuf {
        sibling(&self.path, ".bak")
    }

    /// Reads the file. Never fails: every problem gives a value and a [`Problem`] (see the type's rules).
    pub fn load(&self) -> Loaded<T> {
        let loaded = self.look();
        let left = match &loaded.problem {
            None => false,
            Some(Problem::Damaged { kept_as, .. }) => kept_as.is_none(),
            Some(_) => true,
        };
        self.left_unused.store(left, Ordering::SeqCst);
        loaded
    }

    fn look(&self) -> Loaded<T> {
        let bytes = match self.read(&self.path) {
            Ok(None) => {
                return Loaded {
                    value: T::default(),
                    problem: None,
                    migrated_from: None,
                };
            }
            Ok(Some(bytes)) => bytes,
            Err(Read::Large) => {
                return self.damaged(self.too_large());
            }
            Err(Read::Io(reason)) => {
                return self.defaults(Problem::Unreadable { reason });
            }
        };
        match self.parse(&bytes) {
            Ok((value, from)) => {
                if let Some(from) = from {
                    self.persist_migration(&bytes, from, &value);
                }
                Loaded {
                    value,
                    problem: None,
                    migrated_from: from,
                }
            }
            Err(Fail::Newer(found)) => self.defaults(Problem::Newer {
                found,
                supported: self.current,
            }),
            Err(Fail::MissingMigration(from)) => self.defaults(Problem::MissingMigration { from }),
            Err(Fail::Damaged(reason)) => self.damaged(reason),
        }
    }

    /// Writes `value` atomically. It looks at the file each time and decides by what lies there now:
    ///
    /// - nothing: written;
    /// - good: it becomes the backup, then written. Refused when the last [`load`](Self::load) of this object could not use the file and
    ///   left it there: `value` then rests on defaults, not on what the file holds. An object that never loaded replaces it;
    /// - damaged: moved to `<name>.corrupt-<time>`, then written; refused when it can't be moved;
    /// - newer, without a conversion step, or not readable: refused.
    ///
    /// A `value` that is larger than what [`load`](Self::load) reads is refused too: the next start would take the file for a damaged one.
    ///
    /// A refusal is [`EnvError::NewerVersion`] or [`EnvError::ReadOnly`]; it names the file and the next step and changes nothing.
    ///
    /// When the write itself fails after a damaged file was set aside, that copy and the backup are what is left.
    ///
    /// There is no lock against other programs. What is moved or copied is the file as it was at the look, or for a move at the move, so
    /// nothing that this save saw is lost. What another program writes after the look and before the new content is in place is replaced
    /// without a copy. A reader sees the old file, no file for a moment while a damaged one is replaced, or the new one, never half of one.
    pub fn save(&self, value: &T) -> Result<()> {
        let bytes = self.encode(value)?;
        match self.read(&self.path) {
            Ok(None) => {}
            Ok(Some(old)) => match self.parse(&old) {
                Ok(_) if self.left_unused.load(Ordering::SeqCst) => {
                    return Err(self.refused(
                        "it holds content that the app could not use when it last read it. Restart the app to use it, or move the file \
                         away to start fresh"
                            .into(),
                    ));
                }
                Ok(_) => write_atomic(&self.backup_path(), &old, self.private)?,
                Err(Fail::Damaged(why)) => self.make_way(&why)?,
                Err(Fail::Newer(found)) => {
                    return Err(EnvError::NewerVersion {
                        path: self.path.clone(),
                        found,
                        supported: self.current,
                    });
                }
                Err(Fail::MissingMigration(from)) => {
                    return Err(self.refused(format!(
                        "no step converts format {from}; update the app, or move the file away to start fresh"
                    )));
                }
            },
            Err(Read::Large) => self.make_way(&self.too_large())?,
            Err(Read::Io(why)) => {
                return Err(self.refused(format!(
                    "it could not be read ({why}). Check its permissions or move it away, then try again"
                )));
            }
        }
        write_atomic(&self.path, &bytes, self.private)?;
        self.left_unused.store(false, Ordering::SeqCst);
        Ok(())
    }

    fn refused(&self, reason: String) -> EnvError {
        EnvError::ReadOnly {
            path: self.path.clone(),
            reason,
        }
    }

    /// Sets a damaged file aside for a save, or refuses the save.
    fn make_way(&self, why: &str) -> Result<()> {
        self.keep_aside().map(drop).map_err(|e| {
            self.refused(format!(
                "it is damaged ({why}) and could not be set aside ({e}). Close other programs that have it open and check that you may write \
                 in its folder, then try again"
            ))
        })
    }

    fn defaults(&self, problem: Problem) -> Loaded<T> {
        Loaded {
            value: T::default(),
            problem: Some(problem),
            migrated_from: None,
        }
    }

    fn encode(&self, value: &T) -> Result<Vec<u8>> {
        let Value::Object(fields) =
            serde_json::to_value(value).map_err(|e| EnvError::Serialize(e.to_string()))?
        else {
            return Err(EnvError::NotAnObject);
        };
        let mut doc = Map::with_capacity(fields.len() + 1);
        doc.insert("version".into(), self.current.into());
        doc.extend(fields.into_iter().filter(|(k, _)| k != "version"));
        let mut bytes = serde_json::to_vec_pretty(&Value::Object(doc))
            .map_err(|e| EnvError::Serialize(e.to_string()))?;
        bytes.push(b'\n');
        if bytes.len() as u64 > self.max_bytes {
            return Err(self.refused(format!(
                "its new content is {}, and the app could not read it again. Remove something from it and try again",
                self.too_large()
            )));
        }
        Ok(bytes)
    }

    fn read(&self, path: &Path) -> std::result::Result<Option<Vec<u8>>, Read> {
        use std::io::Read as _;
        let file = match std::fs::File::open(path) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            // Windows refuses to open a folder as a file ("access denied"); say what is wrong instead.
            Err(e) => {
                return Err(Read::Io(
                    // conformance: dropped-error — it only chooses the words: the first error is told where this look fails
                    if path.metadata().is_ok_and(|found| found.is_dir()) {
                        "it is not a file".into()
                    } else {
                        e.to_string()
                    },
                ));
            }
        };
        let of = file.metadata().map_err(|e| Read::Io(e.to_string()))?;
        if !of.is_file() {
            return Err(Read::Io("it is not a file".into()));
        }
        let mut bytes = Vec::new();
        // Bounded: the size may change between opening and reading.
        file.take(self.max_bytes + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| Read::Io(e.to_string()))?;
        if bytes.len() as u64 > self.max_bytes {
            Err(Read::Large)
        } else {
            Ok(Some(bytes))
        }
    }

    /// The value in `bytes` and the version it was migrated from, if it was.
    fn parse(&self, bytes: &[u8]) -> std::result::Result<(T, Option<u32>), Fail> {
        let mut doc: Value = serde_json::from_slice(bytes)
            .map_err(|e| Fail::Damaged(format!("not valid JSON: {e}")))?;
        if !doc.is_object() {
            return Err(Fail::Damaged("not a JSON object".into()));
        }
        let found = match doc.get("version") {
            None => FIRST_VERSION,
            Some(v) => v
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .filter(|n| *n >= FIRST_VERSION)
                .ok_or_else(|| Fail::Damaged("the version is not a positive number".into()))?,
        };
        if found > self.current {
            return Err(Fail::Newer(found));
        }
        for from in found..self.current {
            let (_, step) = self
                .migrations
                .iter()
                .find(|(v, _)| *v == from)
                .ok_or(Fail::MissingMigration(from))?;
            doc = step(doc)
                .map_err(|why| Fail::Damaged(format!("converting format {from} failed: {why}")))?;
            if !doc.is_object() {
                return Err(Fail::Damaged(format!(
                    "converting format {from} did not give an object"
                )));
            }
        }
        if let Value::Object(fields) = &mut doc {
            fields.remove("version");
        }
        let value = serde_json::from_value(doc).map_err(|e| Fail::Damaged(e.to_string()))?;
        Ok((value, (found < self.current).then_some(found)))
    }

    /// After a migration: keep the old file as `<name>.v<from>.bak`, then write the new format. Best effort; the value
    /// is already in memory and the next save retries.
    fn persist_migration(&self, old: &[u8], from: u32, value: &T) {
        let keep = sibling(&self.path, &format!(".v{from}.bak"));
        let result = self.encode(value).and_then(|new| {
            write_atomic(&keep, old, self.private)?;
            write_atomic(&self.path, &new, self.private)
        });
        if let Err(e) = result {
            log::warn!("could not save the migrated {}: {e}", self.path.display());
        }
    }

    /// The backup's value; `None` when there is none or this file never uses it.
    fn read_backup(&self) -> std::result::Result<Option<T>, String> {
        if !self.restore {
            return Ok(None);
        }
        match self.read(&self.backup_path()) {
            Ok(None) => Ok(None),
            Ok(Some(bytes)) => match self.parse(&bytes) {
                Ok((value, _)) => Ok(Some(value)),
                Err(why) => Err(why.to_string()),
            },
            Err(Read::Large) => Err(self.too_large()),
            Err(Read::Io(why)) => Err(why),
        }
    }

    fn too_large(&self) -> String {
        format!("larger than {} KB", self.max_bytes / 1024)
    }

    fn damaged(&self, reason: String) -> Loaded<T> {
        let kept_as = match self.keep_aside() {
            Ok(kept) => Some(kept),
            Err(e) => {
                log::warn!(
                    "could not keep the damaged {} aside: {e}",
                    self.path.display()
                );
                None
            }
        };
        let moved = kept_as.is_some();
        let (backup, reason) = match self.read_backup() {
            Ok(backup) => (backup, reason),
            Err(why) => (
                None,
                format!("{reason}; its backup could not be used: {why}"),
            ),
        };
        let problem = |recovered_from_backup| Problem::Damaged {
            reason,
            kept_as,
            recovered_from_backup,
        };
        match backup {
            Some(value) => {
                if moved {
                    let written = self
                        .encode(&value)
                        .and_then(|bytes| write_atomic(&self.path, &bytes, self.private));
                    if let Err(e) = written {
                        log::warn!(
                            "could not restore {} from its backup: {e}",
                            self.path.display()
                        );
                    }
                }
                Loaded {
                    value,
                    problem: Some(problem(true)),
                    migrated_from: None,
                }
            }
            None => Loaded {
                value: T::default(),
                problem: Some(problem(false)),
                migrated_from: None,
            },
        }
    }

    /// Moves the damaged file to `<name>.corrupt-<time>[-n]` and prunes the oldest beyond `keep_corrupt`.
    fn keep_aside(&self) -> std::io::Result<PathBuf> {
        let stamp = (self.clock)();
        // The next free number for this stamp is above every existing one, so a pruned slot is never reused.
        let n = match self.corrupt_copies() {
            Ok(copies) => copies
                .iter()
                .filter(|((s, _), _)| *s == stamp)
                .map(|((_, n), _)| n + 1)
                .max(),
            Err(e) => {
                // Which names are taken is not known, and a rename would replace a copy: this number is this program's own.
                log::warn!(
                    "the kept copies of {} can't be listed: {e}",
                    self.path.display()
                );
                Some(std::process::id())
            }
        };
        let suffix = n.map_or_else(
            || format!(".corrupt-{stamp}"),
            |n| format!(".corrupt-{stamp}-{}", n.max(1)),
        );
        let target = sibling(&self.path, &suffix);
        std::fs::rename(&self.path, &target)?;
        match self.corrupt_copies() {
            Ok(copies) => {
                let excess = copies.len().saturating_sub(self.keep_corrupt);
                // The one kept just now is the newest, whatever its stamp says: a clock that was set back made it look old.
                let others = copies.into_iter().filter(|(_, path)| *path != target);
                for (_, path) in others.take(excess) {
                    remove_left(&path);
                }
            }
            Err(e) => log::warn!(
                "old damaged copies of {} are not pruned, they can't be listed: {e}",
                self.path.display()
            ),
        }
        Ok(target)
    }

    /// The kept damaged copies, oldest first (by stamp, then by the collision number).
    fn corrupt_copies(&self) -> std::io::Result<Vec<((u64, u32), PathBuf)>> {
        let (Some(dir), Some(name)) = (self.path.parent(), self.path.file_name()) else {
            return Ok(Vec::new());
        };
        let prefix = format!("{}.corrupt-", name.to_string_lossy());
        let entries = std::fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
        let mut copies: Vec<_> = entries
            .into_iter()
            .filter_map(|e| {
                let file = e.file_name().to_string_lossy().into_owned();
                let rest = file.strip_prefix(&prefix)?;
                let (stamp, n) = rest.split_once('-').unwrap_or((rest, "0"));
                Some(((stamp.parse().ok()?, n.parse().ok()?), e.path()))
            })
            .collect();
        copies.sort();
        Ok(copies)
    }
}

enum Read {
    Large,
    Io(String),
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut s = path.as_os_str().to_os_string();
    s.push(suffix);
    PathBuf::from(s)
}

fn unix_seconds() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}
