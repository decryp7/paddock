//! The thresholds of `./dev health`: defaults in code, set per machine, never from a repository file (decision 805).
//!
//! Where a value comes from, first found wins:
//! 1. `git config paddock.health.<key>` (the machine's git configuration: repo-local, global or system);
//! 2. the machine's config file, `$XDG_CONFIG_HOME/paddock/health.toml`, else `~/.config/paddock/health.toml` (the folder
//!    `sccache-s3.env` lives in), a TOML table whose keys are the same names;
//! 3. the default below.
//!
//! The keys: `disk-warn-percent` (70), `disk-emergency-percent` (85), `disk-prune-to-percent` (80: the emergency prune stops below it),
//! `stale-days` (7: files of a kept folder untouched this long are swept at the emergency level), `load-warn` (the machine limit of `./dev load`, scaled to the
//! core count), `memory-low-mib` (2048), `swap-used-percent` (50), `open-files-min` (4096). A value that is not a number, or a warn
//! level not under the emergency level, is ignored with a note and the default is used: a wrong setting never stops a job (decision 805).

use std::path::PathBuf;

/// The disk level at which health warns and names the biggest kept folders (ER-24: disks stay under 70% full).
pub const DEFAULT_DISK_WARN_PERCENT: u8 = 70;
/// The disk level at which health prunes the oldest build output.
pub const DEFAULT_DISK_EMERGENCY_PERCENT: u8 = 85;
/// The emergency prune stops once the disk is below this (kubelet's 85 to 80), percent.
pub const DEFAULT_DISK_PRUNE_TO_PERCENT: u8 = 80;
/// A file of a kept build folder untouched for this many days is stale: the emergency prune sweeps it (cargo-sweep style).
pub const DEFAULT_STALE_DAYS: u64 = 7;
/// Memory a new step could use, below which health warns, MiB.
pub const DEFAULT_MEMORY_LOW_MIB: u64 = 2048;
/// Swap in use, as a share of all swap, above which health warns.
pub const DEFAULT_SWAP_USED_PERCENT: u8 = 50;
/// The open-file limit below which health warns.
pub const DEFAULT_OPEN_FILES_MIN: u64 = 4096;

/// The core count the machine load limits were chosen on (a 14-core Mac, memory `agent-concurrency`).
pub const REFERENCE_CORES: f64 = 14.0;
/// The 5-minute load at which `./dev load` stops starting agents, on the reference machine: health's default `load-warn` too.
pub const HOLD_ABOVE_REF: f64 = 20.0;

/// The machine's load limit for `cores` cores: [`HOLD_ABOVE_REF`] scaled to the core count (one definition for `./dev load` and health).
pub fn machine_load_limit(cores: usize) -> f64 {
    HOLD_ABOVE_REF * cores.max(1) as f64 / REFERENCE_CORES
}

/// The names of the settings, as git config keys (after `paddock.health.`) and as keys of the file.
pub const KEYS: [&str; 8] = [
    "disk-warn-percent",
    "disk-emergency-percent",
    "disk-prune-to-percent",
    "stale-days",
    "load-warn",
    "memory-low-mib",
    "swap-used-percent",
    "open-files-min",
];

/// The thresholds.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// Warn at or above this disk use, percent.
    pub disk_warn_percent: u8,
    /// Prune the oldest build output at or above this disk use, percent.
    pub disk_emergency_percent: u8,
    /// The emergency prune stops once the disk is below this, percent.
    pub disk_prune_to_percent: u8,
    /// A file of a kept build folder untouched for this many days is swept at the emergency level.
    pub stale_days: u64,
    /// Warn above this 5-minute load; `None`: the machine limit of `./dev load` for this core count.
    pub load_warn: Option<f64>,
    /// Warn below this much available memory, MiB.
    pub memory_low_mib: u64,
    /// Warn above this share of the swap in use, percent.
    pub swap_used_percent: u8,
    /// Warn below this soft open-file limit.
    pub open_files_min: u64,
}

impl Default for Config {
    fn default() -> Config {
        Config {
            disk_warn_percent: DEFAULT_DISK_WARN_PERCENT,
            disk_emergency_percent: DEFAULT_DISK_EMERGENCY_PERCENT,
            disk_prune_to_percent: DEFAULT_DISK_PRUNE_TO_PERCENT,
            stale_days: DEFAULT_STALE_DAYS,
            load_warn: None,
            memory_low_mib: DEFAULT_MEMORY_LOW_MIB,
            swap_used_percent: DEFAULT_SWAP_USED_PERCENT,
            open_files_min: DEFAULT_OPEN_FILES_MIN,
        }
    }
}

/// The thresholds and what was wrong with the settings that gave them.
#[derive(Debug, Clone, PartialEq)]
pub struct Resolved {
    /// The thresholds to use.
    pub config: Config,
    /// One line per setting that was ignored, with the cause and the default used instead.
    pub notes: Vec<String>,
}

/// The machine's config file: `$XDG_CONFIG_HOME/paddock/health.toml`, else `<home>/.config/paddock/health.toml`.
pub fn file_path(env: &dyn Fn(&str) -> Option<String>) -> Option<PathBuf> {
    let non_empty = |k: &str| env(k).filter(|v| !v.is_empty());
    let base = match (non_empty("XDG_CONFIG_HOME"), non_empty("HOME").or_else(|| non_empty("USERPROFILE"))) {
        (Some(x), _) => PathBuf::from(x),
        (None, Some(h)) => PathBuf::from(h).join(".config"),
        _ => return None,
    };
    Some(base.join("paddock").join("health.toml"))
}

/// Resolves the thresholds. `git` answers `git config --get paddock.health.<key>`; `file` is the text of the machine's config file.
pub fn resolve(git: &dyn Fn(&str) -> Option<String>, file: Option<&str>) -> Resolved {
    let mut notes = Vec::new();
    let table = match file.map(str::parse::<toml::Table>) {
        Some(Ok(t)) => Some(t),
        Some(Err(e)) => {
            notes.push(format!(
                "the machine's health.toml is not valid TOML ({}); its settings are ignored",
                e.message()
            ));
            None
        }
        None => None,
    };
    let pick = |key: &str, notes: &mut Vec<String>| -> Option<(String, &'static str)> {
        if let Some(v) = git(&format!("paddock.health.{key}"))
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
        {
            return Some((v, "git config"));
        }
        let v = table.as_ref()?.get(key)?;
        let text = match v {
            toml::Value::Integer(i) => i.to_string(),
            toml::Value::Float(f) => f.to_string(),
            toml::Value::String(s) => s.trim().to_string(),
            other => {
                notes.push(format!(
                    "health.toml: {key} must be a number, not {}; the default is used",
                    other.type_str()
                ));
                return None;
            }
        };
        Some((text, "health.toml"))
    };
    let mut c = Config::default();
    let number = |key: &str, notes: &mut Vec<String>| -> Option<f64> {
        let (text, from) = pick(key, notes)?;
        match text.parse::<f64>() {
            Ok(n) if n.is_finite() && n >= 0.0 => Some(n),
            _ => {
                notes.push(format!(
                    "{from}: {key} = {text:?} is not a number of zero or more; the default is used"
                ));
                None
            }
        }
    };
    let warn = number("disk-warn-percent", &mut notes);
    let emergency = number("disk-emergency-percent", &mut notes);
    let prune_to = number("disk-prune-to-percent", &mut notes);
    if let Some(n) = number("stale-days", &mut notes) {
        c.stale_days = n as u64;
    }
    c.load_warn = number("load-warn", &mut notes);
    if let Some(n) = number("memory-low-mib", &mut notes) {
        c.memory_low_mib = n as u64;
    }
    if let Some(n) = number("swap-used-percent", &mut notes) {
        c.swap_used_percent = n.min(100.0) as u8;
    }
    if let Some(n) = number("open-files-min", &mut notes) {
        c.open_files_min = n as u64;
    }
    let w = warn.map_or(c.disk_warn_percent, |n| n.min(100.0) as u8);
    let e = emergency.map_or(c.disk_emergency_percent, |n| n.min(100.0) as u8);
    let p = prune_to.map_or(c.disk_prune_to_percent, |n| n.min(100.0) as u8);
    // The warn level is under the emergency level, and the prune stops between them or at the warn level.
    if w >= 1 && w < e && e <= 100 && p >= w && p < e {
        c.disk_warn_percent = w;
        c.disk_emergency_percent = e;
        c.disk_prune_to_percent = p;
    } else {
        notes.push(format!(
            "disk-warn-percent {w}, disk-prune-to-percent {p} and disk-emergency-percent {e} must satisfy 1 <= warn <= prune-to < emergency <= 100; the defaults {}, {} and {} are used",
            DEFAULT_DISK_WARN_PERCENT, DEFAULT_DISK_PRUNE_TO_PERCENT, DEFAULT_DISK_EMERGENCY_PERCENT
        ));
    }
    Resolved { config: c, notes }
}

/// The git config values of the machine, through `git config --get-regexp` once.
pub fn git_lookup(cwd: &std::path::Path) -> impl Fn(&str) -> Option<String> {
    use std::collections::HashMap;
    let mut cmd = crate::git_env::git();
    cmd.arg("-C").arg(cwd).args(["config", "--get-regexp", r"^paddock\.health\."]);
    let found: HashMap<String, String> = paddock_proc::run_bounded(
        cmd,
        paddock_proc::Limits::new(std::time::Duration::from_secs(10)).max_output(1 << 14),
    )
    .ok()
    .filter(|o| o.success())
    .map(|o| {
        o.stdout_text()
            .lines()
            .filter_map(|l| l.split_once(' '))
            .map(|(k, v)| (k.to_ascii_lowercase(), v.to_string()))
            .collect()
    })
    .unwrap_or_default();
    move |k: &str| found.get(&k.to_ascii_lowercase()).cloned()
}
