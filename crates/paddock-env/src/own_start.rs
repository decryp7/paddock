//! When this program started, by the system's own record: for `test_own` (and Debrief's `test_guard`), which tells by it what the running test made.
//! `paddock_proc` reads the start of any process; it stands above this crate, and here the program asks only about itself.

use std::io;
use std::time::SystemTime;
#[cfg(any(target_os = "macos", target_os = "linux", windows, test))]
use std::time::{Duration, UNIX_EPOCH};

/// How much earlier than the start of its maker something new may seem to be made. A file system takes the time of the last clock tick
/// (milliseconds) and some keep whole seconds only, which is the largest step; twice that is enough. On APFS a new folder was never older
/// than the clock (50 folders, 2 January 2027); a test below asks the file system it runs on. The start itself needs no room: on Linux it is
/// read up to a second too early, never too late. It gives a slow start no time: a started test makes its own folder.
pub(crate) const COARSE: std::time::Duration = std::time::Duration::from_secs(2);

#[cfg(target_os = "macos")]
pub(crate) fn own_start() -> io::Result<SystemTime> {
    // SAFETY: an all-zero `proc_bsdinfo` is a valid value of plain numbers, and the call writes at most `size` bytes into it.
    let info = unsafe {
        let mut info: libc::proc_bsdinfo = std::mem::zeroed();
        let size = std::mem::size_of_val(&info) as libc::c_int;
        let wrote = libc::proc_pidinfo(
            libc::getpid(),
            libc::PROC_PIDTBSDINFO,
            0,
            (&raw mut info).cast(),
            size,
        );
        if wrote != size {
            return Err(io::Error::last_os_error());
        }
        info
    };
    Ok(UNIX_EPOCH
        + Duration::from_secs(info.pbi_start_tvsec)
        + Duration::from_micros(info.pbi_start_tvusec))
}

#[cfg(target_os = "linux")]
pub(crate) fn own_start() -> io::Result<SystemTime> {
    let stat = std::fs::read_to_string("/proc/self/stat")?;
    let system = std::fs::read_to_string("/proc/stat")?;
    // SAFETY: takes and returns a plain number.
    let per_second = unsafe { libc::sysconf(libc::_SC_CLK_TCK) };
    u64::try_from(per_second)
        .ok()
        .and_then(|per_second| from_proc(&stat, &system, per_second))
        .ok_or_else(|| io::Error::other("/proc says no start time"))
}

/// The start from `/proc/self/stat` (ticks since the boot) and `/proc/stat` (the boot).
#[cfg(any(target_os = "linux", test))]
fn from_proc(stat: &str, system: &str, per_second: u64) -> Option<SystemTime> {
    // The program's name stands in brackets and may hold any sign; field 22 is the 20th behind it.
    let ticks: u64 = stat
        .rsplit_once(')')?
        .1
        .split_whitespace()
        .nth(19)?
        .parse()
        .ok()?;
    let boot = system
        .lines()
        .find_map(|line| line.strip_prefix("btime "))?;
    let boot: u64 = boot.trim().parse().ok()?;
    let millis = ticks.checked_mul(1000)?.checked_div(per_second)?;
    Some(UNIX_EPOCH + Duration::from_secs(boot) + Duration::from_millis(millis))
}

#[cfg(windows)]
pub(crate) fn own_start() -> io::Result<SystemTime> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    /// 1 January 1970 in the steps of 100 ns that Windows counts from 1601.
    const UNIX: u64 = 116_444_736_000_000_000;
    let mut times = [FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    }; 4];
    let [created, ended, kernel, user] = &mut times;
    // SAFETY: the handle of this process is always valid, and the four times are writable.
    if unsafe { GetProcessTimes(GetCurrentProcess(), created, ended, kernel, user) } == 0 {
        return Err(io::Error::last_os_error());
    }
    let steps = (u64::from(times[0].dwHighDateTime) << 32) | u64::from(times[0].dwLowDateTime);
    Ok(UNIX_EPOCH + Duration::from_micros(steps.saturating_sub(UNIX) / 10))
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
pub(crate) fn own_start() -> io::Result<SystemTime> {
    Err(io::ErrorKind::Unsupported.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_program_started_a_moment_ago() {
        let age = SystemTime::now().duration_since(own_start().unwrap() - COARSE);
        let age = age.expect("not in the future");
        assert!(age < crate::hang_guard::HANG_GUARD, "{age:?}");
    }

    #[test]
    fn a_new_folder_seems_at_most_a_second_older_than_it_is() {
        for _ in 0..20 {
            let before = SystemTime::now();
            let made = tempfile::tempdir().unwrap();
            let born = made.path().metadata().unwrap().created().unwrap();
            let early = before.duration_since(born).unwrap_or_default();
            assert!(early <= COARSE / 2, "{early:?}");
        }
    }

    #[test]
    fn a_start_is_the_boot_and_the_ticks_since() {
        let stat = "7 (a (b) c) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 250 20 21";
        let start = UNIX_EPOCH + Duration::new(1_000_002, 500_000_000);
        assert_eq!(
            from_proc(stat, "cpu 1\nbtime 1000000\nx 2\n", 100),
            Some(start)
        );
        assert_eq!(from_proc(stat, "cpu 1\n", 100), None);
        assert_eq!(from_proc("7 (a) S 1", "btime 1\n", 100), None);
        assert_eq!(from_proc(stat, "btime 1\n", 0), None);
    }
}
