//! What still needs a saved session and a store. This is the one place that answers it: whoever offers, lists or removes one asks here,
//! and the answer for a removal is given under the lock that every save takes, which is held until the store has another name.
//!
//! - **A session** waits, belongs to a window of this run, or needs no answer any more ([`SessionIs`]).
//! - **A store** goes only when no window has it open and no session needs it ([`may_go`]). What cannot be found out is not "nobody":
//!   the store stays, with the reason.
//!
//! Saved sessions are read last. A process that ends writes what it hands over first: seen gone, all it wrote is there.

use super::*;
use crate::paths::resolved;
use std::sync::{Arc, MutexGuard};

/// What a saved session is for this run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum SessionIs {
    /// What this window saved in this run.
    Autosave(String),
    /// Nobody has it whole in a place of its own yet; some window may have it in hand.
    Waits(Option<Given>),
    /// Restored, dismissed, or of a run that ended well: it can be opened again as the last session, until it is cleaned up.
    Answered,
}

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
    /// The sessions that need it. An error when one of all sessions cannot be read.
    named_by: Result<Vec<SessionIs>, String>,
}

/// Whether a store may go: the whole rule.
fn may_go(asks: &Asks, scope: InstanceScope, facts: &Facts) -> Result<(), Kept> {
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
    let needs_it = |session: &SessionIs| match (session, asks) {
        (SessionIs::Autosave(of), Asks::Window(asking)) => of != asking,
        (SessionIs::Autosave(_), Asks::CleanUp(_)) => true,
        // The window that restored all of it has it. A separate instance only borrows it: the main one goes on offering it.
        (SessionIs::Waits(Some(Given::Done(by))), Asks::Window(asking)) => by != asking || scope == InstanceScope::Separate,
        (SessionIs::Waits(_), _) => true,
        (SessionIs::Answered, Asks::Window(_)) => false,
        (SessionIs::Answered, Asks::CleanUp(_)) => true,
    };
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

/// How the name of a store ends while it is removed. What a removal leaves is a store that nothing needs: the next start removes it.
const GOING: &str = "going";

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

/// The windows whose session of an earlier run is still in their own folder: it has to get to the recovered ones before they save.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Stayed {
    These(BTreeSet<String>),
    /// The sessions of the run before could not be listed: any window's may be one, except of those that were looked at since.
    AnyBut(BTreeSet<String>),
}

impl Default for Stayed {
    fn default() -> Stayed {
        Stayed::These(BTreeSet::new())
    }
}

impl Stayed {
    pub(super) fn holds(&self, label: &str) -> bool {
        match self {
            Stayed::These(labels) => labels.contains(label),
            Stayed::AnyBut(seen) => !seen.contains(label),
        }
    }

    /// Nothing of an earlier run lies in the folder of the window `label` any more.
    pub(super) fn cleared(&mut self, label: &str) {
        match self {
            Stayed::These(labels) => drop(labels.remove(label)),
            Stayed::AnyBut(seen) => drop(seen.insert(label.to_string())),
        }
    }

    pub(super) fn among(&self, windows: &[String]) -> Vec<String> {
        windows.iter().filter(|label| self.holds(label)).cloned().collect()
    }
}

/// One saved session: its file, and what it is.
pub(super) type Saved = (PathBuf, SessionIs);

impl SessionStore {
    /// Every saved session. An error when not all of them could be found.
    pub(super) fn sessions(&self, restores: &Restores) -> Result<Vec<Saved>, SessionUnread> {
        let (listed, restored) = (self.windows()?, self.restored());
        let saved = self.files(SESSIONS_DIR)?.into_iter().map(|(label, file)| {
            let is = if restores.stayed.holds(&label) {
                SessionIs::Waits(None)
            } else if listed.contains(&label) {
                SessionIs::Autosave(label)
            } else {
                SessionIs::Answered
            };
            (file, is)
        });
        let recovered = self.files(RECOVERED_DIR)?.into_iter().map(|(name, file)| {
            let is = if restored.contains(&name) {
                SessionIs::Answered
            } else {
                SessionIs::Waits(restores.given.get(&name).cloned())
            };
            (file, is)
        });
        Ok(saved.chain(recovered).collect())
    }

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

    /// Every saved session that this process can see. A separate instance has its own, and borrows from the main one: what that one's
    /// windows saved is not its own to take.
    fn all_sessions(&self, restores: &Restores) -> Result<Vec<Saved>, SessionUnread> {
        let Some(own) = &self.sessions else { return Ok(Vec::new()) };
        let mut all = own.sessions(restores)?;
        if let Some(main) = self.shared().filter(|_| self.scope == InstanceScope::Separate) {
            let theirs = main.sessions(&Restores::default())?.into_iter();
            all.extend(theirs.map(|(file, is)| match is {
                SessionIs::Autosave(_) => (file, SessionIs::Waits(None)),
                SessionIs::Waits(_) | SessionIs::Answered => (file, is),
            }));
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
        may_go(asks, self.scope, &facts)
    }

    /// The sessions with a store for which `holds_one` says yes. Read last, after the look at the processes.
    fn named_by(
        &self,
        restores: &Restores,
        asks: &Asks,
        holds_one: &dyn Fn(&[PathBuf]) -> Result<bool, String>,
    ) -> Result<Vec<SessionIs>, String> {
        let Some(sessions) = &self.sessions else { return Ok(Vec::new()) };
        if matches!((asks, self.scope), (Asks::CleanUp(_), InstanceScope::Separate)) {
            return Err(SessionUnread::OtherInstance.to_string());
        }
        let mut naming = Vec::new();
        for (file, is) in self.all_sessions(restores).map_err(|unread| unread.to_string())? {
            let stores = sessions.stores_of(&file).map_err(|unread| unread.to_string())?;
            if holds_one(&stores).map_err(|why| SessionUnread::store_lost(&sessions.dir, &file, why).to_string())? {
                naming.push(is);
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

    /// The sessions that were not restored yet and that no window has: what Debrief offers, after a crash or not. None in a separate
    /// instance: they are the main one's.
    pub(crate) fn waiting(&self) -> Vec<(String, PathBuf)> {
        self.offered(&crate::sync::lock(&self.restores)).unwrap_or_else(|unread| {
            log::warn!("No saved session can be offered, and none is removed: {unread}");
            Vec::new()
        })
    }

    /// [`Lifecycle::waiting`], or why it is not known.
    pub(super) fn offered(&self, restores: &Restores) -> Result<Vec<(String, PathBuf)>, SessionUnread> {
        let Some(sessions) = self.sessions.as_ref().filter(|_| self.scope == InstanceScope::Main) else {
            return Ok(Vec::new());
        };
        let all = sessions.sessions(restores)?.into_iter();
        Ok(all
            .filter(|(_, is)| *is == SessionIs::Waits(None))
            .filter_map(|(file, _)| Some((sessions.recovered_name(&file)?, file)))
            .filter(|(name, _)| sessions.holds_session(RECOVERED_DIR, name))
            .collect())
    }

    /// The folders of the sessions that still wait to be restored, for whoever lists saved sessions: those that a window has and did
    /// not save yet among them. An error when they are not known.
    pub fn waiting_folders(&self) -> Result<WaitingSessions, SessionUnread> {
        let Some(sessions) = self.known_sessions()? else {
            return Ok(WaitingSessions::default());
        };
        let all = sessions.sessions(&crate::sync::lock(&self.restores))?;
        let waiting = all.into_iter().filter(|(_, is)| matches!(is, SessionIs::Waits(_)));
        let folders = waiting.filter_map(|(file, _)| Some(file.parent()?.to_path_buf()));
        Ok(WaitingSessions(folders.collect()))
    }

    /// Runs `remove` if the saved session in `folder` may go by the line of the clean-up that it was chosen on: that of the sessions
    /// that wait, or that of all others. Else the reason.
    pub(crate) fn remove_session(&self, folder: &Path, as_waiting: bool, remove: &mut dyn FnMut()) -> Result<(), String> {
        let restores = crate::sync::lock(&self.restores);
        let Some(sessions) = self.known_sessions().map_err(|unread| unread.to_string())? else {
            return Err("Debrief has no folder for saved sessions".into());
        };
        let real = |p: &Path| resolved(p).map_err(|e| format!("where it is could not be found out ({})", reason(&e)));
        let folder = real(folder)?;
        let mut is = None;
        for (file, one) in sessions.sessions(&restores).map_err(|unread| unread.to_string())? {
            if file.parent().map(real).transpose()?.as_ref() == Some(&folder) {
                is = Some(one);
            }
        }
        let stays = match (is, as_waiting) {
            (Some(SessionIs::Waits(Some(Given::Queued | Given::Opening(_)))), _) => {
                "a window is opening this session; try again when it is open"
            }
            (Some(SessionIs::Autosave(_)), _) => "a window saved it in this run",
            (Some(SessionIs::Waits(_)), false) => "it waits to be restored: “Sessions that wait to be restored” clears it",
            (Some(SessionIs::Answered) | None, true) => "it does not wait to be restored any more",
            (Some(SessionIs::Waits(_)), true) | (Some(SessionIs::Answered) | None, false) => {
                remove();
                return Ok(());
            }
        };
        Err(stays.into())
    }
}

#[cfg(test)]
pub(crate) mod tests;
