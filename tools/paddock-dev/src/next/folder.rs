//! What the watch over a project keeps on disk: who is watched, and what was said.
//!
//! Two locks. The place is changed by several programs, each for a moment, under `place.lock`. The record belongs to whoever holds `watch.lock`,
//! from the reading to the writing and for as long as it watches, so two watchers never say the same thing.
//!
//! What a file holds decides, the same for both:
//!
//! | The file | The place | The record |
//! |---|---|---|
//! | isn't there | nobody is watched | nothing was said |
//! | is of an older version | goes to `<name>.old`, then as if it weren't there | the same |
//! | is damaged | not known, until somebody asks for the place on purpose; then it goes to `<name>.damaged` | goes there at once, and one waking more may come of it; a second time only the check-in is left |
//! | can't be read or written, or is of a newer version | not known | only the check-in is left |

use devkit_next::{Answer, Asker, CheckIn, Due, Event, Fact, Judged, Place, Process, Record, Unread, due, step};
use paddock_env::{There, there, write_atomic};
use paddock_proc::waiting_lock::LockWait;
use paddock_proc::{Claim, InstanceLock, Presence, ProcessId, StartTime};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

const PLACE: &str = "place.json";
const RECORD: &str = "record.json";
const LOG: &str = "log.txt";
/// A log that is longer goes to `log.txt.old`, over the one before, so both together stay below 1 MiB.
const LONG: u64 = 500 * 1024;
/// More than either file ever holds. A longer one is damaged.
const MOST: u64 = 1024 * 1024;

/// The folder.
#[derive(Debug, Clone)]
pub struct Folder {
    dir: PathBuf,
    machine: Machine,
}

/// What the folder needs of the machine. A test gives its own.
#[derive(Debug, Clone, Copy)]
struct Machine {
    /// Whether a process runs.
    presence: fn(ProcessId) -> Presence,
    /// Writes a file whole or not at all.
    write: fn(&Path, &str) -> Result<(), String>,
    /// How long somebody who looks at a screen waits for another change of the place, which takes a moment.
    person: Duration,
}

/// How long the end of a turn and a pause wait for another change of the place. An idle session has no next one that could repair a lost one.
/// The harness has to let the hook run for longer than this.
pub const HOOK_WAITS: Duration = Duration::from_secs(600);

const REAL: Machine = Machine {
    presence: ProcessId::presence_near,
    write: |path, text| write_atomic(path, text.as_bytes(), true).map_err(|e| e.to_string()),
    person: Duration::from_secs(10),
};

/// What a file holds.
enum Found<T> {
    /// Nothing has its name.
    Missing,
    Is(T),
    /// It can't be used, and nobody else will ever use it.
    Useless(Unread),
    /// Why nobody knows.
    NotKnown(String),
}

/// What came of a look.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing is due.
    Nothing,
    /// This is due, and stands in the record as said. Whoever gets it has to say it.
    Say(Due),
    /// This is due, and nobody may be woken now, for this reason. It is due again at the next look.
    NotNow(Due, String),
}

impl Folder {
    /// The one of the repository that `root` is a checkout of.
    ///
    /// # Errors
    /// Git can't say where its folder is.
    pub fn of(root: &Path) -> Result<Folder, String> {
        use crate::kept_names::{For, Kept};
        let state = crate::git::known_state_dir(For::Kept(Kept::NextWatch), root)?;
        let (dir, machine) = (state.join("next"), REAL);
        Ok(Folder { dir, machine })
    }

    /// Who is watched; `None`: nobody. It changes nothing.
    ///
    /// # Errors
    /// The file can't be used.
    pub fn place(&self) -> Result<Option<Place>, String> {
        match read(&self.dir.join(PLACE), Place::parse) {
            Found::Missing | Found::Useless(Unread::Older) => Ok(None),
            Found::Is(place) => Ok(Some(place)),
            Found::Useless(why) => Err(format!("{PLACE} can't be used: {why}")),
            Found::NotKnown(why) => Err(why),
        }
    }

    /// Changes the place after `event` of `asker`. `say` hears whom it waits for, and `now` is asked when the wait is over: what others told
    /// meanwhile did not happen in the future.
    ///
    /// # Errors
    /// The file or its lock can't be used. Then nothing has changed.
    pub fn change(&self, asker: &Asker, event: Event, now: &dyn Fn() -> i64, say: &mut dyn FnMut(&str)) -> Result<Answer, String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("{} can't be made: {e}", self.dir.display()))?;
        let lock = self.dir.join("place.lock");
        let wait = LockWait::new(&lock, "`./dev next`");
        let wait = match event {
            Event::TurnEnded { .. } | Event::Paused(_) | Event::Failed => wait.at_most(HOOK_WAITS),
            Event::Asked | Event::Here => wait.at_most(self.machine.person),
        };
        let _lock = wait.take(say).map_err(|e| e.to_string())?;
        let mut useless = None;
        let before = match read(&self.dir.join(PLACE), Place::parse) {
            Found::Missing => None,
            Found::Is(place) => Some(place),
            Found::Useless(Unread::Damaged) if event != Event::Here => {
                return Err(format!(
                    "{PLACE} is damaged, so nobody knows which session is watched. Next: `./dev next --here` in the one that should be"
                ));
            }
            Found::Useless(why) => {
                useless = Some(why);
                None
            }
            Found::NotKnown(why) => return Err(why),
        };
        let (mut asker, mut holder) = (asker.clone(), Fact::Is(false));
        if let Some(held) = &before {
            let process = id(held.process);
            // On Linux two programs can read the start of one process a little differently.
            if held.process.pid == asker.process.pid && process.started().is_near(id(asker.process).started()) {
                asker.process = held.process;
            }
            holder = runs((self.machine.presence)(process));
        }
        let (after, answer) = step(before.clone(), holder, &asker, event, now());
        if let Some(after) = after.filter(|a| Some(a) != before.as_ref()) {
            let text = after.render()?;
            // Only whoever gets the place may put the useless file aside, and it comes back when the new one can't be written.
            if let Some(why) = useless {
                self.put_aside(PLACE, why)?;
            }
            if let Err(why) = self.write(PLACE, &text) {
                let back = useless.map_or(Ok(()), |u| std::fs::rename(self.beside(PLACE, u), self.dir.join(PLACE)));
                return Err(match back {
                    Ok(()) => why,
                    Err(e) => format!("{why}, and the old one can't be put back: {e}"),
                });
            }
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

    /// The damaged files that were put aside, until a person takes them away.
    ///
    /// # Errors
    /// One can't be looked at.
    pub fn aside(&self) -> Result<Vec<PathBuf>, String> {
        let mut found = Vec::new();
        for name in [PLACE, RECORD] {
            let path = self.beside(name, Unread::Damaged);
            if is_there(&path)? {
                found.push(path);
            }
        }
        Ok(found)
    }

    /// What was said, for somebody who only looks; `None`: nothing yet. It changes nothing.
    ///
    /// # Errors
    /// The record can't be used.
    pub fn said(&self) -> Result<Option<Record>, String> {
        match read(&self.dir.join(RECORD), Record::parse) {
            Found::Missing | Found::Useless(Unread::Older) => Ok(None),
            Found::Is(record) => Ok(Some(record)),
            Found::Useless(why) => Err(format!("{RECORD} can't be used: {why}")),
            Found::NotKnown(why) => Err(why),
        }
    }

    /// Writes `text` into the log, with the time `now` and this process.
    ///
    /// # Errors
    /// The log can't be written.
    pub fn log(&self, now: i64, text: &str) -> Result<(), String> {
        let path = self.dir.join(LOG);
        let write = || {
            let long = match there(path.symlink_metadata()) {
                There::Yes(file) => file.len() > LONG,
                There::No => false,
                There::NotKnown(e) => return Err(e),
            };
            if long {
                std::fs::rename(&path, self.dir.join(format!("{LOG}.old")))?;
            }
            let at = jiff::Timestamp::from_second(now).map_err(std::io::Error::other)?;
            // One line for each entry, so that the last line is the last entry.
            paddock_env::append_line(&path, format!("{at} [{}] {}", std::process::id(), text.replace('\n', " | ")))
        };
        write().map_err(|e| format!("{LOG} can't be written: {e}"))
    }

    /// The last line of the log, or the last one that the process `by` wrote; `None`: there is none.
    ///
    /// # Errors
    /// The log can't be read.
    pub fn last_line(&self, by: Option<Process>) -> Result<Option<String>, String> {
        let by = by.map_or(String::new(), |p| format!(" [{}] ", p.pid));
        last_line(&self.dir.join(LOG), &by)
    }

    /// The last line that the hook of any window here said in an error; `None`: there is none.
    ///
    /// # Errors
    /// The file can't be read.
    pub fn heard(&self) -> Result<Option<String>, String> {
        last_line(&self.dir.join("hook.err"), "")
    }

    /// Whether something was written to `other`, and no hook has begun here since.
    ///
    /// # Errors
    /// The system doesn't say when one of the two was written.
    pub fn nothing_heard_since(&self, other: &Path) -> Result<bool, String> {
        let written = |path: &Path| match there(path.metadata()) {
            There::Yes(file) => file.modified().map(Some),
            There::No => Ok(None),
            There::NotKnown(e) => Err(e),
        };
        let written = |path: &Path| written(path).map_err(|e| format!("when {} was written: {e}", path.display()));
        let (heard, other) = (written(&self.dir.join("hook.err"))?, written(other)?);
        Ok(other.is_some() && heard <= other)
    }

    /// Where the file `name` goes that can't be used. The next one takes its place, so there is never more than one of each.
    fn beside(&self, name: &str, why: Unread) -> PathBuf {
        let end = if why == Unread::Older { "old" } else { "damaged" };
        self.dir.join(format!("{name}.{end}"))
    }

    fn put_aside(&self, name: &str, why: Unread) -> Result<(), String> {
        let moved = std::fs::rename(self.dir.join(name), self.beside(name, why));
        moved.map_err(|e| format!("{name}: {why}, and it can't be put aside: {e}"))
    }

    /// The record, and what there is to say about it. Only for the holder of `watch.lock`.
    fn record(&self) -> Result<(Record, Option<String>), String> {
        let why = match read(&self.dir.join(RECORD), Record::parse) {
            Found::Missing => return Ok((Record::default(), None)),
            Found::Is(record) => return Ok((record, None)),
            Found::NotKnown(why) => return Err(why),
            Found::Useless(why) => why,
        };
        let aside = self.beside(RECORD, why);
        if why == Unread::Damaged && is_there(&aside)? {
            return Err(format!(
                "{RECORD} is damaged for the second time, so only the check-in is left. Next: look at both, then remove it and {}",
                aside.display()
            ));
        }
        self.put_aside(RECORD, why)?;
        let said = format!(
            "{RECORD}: {why}. It is now {}, and what was said before may be said once more",
            aside.display()
        );
        Ok((Record::default(), Some(said)))
    }

    fn write(&self, name: &str, text: &str) -> Result<(), String> {
        (self.machine.write)(&self.dir.join(name), text).map_err(|e| format!("{name} can't be written: {e}"))
    }
}

/// The right to say something.
#[derive(Debug)]
pub struct Watch<'a> {
    folder: &'a Folder,
    _lock: InstanceLock,
}

impl Watch<'_> {
    /// What came of a look, for a watcher that began at `began`, and what is wrong with the record.
    ///
    /// `may` says whether the session may be woken now, else why not. It is asked only when something is due, and before anything stands in the
    /// record as said.
    ///
    /// When the record can't be read or written, nobody knows what was said: only the check-in is left, counted from `began`.
    pub fn look(
        &self,
        judged: &Judged,
        every: CheckIn,
        began: i64,
        now: i64,
        may: &dyn Fn() -> Result<(), String>,
    ) -> (Outcome, Option<String>) {
        let outcome = |due: Due| match may_say(&due, may) {
            None => Outcome::Nothing,
            Some(Ok(())) => Outcome::Say(due),
            Some(Err(why)) => Outcome::NotNow(due, why),
        };
        let said = self.folder.record().and_then(|(before, wrong)| {
            let (due, after) = due(judged, Some(before.clone()), every, began, now);
            let outcome = outcome(due);
            let after = match &outcome {
                Outcome::Say(due) => after.map(|r| r.woke(due, now)),
                Outcome::Nothing | Outcome::NotNow(..) => after,
            };
            if let Some(after) = after.filter(|a| *a != before) {
                self.folder.write(RECORD, &after.render()?)?;
            }
            Ok((outcome, wrong))
        });
        said.unwrap_or_else(|why| (outcome(due(judged, None, every, began, now).0), Some(why)))
    }

    /// Notes that the session is woken at `now` only so that the watch goes on.
    ///
    /// # Errors
    /// The record can't be read or written.
    pub fn renewed(&self, now: i64) -> Result<(), String> {
        let (record, _) = self.folder.record()?;
        self.folder.write(RECORD, &record.renewed(now).render()?)
    }
}

/// The answer to the question whether the session may be woken; `None`: nothing is due, so nobody asks.
fn may_say(due: &Due, may: &dyn Fn() -> Result<(), String>) -> Option<Result<(), String>> {
    (!due.is_empty()).then(may)
}

/// Whether the process that holds the place runs. Only a certain end frees the place.
fn runs(holder: Presence) -> Fact<bool> {
    match holder {
        Presence::Running => Fact::Is(true),
        Presence::Gone => Fact::Is(false),
        Presence::Unknown => Fact::NotKnown("the system doesn't say whether the watched session still runs"),
    }
}

/// The last line with `part` in the file at `path` that begins a message; `None`: there is none. Only the end of the file is read.
///
/// A shell that is stopped repeats over several lines what it was running, and the last one may be a bracket. Every message
/// here has a colon in its first line, and that text hardly ever. When no line has one, the last one with a letter counts.
///
/// # Errors
/// It can't be read.
pub fn last_line(path: &Path, part: &str) -> Result<Option<String>, String> {
    use std::io::{Seek, SeekFrom};
    const END: u64 = 8 * 1024;
    let read = || {
        let mut file = match there(std::fs::File::open(path)) {
            There::Yes(file) => file,
            There::No => return Ok(None),
            There::NotKnown(e) => return Err(e),
        };
        let long = file.metadata()?.len();
        file.seek(SeekFrom::Start(long.saturating_sub(END)))?;
        let mut bytes = Vec::new();
        file.take(END).read_to_end(&mut bytes)?;
        let text = String::from_utf8_lossy(&bytes);
        let lines = || text.lines().filter(|l| l.contains(part) && l.contains(char::is_alphabetic));
        let begins = |l: &&str| !l.starts_with(char::is_whitespace) && l.contains(':');
        Ok(lines().rfind(begins).or_else(|| lines().next_back()).map(str::to_string))
    };
    read().map_err(|e| format!("{} can't be read: {e}", path.display()))
}

fn is_there(path: &Path) -> Result<bool, String> {
    match there(path.symlink_metadata()) {
        There::Yes(_) => Ok(true),
        There::No => Ok(false),
        There::NotKnown(e) => Err(format!("{} can't be looked at: {e}", path.display())),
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
        return Found::Useless(Unread::Damaged);
    }
    // Other bytes make no sense to the parser either.
    match parse(&String::from_utf8_lossy(&bytes)) {
        Ok(it) => Found::Is(it),
        Err(newer @ Unread::Newer) => not_known(&newer),
        Err(why) => Found::Useless(why),
    }
}

/// Whether `process` runs.
pub fn runs_now(process: Process) -> Fact<bool> {
    match id(process).presence_near() {
        Presence::Running => Fact::Is(true),
        Presence::Gone => Fact::Is(false),
        Presence::Unknown => Fact::NotKnown("the system doesn't say whether it runs"),
    }
}

/// The process as the system's functions want it.
fn id(process: Process) -> ProcessId {
    ProcessId::new(process.pid, StartTime::from_micros(process.started))
}

#[cfg(test)]
#[path = "folder_tests.rs"]
mod tests;
