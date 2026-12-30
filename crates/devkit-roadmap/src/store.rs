//! The folder: one lock around read, change, check, replace and commit; then the push.
//!
//! The folder lies in a git repository (its own, or a folder of the project). The lock is a file in that repository's git folder, so
//! two writers in two processes take turns whatever they are. The last committed version is the good one: a broken hand edit or a file
//! that was cut is judged against it, and a view then shows it.

use crate::beside::Merge;
use crate::cards::LongNotes;
use crate::entry::Entry;
use crate::format::{Problem, parse, render};
use crate::landing_times::{BY_COMMAND, HAND_EDIT};
use crate::merges;
use crate::roadmap::{Refusal, Roadmap};
use crate::settings::Settings;
use crate::sight::{Seen, Text};
use crate::time::Now;
use paddock_env::{There, there};
use paddock_proc::waiting_lock::{LockWait, NamedLock, NotTaken};
use paddock_proc::{Limits, Outcome, Output};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::Duration;

/// The open entries.
pub const OPEN_FILE: &str = "roadmap.toml";
/// The finished entries.
pub const DONE_FILE: &str = "roadmap-done.toml";
/// The settings; it may be missing.
pub const SETTINGS_FILE: &str = "settings.toml";
/// The merges that landings made; it may be missing.
pub const MERGES_FILE: &str = "roadmap-landings.toml";
/// The folder of the long texts, one `<number>.md` for an entry.
pub const NOTES_FOLDER: &str = "notes";

/// The biggest text that is searched, in bytes.
const LONGEST_NOTE: u64 = 8 << 20;

/// git's own limit for a server that has stopped talking: not one byte in 60 s. It counts bytes, so a slow push goes on. The watch over the
/// program does not see it: git's http helper asks the silent socket again and again and uses a little processor time for that, which held a
/// push for 901 s.
const SILENT_SERVER: [&str; 4] = ["-c", "http.lowSpeedLimit=1", "-c", "http.lowSpeedTime=60"];

/// Why a command did not do its work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The change breaks a rule; nothing was written.
    Refused(Refusal),
    /// A file is broken; nothing was written.
    Broken(Problem),
    /// Another writer held the folder for too long.
    Busy(String),
    /// The folder, a file or git failed.
    Failed(Refusal),
}

impl From<Refusal> for Error {
    fn from(r: Refusal) -> Error {
        Error::Refused(r)
    }
}

impl From<Problem> for Error {
    fn from(p: Problem) -> Error {
        Error::Broken(p)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Refused(r) | Error::Failed(r) => write!(f, "{r}"),
            Error::Broken(p) => write!(f, "{p} Nothing was written."),
            Error::Busy(who) => write!(f, "{who}. Nothing was written; run the command again."),
        }
    }
}

impl std::error::Error for Error {}

fn failed(why: impl Into<String>, next: impl Into<String>) -> Error {
    Error::Failed(Refusal::new(why, next))
}

/// Where the changes stand against the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Push {
    /// Everything is on the server.
    Done,
    /// This folder's branch has no server branch.
    NoServer,
    /// The changes are only here, in a repository that holds other work too: a push would send that work with them.
    Shared,
    /// This many commits are only here, and why the push did not take them.
    Behind(usize, String),
    /// Whether everything is on the server is not known, and why.
    NotKnown(String),
}

impl Push {
    /// In words, with the next step when there is one. `folder` is where to do it.
    pub fn text(&self, folder: &Path) -> String {
        match self {
            Push::Done => "all changes pushed".into(),
            Push::NoServer => "no server branch: the changes are only here".into(),
            Push::NotKnown(why) => {
                format!(
                    "whether all changes are on the server is not known: {}",
                    why.trim()
                )
            }
            Push::Shared => format!(
                "not pushed: the roadmap is a folder of the project, so its changes go with the next push of {}",
                folder.display()
            ),
            Push::Behind(n, why) => {
                let (change, are) = if *n == 1 {
                    ("change", "is")
                } else {
                    ("changes", "are")
                };
                let why = if why.is_empty() {
                    String::new()
                } else {
                    format!(" ({why})")
                };
                format!(
                    "{n} {change} {are} not on the server{why}: `git pull --rebase` in {}, and the next command pushes",
                    folder.display()
                )
            }
        }
    }
}

/// The roadmap as one command sees it.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// The entries: the files as they are, or the last committed ones when those are broken.
    pub roadmap: Roadmap,
    /// The settings.
    pub settings: Settings,
    /// What is wrong with the files; the entries are the last committed ones then.
    pub broken: Option<Problem>,
    /// How many other files of the folder are not committed.
    pub others: usize,
}

/// What a write did.
#[derive(Debug, Clone, PartialEq)]
pub struct Written {
    /// What happened, one line each: the change, and what followed from it.
    pub said: Vec<String>,
    /// The roadmap after it.
    pub snapshot: Snapshot,
    /// Whether anything was committed.
    pub changed: bool,
}

/// The folder of a roadmap.
pub struct Store {
    folder: PathBuf,
    /// The folder's path inside its repository, with a slash at its end; empty at the top.
    prefix: String,
    lock: PathBuf,
    git: Arc<dyn Fn() -> Command + Send + Sync>,
    /// The longest a wait for another writer takes; `None`: as long as that one honestly works.
    at_most: Option<Duration>,
}

impl fmt::Debug for Store {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Store")
            .field("folder", &self.folder)
            .finish_non_exhaustive()
    }
}

/// The three texts that are read together; `None`: the file does not exist.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Texts {
    open: Option<String>,
    done: Option<String>,
    settings: Option<String>,
}

struct Loaded {
    roadmap: Roadmap,
    settings: Settings,
}

/// The state of the folder's files in git.
#[derive(Debug, Default)]
struct Status {
    /// Changed files that belong to the roadmap, by their name in the folder.
    own: Vec<String>,
    others: usize,
}

impl Store {
    /// The folder `folder`, read with the git that `git` builds (the caller decides on its environment).
    ///
    /// # Errors
    ///
    /// The folder does not exist or is in no git repository.
    pub fn open(
        folder: &Path,
        git: impl Fn() -> Command + Send + Sync + 'static,
    ) -> Result<Store, Error> {
        let mut store = Store {
            folder: folder.to_path_buf(),
            prefix: String::new(),
            lock: PathBuf::new(),
            git: Arc::new(git),
            at_most: None,
        };
        if !look(folder)?.is_some_and(|found| found.is_dir()) {
            return Err(failed(
                format!("The folder {} does not exist", folder.display()),
                "Make it inside a git repository, or correct the setting that names it.",
            ));
        }
        let place = store
            .git(&[
                "rev-parse",
                "--path-format=absolute",
                "--git-common-dir",
                "--show-prefix",
            ])
            .map_err(|why| {
                failed(
                    format!("{} is in no git repository ({why})", folder.display()),
                    "Run `git init` there: every change is a commit.",
                )
            })?;
        let mut lines = place.lines();
        store.lock = PathBuf::from(lines.next().unwrap_or_default()).join("devkit-roadmap.lock");
        store.prefix = lines.next().unwrap_or_default().to_string();
        Ok(store)
    }

    /// The same store that waits at most `wait` for another writer.
    #[must_use]
    pub fn with_wait(mut self, wait: Duration) -> Store {
        self.at_most = Some(wait);
        self
    }

    /// The folder.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// Whether a roadmap is there, whole or with one of its two files.
    fn begun(&self) -> Result<bool, Error> {
        for name in [OPEN_FILE, DONE_FILE] {
            if look(&self.folder.join(name))?.is_some() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Makes an empty roadmap; the defaults do the rest.
    ///
    /// # Errors
    ///
    /// One is there already, or it cannot be written or committed.
    pub fn init(&self) -> Result<(), Error> {
        let _lock = self.lock()?;
        if self.begun()? {
            return Err(Error::Refused(Refusal::new(
                format!("{} holds a roadmap already", self.folder.display()),
                "Use it, or name another folder.",
            )));
        }
        self.replace(
            &entries(&Texts::default(), &Roadmap::default()),
            "start the roadmap",
        )
    }

    /// The roadmap as it is. Changes nothing. Files that look broken are read once more under the lock: another command may stand
    /// between its two files.
    ///
    /// # Errors
    ///
    /// There is no roadmap, git fails, or the files are broken and no committed version is good either.
    pub fn read(&self) -> Result<Snapshot, Error> {
        self.need_roadmap()?;
        let mut seen = self.look();
        if let Err(Error::Broken(mut problem)) = seen {
            seen = match self.lock() {
                Ok(_lock) => self.look(),
                Err(why) => {
                    let why = match why {
                        Error::Busy(who) => who,
                        Error::Failed(r) => r.why,
                        other => other.to_string(),
                    };
                    problem.what = format!(
                        "{} (perhaps only while another command writes: {why})",
                        problem.what
                    );
                    Err(Error::Broken(problem))
                }
            };
        }
        let (mut loaded, broken, status) = match seen {
            Ok((loaded, status)) => (loaded, None, status),
            Err(Error::Broken(problem)) => {
                (load(&self.committed()?)?, Some(problem), self.status()?)
            }
            Err(other) => return Err(other),
        };
        if loaded.settings.me.is_none() {
            // Whose folder it is says git, until the settings say it.
            let name = self
                .git(&["config", "--default", "", "--get", "user.name"])
                .map_err(|why| {
                    failed(
                        format!("git cannot say who you are ({why})"),
                        "Repair its settings, or write `me` into the settings of the roadmap.",
                    )
                })?;
            loaded.settings.me = Some(name.trim().to_string()).filter(|n| !n.is_empty());
        }
        Ok(Snapshot {
            roadmap: loaded.roadmap,
            settings: loaded.settings,
            broken,
            others: status.others,
        })
    }

    /// The files now, judged.
    fn look(&self) -> Result<(Loaded, Status), Error> {
        let status = self.status()?;
        let loaded = self.judged(&self.working()?, &status)?;
        Ok((loaded, status))
    }

    /// Makes one change: `change` gets the roadmap as it is under the lock and says what it did. `what` is the text of the commit.
    /// A hand edit is committed first, by itself, and told to `tell` at once: it stays when the change is refused.
    /// The push is a step of its own ([`Store::push`]), so nobody waits for a server with the folder locked.
    ///
    /// # Errors
    ///
    /// The change was refused, a hand edit is broken, or something could not be written: the files are then as they were.
    pub fn write(
        &self,
        what: &str,
        now: &Now,
        tell: &mut dyn FnMut(&str),
        change: impl FnOnce(&mut Roadmap, &Settings) -> Result<Vec<String>, Refusal>,
    ) -> Result<Written, Error> {
        self.write_landing(what, now, tell, &[], change)
    }

    /// As [`Store::write`], and writes the merges of a landing down in the same commit, also when no entry changes. A file of merges that
    /// can't be read stays as it is, and [`Written::said`] tells it: no landing fails over it.
    ///
    /// # Errors
    ///
    /// As [`Store::write`].
    pub fn write_landing(
        &self,
        what: &str,
        now: &Now,
        tell: &mut dyn FnMut(&str),
        merges: &[Merge],
        change: impl FnOnce(&mut Roadmap, &Settings) -> Result<Vec<String>, Refusal>,
    ) -> Result<Written, Error> {
        self.need_roadmap()?;
        let _lock = self.lock()?;
        let mut status = self.status()?;
        let texts = self.working()?;
        let Loaded {
            mut roadmap,
            settings,
        } = self.judged(&texts, &status)?;
        let mut said = Vec::new();
        let mut committed = false;
        if !status.own.is_empty() {
            let edit = self.hand_edit(&roadmap)?;
            self.commit(&status.own, &format!("{HAND_EDIT}{edit}"), true)?;
            tell(&format!("a hand edit was committed first: {edit}"));
            status.own.clear();
            committed = true;
        }
        let before = roadmap.clone();
        said.extend(change(&mut roadmap, &settings)?);
        said.extend(roadmap.settle(&settings.limits, now));
        if let Some(fault) = roadmap.check(&settings).into_iter().next() {
            return Err(Error::Refused(Refusal::new(
                format!("{} would be wrong: {}", fault.id, fault.why),
                fault.next,
            )));
        }
        let mut files = Vec::new();
        if roadmap != before {
            files.extend(entries(&texts, &roadmap));
        }
        match self.with_merges(merges) {
            Ok(new) => files.extend(new),
            Err(why) => said.push(format!(
                "how the merges of this landing went is not written down: {why}"
            )),
        }
        if !files.is_empty() {
            // An editor takes no lock: what it saved since the first look must not be written over.
            if self.working()? != texts {
                return Err(Error::Busy(
                    "Someone saved the files by hand at this moment".into(),
                ));
            }
            self.replace(&files, what)?;
            committed = true;
        }
        Ok(Written {
            said,
            snapshot: Snapshot {
                roadmap,
                settings,
                broken: None,
                others: status.others,
            },
            changed: committed,
        })
    }

    /// The text of the file with the long notes of `id`, when there is one.
    ///
    /// # Errors
    ///
    /// The file is there and cannot be read.
    pub fn long_note(&self, id: u32) -> Result<Option<String>, Error> {
        read_file(&self.folder.join(NOTES_FOLDER).join(format!("{id}.md")))
    }

    /// The long notes of all entries.
    pub fn long_notes(&self) -> LongNotes {
        let folder = self.folder.join(NOTES_FOLDER);
        let unread = |e: std::io::Error| format!("{} cannot be read: {e}", folder.display());
        let items = match std::fs::read_dir(&folder) {
            Ok(items) => items,
            // No entry has a long note yet.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(BTreeMap::new()),
            Err(e) => return Err(unread(e)),
        };
        let mut notes = BTreeMap::new();
        for item in items {
            let path = item.map_err(unread)?.path();
            let id = path.file_name().and_then(|n| n.to_str()).and_then(note_of);
            let Some(id) = id else { continue };
            let text = match std::fs::metadata(&path).map(|m| m.len()) {
                Ok(size) if size > LONGEST_NOTE => {
                    Err(format!("it has over {} MB", LONGEST_NOTE >> 20))
                }
                // conformance: dropped-error — the file is read next, and that says why it cannot be
                _ => match read_file(&path) {
                    Ok(Some(text)) => Ok(text),
                    Ok(None) => Err("it was there and is gone".into()),
                    Err(Error::Failed(r) | Error::Refused(r)) => Err(r.why),
                    Err(Error::Broken(p)) => Err(p.what),
                    Err(Error::Busy(who)) => Err(who),
                },
            };
            notes.insert(id, text);
        }
        Ok(notes)
    }

    /// The texts to search beside the entries: the files `*.md` in the folder of the long notes and in each of `more` (from
    /// this folder, or a whole path), without the folders below them. Second, what was not read.
    pub fn notes(&self, more: &[PathBuf]) -> (Vec<Text>, Vec<String>) {
        let (mut texts, mut unread) = (Vec::new(), Vec::new());
        let mut folders = vec![PathBuf::from(NOTES_FOLDER)];
        for folder in more {
            if !folders.contains(folder) {
                folders.push(folder.clone());
            }
        }
        for name in folders {
            let folder = self.folder.join(&name);
            let items = match std::fs::read_dir(&folder) {
                Ok(items) => items,
                // No entry has a long note yet.
                Err(e)
                    if e.kind() == std::io::ErrorKind::NotFound
                        && name == Path::new(NOTES_FOLDER) =>
                {
                    continue;
                }
                Err(e) => {
                    unread.push(format!("notes in {} ({e})", folder.display()));
                    continue;
                }
            };
            let mut files = Vec::new();
            for item in items {
                let path = match item {
                    Ok(item) => item.path(),
                    Err(e) => {
                        unread.push(format!("a part of the notes in {} ({e})", folder.display()));
                        continue;
                    }
                };
                if path.extension().is_none_or(|x| x != "md") {
                    continue;
                }
                match there(path.metadata()) {
                    There::Yes(found) if found.is_file() => files.push(path),
                    There::NotKnown(why) => unread.push(format!("{} ({why})", path.display())),
                    _ => {}
                }
            }
            files.sort();
            for path in files {
                let file = path.strip_prefix(&self.folder).unwrap_or(&path);
                let file = file.to_string_lossy().replace('\\', "/");
                match std::fs::metadata(&path).map(|m| m.len()) {
                    Ok(size) if size > LONGEST_NOTE => {
                        unread.push(format!("{file} (over {} MB)", LONGEST_NOTE >> 20))
                    }
                    // conformance: dropped-error — the file is read next, and that says why it cannot be
                    _ => match read_file(&path) {
                        Ok(text) => texts.extend(text.map(|text| Text { file, text })),
                        Err(e) => unread.push(format!("{file} ({e})")),
                    },
                }
            }
        }
        (texts, unread)
    }

    /// Pushes what is not on the server yet, when the folder is the top of its own repository ([`Push::Shared`] else). A push that fails is no error of the change: it says how many changes wait.
    pub fn push(&self) -> Push {
        let waiting = self.waiting();
        if !matches!(waiting, Push::Behind(..)) {
            return waiting;
        }
        let push = [&SILENT_SERVER[..], &["push", "--quiet"]].concat();
        let why = match self.done(&push) {
            Ok(_) => return Push::Done,
            Err(why) => why,
        };
        // Another writer may have pushed this commit together with its own meanwhile.
        match self.waiting() {
            Push::Behind(n, _) => Push::Behind(n, why),
            settled => settled,
        }
    }

    /// Where the changes stand against what this machine last saw of the server. Asks no server.
    pub fn waiting(&self) -> Push {
        match self.git(&["rev-list", "--count", "@{upstream}..HEAD"]) {
            Ok(n) => match n.trim().parse() {
                Ok(0) => Push::Done,
                Ok(_) if !self.prefix.is_empty() => Push::Shared,
                Ok(n) => Push::Behind(n, String::new()),
                Err(_) => Push::NotKnown(format!("git counts `{}` commits", n.trim())),
            },
            // The same exit code for "no server branch" and for a fault: the state of the branch tells them apart.
            Err(why) => match self.git(&["status", "--porcelain=v2", "--branch", "-uno"]) {
                Ok(state) if !state.contains("\n# branch.ab ") => Push::NoServer,
                // conformance: dropped-error — `NotKnown` says it, with the cause of the first question
                _ => Push::NotKnown(why),
            },
        }
    }

    fn need_roadmap(&self) -> Result<(), Error> {
        if self.begun()? {
            return Ok(());
        }
        Err(failed(
            format!("There is no roadmap in {}", self.folder.display()),
            "Make one with `init`.",
        ))
    }

    fn lock(&self) -> Result<NamedLock, Error> {
        LockWait::new(&self.lock, "a change of the roadmap")
            .at_most(self.at_most)
            .take(&mut |line| eprintln!("roadmap: {line}"))
            .map_err(|why| match why {
                NotTaken::Unusable { path, why } => failed(
                    format!("The lock {} cannot be taken: {why}", path.display()),
                    "Make the folder writable, then run the command again.",
                ),
                held => Error::Busy(held.to_string()),
            })
    }

    fn command(&self) -> Command {
        let mut command = (self.git)();
        command.arg("-C").arg(&self.folder);
        // A question on a terminal nobody looks at would hold the command.
        command.env("GIT_TERMINAL_PROMPT", "0");
        command
    }

    /// What git prints to a question; the error is git's own words, or that a part of the answer is missing.
    fn git(&self, args: &[&str]) -> Result<String, String> {
        self.done(args)?
            .stdout()
            .text()
            .map_err(|cut| cut.to_string())
    }

    /// Runs git in the folder until it has ended well; the error is git's own words. A slow git is waited for, one in which nothing moves any more is ended: on a
    /// machine that is busy with something else a push to a folder beside this one took over 30 s (run 11983).
    fn done(&self, args: &[&str]) -> Result<Output, String> {
        let mut command = self.command();
        command.args(args);
        let out = paddock_proc::run_bounded(command, Limits::hang_guarded())
            .map_err(|e| e.to_string())?;
        if out.success() {
            return Ok(out);
        }
        Err(why_not(&out))
    }

    /// Which files of the folder git sees as changed.
    fn status(&self) -> Result<Status, Error> {
        let text = self
            .git(&[
                // It writes no new index: one that is ended meanwhile would leave the lock of it.
                "--no-optional-locks",
                "status",
                "--porcelain=v1",
                "-z",
                "--no-renames",
                "--untracked-files=all",
                "--",
                ".",
            ])
            .map_err(|why| {
                failed(
                    format!("git cannot say what changed ({why})"),
                    "Repair that first.",
                )
            })?;
        let mut status = Status::default();
        for line in text.split('\0').filter(|l| l.len() > 3) {
            // `XY <path from the top of the repository>`; a path outside this folder is not listed.
            let name = line.get(3..).unwrap_or_default();
            let name = name.strip_prefix(&self.prefix).unwrap_or(name);
            if is_own(name) {
                status.own.push(name.to_string());
            } else {
                status.others += 1;
            }
        }
        Ok(status)
    }

    fn working(&self) -> Result<Texts, Error> {
        let read = |name: &str| read_file(&self.folder.join(name));
        Ok(Texts {
            open: read(OPEN_FILE)?,
            done: read(DONE_FILE)?,
            settings: read(SETTINGS_FILE)?,
        })
    }

    /// The files of the last commit; nothing in a repository without one.
    fn committed(&self) -> Result<Texts, Error> {
        let (git, folder) = (Arc::clone(&self.git), self.folder.clone());
        let make = move || {
            let mut command = git();
            command.arg("-C").arg(&folder);
            command
        };
        let paths =
            [OPEN_FILE, DONE_FILE, SETTINGS_FILE].map(|name| format!("{}{name}", self.prefix));
        let wanted: Vec<(&str, &str)> = paths.iter().map(|p| ("HEAD", p.as_str())).collect();
        let mut texts = paddock_git::Reader::new(make)
            .files_at(&wanted)
            .into_iter()
            .map(|file| {
                file.map(|bytes| bytes.map(|b| String::from_utf8_lossy(&b).into_owned()))
                    .map_err(|e| {
                        failed(
                            format!("The last commit cannot be read ({e})"),
                            "Repair the repository first.",
                        )
                    })
            });
        let mut one = || texts.next().unwrap_or(Ok(None));
        Ok(Texts {
            open: one()?,
            done: one()?,
            settings: one()?,
        })
    }

    /// The files as a good roadmap, or what is wrong with them. A hand edit is also judged against the last commit: a number that was
    /// there must still be there, so a file that was cut between two entries is seen too.
    fn judged(&self, texts: &Texts, status: &Status) -> Result<Loaded, Error> {
        let loaded = load(texts)?;
        if status.own.iter().any(|f| f == OPEN_FILE || f == DONE_FILE) {
            let before = load(&self.committed()?)
                .map(|l| l.roadmap)
                // conformance: dropped-error — a committed version that is broken itself has no numbers to compare with, and what is there now was read above
                .unwrap_or_default();
            let now: BTreeSet<u32> = loaded.roadmap.all().map(|e| e.id).collect();
            let lost: Vec<String> = before
                .all()
                .filter(|e| !now.contains(&e.id))
                .map(|e| e.id.to_string())
                .collect();
            if !lost.is_empty() {
                return Err(Error::Broken(Problem {
                    file: OPEN_FILE.into(),
                    line: None,
                    what: format!("entries that were there are gone: {}", lost.join(", ")),
                    next: format!(
                        "Take the file back with `git -C {} restore {OPEN_FILE} {DONE_FILE}`; an entry nobody wants gets the state `dropped`.",
                        self.folder.display()
                    ),
                }));
            }
        }
        Ok(loaded)
    }

    /// Which entries a hand edit changed, in words.
    fn hand_edit(&self, now: &Roadmap) -> Result<String, Error> {
        let before = match load(&self.committed()?) {
            Ok(before) => before.roadmap,
            // conformance: dropped-error — the text says that it is not known; the commit it goes into puts the broken one right
            Err(_) => return Ok("the last commit was broken, so what changed is not known".into()),
        };
        let mut parts = Vec::new();
        for e in now.all() {
            match before.get(e.id) {
                None => parts.push(format!("{} added", e.id)),
                Some(old) if old != e => {
                    parts.push(format!("{} ({})", e.id, old.differs(e).join(", ")))
                }
                Some(_) => {}
            }
        }
        if parts.is_empty() {
            parts.push("no entry changed (order, settings, notes or landings)".into());
        }
        Ok(parts.join(", "))
    }

    /// The file of the merges with `new` in it, as it was and as it will be; `None` when nothing is new.
    fn with_merges(&self, new: &[Merge]) -> Result<Option<Change>, String> {
        if new.is_empty() {
            return Ok(None);
        }
        if let Some(fault) = new.iter().find_map(merges::fault) {
            return Err(fault);
        }
        let (old, all) = self.read_merges()?;
        let text = merges::render(&merges::with(all, new));
        Ok((old.as_ref() != Some(&text)).then_some((MERGES_FILE, old, text)))
    }

    fn read_merges(&self) -> Result<(Option<String>, Vec<Merge>), String> {
        let text = read_file(&self.folder.join(MERGES_FILE)).map_err(|e| match e {
            Error::Broken(problem) => problem.to_string(),
            other => other.to_string(),
        })?;
        let all = text.as_deref().map(merges::parse).transpose();
        let all = all.map_err(|problem| problem.to_string())?;
        Ok((text, all.unwrap_or_default()))
    }

    /// The merges that landings made, the oldest first. No file is none; one that can't be read is "not known", with the file and the line.
    pub fn merges(&self) -> Seen<Vec<Merge>> {
        self.read_merges().map(|(_, all)| all)
    }

    /// Replaces the files in their order and commits them. When that fails, what this command wrote is taken back; a file that someone
    /// saved by hand meanwhile stays as he saved it.
    fn replace(&self, files: &[Change], what: &str) -> Result<(), Error> {
        let names: Vec<String> = files.iter().map(|(name, ..)| name.to_string()).collect();
        let made = files
            .iter()
            .try_for_each(|(name, old, new)| self.swap(name, old.as_deref(), Some(new)))
            .and_then(|()| self.commit(&names, what, false));
        let Err(why) = made else { return Ok(()) };
        let mut kept = Vec::new();
        for (name, old, new) in files {
            let old = old.as_deref();
            match self.swap(name, Some(new), old) {
                Ok(()) => {}
                // It was not reached, or someone saved it: then his text is the newer one.
                Err(Error::Busy(_)) => {
                    if read_file(&self.folder.join(name))?.as_deref() != old {
                        kept.push(*name);
                    }
                }
                Err(e) => {
                    return Err(failed(
                        format!(
                            "The change was not committed, and {name} could not be put back ({e})"
                        ),
                        "Take the files back with git.",
                    ));
                }
            }
        }
        if kept.is_empty() {
            return Err(why);
        }
        Err(failed(
            format!(
                "The change was not made ({why}), and {} was saved by hand meanwhile and stays as it was saved",
                kept.join(" and ")
            ),
            "Look at `git diff` in the folder, then run it again.",
        ))
    }

    /// Writes `new` over the file `name` (`None` removes it) when it still holds `old`; else someone saved it by hand, and it stays.
    fn swap(&self, name: &str, old: Option<&str>, new: Option<&str>) -> Result<(), Error> {
        let path = self.folder.join(name);
        if read_file(&path)?.as_deref() != old {
            return Err(Error::Busy(
                "Someone saved the files by hand at this moment".into(),
            ));
        }
        let done = match new {
            Some(text) => {
                paddock_env::write_atomic(&path, text.as_bytes(), false).map_err(|e| e.to_string())
            }
            None => std::fs::remove_file(&path).map_err(|e| e.to_string()),
        };
        done.map_err(|e| {
            failed(
                format!("{name} cannot be written: {e}"),
                "Make room or give the right to write, then run it again.",
            )
        })
    }

    /// Commits exactly `files`, whatever else is staged in the repository. `even_empty`: also when they are as in the last commit, which
    /// clears a change that was staged and then taken back; git calls that folder changed and refuses to commit it.
    fn commit(&self, files: &[String], what: &str, even_empty: bool) -> Result<(), Error> {
        let what: String = what.chars().take(MOST_IN_A_SUBJECT).collect();
        let message = format!("{BY_COMMAND}{what}");
        let run = |first: &[&str], files: &[&str]| {
            let mut args = first.to_vec();
            args.push("--");
            args.extend(files);
            self.done(&args).map_err(|why| {
                failed(
                    format!("git did not commit the change ({why})"),
                    "Repair that, then run it again.",
                )
            })
        };
        // Only a new file's name is staged, never a content: when the commit fails and the files are put back, nothing is left behind.
        // One that was removed has no name to stage, and git refuses to look for it.
        let files: Vec<&str> = files.iter().map(String::as_str).collect();
        let mut here = Vec::new();
        for name in &files {
            if look(&self.folder.join(name))?.is_some() {
                here.push(*name);
            }
        }
        if !here.is_empty() {
            run(&["add", "--intent-to-add"], &here)?;
        }
        let mut commit = vec!["commit", "--quiet", "--only", "-m", &message];
        if even_empty {
            commit.push("--allow-empty");
        }
        run(&commit, &files).map(|_| ())
    }
}

/// The most characters of a commit's text after its prefix.
pub(crate) const MOST_IN_A_SUBJECT: usize = 80;

/// A file of the folder: its name, its text before and its text now.
type Change = (&'static str, Option<String>, String);

/// The two files of the entries as they were and as `map` makes them. The finished ones first: if the machine stops between the two, an
/// entry is there twice, which the next command names, and never gone.
fn entries(before: &Texts, map: &Roadmap) -> [Change; 2] {
    [
        (DONE_FILE, before.done.clone(), render(map.finished())),
        (OPEN_FILE, before.open.clone(), render(map.open())),
    ]
}

/// Whether the tool commits this file of the folder: the two files, the settings, the merges and the long notes of an entry.
fn is_own(name: &str) -> bool {
    let inside = name
        .strip_prefix(NOTES_FOLDER)
        .and_then(|n| n.strip_prefix('/'));
    [OPEN_FILE, DONE_FILE, SETTINGS_FILE, MERGES_FILE].contains(&name)
        || inside.and_then(digits_of).is_some()
}

/// The digits in the name of a file `<number>.md`.
fn digits_of(name: &str) -> Option<&str> {
    let digits = name.strip_suffix(".md")?;
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then_some(digits)
}

/// The entry whose long note the file `name` of the notes folder is.
pub(crate) fn note_of(name: &str) -> Option<u32> {
    let id: u32 = digits_of(name)?.parse().ok()?;
    // `007.md` is no file that anything reads.
    (name == format!("{id}.md")).then_some(id)
}

/// Reads and judges the three texts together.
fn load(texts: &Texts) -> Result<Loaded, Error> {
    let settings = match &texts.settings {
        Some(text) => Settings::parse(SETTINGS_FILE, text)?,
        None => Settings::default(),
    };
    let mut lines: Vec<(u32, &str, usize)> = Vec::new();
    let mut read = |file: &'static str, text: &Option<String>| -> Result<Vec<Entry>, Error> {
        let Some(text) = text else {
            return Err(Error::Broken(Problem {
                file: file.into(),
                line: None,
                what: "the file is gone".into(),
                next: "Take it back with git.".into(),
            }));
        };
        let entries = parse(file, text)?;
        lines.extend(entries.iter().map(|(line, e)| (e.id, file, *line)));
        Ok(entries.into_iter().map(|(_, e)| e).collect())
    };
    let roadmap = Roadmap::new(read(OPEN_FILE, &texts.open)?, read(DONE_FILE, &texts.done)?);
    if let Some(fault) = roadmap.check(&settings).into_iter().next() {
        // Of a number that is there twice the later place is named.
        let place = lines.iter().rev().find(|(id, ..)| *id == fault.id);
        return Err(Error::Broken(Problem {
            file: place.map_or(OPEN_FILE, |(_, file, _)| file).into(),
            line: place.map(|(.., line)| *line),
            what: format!("entry {}: {}", fault.id, fault.why),
            next: fault.next,
        }));
    }
    Ok(Loaded { roadmap, settings })
}

/// What stands at `path`, `None` when nothing does.
fn look(path: &Path) -> Result<Option<std::fs::Metadata>, Error> {
    match there(path.metadata()) {
        There::Yes(found) => Ok(Some(found)),
        There::No => Ok(None),
        There::NotKnown(why) => Err(failed(
            format!("{} cannot be looked at: {why}", path.display()),
            "Give this user the right to read it, then run it again.",
        )),
    }
}

fn read_file(path: &Path) -> Result<Option<String>, Error> {
    match std::fs::read(path) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) => Ok(Some(text)),
            Err(e) => Err(Error::Broken(Problem {
                file: path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                line: Some(
                    1 + e
                        .as_bytes()
                        .iter()
                        .take(e.utf8_error().valid_up_to())
                        .filter(|b| **b == b'\n')
                        .count(),
                ),
                what: "it is not UTF-8 text".into(),
                next: "Correct that line, or take the file back with git.".into(),
            })),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(failed(
            format!("{} cannot be read: {e}", path.display()),
            "Give the right to read it.",
        )),
    }
}

/// Why a git did not end well.
fn why_not(out: &Output) -> String {
    match (out.outcome, out.not_known()) {
        (Outcome::TimedOut, Some(why)) => format!("git {why}"),
        (Outcome::TimedOut, None) => "git was ended because it did not get on".into(),
        _ => first_words(&out.stderr().shown(), &out.stdout().shown()),
    }
}

/// The first line of what git printed, without its prefix. A warning is passed over when anything stands behind it: it often comes before
/// the error and has nothing to do with it.
fn first_words(stderr: &str, stdout: &str) -> String {
    let line = |text: &str| {
        let lines = || {
            text.lines()
                .map(str::trim)
                .filter(|l| !l.is_empty() && !l.starts_with("hint:") && !l.starts_with("To "))
        };
        lines()
            .find(|l| !l.starts_with("warning: "))
            .or_else(|| lines().next())
            .map(|l| {
                l.trim_start_matches("fatal: ")
                    .trim_start_matches("error: ")
                    .to_string()
            })
    };
    line(stderr)
        .or_else(|| line(stdout))
        .unwrap_or_else(|| "git said nothing".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A commit that could not be signed: the warning about line ends came first and has nothing to do with it.
    #[test]
    fn gits_error_is_told_and_not_the_warning_before_it() {
        let warned = "warning: in the working copy of 'a', LF will be replaced by CRLF";
        for (said, told) in [
            ("fatal: no key\nerror: gpg failed", "no key"),
            (&*format!("{warned}\nerror: gpg failed"), "gpg failed"),
            (
                &*format!("{warned}\nPlease tell me who you are"),
                "Please tell me who you are",
            ),
            (
                "hint: look\n ! [rejected] main\nerror: failed to push",
                "! [rejected] main",
            ),
            (warned, warned),
            ("", "on the output"),
        ] {
            assert_eq!(first_words(said, "on the output"), told, "{said:?}");
        }
    }

    #[test]
    fn a_git_of_which_nobody_knows_whether_it_had_stopped_is_not_said_to_have_stopped() {
        let out = || Output::fake(Outcome::TimedOut, "", "fatal: no");
        assert_eq!(why_not(&out()), "git was ended because it did not get on");
        let unknown = why_not(&out().ended_unknown("nobody could look"));
        assert!(
            unknown.ends_with("whether it had stopped is not known: nobody could look"),
            "{unknown}"
        );
        assert_eq!(
            why_not(&Output::fake(Outcome::fake_exit(1), "", "fatal: no")),
            "no"
        );
    }
}
