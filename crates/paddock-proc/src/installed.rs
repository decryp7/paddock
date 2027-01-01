//! Stopping every session's copy of an installed app (ADR 0053 section 3): the installer, updater and uninstaller of a
//! per-machine app must replace files that programs in other users' sessions hold open. [`stop_all`] works over a port
//! ([`Machine`]) so the whole decision runs over a fake in unit tests.
//!
//! **By handle, with `SeDebugPrivilege`, is the way** (measured on Windows 11 in the S0 spike): Restart Manager lists other
//! sessions' processes but `RmShutdown(RmForceShutdown)` returns `ERROR_FAIL_NOACTION_REBOOT` and ends nothing, not even
//! the same session's processes, whenever another session holds a file; and `SeDebugPrivilege` is needed even to open
//! another user's process for `PROCESS_QUERY_LIMITED_INFORMATION`. So, from one look at the process table, for each
//! process whose image name is listed: the privilege is enabled, a handle is opened and the image path and start time
//! are read from it; a program that does not run from exactly the install folder (the helper's `Dyno Helper` folder
//! starts with `Dyno`) is left alone and logged; otherwise a second handle opened for termination must be the same process
//! (rule 53), it is terminated and waited for within [`Bounds::end_each`], and the privilege is dropped again at once.
//! Restart Manager is only the check afterwards: one listing over the full path of every listed program names anything
//! that still uses them, in any session. When it names one, the process table is read again, at most [`ROUNDS`] times together: a window
//! that loses its agent may start a new one before it is ended itself.
//!
//! The report names every process acted on (image, identity, session, outcome) so the installer's `setup.log` can show the
//! whole flow (ER-27). The caller is never ended: its identity is excluded and its own image is left out of the registration.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::ProcessId;

#[cfg(windows)]
mod native;
#[cfg(windows)]
pub use native::{HeldProcess, WindowsMachine, stop_all_here, stop_all_with};

/// The exit code of `paddock-setup stop-all` when something listed still runs from the folder.
pub const EXIT_STILL_RUNNING: i32 = 11;

/// How often the process table is read at most.
const ROUNDS: usize = 3;

/// The longest wait for the end of a program that is just ending. Between "it is ending" and "it has ended" Windows names no program for it
/// and refuses to end it, so that alone says nothing about whether it runs on.
const ENDING: Duration = Duration::from_secs(1);

/// How long each step may take. These are an installer's bounds, not a UI's (ER-19 is about the app's own jobs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bounds {
    /// How long a program in the caller's own session gets to close by itself after it was asked to (a graceful stop).
    pub graceful: Duration,
    /// Waiting for one terminated process to exit.
    pub end_each: Duration,
    /// All the fallback's waits together.
    pub end_total: Duration,
}

impl Default for Bounds {
    fn default() -> Bounds {
        Bounds {
            graceful: Duration::from_secs(3),
            end_each: Duration::from_secs(5),
            end_total: Duration::from_secs(20),
        }
    }
}

/// What to stop.
#[derive(Debug, Clone, Copy)]
pub struct Request<'a> {
    /// The install folder (canonical).
    pub dir: &'a Path,
    /// File names of the programs in `dir` (case does not matter).
    pub images: &'a [String],
    /// The calling process, which is never ended.
    pub own: ProcessId,
    /// The calling process's own program file, left out of the Restart Manager registration.
    pub own_image: Option<&'a Path>,
    /// The session of the calling process: only programs in it can be asked to close (window messages do not cross
    /// sessions); the others are ended by handle.
    pub own_session: Option<u32>,
    /// Pids of the processes that started this one (the elevated `paddock-setup apply-update` that launched the installer
    /// is in the install folder and in the list, and its caller waits for its exit code): never ended.
    pub spare: &'a [u32],
}

/// Why a step failed. Every variant carries the Windows error code so the log names the cause.
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum StopError {
    /// A Restart Manager call failed.
    #[error("Restart Manager {call} failed with error {code}")]
    RestartManager {
        /// The API call.
        call: &'static str,
        /// Its Windows error code.
        code: u32,
    },
    /// The process table could not be read.
    #[error("the process table could not be read (error {0})")]
    Table(u32),
    /// `SeDebugPrivilege` could not be enabled.
    #[error("SeDebugPrivilege could not be enabled (error {0}); the policy may have removed it")]
    Privilege(u32),
    /// `TerminateProcess` failed.
    #[error("TerminateProcess failed (error {0})")]
    Terminate(u32),
}

/// Why a process could not be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenFailure {
    /// There is no such process any more.
    Gone,
    /// The system refused, with this error code.
    Denied(u32),
}

/// One process Restart Manager lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RmProcess {
    /// Its identity (`RM_UNIQUE_PROCESS`: pid plus start time).
    pub id: ProcessId,
    /// Its session, when known.
    pub session: Option<u32>,
    /// The application name Restart Manager gives (a window title or a service name).
    pub name: String,
    /// The file name of the process's program, read from a handle, when it could be read. Restart Manager also lists
    /// system components that merely map the files (the x86 emulation cache on Arm); only a listed program counts.
    pub image: Option<String>,
}

/// One process of the process table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Candidate {
    /// Its pid (the table has no start time; the handle gives it).
    pub pid: u32,
    /// Its image file name.
    pub image: String,
}

/// A process held open by handle.
pub trait Held {
    /// The identity read from the handle itself.
    fn id(&self) -> ProcessId;
    /// The full image path read from the handle, when it could be read.
    fn image(&self) -> Option<&Path>;
    /// The session, when known.
    fn session(&self) -> Option<u32>;
}

/// What `stop_all` needs from the machine: a port, so the decisions are tested over a fake.
pub trait Machine {
    /// A process held open by handle.
    type Held: Held;
    /// Names every process in any session that uses one of `files` (a new Restart Manager session): the check.
    fn rm_list(&mut self, files: &[PathBuf]) -> Result<Vec<RmProcess>, StopError>;
    /// One look at the process table.
    fn processes(&mut self) -> Result<Vec<Candidate>, StopError>;
    /// Enables `SeDebugPrivilege` in this process's token.
    fn enable_privilege(&mut self) -> Result<(), StopError>;
    /// Disables it again.
    fn drop_privilege(&mut self);
    /// Opens `pid` to read its image and start time (`for_end` false) or to end it (`for_end` true).
    fn open(&mut self, pid: u32, for_end: bool) -> Result<Self::Held, OpenFailure>;
    /// Asks the held process to close by itself (`WM_CLOSE` to its windows); true when something was asked, so the caller
    /// waits only for a program that has a window. The default asks nothing.
    fn request_close(&mut self, _held: &Self::Held) -> bool {
        false
    }
    /// Terminates the held process.
    fn terminate(&mut self, held: &Self::Held) -> Result<(), StopError>;
    /// Waits on the held process's handle for it to exit, at most `bound`: whether it did, and how long the wait took.
    fn wait_exit(&mut self, held: &Self::Held, bound: Duration) -> (bool, Duration);
}

/// What came of one process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// It is gone.
    Ended,
    /// It was left alone, for this reason.
    Skipped(String),
    /// It was not ended, for this reason; it may still run.
    Failed(String),
}

/// One process acted on, for the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    /// Its image file name.
    pub image: String,
    /// Its identity, when known.
    pub id: Option<ProcessId>,
    /// Its session, when known.
    pub session: Option<u32>,
    /// The outcome.
    pub outcome: Outcome,
    /// It closed by itself when asked, before any forced end.
    pub graceful: bool,
}

/// What `stop_all` found and did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StopReport {
    /// Every process acted on or deliberately left alone, in order.
    pub actions: Vec<Action>,
    /// Image names of listed programs that still run from the folder.
    pub still_running: Vec<String>,
    /// Why the process table could not be read, when it could not: nothing was ended then.
    pub table_error: Option<StopError>,
    /// Why the final Restart Manager check failed, when it did (the handle results then stand alone).
    pub restart_manager_error: Option<StopError>,
    /// Why `SeDebugPrivilege` could not be enabled, when it could not.
    pub privilege_error: Option<StopError>,
}

impl StopReport {
    /// Whether anything answered that could name a running program: the process table or the final Restart Manager check. When
    /// neither did, an empty [`StopReport::still_running`] says nothing.
    pub fn looked(&self) -> bool {
        self.table_error.is_none() || self.restart_manager_error.is_none()
    }

    /// 0 when nothing listed runs from the folder, [`EXIT_STILL_RUNNING`] when something does or when nobody could look.
    pub fn exit_code(&self) -> i32 {
        if self.still_running.is_empty() && self.looked() {
            0
        } else {
            EXIT_STILL_RUNNING
        }
    }
}

fn parts(path: &Path) -> Vec<String> {
    let s = path.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    s.split(['\\', '/'])
        .filter(|p| !p.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Whether `file` is directly inside `dir`, compared by path components and without case, never by string prefix:
/// `C:\Program Files\Dyno Helper\x.exe` is not inside `C:\Program Files\Dyno`.
pub fn is_directly_in(file: &Path, dir: &Path) -> bool {
    let (f, d) = (parts(file), parts(dir));
    !d.is_empty() && f.len() == d.len() + 1 && f[..d.len()] == d[..]
}

/// `dir\image` with a backslash, whatever the host: Restart Manager takes ordinary paths, so a verbatim prefix
/// (`\\?\`, as a canonical path carries) is dropped.
fn join_win(dir: &Path, image: &str) -> PathBuf {
    let d = dir.to_string_lossy();
    let d = d.strip_prefix(r"\\?\").unwrap_or(&d);
    PathBuf::from(format!("{}\\{image}", d.trim_end_matches(['\\', '/'])))
}

fn note(report: &mut StopReport, action: Action) {
    let who = format!(
        "{} {}session {}",
        action.image,
        action.id.map(|i| format!("{i}, ")).unwrap_or_default(),
        action
            .session
            .map_or_else(|| "?".to_owned(), |s| s.to_string())
    );
    match &action.outcome {
        Outcome::Ended => log::info!("stop-all: ended {who}"),
        Outcome::Skipped(why) => log::info!("stop-all: left {who} alone: {why}"),
        Outcome::Failed(why) => log::warn!("stop-all: could not end {who}: {why}"),
    }
    report.actions.push(action);
}

fn remember(report: &mut StopReport, image: &str) {
    if !report
        .still_running
        .iter()
        .any(|i| i.eq_ignore_ascii_case(image))
    {
        report.still_running.push(image.to_owned());
    }
}

/// Stops every listed program that runs from `req.dir`, in any session. See the module docs.
pub fn stop_all<M: Machine>(machine: &mut M, req: &Request<'_>, bounds: &Bounds) -> StopReport {
    let started = Instant::now();
    let mut report = StopReport::default();
    let wanted: Vec<String> = req.images.iter().map(|i| i.to_lowercase()).collect();
    let own_image = req.own_image.map(parts);
    let files: Vec<PathBuf> = req
        .images
        .iter()
        .map(|i| join_win(req.dir, i))
        .filter(|f| own_image.as_ref().is_none_or(|o| *o != parts(f)))
        .collect();
    log::info!(
        "stop-all: {} listed programs; ending them by handle",
        files.len()
    );

    let mut spent = Duration::ZERO;
    let mut left: Vec<RmProcess> = Vec::new();
    for round in 1..=ROUNDS {
        let found = end_listed(machine, req, bounds, &wanted, &mut report, &mut spent);
        // Nothing new since the last check, so its answer stands.
        if round > 1 && found == 0 {
            break;
        }
        left = still_used(machine, req, &files, &wanted, &mut report);
        if left.is_empty() || report.privilege_error.is_some() || spent >= bounds.end_total {
            break;
        }
    }
    still_there(machine, bounds, left, &mut report, &mut spent);
    log::info!(
        "stop-all: done in {:?}: {} acted on, {} still running",
        started.elapsed(),
        report.actions.len(),
        report.still_running.len()
    );
    report
}

/// Ends each listed program that the process table names now. One that was opened before and left alone, or that did
/// not end, isn't tried again. Gives how many there were.
fn end_listed<M: Machine>(
    machine: &mut M,
    req: &Request<'_>,
    bounds: &Bounds,
    wanted: &[String],
    report: &mut StopReport,
    spent: &mut Duration,
) -> usize {
    let done: Vec<u32> = report
        .actions
        .iter()
        .filter(|a| a.outcome != Outcome::Ended)
        .filter_map(|a| Some(a.id?.pid()))
        .collect();
    let table = machine.processes();
    let candidates: Vec<Candidate> = match table {
        Ok(t) => t
            .into_iter()
            .filter(|c| {
                c.pid != req.own.pid()
                    && !req.spare.contains(&c.pid)
                    && !done.contains(&c.pid)
                    && wanted.contains(&c.image.to_lowercase())
            })
            .collect(),
        Err(e) => {
            // Nothing can be ended without the table; the check below names what runs.
            log::warn!("stop-all: {e}");
            report.table_error = Some(e);
            Vec::new()
        }
    };
    let found = candidates.len();
    for c in candidates {
        // Without the privilege this user's own programs can still be looked at and ended. Each that can't is named with its reason.
        let privileged = privilege(machine, report);
        let action = end_by_handle(machine, req, bounds, &c, spent, privileged);
        if privileged {
            machine.drop_privilege();
        }
        if matches!(action.outcome, Outcome::Failed(_)) {
            remember(report, &c.image);
        }
        note(report, action);
    }
    found
}

/// Enables the privilege, and says whether it is. It is asked for only until it fails once.
fn privilege<M: Machine>(machine: &mut M, report: &mut StopReport) -> bool {
    if report.privilege_error.is_some() {
        return false;
    }
    match machine.enable_privilege() {
        Ok(()) => true,
        Err(e) => {
            log::warn!("stop-all: it goes on without the privilege: {e}");
            report.privilege_error = Some(e);
            false
        }
    }
}

/// Whether `held` has ended. One that is just ending gets [`ENDING`] at most, and the wait is over as soon as it has.
fn has_ended<M: Machine>(
    machine: &mut M,
    held: &M::Held,
    bounds: &Bounds,
    spent: &mut Duration,
) -> bool {
    let bound = ENDING.min(bounds.end_total.saturating_sub(*spent));
    let (ended, took) = machine.wait_exit(held, bound);
    *spent += took;
    ended
}

/// Restart Manager's answer is from a moment ago, so each program that it named is looked at once more. What is still there, or can't be
/// looked at, still runs.
fn still_there<M: Machine>(
    machine: &mut M,
    bounds: &Bounds,
    left: Vec<RmProcess>,
    report: &mut StopReport,
    spent: &mut Duration,
) {
    for p in left {
        let privileged = privilege(machine, report);
        let gone = match machine.open(p.id.pid(), false) {
            Err(OpenFailure::Gone) => true,
            Err(OpenFailure::Denied(_)) => false,
            // Its number may belong to another program by now.
            Ok(held) => held.id() != p.id || has_ended(machine, &held, bounds, spent),
        };
        if privileged {
            machine.drop_privilege();
        }
        if gone {
            log::info!("stop-all: {} ({}) has ended meanwhile", p.name, p.id);
            continue;
        }
        let image = p.image.unwrap_or(p.name);
        remember(report, &image);
        // One that could not be ended has its reason already.
        let told = |a: &Action| a.id == Some(p.id) && matches!(a.outcome, Outcome::Failed(_));
        if !report.actions.iter().any(told) {
            let why = "Restart Manager says that it uses the install folder";
            note(
                report,
                Action {
                    image,
                    id: Some(p.id),
                    session: p.session,
                    outcome: Outcome::Failed(why.into()),
                    graceful: false,
                },
            );
        }
    }
}

/// The check: Restart Manager names whatever still uses the files, in any session. Gives the listed programs among them.
fn still_used<M: Machine>(
    machine: &mut M,
    req: &Request<'_>,
    files: &[PathBuf],
    wanted: &[String],
    report: &mut StopReport,
) -> Vec<RmProcess> {
    let mut left = Vec::new();
    // Reading another user's process needs the privilege, so it is enabled around the listing too.
    let privileged = privilege(machine, report);
    let listed = machine.rm_list(files);
    if privileged {
        machine.drop_privilege();
    }
    match listed {
        Ok(rest) => {
            for p in rest
                .into_iter()
                .filter(|p| p.id != req.own && !req.spare.contains(&p.id.pid()))
            {
                let counts = p
                    .image
                    .as_deref()
                    .is_none_or(|i| wanted.contains(&i.to_lowercase()));
                if counts {
                    log::warn!(
                        "stop-all: {} (session {:?}, {}) still uses the install folder",
                        p.name,
                        p.session,
                        p.id
                    );
                    left.push(p);
                } else {
                    log::info!(
                        "stop-all: {} ({}) maps the files but is not a listed program; ignored",
                        p.name,
                        p.id
                    );
                }
            }
        }
        Err(e) => {
            log::warn!("stop-all: the final Restart Manager check failed: {e}");
            report.restart_manager_error = Some(e);
        }
    }
    left
}

fn end_by_handle<M: Machine>(
    machine: &mut M,
    req: &Request<'_>,
    bounds: &Bounds,
    c: &Candidate,
    spent: &mut Duration,
    privileged: bool,
) -> Action {
    let mut action = Action {
        image: c.image.clone(),
        id: None,
        session: None,
        outcome: Outcome::Ended,
        graceful: false,
    };
    let held = match machine.open(c.pid, false) {
        Ok(h) => h,
        Err(OpenFailure::Gone) => {
            action.outcome = Outcome::Skipped("it exited before it was opened".into());
            return action;
        }
        Err(OpenFailure::Denied(code)) => {
            action.outcome = Outcome::Failed(format!("it could not be opened (error {code})"));
            return action;
        }
    };
    action.id = Some(held.id());
    action.session = held.session();
    match held.image() {
        // Windows names no program for one that has ended.
        None if has_ended(machine, &held, bounds, spent) => return action,
        None => {
            action.outcome = Outcome::Failed("its image path could not be read".into());
            return action;
        }
        Some(image) if !is_directly_in(image, req.dir) => {
            action.outcome = Outcome::Skipped("it runs from outside the install folder".into());
            return action;
        }
        Some(_) => {}
    }
    // Graceful first, where it can work: a program in the caller's own session is asked to close (window messages do not
    // cross sessions) and given a moment; what is left, and every other session's programs, are ended by handle.
    if req.own_session.is_some()
        && held.session() == req.own_session
        && machine.request_close(&held)
    {
        // Waiting needs no privilege (SYNCHRONIZE on a handle already held): drop it, and take it again for the forced end.
        if privileged {
            machine.drop_privilege();
        }
        let bound = bounds.graceful.min(bounds.end_total.saturating_sub(*spent));
        let (exited, took) = machine.wait_exit(&held, bound);
        *spent += took;
        if exited {
            action.graceful = true;
            return action;
        }
        if privileged && let Err(e) = machine.enable_privilege() {
            action.outcome = Outcome::Failed(format!("it ignored the request to close and {e}"));
            return action;
        }
    }
    let end = match machine.open(c.pid, true) {
        Ok(h) => h,
        Err(OpenFailure::Gone) => {
            action.outcome = Outcome::Skipped("it exited before it was opened to end".into());
            return action;
        }
        // One that is just ending may refuse it.
        Err(OpenFailure::Denied(_)) if has_ended(machine, &held, bounds, spent) => return action,
        Err(OpenFailure::Denied(code)) => {
            action.outcome =
                Outcome::Failed(format!("it could not be opened to end (error {code})"));
            return action;
        }
    };
    if end.id() != held.id() {
        action.outcome = Outcome::Skipped("its identity changed between the two opens".into());
        return action;
    }
    // Windows refuses to end one that has just ended (error 5).
    if let Err(e) = machine.terminate(&end)
        && !has_ended(machine, &end, bounds, spent)
    {
        action.outcome = Outcome::Failed(e.to_string());
        return action;
    }
    // A forced end always gets a second to show: the graceful waits may have used the whole total.
    let bound = bounds
        .end_each
        .min(bounds.end_total.saturating_sub(*spent))
        .max(Duration::from_secs(1));
    let (exited, took) = machine.wait_exit(&end, bound);
    *spent += took;
    if !exited {
        action.outcome = Outcome::Failed(format!("it did not exit within {bound:?} of the end"));
    }
    action
}

#[cfg(test)]
mod tests;
#[cfg(all(test, windows))]
mod windows_tests;
