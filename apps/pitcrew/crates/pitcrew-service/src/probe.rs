//! What the service looks up about processes and the machine: whether a runner has job processes, whether a runner
//! binary already runs outside Pitcrew, the machine's CPU, memory and free disk, and the service's own cost.
//!
//! One `sysinfo` snapshot is refreshed per supervision tick (every few seconds), not per question.

use crate::process_watch::Seen;
use pitcrew_core::jobs::is_job_process;
use pitcrew_core::metrics::{permille, MachineSample};
use pitcrew_core::process_track::ProcessMeta;
use pitcrew_core::time::Timestamp;
use pitcrew_core::usage::{ProcessInfo, Usage, UsageTracker};
use std::path::Path;

/// Most processes of one runner described with names and command lines per tick (the rest still count in the usage).
pub const MAX_DESCRIBED: usize = 512;
use pitcrew_core::disk_guard::SpaceCache;
use sysinfo::{Disks, Pid, ProcessRefreshKind, ProcessesToUpdate, RefreshKind, System, UpdateKind};

/// The process and machine snapshot.
pub struct Probe {
    /// `None` when sysinfo could not start (logged once): the process table is then empty and the machine reads zero.
    sys: Option<System>,
    /// The last listing as parents and identities (paddock_proc): which parent links are sound.
    table: paddock_proc::Table,
    /// `None` when the volume list could not be read (logged): free space is then unknown.
    disks: Option<Disks>,
    space: SpaceCache,
    cpus: usize,
}

impl Default for Probe {
    fn default() -> Self {
        Self::new()
    }
}

impl Probe {
    /// A probe with a first snapshot.
    pub fn new() -> Self {
        let sys = System::new_with_specifics(RefreshKind::nothing())
            .inspect_err(|why| {
                eprintln!("pitcrew-service: warning: the OS process table is unavailable (sysinfo): {why}; no process is seen")
            })
            .ok();
        let disks = Disks::new_with_refreshed_list()
            .inspect_err(|why| {
                eprintln!("pitcrew-service: warning: the volume list is unavailable (sysinfo): {why}; free space is unknown")
            })
            .ok();
        let mut p = Probe {
            sys,
            table: paddock_proc::Table::default(),
            disks,
            space: SpaceCache::default(),
            cpus: std::thread::available_parallelism().map_or(1, std::num::NonZero::get),
        };
        p.refresh_processes();
        p
    }

    /// Refreshes the process list (names, parents, executables, CPU) and reads each listed process's start time once, so
    /// a parent link is followed only from an older process to a newer one ([`paddock_proc::parent_of`]).
    pub fn refresh_processes(&mut self) {
        let Some(sys) = self.sys.as_mut() else { return };
        let listed_at = paddock_proc::listing_started();
        sys.refresh_processes_specifics(
            ProcessesToUpdate::All,
            true,
            ProcessRefreshKind::nothing()
                .with_exe(UpdateKind::OnlyIfNotSet)
                .with_cpu()
                .with_memory(),
        );
        let listed: Vec<paddock_proc::Listed> = self.processes().map(|(_, p)| paddock_proc::Listed::of(p)).collect();
        self.table = paddock_proc::table_of_listing(listed_at, listed);
    }

    /// The processes of the last refresh, without threads: on Linux sysinfo lists every thread (task) as an entry of
    /// its own, with the process's executable and parent, so a thread id could be taken for a process id (and
    /// signalled, adopted or counted twice).
    fn processes(&self) -> impl Iterator<Item = (&Pid, &sysinfo::Process)> {
        // Threads are not processes (Linux lists them), and a zombie has already exited: it only waits for its parent
        // to reap it (in a container without an init it may never be), so it uses nothing and must never be stopped
        // or counted again.
        self.sys
            .iter()
            .flat_map(|sys| sys.processes().iter())
            .filter(|(_, p)| p.thread_kind().is_none() && p.status() != sysinfo::ProcessStatus::Zombie)
    }

    /// Logical cores of the machine (the denominator of every CPU share).
    pub fn cpus(&self) -> usize {
        self.cpus
    }

    /// The process table as of the last refresh: ids, parents, process groups, CPU time and resident memory.
    pub fn process_table(&self) -> Vec<ProcessInfo> {
        self.processes()
            .map(|(pid, p)| {
                info_of(
                    &self.table,
                    pid.as_u32(),
                    process_group(pid.as_u32()),
                    p.accumulated_cpu_time(),
                    p.memory(),
                )
            })
            .collect()
    }

    /// Names, executables, command lines and start times of the runner's `members` (the runner itself first), at most
    /// [`MAX_DESCRIBED`]. Command lines are read once per process (`OnlyIfNotSet`), for these processes only.
    pub fn process_metas(&mut self, runner_pid: u32, members: &[ProcessInfo], usage: &UsageTracker) -> Vec<ProcessMeta> {
        let mut ordered: Vec<&ProcessInfo> = members.iter().collect();
        ordered.sort_by_key(|p| (p.pid != runner_pid, p.pid));
        ordered.truncate(MAX_DESCRIBED);
        let pids: Vec<Pid> = ordered.iter().map(|p| Pid::from_u32(p.pid)).collect();
        let Some(sys) = self.sys.as_mut() else {
            return Vec::new();
        };
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&pids),
            false,
            ProcessRefreshKind::nothing()
                .with_exe(UpdateKind::OnlyIfNotSet)
                .with_cmd(UpdateKind::OnlyIfNotSet),
        );
        ordered
            .into_iter()
            .map(|info| {
                let p = sys.process(Pid::from_u32(info.pid));
                // The exact start the OS gives for this pid now (rule 53): the identity a later stop compares again before it
                // signals. sysinfo's whole seconds are not used for identity.
                let started = paddock_proc::ProcessId::of(info.pid).map(|id| id.started().as_micros());
                ProcessMeta {
                    pid: info.pid,
                    ppid: info.ppid,
                    name: p.map_or_else(String::new, |p| p.name().to_string_lossy().into_owned()),
                    exe: p.and_then(|p| p.exe()).map(|e| e.display().to_string()),
                    command: p.map_or_else(String::new, |p| {
                        p.cmd().iter().map(|a| a.to_string_lossy()).collect::<Vec<_>>().join(" ")
                    }),
                    started_ms: started.map(|us| us / 1000),
                    started_micros: started,
                    cpu_permille: usage.share_of(info.pid),
                    mem_bytes: info.rss_bytes,
                }
            })
            .collect()
    }

    /// What the process `id` is now: [`Seen::Same`] only when its pid still belongs to it (the pid's holder started at the
    /// held time), [`Seen::Gone`] when nothing runs under it, a zombie, or the pid was handed on, and [`Seen::Unverified`]
    /// when the OS could not say (the process table or the holder's start time could not be read). Unknown counts as alive:
    /// a process is never ended because a read failed.
    pub fn seen(&self, id: paddock_proc::ProcessId) -> Seen {
        seen_from(id.presence())
    }

    /// Whether `pid` has child processes that belong to a job (its console host does not).
    pub fn has_job_children(&self, pid: u32) -> bool {
        has_job_children_in(
            &self.table,
            pid,
            self.processes().map(|(child, p)| (child.as_u32(), p.name().to_string_lossy())),
        )
    }

    /// A running process (other than `except`) whose executable is `exe`.
    pub fn running_binary(&self, exe: &Path, except: Option<u32>) -> Option<u32> {
        let want = normalise(exe);
        self.processes()
            .filter(|(pid, _)| Some(pid.as_u32()) != except)
            .find(|(_, p)| p.exe().is_some_and(|e| normalise(e) == want))
            .map(|(pid, _)| pid.as_u32())
    }

    /// A runner (`exe` running as `daemon`) other than `except`: the processes of the last listing with that executable, looked
    /// at again now with their command lines. The service's own short looks at the binary (`--version`, `register`) are no
    /// runner, so one that ran beside a launch never refuses it (run 8765). A command line that cannot be read counts as a
    /// runner while the process has not ended: a second copy is never started on a failed read. The process's end is asked of
    /// its own identity after the command line was read, because a process that ended since the listing can stay listed (Windows:
    /// while any handle to it is open, sysinfo's own among them; Microsoft Learn, "Terminating a process") with 0 threads and no
    /// command line, and asking before the read leaves the same race (nightly 9578). The one found is described for the log
    /// ([`RunnerSighting`]).
    pub fn running_runner(&mut self, exe: &Path, except: Option<u32>) -> Option<RunnerSighting> {
        let want = normalise(exe);
        let candidates: Vec<Pid> = self
            .processes()
            .filter(|(pid, _)| Some(pid.as_u32()) != except)
            .filter(|(_, p)| p.exe().is_some_and(|e| normalise(e) == want))
            .map(|(pid, _)| *pid)
            .collect();
        if candidates.is_empty() {
            return None;
        }
        let sys = self.sys.as_mut()?;
        sys.refresh_processes_specifics(
            ProcessesToUpdate::Some(&candidates),
            // A candidate the process table no longer lists drops out. A listed one may still have ended (see above).
            true,
            ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
        );
        let processes = sys.processes();
        let table = &self.table;
        candidates.into_iter().find_map(|pid| {
            let p = processes.get(&pid)?;
            let cmd: Vec<String> = p.cmd().iter().map(|a| a.to_string_lossy().into_owned()).collect();
            let look = std::cell::Cell::new(None);
            let counts = counts_as_runner(&cmd, || {
                let l = look_at(table, pid.as_u32());
                look.set(Some(l));
                l
            });
            counts.then(|| RunnerSighting {
                pid: pid.as_u32(),
                parent: paddock_proc::parent_of(table, pid.as_u32()),
                command_read: !cmd.is_empty(),
                look: look.get(),
            })
        })
    }

    /// A machine sample (without the runners' share, which the supervisor adds); `disk_of` names a folder on the disk to report.
    pub fn machine(&mut self, now: Timestamp, disk_of: &Path) -> MachineSample {
        let (cpu, mem_used_bytes, mem_total_bytes) = match self.sys.as_mut() {
            Some(sys) => {
                sys.refresh_cpu_usage();
                sys.refresh_memory();
                (permille(sys.global_cpu_usage() / 100.0), sys.used_memory(), sys.total_memory())
            }
            None => (permille(0.0), 0, 0),
        };
        let (free, total) = self.disk_space(disk_of, now).unwrap_or((0, 0));
        MachineSample {
            at: now,
            cpu_permille: cpu,
            cpu_peak_permille: cpu,
            mem_used_bytes,
            mem_total_bytes,
            disk_free_bytes: free,
            disk_total_bytes: total,
            runners: Usage::default(),
        }
    }

    /// Free and total bytes of the disk holding `path`. The OS is asked at most once a minute per disk
    /// ([`SpaceCache`]); in between the last reading is returned.
    pub fn disk_space(&mut self, path: &Path, now: Timestamp) -> Option<(u64, u64)> {
        let disks = self.disks.as_mut()?;
        let key = path.to_string_lossy().to_string();
        self.space.get(&key, now, || {
            disks.refresh(true);
            let target = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            let target = normalise(&target);
            disks
                .iter()
                .filter(|d| target.starts_with(&normalise(d.mount_point())))
                .max_by_key(|d| d.mount_point().as_os_str().len())
                .map(|d| (d.available_space(), d.total_space()))
        })
    }

    /// The service's own CPU (per mille of the whole machine) and memory.
    pub fn own_usage(&self) -> (u32, u64) {
        let me = Pid::from_u32(std::process::id());
        let Some(sys) = self.sys.as_ref() else {
            return (0, 0);
        };
        let cpus = sys.cpus().len().max(1) as f32;
        sys.process(me)
            .map(|p| (permille(p.cpu_usage() / 100.0 / cpus), p.memory()))
            .unwrap_or((0, 0))
    }
}

/// A runner process [`Probe::running_runner`] found, as the log line of a refused launch describes it (ER-27).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RunnerSighting {
    /// Its process id.
    pub pid: u32,
    /// Its parent process id through a sound link only ([`paddock_proc::parent_of`]); `None` when the listing cannot vouch for it.
    pub parent: Option<u32>,
    /// Whether its command line was read (it is then a `daemon`).
    pub command_read: bool,
    /// What the OS said of whether it had ended, asked only when the command line was not read; `None` when not asked.
    pub look: Option<paddock_proc::Presence>,
}

impl std::fmt::Display for RunnerSighting {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "process {}", self.pid)?;
        match self.parent {
            Some(parent) => write!(f, ", parent {parent}")?,
            None => write!(f, ", parent unknown")?,
        }
        write!(f, ", command line {}", if self.command_read { "read" } else { "not read" })?;
        match self.look {
            Some(paddock_proc::Presence::Gone) => write!(f, ", ended"),
            Some(paddock_proc::Presence::Running) => write!(f, ", not ended (running)"),
            Some(paddock_proc::Presence::Unknown) => write!(f, ", not ended (the OS could not say)"),
            None => Ok(()),
        }
    }
}

/// What the OS says now of a listed candidate: its identity is the pid with the start time the listing recorded, else the one the OS
/// gives now, else only the pid (the table's three-valued look). Unknown is never gone (rule 53).
fn look_at(table: &paddock_proc::Table, pid: u32) -> paddock_proc::Presence {
    let id = table
        .get(&pid)
        .and_then(|row| row.started)
        .map(|started| paddock_proc::ProcessId::new(pid, started))
        .or_else(|| paddock_proc::ProcessId::of(pid));
    match id {
        Some(id) => id.presence(),
        // conformance: pid-liveness — a candidate whose start time cannot be read has no identity to hold; the look stays three-valued
        None => paddock_proc::presence(pid),
    }
}

/// One listed process as the usage tree sees it. Its parent is the one `table` gives through a sound link only
/// ([`paddock_proc::parent_of`]): a parent pid is only a number, and on Windows the orphans of an earlier holder of a
/// runner's pid name the runner as their parent (CI run 8694 counted 178 such processes, 4.2 GB, as the runner's job).
fn info_of(table: &paddock_proc::Table, pid: u32, pgid: Option<u32>, cpu_time_ms: u64, rss_bytes: u64) -> ProcessInfo {
    ProcessInfo {
        pid,
        ppid: paddock_proc::parent_of(table, pid),
        pgid,
        cpu_time_ms,
        rss_bytes,
    }
}

/// Whether a process of the runner binary with this command line is a runner: its `daemon` subcommand (the arguments
/// [`pitcrew_core::layout::daemon_args`] gives), or a command line that could not be read (unknown counts as a runner;
/// [`counts_as_runner`] adds the one exception, a process that has ended).
fn is_runner_daemon(cmd: &[String]) -> bool {
    cmd.is_empty() || cmd.iter().skip(1).any(|a| a == "daemon")
}

/// Whether a candidate with this command line (empty when it could not be read) is a runner. A command line that was read decides
/// by its `daemon` subcommand. One that could not be read counts as a runner unless the candidate has ended (`look`, asked only
/// then): a second copy is never started on a failed read, but a process that ended since the listing and is only still listed
/// (Windows, while any handle to it is open) has no command line and runs nothing. An unreadable look (`Unknown`) is not an end.
fn counts_as_runner(cmd: &[String], look: impl FnOnce() -> paddock_proc::Presence) -> bool {
    if cmd.is_empty() {
        look() != paddock_proc::Presence::Gone
    } else {
        is_runner_daemon(cmd)
    }
}

/// Whether one of the `listed` processes (pid and name, from the listing `table` was made of) is a child of `pid` through a
/// sound link and, by its name, a job's.
fn has_job_children_in(table: &paddock_proc::Table, pid: u32, listed: impl IntoIterator<Item = (u32, impl AsRef<str>)>) -> bool {
    listed
        .into_iter()
        .any(|(child, name)| paddock_proc::parent_of(table, child) == Some(pid) && is_job_process(name.as_ref()))
}

/// The process group of `pid` (Unix); `None` when it is gone or the platform has no groups.
#[cfg(unix)]
fn process_group(pid: u32) -> Option<u32> {
    let pid = i32::try_from(pid).ok()?;
    nix::unistd::getpgid(Some(nix::unistd::Pid::from_raw(pid)))
        .ok()
        .and_then(|g| u32::try_from(g.as_raw()).ok())
}

/// Windows has no process groups; the tree is the parent-pid tree there.
#[cfg(not(unix))]
fn process_group(_pid: u32) -> Option<u32> {
    None
}

/// A path for comparison: `\\?\` dropped, separators unified, case-insensitive on Windows.
fn normalise(p: &Path) -> String {
    let s = p.display().to_string();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s).replace('\\', "/");
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test builds its scratch path from the OS temp folder and removes it"
    )]
    fn sees_its_own_process_and_the_machine() {
        let mut p = Probe::new();
        // Other processes may run this test binary at the same time (nextest runs every test in its own process), so
        // the binary is found running, and the excluded process is never the answer.
        let exe = std::env::current_exe().unwrap();
        assert!(p.running_binary(&exe, None).is_some());
        assert_ne!(p.running_binary(&exe, Some(std::process::id())), Some(std::process::id()));
        assert!(!p.has_job_children(u32::MAX));
        let m = p.machine(Timestamp(1), &std::env::temp_dir());
        assert!(m.mem_total_bytes > 0);
        assert!(m.disk_total_bytes > 0, "{m:?}");
        let (_, mem) = p.own_usage();
        assert!(mem > 0);
        assert!(p.cpus() >= 1);
        let me = std::process::id();
        let mine = p
            .process_table()
            .into_iter()
            .find(|r| r.pid == me)
            .expect("this process is in the table");
        assert!(mine.rss_bytes > 0 && mine.ppid.is_some());
        if cfg!(unix) {
            assert!(mine.pgid.is_some());
        }
    }

    /// Regression (CI run 8694, Windows): the orphans of an earlier holder of the runner's pid still named it as their
    /// parent, so the usage tree counted them (178 processes, 4.2 GB) and the runner stayed Busy with its own job child
    /// gone; `usage_follows_the_runner_and_the_processes_it_started` waited 40 s for "the exited child is no longer counted".
    #[test]
    fn a_runner_whose_pid_was_handed_on_does_not_count_the_old_holders_orphans() {
        use paddock_proc::{table_from, ProcEntry, StartTime};
        let entry = |pid, parent, started: u64| ProcEntry {
            pid,
            parent: Some(parent),
            rss: 1,
            started: Some(StartTime::from_micros(started)),
            is_thread: false,
        };
        let runner = 10;
        // Pid 10 was a compiler client that started a server (20) and ended; the server and its compilers (21, 22) keep
        // parent pid 10. The runner then got pid 10 and started its job (30).
        let orphans = [entry(20, runner, 50), entry(21, 20, 60), entry(22, 20, 70)];
        let mut rows = vec![entry(runner, 1, 100), entry(1, 0, 1)];
        rows.extend(orphans);
        let names = |table: &paddock_proc::Table| -> Vec<(u32, &'static str)> {
            table.keys().map(|&pid| (pid, if pid == 1 { "init" } else { "job" })).collect()
        };
        let members = |table: &paddock_proc::Table| {
            let infos: Vec<ProcessInfo> = table.keys().map(|&pid| info_of(table, pid, None, 0, 1)).collect();
            let mut m: Vec<u32> = pitcrew_core::usage::tree_members(runner, &infos).iter().map(|p| p.pid).collect();
            m.sort_unstable();
            m
        };

        // After the job's child exited (the order the supervision test sees it fail in).
        let after = table_from(rows.iter().copied());
        assert_eq!(members(&after), vec![runner], "the exited child is no longer counted");
        assert!(
            !has_job_children_in(&after, runner, names(&after)),
            "the old holder's orphans are not the runner's job"
        );

        let during = table_from(rows.iter().copied().chain([entry(30, runner, 200)]));
        assert_eq!(
            members(&during),
            vec![runner, 30],
            "the job's child counts with the runner, the orphans do not"
        );
        assert!(
            has_job_children_in(&during, runner, names(&during)),
            "the job's child makes the runner busy"
        );
    }

    /// Regression (Windows run 8765, 21 of 60 runs 10 s slow): the service's own `--version` look at the runner binary, started
    /// beside the first launch, was taken for "a runner from this folder already runs outside Pitcrew"; the launch was refused
    /// and waited the 10 s backoff.
    #[test]
    fn the_services_own_look_at_the_binary_is_not_a_runner_outside_pitcrew() {
        let cmd = |a: &[&str]| a.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        assert!(
            !is_runner_daemon(&cmd(&["gitea-runner", "--version"])),
            "the version check this service started"
        );
        assert!(!is_runner_daemon(&cmd(&[
            "gitea-runner",
            "--config",
            "c.yaml",
            "register",
            "--no-interactive"
        ])));
        assert!(
            is_runner_daemon(&cmd(&["gitea-runner", "daemon", "--config", "c.yaml"])),
            "a runner another supervisor started"
        );
        assert!(
            is_runner_daemon(&[]),
            "unknown counts as a runner: never start a second copy on a failed read"
        );
    }

    #[test]
    fn paths_compare_loosely() {
        assert_eq!(normalise(Path::new(r"\\?\C:\x\y")), normalise(Path::new("C:/x/y")));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn threads_are_not_processes() {
        // Regression: on Linux sysinfo lists each thread as an entry with the same exe; `running_binary` returned a
        // thread id and the usage tree counted a process once per thread.
        let (stop, rx) = std::sync::mpsc::channel::<()>();
        let rx = std::sync::Arc::new(std::sync::Mutex::new(rx));
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let rx = rx.clone();
                std::thread::spawn(move || {
                    let _ = rx.lock().map(|r| r.recv());
                })
            })
            .collect();
        std::thread::sleep(std::time::Duration::from_millis(100));
        let me = std::process::id();
        let tids: Vec<u32> = std::fs::read_dir("/proc/self/task")
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
            .filter(|t| *t != me)
            .collect();
        assert!(tids.len() >= 4, "{tids:?}");
        let probe = Probe::new();
        let table = probe.process_table();
        assert_eq!(table.iter().filter(|p| p.pid == me).count(), 1);
        assert!(table.iter().all(|p| !tids.contains(&p.pid)), "a thread is listed as a process");
        let exe = std::env::current_exe().unwrap();
        let found = probe.running_binary(&exe, None).unwrap();
        assert!(!tids.contains(&found), "{found} is a thread id");
        drop(stop);
        for t in threads {
            let _ = t.join();
        }
    }
}

/// What the OS's look at a held identity says ([`paddock_proc::ProcessId::presence`]): the pid's holder is compared with
/// the held start time exactly, so no tolerance of any size is involved.
fn seen_from(look: paddock_proc::Presence) -> Seen {
    match look {
        paddock_proc::Presence::Running => Seen::Same,
        paddock_proc::Presence::Gone => Seen::Gone,
        paddock_proc::Presence::Unknown => Seen::Unverified,
    }
}

#[cfg(test)]
mod runner_look_tests {
    use super::*;
    use paddock_proc::Presence::{Gone, Running, Unknown};

    /// Run by the tests below in a copy of this test binary: ends when its stdin closes. In a normal run (no marker) it does nothing.
    #[test]
    fn helper_ends_when_stdin_closes() {
        if std::env::var_os("PITCREW_PROBE_HELPER").is_some() {
            let _ = std::io::copy(&mut std::io::stdin(), &mut std::io::sink());
        }
    }

    /// Windows lists a process that ended while any handle to it is open (the probe's own listing, the parent's `Child`), with 0
    /// threads and no command line read (nightly 9578): such a candidate is gone, not "unknown counts as a runner".
    #[test]
    fn a_candidate_without_a_command_line_counts_only_when_it_has_not_ended() {
        let none: Vec<String> = Vec::new();
        assert!(!counts_as_runner(&none, || Gone), "ended: no runner, the launch goes on");
        assert!(
            counts_as_runner(&none, || Running),
            "unreadable and alive: a second copy is never started on a failed read"
        );
        assert!(counts_as_runner(&none, || Unknown), "unreadable and not known to have ended counts");
        let cmd = |a: &[&str]| a.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        assert!(counts_as_runner(&cmd(&["gitea-runner", "daemon"]), || panic!(
            "a command line that was read asks nothing"
        )));
        assert!(!counts_as_runner(&cmd(&["gitea-runner", "--version"]), || panic!(
            "a command line that was read asks nothing"
        )));
    }

    /// Child ended, handle kept: the runner binary in a folder of its own is started with a non-daemon argument and a piped stdin,
    /// listed by the probe (which opens a handle on Windows), ended by closing stdin, and its `Child` is neither waited for nor
    /// dropped. `running_runner` must not take it for a runner. Controls: the same binary alive as `daemon` is found.
    #[test]
    #[allow(
        clippy::disallowed_methods,
        reason = "a test builds its scratch folder under the OS temp folder and removes it"
    )]
    fn a_runner_look_child_that_ended_with_its_handle_kept_is_no_runner() {
        use std::process::Stdio;
        let dir = std::env::temp_dir().join(format!("pitcrew-probe-ended-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join(format!("gitea-runner{}", std::env::consts::EXE_SUFFIX));
        std::fs::copy(std::env::current_exe().unwrap(), &exe).unwrap();
        let exe = std::fs::canonicalize(&exe).unwrap();
        let start = |extra: Option<&str>| {
            let mut c = paddock_proc::command(&exe);
            c.args([
                "--exact",
                "probe::runner_look_tests::helper_ends_when_stdin_closes",
                "--nocapture",
                "--test-threads=1",
            ]);
            c.args(extra);
            c.env("PITCREW_PROBE_HELPER", "1")
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
            c.spawn().unwrap()
        };
        let mut plain = start(None);
        let mut daemon = start(Some("daemon"));
        let plain_id = paddock_proc::ProcessId::of(plain.id()).unwrap();
        let mut probe = Probe::new();
        assert_eq!(
            probe.running_runner(&exe, None).map(|r| r.pid),
            Some(daemon.id()),
            "control: the live daemon is a runner (and the look sees the thing)"
        );
        drop(plain.stdin.take());
        // Windows: the handle is signaled (the table cannot say, which is what is under test); elsewhere the unreaped child is a zombie.
        #[cfg(windows)]
        let ended = paddock_testkit_start::wait_exited(plain_id, paddock_testkit_start::HANG_GUARD);
        #[cfg(not(windows))]
        let ended = paddock_testkit::poll_until_within(paddock_testkit_start::HANG_GUARD, || plain_id.has_ended());
        assert!(ended, "the child ended");
        // `plain` is not waited for: its handle is open, so Windows still lists it.
        let found = probe.running_runner(&exe, Some(daemon.id())).map(|r| r.pid);
        drop(daemon.stdin.take());
        let _ = daemon.wait();
        let _ = plain.wait();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(found, None, "an ended child with its handle kept is no runner");
    }
}

#[cfg(test)]
mod seen_tests {
    use super::*;
    use paddock_proc::{Presence, ProcessId, StartTime};

    #[test]
    fn the_looks_map_to_what_the_service_does_next() {
        assert_eq!(seen_from(Presence::Running), Seen::Same);
        assert_eq!(seen_from(Presence::Gone), Seen::Gone);
        assert_eq!(
            seen_from(Presence::Unknown),
            Seen::Unverified,
            "a failed read is never taken for gone"
        );
    }

    /// The held identity is compared exactly: this test process is the same process, the same pid with another start is a
    /// recycled pid, and a pid nobody holds is gone.
    #[test]
    fn a_held_identity_is_the_same_process_only_by_its_exact_start() {
        let me = ProcessId::of(std::process::id()).unwrap();
        assert_eq!(seen_from(me.presence()), Seen::Same);
        let micros = me.started().as_micros();
        for off in [1_000_000, 1] {
            let other = ProcessId::new(me.pid(), StartTime::from_micros(micros + off));
            assert_eq!(seen_from(other.presence()), Seen::Gone, "{off} µs off is another process");
        }
        assert_eq!(
            seen_from(ProcessId::new(u32::MAX, StartTime::from_micros(micros)).presence()),
            Seen::Gone
        );
    }
}
