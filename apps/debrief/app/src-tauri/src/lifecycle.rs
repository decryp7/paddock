//! Robustness around the app's lifetime: safe mode, detection of unclean
//! shutdowns, persisted plugin enable/disable, session autosave/restore and a
//! crash handler that records panics in Debrief's own log.
//!
//! Sessions (format version 2): each window autosaves to
//! `sessions/<window>/last-session.debriefproj`, and `sessions/manifest.json`
//! (`{ "version": 2, "windows": [...] }`) lists the windows of the current run.
//! At start the previous run's sessions are copied to `recovered/` (what a
//! crash restore offers) and the manifest is reset. Missing or corrupt files
//! fall back to "no session".
//!
//! A session that could not be restored is never written over: while it is being opened, and after that failed, the window's
//! autosave keeps its file and lists it, so the next start offers it again. Once the window holds other work, the old session goes
//! to a name of its own first (see [`Lifecycle::restoring`]).
//!
//! Unclean shutdowns: `running.marker` (`{ "version": 1, "pid": .., "startedAt": .. }`)
//! names the process that is running. At start a marker left behind is a
//! crash only when its process is gone: no process with that PID, or one whose
//! start time differs (the PID was reused). A marker whose process still runs
//! (e.g. the previous instance is still exiting after "Restart") is taken over
//! without reporting a crash, and [`Lifecycle::end`] removes the marker only
//! while it is still this process's, so the old process cannot erase the new
//! one's. A marker without a start time (the OS did not tell) counts as running
//! while its PID is alive. An unreadable marker counts as a crash.
//!
//! Instances: the single (main) instance keeps its marker and sessions in the
//! data folder. A separate process (`--new-instance`, safe mode) uses
//! `instances/<pid>/` instead, so it never rotates the main instance's
//! sessions or reports a crash of it; the folder is removed on a clean exit,
//! and every start prunes the folders of processes that are no longer alive.
//! A crashed separate instance is therefore not offered for recovery.

use crate::app::App;
use crate::storage::walk::reason;
use crate::windows::{CurrentWindow, Windows, MAIN};
use crate::{err, CmdResult};
use anyhow::Context as _;
use debrief_core::project::ProjectFile;
use paddock_env::{there, There};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// Command-line flag that starts Debrief with built-in importers only and the default profile.
pub const SAFE_MODE_FLAG: &str = "--safe-mode";
pub const MARKER: &str = "running.marker";
/// File name of an autosaved session (the UI recognises sessions by it).
const SESSION_FILE: &str = "last-session.debriefproj";
const SESSIONS_DIR: &str = "sessions";
const RECOVERED_DIR: &str = "recovered";
/// How the folders of sessions begin that a separate instance handed over at a restart, or that could not be restored before their
/// window got other work (`restarted-<pid>-<n>`; no window has such a label). One that nobody opened again stays, and its store with
/// it: Debrief deletes no text that the user pasted without their knowing.
/// "Session backups" in Settings ▸ Storage clears it.
const TAKEN_OVER: &str = "restarted-";
const MAX_TAKEN_OVER: u32 = 20;
const MANIFEST: &str = "manifest.json";
const SESSIONS_VERSION: u32 = 2;
const MARKER_VERSION: u32 = 1;
/// Folder of the separate instances' state, one `<pid>` folder each.
const INSTANCES_DIR: &str = "instances";
/// At most this many instance folders are inspected per start (bounded work).
const MAX_INSTANCE_DIRS: usize = 256;
/// Start times are whole seconds; allow for rounding between reads.
const START_TOLERANCE_SECS: u64 = 1;

/// Which state folder a process uses (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstanceScope {
    /// The single instance: the data folder itself.
    Main,
    /// `--new-instance` or safe mode: `instances/<pid>/`.
    Separate,
}

impl InstanceScope {
    /// The main scope for the process that holds (or wants) the single-instance lock.
    pub fn of(single_instance: bool) -> InstanceScope {
        if single_instance {
            InstanceScope::Main
        } else {
            InstanceScope::Separate
        }
    }
}

/// What a look at the process table found for one PID. Three-valued because
/// "could not look" is not "gone" (rule 53).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Look {
    /// No process has this PID.
    Gone,
    /// A process has it, started at this time (seconds since the Unix epoch).
    Started(u64),
    /// The process table could not be read: nothing is known.
    Unknown,
}

impl Look {
    /// The start time when a process was seen.
    pub fn started(self) -> Option<u64> {
        match self {
            Look::Started(t) => Some(t),
            Look::Gone | Look::Unknown => None,
        }
    }
}

#[cfg(test)]
impl From<Option<u64>> for Look {
    /// A table that was read: a start time, or nobody.
    fn from(seen: Option<u64>) -> Look {
        seen.map_or(Look::Gone, Look::Started)
    }
}

/// Looks up the process with this PID in the process table.
pub type Probe<'a> = &'a dyn Fn(u32) -> Look;

/// The running process recorded in `running.marker`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Marker {
    pub pid: u32,
    /// `None` when the OS did not tell.
    pub started_at: Option<u64>,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MarkerJson {
    version: u32,
    pid: u32,
    #[serde(default)]
    started_at: Option<u64>,
}

/// What is on disk where the marker lives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkerFile {
    Missing,
    /// Present but not a marker (truncated write, garbage).
    Unreadable,
    Found(Marker),
}

impl MarkerFile {
    /// Parses a marker's text: version 1 JSON (later versions too, when they
    /// still carry a `pid`).
    pub fn parse(text: &str) -> MarkerFile {
        let text = text.trim();
        match serde_json::from_str::<MarkerJson>(text) {
            Ok(m) if m.version >= 1 => MarkerFile::Found(Marker {
                pid: m.pid,
                started_at: m.started_at,
            }),
            _ => MarkerFile::Unreadable,
        }
    }

    fn read(path: &Path) -> MarkerFile {
        match std::fs::read(path) {
            Ok(bytes) => MarkerFile::parse(&String::from_utf8_lossy(&bytes)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => MarkerFile::Missing,
            Err(_) => MarkerFile::Unreadable,
        }
    }
}

fn write_marker(dir: &Path, m: &Marker) -> anyhow::Result<()> {
    std::fs::create_dir_all(dir)?;
    let json = MarkerJson {
        version: MARKER_VERSION,
        pid: m.pid,
        started_at: m.started_at,
    };
    paddock_env::write_atomic(&dir.join(MARKER), &serde_json::to_vec(&json)?, false)?;
    Ok(())
}

/// How the run that left a marker ended, as far as this start can tell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreviousRun {
    /// No marker: it shut down cleanly (or never ran).
    Clean,
    /// A marker whose process is gone (or an unreadable marker).
    Crashed,
    /// The marker's process is still alive (another instance, or one still exiting).
    StillRunning,
    /// The process table could not be read: whether the marker's process runs is not known (neither crashed nor running).
    Unknown,
}

/// Whether the marker's process is alive: the PID exists and, when the marker
/// recorded it, with the same start time (else the PID was reused).
fn alive(m: &Marker, probe: Probe<'_>) -> Liveness {
    match (probe(m.pid), m.started_at) {
        (Look::Gone, _) => Liveness::Dead,
        (Look::Unknown, _) => Liveness::Unknown,
        // A start time of 0 is no start time (the process could not be read), not a pid that was reused.
        (Look::Started(0), _) => Liveness::Unknown,
        (Look::Started(_), None) => Liveness::Alive,
        (Look::Started(now), Some(then)) if now.abs_diff(then) <= START_TOLERANCE_SECS => Liveness::Alive,
        (Look::Started(_), Some(_)) => Liveness::Dead,
    }
}

/// Whether a marker's process runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Liveness {
    Alive,
    Dead,
    Unknown,
}

/// Decides how the previous run ended. A marker with this process's own PID
/// is necessarily from a dead process. Pure: the OS is reached through `probe`.
pub fn previous_run(marker: MarkerFile, own_pid: u32, probe: Probe<'_>) -> PreviousRun {
    match marker {
        MarkerFile::Missing => PreviousRun::Clean,
        MarkerFile::Unreadable => PreviousRun::Crashed,
        MarkerFile::Found(m) if m.pid != own_pid => match alive(&m, probe) {
            Liveness::Alive => PreviousRun::StillRunning,
            Liveness::Dead => PreviousRun::Crashed,
            Liveness::Unknown => PreviousRun::Unknown,
        },
        MarkerFile::Found(_) => PreviousRun::Crashed,
    }
}

/// The OS's process table (the production [`Probe`]). A process sysinfo could not read (start time 0 or status Unknown: macOS
/// lists another user's root process so) is `Unknown`, and one it does not list is `Gone` only when `paddock_proc` confirms
/// it with an OS answer that tells "no such process" from "refused".
pub fn os_probe(pid: u32) -> Look {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let id = Pid::from_u32(pid);
    let Ok(mut sys) = System::new()
        .inspect_err(|why| log::warn!("the OS process table is unavailable (sysinfo): {why}; the start time of pid {id} is unknown"))
    else {
        return Look::Unknown;
    };
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[id]), false, ProcessRefreshKind::nothing());
    look_from(sys.process(id).map(|p| (p.start_time(), p.status())), || {
        paddock_proc::presence(pid)
    })
}

/// [`os_probe`] over what sysinfo listed (start time, status) and the confirmation asked when it listed nothing.
fn look_from(seen: Option<(u64, sysinfo::ProcessStatus)>, confirm_absent: impl FnOnce() -> paddock_proc::Presence) -> Look {
    match seen {
        Some((0, _) | (_, sysinfo::ProcessStatus::Unknown(_))) => Look::Unknown,
        Some((started, _)) => Look::Started(started),
        None => match confirm_absent() {
            paddock_proc::Presence::Gone => Look::Gone,
            paddock_proc::Presence::Running | paddock_proc::Presence::Unknown => Look::Unknown,
        },
    }
}

/// Whether what carries `pid` in its name was left by a process that is gone. Only a pid seen gone counts, and this process's own, which
/// at start can only be an older one's.
pub(crate) fn left_behind(pid: u32, own_pid: u32, probe: Probe<'_>) -> bool {
    pid == own_pid || probe(pid) == Look::Gone
}

/// Removes the folders of separate instances whose PID is seen gone, and any left with
/// this process's PID, which can only be stale. A live PID keeps its folder whatever its start time says. An unreadable process table
/// keeps every folder. Folders whose name is not a PID are left alone. Returns how many were removed. Never fails.
pub fn prune_instances(data: &Path, own_pid: u32, probe: Probe<'_>) -> usize {
    let Ok(entries) = std::fs::read_dir(data.join(INSTANCES_DIR)) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten().take(MAX_INSTANCE_DIRS) {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else {
            continue;
        };
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let path = entry.path();
        // The pid in the folder's name decides, and only a pid seen gone loses its folder (rule 53; ADR 0136 P9):
        // the folder is disposable, but a marker's start time that moved (a stepped clock) must not read a live process as a
        // reused pid. A reused pid keeps a small folder until it is free.
        if left_behind(pid, own_pid, probe) && std::fs::remove_dir_all(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// How this run started; one per app.
pub struct Lifecycle {
    pub safe_mode: bool,
    /// Debrief did not shut down cleanly last time (crash, kill, power loss).
    pub previous_crash: bool,
    /// The data folder, which all instances share.
    data: Option<PathBuf>,
    /// This instance's state folder (see [`InstanceScope`]).
    dir: Option<PathBuf>,
    scope: InstanceScope,
    /// What this process wrote to its marker.
    own: Marker,
    sessions: Option<SessionStore>,
    /// `restore_windows` ran in this run.
    restored: AtomicBool,
    /// By window: the session that it was given and that is not restored (see [`Lifecycle::restoring`]).
    unrestored: Mutex<BTreeMap<String, Unrestored>>,
}

/// A session file whose work is nowhere but in it and in the store it names.
#[derive(Debug, Clone)]
struct Unrestored {
    file: PathBuf,
    /// It is being opened: whether it can be restored is not known yet.
    opening: bool,
}

/// What a window holds as it autosaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Holds {
    /// Nothing opened, pasted or noted: an empty window.
    Nothing,
    /// Work, or it could not be found out.
    Work,
}

/// A session that is being opened in a window ([`Lifecycle::restoring`]). Dropped before [`Restoring::done`], for example by an error
/// or a panic on the way, it counts as not restored.
pub(crate) struct Restoring<'a> {
    life: &'a Lifecycle,
    label: String,
    done: bool,
}

impl Restoring<'_> {
    /// All of the session is in the window: its autosave may replace the file.
    pub(crate) fn done(mut self) {
        self.done = true;
    }
}

impl Drop for Restoring<'_> {
    fn drop(&mut self) {
        let mut all = crate::sync::lock(&self.life.unrestored);
        if self.done {
            all.remove(&self.label);
        } else if let Some(session) = all.get_mut(&self.label) {
            session.opening = false;
            log::warn!(Window = self.label.as_str(); "A session could not be restored in full: its file is kept");
        }
    }
}

impl Lifecycle {
    /// [`Lifecycle::begin_in`] for the main instance.
    #[cfg(test)]
    pub fn begin(data: Option<PathBuf>, safe_mode: bool) -> Lifecycle {
        Lifecycle::begin_in(data, safe_mode, InstanceScope::Main)
    }

    /// Records that Debrief is running; detects whether the previous run ended
    /// uncleanly and keeps the previous run's sessions for recovery.
    pub fn begin_in(data: Option<PathBuf>, safe_mode: bool, scope: InstanceScope) -> Lifecycle {
        Lifecycle::begin_with(data, safe_mode, scope, std::process::id(), &os_probe)
    }

    /// [`Lifecycle::begin_in`] for a given PID and process table (tests).
    pub fn begin_with(data: Option<PathBuf>, safe_mode: bool, scope: InstanceScope, own_pid: u32, probe: Probe<'_>) -> Lifecycle {
        let own = Marker {
            pid: own_pid,
            started_at: probe(own_pid).started(),
        };
        if let Some(d) = &data {
            let pruned = prune_instances(d, own_pid, probe);
            if pruned > 0 {
                log::info!(Folders = pruned as u64; "Removed the state of instances that are no longer running");
            }
        }
        let dir = data.clone().map(|d| match scope {
            InstanceScope::Main => d,
            InstanceScope::Separate => d.join(INSTANCES_DIR).join(own_pid.to_string()),
        });
        let mut previous_crash = false;
        if let Some(d) = &dir {
            match previous_run(MarkerFile::read(&d.join(MARKER)), own_pid, probe) {
                PreviousRun::Clean => {}
                PreviousRun::Crashed => previous_crash = true,
                PreviousRun::Unknown => {
                    log::warn!("Whether the previous run of Debrief ended cleanly is not known: the process table could not be read")
                }
                PreviousRun::StillRunning => {
                    log::info!("Another Debrief process still holds the running marker; taking it over")
                }
            }
            if let Err(e) = write_marker(d, &own) {
                log::warn!("could not record that Debrief is running: {e:#}");
            }
        }
        let sessions = dir.as_ref().map(|d| SessionStore::new(d.clone()));
        let stayed = sessions.as_ref().map(SessionStore::rotate).unwrap_or_default();
        Lifecycle {
            safe_mode,
            previous_crash,
            data,
            dir,
            scope,
            own,
            sessions,
            restored: AtomicBool::new(false),
            unrestored: Mutex::new(stayed),
        }
    }

    /// Clean shutdown: the next start will not report a crash. A separate
    /// instance removes its whole folder; the main instance removes the marker
    /// unless a newer process has taken it over.
    pub fn end(&self) {
        let Some(d) = &self.dir else { return };
        match self.scope {
            InstanceScope::Separate => {
                let _ = std::fs::remove_dir_all(d);
            }
            InstanceScope::Main => {
                if MarkerFile::read(&d.join(MARKER)) == MarkerFile::Found(self.own) {
                    let _ = std::fs::remove_file(d.join(MARKER));
                }
            }
        }
    }

    /// The session a window can restore or reopen: its own autosave of this
    /// run, else (for the main window) the previous run's main window.
    pub(crate) fn session_path(&self, label: &str) -> Option<PathBuf> {
        self.sessions.as_ref().and_then(|s| s.last_session(label))
    }

    /// [`Lifecycle::session_path`] for the process that takes this one's place. A separate instance removes its own folder as it ends, so
    /// it copies the session to those of the main instance first, whose next start then keeps the store. An error when that fails: a
    /// restart would lose the work.
    pub(crate) fn session_to_hand_over(&self, label: &str) -> anyhow::Result<Option<PathBuf>> {
        let session = self.session_path(label);
        match (&self.data, session) {
            (Some(data), Some(session)) if self.scope == InstanceScope::Separate => SessionStore::new(data.clone())
                .take_over(&session, self.own.pid)
                .map(Some)
                .context("the open files could not be handed over, so Debrief was not restarted. Save them as a project first"),
            (_, session) => Ok(session),
        }
    }

    /// The window `label` begins to open the saved session `file`. Until that is [`Restoring::done`] its autosave leaves the file alone.
    pub(crate) fn restoring(&self, label: &str, file: &Path) -> Restoring<'_> {
        let session = Unrestored {
            file: file.to_path_buf(),
            opening: true,
        };
        crate::sync::lock(&self.unrestored).insert(label.to_string(), session);
        Restoring {
            life: self,
            label: label.to_string(),
            done: false,
        }
    }

    /// Whether the window `label` was given a session that is not restored.
    fn is_unrestored(&self, label: &str) -> bool {
        crate::sync::lock(&self.unrestored).contains_key(label)
    }

    /// Autosaves a window's session. In the main instance a session handed over by a restart goes once this one names its store.
    fn save_session(&self, label: &str, project: &ProjectFile, holds: Holds) -> anyhow::Result<()> {
        let Some(sessions) = &self.sessions else { return Ok(()) };
        // Held to the end: a session that begins to open meanwhile waits for this save.
        let mut unrestored = crate::sync::lock(&self.unrestored);
        if let Some(session) = unrestored.get(label) {
            if session.opening || holds == Holds::Nothing {
                return sessions.keep(label, &session.file);
            }
            sessions.set_aside(&session.file, self.own.pid)?;
            unrestored.remove(label);
        }
        sessions.save(label, project)?;
        sessions.drop_taken_over(project);
        Ok(())
    }

    /// The store folders the autosaved sessions reopen. An error when one session cannot be read, and in a separate instance: what the
    /// sessions need is not known then, so no store may be removed as unused.
    pub fn session_stores(&self) -> Result<NeededStores, SessionUnread> {
        self.known_sessions()?
            .map_or_else(|| Ok(Vec::new()), SessionStore::stores)
            .map(NeededStores)
    }

    /// The opened files and folders the autosaved sessions (this run's and the recovered ones) name, or an error as in
    /// [`Lifecycle::session_stores`]. The sessions of separate instances (`instances/<pid>/`) are not listed: they are not
    /// swept by (and not visible to) the main instance, and a project they open marks its own bundle folders as used.
    pub fn session_sources(&self) -> Result<NeededSources, SessionUnread> {
        let mut sources: Vec<PathBuf> = self
            .known_sessions()?
            .map_or_else(|| Ok(Vec::new()), SessionStore::saved)?
            .into_iter()
            .flat_map(|(_, session)| session.sources)
            .map(PathBuf::from)
            .collect();
        // A session file stays in `sessions/` after it is copied to `recovered/`: each source once.
        sources.sort();
        sources.dedup();
        Ok(NeededSources(sources))
    }

    /// The saved sessions, for whoever removes what none of them needs. A separate instance does not know them: all instances share
    /// the stores and bundles, and it sees only its own sessions. None without a data folder: no session is saved then, and the stores
    /// are this process's own. The unpacked bundles, copies all of them, may lie in another folder and go by their age then.
    fn known_sessions(&self) -> Result<Option<&SessionStore>, SessionUnread> {
        match (&self.sessions, self.scope) {
            (Some(_), InstanceScope::Separate) => Err(SessionUnread::OtherInstance),
            (sessions, _) => Ok(sessions.as_ref()),
        }
    }

    /// The store in `dir`, reopened from a session, if it goes with its window. A separate instance gets sessions of the main one
    /// ("Restart in Safe Mode"), which still name their store, so there none does; the process id in its name proves nothing, because ids
    /// come back. A start of the main instance removes it, once no session names it.
    pub fn own_reopened(&self, dir: &Path) -> Option<OwnStore> {
        (self.scope == InstanceScope::Main).then(|| OwnStore(dir.to_path_buf()))
    }

    /// A window was closed by the user: it is not restored after a crash.
    pub fn forget_session(&self, label: &str) {
        let Some(s) = &self.sessions else { return };
        // The user never saw what is in a session that could not be restored.
        if let Some(session) = crate::sync::lock(&self.unrestored).remove(label) {
            if let Err(e) = s.set_aside(&session.file, self.own.pid) {
                log::warn!("a session that could not be restored stays in its window's folder: {e:#}");
                return;
            }
        }
        s.forget(label);
    }
}

/// The stores that the saved sessions need. Whoever removes stores takes this, and only a [`Lifecycle`] can say it: who does not ask
/// does not compile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeededStores(Vec<PathBuf>);

/// The files that the saved sessions need, for whoever removes unpacked bundles (as [`NeededStores`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeededSources(Vec<PathBuf>);

impl std::ops::Deref for NeededStores {
    type Target = [PathBuf];
    fn deref(&self) -> &[PathBuf] {
        &self.0
    }
}

impl std::ops::Deref for NeededSources {
    type Target = [PathBuf];
    fn deref(&self) -> &[PathBuf] {
        &self.0
    }
}

/// A test says itself what is needed.
#[cfg(test)]
impl From<Vec<PathBuf>> for NeededStores {
    fn from(stores: Vec<PathBuf>) -> NeededStores {
        NeededStores(stores)
    }
}

#[cfg(test)]
impl From<Vec<PathBuf>> for NeededSources {
    fn from(sources: Vec<PathBuf>) -> NeededSources {
        NeededSources(sources)
    }
}

/// A store folder that goes when its window lets go of it: the window made it just now ([`OwnStore::made_here`]), or it is the main
/// instance's to remove ([`own_reopened_store`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwnStore(PathBuf);

impl OwnStore {
    /// `dir`, which the caller made just now, if its name says so too.
    pub fn made_here(dir: &Path) -> Option<OwnStore> {
        (crate::engine::scratch_pid(dir) == Some(std::process::id())).then(|| OwnStore(dir.to_path_buf()))
    }

    pub fn dir(&self) -> &Path {
        &self.0
    }
}

/// Which stores and bundles the saved sessions need is not known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionUnread {
    /// A saved session, or the folder of them, cannot be read.
    File {
        /// Below Debrief's data folder, so it may stand in the log.
        file: PathBuf,
        why: String,
    },
    /// This is a separate instance: the sessions of the main one are not its own.
    OtherInstance,
}

impl SessionUnread {
    fn new(data: &Path, file: &Path, why: String) -> SessionUnread {
        let file = file.strip_prefix(data).unwrap_or(file).to_path_buf();
        SessionUnread::File { file, why }
    }

    /// Logs that a start removed none of `what`.
    pub fn log_kept_at_start(&self, what: &str) {
        match self {
            // Nothing is wrong: the next start of the main instance does it.
            SessionUnread::OtherInstance => log::info!("A separate instance removes no {what}: the main one does"),
            SessionUnread::File { .. } => log::warn!("No {what} was removed at this start: {self}"),
        }
    }
}

impl std::fmt::Display for SessionUnread {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SessionUnread::File { file, why } => write!(
                f,
                "Debrief cannot read the saved session {} in its data folder ({why}), so what it still needs is not known. Make it readable, or \
                 clear “Session backups” in Settings, Storage if you do not need it, and try again. After a crash they can be cleared from \
                 the next start of Debrief on",
                file.display(),
            ),
            SessionUnread::OtherInstance => f.write_str(
                "this Debrief runs beside the main one (in safe mode, or as a separate instance) and does not know what the saved sessions \
                 still need. To remove stores and opened bundles, clear them from the other window, or start Debrief the normal way",
            ),
        }
    }
}

/// The session folders (see the module docs). Plain files; testable without an app.
pub struct SessionStore {
    dir: PathBuf,
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
struct SessionManifest {
    version: u32,
    #[serde(default)]
    windows: Vec<String>,
}

/// The stores that `source` was pasted into, by its path (`<store>/pasted/x.log`): one, unless a folder further up has the same name.
fn stores_pasted_into(source: &Path) -> impl Iterator<Item = &Path> {
    let is_paste_dir = |folder: &&Path| folder.file_name() == Some(debrief_core::paste::PASTE_DIR.as_ref());
    source.ancestors().filter(is_paste_dir).filter_map(Path::parent)
}

/// Whether both paths name one file; compared as they are when one of them cannot be resolved.
fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Window labels become folder names: only `[A-Za-z0-9_-]`, 1..=64 characters.
fn valid_label(label: &str) -> bool {
    !label.is_empty() && label.len() <= 64 && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

impl SessionStore {
    pub fn new(dir: PathBuf) -> SessionStore {
        SessionStore { dir }
    }

    fn file(&self, folder: &str, label: &str) -> Option<PathBuf> {
        valid_label(label).then(|| self.dir.join(folder).join(label).join(SESSION_FILE))
    }

    /// The windows listed in a manifest; a missing or corrupt one lists the session folders instead.
    fn listed(&self, folder: &str) -> Vec<String> {
        let root = self.dir.join(folder);
        let manifest = std::fs::read_to_string(root.join(MANIFEST))
            .ok()
            .and_then(|t| serde_json::from_str::<SessionManifest>(&t).ok());
        let labels = match manifest {
            Some(m) => m.windows,
            None => {
                let mut found: Vec<String> = std::fs::read_dir(&root)
                    .map(|r| r.flatten().filter_map(|e| e.file_name().to_str().map(String::from)).collect())
                    .unwrap_or_default();
                // Its next Debrief opens it by path, not as a window of the run before.
                found.retain(|l| !l.starts_with(TAKEN_OVER));
                found.sort_by_key(|l| crate::windows::label_order(l));
                found
            }
        };
        labels
            .into_iter()
            .filter(|l| self.file(folder, l).is_some_and(|f| f.is_file()))
            .collect()
    }

    fn write_manifest(&self, folder: &str, windows: Vec<String>) -> anyhow::Result<()> {
        let root = self.dir.join(folder);
        std::fs::create_dir_all(&root)?;
        let manifest = SessionManifest {
            version: SESSIONS_VERSION,
            windows,
        };
        paddock_env::write_atomic(&root.join(MANIFEST), &serde_json::to_vec_pretty(&manifest)?, false)?;
        Ok(())
    }

    /// At start: the previous run's sessions become the recovered ones and the
    /// current run starts with an empty manifest. Session files themselves stay
    /// (a restart reopens them by path). Never fails: a session that could not be copied keeps its place, is listed again for the next
    /// start, and comes back here by its window, so that the window does not save over it.
    fn rotate(&self) -> BTreeMap<String, Unrestored> {
        let mut previous = self.listed(SESSIONS_DIR);
        let recovered = self.dir.join(RECOVERED_DIR);
        let _ = std::fs::remove_dir_all(&recovered);
        let mut copied = Vec::new();
        let mut stayed = BTreeMap::new();
        for label in previous.drain(..) {
            if let (Some(file), Some(to)) = (self.file(SESSIONS_DIR, &label), self.file(RECOVERED_DIR, &label)) {
                let copy = std::fs::read(&file)
                    .map_err(anyhow::Error::from)
                    .and_then(|bytes| Ok(paddock_env::write_atomic(&to, &bytes, false)?));
                match copy {
                    Ok(()) => copied.push(label),
                    Err(e) => {
                        log::warn!(Window = label.as_str(); "A session could not be set aside for recovery ({e:#}): it stays where it is");
                        stayed.insert(label, Unrestored { file, opening: false });
                    }
                }
            }
        }
        if let Err(e) = self
            .write_manifest(RECOVERED_DIR, copied)
            .and_then(|_| self.write_manifest(SESSIONS_DIR, stayed.keys().cloned().collect()))
        {
            log::warn!("could not prepare session recovery: {e:#}");
        }
        stayed
    }

    /// Autosaves a window's session and lists the window in this run's manifest.
    pub fn save(&self, label: &str, project: &ProjectFile) -> anyhow::Result<PathBuf> {
        let path = self.file(SESSIONS_DIR, label).ok_or_else(|| anyhow::anyhow!("invalid window"))?;
        std::fs::create_dir_all(path.parent().ok_or_else(|| anyhow::anyhow!("invalid session folder"))?)?;
        project.save(&path)?;
        self.list(label)?;
        Ok(path)
    }

    /// Lists the window in this run's manifest: the next start offers its session.
    fn list(&self, label: &str) -> anyhow::Result<()> {
        let mut windows = self.current_manifest();
        if !windows.iter().any(|w| w == label) {
            windows.push(label.to_string());
            self.write_manifest(SESSIONS_DIR, windows)?;
        }
        Ok(())
    }

    /// The session of the window `label` stays the one in `file`, which could not be restored. It is copied to the window's own place
    /// when it lies elsewhere (the recovered ones go at the next start).
    fn keep(&self, label: &str, file: &Path) -> anyhow::Result<()> {
        let to = self.file(SESSIONS_DIR, label).ok_or_else(|| anyhow::anyhow!("invalid window"))?;
        if !same_file(&to, file) {
            let Some(bytes) = self.bytes_of(file)? else { return Ok(()) };
            std::fs::create_dir_all(to.parent().ok_or_else(|| anyhow::anyhow!("invalid session folder"))?)?;
            paddock_env::write_atomic(&to, &bytes, false)?;
        }
        if to.try_exists()? {
            self.list(label)?;
        }
        Ok(())
    }

    /// Gives a session that could not be restored a name of its own before its window saves other work. One that has such a name keeps it.
    fn set_aside(&self, file: &Path, pid: u32) -> anyhow::Result<()> {
        let folder = file.parent().and_then(Path::file_name).unwrap_or_default();
        if !folder.to_string_lossy().starts_with(TAKEN_OVER) && self.bytes_of(file)?.is_some() {
            self.take_over(file, pid)
                .context("a session that could not be restored has to be kept first")?;
        }
        Ok(())
    }

    /// What a session file holds, or `None` when there is none any more.
    fn bytes_of(&self, file: &Path) -> anyhow::Result<Option<Vec<u8>>> {
        match there(std::fs::read(file)) {
            There::Yes(bytes) => Ok(Some(bytes)),
            There::No => Ok(None),
            There::NotKnown(why) => Err(why).context("a session that could not be restored cannot be read, so nothing is saved over it"),
        }
    }

    /// Copies the session file `from` of the instance `pid` to a name of its own among these sessions: it replaces none.
    fn take_over(&self, from: &Path, pid: u32) -> anyhow::Result<PathBuf> {
        let bytes = std::fs::read(from)?;
        for n in 1..=MAX_TAKEN_OVER {
            let to = self
                .file(SESSIONS_DIR, &format!("{TAKEN_OVER}{pid}-{n}"))
                .ok_or_else(|| anyhow::anyhow!("invalid name"))?;
            if to.try_exists()? {
                continue;
            }
            std::fs::create_dir_all(to.parent().ok_or_else(|| anyhow::anyhow!("invalid session folder"))?)?;
            paddock_env::write_atomic(&to, &bytes, false)?;
            log::info!("A saved session got a name of its own");
            return Ok(to);
        }
        anyhow::bail!("{MAX_TAKEN_OVER} sessions of earlier restarts still lie there; clear the session backups in Settings ▸ Storage")
    }

    /// Removes the taken-over sessions with the same store as `saved`, which a window opened and saved again as its own.
    fn drop_taken_over(&self, saved: &ProjectFile) {
        if saved.store.is_none() {
            return;
        }
        let entries = match there(std::fs::read_dir(self.dir.join(SESSIONS_DIR))) {
            There::Yes(entries) => entries,
            There::No => return,
            There::NotKnown(e) => return log::warn!("The handed-over sessions could not be listed ({e}): they stay"),
        };
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(e) => return log::warn!("The handed-over sessions could not be listed ({e}): the rest stays"),
            };
            if !entry.file_name().to_string_lossy().starts_with(TAKEN_OVER) {
                continue;
            }
            match ProjectFile::load(&entry.path().join(SESSION_FILE)) {
                Ok(taken) if taken.store == saved.store => {}
                Ok(_) => continue,
                // The cause may quote what the file holds: not for the log.
                Err(_) => {
                    log::warn!("A handed-over session could not be read and stays");
                    continue;
                }
            }
            if let Err(e) = std::fs::remove_dir_all(entry.path()) {
                log::warn!("A handed-over session could not be removed ({e}); the next save tries again");
            }
        }
    }

    fn current_manifest(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.join(SESSIONS_DIR).join(MANIFEST))
            .ok()
            .and_then(|t| serde_json::from_str::<SessionManifest>(&t).ok())
            .map(|m| m.windows)
            .unwrap_or_default()
    }

    /// Removes a closed window's session.
    pub fn forget(&self, label: &str) {
        let Some(file) = self.file(SESSIONS_DIR, label) else { return };
        if let Some(dir) = file.parent() {
            let _ = std::fs::remove_dir_all(dir);
        }
        let mut windows = self.current_manifest();
        let before = windows.len();
        windows.retain(|w| w != label);
        if windows.len() != before {
            let _ = self.write_manifest(SESSIONS_DIR, windows);
        }
    }

    /// Every saved session (this run's and the recovered ones) with its file. One that cannot be read is an error, never left out:
    /// whoever asks removes what no session names.
    fn saved(&self) -> Result<Vec<(PathBuf, ProjectFile)>, SessionUnread> {
        let mut found = Vec::new();
        for folder in [SESSIONS_DIR, RECOVERED_DIR] {
            let dir = self.dir.join(folder);
            let unread = |why: std::io::Error| SessionUnread::new(&self.dir, &dir, reason(&why));
            let entries = match there(std::fs::read_dir(&dir)) {
                There::Yes(entries) => entries,
                There::No => continue,
                There::NotKnown(why) => return Err(unread(why)),
            };
            for entry in entries {
                let file = entry.map_err(unread)?.path().join(SESSION_FILE);
                match there(file.metadata()) {
                    There::Yes(_) => {}
                    There::No => continue,
                    // A file beside the sessions' folders, such as the manifest, holds no session.
                    There::NotKnown(why) if why.kind() == std::io::ErrorKind::NotADirectory => continue,
                    There::NotKnown(why) => return Err(SessionUnread::new(&self.dir, &file, reason(&why))),
                }
                match ProjectFile::load(&file) {
                    Ok(session) => found.push((file, session)),
                    Err(why) => match why.root_cause().downcast_ref::<std::io::Error>() {
                        // Its window was closed meanwhile.
                        Some(why) if why.kind() == std::io::ErrorKind::NotFound => {}
                        Some(why) => return Err(SessionUnread::new(&self.dir, &file, reason(why))),
                        // The cause may quote what the file holds: not for the log.
                        None => {
                            return Err(SessionUnread::new(
                                &self.dir,
                                &file,
                                "it is damaged, or a newer Debrief saved it".into(),
                            ))
                        }
                    },
                }
            }
        }
        Ok(found)
    }

    /// The stores the saved sessions name ([`Lifecycle::session_stores`]), and those that hold text which they name as a source: when a
    /// store could not be reopened, its session goes on in a new one and still reads the pasted text in the old one.
    fn stores(&self) -> Result<Vec<PathBuf>, SessionUnread> {
        let mut stores = Vec::new();
        for (file, session) in self.saved()? {
            let pasted_into = session.sources.iter().flat_map(|source| stores_pasted_into(Path::new(source)));
            for store in session.store.iter().map(Path::new).chain(pasted_into) {
                // Whoever compares it with a folder has to resolve it, and could not say whose it is.
                if let Err(why) = crate::paths::resolved(store) {
                    let why = format!("where its store is could not be found out: {}", reason(&why));
                    return Err(SessionUnread::new(&self.dir, &file, why));
                }
                stores.push(store.to_path_buf());
            }
        }
        Ok(stores)
    }

    /// The previous run's sessions, `main` first.
    pub fn recovered(&self) -> Vec<(String, PathBuf)> {
        self.listed(RECOVERED_DIR)
            .into_iter()
            .filter_map(|l| self.file(RECOVERED_DIR, &l).map(|f| (l, f)))
            .collect()
    }

    pub fn last_session(&self, label: &str) -> Option<PathBuf> {
        self.file(SESSIONS_DIR, label).filter(|f| f.is_file()).or_else(|| {
            (label == MAIN)
                .then(|| self.file(RECOVERED_DIR, MAIN))
                .flatten()
                .filter(|f| f.is_file())
        })
    }
}

/// Longest backtrace logged with a panic (bytes, cut at a line boundary).
pub const MAX_BACKTRACE: usize = 8 * 1024;
/// Panics logged with a backtrace per run (capturing one is slow; a panic loop must not stall Debrief).
const MAX_BACKTRACES: u32 = 20;
static PANICS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// `text` cut to at most `max` bytes at a line boundary, with a note of what was left out.
pub fn bounded_lines(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_string();
    }
    let mut cut = max;
    while !text.is_char_boundary(cut) {
        cut -= 1;
    }
    let cut = text[..cut].rfind('\n').unwrap_or(cut);
    format!("{}\n… ({} more bytes)", &text[..cut], text.len() - cut)
}

/// The panicking thread's name, or its id when it has none.
fn thread_name() -> String {
    let t = std::thread::current();
    t.name().map(str::to_string).unwrap_or_else(|| format!("{:?}", t.id()))
}

/// Longest one teardown step (closing a window, quitting) may hold the closing up; it goes on in the
/// background after that, and Debrief closes anyway.
pub const TEARDOWN_STEP_LIMIT: std::time::Duration = std::time::Duration::from_secs(3);

/// How a teardown step ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepEnd {
    Done,
    /// Still running after the limit (left behind).
    TimedOut,
    /// Crashed (logged by the panic hook) or could not start.
    Failed,
}

/// Runs one step of closing a window or Debrief on a thread of its own and waits at most `limit` for it,
/// logging (at Info) that it started and how it ended, so a hang in a log names its step. Dropping
/// window state, stopping plugins and jobs never runs on the main thread: they may wait for it.
pub fn teardown_step(step: &str, limit: std::time::Duration, f: impl FnOnce() + Send + 'static) -> StepEnd {
    log::info!(Step = step; "Teardown: {step}");
    let started = std::time::Instant::now();
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let spawned = std::thread::Builder::new().name(format!("debrief-teardown-{step}")).spawn(move || {
        f();
        let _ = tx.send(());
    });
    let end = match spawned.map(|_| rx.recv_timeout(limit)) {
        Ok(Ok(())) => StepEnd::Done,
        Ok(Err(std::sync::mpsc::RecvTimeoutError::Timeout)) => StepEnd::TimedOut,
        Ok(Err(std::sync::mpsc::RecvTimeoutError::Disconnected)) | Err(_) => StepEnd::Failed,
    };
    let ms = started.elapsed().as_millis() as u64;
    match end {
        StepEnd::Done => log::info!(Step = step, ElapsedMs = ms; "Teardown: {step} done"),
        StepEnd::TimedOut => log::warn!(Step = step, ElapsedMs = ms; "Teardown: {step} did not finish in time; Debrief goes on closing"),
        StepEnd::Failed => log::warn!(Step = step, ElapsedMs = ms; "Teardown: {step} failed; Debrief goes on closing"),
    }
    end
}

/// One step of an exit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExitStep {
    Plugins,
    Browser,
    Jobs,
    Notifications,
    /// The mark that Debrief runs goes: the next start then reports no crash.
    Marker,
}

/// What an exit does, in this order. The notifications come after the jobs, whose end posts messages, and the marker goes last: an
/// exit that does not get that far counts as a crash, and the next start offers to restore the session.
const EXIT_STEPS: [ExitStep; 5] = [
    ExitStep::Plugins,
    ExitStep::Browser,
    ExitStep::Jobs,
    ExitStep::Notifications,
    ExitStep::Marker,
];

/// Debrief exits (`RunEvent::Exit`): takes the [`EXIT_STEPS`]. Every step that waits for something is bounded ([`teardown_step`]), so a
/// stuck plugin or job cannot keep the process alive.
pub fn exit_teardown(app: &App) {
    // Once only: the exit watchdog and the normal exit path may both get here.
    if TEARDOWN_STARTED.swap(true, Ordering::SeqCst) {
        return;
    }
    for step in EXIT_STEPS {
        take_exit_step(app, step);
    }
}

fn take_exit_step(app: &App, step: ExitStep) {
    let a = app.clone();
    match step {
        ExitStep::Plugins => {
            teardown_step("plugins", TEARDOWN_STEP_LIMIT, move || {
                let w = a.state::<Windows>();
                w.shutdown_plugins();
                // The plugin processes (they would also exit when Debrief does: their connection closes).
                let s = a.state::<crate::AppState>();
                s.plugins.shutdown();
            });
        }
        ExitStep::Browser => {
            teardown_step("browser", TEARDOWN_STEP_LIMIT, move || crate::browser::shutdown(&a));
        }
        ExitStep::Jobs => {
            teardown_step("jobs", TEARDOWN_STEP_LIMIT, move || crate::jobs::shutdown(&a));
        }
        ExitStep::Notifications => {
            teardown_step("notifications", TEARDOWN_STEP_LIMIT, move || {
                // The ones that still wait to be written reach the disk.
                let c = a.state::<crate::notification_centre::NotificationCentre>();
                if !c.flush() {
                    log::warn!("Teardown: the newest notifications may be missing at the next start: the disk was too slow");
                }
            });
        }
        ExitStep::Marker => {
            let life = app.state::<Lifecycle>();
            life.end();
            log::info!("Teardown: instance marker removed");
        }
    }
}

static TEARDOWN_STARTED: AtomicBool = AtomicBool::new(false);

/// How long the windows may take to close after an exit request before the exit watchdog ends the process.
pub const EXIT_STALL_LIMIT: std::time::Duration = std::time::Duration::from_secs(8);

/// Ends a quit that stalls while its windows close (seen with WebView2 in a non-interactive session, where
/// closing the webview waited for its driver): after [`EXIT_STALL_LIMIT`] without reaching `RunEvent::Exit`,
/// logs the windows still open, runs the bounded [`exit_teardown`] (which also removes the running marker, so
/// the next start reports no crash) and ends the process with `code`. Armed once per process.
pub fn arm_exit_watchdog(app: &App, code: i32) {
    arm_exit_watchdog_with(app, code, EXIT_STALL_LIMIT, |code| std::process::exit(code));
}

fn arm_exit_watchdog_with(app: &App, code: i32, limit: std::time::Duration, end: impl FnOnce(i32) + Send + 'static) {
    static ARMED: AtomicBool = AtomicBool::new(false);
    if ARMED.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    let spawned = std::thread::Builder::new().name("debrief-exit-watchdog".into()).spawn(move || {
        std::thread::sleep(limit);
        let open = || app.desk().windows();
        end_stalled_exit(&TEARDOWN_STARTED, open, || exit_teardown(&app), end, code, limit);
    });
    if let Err(e) = spawned {
        log::warn!(Error = e.to_string().as_str(); "Could not start the exit watchdog");
    }
}

/// The exit watchdog's decision once its time is up: nothing if the normal exit is already tearing down, else
/// log the windows still open, tear down and end the process.
fn end_stalled_exit(
    teardown_started: &AtomicBool,
    open_windows: impl FnOnce() -> Vec<String>,
    teardown: impl FnOnce(),
    end: impl FnOnce(i32),
    code: i32,
    waited: std::time::Duration,
) -> bool {
    if teardown_started.load(Ordering::SeqCst) {
        return false; // the normal exit path is tearing down
    }
    let open = open_windows();
    log::warn!(Windows = open.join(", ").as_str(), WaitedMs = waited.as_millis() as u64; "Exit stalled while closing windows; ending the process");
    teardown();
    end(code);
    true
}

/// Logs a panic on any thread (UI, the async runtime, rayon pools, watcher and event-bus threads,
/// helper threads): the panic hook is process-wide. Logged at Error with `Severity = "Fatal"`, the
/// thread, the location, a bounded backtrace and, inside a command, its window and operation id (the
/// activity logger attaches the breadcrumbs). Panics that a guard contains (plugin code) are logged too:
/// they are bugs, and the guard reports the containment separately. Then the previous hook runs.
pub fn install_panic_logging() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log_panic(info);
        previous(info);
    }));
}

fn log_panic(info: &std::panic::PanicHookInfo<'_>) {
    let location = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
    let thread = thread_name();
    let n = PANICS.fetch_add(1, Ordering::Relaxed);
    let backtrace = if n < MAX_BACKTRACES {
        bounded_lines(&std::backtrace::Backtrace::force_capture().to_string(), MAX_BACKTRACE)
    } else {
        "(not captured: too many panics in this run)".into()
    };
    log::error!(
        Severity = "Fatal", Thread = thread.as_str(), Location = location.as_str(), Backtrace = backtrace.as_str();
        "Debrief crashed on thread {thread}: {}", debrief_core::guard::panic_message(info.payload())
    );
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStatus {
    pub version: &'static str,
    pub safe_mode: bool,
    pub previous_crash: bool,
    pub session_available: bool,
}

/// The calling window's start-up facts. Only the main window offers crash recovery.
pub async fn app_status(state: CurrentWindow, lifecycle: &Lifecycle) -> CmdResult<AppStatus> {
    Ok(AppStatus {
        version: env!("CARGO_PKG_VERSION"),
        safe_mode: lifecycle.safe_mode,
        previous_crash: lifecycle.previous_crash && state.label() == MAIN,
        session_available: lifecycle.session_path(state.label()).is_some(),
    })
}

/// The relaunched process's command line, built here only (the webview sends no arguments): the flags,
/// then `--` and the session file to reopen. The session must be an existing file (canonicalised, so
/// absolute); anything else is left out, so no path can turn into a flag of the new process.
pub(crate) fn relaunch_args(safe_mode: bool, session: Option<&Path>) -> Vec<std::ffi::OsString> {
    let mut args = Vec::new();
    if safe_mode {
        args.push(SAFE_MODE_FLAG.into());
    }
    let session = session
        .and_then(|p| p.canonicalize().ok())
        .filter(|p| p.is_file() && p.is_absolute());
    if let Some(path) = session {
        args.push(crate::instance::END_OF_FLAGS.into());
        args.push(path.into_os_string());
    }
    args
}

/// The calling window's autosaved session, when `reopen` asks for it.
pub(crate) fn session_to_reopen(state: &CurrentWindow, lifecycle: &Lifecycle, reopen: bool) -> CmdResult<Option<PathBuf>> {
    if !reopen {
        return Ok(None);
    }
    Ok(lifecycle.session_to_hand_over(state.label()).map_err(err)?)
}

/// Relaunches Debrief, optionally in safe mode, reopening the calling window's autosaved session when
/// `reopen_session` (save it first with `save_session`).
pub async fn restart_app(app: App, state: CurrentWindow, lifecycle: &Lifecycle, safe_mode: bool, reopen_session: bool) -> CmdResult<()> {
    relaunch(&app, safe_mode, session_to_reopen(&state, lifecycle, reopen_session)?.as_deref()).map_err(err)?;
    Ok(())
}

/// Starts a new Debrief process (optionally in safe mode, reopening `session`) and quits this one. Also used by
/// the start-up watchdog's "Restart in Safe Mode" (`startup_watchdog`).
pub(crate) fn relaunch(app: &App, safe_mode: bool, session: Option<&Path>) -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let args = relaunch_args(safe_mode, session);
    let mut cmd = debrief_core::process::quiet_command(exe);
    let start = || {
        cmd.args(&args).spawn()?;
        log::info!(SafeMode = safe_mode, Reopen = args.len() > usize::from(safe_mode); "Restarting");
        Ok(())
    };
    replace_process(|| crate::instance::release(app), start, || crate::window_manager::quit(app))
}

/// The order of a restart. This process first gives up its place: the new one must become the running instance, not hand over to
/// this one. It quits only when the new one has started, so that a failed start leaves the user with this one.
fn replace_process(release: impl FnOnce(), start: impl FnOnce() -> anyhow::Result<()>, quit: impl FnOnce()) -> anyhow::Result<()> {
    release();
    start()?;
    quit();
    Ok(())
}

/// Autosaves the calling window's session (open files, profile, UI state) for crash recovery.
pub async fn save_session(state: CurrentWindow, lifecycle: &Lifecycle, ui: Value, reports: Option<Vec<Value>>) -> CmdResult<()> {
    if lifecycle.sessions.is_none() {
        return Ok(());
    }
    let mut project = crate::workspace_commands::session_of(&state, "Last session".into(), ui).await?;
    project.reports = readable_reports(reports.unwrap_or_default());
    // Asked only where it decides something: it costs a question to the store.
    let holds = if lifecycle.is_unrestored(state.label()) && project.sources.is_empty() {
        crate::workspace_commands::holds(&state).await
    } else {
        Holds::Work
    };
    crate::error::lift(lifecycle.save_session(state.label(), &project, holds).map_err(err))
}

/// The reports an autosave keeps. It never fails over a report: one that does not parse is left out.
fn readable_reports(reports: Vec<Value>) -> Vec<debrief_core::report::Report> {
    reports
        .into_iter()
        .filter_map(|r| debrief_core::report::Report::parse(r).ok())
        .collect()
}

/// Path of the calling window's autosaved session (open it with `open_project`, which it is granted to),
/// if any.
pub async fn last_session(state: CurrentWindow, grants: crate::paths::WindowGrants, lifecycle: &Lifecycle) -> CmdResult<Option<String>> {
    let Some(path) = lifecycle.session_path(state.label()) else {
        return Ok(None);
    };
    Ok(grants
        .grant(&path, crate::paths::Access::Read, crate::paths::GrantSource::Output)
        .ok()
        .map(|g| g.path().to_string_lossy().into_owned()))
}

/// Whether `path` is an autosaved session (Debrief's own file: not a project of the recent list).
pub fn is_session_file(path: &std::path::Path) -> bool {
    path.file_name().is_some_and(|n| n == SESSION_FILE)
}

/// After a crash: reopens the previous run's other windows, each with its
/// session queued (it opens it on startup). Once per run; returns how many opened.
pub async fn restore_windows(app: App, state: CurrentWindow, lifecycle: &Lifecycle) -> CmdResult<usize> {
    let Some(store) = &lifecycle.sessions else { return Ok(0) };
    if lifecycle.restored.swap(true, Ordering::SeqCst) {
        return Ok(0);
    }
    let mut opened = 0;
    for path in other_windows(store.recovered(), state.label()) {
        match crate::window_manager::open_new(&app, vec![path.to_string_lossy().into_owned()]) {
            Ok(_) => opened += 1,
            Err(e) => log::warn!("could not restore a window: {e:#}"),
        }
    }
    log::info!(Windows = opened as u64; "Windows restored after a crash");
    Ok(opened)
}

/// The sessions to reopen in windows of their own: not the main window's, which it offers itself, nor that of the window that asks.
fn other_windows(recovered: Vec<(String, PathBuf)>, asking: &str) -> Vec<PathBuf> {
    recovered
        .into_iter()
        .filter(|(label, _)| label != MAIN && label != asking)
        .map(|(_, path)| path)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plugin_config::*;
    use crate::test_support::Json as _;
    use crate::test_support::Now as _;
    use debrief_core::{Plugin, PluginRegistry};
    use std::sync::Arc;

    #[test]
    fn teardown_steps_are_bounded_and_say_how_they_ended() {
        let quick = std::time::Duration::from_millis(200);
        assert_eq!(teardown_step("quick", quick, || {}), StepEnd::Done);
        let started = std::time::Instant::now();
        let stuck = teardown_step("stuck", quick, || std::thread::sleep(std::time::Duration::from_secs(5)));
        assert_eq!(stuck, StepEnd::TimedOut);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        // A generous limit: the panic hook (a backtrace, symbolised in a debug build) runs before the step
        // unwinds and can take seconds; the step still ends as soon as it has unwound.
        let started = std::time::Instant::now();
        assert_eq!(
            teardown_step("crashing", std::time::Duration::from_secs(60), || panic!("a crash in teardown")),
            StepEnd::Failed
        );
        assert!(started.elapsed() < std::time::Duration::from_secs(60));
    }

    /// The exit watchdog tears down and ends a quit whose windows never close, once.
    #[test]
    fn a_stalled_exit_is_ended_after_teardown_unless_the_normal_exit_already_runs() {
        use std::cell::RefCell;
        let steps = RefCell::new(Vec::new());
        let started = AtomicBool::new(false);
        let ended = end_stalled_exit(
            &started,
            || vec!["main".to_string()],
            || steps.borrow_mut().push("teardown".to_string()),
            |code| steps.borrow_mut().push(format!("end {code}")),
            3,
            EXIT_STALL_LIMIT,
        );
        assert!(ended);
        assert_eq!(
            *steps.borrow(),
            ["teardown", "end 3"],
            "tear down first, then end with the requested code"
        );
        let started = AtomicBool::new(true);
        let ended = end_stalled_exit(
            &started,
            || panic!("not asked"),
            || panic!("no second teardown"),
            |_| panic!("no end"),
            0,
            EXIT_STALL_LIMIT,
        );
        assert!(!ended, "the normal exit path owns the teardown");
    }

    /// Closing the last window and exiting finish in bounded time with a live tail whose batch waits for
    /// the workspace (an import holds it), a job whose stop never returns, and the tray present.
    #[test]
    fn quitting_finishes_with_live_tail_jobs_and_the_tray() {
        use crate::test_support::{block, window, TempDir};
        let dir = TempDir::new("quit-bounded");
        let log = dir.0.join("a.log");
        std::fs::write(&log, "2026-10-14 10:00:00 INFO first\n").unwrap();
        // Its marker says that Debrief runs. It is still there at the next start only after a crash.
        let data = dir.0.join("data");
        let life = Lifecycle::begin(Some(data.clone()), false);
        let app = crate::test_support::test_app_with(None, |parts| parts.lifecycle = life);
        let _main = window(&app, "main");
        assert!(data.join(MARKER).try_exists().unwrap());
        crate::paths::allow_under(app.handle(), "main", &dir.0);
        let state = CurrentWindow::of(app.handle(), "main").unwrap();
        crate::test_support::finished(
            &app,
            block(crate::workspace_commands::open_paths(
                app.handle().clone(),
                state.clone(),
                vec![log.to_string_lossy().into_owned()],
            )),
        )
        .unwrap()
        .json();
        block(crate::workspace_commands::set_live(app.handle().clone(), state.clone(), true, None)).unwrap();
        // The window's job ends with its window; only the exit itself stops the one that has no window.
        let told = [Some("main"), None].map(|label| {
            let (entered, running) = std::sync::mpsc::channel();
            let (stop, told) = std::sync::mpsc::channel();
            let mut spec = crate::jobs::JobSpec::new(crate::jobs::JobKind::Export, "Never stops");
            if let Some(label) = label {
                spec = spec.window(label);
            }
            // Nobody else comes to the barrier: the stop never returns.
            let never = std::sync::Barrier::new(2);
            let controls = crate::jobs::Controls::cancel(move || {
                let _ = stop.send(());
                never.wait();
            });
            let work = move |_ctx: &crate::jobs::JobCtx| -> Result<crate::jobs::Done<()>, String> {
                let _ = entered.send(());
                std::thread::sleep(std::time::Duration::from_secs(30));
                Ok(crate::jobs::Done::new(()))
            };
            crate::jobs::spawn(app.handle(), spec, controls, work).unwrap();
            paddock_testkit::recv("the job to be running", &running);
            told
        });
        std::fs::write(&log, "2026-10-14 10:00:00 INFO first\n2026-10-14 10:00:01 INFO second\n").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let started = std::time::Instant::now();
        app.state::<Windows>().set_exiting();
        crate::window_manager::destroyed(app.handle(), "main");
        exit_teardown(app.handle());
        let took = started.elapsed();
        // Bounded by the step limits, far below the job's 30 s; the slack covers a loaded machine's scheduling.
        assert!(
            took < TEARDOWN_STEP_LIMIT * 2 + std::time::Duration::from_secs(5),
            "quitting took {took:?}"
        );
        assert!(!data.join(MARKER).try_exists().unwrap(), "the next start would report a crash");
        for told in told {
            paddock_testkit::recv("the job to be told to stop", &told);
        }
    }

    #[test]
    fn an_exit_stops_the_work_before_it_saves_and_ends_with_the_marker() {
        use ExitStep::*;
        assert_eq!(EXIT_STEPS, [Plugins, Browser, Jobs, Notifications, Marker]);
    }

    #[test]
    fn a_restart_quits_only_when_the_new_process_has_started() {
        for (starts, expected) in [(true, vec!["release", "start", "quit"]), (false, vec!["release", "start"])] {
            let taken = std::cell::RefCell::new(Vec::new());
            let start = || {
                taken.borrow_mut().push("start");
                starts.then_some(()).ok_or_else(|| anyhow::anyhow!("no such program"))
            };
            let end = replace_process(|| taken.borrow_mut().push("release"), start, || taken.borrow_mut().push("quit"));
            assert_eq!((end.is_ok(), taken.into_inner()), (starts, expected));
        }
    }

    #[test]
    fn a_restore_opens_the_other_windows_only() {
        let saved = |labels: &[&str]| labels.iter().map(|l| (l.to_string(), PathBuf::from(l))).collect::<Vec<_>>();
        for (recovered, asking, expected) in [
            (vec!["main", "w-2", "w-3"], "main", vec!["w-2", "w-3"]),
            (vec!["main", "w-2", "w-3"], "w-2", vec!["w-3"]),
            (vec!["main"], "w-2", vec![]),
            (vec![], "main", vec![]),
        ] {
            let expected: Vec<PathBuf> = expected.into_iter().map(PathBuf::from).collect();
            assert_eq!(
                other_windows(saved(&recovered), asking),
                expected,
                "{recovered:?}, asked by {asking}"
            );
        }
    }

    #[test]
    fn an_autosave_leaves_out_a_report_that_cannot_be_read() {
        let kept = readable_reports(vec![Value::Null, serde_json::json!({ "id": "r" }), serde_json::json!("text")]);
        assert_eq!(kept.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["r"]);
        assert!(readable_reports(Vec::new()).is_empty());
    }

    #[test]
    fn relaunch_arguments_come_from_rust_only() {
        let tmp = crate::test_support::TempDir::new("relaunch");
        let session = tmp.0.join("last-session.debriefproj");
        std::fs::write(&session, "{}").unwrap();
        let canonical = session.canonicalize().unwrap();
        let strings = |a: Vec<std::ffi::OsString>| a.into_iter().map(|s| s.to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert!(relaunch_args(false, None).is_empty());
        assert_eq!(strings(relaunch_args(true, None)), [SAFE_MODE_FLAG]);
        assert_eq!(
            strings(relaunch_args(true, Some(&session))),
            [SAFE_MODE_FLAG.to_string(), "--".into(), canonical.to_string_lossy().into_owned()]
        );
        // A missing, relative, flag-like or folder path is left out.
        for bad in [
            "--export-diagnostics",
            "--isolated",
            "--safe-mode",
            "relative.debriefproj",
            "/does/not/exist.debriefproj",
        ] {
            assert!(relaunch_args(false, Some(Path::new(bad))).is_empty(), "{bad}");
        }
        assert!(relaunch_args(false, Some(&tmp.0)).is_empty(), "a folder");
        // The new process reads no flag from the relaunch but safe mode.
        let args = strings(relaunch_args(true, Some(&session)));
        assert_eq!(crate::activity::report::cli::parse(&args), None);
        let launch = crate::instance::parse_args(args, None);
        assert!(launch.safe_mode && launch.paths == [canonical]);
    }

    #[test]
    fn a_restart_reopens_nothing_without_a_saved_session() {
        let app = crate::test_support::test_app(None);
        crate::test_support::window(&app, "main");
        // The command line holds no path at all.
        let state = CurrentWindow::of(&app, "main").unwrap();
        let lifecycle = Lifecycle::begin(None, false);
        assert_eq!(session_to_reopen(&state, &lifecycle, true).unwrap(), None);
        assert_eq!(session_to_reopen(&state, &lifecycle, false).unwrap(), None);
    }

    /// Installs the panic logging hook once for this test process (it chains the previous hook).
    fn panic_logging() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(install_panic_logging);
    }

    fn crashes(marker: &str) -> Vec<crate::activity::Captured> {
        crate::activity::captured()
            .into_iter()
            .filter(|c| c.message.contains(marker))
            .collect()
    }

    #[test]
    fn panics_on_any_thread_are_logged_as_fatal_with_thread_and_backtrace() {
        let _g = crate::activity::test_capture();
        panic_logging();
        // A named std thread (watcher, event-bus subscriber and helper threads are std threads).
        let t = std::thread::Builder::new()
            .name("debrief-test-worker".into())
            .spawn(|| panic!("boom on a worker (hook test)"))
            .unwrap();
        assert!(t.join().is_err());
        let c = crashes("boom on a worker (hook test)");
        assert_eq!(c.len(), 1);
        let e = &c[0];
        assert_eq!(
            (e.level, e.props["Severity"].as_str(), e.props["Thread"].as_str()),
            (log::Level::Error, "Fatal", "debrief-test-worker")
        );
        assert!(e.props["Location"].contains("lifecycle.rs"), "{:?}", e.props);
        assert!(!e.props["Backtrace"].is_empty() && e.props["Backtrace"].len() <= MAX_BACKTRACE + 40);
        // A task on the async runtime (tokio worker threads).
        let task = crate::runtime::spawn(async { panic!("boom in an async task (hook test)") });
        assert!(crate::test_support::block(task).is_err());
        assert_eq!(crashes("boom in an async task (hook test)").len(), 1);
        // A blocking-pool task (where commands do their work).
        let blocking = crate::runtime::spawn_blocking(|| panic!("boom in a blocking task (hook test)"));
        assert!(crate::test_support::block(blocking).is_err());
        assert_eq!(crashes("boom in a blocking task (hook test)").len(), 1);
        // A thread without a name is identified by its id.
        assert!(std::thread::spawn(|| panic!("boom unnamed (hook test)")).join().is_err());
        assert!(crashes("boom unnamed (hook test)")[0].props["Thread"].starts_with("ThreadId("));
    }

    #[test]
    fn contained_plugin_crashes_quarantines_and_overruns_are_logged() {
        let _g = crate::activity::test_capture();
        let health = debrief_core::guard::Health::default();
        for i in 0..debrief_core::guard::QUARANTINE_AFTER {
            health.fail("t.flaky-log", &format!("bad record {i}"));
        }
        let logged = crate::activity::captured();
        let crash = logged
            .iter()
            .find(|c| c.message.contains("t.flaky-log crashed (contained): bad record 0"))
            .expect("crash logged");
        assert_eq!(
            (crash.level, crash.target.as_str(), crash.props["Plugin"].as_str()),
            (log::Level::Error, debrief_core::guard::LOG_TARGET, "t.flaky-log")
        );
        assert!(logged.iter().any(|c| c.message.contains("t.flaky-log quarantined")));
    }

    #[test]
    fn plugin_setting_changes_are_domain_events() {
        let _g = crate::activity::test_capture();
        let dir = crate::test_support::TempDir::new("plugin-events");
        let app = crate::test_support::test_app_with_commands(Some(dir.0.join("profiles")));
        let main = crate::test_support::window(&app, "main");
        let ipc = |cmd: &str, body: Value, op: &str| crate::tools::tests::ipc_op(&main, cmd, body, op);
        ipc(
            "plugin_set_enabled",
            serde_json::json!({"id": "net.decryptology.web", "enabled": false}),
            "op-plugin-disable",
        )
        .unwrap();
        ipc(
            "plugin_set_enabled",
            serde_json::json!({"id": "net.decryptology.web", "enabled": true}),
            "op-plugin-enable",
        )
        .unwrap();
        ipc("plugin_reset", serde_json::json!({"id": "net.decryptology.web"}), "op-plugin-reset").unwrap();
        let events: Vec<(String, String, String)> = crate::activity::captured()
            .into_iter()
            // The logger is process-wide: keep only this test's operations, not those of tests running alongside.
            .filter(|c| c.props.get("Kind").is_some_and(|k| k == "domain"))
            .filter(|c| c.props.get("OperationId").is_some_and(|op| op.starts_with("op-plugin-")))
            .map(|c| {
                (
                    c.props["Operation"].clone(),
                    c.props["OperationId"].clone(),
                    c.props["Plugin"].clone(),
                )
            })
            .collect();
        let want = |e: &str, op: &str| (e.to_string(), op.to_string(), "net.decryptology.web".to_string());
        assert_eq!(
            events,
            vec![
                want("plugin.disabled", "op-plugin-disable"),
                want("plugin.enabled", "op-plugin-enable"),
                want("plugin.reset", "op-plugin-reset")
            ]
        );
        let _ = std::fs::remove_dir_all(&dir.0);
    }

    #[test]
    fn backtraces_are_bounded_at_line_boundaries() {
        assert_eq!(bounded_lines("short", 100), "short");
        let text = "frame one\nframe two\nframe three\n";
        let cut = bounded_lines(text, 15);
        assert!(cut.starts_with("frame one\n…") || cut.starts_with("frame one\n"), "{cut}");
        assert!(cut.contains("more bytes"));
        assert!(bounded_lines("ééééé", 3).contains("more bytes"));
    }

    struct Needy(&'static str, Option<&'static str>);
    impl Plugin for Needy {
        fn id(&self) -> &'static str {
            self.0
        }
        fn name(&self) -> &'static str {
            self.0
        }
        fn version(&self) -> &'static str {
            "1.0.0"
        }
        fn manifest(&self) -> debrief_core::plugin::Manifest {
            debrief_core::plugin::Manifest::new(self.0, "1.0.0").requires("t.missing", "^1")
        }
        fn register(&self, _: &mut PluginRegistry) -> anyhow::Result<()> {
            match self.1 {
                Some(e) => Err(anyhow::anyhow!(e)),
                None => Ok(()),
            }
        }
    }

    #[test]
    fn broken_or_unresolved_plugins_do_not_stop_startup() {
        let registry = install(
            vec![
                Arc::new(Needy("t.needy", None)),
                Arc::new(Needy("t.broken", Some("bad file"))),
                Arc::new(Needy("t.needy", None)),
            ],
            false,
            &[],
        )
        .unwrap();
        let all = registry.plugins();
        assert_eq!(all.len(), 2, "the duplicate is skipped");
        assert_eq!(all[0].inactive_reason.as_deref(), Some("needs t.missing ^1 (not installed)"));
        assert!(all[1].inactive_reason.as_deref().unwrap().starts_with("registration failed"));
    }

    fn temp(tag: &str) -> PathBuf {
        let d = crate::test_support::scratch_dir(&format!("life-{tag}"));
        d
    }

    #[test]
    fn detects_unclean_shutdown() {
        let d = temp("marker");
        let first = Lifecycle::begin(Some(d.clone()), false);
        assert!(!first.previous_crash);
        // No end(): simulates a crash.
        let second = Lifecycle::begin(Some(d.clone()), true);
        assert!(second.previous_crash && second.safe_mode);
        second.end();
        assert!(!Lifecycle::begin(Some(d.clone()), false).previous_crash);
        assert!(!Lifecycle::begin(None, false).previous_crash);
        Lifecycle::begin(None, false).end();
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A fake process table: PID → start time.
    fn table(procs: &[(u32, u64)]) -> impl Fn(u32) -> Look + '_ {
        move |pid| procs.iter().find(|(p, _)| *p == pid).map(|(_, t)| *t).into()
    }

    fn marker(pid: u32, started_at: Option<u64>) -> MarkerFile {
        MarkerFile::Found(Marker { pid, started_at })
    }

    #[test]
    fn previous_run_tells_crash_from_a_live_process() {
        let procs = [(10, 1_000), (20, 2_000)];
        let probe = table(&procs);
        let own = 99;
        assert_eq!(previous_run(MarkerFile::Missing, own, &probe), PreviousRun::Clean);
        assert_eq!(
            previous_run(marker(10, Some(1_000)), own, &probe),
            PreviousRun::StillRunning,
            "live PID, same start"
        );
        assert_eq!(
            previous_run(marker(10, Some(1_001)), own, &probe),
            PreviousRun::StillRunning,
            "within rounding"
        );
        assert_eq!(previous_run(marker(30, Some(1_000)), own, &probe), PreviousRun::Crashed, "dead PID");
        assert_eq!(
            previous_run(marker(20, Some(1_000)), own, &probe),
            PreviousRun::Crashed,
            "PID reused later"
        );
        assert_eq!(
            previous_run(marker(own, Some(5)), own, &probe),
            PreviousRun::Crashed,
            "this process's PID"
        );
        assert_eq!(previous_run(marker(own, None), own, &probe), PreviousRun::Crashed);
        // No start time recorded: a live PID cannot be told from reuse; no false crash.
        assert_eq!(previous_run(marker(10, None), own, &probe), PreviousRun::StillRunning);
        assert_eq!(previous_run(marker(30, None), own, &probe), PreviousRun::Crashed);
        assert_eq!(previous_run(MarkerFile::Unreadable, own, &probe), PreviousRun::Crashed);
    }

    #[test]
    fn markers_parse_newer_and_corrupt_text() {
        assert_eq!(MarkerFile::parse(r#"{"version":1,"pid":7,"startedAt":9}"#), marker(7, Some(9)));
        assert_eq!(MarkerFile::parse(r#"{"version":1,"pid":7}"#), marker(7, None));
        assert_eq!(
            MarkerFile::parse(r#"{"version":3,"pid":7,"startedAt":9,"x":1}"#),
            marker(7, Some(9)),
            "newer"
        );
        for bad in [
            "",
            "{",
            "1234",
            "-1",
            "99999999999",
            r#"{"version":0,"pid":7}"#,
            r#"{"version":1}"#,
            "\u{0}\u{1}",
        ] {
            assert_eq!(MarkerFile::parse(bad), MarkerFile::Unreadable, "{bad:?}");
        }
        let d = temp("marker-file");
        assert_eq!(MarkerFile::read(&d.join(MARKER)), MarkerFile::Missing);
        std::fs::create_dir_all(d.join(MARKER)).unwrap(); // a folder where the file should be
        assert_eq!(MarkerFile::read(&d.join(MARKER)), MarkerFile::Unreadable);
        std::fs::remove_dir_all(&d).unwrap();
        // Round trip.
        write_marker(
            &d,
            &Marker {
                pid: 5,
                started_at: Some(6),
            },
        )
        .unwrap();
        assert_eq!(MarkerFile::read(&d.join(MARKER)), marker(5, Some(6)));
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn an_unreadable_process_table_is_not_a_crash() {
        let unreadable = |_: u32| Look::Unknown;
        assert_eq!(previous_run(marker(5, Some(1_000)), 9, &unreadable), PreviousRun::Unknown);
        let zero = |_: u32| Look::Started(0);
        assert_eq!(
            previous_run(marker(5, Some(1_000)), 9, &zero),
            PreviousRun::Unknown,
            "start 0 is no start time"
        );
    }

    #[test]
    fn pruning_keeps_every_folder_when_the_process_table_cannot_be_read() {
        let d = temp("prune-unknown");
        let instances = d.join(INSTANCES_DIR);
        for pid in [101u32, 102] {
            std::fs::create_dir_all(instances.join(pid.to_string())).unwrap();
        }
        // 101 has a marker, 102 has none (decided by the pid alone).
        write_marker(
            &instances.join("101"),
            &Marker {
                pid: 101,
                started_at: Some(1_000),
            },
        )
        .unwrap();
        let unreadable = |_: u32| Look::Unknown;
        assert_eq!(prune_instances(&d, 300, &unreadable), 0);
        let zero = |_: u32| Look::Started(0);
        assert_eq!(prune_instances(&d, 300, &zero), 0);
        assert!(instances.join("101").exists() && instances.join("102").exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    /// ADR 0136 P9 (E16): a live pid keeps its folder, whatever its start time says.
    #[test]
    fn a_start_time_that_moved_keeps_a_live_instance() {
        let d = temp("prune-moved");
        let instances = d.join(INSTANCES_DIR);
        std::fs::create_dir_all(instances.join("101")).unwrap();
        write_marker(
            &instances.join("101"),
            &Marker {
                pid: 101,
                started_at: Some(1_000),
            },
        )
        .unwrap();
        // The same process, read 1 hour later on a clock that stepped: far outside START_TOLERANCE_SECS.
        let moved = table(&[(101, 1_000 + 3_600)]);
        assert_eq!(prune_instances(&d, 300, &moved), 0);
        assert!(
            instances.join("101").exists(),
            "a live pid keeps the folder, whatever its start time says"
        );
        // The pid itself gone: the folder goes.
        let gone = table(&[]);
        assert_eq!(prune_instances(&d, 300, &gone), 1);
        assert!(!instances.join("101").exists());
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn only_a_confirmed_absence_is_gone_and_an_unreadable_listing_is_unknown() {
        use paddock_proc::Presence;
        use sysinfo::ProcessStatus::{Run, Unknown as Unk};
        let never = || panic!("a listed process needs no confirmation");
        assert_eq!(look_from(Some((7, Run)), never), Look::Started(7));
        assert_eq!(look_from(Some((0, Run)), never), Look::Unknown);
        assert_eq!(look_from(Some((7, Unk(0))), never), Look::Unknown);
        assert_eq!(look_from(None, || Presence::Gone), Look::Gone);
        assert_eq!(look_from(None, || Presence::Unknown), Look::Unknown);
    }

    #[cfg(unix)]
    #[test]
    fn the_os_probe_never_reads_a_process_it_may_not_see_as_started_at_zero_or_gone() {
        let seen = os_probe(1);
        assert_ne!(seen, Look::Started(0), "start time 0 is not a start time");
        assert_ne!(seen, Look::Gone, "pid 1 runs");
    }

    #[test]
    fn the_os_probe_sees_this_process_only_while_it_runs() {
        let started = os_probe(std::process::id()).started().expect("this process exists");
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        assert!(started <= now + START_TOLERANCE_SECS && now - started < 24 * 3600);
        assert_eq!(os_probe(std::process::id()), Look::Started(started), "stable between reads");
        assert_eq!(os_probe(4_000_000_000), Look::Gone);
    }

    #[test]
    fn a_live_previous_process_is_not_a_crash_and_keeps_its_marker_safe() {
        let d = temp("restart");
        let procs = [(10, 1_000), (11, 1_100)];
        let probe = table(&procs);
        // Process 10 runs; process 11 starts while 10 is still exiting ("Restart").
        let old = Lifecycle::begin_with(Some(d.clone()), false, InstanceScope::Main, 10, &probe);
        let new = Lifecycle::begin_with(Some(d.clone()), false, InstanceScope::Main, 11, &probe);
        assert!(!new.previous_crash);
        // The old process exits: the marker is the new one's and stays.
        old.end();
        assert_eq!(MarkerFile::read(&d.join(MARKER)), marker(11, Some(1_100)));
        new.end();
        assert_eq!(MarkerFile::read(&d.join(MARKER)), MarkerFile::Missing);
        // A crash of 11, then its PID reused by an unrelated process: reported.
        let crashed = Lifecycle::begin_with(Some(d.clone()), false, InstanceScope::Main, 11, &probe);
        drop(crashed);
        let reused = [(11, 5_000), (12, 6_000)];
        let later = Lifecycle::begin_with(Some(d.clone()), false, InstanceScope::Main, 12, &table(&reused));
        assert!(later.previous_crash);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Safe mode ends with "Restart" or "Restart as administrator": its folder goes, and the session it hands over still opens, with a
    /// store that the next start keeps. Nothing restarts here: these are the two functions that both commands get their command line from.
    #[test]
    fn a_separate_instance_hands_its_session_over_before_its_folder_goes() {
        let d = temp("hand-over");
        let procs = [(10, 1_000), (20, 2_000)];
        let app = crate::test_support::test_app(None);
        let window = crate::test_support::main_window(&app);
        let old = Lifecycle::begin_with(Some(d.clone()), true, InstanceScope::Separate, 20, &table(&procs));
        let store = d.join("stores").join("main-20-1");
        old.sessions.as_ref().unwrap().save(MAIN, &project_with_store(&store)).unwrap();
        let handed = session_to_reopen(&window, &old, true).unwrap();
        let args = relaunch_args(false, handed.as_deref());
        old.end();
        let next = Lifecycle::begin_with(Some(d.clone()), false, InstanceScope::Main, 10, &table(&procs));
        let opened = ProjectFile::load(Path::new(args.last().unwrap())).expect("the next process opens it");
        assert_eq!(opened.store.as_deref().map(Path::new), Some(store.as_path()));
        assert_eq!(
            &*next.session_stores().unwrap(),
            std::slice::from_ref(&store),
            "its start keeps the store"
        );

        // Another window's save leaves it, and so does a separate instance, whose own session the main one does not see.
        let other = Lifecycle::begin_with(Some(d.clone()), true, InstanceScope::Separate, 20, &table(&procs));
        next.save_session("w-2", &project_with_store(&d.join("stores").join("w-2-10-1")), Holds::Work)
            .unwrap();
        other.save_session(MAIN, &opened, Holds::Work).unwrap();
        assert!(handed.as_ref().unwrap().is_file(), "not opened and saved by the main instance yet");
        // Opened and saved again: the window's own session names the store now.
        next.save_session(MAIN, &opened, Holds::Work).unwrap();
        assert!(!handed.unwrap().try_exists().unwrap());
        assert!(next.session_stores().unwrap().contains(&store));
        std::fs::remove_dir_all(d).unwrap();
    }

    fn project_with_store(store: &Path) -> ProjectFile {
        ProjectFile {
            store: Some(store.to_string_lossy().into_owned()),
            ..project("work")
        }
    }

    /// A session that could not be restored, in the main window and in one that got it from the sessions of the run before: the
    /// autosave of the empty window leaves it alone, and the next start offers it again.
    #[test]
    fn a_session_that_could_not_be_restored_is_offered_again_at_the_next_start() {
        let d = temp("unrestored");
        {
            let before = SessionStore::new(d.clone());
            before.save(MAIN, &project("main's work")).unwrap();
            before.save("w-2", &project("second's work")).unwrap();
        }
        let life = Lifecycle::begin_with(Some(d.clone()), false, InstanceScope::Main, 10, &table(&[(10, 1_000)]));
        let recovered = life.sessions.as_ref().unwrap().recovered();
        drop(life.restoring(MAIN, &life.session_path(MAIN).unwrap()));
        drop(life.restoring("w-5", &recovered[1].1));
        for label in [MAIN, "w-5"] {
            life.save_session(label, &project("empty"), Holds::Nothing).unwrap();
            life.save_session(label, &project("empty"), Holds::Nothing).unwrap();
        }
        let next = SessionStore::new(d.clone());
        next.rotate();
        let offered: Vec<_> = next.recovered().into_iter().map(|(label, file)| (label, name_of(&file))).collect();
        assert_eq!(
            offered,
            [("main".into(), "main's work".into()), ("w-5".into(), "second's work".to_string())]
        );
        std::fs::remove_dir_all(d).unwrap();
    }

    /// At a start nothing can be copied to the recovered sessions, because a file lies in their place. The window's autosave leaves the
    /// old session alone, and it is offered as soon as the copy works.
    #[test]
    fn a_session_that_could_not_be_copied_for_recovery_is_not_saved_over() {
        let d = temp("not-copied");
        SessionStore::new(d.clone()).save(MAIN, &project("the work")).unwrap();
        std::fs::write(d.join(RECOVERED_DIR), "in the way").unwrap();
        let life = Lifecycle::begin_with(Some(d.clone()), false, InstanceScope::Main, 10, &table(&[(10, 1_000)]));
        assert!(d.join(RECOVERED_DIR).is_file(), "the copy has to fail");
        life.save_session(MAIN, &project("empty"), Holds::Nothing).unwrap();
        std::fs::remove_file(d.join(RECOVERED_DIR)).unwrap();
        let next = SessionStore::new(d.clone());
        next.rotate();
        let offered: Vec<_> = next.recovered().iter().map(|(_, file)| name_of(file)).collect();
        assert_eq!(offered, ["the work"]);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// One of two sessions cannot be read at a start: the other one is offered, and this one is listed for the next start.
    #[cfg(unix)]
    #[test]
    fn a_session_that_cannot_be_read_at_a_start_is_listed_for_the_next_one() {
        use std::os::unix::fs::PermissionsExt;
        let d = temp("not-read");
        let store = SessionStore::new(d.clone());
        store.save(MAIN, &project("main's work")).unwrap();
        let second = store.save("w-2", &project("second's work")).unwrap();
        let rights = |mode| std::fs::set_permissions(&second, std::fs::Permissions::from_mode(mode)).unwrap();
        rights(0o000);
        if std::fs::read(&second).is_ok() {
            rights(0o600);
            std::fs::remove_dir_all(d).unwrap();
            paddock_testkit::not_measured!("this user may read every file", "run the test as a user without that right");
        }
        store.rotate();
        let names = |s: &SessionStore| s.recovered().iter().map(|(_, file)| name_of(file)).collect::<Vec<_>>();
        assert_eq!(names(&store), ["main's work"]);
        rights(0o600);
        store.rotate();
        assert_eq!(names(&store), ["second's work"]);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// While a session is being opened nobody knows yet whether that works, whatever the window holds by then. Once it is restored
    /// the autosave is the window's own again.
    #[test]
    fn an_autosave_waits_for_the_session_that_is_being_opened() {
        let d = temp("unrestored-opening");
        let life = Lifecycle::begin_with(Some(d.clone()), false, InstanceScope::Main, 10, &table(&[(10, 1_000)]));
        life.save_session(MAIN, &project("the work"), Holds::Work).unwrap();
        let file = life.session_path(MAIN).unwrap();
        let restoring = life.restoring(MAIN, &file);
        life.save_session(MAIN, &project("half of it"), Holds::Work).unwrap();
        assert_eq!(name_of(&file), "the work");
        restoring.done();
        life.save_session(MAIN, &project("cleared by the user"), Holds::Nothing).unwrap();
        assert_eq!(name_of(&file), "cleared by the user");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Other work in the window is saved, and so the old session first gets a name of its own. The same when the user closes the window.
    #[test]
    fn a_session_that_could_not_be_restored_outlives_other_work_and_its_window() {
        let d = temp("unrestored-aside");
        let life = Lifecycle::begin_with(Some(d.clone()), false, InstanceScope::Main, 10, &table(&[(10, 1_000)]));
        let store = |n: &str| d.join("stores").join(n);
        for (label, old) in [(MAIN, "old-main"), ("w-2", "old-2")] {
            life.save_session(label, &project_with_store(&store(old)), Holds::Work).unwrap();
            drop(life.restoring(label, &life.session_path(label).unwrap()));
        }
        life.save_session(MAIN, &project_with_store(&store("new")), Holds::Work).unwrap();
        life.forget_session("w-2");
        assert!(life.session_path("w-2").is_none(), "a closed window is not restored");
        let mut needed = life.session_stores().unwrap().to_vec();
        needed.sort();
        assert_eq!(needed, ["new", "old-2", "old-main"].map(store));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// When the old session cannot be kept, nothing is saved over it.
    #[test]
    fn work_is_not_saved_over_a_session_that_cannot_be_set_aside() {
        let d = temp("unrestored-full");
        let life = Lifecycle::begin_with(Some(d.clone()), false, InstanceScope::Main, 10, &table(&[(10, 1_000)]));
        life.save_session(MAIN, &project("old"), Holds::Work).unwrap();
        let file = life.session_path(MAIN).unwrap();
        drop(life.restoring(MAIN, &file));
        for n in 1..=MAX_TAKEN_OVER {
            life.sessions
                .as_ref()
                .unwrap()
                .save(&format!("{TAKEN_OVER}10-{n}"), &project("earlier"))
                .unwrap();
        }
        let said = life.save_session(MAIN, &project("new"), Holds::Work).unwrap_err();
        assert!(format!("{said:#}").contains("clear the session backups"), "{said:#}");
        assert_eq!(name_of(&file), "old");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// What an earlier restart handed over and nobody opened stays, and so do the main instance's own sessions.
    #[test]
    fn a_handed_over_session_replaces_no_other() {
        let d = temp("hand-over-twice");
        let procs = [(10, 1_000), (20, 2_000)];
        let main = Lifecycle::begin_with(Some(d.clone()), false, InstanceScope::Main, 10, &table(&procs));
        main.save_session(MAIN, &project("the main one's"), Holds::Work).unwrap();
        let old = Lifecycle::begin_with(Some(d.clone()), true, InstanceScope::Separate, 20, &table(&procs));
        old.save_session(MAIN, &project("first"), Holds::Work).unwrap();
        let first = old.session_to_hand_over(MAIN).unwrap().unwrap();
        old.save_session(MAIN, &project("second"), Holds::Work).unwrap();
        let second = old.session_to_hand_over(MAIN).unwrap().unwrap();
        let names = [first, second, main.session_path(MAIN).unwrap()].map(|p| name_of(&p));
        assert_eq!(names, ["first", "second", "the main one's"]);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Nothing is restarted when the session cannot be handed over: the old process still has the work.
    #[test]
    fn a_session_that_cannot_be_handed_over_stops_the_restart() {
        let d = temp("no-hand-over");
        let app = crate::test_support::test_app(None);
        let window = crate::test_support::main_window(&app);
        let old = Lifecycle::begin_with(Some(d.clone()), true, InstanceScope::Separate, 20, &table(&[(20, 2_000)]));
        old.sessions.as_ref().unwrap().save(MAIN, &project("work")).unwrap();
        std::fs::write(d.join(SESSIONS_DIR), "a file in the way").unwrap();
        let said = session_to_reopen(&window, &old, true).unwrap_err();
        assert!(said.message.contains("Debrief was not restarted"), "{}", said.message);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn separate_instances_keep_their_own_state() {
        let d = temp("instances");
        let procs = [(10, 1_000), (20, 2_000)];
        let probe = table(&procs);
        // The main instance (10) has a session and is running.
        let main = Lifecycle::begin_with(Some(d.clone()), false, InstanceScope::Main, 10, &probe);
        main.sessions.as_ref().unwrap().save(MAIN, &project("main work")).unwrap();
        let manifest = std::fs::read(d.join(SESSIONS_DIR).join(MANIFEST)).unwrap();

        // A --new-instance / safe-mode process (20).
        let second = Lifecycle::begin_with(Some(d.clone()), true, InstanceScope::Separate, 20, &probe);
        let own = d.join(INSTANCES_DIR).join("20");
        assert_eq!(second.dir.as_deref(), Some(own.as_path()));
        assert!(!second.previous_crash, "the main instance's marker is not this one's");
        assert_eq!(MarkerFile::read(&own.join(MARKER)), marker(20, Some(2_000)));
        second.sessions.as_ref().unwrap().save(MAIN, &project("second work")).unwrap();
        assert_eq!(name_of(&own.join(SESSIONS_DIR).join(MAIN).join(SESSION_FILE)), "second work");
        // The main instance's sessions and marker are untouched.
        assert_eq!(std::fs::read(d.join(SESSIONS_DIR).join(MANIFEST)).unwrap(), manifest);
        assert_eq!(name_of(&main.session_path(MAIN).unwrap()), "main work");
        assert_eq!(MarkerFile::read(&d.join(MARKER)), marker(10, Some(1_000)));

        // A clean exit removes the folder.
        second.end();
        assert!(!own.exists());
        main.end();
        assert!(!Lifecycle::begin_with(Some(d.clone()), false, InstanceScope::Main, 10, &probe).previous_crash);
        // Without a data folder nothing is written.
        let none = Lifecycle::begin_with(None, false, InstanceScope::Separate, 20, &probe);
        assert!(none.dir.is_none());
        none.end();
        assert_eq!(InstanceScope::of(true), InstanceScope::Main);
        assert_eq!(InstanceScope::of(false), InstanceScope::Separate);
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn stale_instance_folders_are_pruned_live_ones_kept() {
        let d = temp("prune");
        let instances = d.join(INSTANCES_DIR);
        let procs = [(10, 1_000), (20, 2_000), (30, 3_000), (99, 9_000)];
        let probe = table(&procs);
        let with_marker = |pid: u32, m: Option<Marker>| {
            let dir = instances.join(pid.to_string());
            std::fs::create_dir_all(&dir).unwrap();
            if let Some(m) = m {
                write_marker(&dir, &m).unwrap();
            }
        };
        with_marker(
            10,
            Some(Marker {
                pid: 10,
                started_at: Some(1_000),
            }),
        ); // alive
        with_marker(
            20,
            Some(Marker {
                pid: 20,
                started_at: Some(1_500),
            }),
        ); // PID runs with another start time: kept (ADR 0136 P9)
        with_marker(
            40,
            Some(Marker {
                pid: 40,
                started_at: Some(4_000),
            }),
        ); // dead
        with_marker(30, None); // no marker yet, process alive
        with_marker(50, None); // no marker, process gone
        with_marker(
            99,
            Some(Marker {
                pid: 99,
                started_at: Some(9_000),
            }),
        ); // this process's PID: stale
        std::fs::create_dir_all(instances.join("notes")).unwrap(); // not ours to judge
        std::fs::write(instances.join("60"), "a file").unwrap(); // not a folder

        assert_eq!(prune_instances(&d, 99, &probe), 3);
        let mut left: Vec<String> = std::fs::read_dir(&instances)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["10", "20", "30", "60", "notes"]);
        // Every start prunes, and a new separate instance never inherits a stale folder.
        with_marker(
            40,
            Some(Marker {
                pid: 40,
                started_at: Some(4_000),
            }),
        );
        std::fs::create_dir_all(instances.join("99").join(SESSIONS_DIR).join(MAIN)).unwrap();
        project("stale")
            .save(&instances.join("99").join(SESSIONS_DIR).join(MAIN).join(SESSION_FILE))
            .unwrap();
        let life = Lifecycle::begin_with(Some(d.clone()), false, InstanceScope::Separate, 99, &probe);
        assert!(!instances.join("40").exists());
        assert!(!life.previous_crash && life.session_path(MAIN).is_none());
        assert_eq!(prune_instances(&temp("prune-none"), 1, &probe), 0, "no folder");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn plugin_settings_and_safe_mode() {
        let d = temp("plugins");
        assert_eq!(load_plugin_settings(Some(&d)), PluginSettings::default());
        save_plugin_settings(
            &d,
            &PluginSettings {
                disabled: vec!["net.decryptology.web".into()],
            },
        )
        .unwrap();
        let s = load_plugin_settings(Some(&d));
        // Stand-ins for two plugin processes (installed like `RemotePlugin`s).
        struct Named(&'static str);
        impl Plugin for Named {
            fn id(&self) -> &str {
                self.0
            }
            fn name(&self) -> &str {
                self.0
            }
            fn version(&self) -> &str {
                "1.0.0"
            }
            fn register(&self, _: &mut PluginRegistry) -> anyhow::Result<()> {
                Ok(())
            }
        }
        let two = || -> Vec<Arc<dyn Plugin>> { vec![Arc::new(Named("net.decryptology.web")), Arc::new(Named("net.decryptology.windows"))] };
        let registry = install(two(), false, &s.disabled).unwrap();
        let web = registry.plugins().into_iter().find(|p| p.id == "net.decryptology.web").unwrap();
        assert_eq!(web.status, debrief_core::plugin::PluginStatus::Disabled);
        assert!(install(two(), true, &[]).unwrap().plugins().is_empty(), "safe mode installs none");
        let all = install(two(), false, &[]).unwrap().plugins();
        assert_eq!(all.len(), 2);
        assert!(all
            .iter()
            .all(|p| p.status == debrief_core::plugin::PluginStatus::Active && p.inactive_reason.is_none()));
        std::fs::write(d.join(PLUGINS_FILE), "not json").unwrap();
        assert_eq!(load_plugin_settings(Some(&d)), PluginSettings::default());
        std::fs::remove_dir_all(d).unwrap();
    }

    fn project(name: &str) -> ProjectFile {
        ProjectFile {
            version: 1,
            name: name.into(),
            sources: vec![],
            removed: vec![],
            profile: "name = 'x'".into(),
            ui: Value::Null,
            ..Default::default()
        }
    }

    fn project_naming(sources: &[&str]) -> ProjectFile {
        ProjectFile {
            sources: sources.iter().map(|s| s.to_string()).collect(),
            ..project("naming")
        }
    }

    /// The sources saved sessions name: this run's and the recovered ones. One that is damaged is named, never left out.
    #[test]
    fn session_sources_come_from_every_saved_session_and_a_damaged_one_is_named() {
        let d = temp("session-sources");
        // Whole paths on every system: one without a drive gets the session folder's on Windows.
        let [old, more, new] = ["a/old.log", "b/more.log", "b/new.log"].map(|name| d.join("bundles").join(name));
        {
            let store = SessionStore::new(d.clone());
            store.rotate();
            store.save("w-old", &project_naming(&[old.to_str().unwrap()])).unwrap();
            std::fs::write(d.join(MARKER), r#"{"version":1,"pid":4000000000,"startedAt":1}"#).unwrap();
        }
        let life = Lifecycle::begin_in(Some(d.clone()), false, InstanceScope::Main);
        life.sessions
            .as_ref()
            .unwrap()
            .save(MAIN, &project_naming(&[new.to_str().unwrap(), more.to_str().unwrap()]))
            .unwrap();
        let got = life.session_sources().unwrap();
        assert_eq!(*got, [old, more, new]);
        let corrupt = d.join(SESSIONS_DIR).join("w-bad");
        std::fs::create_dir_all(&corrupt).unwrap();
        std::fs::write(corrupt.join(SESSION_FILE), "{ \"private words\" }").unwrap();
        for unread in [life.session_sources().unwrap_err(), life.session_stores().unwrap_err()] {
            let said = unread.to_string();
            assert!(said.contains("w-bad") && said.contains("Session backups"), "{said}");
            assert!(!said.contains("private words") && !said.contains(&*d.to_string_lossy()), "{said}");
        }
        assert_eq!(
            Lifecycle::begin_in(None, false, InstanceScope::Main).session_sources(),
            Ok(Vec::new().into())
        );
    }

    /// All instances share the stores and bundles, and a separate one sees only its own sessions. Without a data folder nothing is shared.
    #[test]
    fn a_separate_instance_does_not_know_what_the_sessions_need() {
        let d = temp("session-separate");
        let second = Lifecycle::begin_in(Some(d.clone()), true, InstanceScope::Separate);
        assert_eq!(second.session_stores(), Err(SessionUnread::OtherInstance));
        assert_eq!(second.session_sources(), Err(SessionUnread::OtherInstance));
        let alone = Lifecycle::begin_in(None, true, InstanceScope::Separate);
        assert_eq!(alone.session_stores(), Ok(Vec::new().into()));
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A file in the place of the folder: reading it as one fails on every system, for an administrator too.
    #[test]
    fn a_folder_of_sessions_that_cannot_be_read_is_named() {
        let d = temp("session-folder");
        std::fs::write(d.join(RECOVERED_DIR), "").unwrap();
        let unread = SessionStore::new(d.clone()).saved().unwrap_err();
        assert!(unread.to_string().contains(RECOVERED_DIR), "{unread}");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// The folder of a session is there, and whether the session is in it nobody can say.
    #[cfg(unix)]
    #[test]
    fn a_session_whose_folder_cannot_be_entered_is_named() {
        let d = temp("session-shut");
        let store = SessionStore::new(d.clone());
        let saved = store.save("w-5", &project("shut")).unwrap();
        assert_eq!(store.saved().unwrap().len(), 1);
        {
            let _rights = paddock_testkit::shut_folder(saved.parent().unwrap(), 0o000);
            if saved.metadata().is_ok() {
                paddock_testkit::not_measured!("this user (root) reads what nobody may read");
            }
            let unread = store.saved().unwrap_err().to_string();
            assert!(unread.contains("w-5"), "{unread}");
        }
        std::fs::remove_dir_all(d).unwrap();
    }

    /// Where a store is that leads to itself nobody can say, and only the session tells whose it is.
    #[cfg(unix)]
    #[test]
    fn a_session_whose_store_cannot_be_found_out_is_named() {
        let d = temp("session-store-lost");
        let (store, link) = (SessionStore::new(d.clone()), d.join("round"));
        std::os::unix::fs::symlink(&link, &link).unwrap();
        let naming = |store: &Path| ProjectFile {
            store: Some(store.to_string_lossy().into_owned()),
            ..project("naming")
        };
        store.save("w-5", &naming(&link)).unwrap();
        // One that is gone is no store that could be removed.
        store.save("w-6", &naming(&d.join("gone"))).unwrap();
        let life = Lifecycle::begin(Some(d.clone()), false);
        let unread = life.session_stores().unwrap_err().to_string();
        assert!(unread.contains("w-5") && unread.contains("where its store is"), "{unread}");
        assert!(unread.contains("next start"), "the recovered copy stays until then: {unread}");
        std::fs::remove_file(&link).unwrap();
        assert!(life.session_stores().unwrap().contains(&d.join("gone")));
        std::fs::remove_dir_all(d).unwrap();
    }

    fn name_of(path: &Path) -> String {
        ProjectFile::load(path).unwrap().name
    }

    #[test]
    fn sessions_per_window_survive_a_crash() {
        let d = temp("sessions");
        let store = SessionStore::new(d.clone());
        store.rotate();
        assert!(store.recovered().is_empty() && store.last_session(MAIN).is_none());
        store.save(MAIN, &project("main 1")).unwrap();
        store.save("w-2", &project("second")).unwrap();
        store.save("w-3", &project("third")).unwrap();
        store.save("w-2", &project("second, later")).unwrap();
        // The user closes w-3: it is not restored.
        store.forget("w-3");
        store.forget("w-3");
        assert!(store.save("../evil", &project("x")).is_err());
        store.forget("../evil");

        // Next start (after a crash): the previous run's windows are recovered.
        let next = SessionStore::new(d.clone());
        next.rotate();
        let recovered = next.recovered();
        let labels: Vec<&str> = recovered.iter().map(|(l, _)| l.as_str()).collect();
        assert_eq!(labels, ["main", "w-2"]);
        assert_eq!(name_of(&recovered[1].1), "second, later");
        // Main offers the recovered session until it saves its own.
        assert_eq!(name_of(&next.last_session(MAIN).unwrap()), "main 1");
        assert!(next.last_session("w-9").is_none());
        next.save(MAIN, &project("main 2")).unwrap();
        assert_eq!(name_of(&next.last_session(MAIN).unwrap()), "main 2");
        // The recovered copy is not overwritten by the new run.
        assert_eq!(name_of(&next.recovered()[0].1), "main 1");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn sessions_tolerate_corrupt_files() {
        let d = temp("corrupt");
        std::fs::create_dir_all(&d).unwrap();
        let store = SessionStore::new(d.clone());
        store.rotate();
        assert!(store.recovered().is_empty());

        // A corrupt manifest: the session folders are listed instead.
        store.save("w-4", &project("four")).unwrap();
        store.save(MAIN, &project("main")).unwrap();
        std::fs::write(d.join(SESSIONS_DIR).join(MANIFEST), "{ not json").unwrap();
        std::fs::create_dir_all(d.join(SESSIONS_DIR).join("w-5")).unwrap(); // no session file in it
        store.rotate();
        let labels: Vec<String> = store.recovered().into_iter().map(|(l, _)| l).collect();
        assert_eq!(labels, ["main", "w-4"]);
        // A manifest naming a missing or invalid window lists only real sessions.
        std::fs::write(
            d.join(RECOVERED_DIR).join(MANIFEST),
            r#"{"version":2,"windows":["main","gone","../x"]}"#,
        )
        .unwrap();
        assert_eq!(store.recovered().len(), 1);
        std::fs::remove_dir_all(d).unwrap();
        // No folder at all: nothing, and nothing fails.
        let none = SessionStore::new(temp("none").join("missing"));
        assert!(none.recovered().is_empty());
    }

    #[test]
    fn session_commands_per_window() {
        use crate::test_support::{block, main_window, samples, test_app, window};
        let d = temp("session-cmds");
        // A previous run with two windows that crashed.
        {
            let store = SessionStore::new(d.clone());
            store.rotate();
            store.save(MAIN, &project("main")).unwrap();
            store.save("w-2", &project("second")).unwrap();
            // A process that no longer exists.
            std::fs::write(d.join(MARKER), r#"{"version":1,"pid":4000000000,"startedAt":1}"#).unwrap();
        }
        let life = Lifecycle::begin(Some(d.clone()), false);
        let app = crate::test_support::test_app_with(None, |parts| parts.lifecycle = life);
        let h = app.handle().clone();
        window(&app, MAIN);
        let grants = |label: &str| crate::paths::WindowGrants::of(&h, label);
        let life = || app.state::<Lifecycle>();
        let status = app_status(main_window(&app), life()).now().unwrap();
        assert!(status.previous_crash && status.session_available);
        // The About window shows this: the Cargo version of the build, release-shaped (major.minor.patch), never a placeholder.
        let parts: Vec<&str> = status.version.split(['.', '-']).collect();
        assert!(
            parts.len() >= 3 && parts[..3].iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())),
            "{}",
            status.version
        );
        assert_eq!(status.version, env!("CARGO_PKG_VERSION"));
        // Another window does not offer crash recovery.
        let w2 = crate::windows::CurrentWindow::of(&h, "w-7").unwrap();
        let other = app_status(w2.clone(), life()).now().unwrap();
        assert!(!other.previous_crash && !other.session_available);
        assert!(last_session(w2.clone(), grants("w-7"), life()).now().unwrap().is_none());
        assert!(last_session(main_window(&app), grants(MAIN), life())
            .now()
            .unwrap()
            .unwrap()
            .ends_with(SESSION_FILE));

        // Restoring reopens the other window with its session queued, once.
        assert_eq!(
            crate::runtime::block_on(restore_windows(h.clone(), main_window(&app), life())).unwrap(),
            1
        );
        assert_eq!(
            crate::runtime::block_on(restore_windows(h.clone(), main_window(&app), life())).unwrap(),
            0
        );
        let restored = crate::windows::CurrentWindow::of(&h, "w-2").unwrap().take_pending();
        assert_eq!(restored.len(), 1);
        assert_eq!(name_of(Path::new(&restored[0])), "second");

        // Autosave of this run, per window.
        crate::paths::allow_under(&h, MAIN, &samples());
        let csv = samples().join("csv").to_string_lossy().into_owned();
        crate::test_support::finished(
            &app,
            block(crate::workspace_commands::open_paths(h.clone(), main_window(&app), vec![csv])),
        )
        .unwrap()
        .json();
        save_session(
            main_window(&app),
            life(),
            serde_json::json!({ "k": 1 }),
            Some(vec![serde_json::json!({"id": "r"}), Value::Null]),
        )
        .now()
        .unwrap();
        save_session(w2.clone(), life(), Value::Null, None).now().unwrap();
        let saved = ProjectFile::load(
            &last_session(main_window(&app), grants(MAIN), life())
                .now()
                .unwrap()
                .map(PathBuf::from)
                .unwrap(),
        )
        .unwrap();
        assert_eq!((saved.sources.len(), saved.ui["k"].as_i64()), (1, Some(1)));
        assert_eq!(saved.reports.len(), 1, "an unreadable report is left out of the autosave");
        assert!(last_session(w2, grants("w-7"), life()).now().unwrap().is_some());
        life().forget_session("w-7");
        // Without a data folder sessions are off.
        let app2 = test_app(None);
        save_session(main_window(&app2), app2.state::<Lifecycle>(), Value::Null, None)
            .now()
            .unwrap();
        assert_eq!(
            crate::runtime::block_on(restore_windows(
                app2.handle().clone(),
                main_window(&app2),
                app2.state::<Lifecycle>()
            ))
            .unwrap(),
            0
        );
        app2.state::<Lifecycle>().forget_session(MAIN);
        std::fs::remove_dir_all(d).unwrap();
    }
}
