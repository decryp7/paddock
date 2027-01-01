//! The process table through `sysinfo`, kept cheap: each tick refreshes only CPU, memory and disk counters (exe
//! path and user are read once per process). Details refresh one process with its command line and working
//! directory, and an OS-specific [`DetailsProbe`] adds priority, modules, connections, signature and so on.

use crate::nt::{ApiCounters, NtError, NtProcess, NtState, NtTracker, Since};
use crate::parse::time::{same_start, started_from_unix_secs};
#[cfg(windows)]
use crate::readability::classify_session;
#[cfg(windows)]
use crate::readability::classify_sid;
#[cfg(unix)]
use crate::readability::classify_uid;
use crate::readability::{apply_nt, as_not_supported, first_user_uid, measure, Os, Raw, SubIds};
use dyno_core::metrics::Reading;
use dyno_core::ports::{PlatformError, ProcessSource};
use dyno_core::process::Owner;
use dyno_core::process::{
    ListOrReason, Measured, ParentLink, Pid, ProcessDetails, ProcessRef, ProcessSample, RunState, SignatureInfo, UnavailableReason,
};
use std::path::Path;
use std::time::{Duration, Instant};
use sysinfo::{CpuRefreshKind, Process, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System, UpdateKind, Users};

/// Adds OS-specific details to what the common source read.
pub trait DetailsProbe: Send {
    /// Fills in `details` for `target` (whose executable is `exe`, when known). Failures become unavailable
    /// fields, never errors: the common part is already useful.
    fn enrich(&mut self, target: ProcessRef, exe: Option<&Path>, details: &mut ProcessDetails);
}

/// A probe that adds nothing; lists say why.
pub struct NoDetails;

impl DetailsProbe for NoDetails {
    fn enrich(&mut self, _target: ProcessRef, _exe: Option<&Path>, _details: &mut ProcessDetails) {}
}

/// How an account is told apart from Dyno's own: the numeric user id on Unix, the SID text on Windows.
#[cfg(unix)]
type OwnUser = u32;
#[cfg(windows)]
type OwnUser = String;

#[cfg(unix)]
fn own_user_of(u: &sysinfo::Uid) -> OwnUser {
    **u
}
#[cfg(windows)]
fn own_user_of(u: &sysinfo::Uid) -> OwnUser {
    u.to_string()
}

/// The subordinate id ranges of this Linux machine (`/etc/subuid`, `/etc/subgid`); none elsewhere.
fn sub_ids() -> SubIds {
    if !cfg!(target_os = "linux") {
        return SubIds::none();
    }
    let read = |path: &str| {
        use std::io::Read;
        let mut text = String::new();
        // Small files; bounded anyway.
        std::fs::File::open(path).ok()?.take(1 << 20).read_to_string(&mut text).ok()?;
        Some(text)
    };
    let (uids, gids) = (read("/etc/subuid"), read("/etc/subgid"));
    SubIds::parse([uids.as_deref(), gids.as_deref()].into_iter().flatten())
}

/// The text of `/etc/login.defs` on Linux, where it says where ordinary user ids start.
fn login_defs() -> Option<String> {
    if cfg!(target_os = "linux") {
        std::fs::read_to_string("/etc/login.defs").ok()
    } else {
        None
    }
}

/// What macOS still gives for a process whose full BSD info was refused.
#[derive(Debug, Default, Clone, Copy)]
struct BsdFallback {
    uid: Option<u32>,
    parent: Option<u32>,
    start_secs: u64,
}

/// For macOS, the short BSD info and the sysctl start time of a process sysinfo could not describe (another user's); other
/// systems have nothing to add.
fn bsd_fallback(p: &Process) -> BsdFallback {
    #[cfg(target_os = "macos")]
    {
        let pid = p.pid().as_u32();
        let missing = p.user_id().is_none() || paddock_proc::Listed::of(p).parent.is_none() || p.start_time() == 0;
        if !missing {
            return BsdFallback::default();
        }
        let short = crate::macos::procinfo::short_info(pid);
        BsdFallback {
            uid: short.map(|s| s.uid),
            parent: short.map(|s| s.parent).filter(|pp| *pp != 0),
            start_secs: if p.start_time() == 0 {
                crate::macos::procinfo::start_secs(pid).unwrap_or(0)
            } else {
                0
            },
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = p;
        BsdFallback::default()
    }
}

/// The deepest parent chain reported (guards against cycles from reused pids).
const MAX_PARENT_DEPTH: usize = 64;
/// The user list is re-read at most this often when an unknown user id shows up.
const USERS_REFRESH: Duration = Duration::from_secs(60);

/// Where the system process list comes from (`NtQuerySystemInformation` on Windows; a fake in tests).
pub trait NtSource: Send {
    /// One snapshot of every process.
    fn snapshot(&mut self) -> Result<Vec<NtProcess>, NtError>;
    /// Dyno's own process as the documented per-process APIs report it, for the start-up self-check.
    fn own_counters(&mut self) -> Option<ApiCounters>;
}

/// Which process it is: another one can have its number a moment later.
fn which(p: &Process) -> (Pid, u64) {
    (p.pid().as_u32(), p.start_time())
}

/// What it has read and written since its start, in bytes, and how long the processors worked for it, in milliseconds.
fn counted(p: &Process) -> [f64; 3] {
    let disk = p.disk_usage();
    [
        disk.total_read_bytes as f64,
        disk.total_written_bytes as f64,
        p.accumulated_cpu_time() as f64,
    ]
}

struct NtDriver {
    source: Box<dyn NtSource>,
    tracker: NtTracker,
}

/// The common process source.
pub struct SysinfoProcesses {
    /// `None` when sysinfo could not start (logged once): no process is listed and details say why.
    sys: Option<System>,
    /// `None` when the user list could not be read (logged once): owners fall back to the well-known accounts.
    users: Option<Users>,
    users_read: Instant,
    /// The last look, by both clocks: seconds since the Unix epoch, too.
    last: Option<(Instant, u64)>,
    /// What each process had counted by then, by its number and start.
    counted: std::collections::HashMap<(Pid, u64), [f64; 3]>,
    /// The same per second until then.
    rates: std::collections::HashMap<(Pid, u64), [f64; 3]>,
    /// How many processors share what a process uses; `None` when the system doesn't say.
    cores: Option<f32>,
    own_user: Option<OwnUser>,
    #[cfg_attr(windows, allow(dead_code))]
    first_user: u32,
    #[cfg_attr(windows, allow(dead_code))]
    sub_ids: SubIds,
    probe: Box<dyn DetailsProbe>,
    nt: Option<NtDriver>,
    /// The last listing as parents and identities (paddock_proc): which parent links are sound.
    table: paddock_proc::Table,
    /// macOS: what the short BSD info added for processes sysinfo could not describe, read once per listing.
    fallbacks: std::collections::HashMap<Pid, BsdFallback>,
}

impl SysinfoProcesses {
    /// A source with an OS probe.
    pub fn new(probe: Box<dyn DetailsProbe>) -> Self {
        let sys = System::new()
            .inspect_err(|why| log::warn!("the OS process table is unavailable (sysinfo): {why}; no process is listed"))
            .ok()
            .map(|mut sys| {
                sys.refresh_cpu_list(CpuRefreshKind::nothing());
                sys
            });
        let cores = processors(sys.as_ref().map_or(0, |s| s.cpus().len()), dyno_core::threads::logical_cores);
        let users = Users::new_with_refreshed_list()
            .inspect_err(|why| log::warn!("the user list is unavailable (sysinfo): {why}; owners show only well-known accounts"))
            .ok();
        SysinfoProcesses {
            sys,
            users,
            users_read: Instant::now(),
            last: None,
            counted: std::collections::HashMap::new(),
            rates: std::collections::HashMap::new(),
            cores,
            own_user: None,
            first_user: first_user_uid(Os::this(), login_defs().as_deref()),
            sub_ids: sub_ids(),
            probe,
            nt: None,
            table: paddock_proc::Table::default(),
            fallbacks: std::collections::HashMap::new(),
        }
    }

    /// Adds the system process list: it supplies the values of processes this user cannot open, once its fields pass the
    /// self-check against the documented APIs.
    pub fn with_nt(mut self, source: Box<dyn NtSource>) -> Self {
        self.nt = Some(NtDriver {
            source,
            tracker: NtTracker::new(std::process::id()),
        });
        self
    }

    fn tick_kind() -> ProcessRefreshKind {
        ProcessRefreshKind::nothing()
            .with_cpu()
            .with_memory()
            .with_disk_usage()
            .with_exe(UpdateKind::OnlyIfNotSet)
            .with_user(UpdateKind::OnlyIfNotSet)
            .without_tasks()
    }

    fn user_name(&self, p: &Process) -> Option<String> {
        let uid = p.user_id()?;
        self.users
            .as_ref()
            .and_then(|users| users.get_user_by_id(uid))
            .map(|u| u.name().to_string())
            .or_else(|| well_known_account(&uid.to_string()).map(str::to_string))
    }

    #[cfg(unix)]
    fn user_name_of_uid(&self, uid: u32) -> Option<String> {
        self.users.as_ref()?.iter().find(|u| **u.id() == uid).map(|u| u.name().to_string())
    }

    #[cfg(windows)]
    fn user_name_of_uid(&self, _uid: u32) -> Option<String> {
        None
    }

    fn owner_of(&self, p: &Process, fallback_uid: Option<u32>) -> Owner {
        #[cfg(unix)]
        {
            classify_uid(
                p.user_id().map(|u| **u).or(fallback_uid),
                self.own_user,
                self.first_user,
                &self.sub_ids,
            )
        }
        #[cfg(windows)]
        {
            let _ = fallback_uid;
            if let Some(nt) = &self.nt {
                if let (Some(own), Some(session)) = (nt.tracker.own_session(), nt.tracker.session_of(p.pid().as_u32())) {
                    return classify_session(session, own);
                }
            }
            let sid = p.user_id().map(|u| u.to_string());
            classify_sid(sid.as_deref(), self.own_user.as_deref())
        }
    }

    fn sample_of(&self, p: &Process) -> ProcessSample {
        let rates = self.rates.get(&which(p)).copied();
        let mut raw = Raw {
            // 1,000 ms in a second are all of one processor. The library's own number is 0 at its first look at a process.
            cpu: rates
                .zip(self.cores)
                .map(|([_, _, worked], cores)| normalise_cpu((worked / 10.0) as f32, cores)),
            memory: p.memory(),
            disk_read: rates.map(|[read, _, _]| read),
            disk_write: rates.map(|[_, written, _]| written),
            start_secs: p.start_time(),
            user: self.user_name(p),
        };
        let extra = self.fallbacks.get(&p.pid().as_u32()).copied().unwrap_or_else(|| bsd_fallback(p));
        if raw.start_secs == 0 {
            raw.start_secs = extra.start_secs;
        }
        if raw.user.is_none() {
            raw.user = extra.uid.and_then(|uid| self.user_name_of_uid(uid));
        }
        let owner = self.owner_of(p, extra.uid);
        let mut from_list = false;
        if let Some(nt) = &self.nt {
            from_list = apply_nt(&mut raw, owner, nt.tracker.reading(p.pid().as_u32()));
        }
        let mut m = measure(Os::this(), owner, &raw, started_from_unix_secs);
        if !from_list && matches!(self.nt.as_ref().map(|n| n.tracker.state()), Some(NtState::Disabled(_))) {
            m = as_not_supported(m);
        }
        // The next look brings no share of a number that is not known.
        if self.cores.is_none() && m.cpu.reason() == Some(UnavailableReason::NotYet) {
            m.cpu = Measured::unavailable(UnavailableReason::NotSupported);
        }
        ProcessSample {
            pid: p.pid().as_u32(),
            parent: sample_parent(&self.table, p.pid().as_u32()),
            name: p.name().to_string_lossy().into_owned(),
            exe: p.exe().map(|e| e.to_string_lossy().into_owned()).filter(|e| !e.is_empty()),
            user: m.user,
            cpu: m.cpu,
            memory: m.memory,
            disk_read_bps: m.disk_read,
            disk_write_bps: m.disk_write,
            started: m.started,
            owner,
            state: run_state(p.status()),
        }
    }

    fn parents(&self, p: &Process) -> ListOrReason<ParentLink> {
        let chain = parent_chain(&self.table, p.pid().as_u32());
        // Named from the same listing the table was made of, in one pass.
        let mut names: std::collections::HashMap<Pid, String> = self
            .sys
            .iter()
            .flat_map(|s| s.processes().values())
            .filter(|q| chain.contains(&q.pid().as_u32()))
            .map(|q| (q.pid().as_u32(), q.name().to_string_lossy().into_owned()))
            .collect();
        let known: Vec<ParentLink> = chain
            .iter()
            .map_while(|pid| names.remove(pid).map(|name| ParentLink { pid: *pid, name }))
            .collect();
        let last = known.last().map_or(p.pid().as_u32(), |link| link.pid);
        parents_known(known, has_no_parent(&self.table, last))
    }
}

impl ProcessSource for SysinfoProcesses {
    fn processes(&mut self) -> Vec<ProcessSample> {
        let now = Instant::now();
        let since = self.last.map(|(then, at_secs)| Since {
            passed: now.duration_since(then),
            at_secs,
        });
        let today = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        // A clock before 1970: no process counts as begun since.
        self.last = Some((now, today.map_or(u64::MAX, |d| d.as_secs())));
        let Some(sys) = self.sys.as_mut() else {
            return Vec::new();
        };
        let listed_at = paddock_proc::listing_started();
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, Self::tick_kind());
        // Each process's start time is read once and paired with its listed parent (paddock_proc), so a parent link is
        // followed only from an older process to a newer one: on Windows the orphans of an earlier holder of a pid name its
        // new holder as their parent (ADR 0033, CI run 8694).
        self.fallbacks = sys.processes().values().map(|p| (p.pid().as_u32(), bsd_fallback(p))).collect();
        let fallbacks = &self.fallbacks;
        self.table = paddock_proc::table_of_listing(
            listed_at,
            sys.processes().values().map(|p| {
                let mut row = paddock_proc::Listed::of(p);
                // macOS: another user's process, whose parent only the short BSD info gave.
                row.parent = row.parent.or_else(|| fallbacks.get(&row.pid).and_then(|f| f.parent));
                row
            }),
        );
        if let Some(nt) = &mut self.nt {
            let snapshot = nt.source.snapshot();
            let api = (*nt.tracker.state() == NtState::Unchecked)
                .then(|| nt.source.own_counters())
                .flatten();
            if let Some(message) = nt.tracker.update(snapshot, since, self.cores, api) {
                eprintln!("{message}");
            }
        }
        let unknown_user = self
            .sys
            .iter()
            .flat_map(|s| s.processes().values())
            .filter_map(Process::user_id)
            .any(|u| {
                self.users.as_ref().is_none_or(|users| users.get_user_by_id(u).is_none()) && well_known_account(&u.to_string()).is_none()
            });
        if unknown_user && self.users_read.elapsed() >= USERS_REFRESH {
            if let Some(users) = self.users.as_mut() {
                users.refresh();
            }
            self.users_read = Instant::now();
        }
        if self.own_user.is_none() {
            self.own_user = sysinfo::get_current_pid()
                .ok()
                .and_then(|me| self.sys.as_ref()?.process(me))
                .and_then(|p| p.user_id())
                .map(own_user_of);
        }
        let counted = self.sys.iter().flat_map(|s| s.processes().values()).map(|p| (which(p), counted(p)));
        let counted: std::collections::HashMap<_, _> = counted.collect();
        let rates = counted.iter().filter_map(|(which, now)| {
            let before = self.counted.get(which).copied();
            Some((*which, since?.rates(which, which.1, before, *now)?))
        });
        self.rates = rates.collect();
        self.counted = counted;
        let mut out: Vec<ProcessSample> = self
            .sys
            .iter()
            .flat_map(|s| s.processes().values())
            .map(|p| self.sample_of(p))
            .collect();
        out.sort_by_key(|p| p.pid);
        out
    }

    fn details(&mut self, target: ProcessRef) -> Result<ProcessDetails, PlatformError> {
        let pid = sysinfo::Pid::from_u32(target.pid);
        let kind = ProcessRefreshKind::nothing()
            .with_memory()
            .with_cmd(UpdateKind::Always)
            .with_cwd(UpdateKind::Always)
            .with_exe(UpdateKind::OnlyIfNotSet)
            .with_user(UpdateKind::OnlyIfNotSet)
            .with_tasks();
        let Some(sys) = self.sys.as_mut() else {
            return Err(PlatformError::Failed("The OS process table is unavailable.".into()));
        };
        sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[pid]), true, kind);
        let p = self.sys.as_ref().and_then(|s| s.process(pid)).ok_or_else(|| gone(target.pid))?;
        // sysinfo lists Linux threads as processes; a thread id is never a target.
        if p.thread_kind().is_some() {
            return Err(gone(target.pid));
        }
        let sample = self.sample_of(p);
        // The start as the list reads it: the library has none for some processes of other accounts.
        match (target.started, &sample.started) {
            (Some(wanted), Measured::Value(live)) if !same_start(*live, wanted) => return Err(gone(target.pid)),
            (Some(_), Measured::Unavailable { .. }) => {
                return Err(PlatformError::Failed(format!(
                    "The system does not tell when process {} started, so Dyno can't tell whether it is still the same one.",
                    target.pid
                )))
            }
            _ => {}
        }
        let exe = p.exe().map(Path::to_path_buf);
        let not_here = || "Not available on this OS".to_string();
        let mut details = ProcessDetails {
            process: sample,
            command_line: match p.cmd() {
                [] => ListOrReason::Unavailable(NOT_TOLD.into()),
                args => ListOrReason::capped(args.iter().map(|a| a.to_string_lossy().into_owned()).collect()),
            },
            cwd: p
                .cwd()
                .map(|c| c.to_string_lossy().into_owned())
                .filter(|c| !c.is_empty())
                .map_or_else(|| Reading::unavailable(NOT_TOLD), Reading::Available),
            priority: Reading::unavailable(not_read_yet()),
            affinity: Reading::unavailable(not_read_yet()),
            efficiency_mode: Reading::unavailable(not_read_yet()),
            threads: Reading::unavailable(not_read_yet()),
            handles: p.open_files().map_or_else(
                || Reading::unavailable(NOT_TOLD),
                |n| Reading::Available(u32::try_from(n).unwrap_or(u32::MAX)),
            ),
            parents: self.parents(p),
            signature: SignatureInfo::Unknown(not_here()),
            open_files: ListOrReason::Unavailable(not_here()),
            connections: ListOrReason::Unavailable(not_here()),
            modules: ListOrReason::Unavailable(not_here()),
            startup_source: Reading::unavailable(not_read_yet()),
        };
        self.probe.enrich(target, exe.as_deref(), &mut details);
        Ok(details)
    }
}

/// The parent a sample shows: the listed one only through a sound link ([`paddock_proc::parent_of`]).
fn sample_parent(table: &paddock_proc::Table, pid: Pid) -> Option<Pid> {
    paddock_proc::parent_of(table, pid)
}

/// The chain of parents of `pid` (nearest first) through sound links only, at most [`MAX_PARENT_DEPTH`].
fn parent_chain(table: &paddock_proc::Table, pid: Pid) -> Vec<Pid> {
    let mut out: Vec<Pid> = Vec::new();
    let mut next = sample_parent(table, pid);
    while let Some(pp) = next {
        if out.len() >= MAX_PARENT_DEPTH || out.contains(&pp) {
            break;
        }
        out.push(pp);
        next = sample_parent(table, pp);
    }
    out
}

/// Whether the system started this process: it is in the list, and the list names no parent. A parent that ended, or whose start time
/// can't be read, is a parent all the same.
fn has_no_parent(table: &paddock_proc::Table, pid: Pid) -> bool {
    table.get(&pid).is_some_and(|row| row.parent.is_none_or(|parent| parent == pid))
}

/// The chain as the page gets it. `complete`: the last of it has no parent.
fn parents_known(known: Vec<ParentLink>, complete: bool) -> ListOrReason<ParentLink> {
    if known.is_empty() && !complete {
        return ListOrReason::Unavailable("The program that started it has ended, or the system does not tell which one it was.".into());
    }
    ListOrReason::Items {
        items: known,
        truncated: !complete,
    }
}

#[cfg(test)]
mod parents_tests {
    use super::*;

    #[test]
    fn a_chain_that_ends_too_early_says_so() {
        let link = |pid| ParentLink { pid, name: "x".into() };
        let items = |items, truncated| ListOrReason::Items { items, truncated };
        assert_eq!(parents_known(vec![], true), items(vec![], false), "the system started it");
        assert!(matches!(parents_known(vec![], false), ListOrReason::Unavailable(_)));
        assert_eq!(parents_known(vec![link(1)], true), items(vec![link(1)], false));
        assert_eq!(parents_known(vec![link(9)], false), items(vec![link(9)], true));
    }
}

/// Why a detail is missing that the system tells for some processes only.
const NOT_TOLD: &str = "The system does not tell it for this process. It may belong to another account, or it has just ended.";

/// Why a detail is missing that the probe of this system doesn't look at.
fn not_read_yet() -> String {
    format!("Dyno does not read this on {} yet.", Os::this().name())
}

/// The error for a process that exited (or whose pid now belongs to another process).
pub(crate) fn gone(pid: Pid) -> PlatformError {
    PlatformError::NotFound(format!("Process {pid} has exited."))
}

/// How many processors the process list counts, else how many the system says when it is asked another way.
fn processors(listed: usize, asked: impl FnOnce() -> Result<usize, String>) -> Option<f32> {
    if listed > 0 {
        return Some(listed as f32);
    }
    asked()
        .inspect_err(|why| log::warn!("{why} What each process uses of the processor is not known then"))
        .ok()
        .map(|cores| cores as f32)
}

/// A percentage of one processor as a percentage of the whole machine.
pub fn normalise_cpu(per_core_pct: f32, cores: f32) -> f32 {
    if !per_core_pct.is_finite() || cores <= 0.0 {
        return 0.0;
    }
    (per_core_pct / cores).clamp(0.0, 100.0)
}

/// Maps sysinfo's status.
pub fn run_state(s: ProcessStatus) -> RunState {
    match s {
        ProcessStatus::Run => RunState::Running,
        ProcessStatus::Sleep | ProcessStatus::Idle => RunState::Sleeping,
        ProcessStatus::Stop => RunState::Suspended,
        _ => RunState::Other,
    }
}

/// Names of Windows service accounts that are not in the local user list.
pub fn well_known_account(sid: &str) -> Option<&'static str> {
    match sid {
        "S-1-5-18" => Some("SYSTEM"),
        "S-1-5-19" => Some("LOCAL SERVICE"),
        "S-1-5-20" => Some("NETWORK SERVICE"),
        "0" => Some("root"),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    /// Regression (ADR 0033, the class of CI run 8694): on Windows a parent pid outlives its process, so the orphans of an
    /// earlier holder of a pid named its new holder as their parent; Dyno showed them as that process's children (its
    /// sample's parent took sysinfo's pid with no start-time check).
    #[test]
    fn a_process_whose_parent_pid_was_handed_on_shows_no_parent() {
        use paddock_proc::{table_from, ProcEntry, StartTime};
        let entry = |pid, parent, started: u64| ProcEntry {
            pid,
            parent: Some(parent),
            rss: 1,
            started: Some(StartTime::from_micros(started)),
            is_thread: false,
        };
        // 10 holds a pid an earlier process (gone) had; 20 is that process's orphan, 30 is 10's own child, 40 is 30's.
        let table = table_from([
            entry(1, 0, 1),
            entry(10, 1, 100),
            entry(20, 10, 50),
            entry(30, 10, 200),
            entry(40, 30, 300),
        ]);
        assert_eq!(super::sample_parent(&table, 20), None, "the orphan is not 10's child");
        assert_eq!(super::sample_parent(&table, 30), Some(10));
        assert_eq!(super::parent_chain(&table, 40), vec![30, 10, 1]);
        assert!(super::parent_chain(&table, 20).is_empty());
    }

    use super::*;
    use dyno_core::process::UnavailableReason;

    /// A process list that answers with a fixed table.
    struct FixedList {
        table: Result<Vec<NtProcess>, NtError>,
        api: Option<ApiCounters>,
    }

    impl NtSource for FixedList {
        fn snapshot(&mut self) -> Result<Vec<NtProcess>, NtError> {
            self.table.clone()
        }
        fn own_counters(&mut self) -> Option<ApiCounters> {
            self.api
        }
    }

    fn own_record(ws: u64) -> NtProcess {
        NtProcess {
            pid: std::process::id(),
            parent: 1,
            session: 1,
            create_time: 1,
            user_time: 0,
            kernel_time: 0,
            working_set: ws,
            working_set_private: ws,
            read_bytes: 0,
            write_bytes: 0,
        }
    }

    #[test]
    fn the_system_process_list_is_checked_against_the_documented_counters_before_it_is_used() {
        let api = ApiCounters {
            cpu_time: 0,
            working_set: 1 << 20,
            read_bytes: 0,
            write_bytes: 0,
        };
        let mut good = SysinfoProcesses::new(Box::new(NoDetails)).with_nt(Box::new(FixedList {
            table: Ok(vec![own_record(1 << 20)]),
            api: Some(api),
        }));
        let listed = good.processes();
        assert!(!listed.is_empty());
        assert_eq!(good.nt.as_ref().unwrap().tracker.state(), &NtState::Active);
        let mut bad = SysinfoProcesses::new(Box::new(NoDetails)).with_nt(Box::new(FixedList {
            table: Ok(vec![own_record(1 << 40)]),
            api: Some(api),
        }));
        let listed = bad.processes();
        assert!(matches!(bad.nt.as_ref().unwrap().tracker.state(), NtState::Disabled(_)));
        let mine = listed.iter().find(|p| p.pid == std::process::id()).unwrap();
        assert!(mine.memory.copied().is_some(), "Dyno's own values come from its handle either way");
        let mut failing = SysinfoProcesses::new(Box::new(NoDetails)).with_nt(Box::new(FixedList {
            table: Err(NtError::Malformed),
            api: None,
        }));
        assert!(!failing.processes().is_empty());
        assert!(matches!(failing.nt.as_ref().unwrap().tracker.state(), NtState::Disabled(_)));
    }

    /// The list counts no processors, so each program's share would be that of one alone.
    #[test]
    fn without_the_number_of_processors_no_program_has_a_load() {
        assert_eq!(processors(8, || unreachable!("the list says it")), Some(8.0));
        assert_eq!(processors(0, || Ok(6)), Some(6.0));
        assert_eq!(processors(0, || Err("The system does not say.".into())), None);
        let mut list = SysinfoProcesses::new(Box::new(NoDetails));
        list.cores = None;
        list.processes();
        let mine = list.processes().into_iter().find(|p| p.pid == std::process::id()).unwrap();
        assert_eq!(
            mine.cpu.reason(),
            Some(UnavailableReason::NotSupported),
            "\"not yet\" would promise it for the next look"
        );
    }

    /// Regression (1.1.0): a program that had just begun was shown with a load of 0 %, the library's number at its first look.
    #[test]
    fn a_program_that_is_new_to_the_list_has_no_load_of_zero() {
        let me = std::process::id();
        let mut list = SysinfoProcesses::new(Box::new(NoDetails));
        let mut load = |forget: bool| {
            if forget {
                list.counted.retain(|(pid, _), _| *pid != me);
                // It began long before the last look.
                list.last = list.last.map(|(then, _)| (then, u64::MAX));
            }
            let mine = list.processes().into_iter().find(|p| p.pid == me).unwrap();
            mine.cpu.copied()
        };
        load(false);
        assert_eq!(load(true), None, "0 would be a load that nobody measured");
        // One that works has a load at one of the next looks.
        while load(false).is_some_and(|load| load <= 0.0) {}
        assert!(load(false).is_some_and(|load| (0.0..=100.0).contains(&load)));
    }

    #[test]
    fn mappings() {
        assert_eq!(normalise_cpu(400.0, 8.0), 50.0);
        assert_eq!(normalise_cpu(f32::NAN, 8.0), 0.0);
        assert_eq!(normalise_cpu(10.0, 0.0), 0.0);
        assert_eq!(normalise_cpu(1e6, 2.0), 100.0);
        assert_eq!(run_state(ProcessStatus::Run), RunState::Running);
        assert_eq!(run_state(ProcessStatus::Sleep), RunState::Sleeping);
        assert_eq!(run_state(ProcessStatus::Idle), RunState::Sleeping);
        assert_eq!(run_state(ProcessStatus::Stop), RunState::Suspended);
        assert_eq!(run_state(ProcessStatus::Zombie), RunState::Other);
        assert_eq!(well_known_account("S-1-5-18"), Some("SYSTEM"));
        assert_eq!(well_known_account("S-1-5-19"), Some("LOCAL SERVICE"));
        assert_eq!(well_known_account("S-1-5-20"), Some("NETWORK SERVICE"));
        assert_eq!(well_known_account("0"), Some("root"));
        assert_eq!(well_known_account("S-1-5-21-1"), None);
    }

    #[test]
    fn lists_this_machine_and_details_of_itself() {
        let mut s = SysinfoProcesses::new(Box::new(NoDetails));
        let first = s.processes();
        assert!(first.len() > 3);
        let me = std::process::id();
        let mine = first.iter().find(|p| p.pid == me).expect("own process listed");
        assert_eq!(mine.owner, Owner::Own, "the test process runs as the account that runs it");
        assert!(mine.started.copied().unwrap().0 > 0);
        assert!(mine.exe.is_some());
        let (cpu, read) = (mine.cpu.reason(), mine.disk_read_bps.reason());
        assert_eq!(
            (cpu, read),
            (Some(UnavailableReason::NotYet), Some(UnavailableReason::NotYet)),
            "one look is no rate"
        );
        let second = s.processes();
        let mine_now = second.iter().find(|p| p.pid == me).expect("own process listed");
        assert!(
            mine_now.cpu.value().is_some() && mine_now.disk_read_bps.value().is_some(),
            "{mine_now:?}"
        );
        assert!(second.iter().all(|p| p.cpu.copied().is_none_or(|c| (0.0..=100.0).contains(&c))));
        let d = s.details(mine.reference()).unwrap();
        assert_eq!(d.process.pid, me);
        assert!(d.command_line.items().is_some_and(|line| !line.is_empty()));
        assert!(
            d.parents.items().is_some_and(|links| !links.is_empty()),
            "the test runner has a parent"
        );
        // A reused pid (another start time) is not this process.
        let wrong = ProcessRef {
            pid: me,
            started: mine.started.copied().map(|t| t.plus(60_000)),
        };
        assert!(matches!(s.details(wrong), Err(PlatformError::NotFound(_))));
        let missing = ProcessRef {
            pid: u32::MAX - 7,
            started: mine.started.copied(),
        };
        assert!(matches!(s.details(missing), Err(PlatformError::NotFound(_))));
    }

    /// The control for [`dyno_core::process::is_program`]: Windows does list its idle time, by that number and name.
    #[cfg(windows)]
    #[test]
    fn windows_lists_its_idle_time_as_number_0() {
        let listed = SysinfoProcesses::new(Box::new(NoDetails)).processes();
        let idle: Vec<_> = listed
            .iter()
            .filter(|p| !dyno_core::process::is_program("windows", p.pid))
            .collect();
        assert!(
            matches!(idle[..], [p] if p.pid == 0 && p.name == dyno_core::process::IDLE_NAME),
            "{idle:?}"
        );
    }

    /// The system hides the start of another account's process from the library, and the list reads it another way. The details compared
    /// that start with "none", 1970, and said that a running process had exited.
    #[cfg(unix)]
    #[test]
    fn the_details_of_another_accounts_process_are_those_of_a_running_one() {
        let mut s = SysinfoProcesses::new(Box::new(NoDetails));
        let listed = s.processes().into_iter().find(|p| p.pid == 1).expect("process 1 always runs");
        let details = s.details(listed.reference()).expect("it runs");
        assert_eq!(details.process.started, listed.started);
    }

    /// A guard for WP-10: a thread id (a task of `/proc/<pid>/task`) is never listed as a process, also after `details` refreshed with
    /// tasks. It passes on sysinfo 0.40 without a code change: the list refresh there never keeps tasks.
    #[cfg(target_os = "linux")]
    #[test]
    fn threads_are_not_listed_as_processes() {
        let (stop, parked) = (
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            std::sync::Arc::new(std::sync::Barrier::new(5)),
        );
        let workers: Vec<_> = (0..4)
            .map(|_| {
                let (stop, parked) = (stop.clone(), parked.clone());
                std::thread::spawn(move || {
                    parked.wait();
                    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                        // clock: data — how often it looks whether it may end
                        std::thread::park_timeout(Duration::from_millis(20));
                    }
                })
            })
            .collect();
        parked.wait();
        let me = std::process::id();
        let tids: Vec<u32> = std::fs::read_dir("/proc/self/task")
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
            .filter(|t| *t != me)
            .collect();
        assert!(tids.len() >= 4, "the test process has its own threads: {tids:?}");
        let mut source = SysinfoProcesses::new(Box::new(NoDetails));
        let first = source.processes();
        // `details` refreshes with tasks, which puts the threads into sysinfo's table; the next list must not show them.
        let mine = first.iter().find(|p| p.pid == me).expect("own process listed").reference();
        source.details(mine).unwrap();
        let listed = source.processes();
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        for w in workers {
            w.thread().unpark();
            w.join().unwrap();
        }
        let leaked: Vec<u32> = listed.iter().map(|p| p.pid).filter(|p| tids.contains(p)).collect();
        assert!(leaked.is_empty(), "threads listed as processes: {leaked:?}");
        assert!(listed.iter().any(|p| p.pid == me), "the process itself is still listed");
    }
}
