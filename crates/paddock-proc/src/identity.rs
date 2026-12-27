//! Processes by identity, never by a bare pid (ADR 0033). An operating system hands a freed pid to the next process it
//! starts (Windows at once), so a pid read from a snapshot, a file or a parent link can name another program by the time it
//! is used. A [`ProcessId`] is the pid plus the time that process started; before anything acts on it, the start time of
//! whoever holds the pid now is compared ([`holder`]), and a mismatch is skipped with a warning instead of killed.

use crate::tree::Presence;
use std::fmt;

/// When a process started, in microseconds since the Unix epoch, as the OS reports it: the creation time on Windows,
/// `pbi_start_tv*` on macOS, the boot time plus the start tick on Linux (exact to a clock tick; the same process always
/// gives the same value). Compare start times of one machine only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StartTime(u64);

impl StartTime {
    /// A start time of `micros` microseconds since the Unix epoch (tests and values recorded earlier).
    pub const fn from_micros(micros: u64) -> StartTime {
        StartTime(micros)
    }

    /// Microseconds since the Unix epoch.
    pub const fn as_micros(self) -> u64 {
        self.0
    }

    /// Whether two readings of a start time may name the same start: they differ by no more than the clock's slack (on
    /// Linux a start time is counted from a boot time each process reads once, in whole seconds, so two processes can
    /// differ by about a second after the clock was stepped). For decisions that err towards "still there" (keeping a
    /// folder); a kill compares exactly ([`holder`]).
    pub const fn is_near(self, other: StartTime) -> bool {
        self.0.abs_diff(other.0) <= CLOCK_SLACK_MICROS
    }
}

/// How far a start time may lie outside a reported window, in milliseconds. Linux counts a start time from a boot time each
/// process reads in whole seconds, so two readings can differ by about a second; elsewhere the reading is exact.
#[cfg(target_os = "linux")]
const REPORTED_SLACK_MS: u64 = 1_000;
#[cfg(not(target_os = "linux"))]
const REPORTED_SLACK_MS: u64 = 0;

/// The start times (µs since the Unix epoch) that match a reported start of `started_ms` at `resolution_ms`:
/// `[started_ms - slack, started_ms + resolution_ms + slack)`, the end excluded. Pure, so its edges are tested on every
/// platform ([`ProcessId::of_reported`]).
pub(crate) fn reported_window(started_ms: u64, resolution_ms: u64) -> std::ops::Range<u64> {
    reported_window_with(started_ms, resolution_ms, REPORTED_SLACK_MS)
}

/// [`reported_window`] with the slack named (a test pins both values on one platform).
pub(crate) fn reported_window_with(
    started_ms: u64,
    resolution_ms: u64,
    slack_ms: u64,
) -> std::ops::Range<u64> {
    let earliest = started_ms.saturating_sub(slack_ms).saturating_mul(1000);
    let latest = started_ms
        .saturating_add(resolution_ms)
        .saturating_add(slack_ms)
        .saturating_mul(1000);
    earliest..latest
}

/// One process: its pid and when it started. Two processes that had the same pid one after the other are different
/// values, so a pid that was handed on is never mistaken for the process it used to name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProcessId {
    pid: u32,
    started: StartTime,
}

impl ProcessId {
    /// The process `pid` that started at `started`.
    pub const fn new(pid: u32, started: StartTime) -> ProcessId {
        ProcessId { pid, started }
    }

    /// The process that holds `pid` now, or `None` when there is none (or its start time cannot be read). Use it for a
    /// child this program started and has not reaped (its pid cannot be handed on before that) or right after a fresh look
    /// at the process table; never for a pid kept from earlier.
    pub fn of(pid: u32) -> Option<ProcessId> {
        crate::sys::start_time(pid).map(|s| ProcessId::new(pid, s))
    }

    /// The process that holds `pid` now, if it started no later than `written_ms` (ms since the Unix epoch): for a pid
    /// read from a file the process wrote about itself after it started (a discovery or lock file). A holder that started
    /// after the file was written got the pid when the writer had ended; it is `None` (the record is stale).
    pub fn of_recorded(pid: u32, written_ms: i64) -> Option<ProcessId> {
        ProcessId::of(pid).filter(|id| started_by(id.started, written_ms))
    }

    /// The process that holds `pid` now, if it started within `[started_ms, started_ms + resolution_ms)` (ms since the Unix
    /// epoch; Linux adds its clock slack on both sides, see [`reported_window`]): for a pid another program reported together
    /// with the start time it read, at that reader's resolution (1 for the whole milliseconds of a start this crate read).
    /// `None` when nobody holds the pid, its start time cannot be read, or the holder started at another time (the pid was
    /// handed on). Call it right before acting. A caller that holds the [`ProcessId`] itself acts on that instead.
    pub fn of_reported(pid: u32, started_ms: u64, resolution_ms: u64) -> Option<ProcessId> {
        let window = reported_window(started_ms, resolution_ms);
        ProcessId::of(pid).filter(|id| window.contains(&id.started.0))
    }

    /// The process id.
    pub const fn pid(self) -> u32 {
        self.pid
    }

    /// When it started.
    pub const fn started(self) -> StartTime {
        self.started
    }

    /// Whether a process that may be this one runs: its pid is alive and started [near](StartTime::is_near) this start
    /// time, or that cannot be told ([`ProcessId::presence_near`] is `Unknown`). For decisions that err towards "still
    /// there", such as keeping a folder its owner may still use; never for a kill ([`ProcessId::confirmed_running`] compares
    /// exactly).
    pub fn may_be_alive(self) -> bool {
        self.presence_near().may_be_alive()
    }

    /// Whether this process is **confirmed** running: its pid is alive and still belongs to it. **Unknown is `false`** (the
    /// process table or its start time could not be read), so this is the right question only for code that acts on a
    /// running process (end it, wait while it runs). Never ask `!confirmed_running()` to mean "gone": use
    /// [`ProcessId::has_ended`] for a wait that must not pass on a failed read, and [`ProcessId::may_be_alive`] or
    /// [`ProcessId::presence`] (`Unknown` is running) before deleting a file, taking a lock over or starting a second copy
    /// (rule 53).
    pub fn confirmed_running(self) -> bool {
        confirmed_by(self.presence())
    }

    /// Whether this process is **confirmed gone**: nothing runs under its pid, or the pid was handed on. **Unknown is
    /// `false`**, so a wait on it never passes because the process table could not be read. `Unknown` can persist (a root
    /// process whose start time a non-root user cannot read stays unknown for its whole life), so every wait on this is bounded
    /// by a deadline and fails or reports when it expires.
    pub fn has_ended(self) -> bool {
        ended_by(self.presence())
    }
}

/// [`ProcessId::has_ended`] of many at once, after one refresh of the process table for all of them (rule 85): those confirmed gone.
pub fn ended_among(ids: &[ProcessId]) -> Vec<ProcessId> {
    ended_among_with(ids, sysinfo::System::new)
}

/// [`ended_among`] over a constructor of the table (tests give one that fails).
fn ended_among_with(
    ids: &[ProcessId],
    make: impl FnOnce() -> Result<sysinfo::System, sysinfo::Error>,
) -> Vec<ProcessId> {
    let seen = ids.iter().zip(presences_with(ids, make));
    seen.filter_map(|(id, look)| ended_by(look).then_some(*id))
        .collect()
}

/// [`ProcessId::presence`] of many at once, in their order, after one refresh of the process table for all of them. One that has ended and
/// only waits to be collected is gone, whatever the table says of it.
pub(crate) fn presences(ids: &[ProcessId]) -> Vec<Presence> {
    let looks = presences_with(ids, sysinfo::System::new);
    let settled = |(id, look): (&ProcessId, Presence)| match look {
        // per-item: the system answers this for one program at a time, and only those that still run are asked about
        Presence::Running if crate::own::waits_to_be_collected(*id) => Presence::Gone,
        look => look,
    };
    ids.iter().zip(looks).map(settled).collect()
}

/// The looks of [`ended_among`] and [`presences`].
fn presences_with(
    ids: &[ProcessId],
    make: impl FnOnce() -> Result<sysinfo::System, sysinfo::Error>,
) -> Vec<Presence> {
    let pids: Vec<u32> = ids.iter().map(|id| id.pid()).collect();
    let tables = crate::tree::table_looks(&pids, make);
    let of = |(id, table): (&ProcessId, Presence)| {
        let (table, now) = look_given(table, crate::sys::object(id.pid()));
        id.presence_given(table, now)
    };
    ids.iter().zip(tables).map(of).collect()
}

/// [`ProcessId::confirmed_running`] over a look: only `Running` counts.
fn confirmed_by(look: Presence) -> bool {
    look == Presence::Running
}

/// [`ProcessId::has_ended`] over a look: only `Gone` counts.
fn ended_by(look: Presence) -> bool {
    look == Presence::Gone
}

impl ProcessId {
    /// The three-valued [`ProcessId::confirmed_running`]: `Unknown` when the process table or the holder's start time cannot be read.
    pub fn presence(self) -> Presence {
        let (table, now) = look(self.pid);
        self.presence_given(table, now)
    }

    /// [`ProcessId::presence`] over what was read: the table's look at the pid and the start time of its holder.
    pub(crate) fn presence_given(self, table: Presence, now: Option<StartTime>) -> Presence {
        match (table, now) {
            (Presence::Unknown, _) => Presence::Unknown,
            (Presence::Gone, _) => Presence::Gone,
            (Presence::Running, None) => Presence::Unknown,
            (Presence::Running, Some(_)) => match holder(self, now) {
                Holder::Same => Presence::Running,
                Holder::Gone | Holder::Other(_) => Presence::Gone,
            },
        }
    }

    /// [`ProcessId::presence`] with the start time compared [near](StartTime::is_near), not exactly: `Running` when the
    /// pid's holder started within the clock's slack of this start. For decisions that err towards "still there"
    /// ([`ProcessId::may_be_alive`]); never for a kill.
    pub fn presence_near(self) -> Presence {
        let (table, now) = look(self.pid);
        self.presence_near_given(table, now)
    }

    /// [`ProcessId::presence_near`] over what was read.
    pub(crate) fn presence_near_given(self, table: Presence, now: Option<StartTime>) -> Presence {
        match (table, now) {
            (Presence::Unknown, _) | (Presence::Running, None) => Presence::Unknown,
            (Presence::Gone, _) => Presence::Gone,
            (Presence::Running, Some(s)) if s.is_near(self.started) => Presence::Running,
            (Presence::Running, Some(_)) => Presence::Gone,
        }
    }

    /// Whether the process that wrote a record at `written_ms` (ms since the Unix epoch) under `pid` still runs: the holder
    /// of `pid` must have started no later than the record ([`ProcessId::of_recorded`]). `Unknown` when the process table
    /// or the holder's start time cannot be read, so a discovery or lock file is never judged stale on a failed read.
    pub fn recorded_presence(pid: u32, written_ms: i64) -> Presence {
        let (table, now) = look(pid);
        recorded_given(table, now, written_ms)
    }
}

/// One look at `pid`: the process table corrected by the process object, and the start time of its holder read from the SAME
/// opened handle as the signal, so a pid handed on between two reads cannot make one answer for the other (rule 53).
fn look(pid: u32) -> (Presence, Option<StartTime>) {
    let table = crate::tree::table_look(pid, sysinfo::System::new);
    look_given(table, crate::sys::object(pid))
}

/// [`look`] over what was read: the table's look and the process object.
pub(crate) fn look_given(
    table: Presence,
    object: crate::sys::Object,
) -> (Presence, Option<StartTime>) {
    (crate::tree::settle(table, || object), object.started())
}

/// `ERROR_INVALID_PARAMETER`: what `OpenProcess` sets for a pid that names no process (Microsoft Learn, "OpenProcess function").
#[cfg_attr(not(windows), allow(dead_code))] // read by the Windows reader and by the tests on every OS
const ERROR_INVALID_PARAMETER: u32 = 87;

/// Whether a failed `OpenProcess` (`err` is `GetLastError`) means the process is gone. Only "no such pid" does; every other refusal
/// (`ERROR_ACCESS_DENIED`: a protected process, another account's) says nothing about the process, so it is never `Gone`. The one rule
/// behind [`crate::sys::object`], pure so every OS tests it.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn ended_when_open_fails(err: u32) -> bool {
    err == ERROR_INVALID_PARAMETER
}

/// [`ProcessId::recorded_presence`] over what was read.
pub(crate) fn recorded_given(table: Presence, now: Option<StartTime>, written_ms: i64) -> Presence {
    match (table, now) {
        (Presence::Unknown, _) => Presence::Unknown,
        (Presence::Gone, _) => Presence::Gone,
        (Presence::Running, None) => Presence::Unknown,
        (Presence::Running, Some(s)) if started_by(s, written_ms) => Presence::Running,
        (Presence::Running, Some(_)) => Presence::Gone,
    }
}

impl fmt::Display for ProcessId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "pid {} (started at {} µs)", self.pid, self.started.0)
    }
}

/// Who holds a process's pid now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Holder {
    /// The process itself.
    Same,
    /// Nobody: the process is gone.
    Gone,
    /// Another process, which started at this time.
    Other(StartTime),
}

/// Who holds `id`'s pid, given the start time of the process that holds it now (`None`: no process has it).
pub fn holder(id: ProcessId, now: Option<StartTime>) -> Holder {
    match now {
        None => Holder::Gone,
        Some(s) if s == id.started => Holder::Same,
        Some(s) => Holder::Other(s),
    }
}

/// How far a start time may lie after a wall-clock time written in whole milliseconds and still be before it: Linux counts
/// start times from the boot time in whole seconds; elsewhere the record's millisecond is rounded down.
#[cfg(target_os = "linux")]
const CLOCK_SLACK_MICROS: u64 = 1_000_000;
#[cfg(not(target_os = "linux"))]
const CLOCK_SLACK_MICROS: u64 = 999;

/// Whether a process that started at `started` can have written a record at `written_ms` (ms since the Unix epoch).
pub(crate) fn started_by(started: StartTime, written_ms: i64) -> bool {
    u64::try_from(written_ms)
        .ok()
        .and_then(|ms| ms.checked_mul(1000))
        .is_some_and(|written| started.0 <= written.saturating_add(CLOCK_SLACK_MICROS))
}

/// What ending one process found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ending {
    /// It was ours and was told to end.
    Ended,
    /// It was gone already.
    Gone,
    /// Its pid belongs to another process now; nothing was done to it.
    NotOurs(StartTime),
    /// It is ours but the OS refused (no rights, or it ended meanwhile).
    Refused,
}

impl Ending {
    /// The ending for a process whose pid has `holder` and that was signalled (`sent`) when it was ours.
    pub(crate) fn of(holder: Holder, sent: bool) -> Ending {
        match holder {
            Holder::Same if sent => Ending::Ended,
            Holder::Same => Ending::Refused,
            Holder::Gone => Ending::Gone,
            Holder::Other(s) => Ending::NotOurs(s),
        }
    }
}

/// What ending a process found when the OS was asked to end it: one that is ours but had already exited when the kill
/// came (Windows answers ACCESS_DENIED to terminating an exited process) is gone, not refused.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn ending_after_kill(found: Holder, sent: bool, exited: bool) -> Ending {
    match found {
        Holder::Same if !sent && exited => Ending::Gone,
        h => Ending::of(h, sent),
    }
}

/// Now, as a start time: a process listed in a scan taken now started no later than this.
pub(crate) fn now() -> StartTime {
    let micros = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_micros()).unwrap_or(u64::MAX));
    StartTime(micros)
}

/// Logs a skipped kill: the pid was handed on to another process since it was seen.
pub(crate) fn warn_not_ours(id: ProcessId, now: StartTime) {
    log::warn!(
        "Not ending {id}: the pid now belongs to another process (started at {} µs); it was handed on after the process ended",
        now.0
    );
}

/// Microseconds since the Unix epoch from a Windows `FILETIME` (100 ns intervals since 1601), `None` before 1970.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn micros_from_filetime(filetime: u64) -> Option<u64> {
    const EPOCH_DIFF_MICROS: u64 = 11_644_473_600_000_000;
    (filetime / 10).checked_sub(EPOCH_DIFF_MICROS)
}

/// The start tick (field 22, `starttime`) of a Linux `/proc/<pid>/stat` line. The command name (field 2) may contain
/// spaces and parentheses, so the fields are counted after its last `)`.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn parse_stat_start(stat: &str) -> Option<u64> {
    let rest = &stat[stat.rfind(')')? + 1..];
    // After the name: state is field 3, so starttime (22) is the 20th field here.
    rest.split_ascii_whitespace().nth(19)?.parse().ok()
}

/// The parent pid (field 4, `ppid`) of a Linux `/proc/<pid>/stat` line, counted after the name's last `)`; `None` for 0
/// (no parent) or a line that does not parse.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn parse_stat_parent(stat: &str) -> Option<u32> {
    let rest = &stat[stat.rfind(')')? + 1..];
    rest.split_ascii_whitespace()
        .nth(1)?
        .parse()
        .ok()
        .filter(|&p: &u32| p != 0)
}

/// The boot time in seconds since the Unix epoch from the text of Linux `/proc/stat` (the `btime` line).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn parse_btime(proc_stat: &str) -> Option<u64> {
    proc_stat
        .lines()
        .find_map(|l| l.strip_prefix("btime "))?
        .trim()
        .parse()
        .ok()
}

/// Microseconds since the Unix epoch of a Linux start tick, given the boot time and the clock ticks per second.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn micros_from_ticks(boot_secs: u64, ticks: u64, hz: u64) -> Option<u64> {
    if hz == 0 {
        return None;
    }
    let since_boot = u64::try_from(u128::from(ticks) * 1_000_000 / u128::from(hz)).ok()?;
    boot_secs.checked_mul(1_000_000)?.checked_add(since_boot)
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn at(us: u64) -> StartTime {
        StartTime::from_micros(us)
    }

    #[test]
    fn the_reported_window_includes_its_start_and_excludes_its_end_with_and_without_slack() {
        // 5 s, 1 ms resolution, no slack: [5_000_000, 5_001_000) µs.
        let w = reported_window_with(5_000, 1, 0);
        assert!(w.contains(&5_000_000) && w.contains(&5_000_999));
        assert!(!w.contains(&4_999_999), "just before the start");
        assert!(!w.contains(&5_001_000), "the end is excluded");
        // 1 s of slack on both sides.
        let w = reported_window_with(5_000, 1000, 1000);
        assert!(w.contains(&4_000_000) && w.contains(&6_999_999));
        assert!(!w.contains(&3_999_999) && !w.contains(&7_000_000));
        // The platform's own slack: none off Linux, a second on it.
        assert_eq!(
            reported_window(5_000, 1),
            reported_window_with(5_000, 1, REPORTED_SLACK_MS)
        );
        assert_eq!(
            REPORTED_SLACK_MS,
            if cfg!(target_os = "linux") { 1_000 } else { 0 }
        );
        // Large values saturate instead of wrapping.
        let w = reported_window_with(u64::MAX, u64::MAX, u64::MAX);
        assert_eq!(w.end, u64::MAX);
    }

    #[test]
    fn a_reported_start_names_the_holder_only_within_its_resolution() {
        let me = ProcessId::of(std::process::id()).unwrap();
        let ms = me.started().as_micros() / 1000;
        let whole_seconds = ms / 1000 * 1000;
        assert_eq!(
            ProcessId::of_reported(me.pid(), whole_seconds, 1000),
            Some(me),
            "a reading in whole seconds"
        );
        assert_eq!(ProcessId::of_reported(me.pid(), ms, 1), Some(me));
        assert_eq!(
            ProcessId::of_reported(me.pid(), ms.saturating_sub(3_600_000), 1000),
            None,
            "the pid was handed on to a process that started an hour later"
        );
        assert_eq!(ProcessId::of_reported(me.pid(), ms + 3_600_000, 1000), None);
        assert_eq!(
            ProcessId::of_reported(u32::MAX, ms, 1000),
            None,
            "nobody holds it"
        );
    }

    /// CI run 11747: a process whose object is signalled while the table still lists it (or cannot say) is gone for every
    /// question about an identity: exact, near and recorded. A refused look is no answer and never gone; another holder of the pid
    /// is gone too, and an unreadable start time stays unknown.
    #[test]
    fn a_listed_process_whose_object_is_signalled_is_gone_for_every_identity_question() {
        use crate::sys::Object;
        use crate::tree::Presence::{Gone, Running, Unknown};
        let id = ProcessId::new(77, at(5_000_000));
        let open = |started: Option<StartTime>, signalled| Object::Open { started, signalled };
        let written_ms = 5_000;
        for table in [Running, Unknown] {
            let (t, now) = look_given(table, open(Some(at(5_000_000)), true));
            assert_eq!(id.presence_given(t, now), Gone, "exact, table {table:?}");
            assert_eq!(
                id.presence_near_given(t, now),
                Gone,
                "near, table {table:?}"
            );
            assert_eq!(
                recorded_given(t, now, written_ms),
                Gone,
                "recorded, table {table:?}"
            );
        }
        // Running object: the table's word stands, and the identity decides.
        let (t, now) = look_given(Running, open(Some(at(5_000_000)), false));
        assert_eq!(id.presence_given(t, now), Running);
        assert_eq!(id.presence_near_given(t, now), Running);
        assert_eq!(recorded_given(t, now, written_ms), Running);
        // The pid belongs to another process now (read from the same handle): gone for this identity, signalled or not.
        for signalled in [false, true] {
            let (t, now) = look_given(Running, open(Some(at(9_000_000)), signalled));
            assert_eq!(
                id.presence_given(t, now),
                Gone,
                "other holder, signalled {signalled}"
            );
        }
        // Access denied (another user's process): never gone, whatever the table says.
        let (t, now) = look_given(Running, Object::Refused);
        assert_eq!(id.presence_given(t, now), Unknown);
        assert_eq!(id.presence_near_given(t, now), Unknown);
        assert_eq!(recorded_given(t, now, written_ms), Unknown);
        let (t, now) = look_given(Unknown, Object::Refused);
        assert_eq!(id.presence_given(t, now), Unknown);
        // A start time that cannot be read from an open handle says nothing.
        let (t, now) = look_given(Running, open(None, false));
        assert_eq!(id.presence_given(t, now), Unknown);
        // No such pid: gone.
        let (t, now) = look_given(Running, Object::Absent);
        assert_eq!(id.presence_given(t, now), Gone);
    }

    #[test]
    fn only_no_such_pid_is_an_end_when_the_open_fails() {
        assert!(ended_when_open_fails(ERROR_INVALID_PARAMETER));
        assert!(
            !ended_when_open_fails(5),
            "ERROR_ACCESS_DENIED says nothing about the process"
        );
        assert!(!ended_when_open_fails(0));
        assert!(!ended_when_open_fails(6), "ERROR_INVALID_HANDLE");
        assert!(!ended_when_open_fails(32), "ERROR_SHARING_VIOLATION");
    }

    #[test]
    fn the_wait_for_an_end_reads_the_same_object_rows() {
        use crate::sys::{Object, ended_by_object};
        let id = ProcessId::new(77, at(5_000_000));
        let open = |started: Option<StartTime>, signalled| Object::Open { started, signalled };
        assert!(ended_by_object(id, Object::Absent));
        assert!(
            !ended_by_object(id, Object::Refused),
            "access denied is no end"
        );
        assert!(
            !ended_by_object(id, open(None, true)),
            "no start time, no identity: no answer"
        );
        assert!(ended_by_object(id, open(Some(at(5_000_000)), true)));
        assert!(!ended_by_object(id, open(Some(at(5_000_000)), false)));
        assert!(
            ended_by_object(id, open(Some(at(6_000_000)), false)),
            "another holder"
        );
    }

    #[cfg(windows)]
    #[test]
    fn the_error_codes_are_windows_own() {
        use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER as WIN};
        assert_eq!(WIN, ERROR_INVALID_PARAMETER);
        assert!(!ended_when_open_fails(ERROR_ACCESS_DENIED));
    }

    /// A terminated Windows process stays in the table, and opens, while any handle to it is open (Microsoft Learn, "Terminating a
    /// process"); the `Child` of its parent is one. The look must still say it is gone (Pitcrew's runner look, nightly 9578).
    #[cfg(windows)]
    #[test]
    fn a_child_ended_while_its_handle_is_kept_is_gone() {
        use crate::testchild::{Mode, child};
        use paddock_testkit::wait::{HANG_GUARD, poll_until_within};
        let c = crate::Supervised::spawn(child(Mode::Sleep)).unwrap();
        let id = ProcessId::of(c.id().unwrap()).unwrap();
        assert!(
            !id.has_ended() && id.presence() != Presence::Gone,
            "the probe sees a live child as not ended"
        );
        crate::kill_tree(id);
        // Not waited for and not dropped: `c` keeps the process object listed.
        assert!(
            poll_until_within(HANG_GUARD, || crate::sys::has_ended_by_handle(id)),
            "the handle is signaled"
        );
        assert_eq!(id.presence(), Presence::Gone);
        assert_eq!(id.presence_near(), Presence::Gone);
        assert!(id.has_ended() && !id.confirmed_running() && !id.may_be_alive());
        drop(c);
    }

    /// What Windows does with the program file of a process that ended while a handle to it is kept: it can be deleted. Only a running
    /// image locks its file; at exit the image section is unmapped, and the process object that a kept handle holds does not pin it.
    /// Measured: ci.yml trial 9618, job 57730 (the 2 December branch): `deleting ... gave Ok(())`. Microsoft Learn ("Terminating a
    /// process") says only that the process object lives until the last handle closes; the file claim rests on that measurement, and this
    /// test pins it (so an install's stop may wait for the end alone). A copy of the test binary in a temp folder; nothing else is touched.
    #[cfg(windows)]
    #[test]
    fn the_program_of_an_ended_process_whose_handle_is_kept_can_be_deleted() {
        use crate::testchild::{Mode, child_of};
        use paddock_testkit::wait::{HANG_GUARD, poll_until_within};
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("paddock-proc-image-probe.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        let c = crate::Supervised::spawn(child_of(&exe, Mode::Sleep)).unwrap();
        let id = ProcessId::of(c.id().unwrap()).unwrap();
        assert!(
            std::fs::remove_file(&exe).is_err(),
            "precondition: a running image locks its file"
        );
        crate::kill_tree(id);
        assert!(
            poll_until_within(HANG_GUARD, || id.has_ended()),
            "ended while the child is kept"
        );
        // Not waited for and not dropped: `c` still holds the process object.
        let deleted = std::fs::remove_file(&exe);
        assert!(
            deleted.is_ok(),
            "an ended process's kept handle does not lock its program: {deleted:?}"
        );
        drop(c);
    }

    #[test]
    fn a_start_time_within_the_clock_slack_may_be_the_same_start() {
        assert!(at(5_000_000).is_near(at(5_000_000 + CLOCK_SLACK_MICROS)));
        assert!(at(5_000_000).is_near(at(5_000_000 - CLOCK_SLACK_MICROS)));
        assert!(!at(5_000_000).is_near(at(5_000_000 + CLOCK_SLACK_MICROS + 1)));
        let me = ProcessId::of(std::process::id()).unwrap();
        let off = |d: i64| {
            ProcessId::new(
                me.pid(),
                at(me.started().as_micros().saturating_add_signed(d)),
            )
        };
        assert!(
            off(500).may_be_alive() && off(-500).may_be_alive(),
            "a reading off by less than the slack is this process"
        );
        assert!(
            !off(2_000_000).may_be_alive(),
            "two seconds off is another process"
        );
        assert!(
            !off(500).confirmed_running(),
            "a kill still compares exactly"
        );
    }

    #[test]
    fn a_near_look_is_unknown_on_an_unreadable_table_and_gone_only_off_the_slack() {
        use crate::tree::Presence::{Gone, Running, Unknown};
        let id = ProcessId::new(4242, at(5_000_000));
        assert_eq!(
            id.presence_near_given(Unknown, Some(at(5_000_000))),
            Unknown
        );
        assert_eq!(id.presence_near_given(Running, None), Unknown);
        assert_eq!(id.presence_near_given(Gone, None), Gone);
        assert_eq!(
            id.presence_near_given(Running, Some(at(5_000_000 + CLOCK_SLACK_MICROS))),
            Running
        );
        assert_eq!(
            id.presence_near_given(Running, Some(at(5_000_000 + CLOCK_SLACK_MICROS + 1))),
            Gone,
            "a pid handed on"
        );
    }

    #[test]
    fn an_unreadable_table_or_start_time_is_unknown_never_gone() {
        use crate::tree::Presence::{Gone, Running, Unknown};
        let id = ProcessId::new(4242, at(1_000));
        assert_eq!(id.presence_given(Unknown, Some(at(1_000))), Unknown);
        assert_eq!(id.presence_given(Unknown, None), Unknown);
        assert_eq!(id.presence_given(Gone, None), Gone);
        assert_eq!(id.presence_given(Running, Some(at(1_000))), Running);
        assert_eq!(
            id.presence_given(Running, Some(at(9_000))),
            Gone,
            "a pid handed on"
        );
        assert_eq!(
            id.presence_given(Running, None),
            Unknown,
            "running, but its start time cannot be read"
        );
        // Neither bool answers for an unknown look: a wait on `has_ended` never passes, a guard on `confirmed_running` never acts.
        assert!(!confirmed_by(Unknown) && !ended_by(Unknown));
        assert!(confirmed_by(Running) && !ended_by(Running));
        assert!(!confirmed_by(Gone) && ended_by(Gone));
    }

    #[test]
    fn a_recorded_pid_is_judged_the_same_three_ways() {
        use crate::tree::Presence::{Gone, Running, Unknown};
        let written_ms = 10;
        assert_eq!(recorded_given(Unknown, None, written_ms), Unknown);
        assert_eq!(recorded_given(Gone, None, written_ms), Gone);
        assert_eq!(
            recorded_given(Running, Some(at(5_000)), written_ms),
            Running
        );
        assert_eq!(
            recorded_given(Running, Some(at(9_000_000)), written_ms),
            Gone,
            "started after the record"
        );
        assert_eq!(recorded_given(Running, None, written_ms), Unknown);
        assert_eq!(
            ProcessId::recorded_presence(std::process::id(), i64::MAX / 4000),
            Running
        );
    }

    #[test]
    fn a_pid_handed_on_is_another_process() {
        let id = ProcessId::new(4242, at(1_000));
        assert_eq!(holder(id, Some(at(1_000))), Holder::Same);
        assert_eq!(holder(id, None), Holder::Gone);
        assert_eq!(holder(id, Some(at(9_000))), Holder::Other(at(9_000)));
        assert_ne!(id, ProcessId::new(4242, at(9_000)));
        assert_eq!((id.pid(), id.started().as_micros()), (4242, 1_000));
        assert_eq!(id.to_string(), "pid 4242 (started at 1000 µs)");
    }

    #[test]
    fn a_kill_of_an_exited_process_is_gone_not_refused() {
        assert_eq!(ending_after_kill(Holder::Same, false, true), Ending::Gone);
        assert_eq!(
            ending_after_kill(Holder::Same, false, false),
            Ending::Refused
        );
        assert_eq!(ending_after_kill(Holder::Same, true, false), Ending::Ended);
        assert_eq!(
            ending_after_kill(Holder::Other(at(3)), false, true),
            Ending::NotOurs(at(3))
        );
        assert!(now() > at(1_700_000_000_000_000), "after 2023");
    }

    #[test]
    fn an_ending_says_what_was_found() {
        assert_eq!(Ending::of(Holder::Same, true), Ending::Ended);
        assert_eq!(Ending::of(Holder::Same, false), Ending::Refused);
        assert_eq!(Ending::of(Holder::Gone, false), Ending::Gone);
        assert_eq!(
            Ending::of(Holder::Other(at(5)), false),
            Ending::NotOurs(at(5))
        );
        warn_not_ours(ProcessId::new(1, at(1)), at(2));
    }

    #[test]
    fn this_process_has_a_stable_start_time_before_now() {
        let me = ProcessId::of(std::process::id()).expect("this process has a start time");
        assert_eq!(
            ProcessId::of(me.pid()),
            Some(me),
            "the same process always gives the same start time"
        );
        assert!(me.confirmed_running());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_micros();
        // Linux counts from the boot time in whole seconds.
        assert!(
            u128::from(me.started().as_micros()) <= now + 1_000_000,
            "{me} starts in the future"
        );
        assert_eq!(ProcessId::of(u32::MAX - 1), None);
        assert!(
            !ProcessId::new(
                me.pid(),
                StartTime::from_micros(me.started().as_micros() + 1)
            )
            .confirmed_running()
        );
    }

    #[test]
    fn a_record_is_written_by_a_process_that_started_before_it() {
        assert!(started_by(at(5_000_000), 5_000));
        assert!(
            started_by(at(5_000_999), 5_000),
            "within the record's millisecond"
        );
        assert_eq!(
            started_by(at(5_900_000), 5_000),
            cfg!(target_os = "linux"),
            "Linux allows the boot time's second"
        );
        assert!(
            !started_by(at(6_000_001), 5_000),
            "started after the record was written"
        );
        assert!(!started_by(at(1), -1), "a record from before 1970");
        assert!(!started_by(at(1), i64::MAX), "a time that overflows");
        let me = ProcessId::of(std::process::id()).unwrap();
        let now_ms = i64::try_from(me.started().as_micros() / 1000).unwrap() + 10;
        assert_eq!(ProcessId::of_recorded(me.pid(), now_ms), Some(me));
        assert_eq!(
            ProcessId::of_recorded(me.pid(), 0),
            None,
            "a record from before this process started"
        );
        assert_eq!(ProcessId::of_recorded(u32::MAX - 1, now_ms), None);
    }

    #[test]
    fn filetimes_convert_to_unix_micros() {
        // 2001-09-09T01:46:40Z is 1_000_000_000 s after the Unix epoch.
        assert_eq!(
            micros_from_filetime((11_644_473_600 + 1_000_000_000) * 10_000_000),
            Some(1_000_000_000_000_000)
        );
        assert_eq!(micros_from_filetime(0), None, "before 1970");
    }

    #[test]
    fn the_start_tick_is_read_after_the_last_parenthesis() {
        let stat = "1234 (a (weird) name) S 1 1234 1234 0 -1 4194560 100 0 0 0 5 3 0 0 20 0 1 0 98765 1000000 50 18446744073709551615";
        assert_eq!(parse_stat_start(stat), Some(98_765));
        assert_eq!(parse_stat_start("1234 (x) S 1 2"), None, "too few fields");
        assert_eq!(parse_stat_start("no parenthesis"), None);
        assert_eq!(
            parse_stat_start("1 (x) S 1 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 lots 1"),
            None
        );
    }

    #[test]
    fn the_parent_is_read_after_the_last_parenthesis() {
        let stat = "1234 (a (weird) 99 name) S 77 1234 1234 0 -1 4194560 100 0 0 0 5 3 0 0 20 0 1 0 98765 1000000";
        assert_eq!(parse_stat_parent(stat), Some(77));
        assert_eq!(
            parse_stat_parent("1 (init) S 0 1 1"),
            None,
            "pid 1 has no parent"
        );
        assert_eq!(parse_stat_parent("1234 (x) S"), None, "too few fields");
        assert_eq!(parse_stat_parent("no parenthesis"), None);
    }

    #[test]
    fn the_boot_time_is_read_from_proc_stat() {
        assert_eq!(
            parse_btime("cpu 1 2 3\nbtime 1700000000\nprocesses 5\n"),
            Some(1_700_000_000)
        );
        assert_eq!(parse_btime("cpu 1 2 3\n"), None);
        assert_eq!(parse_btime("btime soon\n"), None);
    }

    #[test]
    fn ticks_become_micros() {
        assert_eq!(micros_from_ticks(10, 250, 100), Some(12_500_000));
        assert_eq!(micros_from_ticks(10, 250, 0), None);
        assert_eq!(micros_from_ticks(u64::MAX, 1, 100), None);
    }
}

#[cfg(test)]
mod ended_among_tests {
    use super::*;

    #[test]
    fn of_many_only_those_confirmed_gone_have_ended() {
        let own = ProcessId::of(std::process::id()).unwrap();
        // Its start is not the one this pid's holder has: it was handed on.
        let before = ProcessId::new(own.pid(), StartTime::from_micros(1));
        assert_eq!(ended_among(&[own, before]), [before]);
        // A table that cannot be made says nothing of anybody, and not known is not gone.
        let failing = || Err(sysinfo::Error::Unsupported);
        assert_eq!(ended_among_with(&[own, before], failing), []);
    }
}
