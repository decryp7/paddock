//! What may hold somebody's work is not deleted but **set aside**: renamed into a folder of ours beside it, named in a view, and deleted
//! a week after that (roadmap 1116). `./dev disk back` brings it back until then.
//!
//! `<parent>/.paddock-set-aside/<id>/` holds [`NOTE`] and the thing itself under its old name. The note is written before the rename, so
//! what is there always says where it came from. While it is deleted the thing is called [`GOING`]: one more rename, so a delete that
//! stops leaves something that cannot be brought back half, and the next clean goes on with it. What is made again ([`super::made_again`])
//! gets that name at once ([`delete_now`]).
//!
//! The second delete ([`finish`]) asks whether the week is over ([`due`]), whether a process uses it, and of a worktree whether somebody
//! worked in it ([`pool::untouched`]). Git's entry of a worktree goes before its files, and only here: an entry whose folder is not
//! where it was put is somebody's, so it stays and is named.

use super::made_again::made_again;
use super::rules::NoAge;
use super::{Did, Reason, Rest, Seen, in_use, rules, step};
use crate::release_isolation::identity::object_of;
use crate::worktree::expiry::says_absent;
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
    /// When a person was first shown it; the week counts from then.
    pub named: Option<u64>,
    /// How much it holds, measured when it was set aside.
    pub bytes: Option<u64>,
    /// Of a worktree: git was told to end it, so what is left of its entry may be half ([`pool::forget`]).
    pub ending: bool,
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
            ("bytes", self.bytes.map_or_else(String::new, |b| b.to_string())),
            ("ending", if self.ending { "yes" } else { "" }.to_string()),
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
            bytes: s("bytes").parse().ok(),
            ending: s("ending") == "yes",
        })
    }
}

/// How far a thing is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// It is there, whole, at this path.
    Waits(Note, PathBuf),
    /// It is being deleted, or a delete of it stopped.
    Going(Note),
    /// The note is there and the thing is not: deleted or moved by hand, brought back half way, or never renamed.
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
    /// Its folder, which holds the note and the thing; `./dev disk back` takes this path too.
    pub fn dir(&self) -> PathBuf {
        self.home.join(&self.id)
    }

    /// The one named `id` in the set-aside folder `home`, as it is now.
    pub fn read(home: &Path, id: &str) -> Item {
        let dir = home.join(id);
        // Only "nothing is there" says that a thing is gone; whatever else fails is not known.
        let there = |p: &Path| match p.symlink_metadata() {
            Ok(_) => Ok(true),
            Err(e) if says_absent(p, &e) => Ok(false),
            Err(e) => Err(format!("{} cannot be looked at ({e})", p.display())),
        };
        let file = dir.join(NOTE);
        let note = match std::fs::read_to_string(&file) {
            Ok(text) => Note::parse(&text).map(Some),
            Err(e) if says_absent(&file, &e) => Ok(None),
            Err(e) => Err(e.to_string()),
        };
        let told = || -> Result<State, Reason> {
            let going = there(&dir.join(GOING))?;
            match note.map_err(|why| format!("its note cannot be read ({why})"))? {
                Some(n) if going => Ok(State::Going(n)),
                Some(n) => {
                    let at = dir.join(n.from.file_name().unwrap_or_default());
                    Ok(if there(&at)? { State::Waits(n, at) } else { State::Left(Some(n)) })
                }
                None => match std::fs::read_dir(&dir).map(|mut d| d.next().is_none()) {
                    Ok(true) => Ok(State::Left(None)),
                    Ok(false) => Err("it has no note".into()),
                    Err(e) => Err(format!("it cannot be read ({e})")),
                },
            }
        };
        let state = told().unwrap_or_else(State::Unknown);
        Item {
            home: home.to_path_buf(),
            id: id.to_string(),
            state,
        }
    }
}

/// Everything in the set-aside folder `home`, by name; none when there is no such folder. The paths are the real ones, as the system
/// names an open file: the temp folder of a Mac is reached through a link.
pub fn items(home: &Path) -> Result<Vec<Item>, Reason> {
    let real = home.parent().and_then(|p| paddock_env::winpath::real(p).ok()).map(|p| p.join(DIR));
    let home = real.as_deref().unwrap_or(home);
    let unread = |e: std::io::Error| {
        format!(
            "{} cannot be read ({e}), so what is set aside there is not known. Next step: let your user read it, then run the command again",
            home.display()
        )
    };
    let entries = match std::fs::read_dir(home) {
        Ok(d) => d,
        Err(e) if says_absent(home, &e) => return Ok(Vec::new()),
        Err(e) => return Err(unread(e)),
    };
    // Through a link it is another folder's.
    if !home.symlink_metadata().map_err(unread)?.is_dir() {
        return Err(format!(
            "{} is a link, so what is behind it is not looked at. Next step: delete the link",
            home.display()
        ));
    }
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
        #[cfg(test)]
        super::only_a_tests_own(&dir)?;
        match std::fs::create_dir(&dir) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(format!("{} cannot be made ({e})", dir.display())),
            _ => Home::open(&dir),
        }
    }

    fn open(dir: &Path) -> Result<Home, Reason> {
        #[cfg(test)]
        super::only_a_tests_own(dir)?;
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

    /// A new folder in it, named after `path` and the time: a name is never used twice, so whoever still ends the first of a name cannot
    /// take the note of the next.
    fn slot(&self, path: &Path) -> Result<String, Reason> {
        let name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        let plain = |c: char| if c.is_ascii_alphanumeric() || "._".contains(c) { c } else { '-' };
        let name: String = name.trim_start_matches(['.', '-']).chars().map(plain).take(60).collect();
        let since = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default();
        let day: String = format_utc(since.as_secs()).chars().filter(char::is_ascii_digit).collect();
        for n in u64::from(since.subsec_millis())..100_000 {
            let id = format!("{name}-{day}-{n:03}");
            match std::fs::create_dir(self.dir.join(&id)) {
                Ok(()) => return Ok(id),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(format!("no folder can be made in {} ({e})", self.dir.display())),
            }
        }
        Err(format!("{} is full", self.dir.display()))
    }

    /// Renames `path` into the folder. `looked` is the object the questions were asked about: another one that stands there by now goes
    /// back. Of a worktree git does the rename.
    pub(super) fn put(&self, path: &Path, looked: (u64, u128), note: &Note, repo: Option<&Repo>) -> Result<Item, Reason> {
        let name = path.file_name().ok_or("it has no name")?;
        // What the note cannot say cannot be found again.
        if path.to_str().is_none() || note.from.to_str().is_none() {
            return Err("its path is no valid text, so the note of where it stood cannot be written; rename it".into());
        }
        let id = self.slot(path)?;
        step("slot");
        let dir = self.dir.join(&id);
        let to = dir.join(name);
        let rename = |from: &Path, to: &Path| match repo {
            Some(repo) => pool::rename(repo, from, to),
            None => std::fs::rename(from, to).map_err(|e| format!("it could not be renamed ({e})")),
        };
        let noted = write_note(&dir, note).inspect(|()| step("noted"));
        let done = noted.and_then(|()| rename(path, &to)).and_then(|()| {
            step("renamed");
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
            pool::let_go(repo, &to, &dir, &note.head);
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
        .inspect(|()| step("note gone"))
        .and_then(|()| std::fs::remove_dir(dir));
    if let Err(e) = gone {
        eprintln!(
            "::warning::{} could not be removed ({e}); the next clean tries again",
            dir.display()
        );
    }
}

/// Deletes `item`, which was just set aside and is made again. Nobody finds it under its old name now, so the closed list is asked once
/// more: what somebody put into it while the slow questions were asked is on none, and then all of it waits its week.
pub(super) fn delete_now(item: &Item) -> Result<Did, Reason> {
    let State::Waits(_, at) = &item.state else {
        return Err("it is not there any more".into());
    };
    if made_again(at) != Ok(true) || std::fs::rename(at, item.dir().join(GOING)).is_err() {
        weigh(item);
        return Ok(Did::SetAside(item.id.clone()));
    }
    step("going");
    delete(&Item::read(&item.home, &item.id))
}

/// Deletes what is called [`GOING`] in `item`, and what is left of the item: git's entry of a worktree first, because only that says
/// whether somebody worked in it. When somebody did, the thing gets its name back and stays. Safe to run twice.
fn delete(item: &Item) -> Result<Did, Reason> {
    let State::Going(note) = &item.state else {
        return Err("it is not being deleted".into());
    };
    let going = item.dir().join(GOING);
    let write = |ending| write_note(&item.dir(), &Note { ending, ..note.clone() });
    if let Some(repo) = repo_of(note)? {
        match pool::forget(&repo, &item.dir(), &going, note, || write(true)) {
            Ok(()) => {}
            Err(pool::Stays::Begun(why)) => return Ok(Did::Partly(Rest { at: going, why })),
            Err(pool::Stays::Whole(why)) => {
                let own = item.dir().join(note.from.file_name().unwrap_or_default());
                // The mark first: with it the next clean would not ask again.
                let named = write(false).and_then(|()| std::fs::rename(&going, own).map_err(|e| e.to_string()));
                return Err(match named {
                    Ok(()) => why,
                    Err(e) => format!("{why}; it is called {} now ({e})", going.display()),
                });
            }
        }
    }
    step("forgotten");
    if let Err(why) = super::delete_in_place(&going) {
        return Ok(Did::Partly(Rest { at: going, why }));
    }
    step("deleted");
    tidy(&item.dir());
    Ok(Did::Deleted)
}

/// The repository of a worktree, by its note; `None` for anything else.
fn repo_of(note: &Note) -> Result<Option<Repo>, Reason> {
    if note.repo.is_empty() {
        return Ok(None);
    }
    let found = Repo::discover(Path::new(&note.repo));
    found
        .map(Some)
        .map_err(|e| format!("its repository {} cannot be read ({e})", note.repo))
}

/// Where the worktree of `note` stands, which is not in `item` any more; `None`: git lists none, and none lies where it was. It is
/// at the place git names, or where it stood when git was stopped on the way back.
fn stands(repo: &Repo, item: &Item, note: &Note) -> Result<Option<PathBuf>, Reason> {
    let there = |p: &Path| p.symlink_metadata().is_ok();
    let entry = pool::entry_of(repo, &item.dir())?.map(|e| PathBuf::from(e.path));
    if let Some(at) = entry.as_ref().filter(|at| there(at)) {
        return Ok(Some(at.clone()));
    }
    if pool::half_moved(repo, &note.from) {
        return Ok(Some(note.from.clone()));
    }
    let Some(at) = entry else { return Ok(None) };
    let git = format!("git -C {}", note.repo);
    Err(format!(
        "it is not there, and git still lists it. If you moved it, run `{git} worktree repair <where it is>` and then {}; if you \
         deleted it, run `{git} worktree remove --force --force {}`",
        pool::way_back(&item.dir()),
        at.display()
    ))
}

/// What a note without its thing still stands for: nothing (`Ok`), or a worktree. `Err` says what to do then.
fn nobody_has_it(item: &Item, note: Option<&Note>) -> Result<(), Reason> {
    let Some(note) = note else { return Ok(()) };
    let Some(repo) = repo_of(note)? else { return Ok(()) };
    match stands(&repo, item, note)? {
        None => Ok(()),
        Some(at) => Err(format!(
            "it stands at {} and is not all back yet: {} finishes that",
            at.display(),
            pool::way_back(&item.dir())
        )),
    }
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

/// Every question of the second delete. What a test left without a right to read would never get an age, so with `apply` the rights are
/// given then, and only then: what stays keeps them.
fn may_go(item: &Item, note: &Note, at: &Path, seen: &Seen<'_>, apply: bool) -> Result<(), Reason> {
    in_use(
        at,
        at,
        true,
        &Seen {
            processes: seen.processes.clone(),
            renames: apply,
            ..*seen
        },
    )?;
    if let Some(repo) = repo_of(note)?
        && pool::untouched(&repo, &item.dir(), at, note)?.is_none()
    {
        if pool::half_moved(&repo, at) {
            return Err(format!(
                "git was stopped while it moved it: {} brings it back",
                pool::way_back(&item.dir())
            ));
        }
        return Err(
            "git does not list it any more, so whether somebody worked in it is not known; look into it, and delete it by hand".into(),
        );
    }
    let enough = seen.now.saturating_sub(WEEK.as_secs()) + 1;
    let newest = || match note.repo.is_empty() {
        true => rules::newest_write(at, enough),
        // Of a worktree git's own files count too.
        false => rules::last_sign(at, enough),
    };
    let written = match newest() {
        Err(NoAge::Unread(_)) if apply => {
            super::unlock(at);
            newest()
        }
        other => other,
    };
    due(note, written?, seen.now)
}

/// What a clean did, or would do, with one thing that was set aside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Finished {
    /// Its week is not over, or has not begun.
    Waits(Reason),
    /// Its week is over and it stays, and why.
    Kept(Reason),
    /// What it is cannot be told, and why; it stays.
    Unknown(Reason),
    /// It went, or would go, whole or in part; the bytes it had.
    Went(Did, u64),
    /// Only its note was left, which went too.
    Tidied,
}

/// The second delete: takes `item` when it had its week, and finishes a delete that stopped. Without `apply` it only says so.
pub fn finish(item: &Item, seen: &Seen<'_>, apply: bool) -> Finished {
    let size = |p: &Path| crate::disk::measure::folder_size(p, Duration::from_secs(20)).bytes;
    let bytes = match &item.state {
        State::Unknown(why) => return Finished::Unknown(why.clone()),
        State::Left(note) => {
            if let Err(why) = nobody_has_it(item, note.as_ref()) {
                return Finished::Kept(why);
            }
            0
        }
        State::Going(note) => {
            let going = item.dir().join(GOING);
            // The delete itself asks this, and gives the thing its name back; a look only says it.
            let asked = || match repo_of(note)? {
                Some(repo) => pool::untouched(&repo, &item.dir(), &going, note).map(|_| ()),
                None => Ok(()),
            };
            if !apply && let Err(why) = asked() {
                return Finished::Kept(why);
            }
            size(&going)
        }
        State::Waits(note, at) => {
            // The dates first: they cost no walk.
            if let Err(why) = due(note, 0, seen.now) {
                return Finished::Waits(why);
            }
            if let Err(why) = may_go(item, note, at, seen, apply) {
                return Finished::Kept(why);
            }
            size(at)
        }
    };
    let left = matches!(item.state, State::Left(_));
    if !apply {
        return if left {
            Finished::Tidied
        } else {
            Finished::Went(Did::Deleted, bytes)
        };
    }
    let going = Home::open(&item.home).and_then(|_home| {
        // It may have come back meanwhile.
        if Item::read(&item.home, &item.id).state != item.state {
            return Err("it changed while it was looked at".into());
        }
        match &item.state {
            State::Left(_) => tidy(&item.dir()),
            State::Waits(_, at) => std::fs::rename(at, item.dir().join(GOING))
                .map_err(|e| format!("it could not be renamed, so something may use it ({e})"))?,
            _ => {}
        }
        step("going");
        Ok(Item::read(&item.home, &item.id))
    });
    match going {
        Err(why) => Finished::Kept(why),
        Ok(_) if left => Finished::Tidied,
        Ok(now) => delete(&now).map_or_else(Finished::Kept, |did| Finished::Went(did, bytes)),
    }
}

/// Changes the note of `item` when it still waits as it was read, and gives the item as it is then.
fn renote(item: &Item, change: impl FnOnce(&mut Note)) -> Result<Item, Reason> {
    let State::Waits(note, _) = &item.state else {
        return Err("it does not wait".into());
    };
    let _home = Home::open(&item.home)?;
    if Item::read(&item.home, &item.id).state != item.state {
        return Err("it changed meanwhile".into());
    }
    let mut note = note.clone();
    change(&mut note);
    write_note(&item.dir(), &note)?;
    Ok(Item::read(&item.home, &item.id))
}

/// Begins the week of those of `items` that nobody was shown yet, and gives all of them as their notes say it now.
pub fn named(items: Vec<Item>, now: u64) -> Vec<Item> {
    let begin = |item: Item| match &item.state {
        State::Waits(note, _) if note.named.is_none() => renote(&item, |n| n.named = Some(now)).unwrap_or_else(|why| {
            eprintln!("::warning::{}: {why}; its week does not begin", item.id);
            item
        }),
        _ => item,
    };
    items.into_iter().map(begin).collect()
}

/// Writes down how much `item` holds, for whoever says it later without a walk. Not measured: the note stays without it.
pub(super) fn weigh(item: &Item) {
    let State::Waits(_, at) = &item.state else { return };
    let size = crate::disk::measure::folder_size(at, Duration::from_secs(20));
    if !size.partial
        && let Err(why) = renote(item, |n| n.bytes = Some(size.bytes))
    {
        eprintln!("note: how much {} holds was not written down ({why})", item.id);
    }
}

/// What came back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Back {
    /// Where it stands.
    pub path: PathBuf,
    /// The branch of a worktree, when it has it again.
    pub branch: Option<String>,
    /// It is a worktree.
    pub worktree: bool,
    /// What is not as before.
    pub note: String,
}

/// Brings `item` back to where it stood, or to `to`.
pub fn back(item: &Item, to: Option<&Path>) -> Result<Back, Reason> {
    let _home = Home::open(&item.home)?;
    let (note, at) = match Item::read(&item.home, &item.id).state {
        State::Waits(note, at) => (note, Some(at)),
        // A way back that stopped, or a worktree moved by hand that git found again.
        State::Left(Some(note)) if !note.repo.is_empty() => (note, None),
        State::Going(_) => return Err("it is being deleted".into()),
        State::Left(_) => return Err("it is not there any more".into()),
        State::Unknown(why) => return Err(format!("{why}: look into {}", item.dir().display())),
    };
    let repo = repo_of(&note)?;
    let path = match (&at, &repo) {
        (None, Some(repo)) => {
            let stands = stands(repo, item, &note)?.ok_or("it is not there any more")?;
            pool::relink(repo, &stands)?;
            stands
        }
        _ => to.map_or_else(|| note.from.clone(), Path::to_path_buf),
    };
    if at.is_some() && path.symlink_metadata().is_ok() {
        return Err(format!("something stands at {}: name another place with --to", path.display()));
    }
    let mut out = Back {
        path: path.clone(),
        branch: None,
        worktree: repo.is_some(),
        note: String::new(),
    };
    match (&repo, &at) {
        (None, Some(at)) => {
            std::fs::rename(at, &path).map_err(|e| format!("it could not be renamed to {} ({e})", path.display()))?;
            step("back");
        }
        (Some(repo), at) => {
            if let Some(at) = at {
                pool::relink(repo, at)?;
                pool::rename(repo, at, &path)?;
                step("back");
            }
            match pool::take_up(repo, &path, &note.branch, &note.head) {
                Ok(()) if note.branch.is_empty() => {}
                Ok(()) => out.branch = Some(note.branch.clone()),
                Err(why) => out.note = why,
            }
        }
        (None, None) => {}
    }
    // It counts as used now, so the next clean leaves it alone.
    crate::disk::record::touch(&path);
    step("touched");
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
