//! What may hold somebody's work is not deleted but **set aside**: renamed into a folder of ours beside it, named in a view, and deleted
//! a week after that (roadmap 1116). `./dev disk back` brings it back until then.
//!
//! `<parent>/.paddock-set-aside/<id>/` holds [`NOTE`] and the thing itself under its old name. The note is written before the rename, so
//! what is there always says where it came from. While it is deleted the thing is called [`GOING`]: one more rename, so a delete that
//! stops leaves something that cannot be brought back half, and the next clean goes on with it. What is made again ([`super::made_again`])
//! gets that name at once.
//!
//! The second delete asks closed questions only, about what this module wrote itself ([`due`]), and whether a process uses it.

use super::{Fate, Reason, Seen, in_use, rules};
use crate::release_isolation::identity::object_of;
use crate::worktree::git::Repo;
use crate::worktree::note::{format_utc, now_secs, parse_utc};
use crate::worktree::pool;
use paddock_proc::{Claim, InstanceLock};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The folder's name. Whoever lists worktrees or folders leaves it out ([`is_aside`]).
pub const DIR: &str = ".paddock-set-aside";
const NOTE: &str = "note.toml";
const GOING: &str = ".going";
/// How long something waits after it was named.
pub const WEEK: Duration = Duration::from_secs(7 * 86_400);

/// Whether `path` lies in a set-aside folder.
pub fn is_aside(path: &str) -> bool {
    path.split(['/', '\\']).any(|part| part == DIR)
}

/// What is known about one thing that was set aside.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Note {
    /// Where it stood.
    pub from: PathBuf,
    /// The class it went as ([`super::Class`]).
    pub class: String,
    /// When.
    pub at: u64,
    /// Of a worktree: its git folder, its branch (empty when it had none) and its commit.
    pub repo: String,
    /// See `repo`.
    pub branch: String,
    /// See `repo`.
    pub head: String,
    /// When a view first named it; the week counts from then.
    pub named: Option<u64>,
}

impl Note {
    fn render(&self) -> String {
        let mut out = String::from(
            "# Written by `./dev disk`: what was set aside here. `./dev disk back <this folder's name>` brings it back.\nversion = 1\n",
        );
        for (key, value) in [
            ("from", self.from.display().to_string()),
            ("class", self.class.clone()),
            ("at", format_utc(self.at)),
            ("repo", self.repo.clone()),
            ("branch", self.branch.clone()),
            ("head", self.head.clone()),
            ("named", self.named.map_or_else(String::new, format_utc)),
        ] {
            if !value.is_empty() {
                out.push_str(&format!("{key} = {}\n", crate::disk::record::toml_string(&value)));
            }
        }
        out
    }

    fn parse(text: &str) -> Result<Note, String> {
        let t: toml::Table = text.parse().map_err(|e| format!("not TOML: {e}"))?;
        if t.get("version").and_then(toml::Value::as_integer) != Some(1) {
            return Err("it is of another version".into());
        }
        let s = |k: &str| t.get(k).and_then(toml::Value::as_str).unwrap_or("").to_string();
        let time = |k: &str| parse_utc(&s(k)).ok_or_else(|| format!("`{k}` is not a UTC time"));
        let from = PathBuf::from(s("from"));
        if from.file_name().is_none() {
            return Err("it does not say where the folder stood".into());
        }
        Ok(Note {
            from,
            class: s("class"),
            at: time("at")?,
            repo: s("repo"),
            branch: s("branch"),
            head: s("head"),
            named: t.contains_key("named").then(|| time("named")).transpose()?,
        })
    }
}

/// How far a thing is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// It is there, whole, at this path.
    Waits(Note, PathBuf),
    /// It is being deleted, or a delete of it stopped.
    Going(Option<Note>),
    /// The note is there and the thing is not: deleted by hand, or never renamed.
    Left(Option<Note>),
    /// What it is cannot be told, and why.
    Unknown(Reason),
}

/// One thing that was set aside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// The set-aside folder it is in.
    pub home: PathBuf,
    /// Its name there, which `./dev disk back` takes.
    pub id: String,
    /// How far it is.
    pub state: State,
}

impl Item {
    fn dir(&self) -> PathBuf {
        self.home.join(&self.id)
    }

    fn read(home: &Path, id: &str) -> Item {
        let dir = home.join(id);
        let there = |p: &Path| p.symlink_metadata().is_ok();
        let note = match std::fs::read_to_string(dir.join(NOTE)) {
            Ok(text) => Note::parse(&text).map(Some),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        };
        let state = if there(&dir.join(GOING)) {
            State::Going(note.ok().flatten())
        } else {
            match note {
                Err(why) => State::Unknown(format!("its note cannot be read ({why})")),
                Ok(Some(n)) => {
                    let at = dir.join(n.from.file_name().unwrap_or_default());
                    if there(&at) { State::Waits(n, at) } else { State::Left(Some(n)) }
                }
                Ok(None) => match std::fs::read_dir(&dir).map(|mut d| d.next().is_none()) {
                    Ok(true) => State::Left(None),
                    Ok(false) => State::Unknown("it has no note".into()),
                    Err(e) => State::Unknown(format!("it cannot be read ({e})")),
                },
            }
        };
        Item {
            home: home.to_path_buf(),
            id: id.to_string(),
            state,
        }
    }
}

/// Everything in the set-aside folder `home`, by name; none when there is no such folder.
pub fn items(home: &Path) -> Result<Vec<Item>, Reason> {
    let unread = |e: std::io::Error| {
        format!(
            "{} cannot be read ({e}), so what is set aside there is not known. Next step: let your user read it, then run the command again",
            home.display()
        )
    };
    let entries = match std::fs::read_dir(home) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(unread(e)),
    };
    let mut out = Vec::new();
    for e in entries {
        let e = e.map_err(unread)?;
        if e.file_type().map_err(unread)?.is_dir() {
            out.push(Item::read(home, &e.file_name().to_string_lossy()));
        }
    }
    out.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(out)
}

/// A set-aside folder with its lock, which is held for the short steps: there, back, and "now it is being deleted".
pub(super) struct Home {
    dir: PathBuf,
    _lock: InstanceLock,
}

/// How long a step waits for another's.
const LOCK_WAIT: Duration = Duration::from_secs(30);

impl Home {
    /// The set-aside folder in `parent`, made when it is not there.
    pub(super) fn below(parent: &Path) -> Result<Home, Reason> {
        let dir = parent.join(DIR);
        match std::fs::create_dir(&dir) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(format!("{} cannot be made ({e})", dir.display())),
            _ => Home::open(&dir),
        }
    }

    fn open(dir: &Path) -> Result<Home, Reason> {
        // Through a link the rename would go to another place, perhaps another disk.
        if !dir.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            return Err(format!("{} is no folder", dir.display()));
        }
        let until = Instant::now() + LOCK_WAIT;
        loop {
            match InstanceLock::claim(&dir.join(".lock")) {
                Ok(Claim::Acquired(lock)) => {
                    return Ok(Home {
                        dir: dir.to_path_buf(),
                        _lock: lock,
                    });
                }
                Ok(Claim::Held) if Instant::now() < until => std::thread::sleep(Duration::from_millis(25)),
                Ok(_) => return Err(format!("{} is locked by another process", dir.display())),
                Err(e) => return Err(format!("{} cannot be locked ({e})", dir.display())),
            }
        }
    }

    /// A new folder in it, named after `path`.
    fn slot(&self, path: &Path) -> Result<String, Reason> {
        let name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let plain = |c: char| if c.is_ascii_alphanumeric() || "._".contains(c) { c } else { '-' };
        let name: String = name.trim_start_matches(['.', '-']).chars().map(plain).take(60).collect();
        for n in 1..100_000u32 {
            let id = format!("{name}-{n}");
            match std::fs::create_dir(self.dir.join(&id)) {
                Ok(()) => return Ok(id),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(format!("no folder can be made in {} ({e})", self.dir.display())),
            }
        }
        Err(format!("{} is full", self.dir.display()))
    }

    /// Renames `path` into the folder: its own name, or [`GOING`] when it is made again. `looked` is the object the questions were
    /// asked about: another one that stands there by now goes back. Of a worktree git does the rename.
    pub(super) fn put(&self, path: &Path, looked: (u64, u128), fate: Fate, note: &Note, repo: Option<&Repo>) -> Result<Item, Reason> {
        let id = self.slot(path)?;
        let dir = self.dir.join(&id);
        let to = match fate {
            Fate::Deleted => dir.join(GOING),
            Fate::SetAside => dir.join(path.file_name().ok_or("it has no name")?),
        };
        let rename = |from: &Path, to: &Path| match repo {
            Some(repo) => pool::rename(repo, from, to),
            None => std::fs::rename(from, to).map_err(|e| format!("it could not be renamed ({e})")),
        };
        let done = write_note(&dir, note).and_then(|()| rename(path, &to)).and_then(|()| {
            if object_of(&to).is_ok_and(|now| now == looked) {
                return Ok(());
            }
            let why = "another folder was put in its place while it was looked at";
            match rename(&to, path) {
                Ok(()) => Err(why.to_string()),
                Err(e) => Err(format!("{why}; that one is at {} now and could not be put back: {e}", to.display())),
            }
        });
        if let Err(why) = done {
            if to.symlink_metadata().is_err() {
                tidy(&dir);
            }
            return Err(why);
        }
        if let Some(repo) = repo {
            pool::let_go(repo, &to, &note.head, &format!("set aside: `./dev disk back {id}` brings it back"));
        }
        Ok(Item::read(&self.dir, &id))
    }
}

fn write_note(dir: &Path, note: &Note) -> Result<(), Reason> {
    let file = dir.join(NOTE);
    paddock_env::write_atomic(&file, note.render().as_bytes(), false).map_err(|e| format!("{} cannot be written ({e})", file.display()))
}

/// Takes the note and the emptied folder away.
fn tidy(dir: &Path) {
    let gone = std::fs::remove_file(dir.join(NOTE))
        .or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) })
        .and_then(|()| std::fs::remove_dir(dir));
    if let Err(e) = gone {
        eprintln!(
            "::warning::{} could not be removed ({e}); the next clean tries again",
            dir.display()
        );
    }
}

/// Deletes what is called [`GOING`] in `item`, and what is left of the item. Safe to run twice.
pub(super) fn delete(item: &Item) -> Result<(), Reason> {
    let State::Going(note) = &item.state else {
        return Err("it is not being deleted".into());
    };
    let going = item.dir().join(GOING);
    if let Err(first) = super::delete_in_place(&going) {
        return Err(format!("the rest is in {}: {first}", going.display()));
    }
    forget(item, note.as_ref())
}

/// Takes git's entry of a worktree that is gone, the note and the folder.
fn forget(item: &Item, note: Option<&Note>) -> Result<(), Reason> {
    if let Some(n) = note.filter(|n| !n.repo.is_empty()) {
        let repo = Repo::discover(Path::new(&n.repo)).map_err(|e| format!("its repository {} cannot be read ({e})", n.repo))?;
        pool::forget(&repo, &item.dir().join(n.from.file_name().unwrap_or_default()))?;
    }
    tidy(&item.dir());
    Ok(())
}

/// Whether the owner of what `note` is about had his week, `written` being its newest file. `Err` says what it waits for.
pub fn due(note: &Note, written: u64, now: u64) -> Result<(), Reason> {
    let Some(named) = note.named else {
        return Err("nobody was told about it yet: `./dev disk aside` does".into());
    };
    let since = |t: u64| now.saturating_sub(t);
    if since(named) < WEEK.as_secs() {
        return Err(format!("it goes after {}", format_utc(named + WEEK.as_secs())));
    }
    if since(written.max(note.at)) < WEEK.as_secs() {
        return Err("it was written in the last 7 days".into());
    }
    Ok(())
}

/// Every question of the second delete.
fn may_go(note: &Note, at: &Path, seen: &Seen<'_>, apply: bool) -> Result<(), Reason> {
    // The dates first: they cost no walk.
    due(note, 0, seen.now)?;
    // What a test left without a right to read would never get an age. A dry run changes nothing and says that it cannot be read.
    if apply {
        super::unlock(at);
    }
    due(
        note,
        rules::newest_write(at, seen.now.saturating_sub(WEEK.as_secs()) + 1)?,
        seen.now,
    )?;
    in_use(at, at, true, seen)
}

/// What a clean did, or would do, with one thing that was set aside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finished {
    /// It waits, and for what.
    Waits(Reason),
    /// It is deleted (or would be); the bytes that frees.
    Gone(u64),
    /// Its delete stopped, and why.
    Stopped(Reason),
}

/// The second delete: takes `item` when it had its week, and finishes a delete that stopped. Without `apply` it only says so.
pub fn finish(item: &Item, seen: &Seen<'_>, apply: bool) -> Finished {
    let size = |p: &Path| crate::disk::measure::folder_size(p, Duration::from_secs(20)).bytes;
    let (at, bytes) = match &item.state {
        State::Unknown(why) => return Finished::Waits(why.clone()),
        State::Left(_) => (None, 0),
        State::Going(_) => (None, size(&item.dir().join(GOING))),
        State::Waits(note, at) => match may_go(note, at, seen, apply) {
            Err(why) => return Finished::Waits(why),
            Ok(()) => (Some(at), size(at)),
        },
    };
    if !apply {
        return Finished::Gone(bytes);
    }
    #[cfg(test)]
    if let Err(why) = super::only_a_tests_own(&item.dir()) {
        return Finished::Stopped(why);
    }
    let gone = Home::open(&item.home).and_then(|home| {
        // It may have come back meanwhile.
        let now = Item::read(&item.home, &item.id);
        if now.state != item.state {
            return Err("it changed while it was looked at".into());
        }
        if let State::Left(note) = &now.state {
            return forget(&now, note.as_ref()).map(|()| None);
        }
        if let Some(at) = at {
            std::fs::rename(at, item.dir().join(GOING)).map_err(|e| format!("it could not be renamed, so something may use it ({e})"))?;
        }
        drop(home);
        Ok(Some(Item::read(&item.home, &item.id)))
    });
    match gone.and_then(|going| going.map_or(Ok(()), |i| delete(&i))) {
        Ok(()) => Finished::Gone(bytes),
        Err(why) => Finished::Stopped(why),
    }
}

/// Writes into the notes of `items` that they were named now, where that is not said yet.
pub fn named(items: &[Item], now: u64) {
    for item in items {
        let State::Waits(note, _) = &item.state else { continue };
        if note.named.is_some() {
            continue;
        }
        let note = Note {
            named: Some(now),
            ..note.clone()
        };
        let done = Home::open(&item.home).and_then(|_home| {
            let still = matches!(Item::read(&item.home, &item.id).state, State::Waits(..));
            if still { write_note(&item.dir(), &note) } else { Ok(()) }
        });
        if let Err(why) = done {
            eprintln!("::warning::{}: {why}; its week does not begin", item.id);
        }
    }
}

/// What came back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Back {
    /// Where it stands.
    pub path: PathBuf,
    /// The branch of a worktree, when it has it again.
    pub branch: Option<String>,
    /// What is not as before.
    pub note: String,
}

/// Brings `item` back to where it stood, or to `to`.
pub fn back(item: &Item, to: Option<&Path>) -> Result<Back, Reason> {
    #[cfg(test)]
    super::only_a_tests_own(&item.dir())?;
    let _home = Home::open(&item.home)?;
    let (note, at) = match Item::read(&item.home, &item.id).state {
        State::Waits(note, at) => (note, at),
        State::Going(_) => return Err("it is being deleted".into()),
        State::Left(_) => return Err("it is not there any more".into()),
        State::Unknown(why) => return Err(format!("{why}: look into {}", item.dir().display())),
    };
    let path = to.map_or_else(|| note.from.clone(), Path::to_path_buf);
    if path.symlink_metadata().is_ok() {
        return Err(format!("something stands at {}: name another place with --to", path.display()));
    }
    let mut out = Back {
        path: path.clone(),
        branch: None,
        note: String::new(),
    };
    if note.repo.is_empty() {
        std::fs::rename(&at, &path).map_err(|e| format!("it could not be renamed to {} ({e})", path.display()))?;
    } else {
        let repo = Repo::discover(Path::new(&note.repo)).map_err(|e| format!("its repository {} cannot be read ({e})", note.repo))?;
        pool::rename(&repo, &at, &path)?;
        match pool::take_up(&repo, &path, &note.branch, &note.head) {
            Ok(()) if note.branch.is_empty() => {}
            Ok(()) => out.branch = Some(note.branch.clone()),
            Err(why) => out.note = format!("it stands without its branch {}: {why}", note.branch),
        }
    }
    // It counts as used now, so the next clean leaves it alone.
    crate::disk::record::touch(&path);
    if path.is_dir()
        && let Err(e) = paddock_env::file_time::set_modified(&path, std::time::SystemTime::now())
    {
        out.note.push_str(&format!(" (its time could not be set: {e})"));
    }
    tidy(&item.dir());
    Ok(out)
}

/// A note for what is set aside now.
pub(super) fn note_of(path: &Path, class: &str) -> Note {
    Note {
        from: path.to_path_buf(),
        class: class.to_string(),
        at: now_secs(),
        ..Note::default()
    }
}
