//! Processes by identity, never by a bare pid (ADR 0033). An operating system hands a freed pid to the next process it
//! starts (Windows at once), so a pid read from a snapshot, a file or a parent link can name another program by the time it
//! is used. A [`ProcessId`] is the pid plus the time that process started; before anything acts on it, the start time of
//! whoever holds the pid now is compared ([`holder`]), and a mismatch is skipped with a warning instead of killed.

use crate::tree::Presence;
use std::fmt;

/// When a process started, as the OS reports it, in microseconds: the creation time since the Unix epoch on Windows,
/// `p_starttime` since the Unix epoch on macOS (both fixed when the process is created). **On Linux it is not a wall-clock
/// time:** it is the start tick of `/proc/<pid>/stat` (field 22, clock ticks since boot, proc(5)) in microseconds since boot,
/// with the top bit set (so it is told from a wall-clock value) and 15 bits of the boot id
/// (`/proc/sys/kernel/random/boot_id`) above them, so a value never matches across a reboot. That
/// value never moves with the wall clock, so two reads of one process agree after the clock was stepped (the old value, the
/// boot time `btime` plus the tick, moved with every step); the same process always gives the same value. Compare start times
/// of one machine only; for a wall-clock question ask [`StartTime::wall_micros`] and compare "started after" with
/// [`now`], never with a `SystemTime`.
///
/// The stored number is reachable only as [`StartTime::identity_bits`] (decision 237, 2026-12-03): it has no accessor called
/// micros, so a caller cannot read it as a clock time by mistake, and a program that tries does not compile
/// (`tests/it/start_time_typed.rs`). Equality, ordering and hashing compare the identity; a clock-time question goes through
/// [`StartTime::wall_micros`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct StartTime(u64);

impl StartTime {
    /// A start time from identity bits as [`StartTime::identity_bits`] gave them (a record written earlier, a test value).
    pub const fn from_identity_bits(bits: u64) -> StartTime {
        StartTime(bits)
    }

    /// The identity as stored, for records and comparing, never as a time: microseconds since the Unix epoch on Windows and
    /// macOS, the boot-relative identity value on Linux (see [`StartTime`]). Use [`StartTime::wall_micros`] to show a time or
    /// compare with a wall clock.
    pub const fn identity_bits(self) -> u64 {
        self.0
    }

    /// Microseconds since the Unix epoch, for showing the start or comparing it with a wall-clock time (a record's
    /// modification time, a time another program reported). On Linux it is the start counted back from now on the
    /// current clocks (wall clock minus time since boot), so it is right for a process of this boot and moves with a clock
    /// step; never use it to tell two processes apart ([`StartTime`] equality does that).
    pub fn wall_micros(self) -> u64 {
        if let Some((wall_now, boot_now)) = clocks() {
            return wall_from_boot(self.0, wall_now, boot_now);
        }
        self.0
    }

    /// A Linux-shaped start value built from its inputs: the boot id, the start tick of `/proc/<pid>/stat` and the ticks a
    /// second (what `start_time_in` reads from a proc folder), on any OS. For tests that need the boot-relative value
    /// without a Linux machine (rule 99: never in a shipped build).
    #[cfg(any(test, feature = "test-support"))]
    pub fn boot_relative(boot_id: &str, ticks: u64, hz: u64) -> Option<StartTime> {
        boot_start_micros(boot_salt_of(boot_id), ticks, hz).map(StartTime::from_identity_bits)
    }

    /// Whether two readings of a start time may name the same start: they differ by no more than the reading's rounding
    /// (a millisecond elsewhere; none on Linux, where the tick is read raw). For decisions that err towards "still there"
    /// (keeping a folder); a kill compares exactly ([`holder`]).
    #[allow(
        clippy::absurd_extreme_comparisons,
        reason = "the slack is a per-platform constant: 0 on Linux, where only an equal reading is near"
    )]
    pub const fn is_near(self, other: StartTime) -> bool {
        self.0.abs_diff(other.0) <= NEAR_SLACK_MICROS
    }
}

/// How far a start time may lie outside a reported window, in milliseconds. Another program may count a Linux start from a
/// boot time it read in whole seconds, so its report can be about a second off; elsewhere the reading is exact.
#[cfg(target_os = "linux")]
const REPORTED_SLACK_MS: u64 = 1_000;
#[cfg(not(target_os = "linux"))]
const REPORTED_SLACK_MS: u64 = 0;

/// The wall clock (µs since the Unix epoch) and the time since boot (µs), read together: the real clocks on Linux, none
/// elsewhere (a start value there is already a wall-clock time), or the pair a test set with [`with_clocks`].
fn clocks() -> Option<(u64, u64)> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(pair) = CLOCKS.with(std::cell::Cell::get) {
        return Some(pair);
    }
    #[cfg(target_os = "linux")]
    return crate::sys::clocks_now();
    #[cfg(not(target_os = "linux"))]
    None
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static CLOCKS: std::cell::Cell<Option<(u64, u64)>> = const { std::cell::Cell::new(None) };
}

/// Runs `f` with the clocks [`StartTime::wall_micros`] reads fixed to `wall_micros` (since the Unix epoch) and `boot_micros`
/// (since boot), on this thread only: a test moves "now" between two reads without a sleep (rule 99: never in a shipped build).
#[cfg(any(test, feature = "test-support"))]
pub fn with_clocks<T>(wall_micros: u64, boot_micros: u64, f: impl FnOnce() -> T) -> T {
    let before = CLOCKS.with(|c| c.replace(Some((wall_micros, boot_micros))));
    let out = f();
    CLOCKS.with(|c| c.set(before));
    out
}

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
        ProcessId::of(pid).filter(|id| started_by(id.started.wall_micros(), written_ms))
    }

    /// The process that holds `pid` now, if it started within `[started_ms, started_ms + resolution_ms)` (ms since the Unix
    /// epoch; Linux adds its clock slack on both sides, see [`reported_window`]): for a pid another program reported together
    /// with the start time it read, at that reader's resolution (1 for the whole milliseconds of a start this crate read).
    /// `None` when nobody holds the pid, its start time cannot be read, or the holder started at another time (the pid was
    /// handed on). Call it right before acting. A caller that holds the [`ProcessId`] itself acts on that instead.
    pub fn of_reported(pid: u32, started_ms: u64, resolution_ms: u64) -> Option<ProcessId> {
        let window = reported_window(started_ms, resolution_ms);
        ProcessId::of(pid).filter(|id| window.contains(&id.started.wall_micros()))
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

impl ProcessId {
    /// The three-valued [`ProcessId::confirmed_running`]: `Unknown` when the process table or the holder's start time cannot be read.
    pub fn presence(self) -> Presence {
        self.presence_given(
            crate::tree::presence(self.pid),
            crate::sys::start_time(self.pid),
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
        self.presence_near_given(
            crate::tree::presence(self.pid),
            crate::sys::start_time(self.pid),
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
            crate::sys::start_time(pid).map(StartTime::wall_micros),
            written_ms,
        )
    }
}

/// [`ProcessId::recorded_presence`] over what was read: the table's look and the holder's start as a wall-clock time
/// ([`StartTime::wall_micros`]).
pub(crate) fn recorded_given(table: Presence, now: Option<u64>, written_ms: i64) -> Presence {
    match (table, now) {
        (Presence::Unknown, _) => Presence::Unknown,
        (Presence::Gone, _) => Presence::Gone,
        (Presence::Running, None) => Presence::Unknown,
        (Presence::Running, Some(wall)) if started_by(wall, written_ms) => Presence::Running,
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

/// How far a start time may lie after a wall-clock time written in whole milliseconds and still be before it: Linux turns
/// a start into wall time with two clock reads taken a moment apart and a tick of 10 ms, so it takes a second; elsewhere the
/// record's millisecond is rounded down.
#[cfg(target_os = "linux")]
const CLOCK_SLACK_MICROS: u64 = 1_000_000;
#[cfg(not(target_os = "linux"))]
const CLOCK_SLACK_MICROS: u64 = 999;

/// How far two readings of one start may differ: the rounding of the reading. Linux reads the raw tick, so none.
#[cfg(target_os = "linux")]
const NEAR_SLACK_MICROS: u64 = 0;
#[cfg(not(target_os = "linux"))]
const NEAR_SLACK_MICROS: u64 = 999;

/// Whether a process that started at `started_wall_micros` (a wall-clock time, [`StartTime::wall_micros`]) can have written a
/// record at `written_ms` (ms since the Unix epoch).
pub(crate) fn started_by(started_wall_micros: u64, written_ms: i64) -> bool {
    u64::try_from(written_ms)
        .ok()
        .and_then(|ms| ms.checked_mul(1000))
        .is_some_and(|written| started_wall_micros <= written.saturating_add(CLOCK_SLACK_MICROS))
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

/// Now, as a start time: a process listed in a scan taken now started no later than this. On Linux it is the time since
/// boot (`CLOCK_BOOTTIME`, the clock the start ticks count) with the boot id's bits, so it compares with start times
/// whatever the wall clock does.
pub(crate) fn now() -> StartTime {
    #[cfg(target_os = "linux")]
    if let Some(boot_now) = crate::sys::boottime_micros() {
        return StartTime(crate::sys::boot_salt() | boot_now);
    }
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

/// The layout of a Linux start value: bits 0 to 47 count microseconds since boot (about 8.9 years), bits 48 to 62 hold the
/// boot id's hash, bit 63 marks the value as boot-relative.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const BOOT_BITS: u32 = 48;
/// Bit 63: the value is boot-relative, not a wall-clock time. Wall-clock times, and the invented values of tests, never have it.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const BOOT_FLAG: u64 = 1 << 63;

/// The flag and the 15 salt bits for the boot id text of `/proc/sys/kernel/random/boot_id` (FNV-1a of it, trimmed), so a
/// start time of one boot never equals one of another. Only the flag for an empty text.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn boot_salt_of(boot_id: &str) -> u64 {
    let id = boot_id.trim();
    if id.is_empty() {
        return BOOT_FLAG;
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in id.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    BOOT_FLAG | ((h & 0x7fff) << BOOT_BITS)
}

/// The start time value of a Linux start tick: `ticks` at `hz` a second, in microseconds since boot, under the boot's
/// `salt` ([`boot_salt_of`]). No wall clock goes in. `None` when `hz` is 0 or the time does not fit 48 bits.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn boot_start_micros(salt: u64, ticks: u64, hz: u64) -> Option<u64> {
    if hz == 0 {
        return None;
    }
    let since_boot = u64::try_from(u128::from(ticks) * 1_000_000 / u128::from(hz)).ok()?;
    (since_boot < 1 << BOOT_BITS).then_some(salt | since_boot)
}

/// The start value of `pid` read from `<proc_root>/<pid>/stat` (`/proc` on Linux; a folder of fixtures in tests), under
/// `salt` ([`boot_salt_of`]) at `hz` ticks a second: the start tick of the stat line and nothing else. The folder's `stat`
/// (with `btime`) and the wall clock are never read, because they move when the clock is stepped (proc(5): `btime` is
/// the boot time in seconds since the Epoch). `None` when there is no such process or the line does not parse.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn start_time_in(
    proc_root: &std::path::Path,
    pid: u32,
    salt: u64,
    hz: u64,
) -> Option<StartTime> {
    let stat = std::fs::read_to_string(proc_root.join(pid.to_string()).join("stat")).ok()?;
    boot_start_micros(salt, parse_stat_start(&stat)?, hz).map(StartTime::from_identity_bits)
}

/// Microseconds since the Unix epoch of a Linux start value (a value without the boot flag is already a wall-clock time and
/// comes back as it is), given the wall clock and the time since boot read together
/// (`wall_now_micros`, `boot_now_micros`): the boot's wall-clock start plus the start's time since boot.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn wall_from_boot(start: u64, wall_now_micros: u64, boot_now_micros: u64) -> u64 {
    if start & BOOT_FLAG == 0 {
        return start;
    }
    let since_boot = start & ((1 << BOOT_BITS) - 1);
    wall_now_micros
        .saturating_sub(boot_now_micros)
        .saturating_add(since_boot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tree::Presence;

    const fn at(us: u64) -> StartTime {
        StartTime::from_identity_bits(us)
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
        let ms = me.started().wall_micros() / 1000;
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
    fn a_start_time_within_the_clock_slack_may_be_the_same_start() {
        assert!(at(5_000_000).is_near(at(5_000_000 + NEAR_SLACK_MICROS)));
        assert!(at(5_000_000).is_near(at(5_000_000 - NEAR_SLACK_MICROS)));
        assert!(!at(5_000_000).is_near(at(5_000_000 + NEAR_SLACK_MICROS + 1)));
        let me = ProcessId::of(std::process::id()).unwrap();
        let off = |d: i64| {
            ProcessId::new(
                me.pid(),
                at(me.started().identity_bits().saturating_add_signed(d)),
            )
        };
        assert!(
            off(i64::try_from(NEAR_SLACK_MICROS).unwrap()).may_be_alive()
                && off(-i64::try_from(NEAR_SLACK_MICROS).unwrap()).may_be_alive(),
            "a reading off by less than the slack is this process"
        );
        assert!(
            !off(2_000_000).may_be_alive(),
            "two seconds off is another process"
        );
        assert!(!off(1).confirmed_running(), "a kill still compares exactly");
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
            id.presence_near_given(Running, Some(at(5_000_000 + NEAR_SLACK_MICROS))),
            Running
        );
        assert_eq!(
            id.presence_near_given(Running, Some(at(5_000_000 + NEAR_SLACK_MICROS + 1))),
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
        assert_eq!(recorded_given(Running, Some(5_000), written_ms), Running);
        assert_eq!(
            recorded_given(Running, Some(9_000_000), written_ms),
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
        assert_eq!((id.pid(), id.started().identity_bits()), (4242, 1_000));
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
        // On Linux the wall-clock view is the start counted back from now, two clock reads a moment apart.
        assert!(
            u128::from(me.started().wall_micros()) <= now + 1_000_000,
            "{me} starts in the future"
        );
        assert_eq!(ProcessId::of(u32::MAX - 1), None);
        assert!(
            !ProcessId::new(
                me.pid(),
                StartTime::from_identity_bits(me.started().identity_bits() + 1)
            )
            .confirmed_running()
        );
    }

    #[test]
    fn a_record_is_written_by_a_process_that_started_before_it() {
        assert!(started_by(5_000_000, 5_000));
        assert!(
            started_by(5_000_999, 5_000),
            "within the record's millisecond"
        );
        assert_eq!(
            started_by(5_900_000, 5_000),
            cfg!(target_os = "linux"),
            "Linux allows the boot time's second"
        );
        assert!(
            !started_by(6_000_001, 5_000),
            "started after the record was written"
        );
        assert!(!started_by(1, -1), "a record from before 1970");
        assert!(!started_by(1, i64::MAX), "a time that overflows");
        let me = ProcessId::of(std::process::id()).unwrap();
        let now_ms = i64::try_from(me.started().wall_micros() / 1000).unwrap() + 10;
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

    /// A Linux start as the old code made it: the boot time (`btime`, whole seconds) plus the start tick.
    fn old_btime_start(btime_secs: u64, ticks: u64, hz: u64) -> u64 {
        btime_secs * 1_000_000 + ticks * 1_000_000 / hz
    }

    /// The new start value of the same read, under a boot id.
    fn boot_start(boot_id: &str, ticks: u64) -> StartTime {
        StartTime::from_identity_bits(boot_start_micros(boot_salt_of(boot_id), ticks, 100).unwrap())
    }

    #[test]
    fn a_start_does_not_move_when_the_wall_clock_is_stepped() {
        // Process P started 12.5 s after boot. The first reader saw boot at wall time 1_700_000_000 s; an hour-long clock
        // step later (NTP, a manual set, a VM resume) `btime` reads 1_700_003_600 for the very same boot.
        let (ticks, hz) = (1_250, 100);
        let before = old_btime_start(1_700_000_000, ticks, hz);
        let after = old_btime_start(1_700_003_600, ticks, hz);
        let old = ProcessId::new(77, StartTime::from_identity_bits(before));
        assert_eq!(
            old.presence_given(
                Presence::Running,
                Some(StartTime::from_identity_bits(after))
            ),
            Presence::Gone,
            "the mechanism of the bug: a start derived from btime names a live process as another one after a clock step"
        );
        // The same two reads under the boot-tick value: no wall clock goes in, so there is nothing to step.
        let id = ProcessId::new(77, boot_start("boot-a", ticks));
        let again = boot_start("boot-a", ticks);
        assert_eq!(id.started(), again);
        assert_eq!(holder(id, Some(again)), Holder::Same);
        assert_eq!(
            id.presence_given(Presence::Running, Some(again)),
            Presence::Running
        );
        assert_eq!(
            id.presence_near_given(Presence::Running, Some(again)),
            Presence::Running
        );
        assert!(id.started().is_near(again));
    }

    /// A fake `/proc` of one process: `<root>/<pid>/stat` with `ticks`, and a `<root>/stat` whose `btime` is `btime_secs`
    /// (the line the old code added to the ticks), and the boot id.
    fn fake_proc(pid: u32, ticks: u64, btime_secs: u64, boot_id: &str) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        std::fs::create_dir(root.path().join(pid.to_string())).unwrap();
        std::fs::write(
            root.path().join(pid.to_string()).join("stat"),
            format!("{pid} (a (b) c) S 1 {pid} {pid} 0 -1 4194560 100 0 0 0 5 3 0 0 20 0 1 0 {ticks} 1000000 50 18446744073709551615"),
        )
        .unwrap();
        std::fs::write(
            root.path().join("stat"),
            format!("cpu 1 2 3\nbtime {btime_secs}\nprocesses 5\n"),
        )
        .unwrap();
        std::fs::write(root.path().join("boot_id"), format!("{boot_id}\n")).unwrap();
        root
    }

    fn read_fake(root: &tempfile::TempDir, pid: u32) -> Option<StartTime> {
        let boot_id = std::fs::read_to_string(root.path().join("boot_id")).unwrap();
        start_time_in(root.path(), pid, boot_salt_of(&boot_id), 100)
    }

    #[test]
    fn a_stepped_boot_time_does_not_change_the_identity_read_from_proc() {
        // The same live process (pid 77, tick 1250), read before and after the wall clock was stepped an hour: `btime`
        // moves from 1_700_000_000 to 1_700_003_600, the tick does not.
        let before = fake_proc(77, 1_250, 1_700_000_000, "boot-a");
        let after = fake_proc(77, 1_250, 1_700_003_600, "boot-a");
        let (a, b) = (
            read_fake(&before, 77).unwrap(),
            read_fake(&after, 77).unwrap(),
        );
        assert_eq!(a, b, "a clock step turned a live process into another one");
        let id = ProcessId::new(77, a);
        assert_eq!(holder(id, Some(b)), Holder::Same);
        assert_eq!(
            id.presence_given(Presence::Running, Some(b)),
            Presence::Running
        );
        assert_eq!(
            id.presence_near_given(Presence::Running, Some(b)),
            Presence::Running
        );
        // A reused pid starts at another tick, and a reboot has another boot id: both are other processes.
        let reused = read_fake(&fake_proc(77, 1_251, 1_700_000_000, "boot-a"), 77).unwrap();
        assert_eq!(holder(id, Some(reused)), Holder::Other(reused));
        assert_eq!(
            id.presence_near_given(Presence::Running, Some(reused)),
            Presence::Gone
        );
        let rebooted = read_fake(&fake_proc(77, 1_250, 1_700_000_000, "boot-b"), 77).unwrap();
        assert_eq!(holder(id, Some(rebooted)), Holder::Other(rebooted));
        assert_eq!(read_fake(&before, 78), None, "no such process");
    }

    #[test]
    fn the_wall_clock_view_follows_a_step_while_the_start_stays() {
        let start = boot_start("boot-a", 1_250).identity_bits();
        // 100 s after boot, the wall clock reads T; after a one-hour step it reads T + 3600 s.
        let t = 1_700_000_000_000_000;
        let wall = wall_from_boot(start, t, 100_000_000);
        let stepped = wall_from_boot(start, t + 3_600_000_000, 100_000_000);
        assert_eq!(
            stepped - wall,
            3_600_000_000,
            "the display follows the clock"
        );
        assert_eq!(
            wall,
            t - 100_000_000 + 12_500_000,
            "wall clock minus time since boot, plus the start's"
        );
        assert_eq!(
            wall_from_boot(5_000_000, t, 1),
            5_000_000,
            "a value that is already a wall time stays"
        );
    }

    #[test]
    fn a_reused_pid_with_other_ticks_or_another_boot_is_another_process() {
        let id = ProcessId::new(77, boot_start("boot-a", 1_250));
        let reused = boot_start("boot-a", 1_251);
        assert_eq!(holder(id, Some(reused)), Holder::Other(reused));
        assert_eq!(
            id.presence_given(Presence::Running, Some(reused)),
            Presence::Gone
        );
        assert_eq!(
            id.presence_near_given(Presence::Running, Some(reused)),
            Presence::Gone,
            "one tick later is not this start, as it was when the boot time was read per process"
        );
        let rebooted = boot_start("boot-b", 1_250);
        assert_ne!(rebooted, id.started(), "the same tick of another boot");
        assert_eq!(
            id.presence_given(Presence::Running, Some(rebooted)),
            Presence::Gone
        );
        assert!(!id.started().is_near(rebooted));
    }

    /// The real read on Linux gives the boot-relative value: flagged, equal on every read of this process, and its wall-clock
    /// view is in the past and no further back than the boot.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_real_linux_start_is_the_boot_relative_value_and_reads_the_same_every_time() {
        let a = crate::sys::start_time(std::process::id()).expect("this process");
        let b = crate::sys::start_time(std::process::id()).expect("this process");
        assert_eq!(a, b);
        assert_eq!(
            a.identity_bits() & BOOT_FLAG,
            BOOT_FLAG,
            "{a:?} is a boot-relative value"
        );
        let (wall, boot) = crate::sys::clocks_now().expect("the clocks");
        let w = a.wall_micros();
        assert!(
            w <= wall && w + boot >= wall,
            "started {w} µs, now {wall}, up for {boot}"
        );
        assert_eq!(
            crate::sys::boot_salt() & BOOT_FLAG,
            BOOT_FLAG,
            "the salt carries the flag"
        );
        assert_eq!(
            crate::identity::now().identity_bits() & BOOT_FLAG,
            BOOT_FLAG
        );
        assert!(
            a <= crate::identity::now(),
            "this process started before now"
        );
    }

    #[test]
    fn a_start_value_is_boot_relative_flagged_and_bounded() {
        let v = boot_start_micros(boot_salt_of("x"), 250, 100).unwrap();
        assert_eq!(v & BOOT_FLAG, BOOT_FLAG);
        assert_eq!(v & ((1 << BOOT_BITS) - 1), 2_500_000);
        assert_eq!(boot_start_micros(boot_salt_of("x"), 250, 0), None);
        assert_eq!(
            boot_start_micros(0, u64::MAX, 100),
            None,
            "more than 48 bits of microseconds"
        );
        assert_eq!(
            boot_salt_of(""),
            BOOT_FLAG,
            "an unreadable boot id still flags the value"
        );
        assert_eq!(boot_salt_of(" abc\n"), boot_salt_of("abc"));
        assert_ne!(boot_salt_of("abc"), boot_salt_of("abd"));
    }
}
