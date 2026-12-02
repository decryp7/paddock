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

/// [`ProcessId::confirmed_running`] over a look: only `Running` counts.
fn confirmed_by(look: Presence) -> bool {
    look == Presence::Running
}

/// [`ProcessId::has_ended`] over a look: only `Gone` counts.
fn ended_by(look: Presence) -> bool {
    look == Presence::Gone
}

/// A look once the process's own handle has been asked whether it ended (`ended` is only called when the look is not already
/// `Gone`). The process table cannot see an end on Windows while any handle to the process is open (Microsoft Learn, "Terminating a
/// process"), so a listed or unreadable process whose handle is signaled is gone. `ended` answers `true` only for a signaled
/// handle, another holder or "no such pid", never for a failed read, so `Unknown` never becomes `Gone` by a refused open.
fn after_handle(look: Presence, ended: impl FnOnce() -> bool) -> Presence {
    if look != Presence::Gone && ended() {
        Presence::Gone
    } else {
        look
    }
}

/// `ERROR_INVALID_PARAMETER`: what `OpenProcess` sets for a pid that names no process (Microsoft Learn, "OpenProcess function").
#[cfg_attr(not(windows), allow(dead_code))] // read by the Windows reader and by the tests on every OS
const ERROR_INVALID_PARAMETER: u32 = 87;

/// Whether a failed `OpenProcess` (`err` is `GetLastError`) means the process is gone. Only "no such pid" does; every other refusal
/// (`ERROR_ACCESS_DENIED`: a protected process, another account's) says nothing about the process, so it is never `Gone`. The one rule
/// behind both [`ProcessId::presence`] and [`ProcessId::released`], pure so every OS tests it.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn ended_when_open_fails(err: u32) -> bool {
    err == ERROR_INVALID_PARAMETER
}

/// [`ProcessId::released`] over a look: `Gone` only when the look is `Gone` and `released` (asked only then) says nothing holds the
/// process object any more. A `Gone` look whose object is still held reads `Running`: not released yet, keep waiting.
fn released_after(look: Presence, released: impl FnOnce() -> bool) -> Presence {
    match look {
        Presence::Gone if !released() => Presence::Running,
        other => other,
    }
}

/// Whether the process object of `id` is released (Windows: nobody holds a handle to it any more, so `OpenProcess` finds no such pid or
/// another process under it); elsewhere an ended process has no object left, so `true`.
fn released_by_handle(id: ProcessId) -> bool {
    #[cfg(windows)]
    {
        crate::sys::is_released(id)
    }
    #[cfg(not(windows))]
    {
        let _ = id;
        true
    }
}

/// Whether `id` has ended by its own handle (`near`: the start compared with the clock's slack). Windows only: elsewhere the process
/// table says it (a zombie is `Gone`), so this is `false`.
fn ended_by_handle(id: ProcessId, near: bool) -> bool {
    #[cfg(windows)]
    {
        if near {
            crate::sys::has_ended_by_handle_near(id)
        } else {
            crate::sys::has_ended_by_handle(id)
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (id, near);
        false
    }
}

impl ProcessId {
    /// Whether the process is **released**, a stronger answer than [`ProcessId::presence`]'s `Gone` ("ended"). On Windows a process that
    /// ended stays listed, openable and referenced (its image included, so possibly not deletable) while any handle to it is open, the
    /// SCM's, an antivirus's, a monitor's; `presence` is `Gone` as soon as it ended, `released` only once the last handle closed.
    /// `Gone` means ended and released; `Running` also covers "ended, still held" (keep waiting, bounded); `Unknown` as for `presence`.
    /// Ask this, not `presence`, before deleting or replacing the program file the process ran (an install over a stopped service).
    /// Elsewhere it is `presence`.
    pub fn released(self) -> Presence {
        released_after(self.presence(), || released_by_handle(self))
    }

    /// The three-valued [`ProcessId::confirmed_running`]: `Unknown` when the process table or the holder's start time cannot be read.
    /// On Windows a process that ended while any handle to it is open (still listed, still openable) is `Gone` too, by its own
    /// handle; one that cannot be opened (access denied) is never `Gone` by that, only by the table.
    pub fn presence(self) -> Presence {
        after_handle(
            self.presence_given(
                crate::tree::presence(self.pid),
                crate::sys::start_time(self.pid),
            ),
            || ended_by_handle(self, false),
        )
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
        after_handle(
            self.presence_near_given(
                crate::tree::presence(self.pid),
                crate::sys::start_time(self.pid),
            ),
            || ended_by_handle(self, true),
        )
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
        recorded_given(
            crate::tree::presence(pid),
            crate::sys::start_time(pid),
            written_ms,
        )
    }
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

    #[test]
    fn a_look_is_gone_when_the_process_handle_says_it_ended() {
        use crate::tree::Presence::{Gone, Running, Unknown};
        assert_eq!(
            after_handle(Running, || true),
            Gone,
            "listed, but its handle is signaled"
        );
        assert_eq!(
            after_handle(Unknown, || true),
            Gone,
            "the table could not say, the handle can"
        );
        assert_eq!(after_handle(Running, || false), Running);
        assert_eq!(
            after_handle(Unknown, || false),
            Unknown,
            "a handle that cannot answer never turns an unknown look into gone"
        );
        assert_eq!(
            after_handle(Gone, || panic!("a look that is already gone asks nothing")),
            Gone
        );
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

    #[cfg(windows)]
    #[test]
    fn the_error_codes_are_windows_own() {
        use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_INVALID_PARAMETER as WIN};
        assert_eq!(WIN, ERROR_INVALID_PARAMETER);
        assert!(!ended_when_open_fails(ERROR_ACCESS_DENIED));
    }

    #[test]
    fn released_is_gone_only_when_ended_and_nothing_holds_it() {
        use crate::tree::Presence::{Gone, Running, Unknown};
        assert_eq!(released_after(Gone, || true), Gone);
        assert_eq!(
            released_after(Gone, || false),
            Running,
            "ended but still held is not released"
        );
        assert_eq!(
            released_after(Running, || panic!("a running process asks nothing")),
            Running
        );
        assert_eq!(
            released_after(Unknown, || panic!("an unknown look asks nothing")),
            Unknown
        );
    }

    #[test]
    fn a_live_process_is_not_released_and_a_bogus_pid_is() {
        let me = ProcessId::of(std::process::id()).unwrap();
        assert_eq!(me.released(), Presence::Running);
        let bogus = ProcessId::new(u32::MAX - 1, crate::StartTime::from_micros(1));
        assert_eq!(bogus.released(), Presence::Gone);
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

    /// A process that cannot be opened is not ended: only a signaled handle, another holder or "no such pid" is. The precondition is
    /// asserted, not assumed: the System process (pid 4) must refuse the open with `ERROR_ACCESS_DENIED`; when this machine opens it,
    /// the test prints `NOT MEASURED` and measures nothing (ER-33). The identity is made up (`new`), so the refusal branch is the only
    /// thing that can answer.
    #[cfg(windows)]
    #[test]
    fn a_process_that_cannot_be_opened_is_never_gone_by_its_handle() {
        use windows_sys::Win32::Foundation::ERROR_ACCESS_DENIED;
        let Some(err) = crate::sys::open_error(4) else {
            eprintln!(
                "NOT MEASURED: the System process (pid 4) opened for SYNCHRONIZE here; the refusal branch did not run"
            );
            return;
        };
        if err != ERROR_ACCESS_DENIED {
            eprintln!("NOT MEASURED: opening pid 4 failed with {err}, not ERROR_ACCESS_DENIED");
            return;
        }
        let id = ProcessId::new(4, crate::StartTime::from_micros(1));
        assert!(
            !crate::sys::has_ended_by_handle(id),
            "access denied is not an end"
        );
        assert!(!crate::sys::has_ended_by_handle_near(id));
        assert!(
            !crate::sys::is_released(id),
            "access denied is not a release either"
        );
    }

    /// What Windows does with the program file of a process that ended while its `Child` is kept, and the order that matters to an
    /// install: `released` turns `Gone` only after the last handle closes, and the program can be deleted by then. The first delete is
    /// measured and printed (`MEASURED image-lock`), the second asserted. A copy of the test binary in a temp folder; nothing else.
    #[cfg(windows)]
    #[test]
    fn a_program_can_be_deleted_once_its_ended_process_is_released() {
        use crate::testchild::{Mode, child_of};
        use paddock_testkit::wait::{HANG_GUARD, poll_until_within};
        let dir = tempfile::tempdir().unwrap();
        let exe = dir.path().join("paddock-proc-image-probe.exe");
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        let c = crate::Supervised::spawn(child_of(&exe, Mode::Sleep)).unwrap();
        let id = ProcessId::of(c.id().unwrap()).unwrap();
        assert_eq!(id.released(), Presence::Running, "it runs");
        crate::kill_tree(id);
        assert!(
            poll_until_within(HANG_GUARD, || id.has_ended()),
            "ended while the child is kept"
        );
        assert_eq!(
            id.released(),
            Presence::Running,
            "ended, but the kept child still holds its object: not released"
        );
        let while_held = std::fs::remove_file(&exe);
        eprintln!(
            "MEASURED image-lock: deleting the program of an ended, still-held process gave {while_held:?}"
        );
        drop(c);
        assert!(
            poll_until_within(HANG_GUARD, || id.released() == Presence::Gone),
            "released once the handle closed"
        );
        if exe.exists() {
            std::fs::remove_file(&exe).expect("a released process leaves its program deletable");
        }
    }

    #[test]
    fn a_process_that_cannot_be_opened_is_never_gone_by_its_handle() {
        let id = ProcessId::of(4);
        assert!(id.is_none_or(|id| !id.has_ended() && id.may_be_alive()));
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
