//! What a process can prove it started (ADR 0103, rule 53): the facts a test kit's reaper needs to end only the processes
//! of its own test, and nothing another agent, a user or the OS runs.
//!
//! - [`look`]: one read of the process table with, per process, its identity, parent, process group, whether it belongs to
//!   this user, whether it is a zombie, whether its environment carries a given `NAME=value` and whether its command line
//!   names a given text. A process of another user is never "carrying" anything: its environment cannot be read.
//! - [`own_group`]: makes a `Command` lead a process group of its own (Unix), so the group is one the caller created.
//! - [`become_child_subreaper`] (Linux): orphans of this process's descendants are re-parented to it instead of to init,
//!   so they stay in its tree.
//! - [`reap_zombie`] (Linux): collects an ended orphan that was re-parented to this process.
//! - [`Owned`], [`Unit`], [`members`] (ADR 0112): the owner trait and the pure rule over [`look`]'s rows that says which processes
//!   belong to one unit of work (see `owner.rs`).
//! - [`KillOnClose`] (Windows): a kill-on-close job that a child, and everything it starts, joins.
//!
//! Nothing here signals a process except [`KillOnClose::terminate`], which acts through a job handle the caller owns.

use crate::identity::{ProcessId, StartTime};
pub use crate::owner::{Found, Member, Owned, Unit, Waited, Why, members};
use std::process::Command;
use sysinfo::{Pid, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System, UpdateKind};

/// One process as [`look`] saw it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    /// Its identity (pid and start time).
    pub id: ProcessId,
    /// Its parent's pid, when known.
    pub parent: Option<u32>,
    /// Its process group (Unix), when known.
    pub group: Option<u32>,
    /// Whether it runs as this process's effective user (always false on Windows, where the reaper relies on its job).
    pub same_user: bool,
    /// Whether it has ended and only waits to be collected.
    pub zombie: bool,
    /// Whether its environment carries the `NAME=value` that [`look`] was given (only readable for this user's processes).
    pub carries: bool,
    /// Whether its command line names one of the texts that [`look`] was given.
    pub names: bool,
}

/// Reads the process table once. `carry` is the `(NAME, value)` an environment must hold for [`Seen::carries`]; `names` the
/// texts one of which a command line must contain for [`Seen::names`]. A process whose start time cannot be read is left out (nothing
/// could act on it by identity). Empty when the table cannot be read.
///
/// The identities are read first, the facts after (as `processes_mentioning` does, ADR 0033): a pid handed on between the two
/// keeps the identity of the process that had it first, so acting on the row finds the new holder and leaves it alone. A row whose
/// identity no longer holds after its group was read is left out.
///
/// An empty answer means that the table could not be read (the log says why), never that nothing runs: this process is in every list that was
/// read.
#[expect(
    clippy::disallowed_methods,
    reason = "the reaper compares Seen::parent only with init (1) and its own live pid, for processes that started after it: no earlier holder of that pid can be their parent"
)]
pub fn look(carry: Option<(&str, &str)>, names: &[&str]) -> Vec<Seen> {
    let identities = crate::usage::snapshot();
    crate::usage::note_table_read();
    let Some(mut sys) = crate::usage::new_system_with(System::new) else {
        return Vec::new();
    };
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::Always)
            .with_environ(UpdateKind::Always)
            .with_user(UpdateKind::Always),
    );
    let wanted = carry.map(|(k, v)| format!("{k}={v}"));
    sys.processes()
        .iter()
        .filter(|(_, p)| p.thread_kind().is_none())
        .filter_map(|(pid, p)| {
            let pid = pid.as_u32();
            let id = crate::usage::identity(&identities, pid)?;
            let same_user = same_user(p.user_id());
            let group = group_of(pid);
            // The group (and the facts above) belong to the process the identity names only if it still holds the pid.
            if ProcessId::of(pid) != Some(id) {
                return None;
            }
            Some(Seen {
                id,
                parent: p.parent().map(Pid::as_u32),
                group,
                same_user,
                zombie: matches!(p.status(), ProcessStatus::Zombie | ProcessStatus::Dead)
                    && crate::sys::is_ended(pid) == Some(true),
                carries: same_user
                    && wanted
                        .as_ref()
                        .is_some_and(|w| p.environ().iter().any(|e| e.to_string_lossy() == *w)),
                names: names
                    .iter()
                    .any(|n| p.cmd().iter().any(|a| a.to_string_lossy().contains(n))),
            })
        })
        .collect()
}

/// The start time of a process starting now, for "started after" comparisons with [`ProcessId::started`]. A clock that stands before 1970
/// gives the latest time there is: then nobody started after it, and nobody is ended as one of ours by that comparison.
pub fn now() -> StartTime {
    start_at(std::time::SystemTime::now())
}

fn start_at(wall: std::time::SystemTime) -> StartTime {
    let micros = wall
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(u64::MAX, |d| {
            u64::try_from(d.as_micros()).unwrap_or(u64::MAX)
        });
    StartTime::from_micros(micros)
}

#[cfg(test)]
#[test]
fn a_clock_before_1970_makes_nobody_younger_than_the_unit() {
    let second = std::time::Duration::from_secs(1);
    let of = |wall| start_at(wall).as_micros();
    assert_eq!(of(std::time::UNIX_EPOCH + second), 1_000_000);
    assert_eq!(of(std::time::UNIX_EPOCH - second), u64::MAX);
}

#[cfg(unix)]
fn same_user(uid: Option<&sysinfo::Uid>) -> bool {
    uid.is_some_and(|u| **u == crate::effective_uid())
}

#[cfg(not(unix))]
fn same_user(_: Option<&sysinfo::Uid>) -> bool {
    false
}

/// The process group of `pid` (Unix), when it can be read.
#[cfg(unix)]
pub fn group_of(pid: u32) -> Option<u32> {
    let pid = libc::pid_t::try_from(pid).ok()?;
    // SAFETY: getpgid takes a plain value and reads nothing of ours.
    let g = unsafe { libc::getpgid(pid) };
    u32::try_from(g).ok().filter(|g| *g > 0)
}

/// Windows has no process groups.
#[cfg(not(unix))]
pub fn group_of(_: u32) -> Option<u32> {
    None
}

/// Whether this process leads its own process group (Unix): true under nextest, which starts every test in a group of its own
/// and ends that group on a timeout. A test helper then never makes a new group (ADR 0103): its children stay in the group the
/// runner ends. Always false on Windows (no groups; a kill-on-close job covers it).
pub fn leads_own_group() -> bool {
    let me = std::process::id();
    group_of(me) == Some(me)
}

/// Makes `cmd` lead a process group of its own when it starts (Unix; nothing on Windows), so the group is one the caller made.
pub fn own_group(cmd: &mut Command) {
    crate::sys::own_group(cmd);
}

/// Linux: marks this process as a child subreaper (`PR_SET_CHILD_SUBREAPER`), so an orphan among its descendants is re-parented
/// to it and stays in its tree. Returns whether the flag is set. Other systems have no such flag: `false`.
#[cfg(target_os = "linux")]
pub fn become_child_subreaper() -> bool {
    // SAFETY: prctl with these plain arguments only sets a flag on this process.
    unsafe { libc::prctl(libc::PR_SET_CHILD_SUBREAPER, 1, 0, 0, 0) == 0 }
}

/// Only Linux has a child-subreaper flag.
#[cfg(not(target_os = "linux"))]
pub fn become_child_subreaper() -> bool {
    false
}

/// Linux: collects `id` if it is an ended child of this process (an orphan re-parented to a subreaper), so it leaves the table.
/// Only for a process the caller knows was re-parented (it started below another process): a child the caller started itself
/// may still be held by a `std::process::Child`, whose `wait` would then lose its exit status. Does nothing elsewhere.
pub fn reap_zombie(id: ProcessId) {
    #[cfg(target_os = "linux")]
    if crate::sys::is_ended(id.pid()) == Some(true)
        && let Ok(pid) = libc::pid_t::try_from(id.pid())
    {
        let mut status = 0;
        // SAFETY: waitpid on one pid with WNOHANG; a pid that is not our child returns ECHILD and changes nothing.
        let _ = unsafe { libc::waitpid(pid, &raw mut status, libc::WNOHANG) };
    }
    #[cfg(not(target_os = "linux"))]
    let _: ProcessId = id;
}

/// Whether `id` has ended: gone, or a zombie that only waits to be collected.
pub fn has_ended(id: ProcessId) -> bool {
    id.has_ended() || waits_to_be_collected(id)
}

/// Whether `id` has ended and only waits to be collected (a zombie). It reads no process table.
pub(crate) fn waits_to_be_collected(id: ProcessId) -> bool {
    crate::sys::start_time(id.pid()) == Some(id.started())
        && crate::sys::is_ended(id.pid()) == Some(true)
}

/// Windows: a kill-on-close job. A child assigned to it, and every process it starts afterwards, ends when the job is
/// terminated or this value is dropped.
#[cfg(windows)]
pub struct KillOnClose(crate::job::Job);

#[cfg(windows)]
impl KillOnClose {
    /// Puts `child` into a new kill-on-close job.
    pub fn assign(child: &std::process::Child) -> std::io::Result<KillOnClose> {
        crate::job::Job::assign(child, None).map(KillOnClose)
    }

    /// A new, empty kill-on-close job: a [`crate::scope::Scope`]'s one job, which each of its children joins ([`KillOnClose::add`]).
    pub fn new() -> std::io::Result<KillOnClose> {
        crate::job::Job::create(None).map(KillOnClose)
    }

    /// Puts `child` into this job too; what it starts afterwards joins as well (nested jobs, Windows 8 and later).
    pub fn add(&self, child: &std::process::Child) -> std::io::Result<()> {
        self.0.add(child)
    }

    /// The job itself, for this crate's starts that join it.
    pub(crate) fn job(&self) -> &crate::job::Job {
        &self.0
    }

    /// Ends every process in the job now, through the job's handle.
    pub fn terminate(&self) {
        self.0.terminate();
    }
}
