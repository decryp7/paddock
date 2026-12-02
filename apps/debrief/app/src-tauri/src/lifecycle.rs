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
//!
//! Only the main instance sweeps stores, extracted bundles and its keep set covers every instance ([`KeepSource`]): its own
//! sessions and those in `instances/*`, plus the stores a separate instance adopted (`adopted-stores`). A separate instance
//! that ends cleanly removes its folder and its scratch stores, unless it started a successor with a session
//! ([`Lifecycle::hand_over`]): the successor reads that session and reopens its store later.

use crate::windows::{CurrentWindow, Windows, MAIN};
use crate::{err, CmdResult, State};
use debrief_core::project::ProjectFile;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

/// Command-line flag that starts Debrief with built-in importers only and the default profile.
pub const SAFE_MODE_FLAG: &str = "--safe-mode";
const MARKER: &str = "running.marker";
/// File name of an autosaved session (the UI recognises sessions by it).
pub(crate) const SESSION_FILE: &str = "last-session.debriefproj";
const SESSIONS_DIR: &str = "sessions";
const RECOVERED_DIR: &str = "recovered";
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

/// File in a separate instance's folder, written before it starts its successor with a session to reopen: the epoch
/// milliseconds of the hand-over. The folder (session and adopted stores) stays whatever the pid says, for
/// [`HAND_OVER_MAX_AGE`].
const HANDED_OVER: &str = "handed-over";

/// How long a handed-over folder is kept for its successor to read (it opens the session once its window is up).
const HAND_OVER_MAX_AGE: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

fn epoch_ms(t: std::time::SystemTime) -> u64 {
    t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Whether the instance folder `dir` was handed over to a successor less than [`HAND_OVER_MAX_AGE`] before `now`. A missing,
/// unreadable or garbled file is no hand-over; a stamp more than the bound in the future (a stepped clock) counts as old.
fn kept_by_hand_over(dir: &Path, now: std::time::SystemTime) -> bool {
    let Some(stamp) = std::fs::read_to_string(dir.join(HANDED_OVER))
        .ok()
        .and_then(|t| t.trim().parse::<u64>().ok())
    else {
        return false;
    };
    epoch_ms(now).abs_diff(stamp) < HAND_OVER_MAX_AGE.as_millis() as u64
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

/// Removes the folders of separate instances seen to be gone, and any left with
/// this process's PID, which can only be stale. An unreadable process table
/// keeps every folder. Folders whose name is not a PID are left alone. Returns how many were removed. Never fails.
/// A folder handed over to a successor ([`HANDED_OVER`]) stays for [`HAND_OVER_MAX_AGE`] whatever its pid says; `now` is passed in.
pub fn prune_instances_at(data: &Path, own_pid: u32, probe: Probe<'_>, now: std::time::SystemTime) -> usize {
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
        // Handed over to a successor that has not read it yet (ADR NEW-owned-records P1): kept whatever the pid says.
        if kept_by_hand_over(&entry.path(), now) {
            continue;
        }
        let path = entry.path();
        let live = pid != own_pid
            && match MarkerFile::read(&path.join(MARKER)) {
                // Only a process seen gone loses its folder: an unreadable table keeps it (rule 53).
                MarkerFile::Found(m) if m.pid == pid => alive(&m, probe) != Liveness::Dead,
                // Being created right now, or damaged: decide by the PID alone.
                _ => probe(pid) != Look::Gone,
            };
        if !live && std::fs::remove_dir_all(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

/// [`prune_instances_at`] with the clock of this machine.
pub fn prune_instances(data: &Path, own_pid: u32, probe: Probe<'_>) -> usize {
    prune_instances_at(data, own_pid, probe, std::time::SystemTime::now())
}

/// How this run started; managed as Tauri state.
pub struct Lifecycle {
    pub safe_mode: bool,
    /// Debrief did not shut down cleanly last time (crash, kill, power loss).
    pub previous_crash: bool,
    /// This instance's state folder (see [`InstanceScope`]).
    dir: Option<PathBuf>,
    scope: InstanceScope,
    /// What this process wrote to its marker.
    own: Marker,
    sessions: Option<SessionStore>,
    /// `restore_windows` ran in this run.
    restored: AtomicBool,
    /// The data folder (the parent of `instances/`), kept for [`Lifecycle::keep_source`].
    data: Option<PathBuf>,
    /// This process started its successor with a session to reopen ([`Lifecycle::hand_over`]): its state outlives it.
    handed_over: AtomicBool,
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
        let data_root = data.clone();
        if let Some(d) = &data {
            let pruned = prune_instances(d, own_pid, probe);
            if pruned > 0 {
                log::info!(Folders = pruned as u64; "Removed the state of instances that are no longer running");
            }
        }
        let dir = data.map(|d| match scope {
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
        if let Some(s) = &sessions {
            s.rotate();
        }
        Lifecycle {
            safe_mode,
            previous_crash,
            dir,
            scope,
            own,
            sessions,
            restored: AtomicBool::new(false),
            data: data_root,
            handed_over: AtomicBool::new(false),
        }
    }

    /// Clean shutdown: the next start will not report a crash. A separate
    /// instance removes its whole folder; the main instance removes the marker
    /// unless a newer process has taken it over.
    pub fn end(&self) {
        let Some(d) = &self.dir else { return };
        match self.scope {
            InstanceScope::Separate => {
                // The successor of a restart reads the session file in this folder, maybe after this process ended
                // (it opens it when its window is up). The folder stays; the next start prunes it (this pid is gone).
                if !self.handed_over.load(Ordering::SeqCst) {
                    let _ = std::fs::remove_dir_all(d);
                }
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

    /// What the sweeps and Settings ▸ Storage ask for the stores and the sources saved sessions name. It reads the disk
    /// each time it is asked, and clones to the sweep's thread.
    pub fn keep_source(&self) -> KeepSource {
        KeepSource {
            data: self.data.clone(),
            scope: self.scope,
            own: self.sessions.as_ref().map(|s| SessionStore::new(s.dir.clone())),
        }
    }

    /// This process is about to start its successor with a session to reopen, and ends: its folder stays for the
    /// successor to read ([`Lifecycle::end`], [`prune_instances_at`]) and its stores stay for the session to reopen
    /// ([`Lifecycle::retires_own_stores`]). The `handed-over` file is written first; when it cannot be, this is an `Err` and the
    /// caller does not restart. The main instance's folder is the data folder, which nothing prunes: no file.
    ///
    /// Two edges are accepted. (a) A new separate instance that gets this pid within seconds, before the successor has read the
    /// folder, finds the marker of a process that is gone: it reports a crash that did not happen, offers that session as its
    /// own and its `end` removes the folder; it needs the pid reused within seconds by another Debrief. (b) A clock set back by
    /// more than a day right after the write ends the hold early (a stamp that far ahead counts as old): the one place that
    /// errs towards deleting, and then only a handed-over folder and what it alone names.
    pub fn hand_over(&self) -> std::io::Result<()> {
        if let (InstanceScope::Separate, Some(d)) = (self.scope, &self.dir) {
            let stamp = epoch_ms(std::time::SystemTime::now()).to_string();
            paddock_env::write_atomic(&d.join(HANDED_OVER), stamp.as_bytes(), false).map_err(std::io::Error::other)?;
        }
        self.handed_over.store(true, Ordering::SeqCst);
        Ok(())
    }

    /// The restart did not happen (the spawn failed, the administrator prompt was declined): this process goes on, and a
    /// later quit removes its folder and stores as usual. A file that cannot be removed only holds the folder for the bound.
    pub fn cancel_hand_over(&self) {
        self.handed_over.store(false, Ordering::SeqCst);
        if let Some(d) = &self.dir {
            if let Err(e) = std::fs::remove_file(d.join(HANDED_OVER)) {
                if e.kind() != std::io::ErrorKind::NotFound {
                    log::warn!("could not remove the hand-over note ({e}); the folder is kept for a day");
                }
            }
        }
    }

    /// Whether a clean exit removes the scratch stores this process made: a separate instance that did not hand a session
    /// over. Nothing reads its sessions after it, and only the main instance sweeps, so they would stay for good.
    pub fn retires_own_stores(&self) -> bool {
        self.scope == InstanceScope::Separate && !self.handed_over.load(Ordering::SeqCst)
    }

    /// The store folders the saved sessions of this scope reopen (tests: an unknown keep set reads as none).
    #[cfg(test)]
    pub fn session_stores(&self) -> Vec<PathBuf> {
        self.keep_source().stores().unwrap_or_default()
    }

    /// The sources the saved sessions of this scope name (tests: an unknown keep set reads as none).
    #[cfg(test)]
    pub fn session_sources(&self) -> Vec<PathBuf> {
        self.keep_source().sources().unwrap_or_default()
    }

    /// A window was closed by the user: it is not restored after a crash.
    pub fn forget_session(&self, label: &str) {
        if let Some(s) = &self.sessions {
            s.forget(label);
        }
    }
}

/// File in an instance folder that lists, one path a line, the stores of another process this instance reopened.
const ADOPTED_STORES: &str = "adopted-stores";

/// Whose saved state could not be read when a [`KeepSource`] is not known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnknownKeep {
    /// A session of this very instance (a half-written file after a crash, a newer format): clearing Sessions is the way out.
    OwnSession,
    /// Another instance's folder, session or list (or more instance folders than the limit): quitting those windows is.
    OtherInstance,
}

/// The stores and sources the saved sessions name, read from the disk when asked. In the main instance it covers every
/// instance: its own `sessions` and `recovered`, and those of `instances/*` and their `adopted-stores`. A separate
/// instance lists only its own. `None` is "not known" (more than [`MAX_INSTANCE_DIRS`] instance folders, an unreadable
/// folder or file): whoever deletes keeps everything then.
#[derive(Debug, Clone)]
pub struct KeepSource {
    data: Option<PathBuf>,
    scope: InstanceScope,
    own: Option<SessionStore>,
}

impl KeepSource {
    /// Whether the asking process is the main instance, the only one that sweeps.
    pub fn is_main(&self) -> bool {
        self.scope == InstanceScope::Main
    }

    /// Records that this separate instance reopens the store `dir` of another process (main's recovered one): the main
    /// instance's keep set then holds it while this instance lives. Written before the store is opened; an `Err` means do
    /// not open it.
    pub fn adopt_store(&self, dir: &Path) -> std::io::Result<()> {
        use std::io::Write;
        let Some(own) = &self.own else {
            return Err(std::io::Error::other("this instance has no state folder to record the store in"));
        };
        std::fs::create_dir_all(&own.dir)?;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(own.dir.join(ADOPTED_STORES))?;
        writeln!(f, "{}", dir.display())?;
        f.sync_all()
    }

    /// The store folders saved sessions reopen, and the stores separate instances adopted.
    pub fn stores(&self) -> Option<Vec<PathBuf>> {
        self.read(true, |p| p.store.into_iter().map(PathBuf::from).collect()).ok()
    }

    /// Why [`KeepSource::stores`] and [`KeepSource::sources`] are not known right now (it reads the disk again), or `None` when
    /// they are known. For the text that says what to do about it.
    pub fn unknown_why(&self) -> Option<UnknownKeep> {
        self.read(true, |_| Vec::new()).err()
    }

    /// The opened files and folders saved sessions name.
    pub fn sources(&self) -> Option<Vec<PathBuf>> {
        let mut all = self.read(false, named_sources).ok()?;
        // A session file stays in `sessions/` after it is copied to `recovered/`: each source once.
        all.sort();
        all.dedup();
        Some(all)
    }

    fn read(&self, adopted: bool, pick: impl Fn(ProjectFile) -> Vec<PathBuf>) -> Result<Vec<PathBuf>, UnknownKeep> {
        let mut out: Vec<PathBuf> = Vec::new();
        // Own sessions and the sessions of every instance are read the same way: a file that cannot be read says nothing about
        // what it names, so nothing is swept (a half-written file after a crash, a newer format, a sharing violation).
        let sessions_of = |store: &SessionStore, whose: &str| -> Option<Vec<PathBuf>> {
            let mut found = Vec::new();
            for f in store
                .all_files()
                .inspect_err(|e| log::warn!("the sessions of {whose} cannot be listed ({e}); nothing is swept"))
                .ok()?
            {
                match ProjectFile::load(&f) {
                    Ok(p) => found.extend(pick(p)),
                    // The session ended and took its file with it between the listing and the read.
                    Err(_) if f.try_exists().is_ok_and(|there| !there) => {}
                    Err(e) => {
                        log::warn!("a session of {whose} cannot be read ({e:#}); nothing is swept");
                        return None;
                    }
                }
            }
            Some(found)
        };
        if let Some(own) = &self.own {
            out.extend(sessions_of(own, "this instance").ok_or(UnknownKeep::OwnSession)?);
        }
        if self.scope == InstanceScope::Main {
            let Some(data) = &self.data else { return Ok(out) };
            for dir in instance_folders(data).ok_or(UnknownKeep::OtherInstance)? {
                out.extend(sessions_of(&SessionStore::new(dir.clone()), "another instance").ok_or(UnknownKeep::OtherInstance)?);
                if adopted {
                    match std::fs::read_to_string(dir.join(ADOPTED_STORES)) {
                        Ok(text) => out.extend(text.lines().filter(|l| !l.is_empty()).map(PathBuf::from)),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => {
                            log::warn!("the stores another instance adopted cannot be read ({e}); nothing is swept");
                            return Err(UnknownKeep::OtherInstance);
                        }
                    }
                }
            }
        }
        Ok(out)
    }
}

/// The files and folders a session names: its sources, and the performance captures its profiling state has open (a capture is
/// opened by path, like a source: `ui.profiling.captures`, `profile`, `heap` and `baseline`).
fn named_sources(p: ProjectFile) -> Vec<PathBuf> {
    let profiling = p.ui.get("profiling").cloned().unwrap_or(Value::Null);
    let paths = |key: &str| -> Vec<PathBuf> {
        match profiling.get(key) {
            Some(Value::Array(list)) => list.iter().filter_map(Value::as_str).map(PathBuf::from).collect(),
            Some(Value::String(one)) => vec![PathBuf::from(one)],
            _ => Vec::new(),
        }
    };
    let captures: Vec<PathBuf> = ["captures", "profile", "heap", "baseline"].into_iter().flat_map(paths).collect();
    p.sources.into_iter().map(PathBuf::from).chain(captures).collect()
}

/// The folders `instances/<pid>/` below `data`. A missing `instances` folder is no instance (the normal first start);
/// names that are not a pid, and files, are ignored. `None` when the folder cannot be read or holds more than
/// [`MAX_INSTANCE_DIRS`] instance folders.
fn instance_folders(data: &Path) -> Option<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(data.join(INSTANCES_DIR)) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Some(Vec::new()),
        Err(e) => {
            log::warn!("the instances folder cannot be read ({e}); nothing is swept");
            return None;
        }
    };
    let mut dirs = Vec::new();
    for entry in entries {
        let Ok(entry) = entry else { return None };
        if entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()).is_none() || !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        dirs.push(entry.path());
        if dirs.len() > MAX_INSTANCE_DIRS {
            log::warn!("more than {MAX_INSTANCE_DIRS} instance folders; nothing is swept");
            return None;
        }
    }
    Some(dirs)
}

/// The session folders (see the module docs). Plain files; testable without Tauri.
#[derive(Debug, Clone)]
pub struct SessionStore {
    dir: PathBuf,
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
struct SessionManifest {
    version: u32,
    #[serde(default)]
    windows: Vec<String>,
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
    /// (a restart reopens them by path). Never fails.
    pub fn rotate(&self) {
        let mut previous = self.listed(SESSIONS_DIR);
        let recovered = self.dir.join(RECOVERED_DIR);
        let _ = std::fs::remove_dir_all(&recovered);
        let mut copied = Vec::new();
        for label in previous.drain(..) {
            if let (Some(from), Some(to)) = (self.file(SESSIONS_DIR, &label), self.file(RECOVERED_DIR, &label)) {
                if to.parent().is_some_and(|p| std::fs::create_dir_all(p).is_ok()) && std::fs::copy(from, to).is_ok() {
                    copied.push(label);
                }
            }
        }
        if let Err(e) = self
            .write_manifest(RECOVERED_DIR, copied)
            .and_then(|_| self.write_manifest(SESSIONS_DIR, Vec::new()))
        {
            log::warn!("could not prepare session recovery: {e:#}");
        }
    }

    /// Autosaves a window's session and lists the window in this run's manifest.
    pub fn save(&self, label: &str, project: &ProjectFile) -> anyhow::Result<PathBuf> {
        let path = self.file(SESSIONS_DIR, label).ok_or_else(|| anyhow::anyhow!("invalid window"))?;
        std::fs::create_dir_all(path.parent().ok_or_else(|| anyhow::anyhow!("invalid session folder"))?)?;
        project.save(&path)?;
        let mut windows = self.current_manifest();
        if !windows.iter().any(|w| w == label) {
            windows.push(label.to_string());
            self.write_manifest(SESSIONS_DIR, windows)?;
        }
        Ok(path)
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

    /// Every session file there is (this run's and the recovered ones). A folder that is not there has none; one that
    /// cannot be listed is an error, never an empty list (the keep set of a sweep is built from it).
    pub fn all_files(&self) -> std::io::Result<Vec<PathBuf>> {
        let mut files = Vec::new();
        for folder in [SESSIONS_DIR, RECOVERED_DIR] {
            let entries = match std::fs::read_dir(self.dir.join(folder)) {
                Ok(r) => r,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            for entry in entries {
                let entry = entry?;
                // The manifest and anything else that is not a window's folder holds no session.
                if !entry.file_type()?.is_dir() {
                    continue;
                }
                let file = entry.path().join(SESSION_FILE);
                match std::fs::metadata(&file) {
                    Ok(m) if m.is_file() => files.push(file),
                    Ok(_) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                }
            }
        }
        Ok(files)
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

/// Debrief exits (`RunEvent::Exit`): plugins stop, jobs are interrupted, the instance marker goes. Every step
/// is bounded ([`teardown_step`]), so a stuck plugin or job cannot keep the process alive.
pub fn exit_teardown<R: tauri::Runtime>(app: &tauri::AppHandle<R>) {
    exit_teardown_once(app, &TEARDOWN_STARTED);
}

/// [`exit_teardown`] with its once-only flag passed in (a test that runs the teardown owns a flag of its own, so two tests in
/// one process never take each other's turn).
fn exit_teardown_once<R: tauri::Runtime>(app: &tauri::AppHandle<R>, started: &AtomicBool) {
    // Once only: the exit watchdog and the normal exit path may both get here.
    if started.swap(true, Ordering::SeqCst) {
        return;
    }
    use tauri::Manager;
    let a = app.clone();
    teardown_step("plugins", TEARDOWN_STEP_LIMIT, move || {
        if let Some(w) = a.try_state::<Windows>() {
            w.shutdown_plugins();
        }
        // The plugin processes (they would also exit when Debrief does: their connection closes).
        if let Some(s) = a.try_state::<crate::AppState>() {
            s.plugins.shutdown();
        }
    });
    let a = app.clone();
    teardown_step("browser", TEARDOWN_STEP_LIMIT, move || crate::browser::shutdown(&a));
    let a = app.clone();
    teardown_step("jobs", TEARDOWN_STEP_LIMIT, move || crate::jobs::shutdown(&a));
    // After the jobs (their end posts messages): the debounced notifications reach the disk.
    let a = app.clone();
    teardown_step("notifications", TEARDOWN_STEP_LIMIT, move || {
        if let Some(c) = a.try_state::<crate::notification_centre::NotificationCentre>() {
            c.flush();
        }
    });
    if let Some(life) = app.try_state::<Lifecycle>() {
        // Before the folder goes: a separate instance's own scratch stores (nothing reopens or sweeps them later). Bounded
        // like every step, and `end` runs whatever happened: a store left by a cut-off removal names no session once the
        // folder is gone, and the main instance's next sweep removes it.
        if life.retires_own_stores() {
            if let Some(s) = app.try_state::<crate::AppState>() {
                let made = s.made.clone();
                teardown_step("own stores", TEARDOWN_STEP_LIMIT, move || {
                    let n = made.retire();
                    log::info!(Stores = n as u64; "Teardown: scratch stores of this separate instance removed");
                });
            }
        }
        life.end();
        log::info!("Teardown: instance marker removed");
    }
}

static TEARDOWN_STARTED: AtomicBool = AtomicBool::new(false);

/// How long the windows may take to close after an exit request before the exit watchdog ends the process.
pub const EXIT_STALL_LIMIT: std::time::Duration = std::time::Duration::from_secs(8);

/// Ends a quit that stalls while its windows close (seen with WebView2 in a non-interactive session, where
/// closing the webview waited for its driver): after [`EXIT_STALL_LIMIT`] without reaching `RunEvent::Exit`,
/// logs the windows still open, runs the bounded [`exit_teardown`] (which also removes the running marker, so
/// the next start reports no crash) and ends the process with `code`. Armed once per process.
pub fn arm_exit_watchdog<R: tauri::Runtime>(app: &tauri::AppHandle<R>, code: i32) {
    arm_exit_watchdog_with(app, code, EXIT_STALL_LIMIT, |code| std::process::exit(code));
}

fn arm_exit_watchdog_with<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    code: i32,
    limit: std::time::Duration,
    end: impl FnOnce(i32) + Send + 'static,
) {
    static ARMED: AtomicBool = AtomicBool::new(false);
    if ARMED.swap(true, Ordering::SeqCst) {
        return;
    }
    let app = app.clone();
    let spawned = std::thread::Builder::new().name("debrief-exit-watchdog".into()).spawn(move || {
        std::thread::sleep(limit);
        use tauri::Manager;
        let open = || app.windows().into_keys().collect::<Vec<_>>();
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

/// Logs a panic on any thread (UI, Tauri's async runtime, rayon pools, watcher and event-bus threads,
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
    let op = crate::activity::current_op().unwrap_or_default();
    let window = crate::activity::current_window().unwrap_or_default();
    log::error!(
        Severity = "Fatal", Thread = thread.as_str(), Location = location.as_str(), Backtrace = backtrace.as_str(),
        OperationId = op.as_str(), Window = window.as_str();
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
#[tauri::command]
pub async fn app_status(state: CurrentWindow, lifecycle: State<'_, Lifecycle>) -> CmdResult<AppStatus> {
    Ok(AppStatus {
        version: env!("CARGO_PKG_VERSION"),
        safe_mode: lifecycle.safe_mode,
        previous_crash: lifecycle.previous_crash && state.label() == MAIN,
        session_available: lifecycle.session_path(state.label()).is_some(),
    })
}

/// The relaunched process's command line, built here only (the webview sends no arguments): the flags,
/// then `--` and the session file to reopen. The session must be an existing file (canonicalised, so
/// absolute); anything else is left out, so no path can turn into a flag of the new process. Private: every restart goes
/// through [`restart_with`], which also hands the session over.
fn relaunch_args(safe_mode: bool, session: Option<&Path>) -> Vec<std::ffi::OsString> {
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
pub(crate) fn session_to_reopen(state: &CurrentWindow, lifecycle: &Lifecycle, reopen: bool) -> Option<PathBuf> {
    reopen.then(|| lifecycle.session_path(state.label())).flatten()
}

/// Relaunches Debrief, optionally in safe mode, reopening the calling window's autosaved session when
/// `reopen_session` (save it first with `save_session`).
#[tauri::command]
pub async fn restart_app<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: CurrentWindow,
    lifecycle: State<'_, Lifecycle>,
    safe_mode: bool,
    reopen_session: bool,
) -> CmdResult<()> {
    relaunch(&app, safe_mode, session_to_reopen(&state, &lifecycle, reopen_session).as_deref()).map_err(err)?;
    Ok(())
}

/// Starts a new Debrief process (optionally in safe mode, reopening `session`) and quits this one. Also used by
/// the start-up watchdog's "Restart in Safe Mode" (`startup_watchdog`).
pub(crate) fn relaunch<R: tauri::Runtime>(app: &tauri::AppHandle<R>, safe_mode: bool, session: Option<&Path>) -> anyhow::Result<()> {
    restart_with(app, safe_mode, session, |exe, args| {
        debrief_core::process::quiet_command(exe).args(args).spawn()?;
        Ok(())
    })
}

/// The one restart: builds the new process's arguments, hands the session over (a separate instance's folder and stores stay
/// for the successor, written before the start), releases the single-instance lock, runs `launch` with the program and
/// arguments, then quits this process. When the hand-over cannot be written nothing starts; when `launch` fails (the spawn,
/// a declined administrator prompt) the hand-over is undone and this process goes on. `restart_app`, the start-up
/// watchdog and `restart_elevated` all come through here: only this function can build the arguments ([`relaunch_args`]).
pub(crate) fn restart_with<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    safe_mode: bool,
    session: Option<&Path>,
    launch: impl FnOnce(&Path, &[std::ffi::OsString]) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    start_successor(app, safe_mode, session, launch)?;
    crate::window_manager::quit(app);
    Ok(())
}

/// [`restart_with`] up to the quit: the arguments, the hand-over, the lock, `launch`; undone when it cannot be done.
pub(crate) fn start_successor<R: tauri::Runtime>(
    app: &tauri::AppHandle<R>,
    safe_mode: bool,
    session: Option<&Path>,
    launch: impl FnOnce(&Path, &[std::ffi::OsString]) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let args = relaunch_args(safe_mode, session);
    // The successor reads the session this process saved, and reopens the stores it names, after this process has ended.
    let life = tauri::Manager::try_state::<Lifecycle>(app);
    let handing_over = args.iter().any(|a| a == crate::instance::END_OF_FLAGS);
    if let (true, Some(life)) = (handing_over, &life) {
        life.hand_over()
            .map_err(|e| anyhow::anyhow!("the session could not be handed to the new process, so Debrief was not restarted ({e})"))?;
    }
    // The new process must become the running instance, not hand over to this one.
    crate::instance::release(app);
    if let Err(e) = launch(&exe, &args) {
        if let (true, Some(life)) = (handing_over, &life) {
            life.cancel_hand_over();
        }
        return Err(e);
    }
    log::info!(SafeMode = safe_mode, Reopen = handing_over; "Restarting");
    Ok(())
}

/// Autosaves the calling window's session (open files, profile, UI state) for crash recovery.
#[tauri::command]
pub async fn save_session(state: CurrentWindow, lifecycle: State<'_, Lifecycle>, ui: Value, reports: Option<Vec<Value>>) -> CmdResult<()> {
    let Some(store) = &lifecycle.sessions else { return Ok(()) };
    let mut project = crate::workspace_commands::session_of(&state, "Last session".into(), ui).await?;
    // Autosave never fails over a report: one that does not parse is left out.
    project.reports = reports
        .unwrap_or_default()
        .into_iter()
        .filter_map(|r| debrief_core::report::Report::parse(r).ok())
        .collect();
    crate::error::lift(store.save(state.label(), &project).map(|_| ()).map_err(err))
}

/// Path of the calling window's autosaved session (open it with `open_project`, which it is granted to),
/// if any.
#[tauri::command]
pub async fn last_session(
    state: CurrentWindow,
    grants: crate::paths::WindowGrants,
    lifecycle: State<'_, Lifecycle>,
) -> CmdResult<Option<String>> {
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
#[tauri::command]
pub async fn restore_windows<R: tauri::Runtime>(
    app: tauri::AppHandle<R>,
    state: CurrentWindow,
    lifecycle: State<'_, Lifecycle>,
) -> CmdResult<usize> {
    let Some(store) = &lifecycle.sessions else { return Ok(0) };
    if lifecycle.restored.swap(true, Ordering::SeqCst) {
        return Ok(0);
    }
    let mut opened = 0;
    for (label, path) in store.recovered() {
        if label == MAIN || label == state.label() {
            continue;
        }
        match crate::window_manager::open_new(&app, vec![path.to_string_lossy().into_owned()]) {
            Ok(_) => opened += 1,
            Err(e) => log::warn!("could not restore a window: {e:#}"),
        }
    }
    log::info!(Windows = opened as u64; "Windows restored after a crash");
    Ok(opened)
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
    #[cfg_attr(
        target_os = "macos",
        ignore = "macOS creates the tray menu on the main thread only, and the test harness runs tests on worker threads; it runs on Linux and Windows CI"
    )]
    fn quitting_finishes_with_live_tail_jobs_and_the_tray() {
        use crate::test_support::{block, test_app_with_commands, window, TempDir};
        use tauri::Manager;
        let dir = TempDir::new("quit-bounded");
        let log = dir.0.join("a.log");
        std::fs::write(&log, "2026-10-14 10:00:00 INFO first\n").unwrap();
        let app = test_app_with_commands(None);
        let _main = window(&app, "main");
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
        // Where the platform cannot hold a tray (Linux without GTK initialised, as under the mock runtime) Debrief
        // runs without one; the teardown must be bounded either way.
        crate::tray::create(app.handle());
        let (entered, running) = std::sync::mpsc::channel();
        let spec = crate::jobs::JobSpec::new(crate::jobs::JobKind::Export, "Never stops").window("main");
        let controls = crate::jobs::Controls::cancel(|| std::thread::sleep(std::time::Duration::from_secs(30)));
        crate::jobs::spawn(
            app.handle(),
            spec,
            controls,
            move |_ctx: &crate::jobs::JobCtx| -> Result<crate::jobs::Done<()>, String> {
                let _ = entered.send(());
                std::thread::sleep(std::time::Duration::from_secs(30));
                Ok(crate::jobs::Done::new(()))
            },
        )
        .unwrap();
        paddock_testkit::recv("the job to be running", &running);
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
    fn restart_takes_no_arguments_from_the_webview() {
        let app = crate::test_support::test_app_with_commands(None);
        let main = crate::test_support::window(&app, "main");
        // The old `reopen` list is not part of the commands any more: they need `reopenSession`.
        for cmd in ["restart_app", "restart_elevated"] {
            let sent = serde_json::json!({ "safeMode": false, "reopen": ["--export-diagnostics", "/tmp/x.zip", "--force"] });
            assert!(crate::tools::tests::ipc(&main, cmd, sent).is_err(), "{cmd}");
        }
        // Without a saved session nothing is reopened: the command line holds no path at all.
        let state = CurrentWindow::of(&main, "main").unwrap();
        let lifecycle = Lifecycle::begin(None, false);
        assert_eq!(session_to_reopen(&state, &lifecycle, true), None);
        assert_eq!(session_to_reopen(&state, &lifecycle, false), None);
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
        // A task on Tauri's async runtime (tokio worker threads).
        let task = tauri::async_runtime::spawn(async { panic!("boom in an async task (hook test)") });
        assert!(crate::test_support::block(task).is_err());
        assert_eq!(crashes("boom in an async task (hook test)").len(), 1);
        // A blocking-pool task (where commands do their work).
        let blocking = tauri::async_runtime::spawn_blocking(|| panic!("boom in a blocking task (hook test)"));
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
        ); // PID reused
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

        assert_eq!(prune_instances(&d, 99, &probe), 4);
        let mut left: Vec<String> = std::fs::read_dir(&instances)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        left.sort();
        assert_eq!(left, ["10", "30", "60", "notes"]);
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

    /// The sources saved sessions name: this run's, the recovered ones, and nothing from a session file that is corrupt.
    #[test]
    fn session_sources_come_from_saved_and_recovered_sessions_and_a_corrupt_one_stops_the_sweep() {
        let d = temp("session-sources");
        {
            let store = SessionStore::new(d.clone());
            store.rotate();
            store.save("w-old", &project_naming(&["/bundles/a/old.log"])).unwrap();
            std::fs::write(d.join(MARKER), r#"{"version":1,"pid":4000000000,"startedAt":1}"#).unwrap();
        }
        let life = Lifecycle::begin_in(Some(d.clone()), false, InstanceScope::Main);
        life.sessions
            .as_ref()
            .unwrap()
            .save(MAIN, &project_naming(&["/bundles/b/new.log", "/bundles/b/more.log"]))
            .unwrap();
        let corrupt = d.join(SESSIONS_DIR).join("w-bad");
        std::fs::create_dir_all(&corrupt).unwrap();
        std::fs::write(corrupt.join(SESSION_FILE), "{ not json").unwrap();
        // A session that cannot be read says nothing about what it names: the sources are not known (nothing is swept), and the
        // way out for a file that stays corrupt is Settings ▸ Storage ▸ Sessions ▸ Clear.
        assert_eq!(life.keep_source().sources(), None);
        std::fs::remove_dir_all(&corrupt).unwrap();
        let mut got = life.session_sources();
        got.sort();
        let want: Vec<PathBuf> = ["/bundles/a/old.log", "/bundles/b/more.log", "/bundles/b/new.log"]
            .iter()
            .map(PathBuf::from)
            .collect();
        assert_eq!(got, want);
        assert!(Lifecycle::begin_in(None, false, InstanceScope::Main).session_sources().is_empty());
    }

    /// A lifecycle of `scope` for process `pid` in `data`, where every pid below 100 runs.
    fn life_of(data: &Path, scope: InstanceScope, pid: u32) -> Lifecycle {
        Lifecycle::begin_with(Some(data.to_path_buf()), false, scope, pid, &|p| {
            if p < 100 {
                Look::Started(1_000)
            } else {
                Look::Gone
            }
        })
    }

    /// The first start has no `instances` folder: nothing is kept for it, which is not "not known".
    #[test]
    fn a_missing_instances_folder_is_an_empty_keep_set() {
        let d = temp("keep-first-start");
        let main = life_of(&d, InstanceScope::Main, 30);
        assert!(!d.join(INSTANCES_DIR).exists());
        assert_eq!(main.keep_source().stores(), Some(Vec::new()));
        assert_eq!(main.keep_source().sources(), Some(Vec::new()));
    }

    /// Names that are not a pid and files in `instances` are not instances.
    #[test]
    fn names_that_are_not_a_pid_and_files_in_instances_are_ignored() {
        let d = temp("keep-ignored-names");
        std::fs::create_dir_all(d.join(INSTANCES_DIR).join("not-a-pid")).unwrap();
        std::fs::write(d.join(INSTANCES_DIR).join("55"), b"a file").unwrap();
        // Enough of them that counting them would pass the limit.
        for n in 0..300 {
            std::fs::create_dir_all(d.join(INSTANCES_DIR).join(format!("x{n}"))).unwrap();
        }
        let main = life_of(&d, InstanceScope::Main, 30);
        assert_eq!(main.keep_source().stores(), Some(Vec::new()));
    }

    /// Main's keep set holds what a separate instance's saved or recovered session names, and what it adopted.
    #[test]
    fn main_keeps_what_separate_instances_name_adopted_or_saved() {
        let d = temp("keep-union");
        let sep = d.join(INSTANCES_DIR).join("20");
        let store = SessionStore::new(sep.clone());
        store
            .save(
                "w-1",
                &ProjectFile {
                    version: 1,
                    store: Some(d.join("stores-a").to_string_lossy().into_owned()),
                    sources: vec![d.join("one.log").to_string_lossy().into_owned()],
                    ..Default::default()
                },
            )
            .unwrap();
        std::fs::write(sep.join(ADOPTED_STORES), format!("{}\n\n", d.join("stores-adopted").display())).unwrap();
        let main = life_of(&d, InstanceScope::Main, 30);
        let mut stores = main.keep_source().stores().unwrap();
        stores.sort();
        assert_eq!(stores, [d.join("stores-a"), d.join("stores-adopted")]);
        assert_eq!(main.keep_source().sources().unwrap(), [d.join("one.log")]);
    }

    /// A separate instance lists only its own sessions (it cannot read main's), as before.
    #[test]
    fn a_separate_instance_lists_only_its_own_sessions() {
        let d = temp("keep-separate");
        let (main_log, own_log) = (d.join("main.log"), d.join("own.log"));
        SessionStore::new(d.clone())
            .save("main", &project_naming(&[main_log.to_str().unwrap()]))
            .unwrap();
        let sep = life_of(&d, InstanceScope::Separate, 20);
        assert_eq!(sep.keep_source().sources(), Some(Vec::new()));
        sep.sessions
            .as_ref()
            .unwrap()
            .save("main", &project_naming(&[own_log.to_str().unwrap()]))
            .unwrap();
        assert_eq!(sep.keep_source().sources().unwrap(), [own_log]);
    }

    /// An instances folder that cannot be listed: not known, so every sweep stops.
    #[test]
    fn an_unreadable_instances_folder_stops_every_sweep() {
        let d = temp("keep-unreadable-folder");
        // `instances` is a file: listing it fails with something other than "not found".
        std::fs::write(d.join(INSTANCES_DIR), b"not a folder").unwrap();
        let main = life_of(&d, InstanceScope::Main, 30);
        assert_eq!(main.keep_source().stores(), None);
        assert_eq!(main.keep_source().sources(), None);
    }

    /// A session file of an instance that cannot be read: not known (it may name a store), so every sweep stops.
    #[test]
    fn an_unreadable_session_inside_an_instance_stops_every_sweep() {
        let d = temp("keep-unreadable-session");
        let bad = d.join(INSTANCES_DIR).join("20").join(SESSIONS_DIR).join("w-1");
        std::fs::create_dir_all(&bad).unwrap();
        std::fs::write(bad.join(SESSION_FILE), "{ not json").unwrap();
        let main = life_of(&d, InstanceScope::Main, 30);
        assert_eq!(main.keep_source().stores(), None);
    }

    /// The list of stores an instance adopted that cannot be read: not known (it may name a store), so every sweep stops.
    #[test]
    fn an_unreadable_adopted_list_stops_every_sweep() {
        let d = temp("keep-unreadable-adopted");
        // A folder where the file belongs: reading it fails with something other than "not found".
        std::fs::create_dir_all(d.join(INSTANCES_DIR).join("20").join(ADOPTED_STORES)).unwrap();
        let main = life_of(&d, InstanceScope::Main, 30);
        assert_eq!(main.keep_source().stores(), None);
    }

    /// More instance folders than the limit: not known, so every sweep stops.
    #[test]
    fn more_instances_than_the_limit_stop_every_sweep() {
        let d = temp("keep-too-many");
        for pid in 1000..(1000 + MAX_INSTANCE_DIRS as u32 + 1) {
            std::fs::create_dir_all(d.join(INSTANCES_DIR).join(pid.to_string())).unwrap();
        }
        let main = life_of(&d, InstanceScope::Main, 30);
        // (The start pruned none: the table says only pids below 100 run, so they were removed; make them again.)
        for pid in 1000..(1000 + MAX_INSTANCE_DIRS as u32 + 1) {
            std::fs::create_dir_all(d.join(INSTANCES_DIR).join(pid.to_string())).unwrap();
        }
        assert_eq!(main.keep_source().stores(), None);
        // Exactly at the limit it is known.
        std::fs::remove_dir_all(d.join(INSTANCES_DIR).join("1000")).unwrap();
        assert_eq!(main.keep_source().stores(), Some(Vec::new()));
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
        use tauri::Manager;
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
        let app = test_app(None);
        app.manage(Lifecycle::begin(Some(d.clone()), false));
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
            tauri::async_runtime::block_on(restore_windows(h.clone(), main_window(&app), life())).unwrap(),
            1
        );
        assert_eq!(
            tauri::async_runtime::block_on(restore_windows(h.clone(), main_window(&app), life())).unwrap(),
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
        app2.manage(Lifecycle::begin(None, false));
        save_session(main_window(&app2), app2.state::<Lifecycle>(), Value::Null, None)
            .now()
            .unwrap();
        assert_eq!(
            tauri::async_runtime::block_on(restore_windows(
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

    use tauri::Manager as _;

    /// A separate instance of pid 20 in `d`, with a saved session for window `main`; the app has it managed.
    fn separate_with_a_session(d: &Path) -> (tauri::App<tauri::test::MockRuntime>, PathBuf, PathBuf) {
        let app = crate::test_support::test_app(None);
        let life = Lifecycle::begin_with(Some(d.to_path_buf()), false, InstanceScope::Separate, 20, &|p| {
            if p == 20 {
                Look::Started(1_000)
            } else {
                Look::Gone
            }
        });
        let session = life
            .sessions
            .as_ref()
            .unwrap()
            .save(
                MAIN,
                &ProjectFile {
                    version: 1,
                    name: "x".into(),
                    profile: "name = 'x'".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        let folder = d.join(INSTANCES_DIR).join("20");
        app.manage(life);
        (app, session, folder)
    }

    /// Finding 3: every restart (`restart_app`, the watchdog's, `restart_elevated`) goes through `start_successor`: the
    /// hand-over is written before `launch`, kept when it starts, undone when it fails (the spawn, a declined prompt), and a
    /// hand-over that cannot be written stops the restart before anything starts.
    #[test]
    fn a_restart_hands_the_session_over_before_the_launch_and_undoes_it_when_the_launch_fails() {
        let d = temp("restart-hand-over");
        let (app, session, folder) = separate_with_a_session(&d);
        let life = app.state::<Lifecycle>();

        let err = start_successor(app.handle(), false, Some(&session), |_, _| {
            assert!(folder.join(HANDED_OVER).is_file(), "the hand-over is written before the start");
            Err(anyhow::anyhow!("the administrator prompt was declined"))
        })
        .unwrap_err();
        assert!(err.to_string().contains("declined"), "{err}");
        assert!(
            !folder.join(HANDED_OVER).exists() && life.retires_own_stores(),
            "a failed launch is undone"
        );

        let mut got = Vec::new();
        start_successor(app.handle(), true, Some(&session), |_, args| {
            got = args.to_vec();
            Ok(())
        })
        .unwrap();
        assert_eq!(got.len(), 3, "{got:?}");
        assert!(
            folder.join(HANDED_OVER).is_file() && !life.retires_own_stores(),
            "a started launch keeps the hand-over"
        );

        // No session to reopen: nothing is handed over.
        life.cancel_hand_over();
        start_successor(app.handle(), false, None, |_, args| {
            assert!(args.is_empty());
            Ok(())
        })
        .unwrap();
        assert!(!folder.join(HANDED_OVER).exists() && life.retires_own_stores());

        // A hand-over that cannot be written: the launch never runs.
        let outside = d.join("outside.debriefproj");
        std::fs::copy(&session, &outside).unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        std::fs::write(&folder, b"in the way").unwrap();
        let mut launched = false;
        let r = start_successor(app.handle(), false, Some(&outside), |_, _| {
            launched = true;
            Ok(())
        });
        assert!(r.is_err() && !launched, "nothing starts when the session cannot be handed over");
        std::fs::remove_file(&folder).ok();
        std::fs::remove_dir_all(d).ok();
    }

    /// Finding 3, the caller `restart_elevated` (the UAC prompt is declined off Windows by construction): it ends in an error
    /// and the instance is as before, so its quit still removes the folder and the stores.
    #[cfg(not(windows))]
    #[test]
    fn restart_as_administrator_that_does_not_start_leaves_no_hand_over() {
        let d = temp("restart-elevated");
        let app = crate::test_support::test_app_with_commands(None);
        let life = Lifecycle::begin_with(Some(d.clone()), false, InstanceScope::Separate, 21, &|_| Look::Gone);
        life.sessions
            .as_ref()
            .unwrap()
            .save(
                MAIN,
                &ProjectFile {
                    version: 1,
                    name: "x".into(),
                    profile: "name = 'x'".into(),
                    ..Default::default()
                },
            )
            .unwrap();
        app.manage(life);
        let own = d.join(INSTANCES_DIR).join("21");
        let err = crate::tools::tests::ipc(
            &crate::test_support::window(&app, "main"),
            "restart_elevated",
            serde_json::json!({"reopenSession": true}),
        )
        .unwrap_err();
        assert!(err["message"].as_str().unwrap().contains("only available on Windows"), "{err}");
        assert!(!own.join(HANDED_OVER).exists(), "a restart that did not start left a hand-over");
        assert!(app.state::<Lifecycle>().retires_own_stores());
        std::fs::remove_dir_all(d).ok();
    }

    /// Finding 3, the caller `restart_elevated`: a started elevated process gets the session handed over exactly as `restart_app`'s
    /// successor does, so the multi-GB store is not retired under it.
    #[test]
    fn restart_as_administrator_hands_the_session_over_like_every_restart() {
        let d = temp("restart-elevated-ok");
        let (app, session, folder) = separate_with_a_session(&d);
        let mut quit = false;
        crate::system::restart_elevated_with(
            app.handle(),
            Some(&session),
            |_, args| {
                assert!(args.iter().any(|a| a == crate::instance::END_OF_FLAGS), "{args:?}");
                assert!(
                    folder.join(HANDED_OVER).is_file(),
                    "the elevated process starts before the hand-over is written"
                );
                Ok(())
            },
            || quit = true,
        )
        .unwrap();
        assert!(quit);
        assert!(
            !app.state::<Lifecycle>().retires_own_stores(),
            "the exit would remove the store the elevated process reopens"
        );
        // A declined prompt: undone, and no quit.
        app.state::<Lifecycle>().cancel_hand_over();
        let mut quit = false;
        let r = crate::system::restart_elevated_with(
            app.handle(),
            Some(&session),
            |_, _| Err("the administrator prompt was declined".into()),
            || quit = true,
        );
        assert!(r.is_err() && !quit && !folder.join(HANDED_OVER).exists());
        std::fs::remove_dir_all(d).ok();
    }

    /// Finding 7, M3: the exit of a separate instance removes the stores it made inside a bounded step, and ends its folder;
    /// one that handed a session over keeps both.
    #[test]
    fn the_exit_of_a_separate_instance_removes_its_stores_and_its_folder() {
        let d = temp("exit-retire");
        let (app, _session, folder) = separate_with_a_session(&d);
        let window = crate::test_support::main_window(&app);
        let engine = &window.arc().engine;
        let store = engine.store().unwrap().store_dir();
        assert!(store.is_dir() && engine.made().contains(&store));
        engine.shutdown(true);
        exit_teardown_once(app.handle(), &AtomicBool::new(false));
        assert!(!store.exists(), "the exit left the store this instance made");
        assert!(!folder.exists(), "the exit left the instance folder");
        std::fs::remove_dir_all(d).ok();
    }
}
