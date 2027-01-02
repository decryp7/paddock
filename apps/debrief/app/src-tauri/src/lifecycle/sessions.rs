//! The saved work of the windows.
//!
//! Each piece of work has a folder with a number of its own, `sessions/<number>/`. While it is there, the work is open, and the next start
//! opens it: no list says so, and nobody asks how the last run ended. So an end removes nothing.
//!
//! - **While a start opens it,** a file [`OPENING`] lies in it. It goes once the window shows the work and goes on answering
//!   ([`Lifecycle::opened_well`]). A start that finds the file there doesn't open the session by itself: that may be what ended Debrief.
//!   It is listed instead, with the reason, and its file stays as it is until the person opens or removes it.
//! - **New work gets a new number,** so it is never written over what could not be opened.
//! - **Work that goes** gets another name first, `<number>.going`, in one step. What a break-off leaves of it goes at the next start, and its
//!   store too, because no session names that one any more.
//!
//! A separate instance (`--new-instance`) has a `sessions` folder of its own, which goes with it ([`Lifecycle::hand_over`]).

use super::*;
use std::ffi::OsStr;
use std::io::ErrorKind;

pub(super) const SESSION_FILE: &str = "last-session.debriefproj";
pub(super) const SESSIONS_DIR: &str = "sessions";
/// Lies beside the session while a start opens it.
pub(super) const OPENING: &str = "opening";
/// How the name of a folder ends while it is removed.
pub(super) const GOING: &str = "going";

/// Takes one guard out for the test of this name.
pub(crate) fn planted(test: &str) -> bool {
    std::env::args().any(|a| a.contains(test))
}

/// The number of one piece of work: the name of its folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Number(u64);

impl std::fmt::Display for Number {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl Number {
    /// Only as Debrief writes it: two names never mean one number.
    fn of_folder(name: &OsStr) -> Option<Number> {
        let name = name.to_str()?;
        let number = Number(name.parse().ok()?);
        (number.to_string() == name || planted("a_folder_with_another_name_is_no_session")).then_some(number)
    }
}

/// Why a session isn't opened by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotOpened {
    /// A start, this one or an earlier one, began to open it and did not get to the end.
    NotCompletely,
    /// Whether an earlier start got to the end is not known.
    NotKnown(String),
    /// That it is being opened could not be written down, so a start that it ends would open it again and again.
    NotNoted(String),
    SafeMode,
}

impl std::fmt::Display for NotOpened {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NotOpened::NotCompletely => f.write_str("It was not opened completely."),
            NotOpened::NotKnown(why) => write!(f, "Whether it was opened completely is not known ({why})."),
            NotOpened::NotNoted(why) => write!(f, "Debrief could not write in its folder ({why})."),
            NotOpened::SafeMode => f.write_str("In safe mode Debrief opens nothing by itself."),
        }
    }
}

/// Where a session stands in this run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum At {
    /// It was open last: this start opens it.
    Last,
    /// Listed for the person, who opens or removes it.
    Listed(NotOpened),
    /// This window opens it; whether that works is not known yet.
    Opening(String),
    /// This window has all of it and saves here.
    Of(String),
}

/// The folders on the disk. Plain files; testable without an app.
pub struct SessionStore {
    pub(super) dir: PathBuf,
}

/// What lies in the folder of the sessions.
#[derive(Debug, Default, PartialEq, Eq)]
struct Found {
    /// Each with a session, or one that cannot be looked at.
    sessions: Vec<Number>,
    /// Numbers that new work must not get.
    taken: Vec<Number>,
    going: Vec<PathBuf>,
}

impl SessionStore {
    pub fn new(data: PathBuf) -> SessionStore {
        SessionStore { dir: data }
    }

    fn folder(&self, number: Number) -> PathBuf {
        self.dir.join(SESSIONS_DIR).join(number.to_string())
    }

    pub(super) fn file(&self, number: Number) -> PathBuf {
        self.folder(number).join(SESSION_FILE)
    }

    /// The number of the session that `file` is, if it is one of these.
    fn number_of(&self, file: &Path) -> Option<Number> {
        let number = Number::of_folder(file.parent()?.file_name()?)?;
        same_file(&self.file(number), file).then_some(number)
    }

    /// An error when the folder cannot be listed to its end: what is missing in a list would be taken for not being there.
    fn look(&self) -> Result<Found, SessionUnread> {
        let unread = |why: std::io::Error| SessionUnread::Folder {
            folder: SESSIONS_DIR.into(),
            why: reason(&why),
        };
        let mut found = Found::default();
        let entries = match there(std::fs::read_dir(self.dir.join(SESSIONS_DIR))) {
            There::Yes(entries) => entries,
            There::No => return Ok(found),
            There::NotKnown(_) if planted("while_the_sessions_cannot_be_listed") => return Ok(found),
            There::NotKnown(why) => return Err(unread(why)),
        };
        for entry in entries {
            let entry = entry.map_err(unread)?;
            let (name, path) = (entry.file_name(), entry.path());
            let going = Path::new(&name).extension().is_some_and(|e| e == GOING);
            if let Some(number) = Path::new(&name).file_stem().filter(|_| going).and_then(Number::of_folder) {
                found.taken.push(number);
                found.going.push(path);
            } else if let Some(number) = Number::of_folder(&name) {
                found.taken.push(number);
                match there(path.join(SESSION_FILE).metadata()) {
                    // Made, and then the save failed or was cut off.
                    There::No => {}
                    There::NotKnown(why) if why.kind() == ErrorKind::NotADirectory => {}
                    There::Yes(_) | There::NotKnown(_) => found.sessions.push(number),
                }
            }
        }
        found.sessions.sort();
        Ok(found)
    }

    /// Every saved session in the order in which they were begun.
    pub fn numbers(&self) -> Result<Vec<Number>, SessionUnread> {
        Ok(self.look()?.sessions)
    }

    /// At a start: what each session is for it. Folders that an earlier removal left go now.
    pub(super) fn at_start(&self, safe_mode: bool) -> Result<BTreeMap<Number, At>, SessionUnread> {
        let found = self.look()?;
        for folder in found.going {
            if planted("a_start_removes_what_an_earlier_one_began_to_remove") {
                continue;
            }
            if let Err(e) = paddock_env::remove_tree(&folder) {
                log::warn!("What is left of closed work could not be removed ({e}); the next start tries again");
            }
        }
        let at = |number: Number| match there(self.folder(number).join(OPENING).symlink_metadata()) {
            There::Yes(_) if planted("a_session_that_was_not_opened_completely_is_listed_at_the_next_start") => At::Last,
            There::Yes(_) => At::Listed(NotOpened::NotCompletely),
            There::NotKnown(why) => At::Listed(NotOpened::NotKnown(reason(&why))),
            There::No if safe_mode && !planted("safe_mode_opens_nothing_by_itself") => At::Listed(NotOpened::SafeMode),
            There::No if planted("what_a_killed_debrief_had_open") => At::Listed(NotOpened::SafeMode),
            There::No => At::Last,
        };
        Ok(found.sessions.into_iter().map(|number| (number, at(number))).collect())
    }

    /// A number that nobody has, with its folder: whoever makes the folder has it, also beside another Debrief.
    fn claim(&self) -> anyhow::Result<Number> {
        std::fs::create_dir_all(self.dir.join(SESSIONS_DIR))?;
        loop {
            let highest = self.look()?.taken.into_iter().max().map_or(0, |number| number.0);
            if planted("two_processes_never_take_the_same_number") {
                std::fs::create_dir_all(self.folder(Number(1)))?;
                return Ok(Number(1));
            }
            let number = Number(highest.checked_add(1).context("no number is free")?);
            match std::fs::create_dir(self.folder(number)) {
                Ok(()) => return Ok(number),
                // Another one came first, so the highest is another now.
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
    }

    /// Saves work that has no number yet.
    pub fn save_new(&self, project: &ProjectFile) -> anyhow::Result<(Number, PathBuf)> {
        let number = self.claim()?;
        let file = self.file(number);
        project.save(&file)?;
        Ok((number, file))
    }

    /// Gives the session another name, and it is gone for every start. Then its folder goes. An error when it is there as before.
    fn remove(&self, number: Number) -> std::io::Result<()> {
        let to = self.dir.join(SESSIONS_DIR).join(format!("{number}.{GOING}"));
        match there(std::fs::rename(self.folder(number), &to)) {
            There::Yes(()) => {}
            There::No => return Ok(()),
            There::NotKnown(_) if planted("work_that_cannot_be_removed_stays_whole") => return Ok(()),
            There::NotKnown(why) => return Err(why),
        }
        if let Err(e) = paddock_env::remove_tree(&to) {
            log::warn!("The folder of closed work could not be removed ({e}); the next start tries again");
        }
        Ok(())
    }

    /// The session in `file`; none when it went meanwhile, with its window. One that cannot be read is an error, never left out: whoever
    /// asks removes what no session names.
    pub(super) fn load(&self, file: &Path) -> Result<Option<ProjectFile>, SessionUnread> {
        match ProjectFile::load(file) {
            Ok(session) => Ok(Some(session)),
            Err(why) => match why.root_cause().downcast_ref::<std::io::Error>() {
                Some(why) if why.kind() == ErrorKind::NotFound => Ok(None),
                Some(why) => Err(SessionUnread::new(&self.dir, file, reason(why))),
                // The cause may quote what the file holds: not for the log.
                None => Err(SessionUnread::new(
                    &self.dir,
                    file,
                    "it is damaged, or a newer Debrief saved it".into(),
                )),
            },
        }
    }

    /// Every saved session.
    pub(super) fn saved(&self) -> Result<Vec<ProjectFile>, SessionUnread> {
        let mut found = Vec::new();
        for number in self.numbers()? {
            found.extend(self.load(&self.file(number))?);
        }
        Ok(found)
    }
}

/// Whether both paths name one file; compared as they are when one of them cannot be resolved.
fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// A session that is being opened in a window ([`Lifecycle::restoring`]). Dropped before [`Restoring::done`], for example by an error
/// or a panic on the way, it stays as it was and is listed.
pub(crate) struct Restoring<'a> {
    life: &'a Lifecycle,
    sessions: &'a SessionStore,
    label: String,
    number: Number,
    done: bool,
}

impl Restoring<'_> {
    /// All of the session is in the window, which saves it under this number from now on. What the window had before goes: this one took its
    /// place.
    pub(crate) fn done(mut self) {
        self.done = true;
    }
}

impl Drop for Restoring<'_> {
    fn drop(&mut self) {
        let mut state = crate::sync::lock(&self.life.restores);
        if !self.done {
            log::warn!(Window = self.label.as_str(); "A session could not be opened in full: it stays as it was, and Debrief lists it");
            state.sessions.insert(self.number, At::Listed(NotOpened::NotCompletely));
            return;
        }
        if let Some(before) = state.of(&self.label).filter(|_| !planted("an_opened_session_takes_the_place")) {
            match self.sessions.remove(before) {
                Ok(()) => drop(state.sessions.remove(&before)),
                // Two folders for one window: the next start opens both, which loses nothing.
                Err(e) => {
                    log::warn!(Window = self.label.as_str(); "The work that was replaced could not be removed ({e}): the next start opens it again");
                    state.sessions.insert(before, At::Listed(NotOpened::NotNoted(reason(&e))));
                }
            }
        }
        let at = if state.closed.contains(&self.label) && !planted("a_window_that_goes_while_it_opens_a_session_leaves_it") {
            // The window went while it opened this. Nobody said that the work should go too.
            At::Listed(NotOpened::NotCompletely)
        } else {
            At::Of(self.label.clone())
        };
        state.sessions.insert(self.number, at);
    }
}

impl Restores {
    /// The number of this window's work.
    pub(super) fn of(&self, label: &str) -> Option<Number> {
        let own = At::Of(label.to_string());
        self.sessions.iter().find(|(_, at)| **at == own).map(|(number, _)| *number)
    }

    /// The windows that have work on the disk.
    pub(super) fn windows(&self) -> Vec<String> {
        let whole = self.sessions.values().filter_map(|at| match at {
            At::Of(label) => Some(label.clone()),
            At::Last | At::Listed(_) | At::Opening(_) => None,
        });
        whole.collect()
    }

    /// Else the reason: a window has it, or soon will.
    fn may_be_removed(&self, number: Number) -> Result<(), &'static str> {
        match self.sessions.get(&number) {
            _ if planted("only_a_session_that_no_window_has_can_be_removed") || planted("a_session_that_a_window_took_since") => Ok(()),
            Some(At::Opening(_) | At::Last) => Err("a window is opening it; try again when it is open"),
            Some(At::Of(_)) => Err("a window has it open"),
            Some(At::Listed(_)) | None => Ok(()),
        }
    }

    fn opens(&self, label: &str) -> bool {
        self.sessions.values().any(|at| matches!(at, At::Opening(of) if of == label))
    }
}

impl Lifecycle {
    /// The sessions that were open last, which this start opens, each with its file.
    pub(crate) fn open_last(&self) -> Vec<(Number, PathBuf)> {
        let Some(sessions) = &self.sessions else { return Vec::new() };
        let state = crate::sync::lock(&self.restores);
        let last = state.sessions.iter().filter(|(_, at)| **at == At::Last);
        last.map(|(number, _)| (*number, sessions.file(*number))).collect()
    }

    /// No window could be made for it.
    pub(super) fn has_no_window(&self, number: Number) {
        let mut state = crate::sync::lock(&self.restores);
        if state.sessions.get(&number) == Some(&At::Last) && !planted("a_session_without_a_window_is_listed") {
            state.sessions.insert(number, At::Listed(NotOpened::NotCompletely));
        }
    }

    /// Whether `file` is saved work of Debrief's own, this instance's or the main one's: no project for the list of recent ones.
    pub(crate) fn is_session(&self, file: &Path) -> bool {
        let stores = [self.shared(), self.sessions.as_ref().map(|own| SessionStore::new(own.dir.clone()))];
        stores.into_iter().flatten().any(|store| store.number_of(file).is_some())
    }

    /// The sessions that Debrief doesn't open by itself, with the reason. An error when it is not known which there are.
    pub(crate) fn listed(&self) -> Result<Vec<(Number, NotOpened)>, SessionUnread> {
        let state = crate::sync::lock(&self.restores);
        if let Some(unread) = &state.unread {
            return Err(unread.clone());
        }
        let listed = state.sessions.iter().filter_map(|(number, at)| match at {
            At::Listed(why) => Some((*number, why.clone())),
            At::Last | At::Opening(_) | At::Of(_) => None,
        });
        Ok(listed.collect())
    }

    /// The window `label` begins to open `file`, if that is a saved session. From here on a start that this one ends before
    /// [`Lifecycle::opened_well`] lists it. An error when a window has it already, or when that cannot be written down.
    pub(crate) fn restoring(&self, label: &str, file: &Path) -> anyhow::Result<Option<Restoring<'_>>> {
        let Some(sessions) = &self.sessions else { return Ok(None) };
        let Some(number) = sessions.number_of(file) else {
            return Ok(None);
        };
        let mut state = crate::sync::lock(&self.restores);
        anyhow::ensure!(
            planted("two_windows_never_have") || !matches!(state.sessions.get(&number), Some(At::Opening(_) | At::Of(_))),
            "a window has this work open already"
        );
        if let Err(e) = paddock_env::write_atomic(&sessions.folder(number).join(OPENING), b"", false) {
            let why = NotOpened::NotNoted(e.to_string());
            if planted("a_session_is_not_opened_when_that_cannot_be_written_down") {
                return Ok(None);
            }
            state.sessions.insert(number, At::Listed(why.clone()));
            anyhow::bail!("the saved work was not opened. {why}");
        }
        state.sessions.insert(number, At::Opening(label.to_string()));
        Ok(Some(Restoring {
            life: self,
            sessions,
            label: label.to_string(),
            number,
            done: false,
        }))
    }

    /// The window shows the work that it opened, all that the opening began has ended, and the window still answers: the next start opens it
    /// by itself.
    pub(crate) fn opened_well(&self, label: &str) {
        let Some(sessions) = &self.sessions else { return };
        let state = crate::sync::lock(&self.restores);
        let Some(number) = state.of(label) else { return };
        if let There::NotKnown(e) = there(paddock_env::remove_file(sessions.folder(number).join(OPENING))) {
            log::warn!(Window = label; "That a window's work was opened could not be written down ({e}): the next start lists it");
        }
    }

    /// Saves the window's work. An empty window has no folder until it holds something, and while a session is being opened in it, or after it
    /// was closed, nothing of it is saved.
    pub(crate) fn save_session(&self, label: &str, project: &ProjectFile, holds: Holds) -> anyhow::Result<()> {
        let Some(sessions) = &self.sessions else { return Ok(()) };
        let mut state = crate::sync::lock(&self.restores);
        match Self::file_for(sessions, &mut state, label, holds)? {
            Some(file) => project.save(&file),
            None => Ok(()),
        }
    }

    /// Notes in the window's saved work what is under way: `view` gets the view that was saved last and adds to it. The rest is `project`'s.
    pub(crate) fn note_in_session(
        &self,
        label: &str,
        mut project: ProjectFile,
        view: impl FnOnce(serde_json::Value) -> crate::CmdResult<serde_json::Value>,
    ) -> anyhow::Result<()> {
        let Some(sessions) = &self.sessions else { return Ok(()) };
        let mut state = crate::sync::lock(&self.restores);
        let Some(file) = Self::file_for(sessions, &mut state, label, Holds::Work)? else {
            return Ok(());
        };
        match there(file.symlink_metadata()) {
            There::No => {}
            There::NotKnown(why) => return Err(why.into()),
            There::Yes(_) => {
                let saved = ProjectFile::load(&file)?;
                project.ui = saved.ui;
                project.reports = saved.reports;
            }
        }
        project.ui = view(project.ui).map_err(|e| anyhow::anyhow!(e.message))?;
        project.save(&file)
    }

    /// The file for the window's work, in a folder that is there. `None` when nothing of the window is saved now.
    fn file_for(sessions: &SessionStore, state: &mut Restores, label: &str, holds: Holds) -> anyhow::Result<Option<PathBuf>> {
        if (state.opens(label) && !planted("a_session_that_failed_to_open_stays"))
            || (state.closed.contains(label) && !planted("the_work_of_a_closed_window_goes_and_no_late"))
        {
            return Ok(None);
        }
        let number = match (state.of(label), holds) {
            (Some(number), _) => number,
            (None, Holds::Nothing) if !planted("an_empty_window_has_no_folder") => return Ok(None),
            (None, _) => {
                let number = sessions.claim()?;
                state.sessions.insert(number, At::Of(label.to_string()));
                number
            }
        };
        // The folder may have been removed by hand.
        std::fs::create_dir_all(sessions.folder(number))?;
        Ok(Some(sessions.file(number)))
    }

    /// The person closes a window that isn't the last one: its work goes, and nothing is saved there any more. Before the window goes: an
    /// error says that its work is still there, and then the window stays.
    pub(crate) fn close_session(&self, label: &str) -> std::io::Result<()> {
        let Some(sessions) = &self.sessions else { return Ok(()) };
        let mut state = crate::sync::lock(&self.restores);
        if let Some(number) = state.of(label) {
            sessions.remove(number)?;
            state.sessions.remove(&number);
        }
        // Under the same lock: no saving comes in between.
        state.closed.insert(label.to_string());
        Ok(())
    }

    /// After [`Self::close_session`], when the window stays: what it holds from now on is saved again, under a number of its own.
    pub(crate) fn begins_anew(&self, label: &str) {
        crate::sync::lock(&self.restores).closed.remove(label);
    }

    /// The folder of the window's saved work.
    pub(crate) fn folder_of(&self, label: &str) -> Option<PathBuf> {
        let number = crate::sync::lock(&self.restores).of(label)?;
        self.sessions.as_ref().map(|sessions| sessions.folder(number))
    }

    /// Removes a session that no window has. Else the reason.
    pub(crate) fn remove_session(&self, number: Number) -> Result<(), String> {
        let sessions = self.known_sessions().map_err(|unread| unread.to_string())?;
        let sessions = sessions.ok_or("Debrief has no folder for saved work")?;
        let mut state = crate::sync::lock(&self.restores);
        state.may_be_removed(number)?;
        sessions
            .remove(number)
            .map_err(|e| format!("it could not be removed ({})", reason(&e)))?;
        state.sessions.remove(&number);
        Ok(())
    }

    /// Lets `remove` take away the folder of a session that no window has, and nobody opens it meanwhile. Else the reason.
    pub(crate) fn clear_session(&self, folder: &Path, remove: &mut dyn FnMut()) -> Result<(), String> {
        let sessions = self.known_sessions().map_err(|unread| unread.to_string())?;
        let file = folder.join(SESSION_FILE);
        let number = sessions
            .and_then(|sessions| sessions.number_of(&file))
            .ok_or("it is no saved work")?;
        let mut state = crate::sync::lock(&self.restores);
        state.may_be_removed(number)?;
        remove();
        // It may have been cut short, or a file may have stayed.
        if let There::No = there(file.symlink_metadata()) {
            state.sessions.remove(&number);
        }
        Ok(())
    }

    /// The folders of the saved sessions, each with the reason why it stays, if it does.
    pub(crate) fn session_folders(&self) -> Result<Vec<(PathBuf, Option<String>)>, SessionUnread> {
        let Some(sessions) = self.known_sessions()? else {
            return Ok(Vec::new());
        };
        let state = crate::sync::lock(&self.restores);
        let all = sessions.numbers()?.into_iter();
        Ok(all
            .map(|number| (sessions.folder(number), state.may_be_removed(number).err().map(str::to_string)))
            .collect())
    }

    /// A separate instance removes its own folder as it ends. Before a restart it gives its windows' work to the main instance, whose next
    /// start opens it. An error when that fails: the restart would lose the work.
    pub(crate) fn hand_over(&self) -> anyhow::Result<()> {
        let (Some(own), Some(main)) = (&self.sessions, self.shared()) else {
            return Ok(());
        };
        if self.scope != InstanceScope::Separate {
            return Ok(());
        }
        let mut state = crate::sync::lock(&self.restores);
        let ours: Vec<Number> = state.sessions.keys().copied().collect();
        for number in ours {
            let before = state
                .given
                .get(&number)
                .copied()
                .filter(|_| !planted("a_separate_instance_hands_its_work"));
            let give = || -> anyhow::Result<Number> {
                let bytes = std::fs::read(own.file(number))?;
                // A restart that failed has given some of it already: that is written over, so nothing opens twice.
                let to = before.map_or_else(|| main.claim(), Ok)?;
                std::fs::create_dir_all(main.folder(to))?;
                paddock_env::write_atomic(&main.file(to), &bytes, false)?;
                Ok(to)
            };
            let to = give().context("the open work could not be handed over, so Debrief was not restarted. Save it as a project first")?;
            state.given.insert(number, to);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
