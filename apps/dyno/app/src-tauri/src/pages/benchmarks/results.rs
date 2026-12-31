//! What a run found, in words and in parts of a bar.

use crate::pages::parts::Tone;
use dyno_core::bench::cpu::TracePoint;
use dyno_core::bench::memory::sweep_bytes;
use dyno_core::bench::wire::{Liveness, PhaseProgress};
use dyno_core::bench::{BenchKind, BenchMetric, BenchProgress, BenchRun, BenchStatus, KindResult, MetricDelta, Verdict};
use gpui::number::{Region, Thousand};

/// A computer that was busier than this at the start measures low.
const BUSY: f32 = 20.0;

/// "1,234", "56.7", "3.14", "5".
pub(super) fn number(value: f64, region: &Region) -> String {
    let digits = match value.abs() {
        v if v >= 100.0 || v.fract() == 0.0 => 0,
        v if v >= 10.0 => 1,
        _ => 2,
    };
    region.number(value, digits)
}

/// "56.7 GB/s", "1 episode".
pub(super) fn with_unit(value: f64, unit: &str, region: &Region) -> String {
    let unit = if unit == "episodes" && value == 1.0 { "episode" } else { unit };
    format!("{}\u{a0}{unit}", number(value, region))
}

/// Minutes and seconds: "4:07".
pub(super) fn clock(seconds: u64) -> String {
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

/// The place of the newest run that measured something, so that an empty one doesn't hide it.
pub(super) fn featured(runs: &[BenchRun]) -> Option<usize> {
    let measured = runs.iter().position(|r| r.metrics().next().is_some());
    measured.or_else(|| (!runs.is_empty()).then_some(0))
}

/// The best value of a number in these runs.
pub(super) fn best(runs: &[BenchRun], kind: BenchKind, metric: &BenchMetric) -> Option<f64> {
    let same = runs
        .iter()
        .flat_map(BenchRun::metrics)
        .filter(|(k, m)| *k == kind && m.id == metric.id);
    let values = same.map(|(_, m)| m.value).filter(|v| v.is_finite());
    values.reduce(if metric.higher_is_better { f64::max } else { f64::min })
}

/// Where the repetitions of a number lie on a bar from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Spread {
    pub low: f32,
    pub high: f32,
    pub middle: f32,
}

/// None for one measurement. The bar ends at the highest repetition or at the best earlier run.
pub(super) fn spread(m: &BenchMetric, best: Option<f64>) -> Option<Spread> {
    if m.samples.len() < 2 || !m.min.is_finite() || !m.max.is_finite() || m.max <= 0.0 {
        return None;
    }
    let whole = m.max.max(best.unwrap_or(0.0));
    let part = |v: f64| (v / whole).clamp(0.0, 1.0) as f32;
    Some(Spread {
        low: part(m.min),
        high: part(m.max),
        middle: part(m.value),
    })
}

/// "2,380 to 2,440", or that there is only one. A sustained run is one long measurement and needs no word for it.
pub(super) fn range(m: &BenchMetric, region: &Region) -> Option<String> {
    if m.samples.len() < 2 {
        let long = ["cpu-sustained", "disk-sustained"].iter().any(|s| m.id.starts_with(s));
        return (!long).then(|| "one measurement".into());
    }
    let known = m.min.is_finite() && m.max.is_finite();
    known.then(|| format!("{} to {}", number(m.min, region), number(m.max, region)))
}

/// Whether what was read may have come from the memory and not from the drive.
pub(super) fn may_be_cached(result: &KindResult, m: &BenchMetric) -> bool {
    let label = m.label.to_lowercase();
    let word = |w: &str| label.split(|c: char| !c.is_alphanumeric()).any(|x| x == w);
    let reads = m.id.split('-').skip(1).any(|part| part == "read") || word("read");
    (reads && result.details.iter().any(|d| d.starts_with("Direct I/O: no"))) || label.contains("may be cached")
}

/// The numbers that stand in a list. The latency at each size stands in a chart.
pub(super) fn listed(metrics: &[BenchMetric]) -> impl Iterator<Item = &BenchMetric> {
    metrics.iter().filter(|m| sweep_bytes(&m.id).is_none())
}

/// The latency at each size of memory, the smallest first.
pub(super) fn sweep(metrics: &[BenchMetric]) -> Vec<(u64, f64)> {
    let point = |m: &BenchMetric| Some((sweep_bytes(&m.id)?, m.value)).filter(|(_, ns)| ns.is_finite() && *ns > 0.0);
    let mut points: Vec<_> = metrics.iter().filter_map(point).collect();
    points.sort_by_key(|(bytes, _)| *bytes);
    points
}

/// "Latency rises from 1.1 ns at 16 KB to 98 ns at 512 MB (log scale)".
pub(super) fn sweep_says(points: &[(u64, f64)], region: &Region) -> Option<String> {
    let at = |(bytes, ns): &(u64, f64)| format!("{} at {}", with_unit(*ns, "ns", region), region.size(*bytes, Thousand::Memory));
    let (first, last) = (points.first()?, points.last()?);
    (points.len() > 1).then(|| format!("Latency rises from {} to {} (log scale)", at(first), at(last)))
}

/// "95 seconds measured, last 812 GFLOPS, highest 1,004 GFLOPS · 3,300 MHz · 84 °C".
pub(super) fn trace_says(trace: &[TracePoint], region: &Region) -> Option<String> {
    let last = trace.last()?;
    let high = trace.iter().map(|p| p.throughput).fold(0.0, f64::max);
    let seconds = if trace.len() == 1 { "second" } else { "seconds" };
    let flops = |v| with_unit(v, "GFLOPS", region);
    let mut says = format!(
        "{} {seconds} measured, last {}, highest {}",
        trace.len(),
        flops(last.throughput),
        flops(high)
    );
    if let Some(mhz) = last.freq_mhz.filter(|f| *f > 0) {
        says += &format!(" · {}\u{a0}MHz", region.number(mhz.into(), 0));
    }
    if let Some(c) = last.temp_c {
        says += &format!(" · {}\u{a0}°C", region.number(c.into(), 0));
    }
    Some(says)
}

/// How long a result took. A sustained run has one point for each second.
pub(super) fn took(r: &KindResult) -> String {
    clock(if r.trace.is_empty() {
        (r.millis + 500) / 1000
    } else {
        r.trace.len() as u64
    })
}

/// "Disk · Macintosh HD".
pub(super) fn title(r: &KindResult) -> String {
    match &r.device {
        Some(device) => format!("{} · {device}", r.kind.title()),
        None => r.kind.title().into(),
    }
}

/// How a kind without numbers ended.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Ended {
    pub how: &'static str,
    pub tone: Tone,
    pub why: String,
    /// Whether it can simply run again.
    pub again: bool,
}

/// None when it measured. The engine says why; what a saved run says is about that day, and nothing is claimed of today.
pub(super) fn ended(status: &BenchStatus, day: &str) -> Option<Ended> {
    let (how, tone, why, again) = match status {
        BenchStatus::Done { .. } => return None,
        BenchStatus::Unavailable { reason } => {
            let why = format!("This run of {day} could not measure. {reason}");
            ("Not measured", Tone::Info, why, false)
        }
        BenchStatus::Stopped { reason } => match reason.strip_prefix("Stopped for safety") {
            Some(why) => {
                let mut rest = why.trim_start_matches(':').trim().chars();
                let first: String = rest.next().into_iter().flat_map(char::to_uppercase).collect();
                let why = format!("{first}{} Let it cool, then run again.", rest.as_str());
                ("Stopped for safety", Tone::Warning, why, false)
            }
            None => ("Cancelled", Tone::Info, reason.clone(), false),
        },
        BenchStatus::Failed { reason } => {
            let why = format!("{reason} Run it again. If it fails again, send a problem report from the Help menu.");
            ("Failed", Tone::Danger, why, true)
        }
    };
    Some(Ended { how, tone, why, again })
}

/// "Better", with the colour of it.
pub(super) fn verdict(v: Verdict) -> (&'static str, Tone) {
    match v {
        Verdict::Better => ("Better", Tone::Good),
        Verdict::Worse => ("Worse", Tone::Danger),
        Verdict::Same => ("No real change", Tone::Info),
    }
}

/// "+4.2 %".
pub(super) fn change(d: &MetricDelta, region: &Region) -> String {
    let sign = match d.change_percent {
        c if c > 0.0 => "+",
        c if c < 0.0 => "−",
        _ => "",
    };
    format!("{sign}{}\u{a0}%", region.number(d.change_percent.abs(), 1))
}

/// "The computer at the start: 12 % CPU, 48 % memory, on battery".
pub(super) fn load(run: &BenchRun, region: &Region) -> String {
    let percent = |v: f32| format!("{}\u{a0}%", region.number(v.into(), 0));
    let power = match run.load.on_battery {
        Some(true) => ", on battery",
        Some(false) => ", on mains power",
        None => "",
    };
    let (cpu, memory) = (percent(run.load.cpu_percent), percent(run.load.memory_percent));
    format!("The computer at the start: {cpu} CPU, {memory} memory{power}")
}

pub(super) fn was_busy(run: &BenchRun) -> bool {
    run.load.cpu_percent > BUSY
}

/// The kinds that a run measured.
pub(super) fn measured(run: &BenchRun) -> String {
    let done = run.results.iter().filter(|r| matches!(r.status, BenchStatus::Done { .. }));
    each_once(done.map(|r| r.kind.title().to_owned())).unwrap_or_else(|| "Nothing finished".into())
}

/// The drives that a run measured.
pub(super) fn devices(run: &BenchRun) -> String {
    each_once(run.results.iter().filter_map(|r| r.device.clone())).unwrap_or_else(|| "This computer".into())
}

/// The versions of the way it was measured.
pub(super) fn methods(run: &BenchRun) -> String {
    if run.old_way {
        return "Old (1.0)".into();
    }
    let mut all: Vec<u32> = run.results.iter().map(|r| r.method).collect();
    all.sort_unstable();
    all.dedup();
    let words: Vec<_> = all.iter().map(ToString::to_string).collect();
    format!("{} {}", if words.len() == 1 { "Method" } else { "Methods" }, words.join(", "))
}

/// None when there is none.
fn each_once(words: impl Iterator<Item = String>) -> Option<String> {
    let mut all: Vec<String> = Vec::new();
    for word in words {
        if !all.contains(&word) {
            all.push(word);
        }
    }
    (!all.is_empty()).then(|| all.join(", "))
}

/// Where a kind of the run in progress is.
pub(super) fn step(run: &BenchProgress, kind: BenchKind) -> &'static str {
    match (run.done.contains(&kind), run.current == Some(kind), run.liveness) {
        (true, ..) => "Done",
        (_, false, _) => "Waiting",
        (.., Liveness::Running) => "Measuring…",
        (.., Liveness::StillWorking) => "Still working",
        (.., Liveness::NotResponding) => "Not responding",
    }
}

/// How far a phase is, in words and of 1. A pass counts when it ends, so it begins with none.
pub(super) fn passes(p: &PhaseProgress) -> (String, f32) {
    let part = |of: u64, whole: u64| {
        if whole == 0 {
            0.0
        } else {
            (of as f64 / whole as f64).min(1.0) as f32
        }
    };
    match p.total.filter(|_| p.phase == "cpu-sustained") {
        Some(total) => (format!("{} of {}", clock(p.count), clock(total)), part(p.count, total)),
        None => {
            let passes = if p.of == 1 { "pass" } else { "passes" };
            (format!("{} of {} {passes} done", p.rep, p.of), part(p.rep.into(), p.of.into()))
        }
    }
}

/// What to say about a run that is slow or quiet. Only the person ends it.
pub(super) fn liveness(l: Liveness) -> Option<(&'static str, Tone)> {
    let slow = "Still working. This is taking longer than planned; Cancel stops it.";
    let quiet = "Not responding. The measuring program has been quiet for 30 seconds. Wait, or Cancel to stop it.";
    match l {
        Liveness::Running => None,
        Liveness::StillWorking => Some((slow, Tone::Warning)),
        Liveness::NotResponding => Some((quiet, Tone::Danger)),
    }
}
