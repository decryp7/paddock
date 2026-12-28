//! What the watch over a project keeps on disk: who is watched, and what was said.
//!
//! Two locks. The place is changed by several programs, each for a moment, under `place.lock`. The record belongs to whoever holds `watch.lock`,
//! from the reading to the writing and for as long as it watches, so two watchers never say the same thing.
//!
//! A file that isn't there is a fresh one. A damaged one is put aside as `<name>.damaged`, and [`Folder::aside`] names it until somebody has
//! taken it away. One that can't be read, or that another version wrote, stays as it is, and nothing is taken for known.

use devkit_next::{Answer, Asker, CheckIn, Due, Event, Fact, Judged, Place, Process, Record, Unread, due, step};
use paddock_env::{There, there, write_atomic};
use paddock_proc::waiting_lock::LockWait;
use paddock_proc::{Claim, InstanceLock, Presence, ProcessId, StartTime};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

const PLACE: &str = "place.json";
const RECORD: &str = "record.json";
/// More than either file ever holds. A longer one is damaged.
const MOST: u64 = 1024 * 1024;
/// How long a change of the place waits for another one. Each takes a moment.
const WAIT: Duration = Duration::from_secs(10);

/// The folder.
#[derive(Debug, Clone)]
pub struct Folder {
    dir: PathBuf,
}

/// What a file holds.
enum Found<T> {
    /// Nothing has its name.
    Missing,
    Is(T),
    Damaged,
    /// Why nobody knows.
    NotKnown(String),
}

impl Folder {
    /// The one of the repository that `root` is a checkout of.
    pub fn of(root: &Path) -> Folder {
        use crate::kept_names::{For, Kept};
        let dir = crate::git::state_dir(For::Kept(Kept::NextWatch), root).join("next");
        Folder { dir }
    }

    /// Who is watched; `None`: nobody. It changes nothing.
    ///
    /// # Errors
    /// The file can't be used.
    pub fn place(&self) -> Result<Option<Place>, String> {
        match read(&self.dir.join(PLACE), Place::parse) {
            Found::Missing => Ok(None),
            Found::Is(place) => Ok(Some(place)),
            Found::Damaged => Err(format!("{PLACE}: {}", Unread::Damaged)),
            Found::NotKnown(why) => Err(why),
        }
    }

    /// Changes the place after `event` of `asker`.
    ///
    /// # Errors
    /// The file or its lock can't be used. Then nothing has changed.
    pub fn change(&self, asker: &Asker, event: Event, now: i64) -> Result<Answer, String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("{} can't be made: {e}", self.dir.display()))?;
        let lock = self.dir.join("place.lock");
        let wait = LockWait::new(&lock, "`./dev next`").at_most(WAIT);
        let _lock = wait.take(&mut |_| ()).map_err(|e| e.to_string())?;
        let before = self.whole(PLACE, Place::parse)?;
        let (mut asker, mut runs) = (asker.clone(), Fact::Is(false));
        if let Some(held) = &before {
            let holder = id(held.process);
            // On Linux two programs can read the start of one process a little differently.
            if held.process.pid == asker.process.pid && holder.started().is_near(id(asker.process).started()) {
                asker.process = held.process;
            }
            runs = match holder.presence_near() {
                Presence::Running => Fact::Is(true),
                Presence::Gone => Fact::Is(false),
                Presence::Unknown => Fact::NotKnown("the system doesn't say whether the watched session still runs"),
            };
        }
        let (after, answer) = step(before.clone(), runs, &asker, event, now);
        if let Some(after) = after.filter(|a| Some(a) != before.as_ref()) {
            self.write(PLACE, &after.render()?)?;
        }
        Ok(answer)
    }

    /// The right to say something, for as long as it is held; `None`: another watcher has it.
    ///
    /// # Errors
    /// Nobody can tell who has it.
    pub fn watch(&self) -> Result<Option<Watch<'_>>, String> {
        match InstanceLock::claim(&self.dir.join("watch.lock")).map_err(|e| e.to_string())? {
            Claim::Acquired(lock) => Ok(Some(Watch { folder: self, _lock: lock })),
            Claim::Held => Ok(None),
            Claim::Unsupported => Err(format!("{} is on a disk that knows no locks", self.dir.display())),
        }
    }

    /// The damaged files that were put aside.
    ///
    /// # Errors
    /// One can't be looked at.
    pub fn aside(&self) -> Result<Vec<PathBuf>, String> {
        let mut found = Vec::new();
        for name in [PLACE, RECORD] {
            let path = self.damaged(name);
            match there(path.symlink_metadata()) {
                There::Yes(_) => found.push(path),
                There::No => {}
                There::NotKnown(e) => return Err(format!("{} can't be looked at: {e}", path.display())),
            }
        }
        Ok(found)
    }

    /// Where the damaged file `name` goes. The next one takes its place, so there is never more than one of each.
    fn damaged(&self, name: &str) -> PathBuf {
        self.dir.join(format!("{name}.damaged"))
    }

    /// The file `name`; a missing one, and a damaged one, which is put aside, are `None`. Only for the holder of its lock.
    fn whole<T>(&self, name: &str, parse: fn(&str) -> Result<T, Unread>) -> Result<Option<T>, String> {
        let path = self.dir.join(name);
        match read(&path, parse) {
            Found::Missing => Ok(None),
            Found::Is(it) => Ok(Some(it)),
            Found::Damaged => {
                let moved = std::fs::rename(&path, self.damaged(name));
                moved.map_err(|e| format!("{name} is damaged and can't be put aside: {e}"))?;
                Ok(None)
            }
            Found::NotKnown(why) => Err(why),
        }
    }

    fn write(&self, name: &str, text: &str) -> Result<(), String> {
        write_atomic(&self.dir.join(name), text.as_bytes(), true).map_err(|e| format!("{name} can't be written: {e}"))
    }
}

/// The right to say something.
#[derive(Debug)]
pub struct Watch<'a> {
    folder: &'a Folder,
    _lock: InstanceLock,
}

impl Watch<'_> {
    /// What is due after a look, for a watcher that began at `began`. It stands in the record already as said, so whoever gets it has to say it.
    ///
    /// When the record can't be read or written, nobody knows what was said: only the check-in is left, counted from `began`, and the text says
    /// why.
    pub fn look(&self, judged: &Judged, every: CheckIn, began: i64, now: i64) -> (Due, Option<String>) {
        let kept = self.folder.whole(RECORD, Record::parse).map(Option::unwrap_or_default);
        let said = kept.and_then(|before| {
            let (due, after) = due(judged, Some(before.clone()), every, began, now);
            if let Some(after) = after.filter(|a| *a != before) {
                self.folder.write(RECORD, &after.render()?)?;
            }
            Ok(due)
        });
        match said {
            Ok(due) => (due, None),
            Err(why) => (due(judged, None, every, began, now).0, Some(why)),
        }
    }
}

fn read<T>(path: &Path, parse: fn(&str) -> Result<T, Unread>) -> Found<T> {
    let not_known = |why: &dyn std::fmt::Display| Found::NotKnown(format!("{} can't be used: {why}", path.display()));
    let file = match there(std::fs::File::open(path)) {
        There::Yes(file) => file,
        There::No => return Found::Missing,
        There::NotKnown(e) => return not_known(&e),
    };
    let mut bytes = Vec::new();
    if let Err(e) = file.take(MOST + 1).read_to_end(&mut bytes) {
        return not_known(&e);
    }
    if bytes.len() as u64 > MOST {
        return Found::Damaged;
    }
    // Other bytes make no sense to the parser either.
    match parse(&String::from_utf8_lossy(&bytes)) {
        Ok(it) => Found::Is(it),
        Err(Unread::Damaged) => Found::Damaged,
        Err(other @ Unread::Other) => not_known(&other),
    }
}

/// The process as the system's functions want it.
fn id(process: Process) -> ProcessId {
    ProcessId::new(process.pid, StartTime::from_micros(process.started))
}

#[cfg(test)]
#[path = "folder_tests.rs"]
mod tests;
