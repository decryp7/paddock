//! The process table port and the liveness rule (rule 53, ADR 0033; rule NEW-owned-records, 3): a record is judged only by whether its
//! pid is **gone**. A pid that exists keeps the record, whatever its start time or the record's epoch say: the epoch is the wall
//! clock and a stepped clock (a VM resume, an NTP step) puts it before the start time the OS reports for the very process that wrote
//! the record, so comparing the two removed a live waiter's marker, ticket or drain marker. Never a formatted start text, never the
//! locale or the TZ.

use std::collections::HashMap;
use std::sync::Mutex;

/// What the OS says about a pid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    /// No such process (or a zombie that only waits to be reaped).
    Gone,
    /// A process holds the pid. `start_micros` is its OS start time (µs since the epoch) when readable; a process we may
    /// not inspect (EPERM, hidepid) is present with `None`.
    Present {
        /// OS start time in microseconds since the epoch.
        start_micros: Option<u64>,
    },
}

/// The process table.
pub trait Procs: Send + Sync {
    /// Who holds `pid` now.
    fn probe(&self, pid: u32) -> Presence;
}

/// Whether nothing runs under `pid`: the one question a sweep asks before it removes a record of that process. Only a confirmed
/// `Gone` says so; a live pid, an unreadable start time and EPERM all keep (a pid handed on to another process keeps the record
/// until that process ends, and the markers' age bound ends their say, `priority_max`). A reuse of the pid is not judged by a
/// start time against the record's epoch (see the module note).
pub fn is_gone(procs: &dyn Procs, pid: u32) -> bool {
    procs.probe(pid) == Presence::Gone
}

/// The evidence behind a liveness decision, for the log.
pub fn evidence(procs: &dyn Procs, pid: u32) -> String {
    let seen = match procs.probe(pid) {
        Presence::Gone => "no such process".to_string(),
        Presence::Present { start_micros: None } => "present, start time unreadable".to_string(),
        Presence::Present {
            start_micros: Some(s),
        } => format!("os start {s} us"),
    };
    format!("pid {pid}: {seen}")
}

/// The real process table.
#[derive(Debug, Default, Clone, Copy)]
pub struct OsProcs;

impl Procs for OsProcs {
    fn probe(&self, pid: u32) -> Presence {
        if pid == 0 || i32::try_from(pid).is_err() {
            return Presence::Gone;
        }
        let id = paddock_proc::ProcessId::of(pid);
        let start = id.map(|p| p.started().as_micros());
        if !crate::probe::exists(pid) {
            return Presence::Gone;
        }
        // A zombie shows a start time but is not running (a container whose PID 1 never reaps would hold the lock forever).
        // An unreadable process (pid 1 to a non-root macOS user) is unknown, not gone: `Presence::may_be_alive` counts unknown as alive.
        if id.is_some_and(|p| !p.presence().may_be_alive()) {
            return Presence::Gone;
        }
        Presence::Present {
            start_micros: start,
        }
    }
}

/// A process table made by hand, for tests.
#[derive(Debug, Default)]
pub struct FakeProcs(Mutex<HashMap<u32, Presence>>);

impl FakeProcs {
    /// An empty table: every pid is gone.
    pub fn new() -> FakeProcs {
        FakeProcs::default()
    }
    /// `pid` runs and started at `start_secs`.
    pub fn run(&self, pid: u32, start_secs: u64) {
        self.set(
            pid,
            Presence::Present {
                start_micros: Some(start_secs * 1_000_000),
            },
        );
    }
    /// `pid` exists but its start time cannot be read (EPERM).
    pub fn run_opaque(&self, pid: u32) {
        self.set(pid, Presence::Present { start_micros: None });
    }
    /// `pid` ended.
    pub fn end(&self, pid: u32) {
        if let Ok(mut m) = self.0.lock() {
            m.remove(&pid);
        }
    }
    fn set(&self, pid: u32, p: Presence) {
        if let Ok(mut m) = self.0.lock() {
            m.insert(pid, p);
        }
    }
}

impl Procs for FakeProcs {
    fn probe(&self, pid: u32) -> Presence {
        self.0
            .lock()
            .ok()
            .and_then(|m| m.get(&pid).copied())
            .unwrap_or(Presence::Gone)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// Pid 1 exists on every Unix and a non-root user may be refused a look at it (macOS lists it with no start time or
    /// status): "unknown" must read as present, or a lock held by it is broken as stale.
    #[test]
    fn pid_one_probes_as_present() {
        assert!(
            matches!(OsProcs.probe(1), Presence::Present { .. }),
            "{:?}",
            OsProcs.probe(1)
        );
    }
}
