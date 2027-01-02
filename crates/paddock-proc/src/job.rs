//! Windows: every supervised child goes into a job object of its own with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (plan
//! X54). The job's handle lives in the [`Supervised`](crate::Supervised) value, so when it is dropped, or when the app
//! exits or crashes and Windows closes its handles, every process in the job ends: the child and the helpers it started,
//! even those that left its process tree (an orphan's parent pid no longer leads back to the child, so `taskkill /T`
//! cannot find it, but the job still holds it). From Dyno's `dyno-ipc` `job.rs`.
#![cfg_attr(
    not(test),
    deny(
        clippy::let_underscore_must_use,
        clippy::let_underscore_future,
        clippy::let_underscore_untyped
    )
)]
#![allow(unsafe_code)]

use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::Child;
use std::ptr::null;
use windows_sys::Win32::Foundation::ERROR_MORE_DATA;
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION,
    JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
    JOBOBJECT_BASIC_AND_IO_ACCOUNTING_INFORMATION, JOBOBJECT_BASIC_PROCESS_ID_LIST,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicAndIoAccountingInformation,
    JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation, QueryInformationJobObject,
    SetInformationJobObject, TerminateJobObject,
};

/// A kill-on-close job; closing its handle (on drop) ends every process in it.
pub(crate) struct Job(OwnedHandle);

/// How one query of the job's id list ended.
pub(crate) enum Query {
    /// The list fit the buffer.
    Done,
    /// More processes than the buffer holds (the buffer has the first ones).
    MoreData,
    /// The job could not be queried.
    Failed,
}

/// Reads the id list through `query`, which fills the given buffer (header, then ids). A full buffer is not a failure: the
/// ids that were filled count (a tree of more than [`crate::MAX_TREE`] processes is measured by its first ones).
pub(crate) fn pids_with(query: impl FnOnce(&mut [u64]) -> Query) -> Option<Vec<u32>> {
    // The list header is two u32 and then the ids (usize); a u64 buffer is aligned for it.
    let mut buf = vec![0u64; 1 + crate::MAX_TREE];
    match query(&mut buf) {
        Query::Failed => return None,
        Query::Done | Query::MoreData => {}
    }
    let list = buf.as_ptr().cast::<JOBOBJECT_BASIC_PROCESS_ID_LIST>();
    // SAFETY: the buffer is at least as large and as aligned as the list header; the query wrote the count of ids it filled,
    // and the count is clamped to the room the buffer has.
    unsafe {
        let n = ((*list).NumberOfProcessIdsInList as usize).min(crate::MAX_TREE);
        let ids = (&raw const (*list).ProcessIdList).cast::<usize>();
        Some((0..n).map(|i| *ids.add(i) as u32).collect())
    }
}

/// Who is in a job.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Members {
    /// Those that could be looked at.
    pub(crate) ids: Vec<crate::ProcessId>,
    /// The pids of the others, and why they could not be.
    pub(crate) unread: Vec<(u32, String)>,
}

impl Members {
    /// These run, and of the others it is not known.
    fn left(self) -> crate::Leftover {
        let one =
            |(pid, why): &(u32, String)| format!("process {pid} could not be looked at: {why}");
        let others: Vec<String> = self.unread.iter().map(one).collect();
        crate::Leftover::made(self.ids, (!others.is_empty()).then(|| others.join("; ")))
    }
}

/// [`Job::members`] over the job's list and what looks at one of it. One that can't be looked at may just have been ending: it counts only
/// if the job still lists it after that.
fn members_of(
    pids: impl Fn() -> Option<Vec<u32>>,
    look_at: impl Fn(u32) -> io::Result<Option<crate::ProcessId>>,
) -> Option<Members> {
    let (mut ids, mut unread) = (Vec::new(), Vec::new());
    for pid in pids()? {
        match look_at(pid) {
            Ok(found) => ids.extend(found),
            Err(why) => unread.push((pid, why.to_string())),
        }
    }
    if !unread.is_empty() {
        let still = pids()?;
        unread.retain(|(pid, _)| still.contains(pid));
    }
    Some(Members { ids, unread })
}

/// Who is left in a job that was never seen empty: `named` was read then, and `pids` reads its list once more.
fn left_in(
    named: Option<crate::Leftover>,
    pids: impl FnOnce() -> Option<Vec<u32>>,
) -> crate::Leftover {
    match named {
        Some(left) if left != crate::Leftover::Nobody => left,
        // The last ones left between the two readings.
        _ if pids().is_some_and(|pids| pids.is_empty()) => crate::Leftover::Nobody,
        _ => crate::Leftover::NotKnown(
            "the system does not say which programs are left in the job".into(),
        ),
    }
}

impl Job {
    /// The ids of the processes in the job (the child and every helper it started, even orphans), read from the job itself:
    /// no walk of the machine's process list. At most [`crate::MAX_TREE`] ids; `None` when the job cannot be queried.
    pub(crate) fn pids(&self) -> Option<Vec<u32>> {
        let handle = self.0.as_raw_handle();
        pids_with(|buf| {
            // SAFETY: `buf` is a live u64 buffer of the size passed; the job handle is valid while `self` lives.
            let ok = unsafe {
                QueryInformationJobObject(
                    handle,
                    JobObjectBasicProcessIdList,
                    buf.as_mut_ptr().cast(),
                    std::mem::size_of_val(buf) as u32,
                    std::ptr::null_mut(),
                )
            };
            if ok != 0 {
                Query::Done
            } else if io::Error::last_os_error().raw_os_error() == Some(ERROR_MORE_DATA as i32) {
                Query::MoreData
            } else {
                Query::Failed
            }
        })
    }

    /// The members of the job by identity: each id of [`Job::pids`] whose process, opened by handle, is still in the job
    /// (a member that ended and whose pid was handed on is left out). `None` when the job cannot be queried.
    pub(crate) fn members(&self) -> Option<Members> {
        let job = self.0.as_raw_handle();
        members_of(|| self.pids(), |pid| crate::sys::identity_in_job(pid, job))
    }

    /// Who is in the job now, without the console hosts Windows itself put there.
    pub(crate) fn programs(&self) -> crate::Leftover {
        let Some(found) = self.members() else {
            return crate::Leftover::NotKnown("the system does not say who is in the job".into());
        };
        let listed = crate::sys::process_list();
        Members {
            ids: crate::look::programs(found.ids, |id| id.pid(), listed.as_deref()),
            unread: crate::look::programs(found.unread, |u| u.0, listed.as_deref()),
        }
        .left()
    }

    /// Puts `child` into a new kill-on-close job. Processes it starts afterwards join the job too (nested jobs: Windows 8
    /// and later, also when the app itself runs in a job).
    pub(crate) fn assign(child: &Child, commit_limit: Option<u64>) -> io::Result<Job> {
        let job = Job::create(commit_limit)?;
        job.add(child)?;
        Ok(job)
    }

    /// Puts `child` into this job too (a process may be in several jobs: nested jobs, Windows 8 and later). A scope's one
    /// job takes in each of its children this way (ADR 0119).
    pub(crate) fn add(&self, child: &Child) -> io::Result<()> {
        // SAFETY: both handles are valid; the child's stays open while `child` lives.
        if unsafe { AssignProcessToJobObject(self.0.as_raw_handle(), child.as_raw_handle()) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// From now on the job's processes outlive it: closing its handle ends nothing.
    pub(crate) fn let_go(&self) -> io::Result<()> {
        let info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        // SAFETY: `info` is a valid structure of the size passed, for the class passed; no limit flag is set.
        let set = unsafe {
            SetInformationJobObject(
                self.0.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if set == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// What the job's processes have used, the ended ones included; `None` when the job cannot be queried.
    pub(crate) fn totals(&self) -> Option<crate::look::TreeTotals> {
        let used: JOBOBJECT_BASIC_AND_IO_ACCOUNTING_INFORMATION =
            self.query(JobObjectBasicAndIoAccountingInformation)?;
        // 100 ns units.
        let hundreds = used.BasicInfo.TotalUserTime + used.BasicInfo.TotalKernelTime;
        Some(crate::look::TreeTotals {
            cpu_micros: u64::try_from(hundreds).ok()? / 10,
            io: Some(crate::usage::IoBytes {
                read: used.IoInfo.ReadTransferCount,
                written: used.IoInfo.WriteTransferCount,
                other: used.IoInfo.OtherTransferCount,
            }),
        })
    }

    /// One information class of the job, read into its structure.
    fn query<T: Default>(
        &self,
        class: windows_sys::Win32::System::JobObjects::JOBOBJECTINFOCLASS,
    ) -> Option<T> {
        let mut info = T::default();
        // SAFETY: `info` is a live structure of the size passed; its caller names the class whose structure `T` is.
        let ok = unsafe {
            QueryInformationJobObject(
                self.0.as_raw_handle(),
                class,
                (&raw mut info).cast(),
                std::mem::size_of::<T>() as u32,
                std::ptr::null_mut(),
            )
        };
        (ok != 0).then_some(info)
    }

    /// A new, empty kill-on-close job, optionally with a per-process commit limit.
    pub(crate) fn create(commit_limit: Option<u64>) -> io::Result<Job> {
        // SAFETY: no attributes, no name; the handle is owned below.
        let h = unsafe { CreateJobObjectW(null(), null()) };
        if h.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: a fresh, valid handle nobody else owns.
        let job = unsafe { OwnedHandle::from_raw_handle(h) };
        let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        // A crash in the child ends it rather than waiting on a Windows Error Reporting dialog nobody sees.
        info.BasicLimitInformation.LimitFlags =
            JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
        if let Some(limit) = commit_limit {
            // An allocation past the limit fails in the child at once (Rust aborts it), however fast it allocates.
            info.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_PROCESS_MEMORY;
            info.ProcessMemoryLimit = usize::try_from(limit).unwrap_or(usize::MAX);
        }
        // SAFETY: `info` is a valid structure of the size passed, for the class passed.
        let set = unsafe {
            SetInformationJobObject(
                job.as_raw_handle(),
                JobObjectExtendedLimitInformation,
                (&raw const info).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if set == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(Job(job))
    }
}

impl Job {
    /// Ends every process in the job now, through the job's handle: no pid is looked up, so none can have been handed on
    /// (ADR 0033). The job stays open; closing it later ends whatever joined since.
    pub(crate) fn terminate(&self) {
        // SAFETY: a valid job handle owned by `self`.
        // conformance: pid-kill — a job handle this value owns: no pid is looked up
        if unsafe { TerminateJobObject(self.0.as_raw_handle(), 1) } == 0 {
            log::warn!(
                "Could not end the job of a child: {}",
                io::Error::last_os_error()
            );
        }
    }

    /// Who is left in the job after [`Job::terminate`]: a process that is ended stays in the list for a moment.
    pub(crate) fn left(&self) -> crate::Leftover {
        for look in 0..crate::tree::LOOKS {
            if self.pids().is_some_and(|pids| pids.is_empty()) {
                return crate::Leftover::Nobody;
            }
            // pace: as for a process group; LOOKS bounds the wait
            std::thread::sleep(crate::tree::pause_of(look));
        }
        left_in(self.members().map(Members::left), || self.pids())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes a list header with `count` ids that are `1..=count` (as the kernel does) into `buf`.
    fn fill(buf: &mut [u64], count: usize) {
        buf[0] = (count as u64) << 32 | count as u64;
        for (i, slot) in buf.iter_mut().skip(1).take(count).enumerate() {
            *slot = i as u64 + 1;
        }
    }

    /// A member that can't be looked at is said, unless it has left the job by then; one that is gone is nobody.
    #[test]
    fn a_member_that_cannot_be_looked_at_is_not_known_and_named() {
        let id = |pid| crate::ProcessId::new(pid, crate::StartTime::from_micros(1));
        let look_at = |pid| match pid {
            1 => Ok(Some(id(1))),
            2 => Ok(None),
            _ => Err(io::Error::from_raw_os_error(5)),
        };
        let seen = |first: &[u32], then: &[u32]| {
            let asked = std::cell::Cell::new(false);
            let pids = || Some(if asked.replace(true) { then } else { first }.to_vec());
            members_of(pids, look_at).unwrap().left()
        };
        use crate::Leftover;
        assert_eq!(seen(&[2], &[2]), Leftover::Nobody);
        assert_eq!(seen(&[1, 2], &[]), Leftover::Programs(vec![id(1)], None));
        assert_eq!(seen(&[3], &[]), Leftover::Nobody);
        let unread = seen(&[3], &[3]);
        assert!(
            matches!(&unread, Leftover::NotKnown(why) if why.contains("process 3 ")),
            "{unread:?}"
        );
        let both = seen(&[1, 3], &[1, 3]);
        assert!(
            matches!(&both, Leftover::Programs(ids, Some(why)) if *ids == [id(1)] && why.contains("process 3 ")),
            "{both:?}"
        );
    }

    /// That nobody is named means "nobody" only when the job's list is empty too.
    #[test]
    fn a_job_that_was_not_empty_has_nobody_only_when_its_list_says_so() {
        use crate::Leftover;
        let not_known = |left: Leftover| matches!(left, Leftover::NotKnown(_));
        for named in [None, Some(Leftover::Nobody)] {
            assert_eq!(left_in(named.clone(), || Some(vec![])), Leftover::Nobody);
            assert!(not_known(left_in(named.clone(), || Some(vec![7]))));
            assert!(not_known(left_in(named, || None)));
        }
        let one = crate::ProcessId::new(7, crate::StartTime::from_micros(1));
        let one = Leftover::Programs(vec![one], None);
        assert_eq!(left_in(Some(one.clone()), || Some(vec![])), one);
    }

    /// The system's own answers: nobody has the first number, this program is in no such job, and the system process says nothing to a user
    /// without an administrator's rights.
    #[test]
    fn nobody_is_told_apart_from_one_that_cannot_be_looked_at() {
        const SYSTEM: u32 = 4;
        let job = Job::create(None).unwrap();
        let look_at = |pid| crate::sys::identity_in_job(pid, job.0.as_raw_handle());
        assert_eq!(look_at(u32::MAX - 7).unwrap(), None);
        assert_eq!(look_at(std::process::id()).unwrap(), None);
        let refused = crate::sys::pid_exists(SYSTEM) == crate::sys::Exists::Refused;
        assert_eq!(look_at(SYSTEM).is_err(), refused);
        // Whatever rights this program has: asked about something that is no job, the system has no answer.
        let no_job = std::fs::File::open(std::env::current_exe().unwrap()).unwrap();
        let answer = crate::sys::identity_in_job(std::process::id(), no_job.as_raw_handle());
        assert!(answer.is_err(), "{answer:?}");
    }

    #[test]
    fn a_full_buffer_gives_the_ids_that_were_filled_and_a_failure_gives_none() {
        let ids = pids_with(|b| {
            fill(b, crate::MAX_TREE);
            Query::MoreData
        })
        .unwrap();
        assert_eq!(ids.len(), crate::MAX_TREE);
        assert_eq!(ids.first(), Some(&1));
        let few = pids_with(|b| {
            fill(b, 3);
            Query::Done
        });
        assert_eq!(few, Some(vec![1, 2, 3]));
        assert_eq!(pids_with(|_| Query::Failed), None);
    }

    /// measure: a program outside the job starts one in it, and the job ends as soon as it lists that one. What does the start say? Both sides
    /// take a number, so the order is known.
    #[test]
    fn measure_a_start_whose_job_ends_meanwhile() {
        use std::sync::atomic::{AtomicBool, AtomicU32, Ordering::SeqCst};
        const MOST: u32 = 60;
        for round in 0..MOST {
            let job = Job::create(None).unwrap();
            let (order, is_answered) = (AtomicU32::new(0), AtomicBool::new(false));
            let (asked, answer, answered, ended) = std::thread::scope(|s| {
                let ender = s.spawn(|| {
                    while job.pids().unwrap().is_empty() && !is_answered.load(SeqCst) {
                        std::hint::spin_loop();
                    }
                    let begins = order.fetch_add(1, SeqCst);
                    job.terminate();
                    (begins, order.fetch_add(1, SeqCst))
                });
                let asked = order.fetch_add(1, SeqCst);
                let answer = start_in(&job);
                let answered = order.fetch_add(1, SeqCst);
                is_answered.store(true, SeqCst);
                (asked, answer, answered, ender.join().unwrap())
            });
            println!(
                "start {round}: asked {asked}, the end began {} and was done {}, answered {answered}: {answer:?}",
                ended.0, ended.1
            );
            if let Err(why) = answer {
                assert_eq!(why.raw_os_error(), Some(5));
                assert!(asked < ended.0 && ended.0 < answered);
                return;
            }
        }
        panic!("not measured: no start was refused in {MOST}");
    }

    /// Starts this test binary in `job`, with a test that does nothing.
    fn start_in(job: &Job) -> io::Result<()> {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Foundation::CloseHandle;
        use windows_sys::Win32::System::Threading::{
            CREATE_NO_WINDOW, CreateProcessW, DeleteProcThreadAttributeList,
            EXTENDED_STARTUPINFO_PRESENT, InitializeProcThreadAttributeList,
            PROC_THREAD_ATTRIBUTE_JOB_LIST, PROCESS_INFORMATION, STARTUPINFOEXW,
            UpdateProcThreadAttribute,
        };
        let exe = std::env::current_exe().unwrap();
        let mut line: Vec<u16> = [
            std::ffi::OsStr::new("\""),
            exe.as_os_str(),
            std::ffi::OsStr::new("\" --exact testchild::helper_main"),
        ]
        .iter()
        .flat_map(|part| part.encode_wide())
        .chain([0])
        .collect();
        let handles = [job.0.as_raw_handle()];
        let mut room = 0;
        // SAFETY: the first call only says how much room a list of one needs. The list, the handle and the command line live until the end of this
        // function, and both handles of the new program are closed once.
        unsafe {
            InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &raw mut room);
            let mut list = vec![0_u64; room.div_ceil(8)];
            let list = list.as_mut_ptr().cast();
            assert!(InitializeProcThreadAttributeList(list, 1, 0, &raw mut room) != 0);
            let set = UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_JOB_LIST as usize,
                handles.as_ptr().cast(),
                std::mem::size_of_val(&handles),
                std::ptr::null_mut(),
                null(),
            );
            assert!(set != 0);
            let mut start = STARTUPINFOEXW::default();
            start.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
            start.lpAttributeList = list;
            let mut made = PROCESS_INFORMATION::default();
            let ok = CreateProcessW(
                null(),
                line.as_mut_ptr(),
                null(),
                null(),
                0,
                CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT,
                null(),
                null(),
                (&raw const start).cast(),
                &raw mut made,
            );
            let answer = if ok == 0 {
                Err(io::Error::last_os_error())
            } else {
                Ok(())
            };
            DeleteProcThreadAttributeList(list);
            if ok != 0 {
                CloseHandle(made.hThread);
                CloseHandle(made.hProcess);
            }
            answer
        }
    }
}
