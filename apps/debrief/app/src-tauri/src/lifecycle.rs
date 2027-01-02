//! Robustness around the app's lifetime: safe mode, detection of unclean
//! shutdowns, persisted plugin enable/disable, session autosave/restore and a
//! crash handler that records panics in Debrief's own log.
//!
//! Sessions: [`sessions`].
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
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

pub(crate) mod keep;
pub mod sessions;
use sessions::At;
pub use sessions::{NotOpened, Number, SessionStore};

/// Command-line flag that starts Debrief with built-in importers only and the default profile.
pub const SAFE_MODE_FLAG: &str = "--safe-mode";
pub const MARKER: &str = "running.marker";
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

/// What the system says of this PID (the production [`Probe`]). Whether it runs is `paddock_proc`'s to say, because a program
/// that has ended can still be listed. One that runs but whose start time can't be read is `Unknown`.
pub fn os_probe(pid: u32) -> Look {
    // conformance: pid-liveness — its start time goes along, to compare with a recorded one; without one, whatever holds the pid counts as alive
    look_from(paddock_proc::presence(pid), || paddock_proc::ProcessId::of(pid))
}

/// [`os_probe`] over what was read: whether a program runs under the PID, and which one, asked only then.
fn look_from(presence: paddock_proc::Presence, holder: impl FnOnce() -> Option<paddock_proc::ProcessId>) -> Look {
    use paddock_proc::Presence;
    match presence {
        Presence::Gone => Look::Gone,
        Presence::Unknown => Look::Unknown,
        Presence::Running => holder().map_or(Look::Unknown, |id| Look::Started(id.started().as_micros() / 1_000_000)),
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
    let instances = data.join(INSTANCES_DIR);
    paddock_env::test_guard::before_sweep(&instances);
    let Ok(entries) = std::fs::read_dir(instances) else {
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
        if left_behind(pid, own_pid, probe) && paddock_env::remove_tree(&path).is_ok() {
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
    restores: Mutex<Restores>,
}

/// What this run does with the sessions. Everything that has to outlive the process is on disk ([`sessions`]).
#[derive(Debug, Default)]
struct Restores {
    sessions: BTreeMap<Number, At>,
    /// Why it is not known which sessions there are.
    unread: Option<SessionUnread>,
    /// The windows that were closed with their work.
    closed: BTreeSet<String>,
    /// What [`Lifecycle::hand_over`] gave to the main instance, and the number there.
    given: BTreeMap<Number, Number>,
    /// The stores that this process still uses ([`HeldStore`](keep::HeldStore)).
    held: Vec<keep::Held>,
    /// The number of the next of them.
    next_held: u64,
}

/// What a window holds as it autosaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Holds {
    /// Nothing opened, pasted or noted: an empty window.
    Nothing,
    /// Work, or it could not be found out.
    Work,
}

impl Lifecycle {
    /// [`Lifecycle::begin_in`] for the main instance.
    #[cfg(test)]
    pub fn begin(data: Option<PathBuf>, safe_mode: bool) -> Lifecycle {
        Lifecycle::begin_in(data, safe_mode, InstanceScope::Main)
    }

    /// Records that Debrief is running; detects whether the previous run ended
    /// uncleanly and which sessions were open last.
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
                PreviousRun::Crashed => {
                    previous_crash = true;
                }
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
        let mut restores = Restores::default();
        match sessions.as_ref().map(|s| s.at_start(safe_mode)).transpose() {
            Ok(found) => restores.sessions = found.unwrap_or_default(),
            Err(unread) => {
                log::warn!("No session is opened, and none is removed: {unread}");
                restores.unread = Some(unread);
            }
        }
        Lifecycle {
            safe_mode,
            previous_crash,
            data,
            dir,
            scope,
            own,
            sessions,
            restores: Mutex::new(restores),
        }
    }

    /// Clean shutdown: the next start will not report a crash. A separate
    /// instance removes its whole folder; the main instance removes the marker
    /// unless a newer process has taken it over.
    pub fn end(&self) {
        let Some(d) = &self.dir else { return };
        match self.scope {
            InstanceScope::Separate => {
                let _ = paddock_env::remove_tree(d);
            }
            InstanceScope::Main => {
                // The person could end Debrief, so what its windows opened did not stop it.
                let windows: Vec<String> = crate::sync::lock(&self.restores).windows();
                for label in windows {
                    self.opened_well(&label);
                }
                if MarkerFile::read(&d.join(MARKER)) == MarkerFile::Found(self.own) {
                    let _ = paddock_env::remove_file(d.join(MARKER));
                }
            }
        }
    }

    /// The sessions of the main instance.
    fn shared(&self) -> Option<SessionStore> {
        self.data.clone().map(SessionStore::new)
    }

    /// The opened files and folders that the saved sessions name, or an error when one
    /// cannot be read, and in a separate instance. The sessions of separate instances (`instances/<pid>/`) are not listed: they are not
    /// swept by (and not visible to) the main instance, and a project they open marks its own bundle folders as used.
    /// An error also while another Debrief may run beside this one: what it has open is not known. `may_run` looks at a process.
    pub fn session_sources(&self, may_run: &dyn Fn(u32) -> bool) -> Result<NeededSources, SessionUnread> {
        let mut sources: Vec<PathBuf> = self
            .known_sessions()?
            .map_or_else(|| Ok(Vec::new()), SessionStore::saved)?
            .into_iter()
            .flat_map(|session| session.sources)
            .map(PathBuf::from)
            .collect();
        sources.sort();
        sources.dedup();
        match self.beside(may_run) {
            Ok(None) => Ok(NeededSources(sources)),
            Ok(Some(beside)) => Err(SessionUnread::Beside(beside.to_string())),
            Err(why) => Err(SessionUnread::Beside(why)),
        }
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
}

/// The files that the saved sessions need, for whoever removes unpacked bundles. Only a [`Lifecycle`] can say it: who
/// does not ask does not compile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeededSources(Vec<PathBuf>);

impl std::ops::Deref for NeededSources {
    type Target = [PathBuf];
    fn deref(&self) -> &[PathBuf] {
        &self.0
    }
}

/// A test says itself what is needed.
#[cfg(test)]
impl From<Vec<PathBuf>> for NeededSources {
    fn from(sources: Vec<PathBuf>) -> NeededSources {
        NeededSources(sources)
    }
}

/// Which stores and bundles the saved sessions need is not known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionUnread {
    /// The folder of saved sessions cannot be listed.
    Folder { folder: PathBuf, why: String },
    /// A saved session cannot be read.
    File {
        /// Below Debrief's data folder, so it may stand in the log.
        file: PathBuf,
        why: String,
    },
    /// This is a separate instance: the sessions of the main one are not its own.
    OtherInstance,
    /// Another Debrief runs beside this one, or whether one does is not known: the sentence that says it.
    Beside(String),
}

impl SessionUnread {
    fn new(data: &Path, file: &Path, why: String) -> SessionUnread {
        let file = file.strip_prefix(data).unwrap_or(file).to_path_buf();
        SessionUnread::File { file, why }
    }

    /// Where the store of the session in `file` is could not be found out, so nobody can say whose it is.
    fn store_lost(data: &Path, file: &Path, why: String) -> SessionUnread {
        SessionUnread::new(data, file, format!("where its store is could not be found out: {why}"))
    }

    /// Logs that a start removed none of `what`.
    pub fn log_kept_at_start(&self, what: &str) {
        match self {
            // Nothing is wrong: the next start of the main instance does it.
            SessionUnread::OtherInstance => log::info!("A separate instance removes no {what}: the main one does"),
            SessionUnread::Beside(why) => log::info!("No {what} was removed at this start: {why}"),
            SessionUnread::File { .. } | SessionUnread::Folder { .. } => log::warn!("No {what} was removed at this start: {self}"),
        }
    }
}

impl std::fmt::Display for SessionUnread {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SessionUnread::Folder { folder, why } => write!(
                f,
                "Debrief cannot list the saved sessions in the folder {} of its data folder ({why}), so which there are is not \
                 known. Check the rights on that folder and try again",
                folder.display(),
            ),
            SessionUnread::File { file, why } => write!(
                f,
                "Debrief cannot read the saved session {} in its data folder ({why}), so what it still needs is not known. Make it readable, or \
                 clear it in Settings, Storage, under “Saved work”, if you do not need it, and try again",
                file.display(),
            ),
            SessionUnread::Beside(why) => f.write_str(why),
            SessionUnread::OtherInstance => f.write_str(
                "this Debrief runs beside the main one (in safe mode, or as a separate instance) and does not know what the saved sessions \
                 still need. To remove stores and opened bundles, clear them from the other window, or start Debrief the normal way",
            ),
        }
    }
}

impl std::error::Error for SessionUnread {}

/// The stores that `source` was pasted into, by its path (`<store>/pasted/x.log`): one, unless a folder further up has the same name.
fn stores_pasted_into(source: &Path) -> impl Iterator<Item = &Path> {
    let is_paste_dir = |folder: &&Path| folder.file_name() == Some(debrief_core::paste::PASTE_DIR.as_ref());
    source.ancestors().filter(is_paste_dir).filter_map(Path::parent)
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
    /// Debrief's own mark goes, and that says "its last work is done". The kit's mark says "the program was asked to end, and did": that one goes
    /// first when the system ends the program, which may not wait. They differ on purpose; what a person is told comes from this one.
    Marker,
}

impl ExitStep {
    /// How long the exit waits for it. All of them together stay below [`crate::window::program::LAST`].
    fn limit(self) -> std::time::Duration {
        std::time::Duration::from_millis(match self {
            ExitStep::Plugins => 2500,
            ExitStep::Browser => 2000,
            ExitStep::Jobs => 2500,
            ExitStep::Notifications => 2500,
            ExitStep::Marker => 0,
        })
    }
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
            teardown_step("plugins", step.limit(), move || {
                let w = a.state::<Windows>();
                w.shutdown_plugins();
                // The plugin processes (they would also exit when Debrief does: their connection closes).
                let s = a.state::<crate::AppState>();
                s.plugins.shutdown();
            });
        }
        ExitStep::Browser => {
            teardown_step("browser", step.limit(), move || crate::browser::shutdown(&a));
        }
        ExitStep::Jobs => {
            teardown_step("jobs", step.limit(), move || crate::jobs::shutdown(&a));
        }
        ExitStep::Notifications => {
            teardown_step("notifications", step.limit(), move || {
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

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStatus {
    pub version: &'static str,
    pub safe_mode: bool,
    pub previous_crash: bool,
    /// The saved work that Debrief doesn't open by itself, for Home; none where it is not known which there is ([`Self::sessions_problem`]).
    pub not_opened: Vec<NotOpenedSession>,
    pub sessions_problem: Option<String>,
}

/// One piece of saved work that Debrief didn't open by itself.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NotOpenedSession {
    pub number: Number,
    /// A sentence for the person.
    pub why: String,
}

/// The start-up facts.
pub async fn app_status(lifecycle: &Lifecycle) -> CmdResult<AppStatus> {
    let (not_opened, sessions_problem) = match lifecycle.listed() {
        Ok(listed) => (listed, None),
        Err(unread) => (Vec::new(), Some(unread.to_string())),
    };
    let not_opened = not_opened.into_iter().map(|(number, why)| NotOpenedSession {
        number,
        why: why.to_string(),
    });
    Ok(AppStatus {
        version: env!("CARGO_PKG_VERSION"),
        safe_mode: lifecycle.safe_mode,
        previous_crash: lifecycle.previous_crash,
        not_opened: not_opened.collect(),
        sessions_problem,
    })
}

/// The relaunched process's command line, built here only. It names no files: each start opens what was open last.
pub(crate) fn relaunch_args(safe_mode: bool) -> Vec<std::ffi::OsString> {
    safe_mode.then(|| SAFE_MODE_FLAG.into()).into_iter().collect()
}

/// Starts a new Debrief process, optionally in safe mode, and quits this one. The windows save their work before. Refused when the work of a
/// separate instance can't be handed over.
pub async fn restart_app(app: App, lifecycle: &Lifecycle, safe_mode: bool) -> CmdResult<()> {
    lifecycle.hand_over().map_err(err)?;
    Ok(relaunch(&app, safe_mode).map_err(err)?)
}

fn relaunch(app: &App, safe_mode: bool) -> anyhow::Result<()> {
    let exe = std::env::current_exe()?;
    let mut cmd = debrief_core::process::quiet_command(exe);
    let start = || {
        cmd.args(relaunch_args(safe_mode)).spawn()?;
        log::info!(SafeMode = safe_mode; "Restarting");
        Ok(())
    };
    crate::instance::replace(app, start)
}

/// Saves the calling window's work (open files, profile, UI state), which the next start opens. `false` when nothing was saved, because
/// Debrief has no data folder in this run.
pub async fn save_session(app: &App, state: CurrentWindow, ui: Value, reports: Option<Vec<Value>>) -> CmdResult<bool> {
    let lifecycle = app.state::<Lifecycle>();
    if lifecycle.sessions.is_none() {
        return Ok(false);
    }
    let mut project =
        crate::workspace_commands::session_of(&state, "Last session".into(), crate::jobs::in_view(app, state.label(), ui)?).await?;
    project.reports = readable_reports(reports.unwrap_or_default());
    // Asked only where it decides something: it costs a question to the store.
    let holds = if project.sources.is_empty() && project.reports.is_empty() {
        crate::workspace_commands::holds(&state).await
    } else {
        Holds::Work
    };
    crate::error::lift(lifecycle.save_session(state.label(), &project, holds).map(|()| true).map_err(err))
}

/// Before an import begins: the window's saved work names the jobs that are under way, so that a kill doesn't hide them.
pub(crate) async fn note_jobs(app: &App, state: &CurrentWindow) -> CmdResult<()> {
    let lifecycle = app.state::<Lifecycle>();
    if lifecycle.sessions.is_none() {
        return Ok(());
    }
    let project = crate::workspace_commands::session_of(state, "Last session".into(), Value::Null).await?;
    lifecycle
        .note_in_session(state.label(), project, |ui| crate::jobs::in_view(app, state.label(), ui))
        .map_err(err)?;
    Ok(())
}

/// The reports an autosave keeps. It never fails over a report: one that does not parse is left out.
fn readable_reports(reports: Vec<Value>) -> Vec<debrief_core::report::Report> {
    reports
        .into_iter()
        .filter_map(|r| debrief_core::report::Report::parse(r).ok())
        .collect()
}

/// Opens what was open last, each piece of work in a window of its own. The main window gets the first, unless it holds something or files of the
/// command line wait there. How many windows got one.
pub(crate) fn open_last(app: &App, opening: crate::desk::Opening) -> usize {
    let life = app.state::<Lifecycle>();
    let mut main_is_free = app.state::<Windows>().get(MAIN).is_some_and(|main| main.is_pristine());
    let mut opened = 0;
    for (number, file) in life.open_last() {
        let paths = vec![file.to_string_lossy().into_owned()];
        if std::mem::take(&mut main_is_free) || sessions::planted("what_was_open_last_takes_no_place") {
            crate::windows::queue_open(app, MAIN, paths);
        } else if let Err(e) = crate::window_manager::open_as(app, paths, opening) {
            log::warn!(Session = number.to_string(); "No window could be made for saved work: Debrief lists it ({e:#})");
            life.has_no_window(number);
            continue;
        }
        opened += 1;
    }
    log::info!(Windows = opened as u64; "What was open last opens again");
    opened
}

/// The person doesn't want this saved work, which no window has, any more.
pub async fn remove_session(lifecycle: &Lifecycle, number: Number) -> CmdResult<()> {
    Ok(lifecycle.remove_session(number).map_err(|why| err(anyhow::anyhow!(why)))?)
}

#[cfg(test)]
mod tests {
    use super::keep::tests::stays;
    use super::keep::Kept;
    use super::sessions::{SESSIONS_DIR, SESSION_FILE};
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
        let app = crate::test_support::test_app_with(None, |parts| parts.lifecycle = life.into());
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
        app.screen().gone(&app, "main", crate::desk::Gone::Closed);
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
        let all: std::time::Duration = EXIT_STEPS.iter().map(|step| step.limit()).sum();
        assert!(all < crate::window::program::LAST, "the mark is late when every step is: {all:?}");
    }

    #[test]
    fn an_autosave_leaves_out_a_report_that_cannot_be_read() {
        let kept = readable_reports(vec![Value::Null, serde_json::json!({ "id": "r" }), serde_json::json!("text")]);
        assert_eq!(kept.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), ["r"]);
        assert!(readable_reports(Vec::new()).is_empty());
    }

    /// No file stands on it: each start opens what was open last.
    #[test]
    fn the_command_line_of_a_restart_says_only_whether_it_is_safe_mode() {
        assert!(relaunch_args(false).is_empty());
        assert_eq!(relaunch_args(true), [SAFE_MODE_FLAG]);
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
        let events: Vec<String> = crate::activity::captured()
            .into_iter()
            // The logger is process-wide: keep only what happened to this plugin, not what tests running alongside did.
            .filter(|c| c.props.get("Kind").is_some_and(|k| k == "domain"))
            .filter(|c| c.props.get("Plugin").is_some_and(|id| id == "net.decryptology.web"))
            .map(|c| c.props["Operation"].clone())
            .collect();
        assert_eq!(events, ["plugin.disabled", "plugin.enabled", "plugin.reset"]);
        let _ = std::fs::remove_dir_all(&dir.0);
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
        paddock_testkit::only_on_ci!("cleans up folders");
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
        paddock_testkit::only_on_ci!("cleans up folders");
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
    fn what_runs_without_a_start_time_is_unknown_and_what_ended_has_none() {
        use paddock_proc::{Presence, ProcessId, StartTime};
        let holder = ProcessId::new(5, StartTime::from_micros(7_900_000));
        let table = [
            (Presence::Running, Some(holder), Look::Started(7)),
            (Presence::Running, None, Look::Unknown),
            // Its start time can still be read on Windows, and says nothing.
            (Presence::Gone, Some(holder), Look::Gone),
            (Presence::Unknown, Some(holder), Look::Unknown),
        ];
        for (presence, holder, look) in table {
            assert_eq!(look_from(presence, || holder), look, "{presence:?} {holder:?}");
        }
    }

    /// A program that has ended but that nobody has collected yet is still listed by the system. It is gone all the same.
    #[test]
    fn a_program_that_ended_is_gone_while_the_system_still_lists_it() {
        let mut asked = paddock_proc::command(std::env::current_exe().unwrap());
        // It lists its tests and ends by itself.
        asked.arg("--list").stdout(std::process::Stdio::null());
        let mut child = asked.spawn().unwrap();
        // Its pid can't be handed on before it is collected.
        let id = paddock_proc::ProcessId::of(child.id()).expect("nobody has collected it");
        paddock_testkit::wait::wait_until("the end of a program that lists its tests", || id.has_ended());
        let seen = os_probe(child.id());
        child.wait().unwrap();
        assert_eq!(seen, Look::Gone);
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
        paddock_testkit::only_on_ci!("cleans up folders");
        let d = temp("instances");
        let procs = [(10, 1_000), (20, 2_000)];
        let probe = table(&procs);
        // The main instance (10) has a session and is running.
        let main = Lifecycle::begin_with(Some(d.clone()), false, InstanceScope::Main, 10, &probe);
        main.save_session(MAIN, &project("main work"), Holds::Work).unwrap();

        // A --new-instance / safe-mode process (20).
        let second = Lifecycle::begin_with(Some(d.clone()), true, InstanceScope::Separate, 20, &probe);
        let own = d.join(INSTANCES_DIR).join("20");
        assert_eq!(second.dir.as_deref(), Some(own.as_path()));
        assert!(!second.previous_crash, "the main instance's marker is not this one's");
        assert_eq!(MarkerFile::read(&own.join(MARKER)), marker(20, Some(2_000)));
        second.save_session(MAIN, &project("second work"), Holds::Work).unwrap();
        assert_eq!(name_of(&own.join(SESSIONS_DIR).join("1").join(SESSION_FILE)), "second work");
        // The main instance's sessions and marker are untouched.
        assert_eq!(name_of(&d.join(SESSIONS_DIR).join("1").join(SESSION_FILE)), "main work");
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
        paddock_testkit::only_on_ci!("cleans up folders");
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
        std::fs::create_dir_all(instances.join("99").join(SESSIONS_DIR).join("1")).unwrap();
        project("stale")
            .save(&instances.join("99").join(SESSIONS_DIR).join("1").join(SESSION_FILE))
            .unwrap();
        let life = Lifecycle::begin_with(Some(d.clone()), false, InstanceScope::Separate, 99, &probe);
        assert!(!instances.join("40").exists());
        assert!(!life.previous_crash && life.open_last().is_empty());
        assert_eq!(prune_instances(&temp("prune-none"), 1, &probe), 0, "no folder");
        std::fs::remove_dir_all(d).unwrap();
    }

    #[test]
    fn a_disabled_plugin_is_listed_as_such_and_safe_mode_installs_none() {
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
        let registry = install(two(), false, &["net.decryptology.web".into()]).unwrap();
        let web = registry.plugins().into_iter().find(|p| p.id == "net.decryptology.web").unwrap();
        assert_eq!(web.status, debrief_core::plugin::PluginStatus::Disabled);
        assert!(install(two(), true, &[]).unwrap().plugins().is_empty(), "safe mode installs none");
        let all = install(two(), false, &[]).unwrap().plugins();
        assert_eq!(all.len(), 2);
        assert!(all
            .iter()
            .all(|p| p.status == debrief_core::plugin::PluginStatus::Active && p.inactive_reason.is_none()));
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

    /// The sources that the saved sessions name, whoever has them. One that is damaged is named, never left out.
    #[test]
    fn session_sources_come_from_every_saved_session_and_a_damaged_one_is_named() {
        let d = temp("session-sources");
        // Whole paths on every system: one without a drive gets the session folder's on Windows.
        let [old, more, new] = ["a/old.log", "b/more.log", "b/new.log"].map(|name| d.join("bundles").join(name));
        {
            let store = SessionStore::new(d.clone());
            store.save_new(&project_naming(&[old.to_str().unwrap()])).unwrap();
            std::fs::write(d.join(MARKER), r#"{"version":1,"pid":4000000000,"startedAt":1}"#).unwrap();
        }
        let life = Lifecycle::begin_in(Some(d.clone()), false, InstanceScope::Main);
        let work = project_naming(&[new.to_str().unwrap(), more.to_str().unwrap()]);
        life.save_session(MAIN, &work, Holds::Work).unwrap();
        let got = life.session_sources(&|_| false).unwrap();
        assert_eq!(*got, [old, more, new]);
        let corrupt = d.join(SESSIONS_DIR).join("77");
        std::fs::create_dir_all(&corrupt).unwrap();
        std::fs::write(corrupt.join(SESSION_FILE), "{ \"private words\" }").unwrap();
        let Some(Kept::NotKnown(store_stays)) = stays(&life, &d.join("stores").join("any")) else {
            panic!("which store a damaged session needs is not known");
        };
        for said in [life.session_sources(&|_| false).unwrap_err().to_string(), store_stays] {
            assert!(said.contains("77") && said.contains("Saved work"), "{said}");
            assert!(!said.contains("private words") && !said.contains(&*d.to_string_lossy()), "{said}");
        }
        assert_eq!(
            Lifecycle::begin_in(None, false, InstanceScope::Main).session_sources(&|_| false),
            Ok(Vec::new().into())
        );
    }

    /// All instances share the stores and bundles, and a separate one sees only its own sessions. Without a data folder nothing is shared.
    #[test]
    fn a_separate_instance_does_not_know_what_the_sessions_need() {
        let d = temp("session-separate");
        let second = Lifecycle::begin_in(Some(d.clone()), true, InstanceScope::Separate);
        let store = d.join("stores").join("any");
        assert_eq!(
            stays(&second, &store),
            Some(Kept::NotKnown(SessionUnread::OtherInstance.to_string()))
        );
        assert_eq!(second.session_sources(&|_| false), Err(SessionUnread::OtherInstance));
        let alone = Lifecycle::begin_in(None, true, InstanceScope::Separate);
        assert_eq!(stays(&alone, &store), None);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// The folder of a session is there, and whether the session is in it nobody can say.
    #[cfg(unix)]
    #[test]
    fn a_session_whose_folder_cannot_be_entered_is_named() {
        let d = temp("session-shut");
        let store = SessionStore::new(d.clone());
        let (number, saved) = store.save_new(&project("shut")).unwrap();
        assert_eq!(store.saved().unwrap().len(), 1);
        {
            let _rights = paddock_testkit::shut_folder(saved.parent().unwrap(), 0o000);
            if saved.metadata().is_ok() {
                paddock_testkit::not_measured!("this user (root) reads what nobody may read");
            }
            let unread = store.saved().unwrap_err().to_string();
            assert!(unread.contains(&format!("{number}")), "{unread}");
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
        let (number, _) = store.save_new(&naming(&link)).unwrap();
        // One that is gone is no store that could be removed.
        store.save_new(&naming(&d.join("gone"))).unwrap();
        let life = Lifecycle::begin(Some(d.clone()), false);
        let Some(Kept::NotKnown(unread)) = stays(&life, &d.join("stores").join("any")) else {
            panic!("where the store of the first one is is not known");
        };
        assert!(
            unread.contains(&format!("{number}")) && unread.contains("where its store is"),
            "{unread}"
        );
        assert!(
            unread.contains("clear it in Settings, Storage, under “Saved work”"),
            "the way out: {unread}"
        );
        std::fs::remove_file(&link).unwrap();
        assert_eq!(stays(&life, &d.join("stores").join("any")), None);
        std::fs::remove_dir_all(d).unwrap();
    }

    fn name_of(path: &Path) -> String {
        ProjectFile::load(path).unwrap().name
    }

    #[test]
    fn session_commands_per_window() {
        use crate::test_support::{block, main_window, samples, test_app, window};
        let d = temp("session-cmds");
        // A run with four windows that crashed; the third one's work was not opened completely.
        {
            let store = SessionStore::new(d.clone());
            let [_, _, third, _] = ["main", "second", "third", "fourth"].map(|name| store.save_new(&project(name)).unwrap().1);
            std::fs::write(third.with_file_name(sessions::OPENING), "").unwrap();
            // A process that no longer exists.
            std::fs::write(d.join(MARKER), r#"{"version":1,"pid":4000000000,"startedAt":1}"#).unwrap();
        }
        let life = Lifecycle::begin(Some(d.clone()), false);
        let app = crate::test_support::test_app_with(None, |parts| parts.lifecycle = life.into());
        let h = app.handle().clone();
        window(&app, MAIN);
        let life = || app.state::<Lifecycle>();
        let status = app_status(life()).now().unwrap();
        assert!(status.previous_crash && status.sessions_problem.is_none());
        let not_opened = serde_json::to_value(&status).unwrap()["notOpened"].clone();
        assert_eq!(
            not_opened,
            serde_json::json!([{ "number": 3, "why": "It was not opened completely." }])
        );
        // The About window shows this: the Cargo version of the build, release-shaped (major.minor.patch), never a placeholder.
        let parts: Vec<&str> = status.version.split(['.', '-']).collect();
        assert!(
            parts.len() >= 3 && parts[..3].iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())),
            "{}",
            status.version
        );
        assert_eq!(status.version, env!("CARGO_PKG_VERSION"));

        // The main window gets the first, and each other one a window of its own.
        assert_eq!(open_last(&h, crate::desk::Opening::Shown), 3);
        for (label, name) in [(MAIN, "main"), ("w-2", "second"), ("w-3", "fourth")] {
            let queued = crate::windows::CurrentWindow::of(&h, label).unwrap().take_pending();
            assert_eq!(queued.iter().map(|file| name_of(Path::new(file))).collect::<Vec<_>>(), [name]);
        }

        // Autosave of this run, per window.
        crate::paths::allow_under(&h, MAIN, &samples());
        let csv = samples().join("csv").to_string_lossy().into_owned();
        crate::test_support::finished(
            &app,
            block(crate::workspace_commands::open_paths(h.clone(), main_window(&app), vec![csv])),
        )
        .unwrap()
        .json();
        let saved = |number: &str| d.join(SESSIONS_DIR).join(number).join(SESSION_FILE);
        save_session(
            &h,
            main_window(&app),
            serde_json::json!({ "k": 1 }),
            Some(vec![serde_json::json!({"id": "r"}), Value::Null]),
        )
        .now()
        .unwrap();
        let work = ProjectFile::load(&saved("5")).unwrap();
        assert_eq!((work.sources.len(), work.ui["k"].as_i64()), (1, Some(1)));
        assert_eq!(work.reports.len(), 1, "an unreadable report is left out of the autosave");
        // An empty window has nothing to open again. One with nothing but a report holds work.
        let w2 = crate::windows::CurrentWindow::of(&h, "w-2").unwrap();
        save_session(&h, w2.clone(), Value::Null, None).now().unwrap();
        assert!(!saved("6").try_exists().unwrap());
        save_session(&h, w2, Value::Null, Some(vec![serde_json::json!({"id": "r"})]))
            .now()
            .unwrap();
        assert!(saved("6").try_exists().unwrap());

        // Without a data folder sessions are off.
        let app2 = test_app(None);
        let saved = save_session(app2.handle(), main_window(&app2), Value::Null, None);
        assert!(!saved.now().unwrap(), "and it says so");
        assert_eq!(open_last(app2.handle(), crate::desk::Opening::Shown), 0);
        std::fs::remove_dir_all(d).unwrap();
    }

    /// The files of the command line, or work, are in the main window: what was open last opens beside them.
    #[test]
    fn what_was_open_last_takes_no_place_from_other_files() {
        let d = temp("sessions-beside-files");
        SessionStore::new(d.clone()).save_new(&project("the work")).unwrap();
        let life = Lifecycle::begin(Some(d.clone()), false);
        let app = crate::test_support::test_app_with(None, |parts| parts.lifecycle = life.into());
        crate::test_support::window(&app, MAIN);
        let windows = app.state::<Windows>();
        windows.get(MAIN).unwrap().queue(["a.log".to_string()]);
        assert_eq!(open_last(app.handle(), crate::desk::Opening::Hidden), 1);
        assert_eq!(windows.get(MAIN).unwrap().take_pending(), ["a.log"]);
        assert_eq!(windows.get("w-2").unwrap().take_pending().len(), 1);
        assert!(!app.desk().look("w-2").unwrap().visible, "Debrief started hidden");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// The system refuses the window: the work is listed.
    #[test]
    fn work_that_gets_no_window_is_listed() {
        let d = temp("sessions-no-window");
        let store = SessionStore::new(d.clone());
        let numbers = ["one", "two"].map(|name| store.save_new(&project(name)).unwrap().0);
        let life = Lifecycle::begin(Some(d.clone()), false);
        let app = crate::test_support::test_app_with(None, |parts| parts.lifecycle = life.into());
        crate::test_support::window(&app, MAIN);
        app.screen().stops_taking_orders();
        assert_eq!(open_last(app.handle(), crate::desk::Opening::Hidden), 1, "the main window is there");
        let listed = app.state::<Lifecycle>().listed().unwrap();
        assert_eq!(listed, [(numbers[1], NotOpened::NotCompletely)]);
        std::fs::remove_dir_all(d).unwrap();
    }
}
