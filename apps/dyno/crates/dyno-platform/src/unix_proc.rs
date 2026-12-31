//! What Dyno reads about a process through `libc` and sysinfo on macOS and Linux: its nice value, and which one it is.
//! Nothing here changes a process.

use crate::parse::time::started_from_unix_secs;
use dyno_core::ports::PlatformError;
use dyno_core::process::{Pid, ProcessRef};
use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System};

fn errno_error(what: &str) -> PlatformError {
    let e = std::io::Error::last_os_error();
    match e.raw_os_error() {
        Some(libc::ESRCH) => PlatformError::NotFound("The process has exited.".into()),
        Some(libc::EPERM) | Some(libc::EACCES) => {
            PlatformError::AccessDenied(format!("Dyno can't {what}: it belongs to another user or the system."))
        }
        _ => PlatformError::Failed(format!("Could not {what}: {e}")),
    }
}

/// The nice value of `pid`.
pub fn get_nice(pid: libc::pid_t) -> Result<i32, PlatformError> {
    // SAFETY: getpriority's errno is cleared first because -1 is also a valid nice value.
    let (v, err) = unsafe {
        *errno_ptr() = 0;
        let v = libc::getpriority(libc::PRIO_PROCESS, pid as libc::id_t);
        (v, *errno_ptr())
    };
    if err != 0 {
        return Err(errno_error("read the priority"));
    }
    Ok(v)
}

#[cfg(target_os = "macos")]
unsafe fn errno_ptr() -> *mut libc::c_int {
    libc::__error()
}
#[cfg(not(target_os = "macos"))]
unsafe fn errno_ptr() -> *mut libc::c_int {
    libc::__errno_location()
}

/// The process that has `pid` now, or `None` when there is none any more. Its start is left out when the system doesn't tell it.
pub fn running(pid: Pid) -> Option<ProcessRef> {
    let mut sys = match System::new() {
        Ok(sys) => sys,
        Err(why) => {
            log::warn!("the OS process table is unavailable (sysinfo): {why}; the start time of pid {pid} is unknown");
            return Some(ProcessRef { pid, started: None });
        }
    };
    let sp = sysinfo::Pid::from_u32(pid);
    sys.refresh_processes_specifics(ProcessesToUpdate::Some(&[sp]), true, ProcessRefreshKind::nothing());
    let secs = Some(sys.process(sp)?.start_time()).filter(|secs| *secs > 0);
    // The library has none for another account's process on macOS.
    #[cfg(target_os = "macos")]
    let secs = secs.or_else(|| crate::macos::procinfo::start_secs(pid).filter(|secs| *secs > 0));
    Some(ProcessRef {
        pid,
        started: secs.map(started_from_unix_secs),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_process_has_a_nice_value_and_a_start_time() {
        let pid = std::process::id();
        assert!(get_nice(pid as libc::pid_t).is_ok());
        assert!(running(pid).is_some_and(|p| p.started.is_some()));
    }

    /// The library tells no start of it on macOS, and 0 seconds became 1970.
    #[test]
    fn a_process_of_another_account_has_its_real_start() {
        let first = running(1).expect("process 1 always runs");
        assert!(
            first.started.is_some_and(|t| t > started_from_unix_secs(1_000_000_000)),
            "{first:?}"
        );
    }

    #[test]
    fn a_pid_that_does_not_exist_is_not_found() {
        assert!(running(u32::MAX - 1).is_none());
    }
}
