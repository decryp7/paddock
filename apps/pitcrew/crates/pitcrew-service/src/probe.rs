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
    /// at again now with their command lines. One that has ended since the listing is no runner, and neither are the service's
    /// own short looks at the binary (`--version`, `generate-config`, `register`): those are told by the pids the service holds
    /// for them ([`crate::process::while_own_looks_held`]), not by their command lines, so one that ran beside a launch never
    /// refuses it (runs 8765 and 9635). Any other process whose command line cannot be read counts as a runner: a second copy is
    /// never started on a failed read.
    pub fn running_runner(&mut self, exe: &Path, except: Option<u32>) -> Option<RunningRunner> {
        let want = normalise(exe);
        // The lock is held from the listing to the verdict, so no look of ours starts or ends in between.
        crate::process::while_own_looks_held(|own| {
            let candidates: Vec<Pid> = self
                .processes()
                .filter(|(pid, _)| Some(pid.as_u32()) != except && !own.contains(&pid.as_u32()))
                .filter(|(_, p)| p.exe().is_some_and(|e| normalise(e) == want))
                .map(|(pid, _)| *pid)
                .collect();
            if candidates.is_empty() {
                return None;
            }
            let sys = self.sys.as_mut()?;
            sys.refresh_processes_specifics(
                ProcessesToUpdate::Some(&candidates),
                // A candidate that has ended since the listing drops out.
                true,
                ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always),
            );
            let processes = sys.processes();
            candidates.into_iter().find_map(|pid| {
                let p = processes.get(&pid)?;
                let command: Vec<String> = p.cmd().iter().map(|a| a.to_string_lossy().into_owned()).collect();
                // Asked after the command line was read, and only for one that could not be: an ended process stays listed, with no
                // command line, while any handle to it is open (Windows; Microsoft Learn, "Terminating a process"; nightly 9578).
                counts_as_runner(&command, || {
                    // conformance: pid-liveness — a candidate the identity cannot be read of (no start time): only the table's own look says more
                    paddock_proc::ProcessId::of(pid.as_u32())
                        .map_or_else(|| paddock_proc::presence(pid.as_u32()), paddock_proc::ProcessId::presence)
                })
                .then(|| RunningRunner {
                    pid: pid.as_u32(),
                    command,
                })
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

/// A runner another supervisor started: its pid and the command line it was read with (empty when the OS would not say).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunningRunner {
    /// The process id.
    pub pid: u32,
    /// The command line, program first.
    pub command: Vec<String>,
}

impl RunningRunner {
    /// The refusal of a launch, naming the process and how it was read (ER-27: the cause and the next step).
    pub fn refusal(&self) -> String {
        let how = if self.command.is_empty() {
            "its command line could not be read, so it counts as a runner".to_string()
        } else {
            format!("command line: {}", self.command.join(" "))
        };
        format!(
            "a runner from this folder already runs outside Pitcrew (process {}; {how}); stop the old supervisor (e.g. the GiteaRunnerDesktop scheduled task) so Pitcrew can start its own",
            self.pid
        )
    }
}

/// Whether a process of the runner binary with this command line is a runner: its `daemon` subcommand (the arguments
/// [`pitcrew_core::layout::daemon_args`] gives), or a command line that could not be read (unknown counts as a runner).
fn is_runner_daemon(cmd: &[String]) -> bool {
    cmd.is_empty() || cmd.iter().skip(1).any(|a| a == "daemon")
}

/// Whether a listed process is a runner: its command line says `daemon`, or could not be read and the process is not confirmed gone
/// (`look` is asked only then, so a process whose command line was read costs no look). An `Unknown` look counts as a runner: a second
/// copy is never started on a failed read.
fn counts_as_runner(cmd: &[String], look: impl FnOnce() -> paddock_proc::Presence) -> bool {
    is_runner_daemon(cmd) && !(cmd.is_empty() && look() == paddock_proc::Presence::Gone)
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

    /// An ended process stays listed, with no command line, while a handle to it is open (Windows, nightly 9578): with no command
    /// line it counts as a runner unless it is confirmed gone (an unreadable look counts as a runner), and the look is asked only
    /// when the command line could not be read.
    #[test]
    fn a_listed_process_with_no_command_line_is_a_runner_unless_it_is_confirmed_gone() {
        use paddock_proc::Presence::{Gone, Running, Unknown};
        let cmd = |a: &[&str]| a.iter().map(|s| (*s).to_string()).collect::<Vec<_>>();
        let never = || -> paddock_proc::Presence { panic!("a command line that was read needs no look at the end") };
        assert!(counts_as_runner(&[], || Running), "unreadable and running: a runner");
        assert!(
            counts_as_runner(&[], || Unknown),
            "unreadable and not known: a runner, never a second copy on a failed read"
        );
        assert!(!counts_as_runner(&[], || Gone), "unreadable and ended: no runner");
        assert!(counts_as_runner(&cmd(&["gitea-runner", "daemon"]), never));
        assert!(!counts_as_runner(&cmd(&["gitea-runner", "--version"]), never));
    }

    /// Regression (Windows runs 9635 and 9708, train av job 59521; runs 9578, 9605 and 9661 before them): the service's own look at
    /// the runner binary was taken for a runner when its command line could not be read, and the launch was refused. A look the
    /// service holds is never a runner, however its command line reads; the same program started by anyone else with `daemon` still
    /// is. The look carries `daemon` too, so its command line cannot tell it apart: only the pid the service holds can. It runs on
    /// Windows as well, where every one of those refusals happened.
    #[test]
    fn the_services_own_look_is_not_a_runner_but_a_stranger_with_daemon_is() {
        use std::io::{BufRead, BufReader};
        use std::process::Stdio;
        // The shell, a stranger that says "ready" once it runs and waits for its input to close, and a look that marks a file once it
        // runs and then waits: each with `daemon` as an argument of its own.
        let scratch = paddock_testkit::canonical_tempdir();
        std::fs::create_dir_all(&scratch).unwrap();
        let marker = scratch.join("running");
        let marker_text = marker.display().to_string();
        #[cfg(unix)]
        let (shell, stranger_args, look_args) = (
            Path::new("/bin/sh"),
            vec!["-c".to_string(), "echo ready; read x".into(), "daemon".into()],
            vec!["-c".to_string(), format!("touch '{marker_text}'; sleep 30 & wait"), "daemon".into()],
        );
        // `cmd /k` runs its command and then reads commands from its input until that closes; `rem` makes `daemon` an argument that
        // runs nothing. The look's `ping` only waits.
        #[cfg(windows)]
        let (shell, stranger_args, look_args) = (
            Path::new("cmd.exe"),
            ["/d", "/q", "/k", "echo", "ready", "&", "rem", "daemon"].map(String::from).to_vec(),
            [
                "/d",
                "/c",
                "type",
                "nul",
                ">",
                &marker_text,
                "&",
                "ping",
                "-n",
                "30",
                "127.0.0.1",
                ">nul",
                "&",
                "rem",
                "daemon",
            ]
            .map(String::from)
            .to_vec(),
        );
        #[allow(clippy::disallowed_methods, reason = "the test holds this child and ends it by closing its input")]
        let mut stranger = std::process::Command::new(shell)
            .args(&stranger_args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        // "ready" among its first lines (Windows may print an empty line first).
        let ready = BufReader::new(stranger.stdout.take().unwrap())
            .lines()
            .map_while(Result::ok)
            .take(5)
            .any(|l| l.trim() == "ready");
        // The program as the OS lists it for the running stranger (a system shell may be listed under another path).
        let mut probe = Probe::new();
        let listed_as = probe
            .processes()
            .find(|(pid, _)| pid.as_u32() == stranger.id())
            .and_then(|(_, p)| p.exe().map(Path::to_path_buf));
        let found = listed_as.as_deref().and_then(|exe| probe.running_runner(exe, None));
        drop(stranger.stdin.take());
        stranger.wait().unwrap();
        assert!(ready, "the stranger ran");
        let listed_as = listed_as.expect("the OS lists the stranger's program");
        assert!(
            found.is_some(),
            "positive control: a program with `daemon` that is not ours is a runner"
        );

        // Our own look: the same shape, started through the service's way of running a tool, judged once it runs.
        let mut cmd = crate::process::quiet_command(shell);
        cmd.args(&look_args);
        let guard = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let mut seen = None;
        let err = crate::process::run_until(cmd, 0, |pid| {
            let running = marker.exists() || std::time::Instant::now() > guard;
            if running {
                seen = Some((pid, Probe::new().running_runner(&listed_as, None).map(|r| r.pid)));
            }
            running
        })
        .unwrap_err();
        assert!(matches!(err, crate::error::Error::TimedOut { .. }), "{err}");
        let (pid, runner) = seen.unwrap();
        assert!(marker.exists(), "the look ran");
        assert_ne!(runner, Some(pid), "the service's own look is not a runner outside Pitcrew");
    }

    #[test]
    fn the_refusal_names_the_process_and_how_it_was_read() {
        let read = RunningRunner {
            pid: 7,
            command: vec!["gitea-runner".into(), "daemon".into()],
        };
        assert!(
            read.refusal().contains("process 7; command line: gitea-runner daemon)"),
            "{}",
            read.refusal()
        );
        let unread = RunningRunner {
            pid: 8,
            command: Vec::new(),
        };
        assert!(
            unread.refusal().contains("process 8; its command line could not be read"),
            "{}",
            unread.refusal()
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
