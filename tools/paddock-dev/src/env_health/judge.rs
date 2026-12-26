//! The levels: a pure function from a [`Reading`] and the [`Config`] to findings. Nothing here reads the machine or removes a file.

use super::config::{Config, Limits};
use super::read::Reading;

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
pub fn load_limit(c: &Config, cores: usize) -> f64 {
    c.load_warn.unwrap_or_else(|| super::config::machine_load_limit(cores))
}

/// [`judge`] with limits that may not be known: then every resource that has a limit is not measured, whatever was read.
pub fn judge_by(r: &Reading, limits: &Limits) -> Vec<Finding> {
    let Ok(c) = limits else {
        let mut all = judge(r, &Config::default());
        for x in all.iter_mut().filter(|x| !matches!(x.item, Item::Cpu | Item::Sccache)) {
            (x.level, x.text) = (Level::NotMeasured, "(its limit on this machine is not known)".to_string());
        }
        return all;
    };
    judge(r, c)
}

/// Judges one reading. Every resource gets a finding, `Ok` ones too, so the status shows what was looked at.
pub fn judge(r: &Reading, c: &Config) -> Vec<Finding> {
    let mut out = Vec::new();
    out.push(match &r.disk {
        Err(why) => f(Item::Disk, Level::NotMeasured, format!("({why})")),
        Ok(d) => {
            let level = if d.used_percent >= c.disk_emergency_percent {
                Level::Emergency
            } else if d.used_percent >= c.disk_warn_percent {
                Level::Warn
            } else {
                Level::Ok
            };
            f(
                Item::Disk,
                level,
                format!(
                    "{}% used, {} free on {} (warns at {}%, prunes the oldest build output at {}%)",
                    d.used_percent,
                    gib(d.free_bytes),
                    d.path.display(),
                    c.disk_warn_percent,
                    c.disk_emergency_percent
                ),
            )
        }
    });
    out.push(match &r.load {
        Err(why) => f(Item::Load, Level::NotMeasured, format!("({why})")),
        Ok((l1, l5)) => {
            let limit = load_limit(c, r.cores);
            let level = if *l5 > limit { Level::Warn } else { Level::Ok };
            f(
                Item::Load,
                level,
                format!("{l1:.1} (1 min), {l5:.1} (5 min) on {} cores; the limit is {limit:.1}", r.cores),
            )
        }
    });
    out.push(match &r.idle_percent {
        Err(why) => f(Item::Cpu, Level::NotMeasured, format!("({why})")),
        Ok(idle) => f(Item::Cpu, Level::Ok, format!("{idle:.0}% idle")),
    });
    match &r.memory {
        Err(why) => {
            out.push(f(Item::Memory, Level::NotMeasured, format!("({why})")));
            out.push(f(Item::Swap, Level::NotMeasured, format!("({why})")));
        }
        Ok(m) => {
            let low = m.available_mb < c.memory_low_mib;
            out.push(f(
                Item::Memory,
                if low { Level::Warn } else { Level::Ok },
                format!(
                    "{} MiB available of {} MiB (warns under {} MiB)",
                    m.available_mb, m.total_mb, c.memory_low_mib
                ),
            ));
            let pct = (m.swap_used_mb * 100).checked_div(m.swap_total_mb).unwrap_or(0);
            let swapping = m.swap_total_mb > 0 && pct > u64::from(c.swap_used_percent);
            out.push(f(
                Item::Swap,
                if swapping { Level::Warn } else { Level::Ok },
                if m.swap_total_mb == 0 {
                    "no swap".to_string()
                } else {
                    format!(
                        "{} MiB of {} MiB in use, {pct}% (warns over {}%)",
                        m.swap_used_mb, m.swap_total_mb, c.swap_used_percent
                    )
                },
            ));
        }
    }
    out.push(match &r.open_files {
        Err(why) => f(Item::OpenFiles, Level::NotMeasured, format!("({why})")),
        Ok(None) => f(Item::OpenFiles, Level::Ok, "no limit".to_string()),
        Ok(Some(n)) => f(
            Item::OpenFiles,
            if *n < c.open_files_min { Level::Warn } else { Level::Ok },
            format!("soft limit {n} (warns under {})", c.open_files_min),
        ),
    });
    out.push(if r.sccache_listening {
        f(Item::Sccache, Level::Ok, format!("a server listens on port {}", r.sccache_port))
    } else {
        f(
            Item::Sccache,
            // The wrapper starts the server on the first build: not listening at the start of a job is the normal state.
            Level::Ok,
            format!(
                "no server listens on port {} yet; the wrapper starts one on the first build (`./dev sccache env` sets it up)",
                r.sccache_port
            ),
        )
    });
    out
}

/// The worst level of a set of findings.
pub fn worst(findings: &[Finding]) -> Level {
    findings.iter().map(|x| x.level).max().unwrap_or(Level::Ok)
}

/// Bytes as GiB with one decimal.
pub fn gib(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / f64::from(1u32 << 30))
}
