//! The cores as the page lists them.

use crate::pages::cores::{kinds, Core};
use crate::pages::words;
use dyno_core::history::CoreStat;
use dyno_core::metrics::{CoreKind, CpuSample};
use dyno_core::protocol::History;
use dyno_core::time::Timestamp;
use gpui::number::Region;

/// The line under the title.
pub(super) fn summary(cpu: &CpuSample, region: &Region) -> String {
    let load = format!("{} overall", words::percent(cpu.total.into(), region));
    let cores = words::count(cpu.per_core.len() as u64, "logical core", "logical cores", region);
    // Zero: the system doesn't tell it.
    match cpu.frequency_mhz {
        0 => format!("{load}, {cores}"),
        mhz => format!("{load}, {}, {cores}", words::frequency(mhz, region)),
    }
}

/// The past of one core.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Past {
    pub label: String,
    /// The times go up. `None`: this core was not read then.
    pub readings: Vec<(Timestamp, Option<CoreStat>)>,
}

/// The past of each core, in the order in which the page lists them.
pub(super) fn past(history: &History, known: &[CoreKind]) -> Vec<Past> {
    // A core that sleeps may be missing in some readings.
    let count = history.core_points.iter().map(|b| b.cores.len()).max().unwrap_or(0);
    let cores = kinds(known, count).into_iter().flat_map(|k| k.cores);
    let past = |core: Core| Past {
        label: core.label,
        readings: history.core_points.iter().map(|b| (b.at, b.cores.get(core.at).copied())).collect(),
    };
    cores.map(past).collect()
}

/// What is said of one reading of the past.
pub(super) fn says(stat: &CoreStat, region: &Region) -> String {
    let percent = |v: f32| words::percent(v.into(), region);
    format!(
        "{} (lowest {}, highest {})",
        percent(stat.avg),
        percent(stat.min),
        percent(stat.max)
    )
}

/// How tall the picture of so many cores is.
pub(super) fn height(cores: usize) -> f32 {
    (96.0 + 22.0 * cores as f32).max(240.0)
}

#[cfg(test)]
fn nothing() -> History {
    History {
        range: dyno_core::history::HistoryRange::Hour,
        from: Timestamp(0),
        to: Timestamp(3_600_000),
        resolution_ms: 60_000,
        points: Vec::new(),
        events: Vec::new(),
        top_consumers: Vec::new(),
        disk_trends: Vec::new(),
        boots: Vec::new(),
        crashes: dyno_core::metrics::Reading::Available(dyno_core::issues::Counted::all(Vec::new())),
        core_points: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CoreKind::{Efficiency as E, Performance as P};

    #[test]
    fn the_past_has_no_value_where_a_core_was_not_read() {
        let stat = |avg| CoreStat { min: 1.0, avg, max: 90.0 };
        let bucket = |at, cores: &[f32]| dyno_core::history::CoreBucket {
            at: Timestamp(at),
            cores: cores.iter().map(|a| stat(*a)).collect(),
        };
        let history = History {
            core_points: vec![bucket(1, &[10.0]), bucket(2, &[20.0, 30.0])],
            ..nothing()
        };
        let past = past(&history, &[E, P]);
        let labels: Vec<_> = past.iter().map(|p| p.label.as_str()).collect();
        assert_eq!(labels, ["P1", "E1"]);
        assert_eq!(past[0].readings, [(Timestamp(1), None), (Timestamp(2), Some(stat(30.0)))]);
        let british = Region::new("en-GB").unwrap();
        assert_eq!(
            says(&stat(42.0), &british).replace('\u{a0}', " "),
            "42 % (lowest 1 %, highest 90 %)"
        );
    }

    #[test]
    fn a_speed_that_is_not_known_is_not_said() {
        let british = Region::new("en-GB").unwrap();
        let mut cpu = dyno_platform::fake::quiet_sample(Timestamp(1)).cpu;
        let said = |cpu: &CpuSample| summary(cpu, &british).replace('\u{a0}', " ");
        assert_eq!(said(&cpu), "5 % overall, 2.40 GHz, 4 logical cores");
        (cpu.frequency_mhz, cpu.per_core) = (0, vec![1.0]);
        assert_eq!(said(&cpu), "5 % overall, 1 logical core");
    }
}
