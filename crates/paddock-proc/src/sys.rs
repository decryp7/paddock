//! The few platform calls, in one small file: signals and priority on Unix, process handles and `taskkill` on Windows, and
//! when a process started. Everything here is a single call that hands over to tested code or makes one OS request.
#![cfg_attr(
    not(test),
    deny(
        clippy::let_underscore_must_use,
        clippy::let_underscore_future,
        clippy::let_underscore_untyped
    )
)]
#![allow(unsafe_code)]

#[cfg(unix)]
mod unix {
    use std::os::unix::process::CommandExt;
    use std::process::Command;

    /// The effective user id of this process.
    pub fn effective_uid() -> u32 {
        // SAFETY: geteuid has no arguments and cannot fail.
        unsafe { libc::geteuid() }
    }

    /// Sends `signal` to the process group `pgid`; false when there is no such group.
    #[expect(
        clippy::disallowed_methods,
        reason = "the one implementation: callers checked the group's leader by identity (ADR 0033)"
    )]
    pub fn signal_group(pgid: u32, signal: i32) -> bool {
        let Ok(pgid) = libc::pid_t::try_from(pgid) else {
            return false;
        };
        if pgid <= 1 {
            return false;
        }
        if signal != 0
            && let Ok(group) = u32::try_from(pgid)
            && let Some(sent) = signal_all_but_helpers(group, signal)
        {
            return sent;
        }
        // SAFETY: killpg takes two integers; a group that does not exist makes it fail with ESRCH.
        unsafe { libc::killpg(pgid, signal) == 0 }
    }

    /// The most passes [`signal_all_but_helpers`] makes: a program that starts the next one before it dies is caught by a later pass, and a
    /// fork bomb cannot keep it going.
    const GROUP_PASSES: usize = 16;

    /// When a helper of `docs/known-helpers.toml` is a member of the group `pgid` (or runs below one that is), ends every other member and
    /// never the helper or what runs below it: it lists the members, sends the signal to each by its identity, and lists again until a
    /// pass finds no member left that may be ended, so a program that starts the next one meanwhile does not escape (one group signal
    /// reaches those too). The leader, which keeps the group's id, goes last in each pass. `None` when no helper is among the members (or
    /// the register is empty, or the members cannot be listed): the caller then signals the group as one, which is the right way.
    fn signal_all_but_helpers(pgid: u32, signal: i32) -> Option<bool> {
        if crate::helper::known_helpers().is_empty() {
            return None;
        }
        let listed = group_members_now(pgid)?;
        if crate::helper::without_helpers(listed.clone()).len() == listed.len() {
            return None;
        }
        let sent = end_in_passes(
            pgid,
            || group_members_now(pgid).map(crate::helper::without_helpers),
            |m| group_of(m.pid()) == Some(pgid) && signal_one(m, signal),
        );
        // A helper found stopped (this process died between two signals of an earlier ending, or somebody stopped it) runs again.
        for m in group_members_now(pgid).unwrap_or_default() {
            if crate::helper::is_helper(m) && group_of(m.pid()) == Some(pgid) {
                signal_one(m, SIGCONT);
            }
        }
        Some(sent)
    }

    /// Ends what `list` names, again and again until a pass names nobody (at most [`GROUP_PASSES`] passes), the group's leader last in each
    /// pass: a member that starts another before it ends is found by the next pass. `end` answers whether the signal was sent. Whether any was.
    pub(crate) fn end_in_passes(
        pgid: u32,
        mut list: impl FnMut() -> Option<Vec<crate::ProcessId>>,
        mut end: impl FnMut(crate::ProcessId) -> bool,
    ) -> bool {
        let mut sent = false;
        for _ in 0..GROUP_PASSES {
            let Some(mut ends) = list().filter(|e| !e.is_empty()) else {
                break;
            };
            ends.sort_by_key(|m| m.pid() == pgid);
            for m in ends {
                // Each by identity, and only while it is still in this group: a pid handed on since the listing is no member (rule 53).
                sent |= end(m);
            }
        }
        sent
    }

    /// The group signal, as one `killpg`, for the measurement of the ways to end a group (`helper::group_measure`).
    #[cfg(test)]
    #[expect(
        clippy::disallowed_methods,
        reason = "a measurement of the ways to end a group: the group is one the measurement started itself, with stand-ins only"
    )]
    pub(crate) fn signal_group_raw(pgid: u32, signal: i32) -> bool {
        // SAFETY: killpg takes two integers; the group is one this measurement started.
        unsafe { libc::killpg(libc::pid_t::try_from(pgid).unwrap_or(0), signal) == 0 }
    }

    /// The current way ([`signal_all_but_helpers`]) with the signal KILL, for the measurement.
    #[cfg(test)]
    pub(crate) fn end_in_passes_for_measure(pgid: u32) {
        signal_all_but_helpers(pgid, SIGKILL);
    }

    /// The members of the group `pgid` that run (zombies left out), each with its identity.
    pub(crate) fn group_members_now(pgid: u32) -> Option<Vec<crate::ProcessId>> {
        Some(
            group_pids(pgid)?
                .into_iter()
                .filter(|p| !super::is_zombie(*p))
                .filter_map(crate::ProcessId::of) // per-item: one identity read each, by design
                .filter(|m| group_of(m.pid()) == Some(pgid))
                .collect(),
        )
    }

    /// Sends `signal` to the process `id` if its pid still belongs to it (a pidfd on Linux, a start-time check elsewhere).
    pub(crate) fn signal_one(id: crate::ProcessId, signal: i32) -> bool {
        #[cfg(target_os = "linux")]
        if let Some(end) = super::signal_by_pidfd(id, signal) {
            return end == crate::Ending::Ended;
        }
        super::start_time(id.pid()) == Some(id.started()) && signal_pid(id.pid(), signal)
    }

    /// Sends `signal` to one process; false when there is no such process.
    #[expect(
        clippy::disallowed_methods,
        reason = "the one implementation: callers checked the process by identity just before (ADR 0033)"
    )]
    pub fn signal_pid(pid: u32, signal: i32) -> bool {
        let Ok(pid) = libc::pid_t::try_from(pid) else {
            return false;
        };
        if pid <= 1 {
            return false;
        }
        // SAFETY: kill takes two integers; a process that does not exist makes it fail with ESRCH.
        unsafe { libc::kill(pid, signal) == 0 }
    }

    /// The process group of `pid` (`getpgid`); `None` when there is no such process.
    pub fn group_of(pid: u32) -> Option<u32> {
        let pid = libc::pid_t::try_from(pid).ok()?;
        // SAFETY: getpgid takes one integer; a process that does not exist makes it fail with ESRCH.
        let group = unsafe { libc::getpgid(pid) };
        u32::try_from(group).ok()
    }

    /// The pid of this process's parent.
    pub fn parent_pid() -> u32 {
        // SAFETY: getppid has no arguments and cannot fail.
        let p = unsafe { libc::getppid() };
        u32::try_from(p).unwrap_or(0)
    }

    /// The executable file of `pid`, canonical; `None` when the process is gone or the OS does not say.
    #[cfg(target_os = "macos")]
    #[expect(
        clippy::disallowed_methods,
        reason = "a real canonical path of an existing file; Unix has no verbatim form, and paddock-proc has no paddock-env dependency yet: until WP-P2 (row 12) of the ADR 0021 amendment 2026-11-11"
    )]
    pub fn exe_of(pid: u32) -> Option<std::path::PathBuf> {
        std::fs::canonicalize(exe_raw(pid)?).ok()
    }

    /// The executable path of `pid` as the system gives it: no file is opened, so a program whose file was removed or replaced while it
    /// runs (an update of a tool that has a server running) still has its name.
    #[cfg(target_os = "macos")]
    pub fn exe_raw(pid: u32) -> Option<std::path::PathBuf> {
        use std::os::unix::ffi::OsStringExt;
        let pid = libc::c_int::try_from(pid).ok()?;
        let mut buf = vec![0u8; usize::try_from(libc::PROC_PIDPATHINFO_MAXSIZE).ok()?];
        let size = u32::try_from(buf.len()).ok()?;
        // SAFETY: proc_pidpath writes at most `size` bytes into the buffer and returns how many it wrote (0 on failure).
        let n = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), size) };
        buf.truncate(usize::try_from(n).ok().filter(|n| *n > 0)?);
        Some(std::path::PathBuf::from(std::ffi::OsString::from_vec(buf)))
    }

    /// The executable file of `pid`, canonical; `None` when the process is gone or the OS does not say.
    #[cfg(not(target_os = "macos"))]
    #[expect(
        clippy::disallowed_methods,
        reason = "a real canonical path of an existing file; Unix has no verbatim form, and paddock-proc has no paddock-env dependency yet: until WP-P2 (row 12) of the ADR 0021 amendment 2026-11-11"
    )]
    pub fn exe_of(pid: u32) -> Option<std::path::PathBuf> {
        std::fs::canonicalize(format!("/proc/{pid}/exe")).ok()
    }

    /// Whether this process's standard input is a pipe; with its inode (Linux uses it to find who else holds the pipe).
    pub fn stdin_pipe() -> Option<u64> {
        let mut st = std::mem::MaybeUninit::<libc::stat>::zeroed();
        // SAFETY: fstat fills the stat buffer for descriptor 0; it fails on a closed descriptor.
        if unsafe { libc::fstat(0, st.as_mut_ptr()) } != 0 {
            return None;
        }
        // SAFETY: fstat succeeded, so the buffer is filled.
        let st = unsafe { st.assume_init() };
        (st.st_mode & libc::S_IFMT == libc::S_IFIFO).then_some(st.st_ino)
    }

    /// Whether the OS knows `pid`, by `kill(pid, 0)` (no signal is sent): ESRCH is no such process, EPERM a process this user
    /// may not signal.
    #[expect(
        clippy::disallowed_methods,
        reason = "signal 0 only asks whether the pid exists; nothing is sent"
    )]
    pub fn pid_exists(pid: u32) -> super::Exists {
        // A pid that is not a positive pid_t cannot be held by any process (0 would signal our own group).
        let Some(pid) = libc::pid_t::try_from(pid).ok().filter(|p| *p > 0) else {
            return super::Exists::No;
        };
        // SAFETY: kill takes two integers; signal 0 checks the pid and delivers nothing.
        if unsafe { libc::kill(pid, 0) } == 0 {
            return super::Exists::Yes;
        }
        match std::io::Error::last_os_error().raw_os_error() {
            Some(libc::ESRCH) => super::Exists::No,
            _ => super::Exists::Refused,
        }
    }

    pub const SIGTERM: i32 = libc::SIGTERM;
    pub const SIGKILL: i32 = libc::SIGKILL;
    pub const SIGCONT: i32 = libc::SIGCONT;

    /// Makes the child lead its own process group, so the whole tree can be signalled at once.
    #[expect(
        clippy::disallowed_methods,
        reason = "a supervised child, held and ended by its starter"
    )]
    pub fn own_group(cmd: &mut Command) {
        cmd.process_group(0);
    }

    /// Lowers the priority of `child` to [`LOWERED_NICE`] unless it is already at least that low (a niced parent passes
    /// its level on; this never raises one). The caller still holds the child unreaped, so the pid is still its own
    /// (rule 53). Done after the spawn, never in a `pre_exec` hook: a hook forces fork+exec instead of `posix_spawn`, and
    /// the `nice(1)` binary would drop `DYLD_*` on macOS. The child runs at the parent's priority for the moment
    /// between its start and this call; for work that lasts at least milliseconds that is harmless. True when the child
    /// is at that level or lower afterwards.
    pub fn lower_child(child: &std::process::Child) -> bool {
        let pid = child.id();
        // SAFETY: getpriority takes two integers and has no memory effects.
        if unsafe { libc::getpriority(libc::PRIO_PROCESS, pid) } >= LOWERED_NICE {
            return true;
        }
        // SAFETY: setpriority takes plain integers and has no memory effects; it only changes our own child's priority.
        let main = unsafe { libc::setpriority(libc::PRIO_PROCESS, pid, LOWERED_NICE) == 0 };
        // Linux nice values are per thread: the threads the child already started are lowered too (the ones it starts
        // later inherit from the thread that starts them).
        #[cfg(target_os = "linux")]
        if main {
            lower_other_threads(pid);
        }
        main
    }

    /// Lowers every thread of `pid` but the main one (Linux).
    #[cfg(target_os = "linux")]
    pub fn lower_other_threads(pid: u32) {
        let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else {
            return;
        };
        for tid in tasks
            .filter_map(Result::ok)
            .filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok())
            .filter(|tid| *tid != pid)
        {
            // SAFETY: as above; a thread that ended meanwhile makes it fail with ESRCH.
            unsafe { libc::setpriority(libc::PRIO_PROCESS, tid, LOWERED_NICE) };
        }
    }

    /// The niceness of a lowered child.
    pub const LOWERED_NICE: i32 = 10;

    /// The niceness of this process (tests).
    #[cfg(test)]
    pub fn own_niceness() -> i32 {
        // SAFETY: getpriority takes two integers.
        unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) }
    }

    /// The physical footprint of `pid` in bytes (`ri_phys_footprint`, the figure of Activity Monitor's "Memory" column), or
    /// `None` when the process is gone or not ours to look at. Unlike the resident size it leaves out pages that were
    /// given back with `MADV_FREE_REUSABLE` (mimalloc does this) but still sit in the process until the kernel needs them.
    #[cfg(target_os = "macos")]
    pub fn phys_footprint(pid: u32) -> Option<u64> {
        let pid = libc::c_int::try_from(pid).ok()?;
        let mut info = std::mem::MaybeUninit::<libc::rusage_info_v2>::zeroed();
        // SAFETY: proc_pid_rusage fills a buffer of the size of the flavour asked for (RUSAGE_INFO_V2 is rusage_info_v2); the
        // buffer is that struct, and the contents are read only when the call returned 0.
        let rc =
            unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V2, info.as_mut_ptr().cast()) };
        // SAFETY: zero-initialised plain integers, filled by the call on success.
        (rc == 0).then(|| unsafe { info.assume_init() }.ri_phys_footprint)
    }

    /// Touches `bytes` of fresh pages and gives them back the way mimalloc does (tests).
    #[cfg(all(test, target_os = "macos"))]
    pub fn touch_and_free(bytes: usize) {
        // SAFETY: an anonymous private mapping of `bytes`, written inside its bounds, then advised and left mapped.
        unsafe {
            let p = libc::mmap(
                std::ptr::null_mut(),
                bytes,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_ANON | libc::MAP_PRIVATE,
                -1,
                0,
            );
            if p == libc::MAP_FAILED {
                return;
            }
            let base = p.cast::<u8>();
            for off in (0..bytes).step_by(4096) {
                base.add(off).write_volatile(1);
            }
            libc::madvise(p, bytes, libc::MADV_FREE_REUSABLE);
        }
    }

    /// The direct children of `pid` (`proc_listchildpids`: asks the kernel for that parent only, no scan of the process
    /// list). `Some(empty)` for a process without children or one that is gone, `None` when the kernel failed to answer.
    #[cfg(target_os = "macos")]
    pub fn child_pids(pid: u32) -> Option<Vec<u32>> {
        child_pids_in(pid, 1024)
    }

    /// [`child_pids`] starting with room for `room` pids (the buffer grows when it is full; tests start small).
    #[cfg(target_os = "macos")]
    pub fn child_pids_in(pid: u32, room: usize) -> Option<Vec<u32>> {
        let Ok(pid) = libc::pid_t::try_from(pid) else {
            return Some(Vec::new());
        };
        listed(room, libc::proc_listchildpids, pid)
    }

    /// The processes of the group `group`, zombies among them; `None` when the system failed to answer.
    #[cfg(target_os = "macos")]
    pub fn group_pids(group: u32) -> Option<Vec<u32>> {
        listed(
            64,
            libc::proc_listpgrppids,
            libc::pid_t::try_from(group).ok()?,
        )
    }

    /// See the macOS version: a look at each process's group, not at its times and memory.
    #[cfg(not(target_os = "macos"))]
    pub fn group_pids(group: u32) -> Option<Vec<u32>> {
        let pids = std::fs::read_dir("/proc")
            .ok()?
            .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok());
        Some(
            pids.filter(|p| crate::own::group_of(*p) == Some(group))
                .collect(),
        )
    }

    /// The pids that `list` gives for `of`. The buffer has room for `room` of them and grows when it is full.
    #[cfg(target_os = "macos")]
    fn listed(
        room: usize,
        list: unsafe extern "C" fn(libc::pid_t, *mut libc::c_void, libc::c_int) -> libc::c_int,
        of: libc::pid_t,
    ) -> Option<Vec<u32>> {
        let mut buf = vec![0 as libc::pid_t; room];
        loop {
            let bytes = libc::c_int::try_from(buf.len() * std::mem::size_of::<libc::pid_t>())
                .unwrap_or(libc::c_int::MAX);
            // SAFETY: the kernel writes at most `bytes` bytes into `buf`, which is that large.
            let n = unsafe { list(of, buf.as_mut_ptr().cast(), bytes) };
            match read_listing(n, buf.len()) {
                Listing::Unknown => return None,
                Listing::Grow => buf.resize(buf.len() * 4, 0),
                Listing::Count(n) => {
                    return Some(
                        buf.iter()
                            .take(n)
                            .filter_map(|p| u32::try_from(*p).ok())
                            .filter(|p| *p != 0)
                            .collect(),
                    );
                }
            }
        }
    }

    /// What `proc_listchildpids` and its like answered, for a buffer of `room` pids.
    #[cfg(target_os = "macos")]
    #[derive(Debug, PartialEq, Eq)]
    pub(crate) enum Listing {
        /// The kernel could not say (-1: the call failed), which is not "no children".
        Unknown,
        /// The buffer was full, so the list may have been cut: grow it and ask again.
        Grow,
        /// This many pids were written.
        Count(usize),
    }

    /// Reads the answer `n` (a count of pids, not bytes; -1 on failure) of a call that had room for `room` pids.
    #[cfg(target_os = "macos")]
    pub(crate) fn read_listing(n: libc::c_int, room: usize) -> Listing {
        let Ok(n) = usize::try_from(n) else {
            return Listing::Unknown;
        };
        if n >= room && room < (1 << 20) {
            Listing::Grow
        } else {
            Listing::Count(n)
        }
    }

    /// Ignores SIGTERM in this process (tests).
    #[cfg(test)]
    pub fn ignore_sigterm() {
        // SAFETY: setting a signal disposition to SIG_IGN.
        unsafe {
            libc::signal(libc::SIGTERM, libc::SIG_IGN);
        }
    }
}

#[cfg(unix)]
pub use unix::*;

/// What a primitive that tells "no such process" from "refused" says of a pid.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exists {
    /// A process holds the pid.
    Yes,
    /// The OS says no process holds it.
    No,
    /// The OS refused the look (access denied) or said nothing clear: nothing is known.
    Refused,
}

/// Whether the OS knows `pid`: `OpenProcess`, where ERROR_INVALID_PARAMETER is no such process and ACCESS_DENIED a refusal.
#[cfg(windows)]
pub fn pid_exists(pid: u32) -> Exists {
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_INVALID_PARAMETER, GetLastError, STILL_ACTIVE,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: OpenProcess takes plain values; the handle is closed below.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if !h.is_null() {
            // A process that exited keeps its pid while anything holds a handle to it: only a still-active one exists.
            // STILL_ACTIVE (259) can also be a real exit code: such an exited process reads as still there (Yes here, so
            // never Gone, and not known in `presence` when sysinfo does not list it). That is the deliberate, safe direction.
            let mut code = 0u32;
            let got = GetExitCodeProcess(h, &raw mut code) != 0;
            CloseHandle(h);
            return match (got, code == STILL_ACTIVE as u32) {
                (true, true) => Exists::Yes,
                (true, false) => Exists::No,
                (false, _) => Exists::Refused,
            };
        }
        if GetLastError() == ERROR_INVALID_PARAMETER {
            Exists::No
        } else {
            Exists::Refused
        }
    }
}

/// Whether the process under `pid` is a zombie (or dead): it only waits to be reaped, and runs nothing. Read from the OS's own
/// state (macOS `kp_proc.p_stat`, Linux `/proc/<pid>/stat`); false when it cannot be read or is not such a process.
#[cfg(target_os = "macos")]
pub fn is_zombie(pid: u32) -> bool {
    let Ok(pid) = libc::c_int::try_from(pid) else {
        return false;
    };
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, pid];
    let mut buf = [0u64; 128];
    let mut len = std::mem::size_of_val(&buf);
    // SAFETY: the kernel writes at most `len` bytes into `buf`, which is that large, and sets `len` to what it wrote.
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            buf.as_mut_ptr().cast(),
            &raw mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    zombie_from_kinfo(rc, len, &buf)
}

/// Linux: the state letter of `/proc/<pid>/stat` is Z (zombie) or X (dead).
#[cfg(target_os = "linux")]
pub fn is_zombie(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|t| zombie_from_stat(&t))
}

/// No state read here: not known to be a zombie.
#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn is_zombie(_pid: u32) -> bool {
    false
}

/// Whether the root of a run has ended and the run has not yet read its status: a zombie on Unix (an unreaped child's pid cannot be
/// handed on) or just reaped by the waiter, the signaled handle on Windows. False when it runs or when the answer cannot be had.
pub(crate) fn root_ended(id: crate::ProcessId) -> bool {
    #[cfg(windows)]
    {
        has_ended_by_handle(id)
    }
    #[cfg(not(windows))]
    {
        // A zombie, or already reaped by the waiter whose answer is on its way (the process is gone: the identity-checked state reads
        // `Exited`; a zombie reads `Unknown` on macOS, hence the first test).
        is_zombie(id.pid()) || run_state(id) == crate::RunState::Exited
    }
}

/// Whether a `kinfo_proc` the sysctl answered with `rc` and `len` bytes says the process is a zombie: `kp_proc.p_stat` is the
/// byte at offset 36 (`offsetof(struct kinfo_proc, kp_proc.p_stat)` in the macOS SDK, 64-bit) and `SZOMB` is 5.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn zombie_from_kinfo(rc: i32, len: usize, buf: &[u64]) -> bool {
    const P_STAT_OFFSET: usize = 36;
    const SZOMB: u8 = 5;
    if rc != 0 || len <= P_STAT_OFFSET || buf.len() * 8 <= P_STAT_OFFSET {
        return false;
    }
    let byte = buf[P_STAT_OFFSET / 8].to_ne_bytes()[P_STAT_OFFSET % 8];
    byte == SZOMB
}

/// Whether the text of `/proc/<pid>/stat` has state Z or X: the state is the first letter after the command's closing `)`.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn zombie_from_stat(text: &str) -> bool {
    text.rfind(')')
        .and_then(|i| text[i + 1..].trim_start().chars().next())
        .is_some_and(|c| c == 'Z' || c == 'X')
}

/// No primitive here: nothing is known.
#[cfg(not(any(unix, windows)))]
pub fn pid_exists(_pid: u32) -> Exists {
    Exists::Refused
}

/// How long one `taskkill` may take.
#[cfg(windows)]
const TASKKILL_LIMIT: std::time::Duration = std::time::Duration::from_secs(20);

/// `taskkill.exe` by its absolute path in the system folder (never found through `PATH`, which a user can change).
#[cfg(windows)]
fn taskkill_exe() -> std::path::PathBuf {
    let root = std::env::var_os("SystemRoot").map_or_else(
        || std::path::PathBuf::from(r"C:\Windows"),
        std::path::PathBuf::from,
    );
    root.join("System32").join("taskkill.exe")
}

/// A close request to `id` alone (`taskkill` without `/T` or `/F`: never a tree, whose members `taskkill` would find by
/// parent pids that may have been handed on). A handle with `SYNCHRONIZE` is held across the `taskkill` call, after its
/// creation time was checked: while it is open the process object, and so its pid, cannot be handed on, so the request
/// reaches `id` or nobody. Returns who held the pid and whether the request was delivered.
#[cfg(windows)]
pub fn close_request(id: crate::ProcessId) -> (crate::Holder, bool) {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE,
    };
    // SAFETY: OpenProcess takes plain values; the handle is used only while open and closed below.
    unsafe {
        let h = OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            id.pid(),
        );
        if h.is_null() {
            return (crate::holder(id, start_time(id.pid())), false);
        }
        let found = crate::holder(id, creation_time(h));
        let sent = found == crate::Holder::Same && {
            let mut cmd = crate::command(taskkill_exe());
            cmd.args(["/PID", &id.pid().to_string()]);
            // Bounded: a hung `taskkill` must not hold the caller (and the handle) for ever. A non-zero exit is the
            // refusal: a console process without a window "can only be terminated forcefully".
            crate::run_bounded(cmd, crate::Limits::new(TASKKILL_LIMIT))
                .is_ok_and(|o| matches!(o.outcome, crate::Outcome::Exited(s) if s.success()))
        };
        CloseHandle(h);
        (found, sent)
    }
}

/// `pid` by identity if it is a member of the job `job`: the membership and the creation time are read through one process
/// handle, so a pid that left the job and was handed on is not mistaken for a member.
#[cfg(windows)]
pub fn identity_in_job(
    pid: u32,
    job: windows_sys::Win32::Foundation::HANDLE,
) -> Option<crate::ProcessId> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::JobObjects::IsProcessInJob;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    // SAFETY: OpenProcess takes plain values; the handle is used only while open and closed below; `inside` is a writable
    // BOOL.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut inside = 0;
        let started = if IsProcessInJob(h, job, &raw mut inside) != 0 && inside != 0 {
            creation_time(h)
        } else {
            None
        };
        CloseHandle(h);
        started.map(|s| crate::ProcessId::new(pid, s))
    }
}

/// When `pid` started (Windows: its creation time), or `None` when there is no such process or it cannot be opened.
#[cfg(windows)]
pub fn start_time(pid: u32) -> Option<crate::StartTime> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    // SAFETY: OpenProcess takes plain values; the handle is closed below.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let t = creation_time(h);
        CloseHandle(h);
        t
    }
}

/// Whether the process `id` has ended, by its own handle and not by the process table: a terminated process stays in the table (and
/// `OpenProcess` still opens it) while any handle to it is open, the test's own, a monitor's or the runner's (Microsoft,
/// "Terminating a process"; Raymond Chen, 2018-03-02), so "no longer listed" is not a sign of the end. `true` when the pid names no
/// process, names another process (the creation time differs, rule 53), or the handle is signaled; `false` while it runs and when the
/// answer cannot be had (never a guess).
#[cfg(windows)]
pub fn has_ended_by_handle(id: crate::ProcessId) -> bool {
    ended_by_object(id, object(id.pid()))
}

/// [`has_ended_by_handle`] over what `object` read: no such pid, another holder (its start time differs) or a signalled object is an end; a refused look and an unreadable start time are no answer, never an end. Pure, so every OS tests it.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) fn ended_by_object(id: crate::ProcessId, object: Object) -> bool {
    match object {
        Object::Absent => true,
        Object::Refused | Object::Open { started: None, .. } => false,
        Object::Open {
            started: Some(t),
            signalled,
        } => signalled || t != id.started(),
    }
}

/// What the process object of one pid says, read through ONE opened handle, so the start time and the signal belong to the same
/// process (rule 53): a pid handed on between two opens cannot make one answer for the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Object {
    /// The OS says no process holds the pid (Windows: `OpenProcess` fails with ERROR_INVALID_PARAMETER).
    Absent,
    /// The OS refused the look (access denied, another user's process): nothing is known, and never "gone".
    Refused,
    /// The process object opened. `started` is its start time (`None` when that cannot be read); `signalled` is true once the
    /// process has ended (Windows: a zero-length wait on the handle, Microsoft "Terminating a process"; elsewhere never asked).
    Open {
        /// When it started.
        started: Option<crate::StartTime>,
        /// Whether the process object is signalled, that is, the process has ended.
        signalled: bool,
    },
}

impl Object {
    /// The start time read from the same handle.
    pub fn started(self) -> Option<crate::StartTime> {
        match self {
            Object::Open { started, .. } => started,
            Object::Absent | Object::Refused => None,
        }
    }

    /// Whether the object says the process has ended.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn is_signalled(self) -> bool {
        matches!(
            self,
            Object::Open {
                signalled: true,
                ..
            }
        )
    }
}

/// The process object of `pid`: one `OpenProcess`, then its creation time and a zero-length wait on the same handle.
#[cfg(windows)]
pub fn object(pid: u32) -> Object {
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ACCESS_DENIED, GetLastError, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };
    // SAFETY: OpenProcess takes plain values; the handle is used only while open and closed below. A zero timeout makes the wait a
    // look at the signal.
    unsafe {
        let mut wait = true;
        let mut h = OpenProcess(
            PROCESS_SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        );
        if h.is_null() && GetLastError() == ERROR_ACCESS_DENIED {
            // Another user's process may grant the look at its times but not the wait: its start time is still read, and it is
            // never taken for ended.
            wait = false;
            h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        }
        if h.is_null() {
            return if crate::identity::ended_when_open_fails(GetLastError()) {
                Object::Absent
            } else {
                Object::Refused
            };
        }
        let started = creation_time(h);
        let signalled = wait && WaitForSingleObject(h, 0) == WAIT_OBJECT_0;
        CloseHandle(h);
        Object::Open { started, signalled }
    }
}

/// Elsewhere there is no process object: the start time is all there is, and nothing is ever signalled.
#[cfg(not(windows))]
pub fn object(pid: u32) -> Object {
    Object::Open {
        started: start_time(pid),
        signalled: false,
    }
}

/// The creation time of the process behind `h`.
#[cfg(windows)]
pub(crate) fn creation_time(h: windows_sys::Win32::Foundation::HANDLE) -> Option<crate::StartTime> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::GetProcessTimes;
    let mut t = [FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    }; 4];
    let [c, e, k, u] = &mut t;
    // SAFETY: a valid process handle and four writable FILETIMEs.
    if unsafe { GetProcessTimes(h, c, e, k, u) } == 0 {
        return None;
    }
    let ft = (u64::from(t[0].dwHighDateTime) << 32) | u64::from(t[0].dwLowDateTime);
    crate::identity::micros_from_filetime(ft).map(crate::StartTime::from_micros)
}

/// Ends `id` if its pid still belongs to it: the check and the kill go through one process handle, which keeps the process
/// object (and so its pid) from being handed on in between.
#[cfg(windows)]
pub fn end_if(id: crate::ProcessId) -> crate::Ending {
    use crate::identity::{Ending, holder};
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
        TerminateProcess,
    };
    /// `STILL_ACTIVE`: the exit code of a process that runs.
    const STILL_ACTIVE: u32 = 259;
    // SAFETY: OpenProcess takes plain values; the handle is used only while open and closed below.
    unsafe {
        let h = OpenProcess(
            PROCESS_TERMINATE | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            id.pid(),
        );
        if h.is_null() {
            // Gone, or not ours to end: say which without acting.
            return Ending::of(holder(id, start_time(id.pid())), false);
        }
        let found = holder(id, creation_time(h));
        let sent = found == crate::Holder::Same && TerminateProcess(h, 1) != 0;
        // Terminating a process that already exited fails with ACCESS_DENIED: that is gone, not refused.
        let mut code = 0u32;
        let exited = !sent && GetExitCodeProcess(h, &raw mut code) != 0 && code != STILL_ACTIVE;
        CloseHandle(h);
        crate::identity::ending_after_kill(found, sent, exited)
    }
}

/// When `pid` started: `kp_proc.p_starttime` of `sysctl(CTL_KERN, KERN_PROC, KERN_PROC_PID, pid)`, or `None` when there is
/// no such process. Unlike `proc_pidinfo(PROC_PIDTBSDINFO)`, which refuses a process of another effective user (a setuid
/// child such as `/usr/bin/top` gives EPERM), the sysctl answers for every process, zombies included.
#[cfg(target_os = "macos")]
pub fn start_time(pid: u32) -> Option<crate::StartTime> {
    let pid = libc::c_int::try_from(pid).ok()?;
    let mut mib = [libc::CTL_KERN, libc::KERN_PROC, libc::KERN_PROC_PID, pid];
    // `struct kinfo_proc` is 648 bytes on 64-bit macOS; a larger, u64-aligned buffer leaves room for growth.
    let mut buf = [0u64; 128];
    let mut len = std::mem::size_of_val(&buf);
    // SAFETY: the kernel writes at most `len` bytes into `buf`, which is that large, and sets `len` to what it wrote.
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            mib.len() as libc::c_uint,
            buf.as_mut_ptr().cast(),
            &raw mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    start_from_kinfo(rc, len, &buf)
}

/// The start time in a `kinfo_proc` the sysctl answered with `rc` and `len` bytes: `kp_proc` comes first, and its first
/// member is the union whose `p_starttime` (a `timeval`: seconds as `i64`, then microseconds as `i32`) sits at offset 0.
/// No process gives `len` 0.
#[cfg(target_os = "macos")]
pub(crate) fn start_from_kinfo(
    rc: libc::c_int,
    len: usize,
    buf: &[u64],
) -> Option<crate::StartTime> {
    if rc != 0 || len < 16 {
        return None;
    }
    let secs = u64::try_from(buf[0] as i64).ok()?;
    let micros = u64::try_from((buf[1] as u32) as i32).ok()?;
    secs.checked_mul(1_000_000)?
        .checked_add(micros)
        .filter(|&t| t > 0)
        .map(crate::StartTime::from_micros)
}

/// One read of `pid` for the process table: its start time and its parent, both from one `/proc/<pid>/stat` read, so they
/// describe one process even if the pid was handed on after the list was read.
#[cfg(target_os = "linux")]
pub(crate) fn look(pid: u32) -> Option<crate::usage::Look> {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let started = start_from_ticks(crate::identity::parse_stat_start(&stat)?)?;
    Some(crate::usage::Look {
        started,
        parent: Some(crate::identity::parse_stat_parent(&stat)),
    })
}

/// One read of `pid` for the process table: its start time only (the parent comes from the list, and
/// [`crate::usage::entry_of`] keeps the pair only when the process started before the list was read).
#[cfg(not(target_os = "linux"))]
pub(crate) fn look(pid: u32) -> Option<crate::usage::Look> {
    start_time(pid).map(|started| crate::usage::Look {
        started,
        parent: None,
    })
}

/// The clock a process list is read against: a process whose start time is earlier than this reading, taken before the
/// list, was in the list. Windows stamps a process's creation with the system time as of the last clock tick, so this is
/// the same coarse clock (`GetSystemTimeAsFileTime`), not the precise one `SystemTime::now` reads: a process created after
/// the reading can then not carry an earlier stamp.
#[cfg(windows)]
pub(crate) fn listing_clock() -> crate::StartTime {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
    let mut t = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    // SAFETY: one writable FILETIME; the call cannot fail.
    unsafe { GetSystemTimeAsFileTime(&raw mut t) };
    let ft = (u64::from(t.dwHighDateTime) << 32) | u64::from(t.dwLowDateTime);
    crate::StartTime::from_micros(crate::identity::micros_from_filetime(ft).unwrap_or(0))
}

/// The clock a process list is read against (macOS start times are the precise wall clock; Linux takes the parent from the
/// same read as the start time and does not use it).
#[cfg(not(windows))]
pub(crate) fn listing_clock() -> crate::StartTime {
    crate::identity::now()
}

/// When `pid` started: the boot time plus its start tick (`/proc/<pid>/stat`), or `None` when there is no such process.
#[cfg(target_os = "linux")]
pub fn start_time(pid: u32) -> Option<crate::StartTime> {
    let ticks = crate::identity::parse_stat_start(
        &std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?,
    )?;
    start_from_ticks(ticks)
}

/// The start time of a process that started `ticks` clock ticks after boot (field 22 of `/proc/<pid>/stat`).
#[cfg(target_os = "linux")]
fn start_from_ticks(ticks: u64) -> Option<crate::StartTime> {
    use crate::identity::{micros_from_ticks, parse_btime};
    use std::sync::OnceLock;
    static BOOT: OnceLock<Option<u64>> = OnceLock::new();
    let boot = (*BOOT.get_or_init(|| {
        let b = std::fs::read_to_string("/proc/stat").ok().and_then(|t| parse_btime(&t));
        if b.is_none() {
            log::warn!("The boot time could not be read from /proc/stat: no process can be identified, so none is ended by pid");
        }
        b
    }))?;
    // SAFETY: sysconf takes an integer and has no preconditions.
    let hz = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).ok()?;
    micros_from_ticks(boot, ticks, hz).map(crate::StartTime::from_micros)
}

/// Sends `signal` to `id` if its pid still belongs to it, through a pidfd (Linux 5.3 and later): the pidfd is opened first and names one
/// process for good; the start time read afterwards is that process's as long as the pidfd says it still runs, and the
/// signal goes through the pidfd, so a pid handed on in between is never signalled. `None` when the kernel has no pidfds
/// (the caller checks and signals instead).
#[cfg(target_os = "linux")]
pub fn signal_by_pidfd(id: crate::ProcessId, signal: i32) -> Option<crate::Ending> {
    use crate::{Ending, Holder, holder};
    use std::os::fd::{FromRawFd, OwnedFd};
    let pid = libc::pid_t::try_from(id.pid()).ok()?;
    // SAFETY: pidfd_open takes a pid and flags and returns a new descriptor or -1.
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) };
    if fd < 0 {
        let e = std::io::Error::last_os_error();
        return match e.raw_os_error() {
            Some(libc::ESRCH) => Some(Ending::Gone),
            _ => None,
        };
    }
    // SAFETY: a fresh descriptor this function owns.
    let fd = unsafe { OwnedFd::from_raw_fd(fd as libc::c_int) };
    let send = |sig: libc::c_int| {
        use std::os::fd::AsRawFd;
        // SAFETY: pidfd_send_signal takes the descriptor, a signal, no siginfo and no flags.
        unsafe {
            libc::syscall(
                libc::SYS_pidfd_send_signal,
                fd.as_raw_fd(),
                sig,
                std::ptr::null::<libc::siginfo_t>(),
                0,
            ) == 0
        }
    };
    let now = start_time(id.pid());
    // Signal 0 checks that the pidfd's process still runs: then `now` was read from it, not from a newer holder.
    if !send(0) {
        return Some(Ending::Gone);
    }
    let found = holder(id, now);
    let sent = found == Holder::Same && send(signal);
    Some(Ending::of(found, sent))
}

/// Elsewhere: the start time sysinfo reports, in whole seconds.
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn start_time(pid: u32) -> Option<crate::StartTime> {
    use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
    let mut sys = crate::usage::new_system_with(System::new)?;
    let id = Pid::from_u32(pid);
    sys.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[id]),
        true,
        ProcessRefreshKind::nothing(),
    );
    sys.process(id)
        .map(|p| crate::StartTime::from_micros(p.start_time().saturating_mul(1_000_000)))
}

/// The private working set of `pid` in bytes (the part of the working set that is not shared with other processes), or
/// `None` when the process is gone or cannot be opened.
#[cfg(windows)]
pub fn private_working_set(pid: u32) -> Option<u64> {
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::ProcessStatus::{
        GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX2,
    };
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    // SAFETY: OpenProcess takes plain values; the handle is closed below. GetProcessMemoryInfo fills at most `cb` bytes of a
    // zero-initialised struct of that size, and it is read only when the call succeeded.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut c: PROCESS_MEMORY_COUNTERS_EX2 = std::mem::zeroed();
        let cb = std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32;
        let ok = GetProcessMemoryInfo(h, (&raw mut c).cast::<PROCESS_MEMORY_COUNTERS>(), cb);
        CloseHandle(h);
        (ok != 0).then_some(c.PrivateWorkingSetSize as u64)
    }
}

/// `(pid, parent)` of every process, from [`process_list`].
#[cfg(windows)]
pub fn process_parents() -> Option<Vec<(u32, u32)>> {
    Some(
        process_list()?
            .into_iter()
            .map(|p| (p.pid, p.parent))
            .collect(),
    )
}

/// Every process, from one snapshot (`CreateToolhelp32Snapshot`: Windows has no per-parent call). The
/// snapshot is a full list of the machine's processes and threads, but reads no memory, command lines or times, so it is
/// lighter than a full refresh; callers take it at most once per tree walk.
#[cfg(windows)]
pub fn process_list() -> Option<Vec<crate::look::Listed>> {
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    // SAFETY: the snapshot handle is closed below; the entry is a zero-initialised struct whose size field is set as the API
    // requires, and it is read only after a successful call.
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut list = Vec::new();
        let mut ok = Process32FirstW(snap, &raw mut entry);
        while ok != 0 {
            let name = entry.szExeFile.split(|c| *c == 0).next();
            list.push(crate::look::Listed {
                pid: entry.th32ProcessID,
                parent: entry.th32ParentProcessID,
                threads: entry.cntThreads,
                console_host: name.is_some_and(crate::look::is_console_host),
            });
            ok = Process32NextW(snap, &raw mut entry);
        }
        CloseHandle(snap);
        Some(list)
    }
}

/// Makes the child lead its own process group (Unix only).
#[cfg(not(unix))]
pub fn own_group(_cmd: &mut std::process::Command) {}

/// Windows lowers the priority with the creation flags set by `lower_priority`; nothing is left to do after the spawn.
#[cfg(not(unix))]
pub fn lower_child(_child: &std::process::Child) -> bool {
    true
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// Linux nice values are per thread: a process's other threads are lowered with its main one.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_other_threads_of_a_process_are_lowered() {
        let (tid_tx, tid_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let worker = std::thread::spawn(move || {
            // SAFETY: gettid takes no arguments and cannot fail.
            let tid = unsafe { libc::syscall(libc::SYS_gettid) };
            tid_tx.send(tid).unwrap();
            // Held until the check is done: the thread must exist while its niceness is read.
            let _ = done_rx.recv();
        });
        let tid = tid_rx.recv().unwrap();
        lower_other_threads(std::process::id());
        // SAFETY: getpriority takes two integers and has no memory effects.
        let nice = unsafe { libc::getpriority(libc::PRIO_PROCESS, tid as libc::id_t) };
        done_tx.send(()).unwrap();
        worker.join().unwrap();
        assert!(nice >= LOWERED_NICE, "the thread runs at nice {nice}");
    }

    /// macOS: the start time comes from `kinfo_proc` (offset 0: seconds, then microseconds) and agrees with what sysinfo
    /// reads through `proc_pidinfo` for a process of our own.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_start_time_is_read_from_kinfo_proc() {
        let mut buf = [0u64; 128];
        buf[0] = 1_700_000_000;
        buf[1] = 250_000 | (0xdead_u64 << 32);
        assert_eq!(
            start_from_kinfo(0, 648, &buf).map(crate::StartTime::as_micros),
            Some(1_700_000_000_250_000)
        );
        assert_eq!(start_from_kinfo(-1, 648, &buf), None, "the call failed");
        assert_eq!(start_from_kinfo(0, 0, &buf), None, "no such process");
        assert_eq!(start_from_kinfo(0, 648, &[0; 2]), None, "a zero start");
        assert_eq!(
            start_from_kinfo(0, 648, &[u64::MAX, 0]),
            None,
            "a negative start"
        );
        let me = std::process::id();
        let ours = start_time(me).unwrap().as_micros();
        let mut sys = sysinfo::System::new().expect("a System");
        let pid = sysinfo::Pid::from_u32(me);
        sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[pid]), true);
        assert_eq!(ours / 1_000_000, sys.process(pid).unwrap().start_time());
        assert_eq!(start_time(u32::MAX), None, "not a pid_t");
        assert_eq!(start_time(i32::MAX as u32), None, "no such process");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_failed_listing_is_unknown_not_an_empty_list() {
        assert_eq!(
            read_listing(-1, 1024),
            Listing::Unknown,
            "-1 is the call failing"
        );
        assert_eq!(read_listing(0, 1024), Listing::Count(0), "0 is no children");
        assert_eq!(read_listing(3, 1024), Listing::Count(3));
        assert_eq!(
            read_listing(4, 4),
            Listing::Grow,
            "a full buffer may have cut the list"
        );
        assert_eq!(
            read_listing(1 << 20, 1 << 20),
            Listing::Count(1 << 20),
            "the buffer's ceiling"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn children_are_listed_for_one_pid_and_the_buffer_grows() {
        let mut kids: Vec<_> = (0..3)
            .map(|_| crate::command("sleep").arg("60").spawn().unwrap())
            .collect();
        let me = std::process::id();
        for room in [1, 2, 3, 1024] {
            let mut got = child_pids_in(me, room).unwrap();
            got.retain(|p| kids.iter().any(|k| k.id() == *p));
            assert_eq!(got.len(), 3, "room {room}");
        }
        assert_eq!(child_pids_in(u32::MAX, 4), Some(vec![]), "not a pid_t");
        for k in &mut kids {
            let _ = k.kill();
            let _ = k.wait();
        }
    }

    #[test]
    fn ids_that_could_hit_the_caller_or_everything_are_refused() {
        // 0 and 1 would signal our own group or init; ids beyond pid_t are not processes at all.
        for id in [0, 1, u32::MAX, u32::MAX / 2 + 2] {
            assert!(!signal_group(id, SIGTERM), "group {id}");
            assert!(!signal_pid(id, SIGTERM), "pid {id}");
        }
    }
}

/// The CPU time (user + system) `pid` has used, in microseconds, with the start time of that process from the same OS call
/// where the OS gives both (rule 53); from a read of that pid only. `None` when there is no such process or the OS did not
/// say.
#[cfg(target_os = "linux")]
pub fn cpu_sample(pid: u32) -> Option<crate::usage::CpuSample> {
    // SAFETY: sysconf takes an integer and has no preconditions.
    let hz = u64::try_from(unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).ok()?;
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    Some(crate::usage::CpuSample {
        micros: crate::usage::cpu_micros_from_stat(&stat, hz)?,
        started: crate::identity::parse_stat_start(&stat).and_then(start_from_ticks),
        stopped: crate::runstate::parse_stat_state(&stat).map(crate::runstate::is_stop_letter),
        waited_micros: crate::usage::waited_micros_from_stat(&stat, hz),
        io: std::fs::read_to_string(format!("/proc/{pid}/io"))
            .ok()
            .as_deref()
            .and_then(io_from_proc),
        threads: crate::usage::threads_from_stat(&stat),
    })
}

/// `rchar` and `wchar` of a `/proc/<pid>/io` text: every byte the process read or wrote through a system call (files, pipes, sockets).
/// `read_bytes`/`write_bytes` count only what reached a block device, which a tmpfs or a warm page cache never does, so a process
/// that writes to a container's tmpfs would look idle.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn io_from_proc(text: &str) -> Option<crate::usage::IoBytes> {
    let field = |name: &str| {
        text.lines().find_map(|l| {
            l.strip_prefix(name)?
                .strip_prefix(':')?
                .trim()
                .parse::<u64>()
                .ok()
        })
    };
    Some(crate::usage::IoBytes {
        read: field("rchar")?,
        written: field("wchar")?,
        other: 0,
    })
}

/// See the Linux version: `proc_pidinfo(PROC_PIDTASKALLINFO)` gives the BSD info (start time) and the task totals (in Mach
/// absolute time units, not nanoseconds on Apple silicon, converted with `mach_timebase_info`) in one call. A process
/// that call refuses (a setuid child) is read with `PROC_PIDTASKINFO` and has no start time in the sample.
#[cfg(target_os = "macos")]
pub fn cpu_sample(pid: u32) -> Option<crate::usage::CpuSample> {
    let (numer, denom) = timebase()?;
    let raw = pid;
    let pid = libc::c_int::try_from(pid).ok()?;
    let usage = rusage_of(pid);
    let mut all = std::mem::MaybeUninit::<libc::proc_taskallinfo>::zeroed();
    let size = libc::c_int::try_from(std::mem::size_of::<libc::proc_taskallinfo>()).ok()?;
    // SAFETY: proc_pidinfo fills at most `size` bytes of the zero-initialised struct; it is read only when the call
    // returned the full size.
    let got = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTASKALLINFO,
            0,
            all.as_mut_ptr().cast(),
            size,
        )
    };
    let (task, started, stopped) = if got == size {
        // SAFETY: filled by the call, which returned its whole size.
        let all = unsafe { all.assume_init() };
        let secs: u64 = all.pbsd.pbi_start_tvsec;
        (
            all.ptinfo,
            secs.checked_mul(1_000_000)?
                .checked_add(all.pbsd.pbi_start_tvusec)?,
            Some(all.pbsd.pbi_status == SSTOP),
        )
    } else {
        // This call carries no identity: the start time is read before it and after it, and the sample is dropped if the
        // pid changed hands in between (rule 53).
        let before = start_time(raw)?;
        let mut info = std::mem::MaybeUninit::<libc::proc_taskinfo>::zeroed();
        let size = libc::c_int::try_from(std::mem::size_of::<libc::proc_taskinfo>()).ok()?;
        // SAFETY: as above, for the smaller struct.
        let got = unsafe {
            libc::proc_pidinfo(
                pid,
                libc::PROC_PIDTASKINFO,
                0,
                info.as_mut_ptr().cast(),
                size,
            )
        };
        if got != size {
            return None;
        }
        // SAFETY: filled by the call, which returned its whole size.
        let info = unsafe { info.assume_init() };
        let threads = u32::try_from(info.pti_threadnum).ok();
        let micros = task_micros(info, numer, denom);
        return (start_time(raw)? == before).then_some(crate::usage::CpuSample {
            micros,
            started: Some(before),
            stopped: None,
            waited_micros: usage.map(|u| waited_micros(&u, numer, denom)),
            io: usage.map(|u| disk_io(&u)),
            threads,
        });
    };
    Some(crate::usage::CpuSample {
        micros: task_micros(task, numer, denom),
        started: Some(crate::StartTime::from_micros(started)).filter(|t| t.as_micros() > 0),
        stopped,
        waited_micros: usage.map(|u| waited_micros(&u, numer, denom)),
        io: usage.map(|u| disk_io(&u)),
        threads: u32::try_from(task.pti_threadnum).ok(),
    })
}

/// The nanoseconds of a Mach time unit, as a fraction.
#[cfg(target_os = "macos")]
#[allow(
    deprecated,
    reason = "libc marks the Mach timebase for mach2; one call, no new dependency"
)]
fn timebase() -> Option<(u32, u32)> {
    static TIMEBASE: std::sync::OnceLock<Option<(u32, u32)>> = std::sync::OnceLock::new();
    *TIMEBASE.get_or_init(|| {
        let mut tb = libc::mach_timebase_info { numer: 0, denom: 0 };
        // SAFETY: mach_timebase_info fills the struct it is given.
        let rc = unsafe { libc::mach_timebase_info(&raw mut tb) };
        (rc == 0 && tb.denom != 0).then_some((tb.numer, tb.denom))
    })
}

/// The resources `pid` has used (`proc_pid_rusage`); `None` when the call refuses.
#[cfg(target_os = "macos")]
fn rusage_of(pid: libc::c_int) -> Option<libc::rusage_info_v2> {
    let mut info = std::mem::MaybeUninit::<libc::rusage_info_v2>::zeroed();
    // SAFETY: proc_pid_rusage fills the struct of the flavour it is given (RUSAGE_INFO_V2 is rusage_info_v2); it is read only on success.
    let rc = unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V2, info.as_mut_ptr().cast()) };
    if rc != 0 {
        return None;
    }
    // SAFETY: filled by the call, which succeeded.
    Some(unsafe { info.assume_init() })
}

/// The disk bytes read and written. macOS has no per-process count of pipe bytes; output to a pipe is seen by the caller that reads it.
#[cfg(target_os = "macos")]
fn disk_io(info: &libc::rusage_info_v2) -> crate::usage::IoBytes {
    crate::usage::IoBytes {
        read: info.ri_diskio_bytesread,
        written: info.ri_diskio_byteswritten,
        other: 0,
    }
}

/// The CPU time of the children waited for (Mach time units, as the process's own).
#[cfg(target_os = "macos")]
fn waited_micros(info: &libc::rusage_info_v2, numer: u32, denom: u32) -> u64 {
    crate::usage::mach_to_micros(
        info.ri_child_user_time
            .saturating_add(info.ri_child_system_time),
        numer,
        denom,
    )
}

/// `pbi_status` of a process stopped by a signal (`SSTOP` in `<sys/proc.h>`).
#[cfg(target_os = "macos")]
const SSTOP: u32 = 4;

#[cfg(target_os = "macos")]
fn task_micros(info: libc::proc_taskinfo, numer: u32, denom: u32) -> u64 {
    crate::usage::mach_to_micros(
        info.pti_total_user.saturating_add(info.pti_total_system),
        numer,
        denom,
    )
}

/// See the Linux version: `GetProcessTimes` gives the creation time and the CPU times (kernel + user, in 100 ns units) in one
/// call.
#[cfg(windows)]
pub fn cpu_sample(pid: u32) -> Option<crate::usage::CpuSample> {
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME};
    use windows_sys::Win32::System::Threading::{
        GetProcessIoCounters, GetProcessTimes, IO_COUNTERS, OpenProcess,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    // SAFETY: OpenProcess takes plain values; the handle is closed below; four writable FILETIMEs and one IO_COUNTERS.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let mut t = [FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        }; 4];
        let [c, e, k, u] = &mut t;
        let ok = GetProcessTimes(h, c, e, k, u);
        // The same handle, so the same process as the times (rule 53): every byte it read, wrote or moved in another I/O call.
        let mut io: IO_COUNTERS = std::mem::zeroed();
        let io_ok = GetProcessIoCounters(h, &raw mut io);
        CloseHandle(h);
        if ok == 0 {
            return None;
        }
        let ft = |f: &FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
        Some(crate::usage::CpuSample {
            micros: ft(&t[2]).saturating_add(ft(&t[3])) / 10,
            started: crate::identity::micros_from_filetime(ft(&t[0]))
                .map(crate::StartTime::from_micros),
            stopped: None,
            waited_micros: None,
            io: (io_ok != 0).then_some(crate::usage::IoBytes {
                read: io.ReadTransferCount,
                written: io.WriteTransferCount,
                other: io.OtherTransferCount,
            }),
            threads: None,
        })
    }
}

/// The file name of the program `pid` runs now (`cargo`, `node.exe`): a script is its interpreter. `None` when the process is gone or
/// the OS does not say.
#[cfg(unix)]
pub fn program_name_of(pid: u32) -> Option<String> {
    #[cfg(target_os = "linux")]
    let path = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    #[cfg(target_os = "macos")]
    let path = exe_raw(pid).or_else(|| exec_path_of(pid))?;
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let path = exe_of(pid)?;
    let name = path.file_name()?.to_string_lossy().into_owned();
    // Linux says so of a file that was replaced while it runs (a rebuilt tool).
    Some(
        name.strip_suffix(" (deleted)")
            .map(str::to_owned)
            .unwrap_or(name),
    )
}

/// See the Unix version.
#[cfg(windows)]
pub fn program_name_of(pid: u32) -> Option<String> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    let mut buf = [0u16; 1024];
    let mut len = buf.len() as u32;
    // SAFETY: OpenProcess takes plain values; the buffer is writable for the length passed; the handle is closed.
    let ok = unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if h.is_null() {
            return None;
        }
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &raw mut len);
        CloseHandle(h);
        ok
    };
    let path = std::ffi::OsString::from_wide(buf.get(..usize::try_from(len).ok()?)?);
    (ok != 0)
        .then(|| {
            std::path::Path::new(&path)
                .file_name()?
                .to_str()
                .map(str::to_owned)
        })
        .flatten()
}

/// The command line of `pid` as its program and arguments (`/proc/<pid>/cmdline`). `None` when the process is gone or the OS does not
/// say (another user's process, a kernel thread with no command line). Read by pid: the caller pairs it with the identity
/// ([`crate::helper::read`]).
#[cfg(target_os = "linux")]
pub fn command_line_of(pid: u32) -> Option<Vec<std::ffi::OsString>> {
    use std::io::Read;
    use std::os::unix::ffi::OsStringExt;
    // At most `MAX_COMMAND_LINE_BYTES`: the file has the size of the arguments of a process we do not know, and is read whole.
    let mut raw = Vec::new();
    std::fs::File::open(format!("/proc/{pid}/cmdline"))
        .ok()?
        .take(MAX_COMMAND_LINE_BYTES)
        .read_to_end(&mut raw)
        .ok()?;
    split_nul_arguments(&raw, usize::MAX)
        .map(|v| v.into_iter().map(std::ffi::OsString::from_vec).collect())
}

/// The most bytes of one process's command line that are read (the register tells a program by its first arguments and its unit by the
/// flags among them: a longer line is cut, and what is cut is never judged).
#[cfg(target_os = "linux")]
const MAX_COMMAND_LINE_BYTES: u64 = 1 << 20;

/// The most arguments of one command line that are kept, whatever reader gave them.
#[cfg(any(unix, windows, test))]
const MAX_ARGUMENTS: usize = 8192;

/// The arguments of a `/proc/<pid>/cmdline` (or the argument part of `KERN_PROCARGS2`): `count` strings that end in NUL (`usize::MAX`:
/// all of them). `None` for an empty text (no command line).
#[cfg(any(unix, test))]
pub(crate) fn split_nul_arguments(raw: &[u8], count: usize) -> Option<Vec<Vec<u8>>> {
    if raw.is_empty() {
        return None;
    }
    let body = raw.strip_suffix(&[0]).unwrap_or(raw);
    Some(
        body.split(|b| *b == 0)
            .take(count.min(MAX_ARGUMENTS))
            .map(<[u8]>::to_vec)
            .collect(),
    )
}

/// See the Linux version: `sysctl(KERN_PROCARGS2)`, whose text is the argument count, the executable's path, padding NULs, then the
/// arguments.
#[cfg(target_os = "macos")]
pub fn command_line_of(pid: u32) -> Option<Vec<std::ffi::OsString>> {
    use std::os::unix::ffi::OsStringExt;
    let buf = procargs2(pid)?;
    procargs2_arguments(&buf).map(|v| v.into_iter().map(std::ffi::OsString::from_vec).collect())
}

/// The `KERN_PROCARGS2` text of `pid`.
#[cfg(target_os = "macos")]
fn procargs2(pid: u32) -> Option<Vec<u8>> {
    let pid = libc::c_int::try_from(pid).ok()?;
    let mut max: libc::c_int = 0;
    let mut size = std::mem::size_of::<libc::c_int>();
    // SAFETY: sysctlbyname writes one c_int into `max`, whose size is passed.
    let ok = unsafe {
        libc::sysctlbyname(
            c"kern.argmax".as_ptr(),
            (&raw mut max).cast(),
            &raw mut size,
            std::ptr::null_mut(),
            0,
        )
    };
    let mut buf = vec![0u8; usize::try_from(max).ok().filter(|m| ok == 0 && *m > 0)?];
    let mut mib = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
    let mut len = buf.len();
    // SAFETY: a three-integer name, and a buffer of `len` writable bytes the kernel fills; it sets `len` to what it wrote.
    let rc = unsafe {
        libc::sysctl(
            mib.as_mut_ptr(),
            3,
            buf.as_mut_ptr().cast(),
            &raw mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    if rc != 0 {
        return None;
    }
    buf.truncate(len);
    Some(buf)
}

/// The executable path the system saved when `pid` started (the first string of its `KERN_PROCARGS2` text, after the argument count),
/// which is the program's name even after its file was removed or replaced. Never argument 0, which the starter chooses.
#[cfg(target_os = "macos")]
pub fn exec_path_of(pid: u32) -> Option<std::path::PathBuf> {
    exec_path_in(&procargs2(pid)?)
}

/// See [`exec_path_of`].
#[cfg(all(unix, any(target_os = "macos", test)))]
pub(crate) fn exec_path_in(buf: &[u8]) -> Option<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let rest = buf.get(4..)?;
    let end = rest.iter().position(|b| *b == 0)?;
    let path = rest.get(..end).filter(|p| !p.is_empty())?;
    Some(std::path::PathBuf::from(std::ffi::OsStr::from_bytes(path)))
}

/// The arguments in a `KERN_PROCARGS2` buffer: an `int` count, the executable's path, NUL padding, then `count` strings (argument 0
/// first). `None` when the buffer is not that shape.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn procargs2_arguments(buf: &[u8]) -> Option<Vec<Vec<u8>>> {
    let head: [u8; 4] = buf.get(..4)?.try_into().ok()?;
    let argc = usize::try_from(i32::from_ne_bytes(head))
        .ok()
        .filter(|n| *n > 0)?;
    let rest = buf.get(4..)?;
    let path_end = rest.iter().position(|b| *b == 0)?;
    let after_path = rest.get(path_end..)?;
    let start = after_path.iter().position(|b| *b != 0)?;
    split_nul_arguments(after_path.get(start..)?, argc)
}

/// See the Linux version: `NtQueryInformationProcess(ProcessCommandLineInformation)`, split the way `CommandLineToArgvW` splits.
#[cfg(windows)]
pub fn command_line_of(pid: u32) -> Option<Vec<std::ffi::OsString>> {
    use std::os::windows::ffi::OsStringExt;
    use windows_sys::Win32::Foundation::CloseHandle;
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    /// `PROCESSINFOCLASS` value `ProcessCommandLineInformation`.
    const PROCESS_COMMAND_LINE_INFORMATION: i32 = 60;
    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtQueryInformationProcess(
            process: *mut core::ffi::c_void,
            class: i32,
            info: *mut core::ffi::c_void,
            length: u32,
            returned: *mut u32,
        ) -> i32;
    }
    // SAFETY: OpenProcess takes plain values; the handle is closed below.
    let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if h.is_null() {
        return None;
    }
    // A UNICODE_STRING (length, capacity, pointer) followed by its text, in a buffer of 8-byte units (the pointer's alignment).
    let mut units = vec![0u64; 1024];
    let text = loop {
        let mut returned = 0u32;
        let bytes = u32::try_from(units.len() * 8).ok()?;
        // SAFETY: the buffer is writable for `bytes` bytes; the handle is open; `returned` is a writable u32.
        let status = unsafe {
            NtQueryInformationProcess(
                h,
                PROCESS_COMMAND_LINE_INFORMATION,
                units.as_mut_ptr().cast(),
                bytes,
                &raw mut returned,
            )
        };
        // STATUS_INFO_LENGTH_MISMATCH, STATUS_BUFFER_OVERFLOW, STATUS_BUFFER_TOO_SMALL: ask again with the size it named.
        if matches!(status as u32, 0xC000_0004 | 0x8000_0005 | 0xC000_0023)
            && units.len() < (1 << 16)
        {
            units.resize((returned as usize).div_ceil(8).max(units.len() * 2), 0);
            continue;
        }
        if status != 0 {
            break None;
        }
        // SAFETY: the call succeeded, so the buffer starts with a UNICODE_STRING whose text it holds (inside the buffer).
        let wide = unsafe {
            let us = units.as_ptr().cast::<u16>();
            let length = usize::from(*us) / 2;
            let ptr = *units.as_ptr().add(1) as usize as *const u16;
            let base = units.as_ptr() as usize;
            if (ptr as usize) < base || (ptr as usize) + length * 2 > base + units.len() * 8 {
                break None;
            }
            std::slice::from_raw_parts(ptr, length).to_vec()
        };
        break Some(wide);
    };
    // SAFETY: the handle was opened above.
    unsafe { CloseHandle(h) };
    Some(
        split_windows_command_line(&text?)
            .into_iter()
            .map(|w| std::ffi::OsString::from_wide(&w))
            .collect(),
    )
}

/// The arguments of a Windows command line (UTF-16), by the rules of `CommandLineToArgvW`: a space or tab ends an argument outside quotes,
/// `"` toggles quoting, `2n` backslashes before a quote are `n` backslashes and the quote toggles, `2n+1` are `n` and a literal quote.
#[cfg(any(windows, test))]
pub(crate) fn split_windows_command_line(line: &[u16]) -> Vec<Vec<u16>> {
    let (space, tab, quote, slash) = (
        u16::from(b' '),
        u16::from(b'\t'),
        u16::from(b'"'),
        u16::from(b'\\'),
    );
    let mut out = Vec::new();
    let mut cur: Vec<u16> = Vec::new();
    let (mut in_arg, mut quoted) = (false, false);
    let mut i = 0;
    while i < line.len() {
        let c = line[i];
        if c == slash {
            let mut n = 0;
            while i < line.len() && line[i] == slash {
                n += 1;
                i += 1;
            }
            if i < line.len() && line[i] == quote {
                cur.extend(std::iter::repeat_n(slash, n / 2));
                if n % 2 == 1 {
                    cur.push(quote);
                    i += 1;
                }
                in_arg = true;
            } else {
                cur.extend(std::iter::repeat_n(slash, n));
                in_arg = true;
            }
            continue;
        }
        if c == quote {
            quoted = !quoted;
            in_arg = true;
        } else if (c == space || c == tab) && !quoted {
            if in_arg {
                if out.len() >= MAX_ARGUMENTS {
                    return out;
                }
                out.push(std::mem::take(&mut cur));
                in_arg = false;
            }
        } else {
            cur.push(c);
            in_arg = true;
        }
        i += 1;
    }
    if in_arg {
        out.push(cur);
    }
    out
}

/// The working folder of `pid` (`/proc/<pid>/cwd`); `None` when the process is gone or the OS does not say.
#[cfg(target_os = "linux")]
pub fn cwd_of(pid: u32) -> Option<std::path::PathBuf> {
    std::fs::read_link(format!("/proc/{pid}/cwd")).ok()
}

/// See the Linux version: `proc_pidinfo(PROC_PIDVNODEPATHINFO)`.
#[cfg(target_os = "macos")]
pub fn cwd_of(pid: u32) -> Option<std::path::PathBuf> {
    use std::os::unix::ffi::OsStrExt;
    let pid = libc::c_int::try_from(pid).ok()?;
    let mut info = std::mem::MaybeUninit::<libc::proc_vnodepathinfo>::zeroed();
    let size = libc::c_int::try_from(std::mem::size_of::<libc::proc_vnodepathinfo>()).ok()?;
    // SAFETY: proc_pidinfo writes at most `size` bytes into the buffer, which is that large, and returns how many it wrote.
    let n = unsafe {
        libc::proc_pidinfo(
            pid,
            libc::PROC_PIDVNODEPATHINFO,
            0,
            info.as_mut_ptr().cast(),
            size,
        )
    };
    if n != size {
        return None;
    }
    // SAFETY: the call filled the whole structure.
    let info = unsafe { info.assume_init() };
    // SAFETY: the path is a NUL-terminated C string inside the structure (zeroed first, so it ends in the buffer).
    let path = unsafe { std::ffi::CStr::from_ptr(info.pvi_cdir.vip_path.as_ptr().cast()) };
    (!path.to_bytes().is_empty())
        .then(|| std::path::PathBuf::from(std::ffi::OsStr::from_bytes(path.to_bytes())))
}

/// Windows does not give another process's working folder without reading its memory: a relative file name in a command line there
/// stays unresolved, and such a unit matches nothing (see [`crate::helper::CommandLine::names_a_unit`]).
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn cwd_of(_pid: u32) -> Option<std::path::PathBuf> {
    None
}

/// No command line is read on this platform.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
pub fn command_line_of(_pid: u32) -> Option<Vec<std::ffi::OsString>> {
    None
}

/// The busy and all processor time of the machine since it started, microseconds (`GetSystemTimes`).
#[cfg(windows)]
pub fn machine_cpu() -> Option<(u64, u64)> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::GetSystemTimes;
    let zero = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let (mut idle, mut kernel, mut user) = (zero, zero, zero);
    // SAFETY: three writable FILETIMEs.
    if unsafe { GetSystemTimes(&raw mut idle, &raw mut kernel, &raw mut user) } == 0 {
        return None;
    }
    let ft = |f: FILETIME| (u64::from(f.dwHighDateTime) << 32) | u64::from(f.dwLowDateTime);
    // The kernel's time holds the idle time.
    let all = ft(kernel).saturating_add(ft(user)) / 10;
    Some((all.saturating_sub(ft(idle) / 10), all))
}

/// See the Windows version: elsewhere the load source of the caller counts it.
#[cfg(not(windows))]
pub fn machine_cpu() -> Option<(u64, u64)> {
    None
}

/// The programs that run on the machine and their threads, each `None` when the system does not tell. Linux keeps no count of programs, and
/// a container's `/proc` holds only its own.
#[cfg(target_os = "linux")]
pub fn machine_programs() -> (Option<u64>, Option<u64>) {
    let text = std::fs::read_to_string("/proc/loadavg");
    (None, text.ok().and_then(|t| threads_of_loadavg(&t)))
}

/// The threads in `/proc/loadavg`: `0.20 0.18 0.12 1/80 11206` has 80.
#[cfg(any(target_os = "linux", test))]
fn threads_of_loadavg(text: &str) -> Option<u64> {
    let (_, all) = text.split_whitespace().nth(3)?.split_once('/')?;
    all.parse().ok()
}

/// See the Linux version (`processor_set_statistics`).
#[cfg(target_os = "macos")]
pub fn machine_programs() -> (Option<u64>, Option<u64>) {
    /// `processor_set_load_info` of `<mach/processor_info.h>`.
    #[repr(C)]
    struct Load {
        tasks: libc::c_int,
        threads: libc::c_int,
        load_average: libc::c_int,
        mach_factor: libc::c_int,
    }
    const LOAD_INFO: libc::c_int = 4;
    unsafe extern "C" {
        fn mach_host_self() -> libc::c_uint;
        fn processor_set_default(host: libc::c_uint, set: *mut libc::c_uint) -> libc::c_int;
        fn processor_set_statistics(
            set: libc::c_uint,
            flavor: libc::c_int,
            info: *mut Load,
            count: *mut libc::c_uint,
        ) -> libc::c_int;
    }
    // The port is asked for once: each time would add a right to it.
    static SET: std::sync::OnceLock<Option<libc::c_uint>> = std::sync::OnceLock::new();
    let set = *SET.get_or_init(|| {
        let mut set = 0;
        // SAFETY: the call fills the port it is given.
        let rc = unsafe { processor_set_default(mach_host_self(), &raw mut set) };
        (rc == 0).then_some(set)
    });
    let Some(set) = set else { return (None, None) };
    let mut load = Load {
        tasks: 0,
        threads: 0,
        load_average: 0,
        mach_factor: 0,
    };
    let mut count = 4;
    // SAFETY: the struct is as long as the count says, in integers; it is read only when the call filled it.
    let rc = unsafe { processor_set_statistics(set, LOAD_INFO, &raw mut load, &raw mut count) };
    if rc != 0 {
        return (None, None);
    }
    (
        u64::try_from(load.tasks).ok(),
        u64::try_from(load.threads).ok(),
    )
}

/// See the Linux version (`GetPerformanceInfo`).
#[cfg(windows)]
pub fn machine_programs() -> (Option<u64>, Option<u64>) {
    use windows_sys::Win32::System::ProcessStatus::{GetPerformanceInfo, PERFORMANCE_INFORMATION};
    let size = std::mem::size_of::<PERFORMANCE_INFORMATION>() as u32;
    // SAFETY: the struct is plain numbers, writable, and its size is given.
    let (ok, info) = unsafe {
        let mut info: PERFORMANCE_INFORMATION = std::mem::zeroed();
        info.cb = size;
        (GetPerformanceInfo(&raw mut info, size), info)
    };
    if ok == 0 {
        return (None, None);
    }
    (
        Some(info.ProcessCount.into()),
        Some(info.ThreadCount.into()),
    )
}

/// Elsewhere: not read.
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn machine_programs() -> (Option<u64>, Option<u64>) {
    (None, None)
}

/// What `pid`, ended or not, and the children it waited for have used, from the system's own count: CPU microseconds and bytes. On Unix
/// it can be read until the process is reaped, so also after its end. No bytes: Linux can refuse them for a process that has ended (seen
/// in CI run 11781).
#[cfg(target_os = "linux")]
pub fn final_count(pid: u32) -> Option<(u64, Option<crate::usage::IoBytes>)> {
    let s = cpu_sample(pid)?;
    Some((s.micros.saturating_add(s.waited_micros?), s.io))
}

/// See the Linux version. The bytes are those of the process alone.
#[cfg(target_os = "macos")]
pub fn final_count(pid: u32) -> Option<(u64, Option<crate::usage::IoBytes>)> {
    let (numer, denom) = timebase()?;
    let used = rusage_of(libc::c_int::try_from(pid).ok()?)?;
    let own = used.ri_user_time.saturating_add(used.ri_system_time);
    let own = crate::usage::mach_to_micros(own, numer, denom);
    Some((
        own.saturating_add(waited_micros(&used, numer, denom)),
        Some(disk_io(&used)),
    ))
}

/// The status of the child `pid`, which has ended, without reaping it; `None` while it runs.
#[cfg(unix)]
pub fn peek_child(pid: u32) -> std::io::Result<Option<std::process::ExitStatus>> {
    use std::os::unix::process::ExitStatusExt;
    let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
    // SAFETY: waitid fills the siginfo it is given; WNOWAIT leaves the child to be waited for. Zeroed, it names no process.
    let (rc, info) = unsafe {
        let rc = libc::waitid(
            libc::P_PID,
            pid,
            info.as_mut_ptr(),
            libc::WEXITED | libc::WNOWAIT | libc::WNOHANG,
        );
        (rc, info.assume_init())
    };
    if rc != 0 {
        return Err(std::io::Error::last_os_error());
    }
    // SAFETY: both fields are set for a child that has ended; zero says that none has.
    let (ended, status) = unsafe { (info.si_pid() != 0, info.si_status()) };
    Ok(ended.then(|| {
        // The form `wait` gives: the code in the second byte, a signal in the low one.
        std::process::ExitStatus::from_raw(match info.si_code {
            libc::CLD_EXITED => (status & 0xff) << 8,
            _ => status,
        })
    }))
}

/// Elsewhere: not read.
#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
pub fn cpu_sample(_pid: u32) -> Option<crate::usage::CpuSample> {
    None
}

/// The run state of `id`: `/proc/<pid>/stat` field 3 (`T` or `t` is stopped), read once with the start tick that names the
/// process.
#[cfg(target_os = "linux")]
pub fn run_state(id: crate::ProcessId) -> crate::RunState {
    let read = std::fs::read_to_string(format!("/proc/{}/stat", id.pid()));
    crate::runstate::from_read(id, read, start_from_ticks)
}

/// The run state of `id` from the CPU sample (macOS: `pbi_status` of the same `proc_pidinfo` call as the CPU time and the
/// start time); `Unknown` where the sample carries no state (Windows).
#[cfg(not(target_os = "linux"))]
pub fn run_state(id: crate::ProcessId) -> crate::RunState {
    crate::runstate::from_sample(id, cpu_sample(id.pid()), || start_time(id.pid()))
}

#[cfg(test)]
mod io_tests {
    #[test]
    fn the_io_count_is_rchar_plus_wchar_and_a_text_without_them_has_none() {
        let text = "rchar: 1200\nwchar: 34\nsyscr: 5\nsyscw: 2\nread_bytes: 0\nwrite_bytes: 0\ncancelled_write_bytes: 0\n";
        assert_eq!(
            super::io_from_proc(text).map(|i| (i.read, i.written, i.total())),
            Some((1200, 34, 1234))
        );
        assert_eq!(super::io_from_proc("read_bytes: 9\nwrite_bytes: 9\n"), None);
    }

    #[test]
    fn the_threads_of_the_machine_are_the_second_number_of_the_fourth_word() {
        assert_eq!(
            super::threads_of_loadavg("0.20 0.18 0.12 1/80 11206\n"),
            Some(80)
        );
        assert_eq!(super::threads_of_loadavg("0.20 0.18 0.12"), None);
    }

    /// Three threads that wait more than before, in this process and on the machine.
    #[test]
    fn threads_that_wait_are_counted() {
        let own = || {
            let me = crate::ProcessId::of(std::process::id()).unwrap();
            let rows = crate::Looker::of(me).look(&[]);
            rows.iter().find(|r| r.id == me).unwrap().threads
        };
        let before = own();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let wait = std::sync::Arc::new(std::sync::Mutex::new(wait));
        let all: Vec<_> = (0..3)
            .map(|_| {
                let wait = std::sync::Arc::clone(&wait);
                std::thread::spawn(move || wait.lock().map(|w| w.recv().is_ok()).is_ok())
            })
            .collect();
        let now = own();
        if cfg!(windows) {
            // Without a job there is no listing.
            assert_eq!((before, now), (None, None));
        } else {
            assert!(now.unwrap() >= 4 && now > before, "{before:?} {now:?}");
        }
        let (programs, threads) = crate::machine_programs();
        assert!(threads.unwrap() >= 4, "{threads:?}");
        assert_eq!(programs.is_none(), cfg!(target_os = "linux"));
        assert!(programs.is_none_or(|p| p > 1 && p <= threads.unwrap()));
        drop(go);
        for t in all {
            t.join().unwrap();
        }
    }
}
