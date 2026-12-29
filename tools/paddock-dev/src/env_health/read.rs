//! The one reader of the machine's resources (ER-22): disk, load and CPU, memory and swap, the open-file limit, the sccache server.
//!
//! `./dev health`, `./dev load`, the disk self-clean and `./dev disk` all read the machine through these functions, never through a
//! `df`, `sysctl` or `/proc` call of their own. Load, idle share and memory come from `run`'s own reader
//! ([`paddock_run::machine::SysLoad`]). A figure the platform cannot give is an `Err` with the cause, never a guess (ER-33).

use paddock_ci_config::settings::PADDOCK_DF;
use paddock_proc::{Limits, command, run_bounded};
use paddock_run::machine::{LoadSource, MemoryTotals, SysLoad};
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
    pub cores: Result<usize, String>,
    /// The 1- and 5-minute load average.
    pub load: Result<(f64, f64), String>,
    /// The share of CPU time that was idle, 0 to 100.
    pub idle_percent: Result<f64, String>,
    /// Memory and swap.
    pub memory: Result<Memory, String>,
    /// The soft limit of open files per process; `Ok(None)`: the platform has no such limit (Windows) or it is unlimited.
    pub open_files: Result<Option<u64>, String>,
    /// Whether an sccache server listens on its port.
    pub sccache_listening: crate::local_sccache::Listening,
    /// That port.
    pub sccache_port: String,
}

/// The source of a [`Reading`]: the real machine, or a fake in a test.
pub trait Machine {
    /// Reads every resource; `disk_path` is the folder whose disk is judged.
    fn read(&self, disk_path: &Path) -> Reading;
}

/// The real machine, read through `run`'s reader and the platform's own calls.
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
            cores: std::thread::available_parallelism().map(|n| n.get()).map_err(|e| e.to_string()),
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

/// The 1- and 5-minute load average (`run`'s reader).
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
    Ok((lim.rlim_cur != libc::RLIM_INFINITY).then_some(lim.rlim_cur))
}

/// Windows has no per-process limit on open files that a run can hit before memory.
#[cfg(not(unix))]
pub fn open_file_limit() -> Result<Option<u64>, String> {
    Ok(None)
}

/// How full a disk is, in percent rounded up as df does, from its free and total bytes. A total of 0 is an error: a disk that reports no
/// size says nothing about how full it is, and "empty" would let a prune read a full disk as fine (ER-33).
pub fn percent_used(free: u64, total: u64) -> Result<u8, String> {
    if total == 0 {
        return Err("the disk reported a size of 0".into());
    }
    let used = total.saturating_sub(free);
    Ok((u128::from(used) * 100).div_ceil(u128::from(total)).min(100) as u8)
}

/// The disk holding `path`: how full it is and what is free. On Unix `df -Pk` (`df` is the program: `PADDOCK_DF` overrides it, as the
/// CI kit's scripts have it); on Windows one `GetDiskFreeSpaceExW`.
pub fn disk_use(path: &Path, df: &str) -> Result<DiskUse, String> {
    #[cfg(windows)]
    if df == "df" {
        let (free, total) =
            paddock_run::machine::disk_bytes(path).map_err(|e| format!("the disk of {} did not say: {e}", path.display()))?;
        let percent = percent_used(free, total)?;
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

/// How long `df` may take: a hung network volume must not hang a verdict (`./dev load`'s 10 s).
pub const DF_SECONDS: u64 = 10;

fn df_text(path: &Path, df: &str) -> Result<String, String> {
    run_text(df, &["-Pk", &path.to_string_lossy()], Duration::from_secs(DF_SECONDS))
}

/// The standard output of `program`, ended and reported as an error when it takes longer than `limit`.
pub fn run_text(program: &str, args: &[&str], limit: Duration) -> Result<String, String> {
    let mut cmd = command(program);
    cmd.args(args);
    // clock: matter — a number for a reader; one that is late is not known, and nothing is deleted then
    let out = run_bounded(cmd, Limits::new(limit).max_output(1 << 16)).map_err(|e| format!("{program} did not run: {e}"))?;
    if out.outcome == paddock_proc::Outcome::TimedOut {
        return Err(format!("{program} timed out after {} s and was ended", limit.as_secs()));
    }
    if !out.success() {
        return Err(format!("{program} failed: {}", out.stderr().shown().trim()));
    }
    Ok(out.stdout().text()?)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_used_percent_reads_the_capacity_column() {
        let df =
            "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/disk7s1 3906000000 1900000000 2000000000 49% /Volumes/v\n";
        assert_eq!(parse_used_percent(df), Ok(49));
        assert!(parse_used_percent("Filesystem\n").is_err());
        assert!(parse_used_percent("h\n/dev/x 1 2 3 mounted\n").is_err());
    }

    #[test]
    fn df_output_in_posix_format_is_read_even_when_the_names_have_spaces() {
        let text =
            "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/disk9s1 3906000000 3200000000 538000000 86% /srv/disk-b\n";
        assert_eq!(parse_df(text).unwrap(), 538_000_000 * 1024);
        let spaced = "Filesystem 1024-blocks Used Available Capacity Mounted on\nmy disk 100 50 25 50% /Volumes/gog games\n";
        assert_eq!(parse_df(spaced).unwrap(), 25 * 1024);
        assert!(parse_df("Filesystem\n").is_err());
        assert!(parse_df("h\nno capacity here\n").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_tool_that_hangs_is_cut_off_with_a_reason() {
        // `sleep 30` stands for a df on a dead network volume; the call must end with an error that names the tool and its limit.
        let e = run_text("sleep", &["30"], Duration::from_secs(1)).unwrap_err();
        assert_eq!(e, "sleep timed out after 1 s and was ended");
    }

    #[test]
    fn a_folder_that_does_not_exist_is_not_measured_and_never_on_another_disk() {
        // The reader never swaps in another path: an unmounted disk's folder would read as the system disk.
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("no-such-disk").join("wt").join("target");
        let e = disk_use(&missing, "df").unwrap_err();
        let says = if cfg!(windows) { "did not say" } else { "failed" };
        assert!(e.contains(says), "{e}");
        assert!(
            disk_use(&tmp.path().join("target"), "df").is_err(),
            "not even its direct parent is tried here"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_link_and_an_unreadable_parent_are_not_measured() {
        let tmp = tempfile::tempdir().unwrap();
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(tmp.path().join("gone"), &link).unwrap();
        assert!(disk_use(&link, "df").is_err());
        let locked = tmp.path().join("locked");
        std::fs::create_dir(&locked).unwrap();
        let shut = paddock_testkit::shut_folder(&locked, 0o000);
        let r = disk_use(&locked.join("sub"), "df");
        drop(shut);
        // (a process that may read anything, such as root, still sees no such folder: `sub` was never made)
        assert!(r.is_err(), "{r:?}");
    }
}
