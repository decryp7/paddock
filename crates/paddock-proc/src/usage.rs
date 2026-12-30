//! Process memory, measured as real memory per OS and never as the resident size (rule 26). Linux lists every thread as a
//! process that reports its process's whole resident size again (a browser with 400 threads would count 400 times over), so
//! thread entries are skipped; browser processes also share large mappings, so on Linux the proportional set size (PSS,
//! from `smaps_rollup`) is used, which divides each page between the processes that map it. On macOS it is the physical
//! footprint (`ri_phys_footprint`, Activity Monitor's "Memory"): the resident size counts pages mimalloc freed but the
//! kernel has not reclaimed (a worker with a 535 MB footprint showed 1,965 MB). On Windows it is the private working set.
//! The resident size is only the fallback for a process whose real memory cannot be read.

use crate::identity::{ProcessId, StartTime};
use crate::sys::Exists;
use crate::tree::{Number, number_by, number_now};
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

/// A CPU time and the start time of the process it was read from, when the OS gave both in one call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuSample {
    /// User + system CPU time in microseconds.
    pub micros: u64,
    /// When the process started, from the same call; `None` when the OS call did not carry it.
    pub started: Option<StartTime>,
    /// Whether the process is stopped (by a signal, App Tamer), from the same call; `None` when the OS call did not say.
    pub stopped: Option<bool>,
    /// The CPU time of the children it has waited for, and theirs, in microseconds, from the same process; `None` where the OS does not
    /// keep it (Windows). It is not in `micros`.
    pub waited_micros: Option<u64>,
    /// The bytes the process has read and written so far (files, and on Linux and Windows pipes and devices too), read right after
    /// the CPU time; `None` when the OS did not say. They never fall while the process lives.
    pub io: Option<IoBytes>,
    /// Its threads, waiting ones too; `None` where another call lists them (Windows) or the OS did not say.
    pub threads: Option<u32>,
}

/// The bytes a process moved.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IoBytes {
    /// Read.
    pub read: u64,
    /// Written.
    pub written: u64,
    /// Moved by calls that are neither (Windows only).
    pub other: u64,
}

impl IoBytes {
    /// Whether a process's count holds those of the children it waited for (Linux adds them when it collects a child).
    pub const HOLDS_WAITED: bool = cfg!(target_os = "linux");

    /// All of them: a progress signal.
    pub fn total(self) -> u64 {
        self.read
            .saturating_add(self.written)
            .saturating_add(self.other)
    }
}

/// `pid -> row` for real processes only.
pub type Table = HashMap<u32, Row>;

/// One real process in a [`Table`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    /// Parent process, if known. Only a pid: the parent may have ended and its pid been handed on (see [`descendants`]).
    pub parent: Option<u32>,
    /// Resident bytes.
    pub rss: u64,
    /// When it started, if the OS said.
    pub started: Option<StartTime>,
}

/// One row of the OS process list, before the thread entries are dropped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProcEntry {
    /// Process or thread id.
    pub pid: u32,
    /// Parent process, if known.
    pub parent: Option<u32>,
    /// Resident bytes.
    pub rss: u64,
    /// When it started, if the OS said.
    pub started: Option<StartTime>,
    /// Linux thread entry (shows up in the list beside the real processes).
    pub is_thread: bool,
}

/// The table of the real processes in `entries`: thread entries are skipped.
pub fn table_from(entries: impl IntoIterator<Item = ProcEntry>) -> Table {
    entries
        .into_iter()
        .filter(|e| !e.is_thread)
        .map(|e| {
            (
                e.pid,
                Row {
                    parent: e.parent,
                    rss: e.rss,
                    started: e.started,
                },
            )
        })
        .collect()
}

/// An empty sysinfo `System` to refresh process data into. Since sysinfo 0.40 the constructor can fail (a platform whose
/// process table cannot be opened); that is logged (once per process, the failure is permanent) and the caller answers
/// "unknown" instead of panicking. `make` is `System::new`; tests give a constructor that fails.
pub(crate) fn new_system_with(
    make: impl FnOnce() -> Result<System, sysinfo::Error>,
) -> Option<System> {
    static WARNED: AtomicBool = AtomicBool::new(false);
    new_system_with_flag(make, &WARNED).0
}

/// [`new_system_with`] over an explicit once-flag, also saying whether this call logged the failure (only the first failure
/// on `warned` does). The process uses one static flag; a test gives its own so the order of tests cannot matter.
pub(crate) fn new_system_with_flag(
    make: impl FnOnce() -> Result<System, sysinfo::Error>,
    warned: &AtomicBool,
) -> (Option<System>, bool) {
    let mut logged = false;
    let sys = match make() {
        Ok(sys) => Some(sys),
        Err(why) => {
            if first_time(warned) {
                logged = true;
                log::warn!(
                    "the OS process table is unavailable (sysinfo): {why}; the answer is unknown (logged once)"
                );
            }
            None
        }
    };
    (sys, logged)
}

/// True for the first call on `flag` only: a permanent failure is logged once, not on every call of a tick loop.
pub(crate) fn first_time(flag: &AtomicBool) -> bool {
    !flag.swap(true, Ordering::Relaxed)
}

/// A look at the OS process table: parents, start times and resident memory only (command lines, environments and
/// working folders are slow to read on Windows and nothing here needs them).
pub fn snapshot() -> Table {
    snapshot_with(System::new)
}

thread_local! {
    static TABLE_READS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Counts one read of the whole process table (a snapshot, the names for a log line, [`crate::own::look`]).
pub(crate) fn note_table_read() {
    TABLE_READS.with(|n| n.set(n.get() + 1));
}

/// How many times this thread has read the whole process table, for budget tests (ER-20: N members of a scope cost a fixed
/// number of reads, not N). Of one thread, so that a test never counts what another test of the same process reads.
pub fn table_reads() -> u64 {
    TABLE_READS.with(std::cell::Cell::get)
}

/// [`snapshot`] over a constructor; an empty table when it fails.
pub(crate) fn snapshot_with(make: impl FnOnce() -> Result<System, sysinfo::Error>) -> Table {
    note_table_read();
    let Some(mut sys) = new_system_with(make) else {
        return Table::default();
    };
    let listed_at = listing_started();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing().with_memory(),
    );
    table_of_listing(listed_at, sys.processes().values().map(Listed::of))
}

/// The process table, and after it a look at `what` of every process. In this order, a pid that is handed on between the two keeps the identity
/// of the process that had it first. `None`: not known, because one of the two could not be read; this process at least is in both.
pub(crate) fn read_with(
    make: impl Fn() -> Result<System, sysinfo::Error>,
    what: ProcessRefreshKind,
) -> Option<(Table, System)> {
    let table = snapshot_with(&make);
    let mut sys = new_system_with(&make)?;
    sys.refresh_processes_specifics(ProcessesToUpdate::All, true, what);
    (!table.is_empty() && !sys.processes().is_empty()).then_some((table, sys))
}

/// The time to read just before a caller reads a process list itself (its own sysinfo `System`), for
/// [`table_of_listing`]: a process that started before it was in the list.
pub fn listing_started() -> StartTime {
    crate::sys::listing_clock()
}

/// The [`Table`] of a process list the caller read itself, between [`listing_started`] (`listed_at`) and this call: each
/// process's start time is read once now and paired with its listed parent as [`snapshot`] does, so a parent link and an
/// identity always describe one process (a pid handed on after the list is unknown, never a stranger with the old parent).
/// One bulk call per list; thread entries are skipped.
pub fn table_of_listing(listed_at: StartTime, listed: impl IntoIterator<Item = Listed>) -> Table {
    table_from(
        listed
            .into_iter()
            .map(|l| entry_of(l, crate::sys::look(l.pid), listed_at)),
    )
}

/// One process as the OS list showed it, before its identity is read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Listed {
    /// Process or thread id.
    pub pid: u32,
    /// The parent pid the list gave.
    pub parent: Option<u32>,
    /// Resident bytes.
    pub rss: u64,
    /// Linux thread entry.
    pub is_thread: bool,
}

impl Listed {
    /// The row of a process in a refreshed sysinfo list (its memory read with it, or 0). Its parent pid is only a number: give
    /// the rows to [`table_of_listing`] and ask [`parent_of`] or [`descendants`], never follow it directly (ADR 0033).
    #[expect(
        clippy::disallowed_methods,
        reason = "the one reader of sysinfo's parent pid: it goes into a table, where parent_of judges it"
    )]
    pub fn of(p: &sysinfo::Process) -> Listed {
        Listed {
            pid: p.pid().as_u32(),
            parent: p.parent().map(Pid::as_u32),
            rss: p.memory(),
            is_thread: p.thread_kind().is_some(),
        }
    }
}

/// What one read of a single process gave, after the list: when the process that holds the pid now started, and its parent
/// pid when the same read carries it (Linux `/proc/<pid>/stat`); `None` where it does not (Windows, macOS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Look {
    /// When the process that holds the pid now started.
    pub started: StartTime,
    /// Its parent pid from the same read, or `None` when the read did not carry it.
    pub parent: Option<Option<u32>>,
}

/// The table entry of a listed process. Its parent link and its identity must describe one process: the list is read first
/// and each start time after, and a pid the list showed may since have been handed on (Windows does so at once). The pair
/// sysinfo's parent and a later start time would then name a stranger as a child of the listed parent, and a tree walk would
/// end it (run 8674). So the parent comes from the read that gave the start time where that read carries one; otherwise the
/// start time counts only if the process started before the list was read (`listed_at`, on [`crate::sys::listing_clock`]):
/// such a process held the pid when it was listed, so the listed parent is its own. A later start is unknown, which no tree
/// walk counts (a child born while the list was read is missed, never a stranger taken).
pub(crate) fn entry_of(listed: Listed, look: Option<Look>, listed_at: StartTime) -> ProcEntry {
    let (parent, started) = match look {
        None => (listed.parent, None),
        Some(Look {
            started,
            parent: Some(parent),
        }) => (parent, Some(started)),
        Some(Look {
            started,
            parent: None,
        }) => (listed.parent, (started < listed_at).then_some(started)),
    };
    ProcEntry {
        pid: listed.pid,
        parent,
        rss: listed.rss,
        started,
        is_thread: listed.is_thread,
    }
}

/// The parent of `pid` in `table` when the link is sound: both processes are in the table with known start times and
/// the child started no earlier than the parent. A parent pid is only a number: on Windows it outlives its process, so a
/// process whose parent ended names whatever holds that pid now, and that process's "children" would be strangers (an
/// orphaned compiler server and everything it runs taken for a runner's job, CI run 8694). The same rule as
/// [`descendants`], for a caller that walks or asks about direct children itself.
pub fn parent_of(table: &Table, pid: u32) -> Option<u32> {
    let row = table.get(&pid)?;
    let parent = row.parent.filter(|&p| p != pid)?;
    let started = row.started?;
    let parent_started = table.get(&parent)?.started?;
    follows(started, parent_started).then_some(parent)
}

/// Whether a process that started at `child` can be the child of one that started at `parent`: not before it (equal is
/// allowed, Windows stamps both with one coarse clock tick).
fn follows(child: StartTime, parent: StartTime) -> bool {
    child >= parent
}

/// The process in `table` with this pid, by identity.
pub fn identity(table: &Table, pid: u32) -> Option<ProcessId> {
    table.get(&pid)?.started.map(|s| ProcessId::new(pid, s))
}

/// Every process below `root` (not including it), in no particular order. A parent link is only a pid, so a process
/// counts as a child only if it started no earlier than its parent: a process whose parent ended has a parent pid that
/// may since name a newer, unrelated process (Windows hands pids on at once), and that process's "children" would be
/// strangers. When `root` itself is gone and its pid names a newer process, only the processes that started between
/// the two are `root`'s (orphans on Windows keep their parent pid). A process whose start time is unknown is not counted.
///
/// `None`: not known. The table is empty, or a child names `root`'s pid and who holds that now can't be read: it may be a stranger's
/// child (rule 53). A table that doesn't say who holds the pid isn't enough for that; the system is asked then, after the table was read: if
/// `root` still holds it, it held it all along.
///
/// "Known" has three gaps, all for a `root` that has ended:
/// - On every system, when nobody holds the pid at the question: a stranger got it in between, started a child, was in the table without a
///   start time or not at all, and ended before the question. His child counts as `root`'s.
/// - On Windows an orphan keeps the pid of its parent for good. So that stranger may have ended at any time since `root` did.
/// - On Windows, whether or not somebody holds the pid at the question: when the pid was given out twice, the table shows only the last
///   holder, and the children of the one between count as `root`'s.
///
/// The list can also be too short: nobody is found below a descendant that has ended or whose start time is unknown.
///
/// A child that this process has not collected has none of the three, because its pid is not given out again. On Windows an open handle does
/// the same after that too: a [`crate::Supervised`] child has one, and the program of a [`crate::run_bounded`]. Open for whoever holds
/// nothing, or no longer: [`crate::run_waited`] after it has read the status, and every caller of [`crate::kill_tree`] that only has the
/// identity.
pub fn descendants(table: &Table, root: ProcessId) -> Option<Vec<ProcessId>> {
    descendants_by(table, root, false, &number_now)
}

/// [`descendants`] with `ask` for whose the pid of `root` is when the table doesn't say it. `uncollected`: `root` is a child of this process
/// that isn't reaped, so nobody else can have its pid.
pub(crate) fn descendants_by(
    table: &Table,
    root: ProcessId,
    uncollected: bool,
    ask: &dyn Fn(ProcessId) -> (Number, Option<ProcessId>),
) -> Option<Vec<ProcessId>> {
    if table.is_empty() {
        return None;
    }
    let mut children: HashMap<u32, Vec<ProcessId>> = HashMap::new();
    for (&pid, row) in table {
        if let (Some(p), Some(s)) = (row.parent, row.started)
            && pid != p
        {
            children.entry(p).or_default().push(ProcessId::new(pid, s));
        }
    }
    let pid = root.pid();
    let named = children
        .get(&pid)
        .is_some_and(|kids| kids.iter().any(|k| follows(k.started(), root.started())));
    // The root's children end where a newer holder of its pid began.
    let root_until = if named && !uncollected {
        let (number, holder) = match table.get(&pid).and_then(|r| r.started) {
            Some(shown) => number_by(root, &|_| Some(shown), &|_| Exists::Yes),
            None => ask(root),
        };
        match number {
            Number::Its => None,
            Number::Others => holder.map(ProcessId::started),
            Number::NotKnown => return None,
        }
    } else {
        None
    };
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::from([root.pid()]);
    let mut frontier = vec![(root, root_until)];
    while let Some((p, until)) = frontier.pop() {
        for &kid in children.get(&p.pid()).into_iter().flatten() {
            let after_parent = follows(kid.started(), p.started());
            let before_successor = until.is_none_or(|u| kid.started() < u);
            if after_parent && before_successor && seen.insert(kid.pid()) {
                out.push(kid);
                frontier.push((kid, None));
            }
        }
    }
    Some(out)
}

/// Memory of `root` and its descendants, in bytes; `better` may give a process a more exact figure than its resident
/// size (its PSS), a process it returns `None` for counts by resident size.
pub fn tree_memory_with(table: &Table, root: u32, better: impl Fn(u32) -> Option<u64>) -> u64 {
    let Some(id) = identity(table, root) else {
        // Gone, or its start time is unknown: only its own figure.
        return table
            .get(&root)
            .map_or(0, |r| better(root).unwrap_or(r.rss));
    };
    std::iter::once(root)
        .chain(
            // Never "not known": `id` was read from this table, so the table says who holds the pid.
            descendants(table, id)
                .into_iter()
                .flatten()
                .map(ProcessId::pid),
        )
        .filter_map(|p| better(p).or_else(|| table.get(&p).map(|e| e.rss)))
        .fold(0u64, u64::saturating_add)
}

/// The proportional set size in bytes from the text of `smaps_rollup` (the `Pss:` line, in kB).
pub fn parse_pss(smaps_rollup: &str) -> Option<u64> {
    let line = smaps_rollup.lines().find_map(|l| l.strip_prefix("Pss:"))?;
    let kb: u64 = line.trim().strip_suffix("kB")?.trim().parse().ok()?;
    kb.checked_mul(1024)
}

/// The CPU time in microseconds from the text of a Linux `/proc/<pid>/stat`: `utime` + `stime` (fields 14 and 15, counted
/// after the last `)` because the name may hold spaces and parentheses) over `hz` ticks a second. `None` when malformed.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn cpu_micros_from_stat(stat: &str, hz: u64) -> Option<u64> {
    ticks_from_stat(stat, 11, hz)
}

/// The CPU time of the waited-for children from the same text: `cutime` + `cstime` (fields 16 and 17).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn waited_micros_from_stat(stat: &str, hz: u64) -> Option<u64> {
    ticks_from_stat(stat, 13, hz)
}

/// The number of threads from the same text (field 20). `None` too when nothing follows it: a text that was cut there holds only the first
/// digits.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(crate) fn threads_from_stat(stat: &str) -> Option<u32> {
    let rest = &stat[stat.rfind(')')? + 1..];
    let mut fields = rest.split_ascii_whitespace().skip(17);
    let threads = fields.next()?;
    fields.next()?;
    threads.parse().ok()
}

/// Two tick counts next to each other, `skip` fields after the state, in microseconds.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn ticks_from_stat(stat: &str, skip: usize, hz: u64) -> Option<u64> {
    let rest = &stat[stat.rfind(')')? + 1..];
    let mut f = rest.split_ascii_whitespace().skip(skip);
    let user: u64 = f.next()?.parse().ok()?;
    let system: u64 = f.next()?.parse().ok()?;
    user.checked_add(system)?
        .checked_mul(1_000_000)?
        .checked_div(hz)
}

/// Mach absolute time units to microseconds with the timebase `numer / denom` (nanoseconds per unit).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn mach_to_micros(units: u64, numer: u32, denom: u32) -> u64 {
    u64::try_from(u128::from(units) * u128::from(numer) / u128::from(denom.max(1)) / 1000)
        .unwrap_or(u64::MAX)
}

/// The PSS of `pid` read from `<proc_root>/<pid>/smaps_rollup` (`/proc` on Linux; a folder of fixtures in tests).
/// `None`: not known, because the process is gone or belongs to another user.
pub fn read_pss(proc_root: &Path, pid: u32) -> Option<u64> {
    // conformance: dropped-error — `None` says "not known"; the system refuses this file for every process of another user, in each look
    parse_pss(&std::fs::read_to_string(proc_root.join(pid.to_string()).join("smaps_rollup")).ok()?)
}

/// What the system says of the memory that a process holds for itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) enum OwnMemory {
    /// So many bytes.
    Bytes(u64),
    /// It has ended, or there is no such process: nothing else has to be asked.
    Ended,
    /// The system didn't say it.
    NotRead,
}

impl From<Option<u64>> for OwnMemory {
    fn from(read: Option<u64>) -> OwnMemory {
        read.map_or(OwnMemory::NotRead, OwnMemory::Bytes)
    }
}

/// The memory to take for a process: what it holds for itself, else its resident size, never 0. A program that has ended is listed until it is
/// collected, with a size of 0; that is no reading, because whatever runs holds some. The resident size of one that is known to have ended isn't
/// asked: while it ends, that is all it ever shared with others too.
fn memory_from(own: OwnMemory, resident: impl FnOnce() -> Option<u64>) -> Option<u64> {
    match own {
        OwnMemory::Bytes(bytes) if bytes > 0 => Some(bytes),
        OwnMemory::Bytes(_) | OwnMemory::NotRead => resident().filter(|bytes| *bytes > 0),
        OwnMemory::Ended => None,
    }
}

#[cfg(target_os = "linux")]
fn proportional(pid: u32) -> OwnMemory {
    read_pss(Path::new("/proc"), pid).into()
}

#[cfg(target_os = "macos")]
fn proportional(pid: u32) -> OwnMemory {
    crate::sys::phys_footprint(pid).into()
}

#[cfg(windows)]
fn proportional(pid: u32) -> OwnMemory {
    crate::sys::private_working_set(pid)
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn proportional(_pid: u32) -> OwnMemory {
    OwnMemory::NotRead
}

/// Where the figures of a process come from. A watcher tick asks only [`ProcessSource::memory`] and
/// [`ProcessSource::children`], which read one pid each; [`ProcessSource::table`] reads the whole machine's process list
/// and belongs to one-off work (ending a tree, leak checks), never to a per-tick path (ADR 0024 rule 4).
pub trait ProcessSource {
    /// What `pid` really uses (see [`process_memory`]), never 0; `None` when there is no such process, when it has ended and only waits to be
    /// collected, or when it cannot be read.
    fn memory(&self, pid: u32) -> Option<u64>;
    /// The raw listing of the pids that name `pid` as their parent. Only a hint: a parent pid is just a number, and on Windows it
    /// outlives its process, so the list can hold the orphans of an earlier holder of the pid (ADR 0033; CI runs 6603, 7448, 9168).
    /// Implementors supply it; nobody calls it but [`ProcessSource::children`], which keeps the children by identity. A Clippy ban
    /// (`crates/clippy.toml`) refuses any other call, and `a_raw_listing_is_what_the_clippy_ban_catches` is its positive control.
    #[doc(hidden)]
    fn listed_children(&self, pid: u32) -> Vec<u32>;
    /// When the process that holds `pid` now started; `None` when there is none (ADR 0033: a walk follows a parent link
    /// only to a child that started no earlier than its parent).
    fn started(&self, pid: u32) -> Option<StartTime>;
    /// The CPU time (user + system) `pid` has used so far, with the start time of the process it was read from, taken in
    /// the same call where the OS gives both (rule 53: a reading is only that process's if the identity came with it, not
    /// from a look before or after). `None` when there is no such process or the OS did not say. Reads that pid only (a
    /// start judge reads it every beat: ADR 0031 section 4, about 0.1% of a core).
    fn cpu_sample(&self, _pid: u32) -> Option<CpuSample> {
        None
    }
    /// [`ProcessSource::cpu_sample`]'s CPU time in microseconds, without the identity.
    fn cpu_micros(&self, pid: u32) -> Option<u64> {
        self.cpu_sample(pid).map(|s| s.micros)
    }
    /// The whole process table (every process of the machine: the expensive read).
    fn table(&self) -> Table;
    /// The latest start time a child listed by [`ProcessSource::children`] may have: the time of the scan its listing came
    /// from, when the listing is a scan taken earlier in the walk (Windows without a job). A pid in that scan that names a
    /// process started after it was handed on since and is not the scanned child. `None` (the default) for a live listing.
    fn listed_by(&self) -> Option<StartTime> {
        None
    }
    /// The direct children of `parent`, by identity (ADR 0033): empty when the pid now names another process than `parent`; a listed
    /// pid whose process is gone, started before `parent`, or started after the scan that listed it ([`ProcessSource::listed_by`])
    /// is a stranger's and is left out. The one listing the tree walk and every caller use.
    fn children(&self, parent: ProcessId) -> Vec<ProcessId> {
        #[expect(
            clippy::disallowed_methods,
            reason = "the one filter over the raw listing: every other caller goes through children"
        )]
        let listed = self.listed_children(parent.pid());
        // The listing is of whoever holds the pid now: if that is no longer `parent`, the children are a stranger's.
        if self.started(parent.pid()) != Some(parent.started()) {
            return Vec::new();
        }
        let listed_by = self.listed_by();
        listed
            .into_iter()
            .filter_map(|kid| {
                let started = self.started(kid).filter(|s| {
                    follows(*s, parent.started()) && listed_by.is_none_or(|t| *s <= t)
                })?;
                Some(ProcessId::new(kid, started))
            })
            .collect()
    }
}

/// The operating system as a [`ProcessSource`]. Make one per tree walk ([`tree_memory`] does): on a platform that cannot
/// list the children of one pid it scans the machine's process list at most once, lazily, and shares that scan between
/// the nodes of the walk.
#[derive(Debug)]
pub struct OsSource {
    scan: LazyScan,
    /// Lists the children of one pid where the platform can (`None`: it cannot).
    list: fn(u32) -> Option<Vec<u32>>,
    /// Scans the machine for the fallback; a seam for tests.
    scan_with: fn() -> Table,
}

impl Default for OsSource {
    fn default() -> OsSource {
        OsSource {
            scan: LazyScan::default(),
            list: children_of,
            scan_with: scan_table,
        }
    }
}

/// The process list scanned on first use, for the platforms without a children-of-one-pid call.
#[derive(Debug, Default)]
struct LazyScan(std::cell::OnceCell<(Table, StartTime)>);

impl LazyScan {
    /// The children of `pid` from the scan, which `scan` makes the first time only.
    fn children(&self, pid: u32, scan: impl FnOnce() -> Table) -> Vec<u32> {
        direct_children(
            &self.0.get_or_init(|| (scan(), crate::identity::now())).0,
            pid,
        )
    }

    /// When the scan was taken (just after it), if it was.
    fn taken(&self) -> Option<StartTime> {
        self.0.get().map(|s| s.1)
    }
}

/// The parents of every process, for the fallback scan: on Windows a light id snapshot (no memory is read), elsewhere the
/// ordinary table.
fn scan_table() -> Table {
    #[cfg(windows)]
    if let Some(list) = crate::sys::process_parents() {
        return list
            .into_iter()
            .map(|(pid, parent)| {
                let row = Row {
                    parent: Some(parent),
                    rss: 0,
                    started: None,
                };
                (pid, row)
            })
            .collect();
    }
    snapshot()
}

impl ProcessSource for OsSource {
    fn memory(&self, pid: u32) -> Option<u64> {
        memory_from(proportional(pid), || resident(pid))
    }

    fn listed_children(&self, pid: u32) -> Vec<u32> {
        children_or_scan((self.list)(pid), || self.scan.children(pid, self.scan_with))
    }

    fn started(&self, pid: u32) -> Option<StartTime> {
        crate::sys::start_time(pid)
    }

    fn cpu_sample(&self, pid: u32) -> Option<CpuSample> {
        crate::sys::cpu_sample(pid)
    }

    fn table(&self) -> Table {
        snapshot()
    }

    fn listed_by(&self) -> Option<StartTime> {
        self.scan.taken()
    }
}

/// `listed` when the platform can list the children of one pid; otherwise `scanned` (the fallback only).
fn children_or_scan(listed: Option<Vec<u32>>, scanned: impl FnOnce() -> Vec<u32>) -> Vec<u32> {
    listed.unwrap_or_else(scanned)
}

fn direct_children(table: &Table, pid: u32) -> Vec<u32> {
    table
        .iter()
        .filter(|(kid, row)| **kid != pid && row.parent == Some(pid))
        .map(|(kid, _)| *kid)
        .collect()
}

/// The resident size of one process (the last resort when its real memory cannot be read), from a refresh of that pid
/// only; `None` when it is gone or is a thread entry.
fn resident(pid: u32) -> Option<u64> {
    resident_with(pid, System::new)
}

/// [`resident`] over a constructor; `None` when it fails.
fn resident_with(pid: u32, make: impl FnOnce() -> Result<System, sysinfo::Error>) -> Option<u64> {
    let id = Pid::from_u32(pid);
    let mut sys = new_system_with(make)?;
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[id]),
        true,
        ProcessRefreshKind::nothing().with_memory(),
    );
    sys.process(id)
        .filter(|p| p.thread_kind().is_none())
        .map(sysinfo::Process::memory)
}

/// The most processes one tree walk visits (a parent cycle or a fork bomb cannot keep a watcher busy).
pub const MAX_TREE: usize = 4096;

/// Memory of `root` and everything below it, reading one pid at a time through `source` and never its whole table. By
/// identity (ADR 0033): a root whose pid now names another process counts nothing; a child counts only if it started no
/// earlier than its parent, and a parent's children count only if the parent still held its pid after they were listed.
pub fn tree_memory_from(source: &impl ProcessSource, root: ProcessId) -> u64 {
    // One whose memory cannot be read adds nothing, and hides nobody below it: that it runs is asked by its identity.
    tree_fold(source, root, |p, _| Some(source.memory(p).unwrap_or(0))).unwrap_or(0)
}

/// The CPU time (user + system) of `root` and everything below it, reading one pid at a time through `source` and never
/// its whole table, by identity like [`tree_memory_from`]: each reading carries the start time of the process it came from
/// when the OS gives it in the same call, and a reading whose start differs from the one expected counts nothing. `None`
/// when `root` is gone or the OS did not report its time. A child whose time cannot be read counts nothing.
///
/// The sum grows while the tree runs, but it can also fall: a child that exits takes its time out of the sum. Two readings
/// therefore tell that the tree ran in between only when the second is larger; an equal or smaller one says nothing more
/// (the start judge counts it as no growth). Load does not change the sum (a starved process uses none, a busy one does).
pub fn tree_cpu_time_from(
    source: &impl ProcessSource,
    root: ProcessId,
) -> Option<std::time::Duration> {
    tree_fold(source, root, |p, expected| {
        source
            .cpu_sample(p)
            .filter(|s| s.started.is_none_or(|t| t == expected))
            .map(|s| s.micros)
    })
    .map(std::time::Duration::from_micros)
}

/// What a process tree has done so far, as a hang detector reads it (user decision 699): its CPU time and the bytes it read and wrote.
/// Two readings that differ in either mean the tree moved in between; memory is not progress and is not part of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Progress {
    /// User + system CPU time of the tree, microseconds.
    pub cpu_micros: u64,
    /// Bytes the tree read and wrote (see [`CpuSample::io`]); a process the OS gives no count for adds 0.
    pub io_bytes: u64,
}

/// A reading a tree walk adds up, saturating (a sum never wraps).
trait Saturating: Copy {
    fn plus(self, other: Self) -> Self;
}

impl Saturating for u64 {
    fn plus(self, other: u64) -> u64 {
        self.saturating_add(other)
    }
}

impl Saturating for Progress {
    fn plus(self, o: Progress) -> Progress {
        Progress {
            cpu_micros: self.cpu_micros.saturating_add(o.cpu_micros),
            io_bytes: self.io_bytes.saturating_add(o.io_bytes),
        }
    }
}

impl From<u64> for Progress {
    /// A CPU time alone (a reading with no I/O count).
    fn from(cpu_micros: u64) -> Progress {
        Progress {
            cpu_micros,
            io_bytes: 0,
        }
    }
}

/// The [`Progress`] of `root` and everything below it, by identity like [`tree_cpu_time_from`], in one walk. `None` when `root` is
/// gone or the OS did not report its time.
pub fn tree_progress_from(source: &impl ProcessSource, root: ProcessId) -> Option<Progress> {
    tree_fold(source, root, |p, expected| {
        source
            .cpu_sample(p)
            .filter(|s| s.started.is_none_or(|t| t == expected))
            .map(|s| Progress {
                cpu_micros: s.micros,
                io_bytes: s.io.map_or(0, IoBytes::total),
            })
    })
}

/// The progress of the tree at `root` on this OS: the one reading every hang detector uses (user decision 699; `run --stall`,
/// [`crate::run_bounded`] with [`crate::Limits::stall`]). Reads the pids of the tree only.
pub fn tree_progress(root: ProcessId) -> Option<Progress> {
    tree_progress_from(&OsSource::default(), root)
}

/// Adds `read(pid, expected start)` over `root` and its descendants (the walk of [`tree_memory_from`]); `None` when the root is not that
/// process any more or `read` has nothing for it.
fn tree_fold<T: Saturating>(
    source: &impl ProcessSource,
    root: ProcessId,
    read: impl Fn(u32, StartTime) -> Option<T>,
) -> Option<T> {
    if source.started(root.pid()) != Some(root.started()) {
        return None;
    }
    let mut total = read(root.pid(), root.started())?;
    let mut seen = std::collections::HashSet::from([root.pid()]);
    let mut frontier = vec![root];
    while let Some(p) = frontier.pop() {
        for kid in source.children(p) {
            if seen.len() >= MAX_TREE {
                return Some(total);
            }
            if !seen.insert(kid.pid()) {
                continue;
            }
            // `children` left out a child that is gone, older than its parent, or younger than the scan that listed it.
            if let Some(m) = read(kid.pid(), kid.started()) {
                total = total.plus(m);
                frontier.push(kid);
            }
        }
    }
    Some(total)
}

/// What `pid` really uses, in bytes: PSS on Linux, the physical footprint on macOS, the private working set on Windows (the
/// resident size if that cannot be read). `None` when there is no such process, when it has ended and only waits to be collected, and for a
/// thread id. Reads that pid only.
pub fn process_memory(pid: u32) -> Option<u64> {
    OsSource::default().memory(pid)
}

/// The memory of the tree at `root` (see [`process_memory`]), 0 when it is gone. Reads the pids of the tree only; the
/// children of each come from the OS per pid (`proc_listchildpids` on macOS, `/proc/<pid>/task/*/children` on Linux). Windows
/// has no per-parent call: one snapshot of the machine's process and thread list (ids and parents only) is taken for the
/// whole walk. A supervised child on Windows is measured through its job object instead ([`tree_memory_of`]), with no scan.
pub fn tree_memory(root: u32) -> u64 {
    ProcessId::of(root).map_or(0, |id| tree_memory_from(&OsSource::default(), id))
}

/// The CPU time of the tree at `root` (see [`tree_cpu_time_from`]) on this OS, reading the pids of the tree only.
pub fn tree_cpu_time(root: ProcessId) -> Option<std::time::Duration> {
    tree_cpu_time_from(&OsSource::default(), root)
}

/// The CPU time of the listed processes (a job object's members), `None` when none could be read.
pub fn tree_cpu_time_of(source: &impl ProcessSource, pids: &[u32]) -> Option<std::time::Duration> {
    let mut any = false;
    let sum = pids
        .iter()
        .filter_map(|&p| source.cpu_sample(p).map(|s| s.micros))
        .inspect(|_| any = true)
        .fold(0u64, u64::saturating_add);
    any.then(|| std::time::Duration::from_micros(sum))
}

/// Memory of the listed processes (a job object's members), 0 for those gone.
pub fn tree_memory_of(source: &impl ProcessSource, pids: &[u32]) -> u64 {
    pids.iter()
        .take(MAX_TREE)
        .filter_map(|p| source.memory(*p))
        .fold(0, u64::saturating_add)
}

/// The direct children of `pid` read for that pid only, `None` when the platform has no such call.
#[cfg(target_os = "macos")]
fn children_of(pid: u32) -> Option<Vec<u32>> {
    crate::sys::child_pids(pid)
}

#[cfg(target_os = "linux")]
fn children_of(pid: u32) -> Option<Vec<u32>> {
    read_children(Path::new("/proc"), pid)
}

#[cfg(windows)]
fn children_of(_pid: u32) -> Option<Vec<u32>> {
    None
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn children_of(_pid: u32) -> Option<Vec<u32>> {
    None
}

/// The children of `pid` from `<proc_root>/<pid>/task/<tid>/children` (every thread lists the children it forked).
/// `Some(empty)` when the process is gone. `None`: not known, and the whole process list has to say it. The kernel has no `children` files
/// (CONFIG_PROC_CHILDREN off), or a part of them cannot be read.
pub fn read_children(proc_root: &Path, pid: u32) -> Option<Vec<u32>> {
    use paddock_env::{There, there};
    let tasks = match there(std::fs::read_dir(
        proc_root.join(pid.to_string()).join("task"),
    )) {
        There::Yes(tasks) => tasks,
        There::No => return Some(Vec::new()),
        There::NotKnown(_) => return None,
    };
    let mut kids = Vec::new();
    for task in tasks {
        let task = match there(task) {
            There::Yes(task) => task.path(),
            // The process ended while it was listed.
            There::No => continue,
            There::NotKnown(_) => return None,
        };
        match std::fs::read_to_string(task.join("children")) {
            Ok(text) => {
                for kid in text.split_whitespace() {
                    kids.push(kid.parse().ok()?);
                }
            }
            // conformance: dropped-error — a thread that ended meanwhile has no list. The error does not say that by its kind (it can be ESRCH), so the thread is looked at
            Err(_) => match there(task.metadata()) {
                There::No => {}
                There::Yes(_) | There::NotKnown(_) => return None,
            },
        }
    }
    Some(kids)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The real OS reader against a process started here: a busy loop's CPU time grows, an idle one's does not move much,
    /// and a gone process has none (this runs on macOS and Linux; Windows is checked by its CI run).
    #[cfg(unix)]
    #[test]
    fn the_os_reads_the_cpu_time_of_a_busy_child_and_of_its_tree() {
        let mut cmd = crate::command("sh");
        cmd.args(["-c", "n=0; while [ $n -lt 100000000 ]; do n=$((n+1)); done"]);
        let mut child = crate::Supervised::spawn(cmd).expect("a busy child");
        let id = child.process().expect("its identity");
        let os = OsSource::default();
        let sample = os.cpu_sample(id.pid()).expect("the OS reports a sample");
        assert_eq!(
            sample.started,
            Some(id.started()),
            "the reading carries the process's own start time"
        );
        let first = os.cpu_micros(id.pid()).expect("the OS reports a CPU time");
        let t = std::time::Instant::now();
        // Busy until the OS has charged some CPU (a condition, not a sleep); bounded only as a safety net.
        while os
            .cpu_micros(id.pid())
            .is_some_and(|now| now <= first + 20_000)
            && t.elapsed() < std::time::Duration::from_secs(60)
        {
            std::thread::yield_now();
        }
        let later = os.cpu_micros(id.pid()).expect("still reported");
        assert!(later > first + 20_000, "{first} -> {later}");
        let tree = tree_cpu_time_from(&os, id).expect("the tree's time");
        assert!(
            tree.as_micros() >= u128::from(later),
            "the tree includes the root"
        );
        drop(child.kill());
        assert_eq!(os.cpu_micros(u32::MAX - 1), None, "no such process");
    }

    #[test]
    fn cpu_time_is_read_from_the_stat_line_after_the_last_parenthesis() {
        let stat = "1234 (a (weird) name) S 1 1234 1234 0 -1 4194560 100 0 0 0 5 3 0 0 20 0 1 0 98765 1000000 50";
        assert_eq!(
            cpu_micros_from_stat(stat, 100),
            Some(80_000),
            "5 + 3 ticks at 100 Hz"
        );
        assert_eq!(cpu_micros_from_stat("1 (x) S 1 2", 100), None);
        assert_eq!(cpu_micros_from_stat("no parenthesis", 100), None);
        assert_eq!(
            cpu_micros_from_stat("1 (x) S 1 1 1 0 -1 0 0 0 0 0 a 3", 100),
            None
        );
        assert_eq!(cpu_micros_from_stat(stat, 0), None, "no division by zero");
        let huge = "1 (x) S 1 1 1 0 -1 0 0 0 0 0 18446744073709551615 1";
        assert_eq!(cpu_micros_from_stat(huge, 100), None, "no overflow");
    }

    #[test]
    fn mach_units_convert_with_the_timebase() {
        assert_eq!(
            mach_to_micros(24_000_000, 125, 3),
            1_000_000,
            "Apple silicon: 125/3 ns per unit"
        );
        assert_eq!(mach_to_micros(5_000, 1, 1), 5);
        assert_eq!(mach_to_micros(u64::MAX, u32::MAX, 1), u64::MAX);
        assert_eq!(
            mach_to_micros(1_000, 1, 0),
            1,
            "a zero denominator is not divided by"
        );
    }

    /// A tree 1 -> 2 -> 3 whose members used 10, 20 and 30 ms; every read is counted. `mute`: the OS says nothing.
    /// `child_start`: the start time process 2's readings carry (`None`: none), as when its pid was handed on.
    struct Fake {
        reads: std::cell::Cell<u32>,
        tables: std::cell::Cell<u32>,
        mute: bool,
        child_start: Option<StartTime>,
    }
    impl Fake {
        fn new() -> Fake {
            Fake {
                reads: 0.into(),
                tables: 0.into(),
                mute: false,
                child_start: Some(StartTime::from_micros(2)),
            }
        }
    }
    impl ProcessSource for Fake {
        fn memory(&self, pid: u32) -> Option<u64> {
            Some(u64::from(pid))
        }
        fn listed_children(&self, pid: u32) -> Vec<u32> {
            match pid {
                1 => vec![2],
                2 => vec![3],
                _ => vec![],
            }
        }
        fn started(&self, pid: u32) -> Option<StartTime> {
            (1..=3)
                .contains(&pid)
                .then(|| StartTime::from_micros(u64::from(pid)))
        }
        fn cpu_sample(&self, pid: u32) -> Option<CpuSample> {
            self.reads.set(self.reads.get() + 1);
            if self.mute || !(1..=3).contains(&pid) {
                return None;
            }
            let started = if pid == 2 {
                self.child_start
            } else {
                self.started(pid)
            };
            Some(CpuSample {
                micros: u64::from(pid) * 10_000,
                started,
                stopped: None,
                waited_micros: None,
                io: Some(IoBytes {
                    read: u64::from(pid),
                    ..IoBytes::default()
                }),
                threads: None,
            })
        }
        fn table(&self) -> Table {
            self.tables.set(self.tables.get() + 1);
            Table::new()
        }
    }

    #[test]
    fn tree_cpu_time_sums_the_tree_one_pid_at_a_time_and_by_identity() {
        let src = Fake::new();
        let root = ProcessId::new(1, StartTime::from_micros(1));
        assert_eq!(
            tree_cpu_time_from(&src, root),
            Some(std::time::Duration::from_millis(60))
        );
        assert_eq!(src.reads.get(), 3, "one read per process of the tree");
        assert_eq!(src.tables.get(), 0, "never the whole table");
        let other = ProcessId::new(1, StartTime::from_micros(99));
        assert_eq!(
            tree_cpu_time_from(&src, other),
            None,
            "a pid held by someone else is not that process"
        );
        let gone = ProcessId::new(7, StartTime::from_micros(7));
        assert_eq!(tree_cpu_time_from(&src, gone), None);
        // The fake's other answers, which the memory walk uses.
        assert_eq!(tree_memory_from(&src, root), 6);
        assert!(src.table().is_empty());
    }

    #[test]
    fn a_reading_from_another_process_than_the_expected_one_counts_nothing() {
        let root = ProcessId::new(1, StartTime::from_micros(1));
        let ms = std::time::Duration::from_millis;
        assert_eq!(tree_cpu_time_from(&Fake::new(), root), Some(ms(60)));
        let handed = Fake {
            child_start: Some(StartTime::from_micros(99)),
            ..Fake::new()
        };
        assert_eq!(
            tree_cpu_time_from(&handed, root),
            Some(ms(10)),
            "the child's reading is dropped, and with it its subtree"
        );
        let unknown = Fake {
            child_start: None,
            ..Fake::new()
        };
        assert_eq!(
            tree_cpu_time_from(&unknown, root),
            Some(ms(60)),
            "no start in the sample: accepted, as documented"
        );
        let wrong_root = ProcessId::new(2, StartTime::from_micros(2));
        assert_eq!(
            tree_cpu_time_from(&handed, wrong_root),
            None,
            "the root's own reading came from someone else"
        );
    }

    #[test]
    fn a_source_that_cannot_say_has_no_cpu_time() {
        let mute = Fake {
            mute: true,
            ..Fake::new()
        };
        let root = ProcessId::new(1, StartTime::from_micros(1));
        assert_eq!(tree_cpu_time_from(&mute, root), None);
        assert_eq!(tree_cpu_time_of(&mute, &[1, 2]), None);
        assert_eq!(mute.cpu_micros(1), None);
        let src = Fake::new();
        assert_eq!(
            src.cpu_micros(1),
            Some(10_000),
            "the bare reading is the sample's time"
        );
        let ms = std::time::Duration::from_millis;
        assert_eq!(
            tree_cpu_time_of(&src, &[1, 2, 9]),
            Some(ms(30)),
            "a member that is gone counts nothing"
        );
    }

    const ROLLUP: &str = "55d0c0a00000-7ffd5a7ff000 ---p 00000000 00:00 0                          [rollup]\n\
Rss:              219040 kB\nPss:              131633 kB\nPss_Anon:          90000 kB\nShared_Clean:      70000 kB\n";
    const MB: u64 = 1 << 20;

    /// A row that started at `pid` µs, so a child (a higher pid in these tables) starts after its parent.
    fn entry(pid: u32, parent: Option<u32>, rss: u64, is_thread: bool) -> ProcEntry {
        ProcEntry {
            pid,
            parent,
            rss,
            started: Some(StartTime::from_micros(u64::from(pid))),
            is_thread,
        }
    }

    fn id(pid: u32) -> ProcessId {
        ProcessId::new(pid, StartTime::from_micros(u64::from(pid)))
    }

    fn pids(mut v: Vec<ProcessId>) -> Vec<u32> {
        v.sort();
        v.into_iter().map(ProcessId::pid).collect()
    }

    #[test]
    fn tree_cpu_time_grows_with_work_and_is_none_for_a_gone_process() {
        let me = ProcessId::of(std::process::id()).expect("own identity");
        let before = tree_cpu_time(me).expect("own cpu time");
        let t = std::time::Instant::now();
        let mut x = 0u64;
        // Busy until the OS has charged some CPU (a condition, not a sleep); bounded by the clock only as a safety net.
        while tree_cpu_time(me).is_some_and(|now| now <= before)
            && t.elapsed() < std::time::Duration::from_secs(60)
        {
            for i in 0..2_000_000u64 {
                x = x.wrapping_add(std::hint::black_box(i));
            }
        }
        assert!(tree_cpu_time(me).unwrap() > before, "{x}");
        let gone = ProcessId::new(std::process::id(), StartTime::from_micros(1));
        assert_eq!(
            tree_cpu_time(gone),
            None,
            "a pid held by someone else is not that process"
        );
    }

    #[test]
    fn the_tree_progress_counts_bytes_written_to_disk() {
        // Decision 699: a tree that only writes is moving. The OS charges the bytes when they reach the file system (macOS when they
        // reach the disk, hence the sync), so the count after writing and syncing 4 MiB is larger than before.
        let me = ProcessId::of(std::process::id()).expect("own identity");
        let before = tree_progress(me).expect("own progress");
        let dir = tempfile::tempdir().unwrap();
        let mut f = std::fs::File::create(dir.path().join("blob")).unwrap();
        std::io::Write::write_all(&mut f, &vec![7u8; 4 << 20]).unwrap();
        f.sync_all().unwrap();
        let after = tree_progress(me).expect("own progress");
        assert!(after.io_bytes > before.io_bytes, "{before:?} -> {after:?}");
    }

    #[test]
    fn the_tree_progress_adds_cpu_and_io_over_the_tree_by_identity() {
        // The fake's tree is 1 -> 2 -> 3 (see `cpu_sample` above: CPU pid * 10 ms, I/O pid bytes).
        let src = Fake::new();
        let p = tree_progress_from(&src, ProcessId::new(1, StartTime::from_micros(1)))
            .expect("the root is there");
        assert_eq!(
            p,
            Progress {
                cpu_micros: 60_000,
                io_bytes: 6
            }
        );
    }

    #[test]
    fn pss_is_read_from_smaps_rollup_in_bytes() {
        assert_eq!(parse_pss(ROLLUP), Some(131_633 * 1024));
        assert_eq!(parse_pss("Rss: 5 kB\n"), None);
        assert_eq!(parse_pss("Pss: lots kB\n"), None);
        assert_eq!(parse_pss("Pss: 12\n"), None);
        assert_eq!(parse_pss(""), None);
        assert_eq!(parse_pss(&format!("Pss: {} kB\n", u64::MAX)), None);
    }

    #[test]
    fn pss_is_read_from_a_fixture_proc_folder() {
        let proc = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(proc.path().join("77")).unwrap();
        std::fs::write(proc.path().join("77/smaps_rollup"), ROLLUP).unwrap();
        std::fs::create_dir_all(proc.path().join("78")).unwrap();
        std::fs::write(proc.path().join("78/smaps_rollup"), "garbage").unwrap();
        assert_eq!(read_pss(proc.path(), 77), Some(131_633 * 1024));
        assert_eq!(read_pss(proc.path(), 78), None, "unparsable");
        assert_eq!(read_pss(proc.path(), 79), None, "missing or not readable");
    }

    #[test]
    fn thread_entries_are_skipped() {
        // A browser with three renderers and 400 thread entries that each repeat its resident size.
        let mut rows = vec![entry(1, None, 100 * MB, false)];
        rows.extend((2..=4).map(|p| entry(p, Some(1), 100 * MB, false)));
        rows.extend((1000..1400).map(|t| entry(t, Some(1), 100 * MB, true)));
        let table = table_from(rows);
        assert_eq!(table.len(), 4);
        assert_eq!(tree_memory_with(&table, 1, |_| None), 400 * MB);
    }

    #[test]
    fn shared_pages_are_not_counted_once_per_process() {
        // A zygote and three renderers that all map the same 100 MB: resident sizes add it four times, PSS once.
        let table = table_from((1..=4).map(|p| entry(p, (p > 1).then_some(1), 110 * MB, false)));
        assert_eq!(tree_memory_with(&table, 1, |_| None), 440 * MB);
        assert_eq!(tree_memory_with(&table, 1, |_| Some(35 * MB)), 140 * MB);
    }

    #[test]
    fn an_unreadable_process_falls_back_to_its_resident_size() {
        let table = table_from([entry(1, None, 50, false), entry(2, Some(1), 70, false)]);
        assert_eq!(tree_memory_with(&table, 1, |p| (p == 1).then_some(20)), 90);
        assert_eq!(tree_memory_with(&table, 1, |_| None), 120);
        assert_eq!(
            tree_memory_with(&table, 99, |_| None),
            0,
            "a missing root is nothing"
        );
    }

    #[test]
    fn descendants_follow_parents_and_survive_cycles() {
        let table = table_from([
            entry(1, None, 1, false),
            entry(2, Some(1), 1, false),
            entry(3, Some(2), 1, false),
            entry(4, Some(9), 1, false),
            entry(5, Some(5), 1, false),
            entry(6, Some(7), 1, false),
            entry(7, Some(6), 1, false),
        ]);
        assert_eq!(pids(known(&table, id(1))), vec![2, 3]);
        assert_eq!(
            pids(known(&table, id(6))),
            vec![7],
            "a parent cycle terminates"
        );
        assert!(
            known(&table, id(5)).is_empty(),
            "self-parent is not its own child"
        );
        assert_eq!(tree_memory_with(&table, 1, |_| None).saturating_add(0), 3);
    }

    /// Who is below `root` when nobody holds a pid that the table doesn't show.
    fn known(table: &Table, root: ProcessId) -> Vec<ProcessId> {
        descendants_by(table, root, false, &|_| (Number::Its, None)).unwrap()
    }

    /// Rule 53: on Windows a program keeps the pid of its parent when that has ended and the pid is another's. Whether a child is the root's
    /// is only known when it is known who holds the pid.
    #[test]
    fn whose_child_it_is_is_not_known_while_the_holder_of_the_pid_cannot_be_read() {
        let root = ProcessId::new(10, StartTime::from_micros(100));
        let kids = [
            row(11, 10, Some(200)),
            row(12, 11, Some(300)),
            row(16, 10, Some(600)),
        ];
        let all = Some(vec![11, 12, 16]);
        let (yes, no) = (Exists::Yes, Exists::No);
        // What the table shows for the root's pid, whether the root is this process's uncollected child, when the holder started by a new
        // look, whether there is one, and who is below the root.
        for (what, shown, uncollected, now, there, below) in [
            (
                "held by one that can't be read",
                Some(None),
                false,
                None,
                yes,
                None,
            ),
            (
                "the same, and the table leaves it out",
                None,
                false,
                None,
                yes,
                None,
            ),
            (
                "the system doesn't say whether it is held",
                None,
                false,
                None,
                Exists::Refused,
                None,
            ),
            (
                "ended, not collected, can't be read",
                Some(None),
                true,
                None,
                yes,
                all.clone(),
            ),
            (
                "ended, not collected, left out",
                None,
                false,
                Some(100),
                yes,
                all.clone(),
            ),
            ("nobody holds it", None, false, None, no, all.clone()),
            (
                "handed on",
                Some(Some(500)),
                false,
                None,
                yes,
                Some(vec![11, 12]),
            ),
            (
                "handed on, and left out",
                None,
                false,
                Some(500),
                yes,
                Some(vec![11, 12]),
            ),
            (
                "still the root",
                Some(Some(100)),
                false,
                None,
                yes,
                all.clone(),
            ),
        ] {
            let table = table_from(kids.into_iter().chain(shown.map(|s| row(10, 1, s))));
            let now = |_| now.map(StartTime::from_micros);
            let ask = |root| number_by(root, &now, &|_| there);
            let found = descendants_by(&table, root, uncollected, &ask);
            assert_eq!(found.map(pids), below, "{what}");
        }
    }

    #[test]
    fn a_pid_nobody_was_started_from_is_not_asked_about() {
        let root = ProcessId::new(10, StartTime::from_micros(100));
        let asked = |_: ProcessId| -> (Number, Option<ProcessId>) {
            unreachable!("nobody names it as the parent")
        };
        // 12 is older than the root, so it is an earlier holder's.
        let table = table_from([
            row(10, 1, None),
            row(12, 10, Some(50)),
            row(20, 1, Some(70)),
        ]);
        assert_eq!(descendants_by(&table, root, false, &asked), Some(vec![]));
        assert_eq!(
            descendants_by(&Table::new(), root, false, &asked),
            None,
            "no table"
        );
    }

    /// The system is asked: this very process holds the pid, and the table doesn't show it.
    #[test]
    fn a_holder_that_the_table_leaves_out_is_looked_for() {
        let me = std::process::id();
        let root = ProcessId::new(me, StartTime::from_micros(100));
        let table = table_from([row(11, me, Some(u64::MAX - 1)), row(12, me, Some(200))]);
        assert_eq!(descendants(&table, root).map(pids), Some(vec![12]));
    }

    /// The same for a holder whose start can't be read: Windows' system process. Its child is never the root's. With an administrator's rights
    /// its start can be read, and then this test sees nothing.
    #[cfg(windows)]
    #[test]
    fn a_child_of_the_system_process_is_not_the_roots() {
        const SYSTEM: u32 = 4;
        if crate::sys::start_time(SYSTEM).is_some() {
            paddock_testkit::not_measured!(
                "the start of Windows' system process can be read, so it doesn't stand for one whose start can't",
                "run the test without an administrator's rights"
            );
        }
        let root = ProcessId::new(SYSTEM, StartTime::from_micros(100));
        let table = table_from([row(11, SYSTEM, Some(u64::MAX - 1))]);
        assert_eq!(descendants(&table, root), None);
    }

    fn row(pid: u32, parent: u32, started: Option<u64>) -> ProcEntry {
        ProcEntry {
            pid,
            parent: Some(parent),
            rss: 1,
            started: started.map(StartTime::from_micros),
            is_thread: false,
        }
    }

    /// Regression (CI run 8694): a caller that asks for direct children by parent pid (Pitcrew's usage tree and its "the
    /// runner has a job" check) took the orphans of an earlier holder of the runner's pid for the runner's job: 178
    /// processes and 4.2 GB, the runner stayed Busy and its exited job child seemed never to leave the count.
    #[test]
    fn a_parent_link_counts_only_when_the_child_started_after_its_parent() {
        let table = table_from([
            row(10, 1, Some(100)),
            // The runner's own child.
            row(11, 10, Some(200)),
            // Same clock tick as its parent (Windows' coarse clock): a child.
            row(12, 10, Some(100)),
            // An orphan of an earlier holder of pid 10, and its child.
            row(13, 10, Some(50)),
            row(14, 13, Some(60)),
            // Start time unknown (handed on after the list, or unreadable).
            row(15, 10, None),
            // A parent that is not in the table (ended).
            row(16, 99, Some(300)),
            // Its own parent.
            row(17, 17, Some(300)),
        ]);
        let sound: Vec<(u32, Option<u32>)> = (10..=17).map(|p| (p, parent_of(&table, p))).collect();
        assert_eq!(
            sound,
            vec![
                (10, None),
                (11, Some(10)),
                (12, Some(10)),
                (13, None),
                (14, Some(13)),
                (15, None),
                (16, None),
                (17, None),
            ],
            "only links from an older to a newer process count"
        );
        assert_eq!(parent_of(&table, 42), None, "a pid not in the table");
        // The same answer as the tree walk.
        let root = ProcessId::new(10, StartTime::from_micros(100));
        assert_eq!(pids(known(&table, root)), vec![11, 12]);
    }

    /// Regression (ADR 0033): on Windows a parent pid outlives its process. A process that started before its "parent" is
    /// the orphan of an earlier holder of that pid, not a child, and must not be counted or ended with the tree.
    #[test]
    fn a_child_older_than_its_parent_is_a_stranger() {
        let root = ProcessId::new(10, StartTime::from_micros(100));
        let table = table_from([
            row(10, 1, Some(100)),
            row(11, 10, Some(200)),
            row(12, 10, Some(50)),
            row(13, 11, Some(150)),
            row(14, 10, None),
            row(15, 10, Some(100)),
        ]);
        assert_eq!(
            pids(known(&table, root)),
            vec![11, 15],
            "12 and 13 are older than their parents, 14 is unknown"
        );
        assert_eq!(tree_memory_with(&table, 10, |_| None), 3);
    }

    #[test]
    fn a_gone_root_keeps_only_the_orphans_older_than_the_new_holder_of_its_pid() {
        let root = ProcessId::new(10, StartTime::from_micros(100));
        let table = table_from([
            row(10, 1, Some(500)),
            row(11, 10, Some(200)),
            row(16, 10, Some(600)),
            row(17, 11, Some(300)),
        ]);
        assert_eq!(pids(known(&table, root)), vec![11, 17]);
        let gone = table_from([row(11, 10, Some(200)), row(16, 10, Some(90))]);
        assert_eq!(pids(known(&gone, root)), vec![11]);
        assert_eq!(identity(&gone, 10), None);
        assert_eq!(
            tree_memory_with(&gone, 10, |_| None),
            0,
            "a gone root counts nothing"
        );
        let unknown = table_from([row(10, 1, None), row(11, 10, Some(200))]);
        assert_eq!(
            tree_memory_with(&unknown, 10, |_| Some(7)),
            7,
            "an unknown start counts the root alone"
        );
    }

    #[test]
    fn sums_saturate() {
        let table = table_from([entry(1, None, u64::MAX, false), entry(2, Some(1), 5, false)]);
        assert_eq!(tree_memory_with(&table, 1, |_| None), u64::MAX);
    }

    #[test]
    fn this_process_has_memory_and_a_missing_one_has_none() {
        assert!(process_memory(std::process::id()).is_some_and(|m| m > 0));
        assert!(tree_memory(std::process::id()) > 0);
        assert_eq!(process_memory(u32::MAX - 1), None);
        assert_eq!(tree_memory(u32::MAX - 1), 0);
    }

    #[test]
    fn the_resident_size_stands_in_only_for_what_was_not_read_and_never_for_an_ended_program() {
        use OwnMemory::{Bytes, Ended, NotRead};
        for (own, resident, taken) in [
            (Bytes(7), Some(9), Some(7)),
            (Bytes(7), None, Some(7)),
            (Bytes(0), Some(9), Some(9)),
            (Bytes(0), Some(0), None),
            (NotRead, Some(9), Some(9)),
            (NotRead, Some(0), None),
            (NotRead, None, None),
            (Ended, Some(9), None),
            (Ended, None, None),
        ] {
            assert_eq!(
                memory_from(own, || resident),
                taken,
                "{own:?} and {resident:?}"
            );
        }
        assert_eq!(
            (OwnMemory::from(Some(3)), OwnMemory::from(None)),
            (Bytes(3), NotRead)
        );
    }

    /// Roadmap 1704: a step that ended before the first look was recorded with "most memory 0 bytes", which nobody had read.
    #[test]
    fn a_program_that_ended_and_waits_to_be_collected_has_no_memory_to_read() {
        let mut child = crate::command(std::env::current_exe().unwrap())
            .arg("--list")
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let id = ProcessId::of(child.id()).unwrap();
        let begun = std::time::Instant::now();
        while !crate::sys::root_ended(id) {
            assert!(
                begun.elapsed() < std::time::Duration::from_secs(600),
                "it never ended"
            );
            // conformance: hang-guard — the child ends at once; the bound of 600 s only keeps a broken run from hanging
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        let read = (
            process_memory(id.pid()),
            proportional(id.pid()),
            resident(id.pid()),
        );
        child.wait().unwrap();
        assert_eq!(read.0, None, "real memory and resident size: {read:?}");
    }

    /// A process source that counts what a tick reads: the tree is `pid -> (children, memory)`.
    struct Counting {
        tree: HashMap<u32, (Vec<u32>, u64)>,
        table_reads: std::cell::Cell<usize>,
        memory_reads: std::cell::Cell<usize>,
        children_reads: std::cell::Cell<usize>,
    }

    impl Counting {
        fn new(rows: &[(u32, &[u32], u64)]) -> Counting {
            Counting {
                tree: rows
                    .iter()
                    .map(|(p, k, m)| (*p, (k.to_vec(), *m)))
                    .collect(),
                table_reads: 0.into(),
                memory_reads: 0.into(),
                children_reads: 0.into(),
            }
        }
    }

    impl ProcessSource for Counting {
        fn memory(&self, pid: u32) -> Option<u64> {
            self.memory_reads.set(self.memory_reads.get() + 1);
            self.tree.get(&pid).map(|e| e.1)
        }
        fn listed_children(&self, pid: u32) -> Vec<u32> {
            self.children_reads.set(self.children_reads.get() + 1);
            self.tree.get(&pid).map(|e| e.0.clone()).unwrap_or_default()
        }
        /// Every process started at its pid in µs, so a higher pid is younger (the cycle 2 -> 1 is "older than its parent").
        fn started(&self, pid: u32) -> Option<StartTime> {
            self.tree
                .contains_key(&pid)
                .then(|| StartTime::from_micros(u64::from(pid)))
        }
        fn table(&self) -> Table {
            self.table_reads.set(self.table_reads.get() + 1);
            Table::new()
        }
    }

    /// ADR 0024 rule 4: one watcher tick for one child reads no whole process table, and one memory read and one children
    /// read per process of its tree.
    #[test]
    fn a_tick_reads_no_whole_table_and_one_read_per_process_of_the_tree() {
        // A source that does not override the CPU reading says nothing (the trait's default).
        let plain = Counting::new(&[(1, &[], 1)]);
        assert_eq!(plain.cpu_sample(1), None);
        assert_eq!(plain.cpu_micros(1), None);
        let src = Counting::new(&[
            (1, &[2, 3], 10),
            (2, &[4], 20),
            (3, &[], 30),
            (4, &[], 40),
            (9, &[], 999),
        ]);
        assert_eq!(tree_memory_from(&src, id(1)), 100);
        assert_eq!(src.table_reads.get(), 0, "a whole-table read per tick");
        assert_eq!(src.memory_reads.get(), 4);
        assert_eq!(src.children_reads.get(), 4);
        let single = Counting::new(&[(5, &[], 7)]);
        assert_eq!(tree_memory_from(&single, id(5)), 7);
        assert_eq!(
            (
                single.table_reads.get(),
                single.memory_reads.get(),
                single.children_reads.get()
            ),
            (0, 1, 1)
        );
    }

    #[test]
    fn a_gone_root_reads_nothing_more_and_cycles_and_unreadable_children_are_bounded() {
        let src = Counting::new(&[(2, &[3], 5)]);
        assert_eq!(tree_memory_from(&src, id(1)), 0);
        assert_eq!((src.children_reads.get(), src.table_reads.get()), (0, 0));
        assert!(
            src.table().is_empty() && src.table_reads.get() == 1,
            "the counter counts"
        );
        // 1 -> 2 -> 1 (a cycle) and a child that vanished between the listing and the read: its children are not walked.
        let src = Counting::new(&[(1, &[2, 8], 10), (2, &[1], 20)]);
        assert_eq!(tree_memory_from(&src, id(1)), 30);
        assert_eq!(
            src.children_reads.get(),
            2,
            "the gone child 8 is not asked for its children"
        );
        // A very wide tree stops at the bound.
        let kids: Vec<u32> = (2..(MAX_TREE as u32 + 100)).collect();
        let mut rows: Vec<(u32, &[u32], u64)> = vec![(1, &kids, 1)];
        rows.extend(kids.iter().map(|k| (*k, &[][..], 1)));
        let src = Counting::new(&rows);
        assert_eq!(tree_memory_from(&src, id(1)), MAX_TREE as u64);
    }

    /// ADR 0033: a per-pid walk counts no stranger. A child older than its parent is the orphan of an earlier holder of the
    /// parent's pid, and a root whose pid now names another process counts nothing at all.
    #[test]
    fn a_per_pid_walk_skips_strangers_and_a_replaced_root() {
        // 5 lists 3 as a child, but 3 started before 5: not 5's child.
        let src = Counting::new(&[(5, &[3, 7], 10), (3, &[], 100), (7, &[], 1)]);
        assert_eq!(tree_memory_from(&src, id(5)), 11);
        let replaced = ProcessId::new(5, StartTime::from_micros(4));
        assert_eq!(
            tree_memory_from(&src, replaced),
            0,
            "pid 5 belongs to another process now"
        );
        assert_eq!(
            src.memory_reads.get(),
            2,
            "the replaced root was not measured"
        );
    }

    /// A root whose memory cannot be read counts nothing; a parent whose pid was handed on between the listing and the
    /// re-check contributes none of the listed children (they are the new holder's).
    #[test]
    fn a_parent_handed_on_during_its_listing_contributes_no_children() {
        struct Flaky {
            asked: std::cell::Cell<u32>,
        }
        impl ProcessSource for Flaky {
            fn memory(&self, pid: u32) -> Option<u64> {
                (pid != 9).then_some(5)
            }
            fn listed_children(&self, _pid: u32) -> Vec<u32> {
                vec![2]
            }
            fn started(&self, pid: u32) -> Option<StartTime> {
                // pid 1 is itself at the first look and someone else (started later) at the second.
                let n = self.asked.get();
                self.asked.set(n + 1);
                Some(StartTime::from_micros(if pid == 1 && n > 0 {
                    99
                } else {
                    u64::from(pid)
                }))
            }
            fn table(&self) -> Table {
                Table::new()
            }
        }
        let src = Flaky { asked: 0.into() };
        assert_eq!(tree_memory_from(&src, id(1)), 5, "only the root counts");
        assert_eq!(
            tree_memory_from(&Flaky { asked: 0.into() }, id(9)),
            0,
            "no memory for the root"
        );
        assert_eq!(src.table().len(), 0);
    }

    /// Without a job on Windows the children come from a scan taken earlier in the walk: a pid of that scan whose process
    /// started after the scan was handed on since and is not counted.
    #[test]
    fn a_child_younger_than_the_scan_that_listed_it_is_not_counted() {
        struct Scanned;
        impl ProcessSource for Scanned {
            fn memory(&self, _pid: u32) -> Option<u64> {
                Some(5)
            }
            fn listed_children(&self, pid: u32) -> Vec<u32> {
                if pid == 1 { vec![2, 3] } else { vec![] }
            }
            fn started(&self, pid: u32) -> Option<StartTime> {
                // 3 started after the scan (at 50): its pid was handed on.
                Some(StartTime::from_micros(if pid == 3 {
                    60
                } else {
                    u64::from(pid)
                }))
            }
            fn table(&self) -> Table {
                Table::new()
            }
            fn listed_by(&self) -> Option<StartTime> {
                Some(StartTime::from_micros(50))
            }
        }
        assert_eq!(
            tree_memory_from(&Scanned, id(1)),
            10,
            "the root and 2, not 3"
        );
        assert!(Scanned.table().is_empty());
        let lazy = LazyScan::default();
        assert_eq!(lazy.taken(), None);
        let _ = lazy.children(1, Table::new);
        assert!(lazy.taken().is_some());
    }

    #[test]
    fn children_are_read_from_the_task_folders_of_a_proc_fixture() {
        let proc = tempfile::tempdir().unwrap();
        for (tid, kids) in [("10", "11 12 \n"), ("14", "13\n"), ("15", "\n")] {
            let dir = proc.path().join("10/task").join(tid);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("children"), kids).unwrap();
        }
        let mut kids = read_children(proc.path(), 10).unwrap();
        kids.sort();
        assert_eq!(kids, vec![11, 12, 13]);
        assert_eq!(
            read_children(proc.path(), 99),
            Some(vec![]),
            "a process that is gone has no children"
        );
        // A kernel without the files.
        std::fs::create_dir_all(proc.path().join("20/task/20")).unwrap();
        assert_eq!(read_children(proc.path(), 20), None);
    }

    /// A list that is not whole is not known, whichever part of it cannot be read; the whole process list is read then.
    #[test]
    fn the_children_are_not_known_when_a_part_of_them_cannot_be_read() {
        let proc = tempfile::tempdir().unwrap();
        let task = |pid: &str, tid: &str| {
            let dir = proc.path().join(pid).join("task").join(tid);
            std::fs::create_dir_all(&dir).unwrap();
            dir
        };
        for pid in ["10", "20"] {
            std::fs::write(task(pid, "1").join("children"), "11\n").unwrap();
        }
        assert_eq!(read_children(proc.path(), 10), Some(vec![11]));
        // One thread of two: a folder stands in the place of its list, then what it lists is no pid.
        std::fs::create_dir(task("10", "2").join("children")).unwrap();
        assert_eq!(read_children(proc.path(), 10), None);
        std::fs::write(task("20", "2").join("children"), "12 x\n").unwrap();
        assert_eq!(read_children(proc.path(), 20), None);
        // The threads themselves.
        std::fs::create_dir(proc.path().join("30")).unwrap();
        std::fs::write(proc.path().join("30/task"), "").unwrap();
        assert_eq!(read_children(proc.path(), 30), None);
    }

    /// Without a children-of-one-pid call, a whole walk scans the machine once, however many nodes it has.
    #[test]
    fn a_walk_without_a_per_pid_call_scans_once() {
        let table = table_from([
            entry(1, None, 1, false),
            entry(2, Some(1), 1, false),
            entry(3, Some(2), 1, false),
        ]);
        let scans = std::cell::Cell::new(0);
        let lazy = LazyScan::default();
        let scan = || {
            scans.set(scans.get() + 1);
            table.clone()
        };
        assert_eq!(
            scans.get(),
            0,
            "lazy: nothing is scanned before the first node"
        );
        for pid in [1, 2, 3, 1, 9] {
            let _ = lazy.children(pid, scan);
        }
        assert_eq!(scans.get(), 1);
        assert_eq!(lazy.children(1, scan), vec![2]);
    }

    thread_local! {
        static KID: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
        static SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    /// The real source on a platform without a per-pid call: a whole tree walk scans the machine once, through its own
    /// scan and not through `table()`.
    #[test]
    fn the_os_source_scans_once_per_walk_when_it_cannot_list_children() {
        use crate::testchild::{Mode, child};
        let me = std::process::id();
        let c = crate::Supervised::spawn(child(Mode::Sleep)).unwrap();
        let kid = c.id().unwrap();
        KID.with(|k| k.set(kid));
        let src = OsSource {
            scan: LazyScan::default(),
            list: |_| None,
            scan_with: || {
                SCANS.with(|s| s.set(s.get() + 1));
                let row = |pid, parent| ProcEntry {
                    pid,
                    parent,
                    rss: 1,
                    started: None,
                    is_thread: false,
                };
                table_from([
                    row(std::process::id(), None),
                    row(KID.with(std::cell::Cell::get), Some(std::process::id())),
                ])
            },
        };
        SCANS.with(|s| s.set(0));
        assert!(tree_memory_from(&src, ProcessId::of(me).unwrap()) >= process_memory(kid).unwrap());
        assert_eq!(
            SCANS.with(std::cell::Cell::get),
            1,
            "one scan for the root and the child together"
        );
    }

    #[test]
    fn the_members_of_a_job_are_summed_and_the_gone_ones_count_nothing() {
        let src = Counting::new(&[(1, &[], 10), (2, &[], 20)]);
        assert_eq!(tree_memory_of(&src, &[1, 2, 3]), 30);
        assert_eq!((src.table_reads.get(), src.children_reads.get()), (0, 0));
    }

    #[test]
    fn direct_children_come_from_a_table() {
        let table = table_from([
            entry(1, None, 1, false),
            entry(2, Some(1), 1, false),
            entry(3, Some(1), 1, false),
            entry(4, Some(2), 1, false),
            entry(5, Some(5), 1, false),
        ]);
        let mut k = direct_children(&table, 1);
        k.sort();
        assert_eq!(k, vec![2, 3]);
        assert!(direct_children(&table, 5).is_empty());
        assert_eq!(
            children_or_scan(Some(vec![7]), || panic!("no scan when the platform lists")),
            vec![7]
        );
        assert_eq!(children_or_scan(None, || vec![8]), vec![8]);
        assert!(
            OsSource::default()
                .table()
                .contains_key(&std::process::id())
        );
    }

    fn broken() -> Result<System, sysinfo::Error> {
        Err(sysinfo::Error::Unsupported)
    }

    /// Regression (run 8674): the list said pid 11 is a child of the root (pid 10); by the time 11's start time was read the
    /// child had ended and Windows had handed 11 to another job's process, started after the list. The parent link and the
    /// identity then named two processes, the tree walk took the stranger as the root's child, and `kill_tree` ended it.
    #[test]
    fn a_pid_handed_on_between_the_list_and_its_start_time_is_not_a_child() {
        let at = |us: u64| StartTime::from_micros(us);
        let root = ProcessId::new(10, at(100));
        let listed = |pid, parent| Listed {
            pid,
            parent: Some(parent),
            rss: 1,
            is_thread: false,
        };
        let listed_at = at(1_000);
        let look = |pid: u32| match pid {
            10 => Some(Look {
                started: at(100),
                parent: None,
            }),
            // The child that was listed started at 200 and ended; the stranger that holds 11 now started at 1_500.
            11 => Some(Look {
                started: at(1_500),
                parent: None,
            }),
            // A real child, started before the list was read.
            12 => Some(Look {
                started: at(300),
                parent: None,
            }),
            _ => None,
        };
        let table = table_from(
            [listed(10, 1), listed(11, 10), listed(12, 10)]
                .map(|l| entry_of(l, look(l.pid), listed_at)),
        );
        assert_eq!(
            pids(known(&table, root)),
            vec![12],
            "11 now names a stranger"
        );
        assert_eq!(
            table[&11].started, None,
            "its identity is unknown, so nothing acts on it"
        );

        // Where one read gives both (Linux /proc/<pid>/stat), the parent is the new holder's own and the start time counts.
        let same_read = entry_of(
            listed(11, 10),
            Some(Look {
                started: at(1_500),
                parent: Some(Some(77)),
            }),
            listed_at,
        );
        assert_eq!(
            (same_read.parent, same_read.started),
            (Some(77), Some(at(1_500)))
        );
        let t = table_from([entry_of(listed(10, 1), look(10), listed_at), same_read]);
        assert!(
            known(&t, root).is_empty(),
            "the stranger's own parent is not the root"
        );
        // An unreadable process is unknown.
        assert_eq!(entry_of(listed(13, 10), None, listed_at).started, None);
    }

    #[test]
    fn a_failed_process_table_gives_an_empty_snapshot_no_resident_size_and_no_system() {
        assert!(snapshot_with(broken).is_empty());
        assert_eq!(resident_with(std::process::id(), broken), None);
        assert!(new_system_with(broken).is_none());
        assert!(new_system_with(System::new).is_some());
    }

    #[test]
    fn the_real_wrapper_logs_a_permanent_failure_once() {
        // A private flag: the shared one may already be set by another test of this process.
        let warned = AtomicBool::new(false);
        assert!(!new_system_with_flag(System::new, &warned).1);
        let first = new_system_with_flag(broken, &warned);
        let second = new_system_with_flag(broken, &warned);
        assert!(first.0.is_none() && second.0.is_none());
        assert!(first.1, "the first failure is logged");
        assert!(!second.1, "the second failure is not logged again");
    }

    #[test]
    fn a_permanent_failure_is_logged_once() {
        let flag = AtomicBool::new(false);
        assert!(first_time(&flag));
        assert!(!first_time(&flag));
        assert!(!first_time(&flag));
    }

    #[test]
    fn the_resident_size_of_one_pid_is_read_and_a_missing_pid_has_none() {
        assert!(resident(std::process::id()).is_some_and(|m| m > 0));
        assert_eq!(resident(u32::MAX - 1), None);
    }

    /// Regression (run 9168): a listing under a reused parent pid holds the orphans of the earlier holder (older than the new
    /// holder) and a child that has since ended; `children` keeps only the real child. Runs on every OS: the listing is a fake.
    #[test]
    fn a_listing_under_a_reused_parent_pid_keeps_only_the_children_that_started_after_it() {
        struct Reused;
        impl ProcessSource for Reused {
            fn memory(&self, _pid: u32) -> Option<u64> {
                None
            }
            fn listed_children(&self, pid: u32) -> Vec<u32> {
                if pid == 1 { vec![2, 3, 4, 5] } else { vec![] }
            }
            fn started(&self, pid: u32) -> Option<StartTime> {
                match pid {
                    1 => Some(StartTime::from_micros(100)),
                    2 => Some(StartTime::from_micros(200)),
                    3 => Some(StartTime::from_micros(50)),
                    5 => Some(StartTime::from_micros(100)),
                    _ => None,
                }
            }
            fn table(&self) -> Table {
                Table::new()
            }
        }
        let parent = ProcessId::new(1, StartTime::from_micros(100));
        // 2 started after 1; 3 is an orphan of an earlier holder of the pid; 4 has ended; 5 started on the same tick (allowed).
        let kids: Vec<u32> = Reused
            .children(parent)
            .into_iter()
            .map(|k| k.pid())
            .collect();
        assert_eq!(kids, vec![2, 5]);
        // A parent whose pid names another process now (another start time) has no children of its own.
        let handed_on = ProcessId::new(1, StartTime::from_micros(99));
        assert!(Reused.children(handed_on).is_empty());
        assert!(
            Reused
                .children(ProcessId::new(9, StartTime::from_micros(1)))
                .is_empty()
        );
    }

    /// The raw listing's Clippy ban (`crates/clippy.toml`, user decision 98, 2026-11-27) is what makes `children` the only way in: this
    /// call is the ban's positive control. If the ban is removed or stops resolving the path, the `#[expect]` is unfulfilled and
    /// Clippy (`-D warnings`) fails.
    #[expect(
        clippy::disallowed_methods,
        reason = "positive control: the raw listing the ban must catch"
    )]
    fn raw_listing(source: &dyn ProcessSource, pid: u32) -> Vec<u32> {
        source.listed_children(pid)
    }

    #[test]
    fn a_raw_listing_is_what_the_clippy_ban_catches() {
        assert!(raw_listing(&OsSource::default(), u32::MAX - 1).is_empty());
    }

    #[test]
    fn the_os_source_lists_the_children_of_one_pid_without_a_table() {
        use crate::testchild::{Mode, child};
        let me = std::process::id();
        let c = crate::Supervised::spawn(child(Mode::Sleep)).unwrap();
        let pid = c.id().unwrap();
        // The listing is by identity (ADR 0033), as the tree walk takes it. A fresh source for each call: on Windows one scans once.
        let identity = |pid: u32| {
            let started = OsSource::default().started(pid).expect("a live process");
            ProcessId::new(pid, started)
        };
        assert!(
            OsSource::default()
                .children(identity(me))
                .iter()
                .any(|k| k.pid() == pid)
        );
        #[cfg(not(windows))]
        assert!(OsSource::default().children(identity(pid)).is_empty());
        // On Windows a CREATE_NO_WINDOW child owns conhost.exe hosts and nothing else (CI run 6603; run 7448 saw two of
        // them at once), so what is asserted is the kind of every child, not how many there are. `children` keeps only what
        // started no earlier than the child: a process whose parent ended is listed under whatever holds that pid now, here
        // the orphan of an earlier test child (run 9168).
        #[cfg(windows)]
        for kid in OsSource::default().children(identity(pid)) {
            // conformance: pid-liveness — a child `children` just kept by identity; a host that ended since is skipped below
            let id = Pid::from_u32(kid.pid());
            let mut sys = System::new().expect("a System");
            sys.refresh_processes_specifics(
                ProcessesToUpdate::Some(&[id]),
                true,
                ProcessRefreshKind::nothing(),
            );
            // A host that ended since the listing is no wrong kind of child: only a process that is still there is judged.
            if let Some(p) = sys.process(id) {
                let name = p.name().to_string_lossy().to_lowercase();
                assert_eq!(name, "conhost.exe", "pid {} of {pid}", kid.pid());
            }
        }
        // A pid that names no process has no children.
        assert!(
            OsSource::default()
                .children(ProcessId::new(u32::MAX - 1, StartTime::from_micros(0)))
                .is_empty()
        );
        assert!(tree_memory(me) >= process_memory(pid).unwrap());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn threads_do_not_multiply_this_process_memory() {
        let (stop, wait) = std::sync::mpsc::channel::<()>();
        let wait = std::sync::Arc::new(std::sync::Mutex::new(wait));
        let threads: Vec<_> = (0..40)
            .map(|_| {
                let w = wait.clone();
                std::thread::spawn(move || {
                    let _ = w.lock().map(|r| r.recv());
                })
            })
            .collect();
        let table = snapshot();
        let me = std::process::id();
        let own = table.get(&me).map_or(0, |e| e.rss);
        let total = tree_memory_with(&table, me, |_| None);
        drop(stop);
        for t in threads {
            let _ = t.join();
        }
        assert!(
            own > 0 && total < own * 4,
            "own {own}, tree {total}: threads were counted as processes"
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_real_linux_process_has_a_readable_pss() {
        assert!(matches!(proportional(std::process::id()), OwnMemory::Bytes(m) if m > 0));
    }

    /// Regression: mimalloc's freed pages stay resident until the kernel needs them, and a store worker with a footprint of
    /// 535 MB showed 1,965 MB resident and was killed at its 2 GiB cap. Real memory is the physical footprint.
    #[cfg(target_os = "macos")]
    #[test]
    fn freed_pages_that_stay_resident_are_not_real_memory() {
        use crate::testchild::{Mode, child, lines};
        use std::io::BufRead;
        let mut cmd = child(Mode::Freed);
        cmd.stdout(std::process::Stdio::piped());
        // Ends with the test, whatever it asserts.
        let mut c = crate::Supervised::spawn(cmd).unwrap();
        let mut r = std::io::BufReader::new(c.take_stdout().unwrap());
        let mut l = String::new();
        loop {
            l.clear();
            assert!(
                r.read_line(&mut l).unwrap() > 0,
                "the child ended before it was ready"
            );
            if lines(&l).first().is_some_and(|p| *p == "ready") {
                break;
            }
        }
        let pid = c.id().unwrap();
        let rss = snapshot().get(&pid).map_or(0, |e| e.rss);
        let real = process_memory(pid).unwrap();
        let tree = tree_memory(pid);
        assert!(
            rss >= (crate::testchild::FREED_BYTES as u64) / 2,
            "the freed pages are still resident: {rss}"
        );
        assert!(
            real < rss / 4,
            "real memory {real} must be far below the resident size {rss}"
        );
        assert!(
            tree < rss / 4,
            "the tree of a child without children: {tree}"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_footprint_of_this_process_is_readable_and_a_missing_process_has_none() {
        assert!(crate::sys::phys_footprint(std::process::id()).is_some_and(|m| m > 0));
        assert_eq!(crate::sys::phys_footprint(u32::MAX - 1), None);
        assert_eq!(
            crate::sys::phys_footprint(u32::MAX),
            None,
            "a pid that is not a c_int"
        );
    }

    #[cfg(windows)]
    #[test]
    fn the_private_working_set_of_this_process_is_readable() {
        let of = crate::sys::private_working_set;
        assert!(matches!(of(std::process::id()), OwnMemory::Bytes(m) if m > 0));
        assert_eq!(
            of(u32::MAX - 1),
            OwnMemory::Ended,
            "there is no such process"
        );
    }
}
