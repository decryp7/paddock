//! The one reader of the machine's resources (ER-22): disk, load and CPU, memory and swap, the open-file limit, the sccache server.
//!
//! `./dev health`, `./dev load`, the disk self-clean and `./dev disk` all read the machine through these functions, never through a
//! `df`, `sysctl` or `/proc` call of their own. Load, idle share and memory come from throttle's own reader
//! ([`paddock_throttle::gate::SysLoad`]), which is also what admits a heavy step, so a number health shows is the number the queue
//! acted on. A figure the platform cannot give is an `Err` with the cause, never a guess (ER-33).

use paddock_ci_config::settings::PADDOCK_DF;
use paddock_proc::{Limits, command, run_bounded};
use paddock_throttle::gate::{LoadSource, MemoryTotals, SysLoad};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How full one disk is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiskUse {
    /// The path whose disk was read.
    pub path: PathBuf,
    /// Percent of the disk in use, 0 to 100.
    pub used_percent: u8,
    /// Bytes available to the caller.
    pub free_bytes: u64,
}

/// Memory and swap, in MiB.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Memory {
    /// Free plus reclaimable memory a new step could use.
    pub available_mb: u64,
    /// All memory.
    pub total_mb: u64,
    /// Swap in use.
    pub swap_used_mb: u64,
    /// All swap (0: the machine has none).
    pub swap_total_mb: u64,
}

/// Everything one look at the machine found. A field is `Err(cause)` when it could not be read.
#[derive(Debug, Clone)]
pub struct Reading {
    /// The disk holding the folder that was asked about.
    pub disk: Result<DiskUse, String>,
    /// Logical cores.
    pub cores: usize,
    /// The 1- and 5-minute load average.
    pub load: Result<(f64, f64), String>,
    /// The share of CPU time that was idle, 0 to 100.
    pub idle_percent: Result<f64, String>,
    /// Memory and swap.
    pub memory: Result<Memory, String>,
    /// The soft limit of open files per process; `Ok(None)`: the platform has no such limit (Windows) or it is unlimited.
    pub open_files: Result<Option<u64>, String>,
    /// Whether an sccache server listens on its port.
    pub sccache_listening: bool,
    /// That port.
    pub sccache_port: String,
}

/// The source of a [`Reading`]: the real machine, or a fake in a test.
pub trait Machine {
    /// Reads every resource; `disk_path` is the folder whose disk is judged.
    fn read(&self, disk_path: &Path) -> Reading;
}

/// The real machine, read through throttle's reader and the platform's own calls.
pub struct RealMachine<'a> {
    /// The process environment (the `df` program and the sccache port are read from it).
    pub env: &'a HashMap<String, String>,
    /// Wait for the second CPU reading that gives the idle share (a quarter of a second): the status asks for it, a check does not.
    pub wait_for_cpu: bool,
}

impl Machine for RealMachine<'_> {
    fn read(&self, disk_path: &Path) -> Reading {
        let src = SysLoad::default();
        let disk = disk_use(disk_path, df_program(self.env));
        let load = src
            .load()
            .map(|l| (l[0], l[1]))
            .ok_or_else(|| "this platform reports no load average".to_string());
        if self.wait_for_cpu {
            // sysinfo's own minimum between two CPU readings is 200 ms; a shorter span reads as 0% use.
            std::thread::sleep(Duration::from_millis(250));
        }
        let idle = src
            .idle_percent()
            .ok_or_else(|| "no CPU idle share yet (a second reading is needed)".to_string());
        let memory = match (src.available_memory_mb(), src.memory_totals_mb()) {
            (
                Some(available_mb),
                Some(MemoryTotals {
                    total_mb,
                    swap_used_mb,
                    swap_total_mb,
                }),
            ) => Ok(Memory {
                available_mb,
                total_mb,
                swap_used_mb,
                swap_total_mb,
            }),
            _ => Err("the platform did not report memory".to_string()),
        };
        Reading {
            disk,
            cores: std::thread::available_parallelism().map_or(1, |n| n.get()),
            load,
            idle_percent: idle,
            memory,
            open_files: open_file_limit(),
            sccache_listening: crate::local_sccache::listening(self.env),
            sccache_port: crate::local_sccache::server_port(self.env),
        }
    }
}

/// The `df` program: `PADDOCK_DF` overrides it (a test's stand-in, as the CI kit's scripts have it).
pub fn df_program(env: &HashMap<String, String>) -> &str {
    env.get(PADDOCK_DF.name).filter(|v| !v.is_empty()).map_or("df", String::as_str)
}

/// The 1- and 5-minute load average (throttle's reader).
pub fn load_average() -> Result<(f64, f64), String> {
    SysLoad::default()
        .load()
        .map(|l| (l[0], l[1]))
        .ok_or_else(|| "this platform reports no load average".to_string())
}

/// The soft limit of open files for this process.
#[cfg(unix)]
#[allow(unsafe_code)] // one getrlimit call on a struct this function owns
pub fn open_file_limit() -> Result<Option<u64>, String> {
    let mut lim = libc::rlimit { rlim_cur: 0, rlim_max: 0 };
    // SAFETY: `lim` is a valid, writable rlimit and RLIMIT_NOFILE a valid resource.
    let rc = unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) };
    if rc != 0 {
        return Err(format!("getrlimit failed: {}", std::io::Error::last_os_error()));
    }
    Ok((lim.rlim_cur != libc::RLIM_INFINITY).then_some(u64::from(lim.rlim_cur)))
}

/// Windows has no per-process limit on open files that a run can hit before memory.
#[cfg(not(unix))]
pub fn open_file_limit() -> Result<Option<u64>, String> {
    Ok(None)
}

/// The disk holding `path`: how full it is and what is free. On Unix `df -Pk` (`df` is the program: `PADDOCK_DF` overrides it, as the
/// CI kit's scripts have it); on Windows one `GetDiskFreeSpaceExW`.
pub fn disk_use(path: &Path, df: &str) -> Result<DiskUse, String> {
    #[cfg(windows)]
    if df == "df" {
        let (free, total) = crate::ci_isolation::slotflow::windows_disk_space(&path.to_string_lossy())?;
        let used = total.saturating_sub(free);
        // Rounded up, as df does; a disk that reports no size reads as empty (the percentage is then not meaningful).
        let percent = (u128::from(used) * 100).div_ceil(u128::from(total).max(1)).min(100) as u8;
        return Ok(DiskUse {
            path: path.to_path_buf(),
            used_percent: percent,
            free_bytes: free,
        });
    }
    let text = df_text(path, df)?;
    Ok(DiskUse {
        path: path.to_path_buf(),
        used_percent: parse_used_percent(&text)?,
        free_bytes: parse_df(&text)?,
    })
}

fn df_text(path: &Path, df: &str) -> Result<String, String> {
    let mut cmd = command(df);
    cmd.arg("-Pk").arg(path);
    let out = run_bounded(cmd, Limits::new(Duration::from_secs(30)).max_output(1 << 16)).map_err(|e| format!("df did not run: {e}"))?;
    if !out.success() {
        return Err(format!("df failed: {}", out.stderr_text().trim()));
    }
    Ok(out.stdout_text())
}

/// Reads the available bytes out of `df -Pk` output (POSIX format: the figure before the capacity column).
pub fn parse_df(text: &str) -> Result<u64, String> {
    let line = text.lines().nth(1).ok_or("df printed no data line")?;
    let tokens: Vec<&str> = line.split_whitespace().collect();
    let cap = capacity_column(&tokens)
        .filter(|i| *i >= 1)
        .ok_or("df's line has no capacity column")?;
    let kib: u64 = tokens[cap - 1]
        .parse()
        .map_err(|_| format!("df's available figure `{}` is not a number", tokens[cap - 1]))?;
    Ok(kib * 1024)
}

/// The capacity column of `df -Pk` output: how many percent of the disk is used.
pub fn parse_used_percent(text: &str) -> Result<u8, String> {
    let line = text.lines().nth(1).ok_or("df printed no data line")?;
    let tokens: Vec<&str> = line.split_whitespace().collect();
    capacity_column(&tokens)
        .and_then(|i| tokens[i][..tokens[i].len() - 1].parse().ok())
        .ok_or_else(|| "df's line has no capacity column".to_string())
}

fn capacity_column(tokens: &[&str]) -> Option<usize> {
    tokens
        .iter()
        .position(|t| t.len() > 1 && t.ends_with('%') && t[..t.len() - 1].bytes().all(|b| b.is_ascii_digit()))
}

/// The free bytes on the disk holding `path`, asking `df` (`PADDOCK_DF` overrides the program).
pub fn free_bytes(path: &Path, df: &str) -> Result<u64, String> {
    disk_use(path, df).map(|d| d.free_bytes)
}

/// How full the disk holding `path` is, in percent.
pub fn used_percent(path: &Path, df: &str) -> Result<u8, String> {
    disk_use(path, df).map(|d| d.used_percent)
}
