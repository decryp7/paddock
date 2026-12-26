//! A helper beside the typed tool. The front becomes the tool, so nothing is left of it that could write down how the tool ended: this helper
//! is made before, and looks at the tool from outside.
//!
//! It is a copy of this process (`fork`), which costs a small part of what the start of a program costs. It is nobody's child, so a tool that
//! waits for its children never meets it, and it leaves the caller's session and closes the caller's files and streams: no key, no closed
//! window and no reader of the tool's output has to do with it. It ends when the tool has ended and the record is written.
//!
//! **How the tool ended** is told by the system to a process that is not its parent: on macOS to every process that may signal it (kqueue,
//! `NOTE_EXITSTATUS`), on Linux from 6.15 on (`PIDFD_GET_INFO`). An older Linux only says that it ended, and so does the record.

use paddock_proc::ProcessId;
use std::fs::File;
use std::io::{Error, ErrorKind, PipeReader, PipeWriter, Read, Result};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::ExitStatusExt;
use std::process::ExitStatus;

/// What the front waits at most for a helper to look, in milliseconds. A tool that ends at once can end before that: without the wait 22 of
/// 9,000 records had no exit code, 60 calls at a time (docs/benchmarks.md). The helper touches no disk until then, so the end of this time is
/// only for one that the machine does not let run, or that somebody has paused; the tool then starts all the same.
const LOOKS: libc::c_int = 100;

/// This process, as its helper sees it.
pub struct Tool(Result<OwnedFd>);

impl Tool {
    /// Waits for its end, however long it runs.
    ///
    /// # Errors
    ///
    /// Why nobody can say how it ended.
    pub fn end(self) -> Result<ExitStatus> {
        ended(&self.0?)
    }
}

/// Runs `work` in a helper beside this process, whose number the tool will have. Returns as soon as the helper looks at it.
///
/// # Errors
///
/// When there is no helper; nothing of `work` was done then.
pub fn beside(work: impl FnOnce(Tool)) -> Result<()> {
    let me = ProcessId::of(std::process::id())
        .ok_or_else(|| Error::other("this process cannot be looked at"))?;
    if threads()? != 1 {
        return Err(Error::other(
            "a process with more than one thread is not copied",
        ));
    }
    let (mut looks, say) = std::io::pipe()?;
    // SAFETY: this process has one thread, so no lock and no memory of it is in the middle of a change: its copy goes on as it would itself.
    match unsafe { libc::fork() } {
        -1 => Err(Error::last_os_error()),
        0 => {
            // SAFETY: as above. The one in between ends at once and runs nothing that is registered for the end of this program.
            unsafe {
                if libc::fork() == 0 {
                    drop(looks);
                    helper(me, say, work);
                }
                libc::_exit(0)
            }
        }
        between => {
            drop(say);
            reap(between);
            wait_until_it_looks(&mut looks)
        }
    }
}

/// How many threads this process has.
#[cfg(target_os = "macos")]
fn threads() -> Result<i32> {
    // SAFETY: a structure of numbers, for which zeros are valid.
    let mut info: libc::proc_taskinfo = unsafe { std::mem::zeroed() };
    let size = libc::c_int::try_from(size_of::<libc::proc_taskinfo>()).map_err(Error::other)?;
    // SAFETY: it writes at most `size` bytes into the structure it is given.
    let got = unsafe {
        libc::proc_pidinfo(
            libc::getpid(),
            libc::PROC_PIDTASKINFO,
            0,
            (&raw mut info).cast(),
            size,
        )
    };
    if got == size {
        Ok(info.pti_threadnum)
    } else {
        Err(Error::last_os_error())
    }
}

#[cfg(not(target_os = "macos"))]
fn threads() -> Result<i32> {
    i32::try_from(std::fs::read_dir("/proc/self/task")?.count()).map_err(Error::other)
}

/// Takes note of the end of `between`, so that the tool has no ended child that it never started.
fn reap(between: libc::pid_t) {
    // SAFETY: a child of this process; its status is asked for by nobody.
    while unsafe { libc::waitpid(between, std::ptr::null_mut(), 0) } == -1
        && Error::last_os_error().kind() == ErrorKind::Interrupted
    {}
}

fn wait_until_it_looks(looks: &mut PipeReader) -> Result<()> {
    let mut one = libc::pollfd {
        fd: looks.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one structure, which lives until it returns.
    if unsafe { libc::poll(&raw mut one, 1, LOOKS) } <= 0 {
        // It has not come to it yet. The tool starts.
        return Ok(());
    }
    // Nothing to read: it ended before it could look.
    looks.read_exact(&mut [0])
}

/// The helper from its first moment to its end. It never returns into the program that it is a copy of.
fn helper(me: ProcessId, say: PipeWriter, work: impl FnOnce(Tool)) -> ! {
    let all = std::panic::AssertUnwindSafe(|| {
        // Before anything else: a helper that cannot let go of the caller's streams must not live.
        leave_the_caller(say)?;
        let tool = Tool(watch(me));
        looks_now()?;
        crate::front::as_left::keep_only_the_name();
        work(tool);
        Ok::<(), Error>(())
    });
    // conformance: dropped-error — it has no stream to say it on; until the look, the program that waits for it sees its end
    let failed = !matches!(std::panic::catch_unwind(all), Ok(Ok(())));
    // SAFETY: it ends this process and runs nothing that is registered for the end of the program it is a copy of.
    unsafe { libc::_exit(i32::from(failed)) }
}

/// A session of its own, nothing of the caller's open; `say` is its standard input for now.
fn leave_the_caller(say: PipeWriter) -> Result<()> {
    let null = File::options().read(true).write(true).open("/dev/null")?;
    // SAFETY: numbers of open files of this process alone. What is closed below is no longer owned by a value that would close it again.
    unsafe {
        libc::setsid();
        libc::dup2(say.as_raw_fd(), 0);
        libc::dup2(null.as_raw_fd(), 1);
        libc::dup2(null.as_raw_fd(), 2);
    }
    std::mem::forget((say, null));
    paddock_proc::close_inherited();
    Ok(())
}

/// Tells the front, which waits for it, and lets go of the last of its pipes.
fn looks_now() -> Result<()> {
    let null = File::open("/dev/null")?;
    // SAFETY: standard input is the pipe to the front; one byte of a constant is written, then the number is given to another file.
    unsafe {
        libc::write(0, [1u8].as_ptr().cast(), 1);
        libc::dup2(null.as_raw_fd(), 0);
    }
    Ok(())
}

/// `fd` as an owned one, or why the system gave none.
fn owned(fd: libc::c_int) -> Result<OwnedFd> {
    if fd < 0 {
        return Err(Error::last_os_error());
    }
    // SAFETY: the system has just made it for this process, and nothing else knows it.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Whether `fd`, which was asked for by the number of `id`, looks at that very process: the number may be another's by now (rule 53).
fn of_the_same(id: ProcessId, fd: OwnedFd) -> Result<OwnedFd> {
    match ProcessId::of(id.pid()) {
        Some(now) if !now.started().is_near(id.started()) => Err(Error::other(
            "the command had ended before it was looked at",
        )),
        // Gone since, or the same: what was asked for is its end.
        _ => Ok(fd),
    }
}

#[cfg(target_os = "macos")]
fn watch(id: ProcessId) -> Result<OwnedFd> {
    // SAFETY: it takes nothing and gives a number or -1.
    let queue = owned(unsafe { libc::kqueue() })?;
    let asked = libc::kevent {
        ident: id.pid() as libc::uintptr_t,
        filter: libc::EVFILT_PROC,
        flags: libc::EV_ADD | libc::EV_ONESHOT,
        fflags: libc::NOTE_EXIT | libc::NOTE_EXITSTATUS,
        data: 0,
        udata: std::ptr::null_mut(),
    };
    // SAFETY: one event is read, none is written, and there is nothing to wait for.
    let made = unsafe {
        libc::kevent(
            queue.as_raw_fd(),
            &raw const asked,
            1,
            std::ptr::null_mut(),
            0,
            std::ptr::null(),
        )
    };
    if made < 0 {
        return Err(Error::last_os_error());
    }
    of_the_same(id, queue)
}

#[cfg(target_os = "macos")]
fn ended(queue: &OwnedFd) -> Result<ExitStatus> {
    // SAFETY: a structure of numbers and an unused pointer, for which zeros are valid.
    let mut event: libc::kevent = unsafe { std::mem::zeroed() };
    loop {
        // SAFETY: at most one event is written into the structure; without a time it waits until there is one.
        let got = unsafe {
            libc::kevent(
                queue.as_raw_fd(),
                std::ptr::null(),
                0,
                &raw mut event,
                1,
                std::ptr::null(),
            )
        };
        if got == 1 {
            // The form that `wait` gives, in the low 32 bits.
            return Ok(ExitStatus::from_raw(event.data as i32));
        }
        let why = Error::last_os_error();
        if why.kind() != ErrorKind::Interrupted {
            return Err(why);
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn watch(id: ProcessId) -> Result<OwnedFd> {
    // SAFETY: a process number and no flags; it gives a number or -1.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, id.pid(), 0) };
    of_the_same(id, owned(libc::c_int::try_from(fd).map_err(Error::other)?)?)
}

/// `struct pidfd_info` of the kernel (include/uapi/linux/pidfd.h), as far as its first version goes.
#[cfg(not(target_os = "macos"))]
#[repr(C)]
#[derive(Default)]
struct PidfdInfo {
    mask: u64,
    _cgroup: u64,
    _numbers: [u32; 11],
    exit_code: i32,
}

#[cfg(not(target_os = "macos"))]
fn ended(pidfd: &OwnedFd) -> Result<ExitStatus> {
    /// `PIDFD_INFO_EXIT`: the exit code, once the process is reaped.
    const EXIT: u64 = 1 << 3;
    /// `PIDFD_GET_INFO`: `_IOWR(0xFF, 11, struct pidfd_info)`.
    const GET_INFO: u32 = 0xC000_FF0B | ((size_of::<PidfdInfo>() as u32) << 16);
    /// How long its parent may take to reap it, in milliseconds.
    const REAPED: libc::c_int = 1000;
    let wait = |events, ms| loop {
        let mut one = libc::pollfd {
            fd: pidfd.as_raw_fd(),
            events,
            revents: 0,
        };
        // SAFETY: one structure, which lives until it returns.
        if unsafe { libc::poll(&raw mut one, 1, ms) } >= 0 {
            return Ok(());
        }
        let why = Error::last_os_error();
        if why.kind() != ErrorKind::Interrupted {
            return Err(why);
        }
    };
    wait(libc::POLLIN, -1)?;
    // Only its hang-up is waited for now: that is when it is reaped.
    wait(0, REAPED)?;
    let mut info = PidfdInfo {
        mask: EXIT,
        ..PidfdInfo::default()
    };
    // SAFETY: the kernel writes at most the size that stands in the number of the request, which is the size of this structure.
    let got = unsafe { libc::ioctl(pidfd.as_raw_fd(), GET_INFO as _, &raw mut info) };
    if got == 0 && info.mask & EXIT != 0 {
        return Ok(ExitStatus::from_raw(info.exit_code));
    }
    Err(Error::other(
        "this Linux does not say how the command ended (6.15 and later do)",
    ))
}

#[cfg(test)]
mod tests {
    use paddock_proc::{ProcessId, StartTime};

    /// The number of a tool that ended may be another program's by the time the helper asks.
    #[test]
    fn a_number_that_was_handed_on_is_not_looked_at() {
        let me = ProcessId::of(std::process::id()).unwrap();
        assert!(super::watch(me).is_ok(), "the control");
        let before = ProcessId::new(me.pid(), StartTime::from_micros(1));
        assert!(super::watch(before).is_err());
    }

    /// A test runs on a thread of its own beside the first: such a process is not copied.
    #[test]
    fn a_process_with_more_threads_gets_no_helper() {
        let why = super::beside(|_| {}).unwrap_err().to_string();
        assert!(why.contains("more than one thread"), "{why}");
    }
}
