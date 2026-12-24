//! One look at a program and everything it started, process by process: for a recorder that says what each of them used. The hang
//! detector wants one sum ([`crate::tree_progress`]); this gives the rows behind it.
#![cfg_attr(
    not(test),
    deny(
        clippy::let_underscore_must_use,
        clippy::let_underscore_future,
        clippy::let_underscore_untyped
    )
)]

use crate::identity::ProcessId;
use crate::usage::{CpuSample, IoBytes, MAX_TREE, OsSource, ProcessSource};
use std::collections::HashSet;

/// One process of a tree at one moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TreeRow {
    /// The process.
    pub id: ProcessId,
    /// The process of the same look that started it; `None` for a root, and for one whose parent has ended.
    pub parent: Option<ProcessId>,
    /// What it has used; `None` when it could not be read.
    pub sample: Option<CpuSample>,
    /// The memory it holds ([`crate::process_memory`]).
    pub memory: Option<u64>,
    /// Its threads, waiting ones too.
    pub threads: Option<u32>,
}

/// What a tree has used, as the system itself counts it: on Windows all its processes, the ended ones included; on Unix the program and
/// what it waited for (on macOS without those children's bytes). A sum of looks can hold more, so the larger one is the better.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TreeTotals {
    /// CPU time, microseconds.
    pub cpu_micros: u64,
    /// Bytes moved; `None` when the system did not say.
    pub io: Option<IoBytes>,
}

/// The rows of `roots` that still run and of everything below them, each process once, at most [`MAX_TREE`]. By identity as every
/// tree walk (ADR 0033): a root whose pid was handed on gives nothing.
pub fn tree_rows(source: &impl ProcessSource, roots: &[ProcessId]) -> Vec<TreeRow> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    let mut frontier: Vec<(ProcessId, Option<ProcessId>)> = roots
        .iter()
        .rev()
        .filter(|r| source.started(r.pid()) == Some(r.started()))
        .map(|r| (*r, None))
        .collect();
    while let Some((id, parent)) = frontier.pop() {
        if out.len() >= MAX_TREE {
            break;
        }
        if !seen.insert(id.pid()) {
            continue;
        }
        out.push(row(source, id, parent));
        frontier.extend(source.children(id).into_iter().map(|kid| (kid, Some(id))));
    }
    // A root that is also below another one has its parent there.
    out
}

fn row(source: &impl ProcessSource, id: ProcessId, parent: Option<ProcessId>) -> TreeRow {
    let sample = source
        .cpu_sample(id.pid())
        .filter(|s| s.started.is_none_or(|t| t == id.started()));
    TreeRow {
        id,
        parent,
        sample,
        memory: source.memory(id.pid()),
        threads: sample.and_then(|s| s.threads),
    }
}

/// Looks at one supervised program, from any thread ([`crate::Supervised::looker`]). It holds nothing that keeps the program alive or ends it,
/// but on Windows the job it runs in: drop it before the child is let go.
#[derive(Clone)]
pub struct Looker {
    root: ProcessId,
    #[cfg(windows)]
    job: Option<std::sync::Arc<crate::job::Job>>,
}

impl Looker {
    pub(crate) fn new(
        root: ProcessId,
        #[cfg(windows)] job: Option<std::sync::Arc<crate::job::Job>>,
    ) -> Looker {
        Looker {
            root,
            #[cfg(windows)]
            job,
        }
    }

    /// Looks at a program this process started without a [`crate::Supervised`], by its processes' parents alone: on Windows without the job.
    pub fn of(root: ProcessId) -> Looker {
        Looker::new(
            root,
            #[cfg(windows)]
            None,
        )
    }

    /// The program.
    pub fn root(&self) -> ProcessId {
        self.root
    }

    /// One look. `known` are processes of earlier looks: one whose parent has ended is found through its own identity. On Windows the
    /// job names every process of the tree, whatever its parent, but not Windows' own console hosts.
    pub fn look(&self, known: &[ProcessId]) -> Vec<TreeRow> {
        let source = OsSource::default();
        #[cfg(windows)]
        if let Some(members) = self.job.as_ref().and_then(|j| j.members()) {
            return job_rows(&source, members, crate::sys::process_list().as_deref());
        }
        let mut roots = vec![self.root];
        roots.extend(known.iter().filter(|k| **k != self.root));
        tree_rows(&source, &roots)
    }

    /// The system's own count, also after the program has ended, until it is reaped.
    pub fn totals(&self) -> Option<TreeTotals> {
        #[cfg(windows)]
        return self.job.as_ref().and_then(|j| j.totals());
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        {
            // Our own child that is not reaped yet: its pid is still its own.
            let (cpu_micros, io) = crate::sys::final_count(self.root.pid())?;
            Some(TreeTotals { cpu_micros, io })
        }
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        None
    }
}

/// One process of a listing of the machine.
#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy)]
pub(crate) struct Listed {
    pub(crate) pid: u32,
    pub(crate) parent: u32,
    pub(crate) threads: u32,
    /// Whether it is Windows' console host. The system starts one beside a console program that gets no window, in the same job, and ends
    /// it with that program: no tool asked for it, so it is no program of a tree and no helper that was left behind.
    pub(crate) console_host: bool,
}

/// Whether the program `name` is Windows' console host. The listing's name is asked: one that is only just starting, or ending, cannot be
/// asked for its name itself (CI run 11786).
#[cfg(any(windows, test))]
pub(crate) fn is_console_host(name: &[u16]) -> bool {
    String::from_utf16_lossy(name).eq_ignore_ascii_case("conhost.exe")
}

/// The members of a job that are programs, by a listing taken after them: one it does not name has ended since. All of them without one.
#[cfg(any(windows, test))]
pub(crate) fn programs(members: Vec<ProcessId>, listed: Option<&[Listed]>) -> Vec<ProcessId> {
    // A helper program of the register is no program of a tree (the one rule of `helper::without_helpers`), so the job's rows, what it
    // left behind and what it measures never name one.
    let members = crate::helper::without_helpers(members);
    let Some(listed) = listed else {
        return members;
    };
    let named: HashSet<u32> = listed
        .iter()
        .filter(|l| !l.console_host)
        .map(|l| l.pid)
        .collect();
    members
        .into_iter()
        .filter(|m| named.contains(&m.pid()))
        .collect()
}

/// The rows of a job's members that are programs, their parents looked up among themselves in one listing.
#[cfg(any(windows, test))]
fn job_rows(
    source: &impl ProcessSource,
    members: Vec<ProcessId>,
    listed: Option<&[Listed]>,
) -> Vec<TreeRow> {
    let members = programs(members, listed);
    let of: std::collections::HashMap<u32, Listed> = listed
        .unwrap_or_default()
        .iter()
        .map(|l| (l.pid, *l))
        .collect();
    let by_pid: std::collections::HashMap<u32, ProcessId> =
        members.iter().map(|m| (m.pid(), *m)).collect();
    members
        .iter()
        .take(MAX_TREE)
        .map(|m| {
            // A parent pid may have been handed on: only an older member can have started this one.
            let own = of.get(&m.pid());
            let parent = own
                .and_then(|l| by_pid.get(&l.parent))
                .filter(|p| **p != *m && p.started() <= m.started())
                .copied();
            TreeRow {
                threads: own.map(|l| l.threads),
                ..row(source, *m, parent)
            }
        })
        .collect()
}

/// The file name of the program `id` runs now, `None` when it is gone. A program may become another one (`exec`): ask again.
pub fn program_name(id: ProcessId) -> Option<String> {
    let name = crate::sys::program_name_of(id.pid())?;
    // Read by pid: it is this process's only if the pid is still its own afterwards (rule 53).
    (ProcessId::of(id.pid()) == Some(id)).then_some(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::identity::StartTime;
    use crate::usage::Table;

    /// Processes as (pid, start, parent).
    struct Fake(&'static [(u32, u64, u32)]);

    fn id(pid: u32, started: u64) -> ProcessId {
        ProcessId::new(pid, StartTime::from_micros(started))
    }

    impl ProcessSource for Fake {
        fn memory(&self, pid: u32) -> Option<u64> {
            Some(u64::from(pid) * 100)
        }
        fn listed_children(&self, pid: u32) -> Vec<u32> {
            self.0
                .iter()
                .filter(|p| p.2 == pid && p.0 != pid)
                .map(|p| p.0)
                .collect()
        }
        fn started(&self, pid: u32) -> Option<StartTime> {
            self.0
                .iter()
                .find(|p| p.0 == pid)
                .map(|p| StartTime::from_micros(p.1))
        }
        fn cpu_sample(&self, pid: u32) -> Option<CpuSample> {
            // Pid 4 answers with another process's start.
            let started = if pid == 4 {
                Some(StartTime::from_micros(999))
            } else {
                self.started(pid)
            };
            Some(CpuSample {
                micros: u64::from(pid),
                started,
                stopped: None,
                waited_micros: None,
                io: None,
                threads: Some(pid * 2),
            })
        }
        fn table(&self) -> Table {
            Table::new()
        }
    }

    fn pairs(rows: &[TreeRow]) -> Vec<(u32, Option<u32>)> {
        let mut p: Vec<_> = rows
            .iter()
            .map(|r| (r.id.pid(), r.parent.map(ProcessId::pid)))
            .collect();
        p.sort_unstable();
        p
    }

    #[test]
    fn a_look_names_each_process_once_with_the_one_that_started_it() {
        // 5 is an orphan of an earlier look, 6 its child; 7 is older than the parent it names, so it is a stranger.
        let src = Fake(&[
            (2, 10, 1),
            (3, 20, 2),
            (4, 30, 3),
            (5, 15, 1),
            (6, 40, 5),
            (7, 5, 2),
        ]);
        let rows = tree_rows(&src, &[id(2, 10), id(3, 20), id(5, 15), id(9, 1)]);
        assert_eq!(
            pairs(&rows),
            [
                (2, None),
                (3, Some(2)),
                (4, Some(3)),
                (5, None),
                (6, Some(5))
            ]
        );
        let four = rows.iter().find(|r| r.id.pid() == 4).unwrap();
        assert_eq!(
            (four.sample, four.memory, four.threads),
            (None, Some(400), None),
            "a stranger's reading"
        );
        assert!(
            tree_rows(&src, &[id(2, 11)]).is_empty(),
            "the pid was handed on"
        );
    }

    #[test]
    fn a_console_host_is_told_by_its_name() {
        let of = |name: &str| is_console_host(&name.encode_utf16().collect::<Vec<_>>());
        assert!(of("conhost.exe") && of("ConHost.EXE"));
        assert!(!of("cc.exe") && !of(""));
    }

    /// Processes of a listing as (pid, parent, console host).
    fn listing(of: &[(u32, u32, bool)]) -> Vec<Listed> {
        of.iter()
            .map(|&(pid, parent, console_host)| Listed {
                pid,
                parent,
                threads: pid + 1,
                console_host,
            })
            .collect()
    }

    #[test]
    fn a_jobs_member_keeps_only_a_parent_that_is_older_and_in_the_job() {
        let src = Fake(&[(2, 10, 0), (3, 20, 0), (4, 5, 0)]);
        let all = vec![id(2, 10), id(3, 20), id(4, 5)];
        let listed = listing(&[(2, 1, false), (3, 2, false), (4, 2, false)]);
        let rows = job_rows(&src, all, Some(&listed));
        assert_eq!(pairs(&rows), [(2, None), (3, Some(2)), (4, None)]);
        let threads: Vec<_> = rows.iter().map(|r| r.threads).collect();
        assert_eq!(threads, [Some(3), Some(4), Some(5)], "the listing's");
        assert_eq!(
            pairs(&job_rows(&src, vec![id(3, 20)], None)),
            [(3, None)],
            "without a listing nothing is left out"
        );
    }

    #[test]
    fn a_console_host_and_a_member_that_ended_since_are_no_programs_of_a_job() {
        let src = Fake(&[(2, 10, 0), (3, 20, 0), (4, 30, 0), (5, 40, 0)]);
        let all = vec![id(2, 10), id(3, 20), id(4, 30), id(5, 40)];
        // 3 is the host of 2; 5 is not listed any more.
        let listed = listing(&[(2, 1, false), (3, 2, true), (4, 2, false)]);
        assert_eq!(
            programs(all.clone(), Some(&listed)),
            [id(2, 10), id(4, 30)],
            "what is left behind"
        );
        assert_eq!(
            pairs(&job_rows(&src, all, Some(&listed))),
            [(2, None), (4, Some(2))]
        );
    }
}
