//! The levels: a pure function from a [`Reading`] and the [`Config`] to findings. Nothing here reads the machine or removes a file.

use super::config::{Config, Limits};
use super::read::Reading;
use crate::local_sccache::Listening;

/// What a finding says about one resource, worst last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// Inside its limit.
    Ok,
    /// Could not be read; never a pass (ER-33).
    NotMeasured,
    /// Over a warning limit: the job goes on.
    Warn,
    /// Over the emergency limit: health prunes the oldest build output (disk only).
    Emergency,
}

impl Level {
    /// The word printed in a line.
    pub fn word(self) -> &'static str {
        match self {
            Level::Ok => "ok",
            Level::NotMeasured => "not measured",
            Level::Warn => "WARN",
            Level::Emergency => "EMERGENCY",
        }
    }
}

/// The resource a finding is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    /// Disk space.
    Disk,
    /// Load average.
    Load,
    /// CPU idle share.
    Cpu,
    /// Available memory.
    Memory,
    /// Swap in use.
    Swap,
    /// The open-file limit.
    OpenFiles,
    /// The sccache server.
    Sccache,
}

impl Item {
    /// Whether a job's or a heavy step's output may carry this resource: the open-file limit, the idle share and the sccache server are
    /// shown by the status only (a runner's limit would be said in every job).
    pub fn in_a_job_line(self) -> bool {
        matches!(self, Item::Disk | Item::Load | Item::Memory | Item::Swap)
    }

    /// The name printed in a line.
    pub fn name(self) -> &'static str {
        match self {
            Item::Disk => "disk",
            Item::Load => "load",
            Item::Cpu => "cpu",
            Item::Memory => "memory",
            Item::Swap => "swap",
            Item::OpenFiles => "open files",
            Item::Sccache => "sccache",
        }
    }
}

/// One resource's level, with the sentence that says what was read and what to do.
#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    /// The resource.
    pub item: Item,
    /// Its level.
    pub level: Level,
    /// The sentence.
    pub text: String,
}

fn f(item: Item, level: Level, text: String) -> Finding {
    Finding { item, level, text }
}

/// The machine limit of the load: the setting, else the one `./dev load` stops at for this core count.
///
/// # Errors
/// There is no setting, and how many cores there are is not known.
pub fn load_limit(c: &Config, cores: &Result<usize, String>) -> Result<f64, String> {
    match (c.load_warn, cores) {
        (Some(set), _) => Ok(set),
        (None, Ok(cores)) => Ok(super::config::machine_load_limit(*cores)),
        (None, Err(why)) => Err(format!("how many cores this machine has is not known: {why}")),
    }
}

/// Judges one reading. Every resource gets a finding, `Ok` ones too, so the status shows what was looked at. Without known limits a figure
/// is shown and not judged.
pub fn judge_by(r: &Reading, limits: &Limits) -> Vec<Finding> {
    let c = limits.as_ref().ok();
    // `by` gives the level and what to say about the limit.
    let judged = |item: Item, figure: String, by: &dyn Fn(&Config) -> (Level, String)| match c.map(by) {
        Some((level, limit)) => f(item, level, format!("{figure}{limit}")),
        None => f(
            item,
            Level::NotMeasured,
            format!("{figure} (its limit on this machine is not known)"),
        ),
    };
    let warn_if = |bad: bool| if bad { Level::Warn } else { Level::Ok };
    let unread = |item: Item, why: &String| f(item, Level::NotMeasured, format!("({why})"));
    let mut out = Vec::new();
    out.push(match &r.disk {
        Err(why) => unread(Item::Disk, why),
        Ok(d) => judged(
            Item::Disk,
            format!("{}% used, {} free on {}", d.used_percent, gib(d.free_bytes), d.path.display()),
            &|c| {
                let level = if d.used_percent >= c.disk_emergency_percent {
                    Level::Emergency
                } else {
                    warn_if(d.used_percent >= c.disk_warn_percent)
                };
                let limit = format!(
                    " (warns at {}%, prunes the oldest build output at {}%)",
                    c.disk_warn_percent, c.disk_emergency_percent
                );
                (level, limit)
            },
        ),
    });
    out.push(match &r.load {
        Err(why) => unread(Item::Load, why),
        Ok((l1, l5)) => {
            let on = r.cores.as_ref().map_or_else(|_| String::new(), |n| format!(" on {n} cores"));
            judged(
                Item::Load,
                format!("{l1:.1} (1 min), {l5:.1} (5 min){on}"),
                &|c| match load_limit(c, &r.cores) {
                    Ok(limit) => (warn_if(*l5 > limit), format!("; the limit is {limit:.1}")),
                    Err(why) => (Level::NotMeasured, format!("; its limit is not known, because {why}")),
                },
            )
        }
    });
    out.push(match &r.idle_percent {
        Err(why) => unread(Item::Cpu, why),
        Ok(idle) => f(Item::Cpu, Level::Ok, format!("{idle:.0}% idle")),
    });
    match &r.memory {
        Err(why) => out.extend([unread(Item::Memory, why), unread(Item::Swap, why)]),
        Ok(m) => {
            out.push(judged(
                Item::Memory,
                format!("{} MiB available of {} MiB", m.available_mb, m.total_mb),
                &|c| {
                    (
                        warn_if(m.available_mb < c.memory_low_mib),
                        format!(" (warns under {} MiB)", c.memory_low_mib),
                    )
                },
            ));
            let pct = (m.swap_used_mb * 100).checked_div(m.swap_total_mb);
            out.push(match pct {
                None => f(Item::Swap, Level::Ok, "no swap".to_string()),
                Some(pct) => judged(
                    Item::Swap,
                    format!("{} MiB of {} MiB in use, {pct}%", m.swap_used_mb, m.swap_total_mb),
                    &|c| {
                        (
                            warn_if(pct > u64::from(c.swap_used_percent)),
                            format!(" (warns over {}%)", c.swap_used_percent),
                        )
                    },
                ),
            });
        }
    }
    out.push(match &r.open_files {
        Err(why) => unread(Item::OpenFiles, why),
        Ok(None) => f(Item::OpenFiles, Level::Ok, "no limit".to_string()),
        Ok(Some(n)) => judged(Item::OpenFiles, format!("soft limit {n}"), &|c| {
            (warn_if(*n < c.open_files_min), format!(" (warns under {})", c.open_files_min))
        }),
    });
    let port = &r.sccache_port;
    // The wrapper starts the server on the first build: not listening at the start of a job is the normal state.
    out.push(match &r.sccache_listening {
        Listening::NotKnown(why) => unread(Item::Sccache, why),
        Listening::Yes => f(Item::Sccache, Level::Ok, format!("a server listens on port {port}")),
        Listening::No => f(
            Item::Sccache,
            Level::Ok,
            format!("no server listens on port {port} yet; the wrapper starts one on the first build (`./dev sccache env` sets it up)"),
        ),
    });
    out
}

/// [`judge_by`] with limits that are known.
pub fn judge(r: &Reading, c: &Config) -> Vec<Finding> {
    judge_by(r, &Ok(c.clone()))
}

/// The worst level of a set of findings.
pub fn worst(findings: &[Finding]) -> Level {
    findings.iter().map(|x| x.level).max().unwrap_or(Level::Ok)
}

/// Bytes as GiB with one decimal.
pub fn gib(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / f64::from(1u32 << 30))
}
