//! The thresholds of `./dev health`: defaults in code, set per machine, never from a repository file (decision 805).
//!
//! Where a value comes from, first found wins:
//! 1. `git config paddock.health.<key>` (the machine's git configuration: repo-local, global or system);
//! 2. the machine's config file, `$XDG_CONFIG_HOME/paddock/health.toml`, else `~/.config/paddock/health.toml` (the folder
//!    `sccache-s3.env` lives in), a TOML table whose keys are the same names;
//! 3. the default below.
//!
//! The keys: `disk-warn-percent` (70), `disk-emergency-percent` (85), `disk-prune-to-percent` (80: the emergency prune stops below it),
//! `load-warn` (the machine limit of `./dev load`, scaled to the
//! core count), `memory-low-mib` (2048), `swap-used-percent` (50), `open-files-min` (4096). A wrong setting (a name that is none of these, a value
//! that is not a number, a warn level not under the emergency level) or one that could not be read makes the limits not known ([`Limits`]):
//! then nothing is judged by a default and nothing is pruned, and the reason is said. It never stops a job (decision 805).

use crate::git_ask;
use std::collections::HashMap;
use std::path::PathBuf;

/// The disk level at which health warns and names the biggest kept folders (ER-24: a disk over 70% full is a warning, no goal).
pub const DEFAULT_DISK_WARN_PERCENT: u8 = 70;
/// The disk level at which health prunes the oldest build output.
pub const DEFAULT_DISK_EMERGENCY_PERCENT: u8 = 85;
/// The emergency prune stops once the disk is below this (kubelet's 85 to 80), percent.
pub const DEFAULT_DISK_PRUNE_TO_PERCENT: u8 = 80;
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
pub const KEYS: [&str; 7] = [
    "disk-warn-percent",
    "disk-emergency-percent",
    "disk-prune-to-percent",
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
            load_warn: None,
            memory_low_mib: DEFAULT_MEMORY_LOW_MIB,
            swap_used_percent: DEFAULT_SWAP_USED_PERCENT,
            open_files_min: DEFAULT_OPEN_FILES_MIN,
        }
    }
}

/// The thresholds of this machine, or why they are not known.
pub type Limits = Result<Config, String>;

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

const SECTION: &str = "paddock.health.";

/// Resolves the thresholds. `git` holds git's settings by their whole key ([`from_git`]); `file` is the text of the machine's config file.
///
/// # Errors
/// Every setting that is wrong, and what to do: nobody knows then which limits the person wanted.
pub fn resolve(git: &HashMap<String, String>, file: Option<&str>) -> Limits {
    let table = file.unwrap_or_default().parse::<toml::Table>().map_err(|e| {
        format!(
            "the machine's health.toml is not valid TOML ({}). Next: correct the file",
            e.message().trim()
        )
    })?;
    let mut wrong = Vec::new();
    let names = git.keys().map(|k| (k.strip_prefix(SECTION).unwrap_or(k), "git config"));
    for (name, from) in names.chain(table.keys().map(|k| (k.as_str(), "health.toml"))) {
        if !KEYS.contains(&name) {
            wrong.push(format!("{from}: {name} is no setting; there are {}", KEYS.join(", ")));
        }
    }
    let mut number = |key: &str| -> Option<f64> {
        let (text, from) = match (git.get(&format!("{SECTION}{key}")).map(|v| v.trim()), table.get(key)) {
            (Some(v), _) => (v.to_string(), "git config"),
            (_, Some(toml::Value::String(s))) => (s.trim().to_string(), "health.toml"),
            (_, Some(toml::Value::Integer(n))) => (n.to_string(), "health.toml"),
            (_, Some(toml::Value::Float(n))) => (n.to_string(), "health.toml"),
            (_, Some(other)) => (format!("a {}", other.type_str()), "health.toml"),
            _ => return None,
        };
        let n = text.parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.0);
        if n.is_none() {
            wrong.push(format!("{from}: {key} = {text:?} is not a number of zero or more"));
        }
        n
    };
    let percent = |n: Option<f64>, default: u8| n.map_or(default, |n| n.min(100.0) as u8);
    let c = Config {
        disk_warn_percent: percent(number("disk-warn-percent"), DEFAULT_DISK_WARN_PERCENT),
        disk_emergency_percent: percent(number("disk-emergency-percent"), DEFAULT_DISK_EMERGENCY_PERCENT),
        disk_prune_to_percent: percent(number("disk-prune-to-percent"), DEFAULT_DISK_PRUNE_TO_PERCENT),
        load_warn: number("load-warn"),
        memory_low_mib: number("memory-low-mib").map_or(DEFAULT_MEMORY_LOW_MIB, |n| n as u64),
        swap_used_percent: percent(number("swap-used-percent"), DEFAULT_SWAP_USED_PERCENT),
        open_files_min: number("open-files-min").map_or(DEFAULT_OPEN_FILES_MIN, |n| n as u64),
    };
    // The warn level is under the emergency level, and the prune stops between them or at the warn level.
    let (w, e, p) = (c.disk_warn_percent, c.disk_emergency_percent, c.disk_prune_to_percent);
    if !(w >= 1 && w < e && p >= w && p < e) {
        wrong.push(format!(
            "disk-warn-percent {w}, disk-prune-to-percent {p} and disk-emergency-percent {e} must satisfy 1 <= warn <= prune-to < emergency <= 100"
        ));
    }
    if wrong.is_empty() {
        return Ok(c);
    }
    Err(format!(
        "{}. Next: correct it in the machine's health.toml or with `git config`",
        wrong.join("; ")
    ))
}

/// The settings of the machine in git's configuration, by their whole key.
pub fn from_git(cwd: &std::path::Path) -> Result<HashMap<String, String>, String> {
    crate::git::Git::new(cwd)
        .asked(git_values)
        .map_err(|why| format!("{why}. Next: `git config --get-regexp '^paddock.health'` shows what git says"))
}

/// What git answers when it is asked for them.
pub fn git_values(run: &mut git_ask::Run<'_>) -> Result<HashMap<String, String>, String> {
    let text = git_ask::settings_like(run, &[], r"^paddock\.health\.")?;
    // Git prints a setting without a value as its key alone.
    let pairs = text.lines().map(|l| l.split_once(' ').unwrap_or((l, "")));
    Ok(pairs.map(|(k, v)| (k.to_ascii_lowercase(), v.to_string())).collect())
}
