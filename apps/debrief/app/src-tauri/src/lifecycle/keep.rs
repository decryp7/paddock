//! What still needs a saved session and a store. This is the one place that answers it: whoever offers, lists or removes one asks here,
//! and the answer for a removal is given under the lock that every save takes, which is held until the store has another name.
//!
//! - **A store** goes only when no window has it open and no session needs it ([`may_go`]). What cannot be found out is not "nobody":
//!   the store stays, with the reason.
//!
//! Saved sessions are read last. A process that ends writes what it hands over first: seen gone, all it wrote is there.

use super::sessions::GOING;
use super::*;
use crate::paths::resolved;
use std::sync::{Arc, MutexGuard};

/// Who asks whether a store may go.
pub(crate) enum Asks<'a> {
    /// This window lets go of it. It had the store for itself, so no other process had it open. Not seen: a separate instance whose own
    /// session reads text that was pasted into the store.
    Window(&'a str),
    /// A clean-up, with a look at a process: whether it may be running.
    CleanUp(&'a dyn Fn(u32) -> bool),
}

/// Why a store stays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Kept {
    /// A window has it open.
    Open,
    /// No window has it open any more, but work that one of them began still uses it.
    InUse,
    /// The process that made it may be running.
    Running,
    /// Another Debrief runs beside this one, or may: what it has open is not known.
    Beside(Beside),
    /// A saved session needs it.
    Session,
    NotKnown(String),
}

impl std::fmt::Display for Kept {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Kept::Open => f.write_str("a window has this store open"),
            Kept::InUse => f.write_str("work that began earlier still uses this store; try again when it has ended"),
            Kept::Running => f.write_str("another Debrief process is using this store"),
            Kept::Beside(beside) => beside.fmt(f),
            Kept::Session => f.write_str("a saved session reopens this store; restore or discard the session first"),
            Kept::NotKnown(why) => f.write_str(why),
        }
    }
}

/// Another Debrief with a folder of its own in [`INSTANCES_DIR`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Beside {
    /// The process that wrote the folder's marker runs.
    Runs,
    /// Whether it runs is not known: a process has the number that names this folder.
    MayRun(String),
}

impl std::fmt::Display for Beside {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Beside::Runs => f.write_str("another Debrief runs beside this one, and what it has open is not known. Close it and try again"),
            Beside::MayRun(name) => write!(
                f,
                "another Debrief may run beside this one, and what it has open is not known. Close it and try again. If no other Debrief \
                 runs, remove the folder {INSTANCES_DIR}/{name} in Debrief's data folder"
            ),
        }
    }
}

/// Whether the Debrief with the folder `name` runs, whose number a process has: its marker says when it started, so another program that
/// got the number later doesn't count. `holder` names the program that has the number now, and `own` is this one's: another Debrief counts
/// whatever its start says, because on Linux the start time of a running process moves when the clock is set (ADR 0136 P9).
fn runs_beside(name: &str, marker: MarkerFile, probe: Probe<'_>, holder: &dyn Fn() -> Option<String>, own: Option<&str>) -> Option<Beside> {
    let may_run = || Some(Beside::MayRun(name.to_string()));
    let MarkerFile::Found(marker) = marker else { return may_run() };
    if marker.started_at.is_none() {
        return may_run();
    }
    let look = probe(marker.pid);
    match alive(&marker, &|_| look) {
        Liveness::Alive => Some(Beside::Runs),
        // It ended just now.
        Liveness::Dead if look == Look::Gone => None,
        Liveness::Unknown => may_run(),
        Liveness::Dead => match (holder(), own) {
            (Some(holder), Some(own)) if holder != own => None,
            _ => may_run(),
        },
    }
}

/// The program that has the number `pid` now.
fn program_of(pid: u32) -> Option<String> {
    paddock_proc::ProcessId::of(pid).and_then(paddock_proc::program_name)
}

/// Who in this process uses a store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeldBy {
    /// A window has it open, or is opening it.
    Window,
    /// The window let go of it; work that it began goes on.
    Work,
}

/// One of the stores that this process uses.
#[derive(Debug)]
pub(super) struct Held {
    number: u64,
    dir: PathBuf,
    by: HeldBy,
}

/// What was found out about one store.
#[derive(Debug)]
struct Facts {
    /// Who in this process uses it; a window before anything else.
    held: Result<Option<HeldBy>, String>,
    /// The process that its name says made it may be running.
    maker_may_run: bool,
    /// Another Debrief process may be running beside this one.
    beside: Result<Option<Beside>, String>,
    /// The sessions that need it: for each the window that has all of it, if one has. An error when one of all sessions cannot be read.
    named_by: Result<Vec<Option<String>>, String>,
}

/// Whether a store may go: the whole rule.
fn may_go(asks: &Asks, facts: &Facts) -> Result<(), Kept> {
    match facts.held.clone().map_err(Kept::NotKnown)? {
        Some(HeldBy::Window) => return Err(Kept::Open),
        Some(HeldBy::Work) => return Err(Kept::InUse),
        None => {}
    }
    if let Asks::CleanUp(_) = asks {
        if facts.maker_may_run {
            return Err(Kept::Running);
        }
        if let Some(beside) = facts.beside.clone().map_err(Kept::NotKnown)? {
            return Err(Kept::Beside(beside));
        }
    }
    // The window's own session goes with it, or names another store from now on.
    let needs_it = |window: &Option<String>| !matches!(asks, Asks::Window(asking) if window.as_deref() == Some(asking));
    match &facts.named_by {
        Err(why) => Err(Kept::NotKnown(why.clone())),
        Ok(sessions) if sessions.iter().any(needs_it) => Err(Kept::Session),
        Ok(_) => Ok(()),
    }
}

/// A store that nothing needs: only [`Lifecycle::free_store`] makes one. While it exists, no session is saved and no window opens a
/// store: so it can only be renamed, which is one step however large it is, and what then goes by [`SetAside`] holds up nobody.
pub(crate) struct FreeStore<'a> {
    dir: PathBuf,
    _no_saves: MutexGuard<'a, Restores>,
}

impl FreeStore<'_> {
    /// Gives the store a name that no window and no session has. An error when that fails, on Windows because a file in it is open: then
    /// it is as it was. What an earlier removal left has such a name already.
    pub(crate) fn set_aside(self) -> std::io::Result<SetAside> {
        let mut name = self.dir.file_name().unwrap_or_default().to_os_string();
        if Path::new(&name).extension().is_some_and(|e| e == GOING) {
            return Ok(SetAside(self.dir));
        }
        name.push(".");
        name.push(GOING);
        let to = self.dir.with_file_name(name);
        std::fs::rename(&self.dir, &to)?;
        Ok(SetAside(to))
    }
}

/// A store on its way out. Its folder is the only thing that may be removed without a question.
#[derive(Debug)]
pub(crate) struct SetAside(PathBuf);

impl SetAside {
    pub(crate) fn remove<R>(self, how: impl FnOnce(&Path) -> R) -> R {
        how(&self.0)
    }
}

/// A window has this store open, or is opening it, or work that it began still uses it. Dropped after the last use.
pub(crate) struct HeldStore {
    life: Arc<Lifecycle>,
    number: u64,
}

impl HeldStore {
    /// The window let go of the store. What still holds it is work that began there.
    pub(crate) fn only_for_work(&self) {
        let held = &mut crate::sync::lock(&self.life.restores).held;
        if let Some(one) = held.iter_mut().find(|one| one.number == self.number) {
            one.by = HeldBy::Work;
        }
    }
}

impl Drop for HeldStore {
    fn drop(&mut self) {
        crate::sync::lock(&self.life.restores).held.retain(|one| one.number != self.number);
    }
}

impl SessionStore {
    /// The stores that the session in `file` needs, by the names it has for them: its own, and those that hold text which it names as a
    /// source (when a store could not be reopened, its session goes on in a new one and still reads the pasted text in the old one).
    /// None when its file went meanwhile.
    pub(super) fn stores_of(&self, file: &Path) -> Result<Vec<PathBuf>, SessionUnread> {
        let Some(session) = self.load(file)? else { return Ok(Vec::new()) };
        let pasted_into = session.sources.iter().flat_map(|source| stores_pasted_into(Path::new(source)));
        let own = session.store.iter().map(Path::new);
        Ok(own.chain(pasted_into).map(Path::to_path_buf).collect())
    }
}

impl Lifecycle {
    /// A window opens the store in `dir`. Asked before the store is made or opened: a removal that runs is done first.
    pub(crate) fn hold(self: &Arc<Self>, dir: &Path) -> HeldStore {
        let mut restores = crate::sync::lock(&self.restores);
        let number = restores.next_held;
        restores.next_held += 1;
        restores.held.push(Held {
            number,
            dir: dir.to_path_buf(),
            by: HeldBy::Window,
        });
        HeldStore {
            life: self.clone(),
            number,
        }
    }

    /// Every saved session that this process can see, and the window that has all of it. A separate instance has its own, and the main one's
    /// are not its own to take.
    fn all_sessions(&self, restores: &Restores) -> Result<Vec<(PathBuf, Option<String>)>, SessionUnread> {
        let Some(own) = &self.sessions else { return Ok(Vec::new()) };
        let window = |number| match restores.sessions.get(&number) {
            Some(At::Of(label)) => Some(label.clone()),
            Some(At::Opening(label)) if super::sessions::planted("a_store_that_two_sessions_name") => Some(label.clone()),
            Some(At::Last | At::Listed(_) | At::Opening(_)) | None => None,
        };
        let ours = own.numbers()?.into_iter().map(|number| (own.file(number), window(number)));
        let mut all: Vec<_> = ours.collect();
        if let Some(main) = self.shared().filter(|_| self.scope == InstanceScope::Separate) {
            all.extend(main.numbers()?.into_iter().map(|number| (main.file(number), None)));
        }
        Ok(all)
    }

    /// The store `dir` in the folder `root` of all stores, if nothing needs it. Everything that removes one goes through this.
    pub(crate) fn free_store(&self, root: &Path, dir: &Path, asks: &Asks) -> Result<FreeStore<'_>, Kept> {
        let restores = crate::sync::lock(&self.restores);
        self.look(&restores, root, dir, asks)?;
        Ok(FreeStore {
            dir: dir.to_path_buf(),
            _no_saves: restores,
        })
    }

    /// Why the store `dir` stays, for a list; none when it may go.
    pub(crate) fn why_kept(&self, root: &Path, dir: &Path, asks: &Asks) -> Option<Kept> {
        self.look(&crate::sync::lock(&self.restores), root, dir, asks).err()
    }

    fn look(&self, restores: &Restores, root: &Path, dir: &Path, asks: &Asks) -> Result<(), Kept> {
        let real = |p: &Path| resolved(p).map_err(|e| format!("whether something still needs it is not known ({})", reason(&e)));
        let top = real(root).map_err(Kept::NotKnown)?;
        let dir = real(dir).map_err(Kept::NotKnown)?;
        // The folder that Debrief made there: an opened `.debriefz` is a store one folder deeper.
        let made = dir.strip_prefix(&top).ok().and_then(|below| below.components().next());
        let Some(made) = made.map(|name| top.join(name)) else {
            return Err(Kept::NotKnown("it does not lie in the folder of the stores".into()));
        };
        // Whether one of these stores lies in it.
        let holds_one = |stores: &[PathBuf]| -> Result<bool, String> {
            let inside: Result<Vec<bool>, String> = stores.iter().map(|store| Ok(real(store)?.starts_with(&dir))).collect();
            Ok(inside?.contains(&true))
        };
        let held_by = |by: HeldBy| {
            let dirs: Vec<PathBuf> = restores.held.iter().filter(|one| one.by == by).map(|one| one.dir.clone()).collect();
            holds_one(&dirs)
        };
        let held = held_by(HeldBy::Window).and_then(|window| match window {
            true => Ok(Some(HeldBy::Window)),
            false => Ok(held_by(HeldBy::Work)?.then_some(HeldBy::Work)),
        });
        let (maker_may_run, beside) = match asks {
            Asks::Window(_) => (false, Ok(None)),
            Asks::CleanUp(may_run) => (crate::engine::scratch_pid(&made).is_some_and(may_run), self.beside(may_run)),
        };
        let facts = Facts {
            held,
            maker_may_run,
            beside,
            named_by: self.named_by(restores, asks, &holds_one),
        };
        may_go(asks, &facts)
    }

    /// The sessions with a store for which `holds_one` says yes. Read last, after the look at the processes.
    fn named_by(
        &self,
        restores: &Restores,
        asks: &Asks,
        holds_one: &dyn Fn(&[PathBuf]) -> Result<bool, String>,
    ) -> Result<Vec<Option<String>>, String> {
        let Some(sessions) = &self.sessions else { return Ok(Vec::new()) };
        if matches!((asks, self.scope), (Asks::CleanUp(_), InstanceScope::Separate)) {
            return Err(SessionUnread::OtherInstance.to_string());
        }
        let mut naming = Vec::new();
        for (file, window) in self.all_sessions(restores).map_err(|unread| unread.to_string())? {
            let stores = sessions.stores_of(&file).map_err(|unread| unread.to_string())?;
            if holds_one(&stores).map_err(|why| SessionUnread::store_lost(&sessions.dir, &file, why).to_string())? {
                naming.push(window);
            }
        }
        Ok(naming)
    }

    /// Another Debrief that runs beside this one, or may. Each has a folder with its process id, and its marker in it.
    pub(super) fn beside(&self, may_run: &dyn Fn(u32) -> bool) -> Result<Option<Beside>, String> {
        let Some(data) = &self.data else { return Ok(None) };
        let unread = |e: std::io::Error| format!("whether another Debrief runs beside this one is not known ({})", reason(&e));
        let instances = match there(std::fs::read_dir(data.join(INSTANCES_DIR))) {
            There::Yes(instances) => instances,
            There::No => return Ok(None),
            There::NotKnown(why) => return Err(unread(why)),
        };
        for instance in instances {
            let instance = instance.map_err(unread)?;
            let name = instance.file_name();
            let Some((name, pid)) = name.to_str().and_then(|n| Some((n, n.parse::<u32>().ok()?))) else {
                continue;
            };
            // One with this process's id is left over from an earlier process.
            if pid == self.own.pid || !may_run(pid) {
                continue;
            }
            let marker = MarkerFile::read(&instance.path().join(MARKER));
            let own = program_of(self.own.pid);
            if let Some(beside) = runs_beside(name, marker, &os_probe, &|| program_of(pid), own.as_deref()) {
                return Ok(Some(beside));
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
pub(crate) mod tests;
