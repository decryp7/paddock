//! The owner map: which agent may write in which locked worktree (ADR 0083 §1, D9).
//!
//! It lives in `<git-common-dir>/paddock-worktree-owners.json` (ADR 0083 §1). Every update is a read-check-write under an exclusive lock on the
//! sidecar `paddock-worktree-owners.lock` and the write is atomic (temp file, then rename), so two agents claiming at once cannot both win.
//! Who holds the lock stands beside it, as for every lock of [`paddock_proc::waiting_lock`].
//! The `./dev worktree` commands and the guard hook (RT-7) use this one module, so the format has one writer.
//!
//! A missing file is an empty map. A file that cannot be read as a map is an error, never an empty map: falling back to
//! "nobody owns anything" would let the next claim take over a worktree that an agent holds.

use super::note::{identity_text, parse_session};
use paddock_proc::ProcessId;
use paddock_proc::waiting_lock::{LockWait, NotTaken};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::fmt;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The format version written to the file.
pub const VERSION: u64 = 1;

/// Who holds a worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// The Claude Code `agent_id` (or any id the caller passes) that claimed it.
    pub agent_id: String,
    /// The agent's type (`implementer`, `reviewer`, ...), or empty when unknown.
    pub agent_type: String,
    /// When it was claimed, `YYYY-MM-DDTHH:MM:SSZ`.
    pub claimed: String,
}

/// What [`OwnerMap::claim`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Claim {
    /// The worktree had no owner; the caller now has it.
    Granted,
    /// The caller already had it.
    Already,
    /// Another agent has it.
    Held(Entry),
}

/// Worktree path to its owner.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnerMap {
    entries: BTreeMap<String, Entry>,
    /// Paths an `add` is making right now, with the program that makes it. `add` reserves the path under the lock, makes
    /// the worktree without it, then confirms; the reservation of a program that is gone is a crashed `add` and is ignored. However long
    /// an `add` takes, its reservation holds.
    pending: BTreeMap<String, ProcessId>,
}

/// Two paths name one worktree: equal, ignoring case where the file system does (macOS, Windows).
pub fn same_path(a: &str, b: &str) -> bool {
    if cfg!(any(target_os = "macos", windows)) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

impl OwnerMap {
    fn key_of(&self, path: &str) -> Option<String> {
        self.entries.keys().find(|k| same_path(k, path)).cloned()
    }

    /// The owner of `path`, if any.
    pub fn get(&self, path: &str) -> Option<&Entry> {
        self.entries.iter().find(|(k, _)| same_path(k, path)).map(|(_, e)| e)
    }

    /// Binds `path` to `agent_id` unless another agent holds it. The same agent claiming again changes nothing.
    pub fn claim(&mut self, path: &str, agent_id: &str, agent_type: &str, claimed: &str) -> Claim {
        match self.get(path) {
            Some(e) if e.agent_id == agent_id => Claim::Already,
            Some(e) => Claim::Held(e.clone()),
            None => {
                self.entries.insert(
                    path.to_string(),
                    Entry {
                        agent_id: agent_id.to_string(),
                        agent_type: agent_type.to_string(),
                        claimed: claimed.to_string(),
                    },
                );
                Claim::Granted
            }
        }
    }

    /// The program that holds a live reservation for `path`: it is not proven gone.
    pub fn pending_by(&self, path: &str) -> Option<ProcessId> {
        let mut of_path = self.pending.iter().filter(|(k, _)| same_path(k, path));
        of_path.find_map(|(_, by)| (!by.has_ended()).then_some(*by))
    }

    /// Every live reservation.
    pub fn pending_paths(&self) -> Vec<String> {
        let by: Vec<ProcessId> = self.pending.values().copied().collect();
        let ended = paddock_proc::ended_among(&by);
        let live = self.pending.iter().filter(|(_, by)| !ended.contains(by));
        live.map(|(path, _)| path.clone()).collect()
    }

    /// Reserves `path` for the `add` that the program `by` runs; `false` when another reservation is alive.
    pub fn reserve(&mut self, path: &str, by: ProcessId) -> bool {
        if self.pending_by(path).is_some() {
            return false;
        }
        self.pending.retain(|k, _| !same_path(k, path));
        self.pending.insert(path.to_string(), by);
        true
    }

    /// Ends a reservation (the worktree was made, or git failed).
    pub fn unreserve(&mut self, path: &str) {
        self.pending.retain(|k, _| !same_path(k, path));
    }

    /// Forgets `path`; returns who held it.
    pub fn remove(&mut self, path: &str) -> Option<Entry> {
        let key = self.key_of(path)?;
        self.entries.remove(&key)
    }

    /// Every entry, ordered by path.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Entry)> {
        self.entries.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// How many worktrees have an owner.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// No worktree has an owner.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn to_json(&self) -> Value {
        let mut owners = Map::new();
        for (k, e) in &self.entries {
            owners.insert(
                k.clone(),
                json!({"agent_id": e.agent_id, "agent_type": e.agent_type, "claimed": e.claimed}),
            );
        }
        let pending: Map<String, Value> = self.pending.iter().map(|(k, by)| (k.clone(), json!(identity_text(*by)))).collect();
        json!({"version": VERSION, "owners": Value::Object(owners), "pending": Value::Object(pending)})
    }

    fn from_json(v: &Value) -> Result<OwnerMap, String> {
        let version = v.get("version").and_then(Value::as_u64).ok_or("no `version`")?;
        if version != VERSION {
            return Err(format!("version {version}, this tool reads version {VERSION}"));
        }
        let owners = v.get("owners").and_then(Value::as_object).ok_or("no `owners` object")?;
        let mut entries = BTreeMap::new();
        for (path, e) in owners {
            let text = |k: &str| e.get(k).and_then(Value::as_str).map(str::to_string);
            let agent_id = text("agent_id")
                .filter(|s| !s.is_empty())
                .ok_or_else(|| format!("`{path}` has no agent_id"))?;
            entries.insert(
                path.clone(),
                Entry {
                    agent_id,
                    agent_type: text("agent_type").unwrap_or_default(),
                    claimed: text("claimed").unwrap_or_default(),
                },
            );
        }
        // A bare number is a reservation of a tool before 2026-12-27, which counted for 10 minutes. While old and
        // new tools run side by side, each drops the other's reservations when it writes; then only git stops two `add` of one path.
        let by = |v: &Value| parse_session(v.as_str()?);
        let pending = v
            .get("pending")
            .and_then(Value::as_object)
            .map(|o| o.iter().filter_map(|(k, v)| Some((k.clone(), by(v)?))).collect())
            .unwrap_or_default();
        Ok(OwnerMap { entries, pending })
    }
}

/// Why the owner map could not be read or updated.
#[derive(Debug)]
pub enum OwnerError {
    /// A file operation failed.
    Io(String, std::io::Error),
    /// The file is not a valid map; it is left untouched.
    Corrupt(PathBuf, String),
    /// The lock was not taken.
    Lock(NotTaken),
}

impl fmt::Display for OwnerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OwnerError::Io(what, e) => write!(f, "{what}: {e}."),
            OwnerError::Corrupt(p, why) => write!(
                f,
                "The owner map {} is not valid ({why}); it was not changed. Move it aside after checking which agents hold which worktree, then claim again.",
                p.display()
            ),
            OwnerError::Lock(why) => write!(f, "{why}."),
        }
    }
}

impl std::error::Error for OwnerError {}

/// The owner map of one repository.
#[derive(Debug, Clone)]
pub struct OwnerStore {
    dir: PathBuf,
    at_most: Option<Duration>,
}

impl OwnerStore {
    /// The store beside the files of `<common_dir>`.
    pub fn open(common_dir: &Path) -> OwnerStore {
        OwnerStore {
            dir: common_dir.to_path_buf(),
            at_most: None,
        }
    }

    /// The same store that waits at most `wait` for the lock (tests).
    pub fn with_wait(mut self, wait: Duration) -> OwnerStore {
        self.at_most = Some(wait);
        self
    }

    /// The map file.
    pub fn file(&self) -> PathBuf {
        self.dir.join("paddock-worktree-owners.json")
    }

    fn lock_file(&self) -> PathBuf {
        self.dir.join("paddock-worktree-owners.lock")
    }

    /// The map as of now (no lock: the writer replaces the file atomically).
    pub fn read(&self) -> Result<OwnerMap, OwnerError> {
        let path = self.file();
        let mut text = String::new();
        match File::open(&path) {
            Ok(mut f) => {
                f.read_to_string(&mut text)
                    .map_err(|e| OwnerError::Io(format!("Reading {}", path.display()), e))?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(OwnerMap::default()),
            Err(e) => return Err(OwnerError::Io(format!("Opening {}", path.display()), e)),
        }
        let v: Value = serde_json::from_str(&text).map_err(|e| OwnerError::Corrupt(path.clone(), e.to_string()))?;
        OwnerMap::from_json(&v).map_err(|why| OwnerError::Corrupt(path, why))
    }

    /// Forgets the removed worktree `key`. The removal has happened, so a map that can't be updated is the `::warning::` line to print.
    pub fn forget(&self, key: &str) -> Option<String> {
        self.update(|m| m.remove(key)).err().map(|e| {
            format!("::warning::the worktree {key} was removed but its owner-map entry could not be dropped ({e}); `./dev worktree list` shows it until the map is repaired")
        })
    }

    /// Read, change and write the map under the exclusive lock. The file is written only when `f` changed the map.
    pub fn update<T>(&self, f: impl FnOnce(&mut OwnerMap) -> T) -> Result<T, OwnerError> {
        self.update_as("update", f)
    }

    /// Like [`OwnerStore::update`]; `what` names the caller to those who wait for the lock.
    pub fn update_as<T>(&self, what: &str, f: impl FnOnce(&mut OwnerMap) -> T) -> Result<T, OwnerError> {
        let lock_path = self.lock_file();
        crate::safe_remove::only_a_tests_own(&lock_path)
            .map_err(|why| OwnerError::Io(format!("Opening {}", lock_path.display()), std::io::Error::other(why)))?;
        let _lock = LockWait::new(&lock_path, what)
            .at_most(self.at_most)
            .take(&mut |line| eprintln!("worktree: {line}"))
            .map_err(OwnerError::Lock)?;
        let before = self.read()?;
        let mut map = before.clone();
        let out = f(&mut map);
        if map != before {
            self.write(&map)?;
        }
        Ok(out)
    }

    fn write(&self, map: &OwnerMap) -> Result<(), OwnerError> {
        paddock_env::write_atomic(&self.file(), format!("{:#}\n", map.to_json()).as_bytes(), false)
            .map_err(|e| OwnerError::Io(format!("Replacing {}", self.file().display()), e.into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, OwnerStore) {
        let d = tempfile::tempdir().unwrap();
        let s = OwnerStore::open(d.path());
        (d, s)
    }

    #[test]
    fn claim_grants_once_and_refuses_another_agent() {
        let mut m = OwnerMap::default();
        assert_eq!(m.claim("/w/a", "A", "implementer", "t"), Claim::Granted);
        assert_eq!(m.claim("/w/a", "A", "implementer", "t2"), Claim::Already);
        match m.claim("/w/a", "B", "implementer", "t3") {
            Claim::Held(e) => assert_eq!((e.agent_id.as_str(), e.claimed.as_str()), ("A", "t")),
            other => panic!("{other:?}"),
        }
        assert_eq!(m.len(), 1);
        assert!(m.remove("/w/a").is_some());
        assert!(m.is_empty());
        assert_eq!(m.claim("/w/a", "B", "", "t4"), Claim::Granted);
    }

    #[test]
    fn a_missing_file_is_an_empty_map_and_an_update_round_trips() {
        let (_d, s) = store();
        assert!(s.read().unwrap().is_empty());
        assert_eq!(
            s.update(|m| m.claim("/w/a", "A", "reviewer", "2026-11-10T00:00:00Z")).unwrap(),
            Claim::Granted
        );
        let m = s.read().unwrap();
        let e = m.get("/w/a").unwrap();
        assert_eq!(
            (e.agent_id.as_str(), e.agent_type.as_str(), e.claimed.as_str()),
            ("A", "reviewer", "2026-11-10T00:00:00Z")
        );
        let v: Value = serde_json::from_str(&std::fs::read_to_string(s.file()).unwrap()).unwrap();
        assert_eq!(v["version"], VERSION);
    }

    #[test]
    fn an_update_that_changes_nothing_writes_nothing() {
        let (_d, s) = store();
        s.update(|_| ()).unwrap();
        assert!(!s.file().try_exists().unwrap());
    }

    #[test]
    fn a_corrupt_or_foreign_file_is_an_error_and_is_left_alone() {
        for text in [
            "not json",
            "{}",
            r#"{"version":9,"owners":{}}"#,
            r#"{"version":1,"owners":{"/w":{}}}"#,
        ] {
            let (_d, s) = store();
            std::fs::write(s.file(), text).unwrap();
            assert!(matches!(s.read(), Err(OwnerError::Corrupt(..))), "{text}");
            assert!(s.update(|m| m.claim("/w", "A", "", "t")).is_err(), "{text}");
            assert_eq!(std::fs::read_to_string(s.file()).unwrap(), text);
        }
    }

    #[test]
    fn threads_claiming_one_path_give_exactly_one_winner() {
        let (_d, s) = store();
        for round in 0..10 {
            let path = format!("/w/{round}");
            let wins: usize = std::thread::scope(|sc| {
                let handles: Vec<_> = (0..6)
                    .map(|i| {
                        let (s, path) = (s.clone(), path.clone());
                        sc.spawn(move || s.update(|m| m.claim(&path, &format!("agent-{i}"), "", "t")))
                    })
                    .collect();
                handles
                    .into_iter()
                    // The error is told by this thread: a panic in the other one says only that there was one.
                    .map(|h| {
                        let claimed = h.join().expect("the thread itself does not panic");
                        claimed.unwrap_or_else(|why| panic!("round {round}: a claim failed: {why}"))
                    })
                    .filter(|c| *c == Claim::Granted)
                    .count()
            });
            assert_eq!(wins, 1, "round {round}");
        }
        assert_eq!(s.read().unwrap().len(), 10);
    }

    #[test]
    fn a_reservation_blocks_a_second_one_until_it_ends_or_its_program_is_gone() {
        let me = ProcessId::of(std::process::id()).unwrap();
        // This program's number, handed on: the one that had it before is gone.
        let gone = parse_session(&format!("{}@1", me.pid())).unwrap();
        let mut m = OwnerMap::default();
        assert!(m.reserve("/w/a", me));
        assert!(m.pending_by("/w/a").is_some());
        assert!(!m.reserve("/w/a", me));
        m.unreserve("/w/a");
        assert!(m.reserve("/w/a", gone), "nobody has it any more");
        assert!(!m.pending_by("/w/a").is_some(), "a crashed add");
        assert!(m.reserve("/w/b", me));
        assert_eq!(m.pending_paths(), ["/w/b"]);
        assert!(m.reserve("/w/a", me));
    }

    #[test]
    fn a_reservation_survives_a_round_trip_and_an_old_file_without_one_still_reads() {
        let (_d, s) = store();
        let me = ProcessId::of(std::process::id()).unwrap();
        s.update(|m| m.reserve("/w/a", me)).unwrap();
        assert!(s.read().unwrap().pending_by("/w/a").is_some());
        std::fs::write(s.file(), r#"{"version":1,"owners":{},"pending":{"/w/a":5}}"#).unwrap();
        assert!(!s.read().unwrap().pending_by("/w/a").is_some(), "an older tool's");
        std::fs::write(s.file(), r#"{"version":1,"owners":{}}"#).unwrap();
        assert!(s.read().unwrap().is_empty());
    }

    /// Whoever waits reads the name of the update that runs, and the name goes with it, also when the change panics.
    #[test]
    fn an_update_that_cannot_have_the_lock_names_the_one_that_has_it_and_never_says_hung() {
        let (_d, s) = store();
        let late = s.clone().with_wait(Duration::ZERO);
        let err = s.update_as("worktree add (confirm)", |_| late.update(|_| ()).unwrap_err()).unwrap();
        assert!(matches!(err, OwnerError::Lock(NotTaken::Held { .. })), "{err:?}");
        let text = err.to_string();
        let me = format!("pid {} (`worktree add (confirm)`)", std::process::id());
        assert!(text.contains(&me) && !text.contains("hung"), "{text}");
        let note = paddock_proc::waiting_lock::note_file(&s.lock_file());
        assert!(!note.try_exists().unwrap(), "removed when the update returned");
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = s.update_as("worktree add", |_| -> () { panic!("the closure fails") });
        }));
        assert!(panicked.is_err());
        assert!(!note.try_exists().unwrap(), "removed on the way out of a panic too");
        assert!(late.update(|_| ()).is_ok(), "and the lock was released");
    }

    #[test]
    fn paths_compare_like_the_file_system() {
        assert!(same_path("/a/b", "/a/b"));
        assert_eq!(same_path("/a/B", "/a/b"), cfg!(any(target_os = "macos", windows)));
    }
}
