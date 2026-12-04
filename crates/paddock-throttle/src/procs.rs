//! The process table port and the liveness rule (rule 53, ADR 0033; rule 105 (3)): a record is removed only when its writer is
//! **gone**: its pid is gone, or the pid now has another OS start than the one the record stored. The comparison is OS to OS: the
//! record's wall-clock epoch is never compared with a start (a stepped clock, a VM resume or an NTP step, puts the epoch before the
//! very start the OS reports for the writer, and that comparison removed a live waiter's marker, ticket or drain marker). Never a
//! formatted start text, never the locale or the TZ.

use crate::record::RecordedStart;
use paddock_proc::StartTime;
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

/// Whether the process that wrote a record is gone: nothing runs under `pid`, or its holder started at another time than the OS start the
/// record stored for its writer (`recorded`), so the pid was handed on. Both starts come from the process table, so a stepped wall clock
/// moves neither; the record's epoch is never read. A live pid whose start cannot be read, and a record that stored no start or the older
/// text form, keep (rule 53, rule 105 (3)). Starts are compared with `paddock_proc::StartTime::is_near`, the shared rule (the
/// clock's slack on Linux, where a start is derived from a boot time).
pub fn is_gone(procs: &dyn Procs, pid: u32, recorded: RecordedStart) -> bool {
    match (procs.probe(pid), recorded) {
        (Presence::Gone, _) => true,
        (
            Presence::Present {
                start_micros: Some(now),
            },
            RecordedStart::Os(then),
        ) => !StartTime::from_identity_bits(now).is_near(StartTime::from_identity_bits(then)),
        (Presence::Present { .. }, _) => false,
    }
}

/// The evidence behind a liveness decision, for the log.
pub fn evidence(procs: &dyn Procs, pid: u32, recorded: RecordedStart) -> String {
    let seen = match procs.probe(pid) {
        Presence::Gone => "no such process".to_string(),
        Presence::Present { start_micros: None } => "present, start time unreadable".to_string(),
        Presence::Present {
            start_micros: Some(s),
        } => format!("os start {s} us"),
    };
    format!("pid {pid}: {seen}; recorded start {recorded:?}")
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
        if !crate::probe::exists(pid) {
            return Presence::Gone;
        }
        presence_of(id)
    }
}

/// The start a record stores for `id`: the stored identity value, never `wall_micros`. Records compare OS to OS (`is_gone`), and
/// on Linux the stored value is the boot-relative start that a clock step does not move, while `wall_micros` is counted back from
/// now and moves with it.
fn recorded_start_of(id: paddock_proc::ProcessId) -> u64 {
    id.started().identity_bits()
}

/// What the OS reading `id` of a pid that exists says.
fn presence_of(id: Option<paddock_proc::ProcessId>) -> Presence {
    // A zombie shows a start time but is not running (a container whose PID 1 never reaps would hold the lock forever).
    // An unreadable process (pid 1 to a non-root macOS user) is unknown, not gone: `Presence::may_be_alive` counts unknown as alive.
    if id.is_some_and(|p| !p.presence().may_be_alive()) {
        return Presence::Gone;
    }
    Presence::Present {
        start_micros: id.map(recorded_start_of),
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

    /// A live process is not gone as the writer of a record it wrote now: the start it stored and the start the table reads
    /// now are one value, on Linux too, where the value is boot-relative (reading it as wall time made every lock look
    /// stale and every `throttle run` wait, CI run 9659).
    #[test]
    fn this_process_is_not_gone_as_the_writer_of_a_record_it_wrote_now() {
        let Presence::Present {
            start_micros: Some(s),
        } = OsProcs.probe(std::process::id())
        else {
            panic!("this process has no readable start time");
        };
        let recorded = crate::record::recorded_start(&crate::record::start_line(Some(s)));
        assert!(!is_gone(&OsProcs, std::process::id(), recorded));
    }

    /// Two reads of one live process give one start value while the clocks move between them: a Linux start counted back from
    /// the clock now (`wall_micros`) differs between reads, and `is_gone` (no slack on Linux) then ended a live waiter's ticket,
    /// so queue order broke (trial 9733). The clocks are set, not waited for.
    #[test]
    fn a_linux_start_reads_the_same_whatever_the_clocks_say() {
        let start = paddock_proc::StartTime::boot_relative("boot-a", 250, 100).unwrap();
        let id = paddock_proc::ProcessId::new(std::process::id(), start);
        let read =
            |wall: u64, boot: u64| paddock_proc::with_clocks(wall, boot, || recorded_start_of(id));
        let first = read(1_000_000_000, 10_000_000);
        let later = read(1_000_000_000 + 5_000_000, 10_000_000 + 5_000_000 + 700); // a stepped clock and time passing
        assert_eq!(first, later);
        let recorded = crate::record::recorded_start(&crate::record::start_line(Some(first)));
        let seen = Presence::Present {
            start_micros: Some(later),
        };
        assert!(!is_gone(&FixedProcs(seen), 7, recorded));
    }
}

/// A table that answers one reading for every pid, for the test above.
#[cfg(all(test, unix))]
struct FixedProcs(Presence);

#[cfg(all(test, unix))]
impl Procs for FixedProcs {
    fn probe(&self, _pid: u32) -> Presence {
        self.0
    }
}
