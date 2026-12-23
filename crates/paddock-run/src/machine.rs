//! What this machine has now: load averages, idle processor time and memory. One reader for everything that asks, so a number shown is the
//! number judged. Windows has no load average (sysinfo reports zeros), so it is not known there.

use std::sync::Mutex;

/// The 1-minute load, or None when this platform has none.
pub trait LoadSource: Send + Sync {
    /// The 1-, 5- and 15-minute load averages.
    fn load(&self) -> Option<[f64; 3]>;
    /// The share of CPU time that was idle since the last call, 0 to 100; `None` when this platform or this first call cannot say.
    fn idle_percent(&self) -> Option<f64> {
        None
    }
    /// Memory a new step could use now, in MiB: free plus what the system can reclaim (sysinfo's `available_memory`); `None` when the
    /// platform cannot say. Unknown is never read as "plenty" (ER-24, ER-33).
    fn available_memory_mb(&self) -> Option<u64> {
        None
    }
    /// The memory totals and swap in MiB (`total`, `swap used`, `swap total`); `None` when the platform cannot say. A machine with no
    /// swap answers a swap total of 0, which is a measurement, not a gap.
    fn memory_totals_mb(&self) -> Option<MemoryTotals> {
        None
    }
}

/// The bytes the caller can still write on the disk that holds `folder`, and the size of that disk.
///
/// # Errors
///
/// Why the system did not say.
#[cfg(unix)]
pub fn disk_bytes(folder: &std::path::Path) -> std::io::Result<(u64, u64)> {
    use std::os::unix::ffi::OsStrExt;
    let path = std::ffi::CString::new(folder.as_os_str().as_bytes())?;
    let mut s = std::mem::MaybeUninit::<libc::statvfs>::zeroed();
    // SAFETY: the path ends with a zero byte and the struct is writable; it is read only when the call filled it.
    let s = unsafe {
        if libc::statvfs(path.as_ptr(), s.as_mut_ptr()) != 0 {
            return Err(std::io::Error::last_os_error());
        }
        s.assume_init()
    };
    #[allow(clippy::unnecessary_cast)] // the width of a block count depends on the system
    let bytes = |blocks: u64| blocks.saturating_mul(s.f_frsize as u64);
    #[allow(clippy::unnecessary_cast)]
    Ok((bytes(s.f_bavail as u64), bytes(s.f_blocks as u64)))
}

/// See the Unix version.
///
/// # Errors
///
/// Why the system did not say.
#[cfg(windows)]
pub fn disk_bytes(folder: &std::path::Path) -> std::io::Result<(u64, u64)> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    // The call does not take every path with forward slashes.
    let native: std::path::PathBuf = folder.components().collect();
    let wide: Vec<u16> = native.as_os_str().encode_wide().chain([0]).collect();
    let (mut free, mut all) = (0u64, 0u64);
    // SAFETY: the path ends with a zero and outlives the call; both numbers are writable, the third is not asked for.
    let ok = unsafe {
        GetDiskFreeSpaceExW(
            wide.as_ptr(),
            &raw mut free,
            &raw mut all,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok((free, all))
}

/// The memory totals of the machine, in MiB: what `./dev health` judges next to the available memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryTotals {
    /// All memory.
    pub total_mb: u64,
    /// Swap in use.
    pub swap_used_mb: u64,
    /// All swap (0 when the machine has none).
    pub swap_total_mb: u64,
}

/// The operating system's load average and CPU idle share. The idle share is measured between two readings at least
/// `MINIMUM_CPU_UPDATE_INTERVAL` apart (a shorter span gives a meaningless 0 % use, which would read as "idle"): the first reading is taken when
/// this is made (primed), and until a reading older than the interval exists the answer is `None`, never a guess.
#[derive(Debug)]
pub struct SysLoad {
    cpu: Mutex<Cpu>,
}

#[derive(Debug)]
struct Cpu {
    sys: Option<sysinfo::System>,
    at: std::time::Instant,
    idle: Option<f64>,
}

impl Default for SysLoad {
    fn default() -> SysLoad {
        let sys = (!cfg!(windows))
            .then(|| sysinfo::System::new().ok())
            .flatten()
            .map(|mut s| {
                s.refresh_cpu_usage();
                s
            });
        SysLoad {
            cpu: Mutex::new(Cpu {
                sys,
                at: std::time::Instant::now(),
                idle: None,
            }),
        }
    }
}

impl LoadSource for SysLoad {
    fn load(&self) -> Option<[f64; 3]> {
        if cfg!(windows) {
            return None;
        }
        // Since sysinfo 0.40 the read can fail; an unknown load is `None`, like on Windows.
        let l = sysinfo::System::load_average().ok()?;
        Some([l.one, l.five, l.fifteen])
    }

    fn idle_percent(&self) -> Option<f64> {
        let mut guard = self.cpu.lock().ok()?;
        let Cpu { sys, at, idle } = &mut *guard;
        let sys = sys.as_mut()?;
        if at.elapsed() >= sysinfo::MINIMUM_CPU_UPDATE_INTERVAL {
            sys.refresh_cpu_usage();
            *idle = Some((100.0 - f64::from(sys.global_cpu_usage())).clamp(0.0, 100.0));
            *at = std::time::Instant::now();
        }
        *idle
    }

    fn available_memory_mb(&self) -> Option<u64> {
        let mut sys = sysinfo::System::new().ok()?;
        sys.refresh_memory();
        let bytes = sys.available_memory();
        // sysinfo answers 0 when it cannot read the figure: that is "unknown", not "no memory left".
        (bytes > 0).then_some(bytes / (1024 * 1024))
    }

    fn memory_totals_mb(&self) -> Option<MemoryTotals> {
        let mut sys = sysinfo::System::new().ok()?;
        sys.refresh_memory();
        let mb = |b: u64| b / (1024 * 1024);
        // sysinfo answers 0 when it cannot read the total: unknown, never "no memory".
        (sys.total_memory() > 0).then(|| MemoryTotals {
            total_mb: mb(sys.total_memory()),
            swap_used_mb: mb(sys.used_swap()),
            swap_total_mb: mb(sys.total_swap()),
        })
    }
}

/// A load made by hand, for tests.
#[derive(Debug)]
pub struct FakeLoad(
    Mutex<Option<[f64; 3]>>,
    Mutex<Option<f64>>,
    Mutex<Option<u64>>,
);

impl FakeLoad {
    /// A load of `one` (the other averages equal it), the idle share that goes with it ([`FakeLoad::set`]) and 64 GiB of memory available.
    pub fn new(one: f64) -> FakeLoad {
        FakeLoad(
            Mutex::new(Some([one, one, one])),
            Mutex::new(Some(Self::idle_of(one))),
            Mutex::new(Some(64 * 1024)),
        )
    }
    /// Changes the memory available, in MiB (None: unknown).
    pub fn set_memory_mb(&self, mb: Option<u64>) {
        if let Ok(mut m) = self.2.lock() {
            *m = mb;
        }
    }
    /// Changes the idle share (None: unknown).
    pub fn set_idle(&self, idle: Option<f64>) {
        if let Ok(mut m) = self.1.lock() {
            *m = idle;
        }
    }
    /// Changes the load, and the idle share with it as a machine would show it: a load of [`FakeLoad::BUSY_LOAD`] or more is a machine with
    /// 30 % of the CPU idle (4 of 14 cores, under the 7 a second step needs), under it a machine 100 % idle. A test that wants them apart
    /// calls [`FakeLoad::set_idle`] after.
    pub fn set(&self, one: f64) {
        if let Ok(mut m) = self.0.lock() {
            *m = Some([one, one, one]);
        }
        self.set_idle(Some(Self::idle_of(one)));
    }
    /// The load at and above which the fake shows a busy CPU.
    pub const BUSY_LOAD: f64 = 10.0;
    fn idle_of(load: f64) -> f64 {
        if load >= Self::BUSY_LOAD { 30.0 } else { 100.0 }
    }
    /// A platform without a load average.
    pub fn none() -> FakeLoad {
        FakeLoad(Mutex::new(None), Mutex::new(None), Mutex::new(None))
    }
}

impl LoadSource for FakeLoad {
    fn load(&self) -> Option<[f64; 3]> {
        self.0.lock().ok().and_then(|m| *m)
    }
    fn idle_percent(&self) -> Option<f64> {
        self.1.lock().ok().and_then(|m| *m)
    }
    fn available_memory_mb(&self) -> Option<u64> {
        self.2.lock().ok().and_then(|m| *m)
    }
}

/// `1.23 4.56 7.89`.
pub fn load_text(l: [f64; 3]) -> String {
    format!("{:.2} {:.2} {:.2}", l[0], l[1], l[2])
}
