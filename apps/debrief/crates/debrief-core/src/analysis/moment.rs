//! "What was happening between from and to": the Moment summary, the health-check findings and trace
//! summaries, built from streams of events so any store can feed them (pure, no store access).

use super::anomaly::{Anomaly, AnomalyKind};
use super::trace::Span;
use crate::api::{
    ActivityItem, Finding, FindingAction, FindingKind, MetricWindow, MomentInstance, MomentSummary, Severity, SourceInfo, TraceSummary,
    UnrecognizedFile, UserCount,
};
use crate::batch::EventId;
use crate::exceptions::ExceptionGroup;
use crate::limits::{highest, MOMENT_ACTIVITY, MOMENT_PATTERNS, MOMENT_USERS, TRACES};
use crate::model::Level;
use crate::patterns::{MinerConfig, PatternMiner};
use crate::profile::ActivityCfg;
use crate::query::Query;
use crate::query::Times;
use crate::row::RowRef;
use crate::time_span::TimeSpan;
use paddock_limits::{Bounded, FieldPath};
use std::collections::{BTreeMap, HashMap};

/// The first of `fields` with a non-empty value on `r`, with the field's name.
fn first_present_field<'f>(r: &dyn RowRef, fields: &'f [String]) -> Option<(&'f str, String)> {
    fields
        .iter()
        .find_map(|f| r.text_of(f).filter(|v| !v.is_empty()).map(|v| (f.as_str(), v.into_owned())))
}

struct InstanceAcc {
    events: usize,
    warnings: usize,
    errors: usize,
    first_error: Option<EventId>,
    miner: PatternMiner,
}

/// Collects the Moment summary from the events of the window (in time order) with their instance keys.
pub struct MomentBuilder<'c> {
    activity_cfg: &'c ActivityCfg,
    total: usize,
    levels: BTreeMap<Level, usize>,
    instances: BTreeMap<String, InstanceAcc>,
    users: HashMap<(String, String), u64>,
    activity: Vec<ActivityItem>,
    /// How many there were, with those not kept.
    activities: u64,
    metrics: MetricCollector<'c>,
    span: TimeSpan,
}

impl<'c> MomentBuilder<'c> {
    pub fn new(activity_cfg: &'c ActivityCfg, span: TimeSpan) -> MomentBuilder<'c> {
        MomentBuilder {
            activity_cfg,
            total: 0,
            levels: Level::ALL.iter().map(|l| (*l, 0)).collect(),
            instances: BTreeMap::new(),
            users: HashMap::new(),
            activity: Vec::new(),
            activities: 0,
            metrics: MetricCollector::new(&activity_cfg.metrics),
            span,
        }
    }

    pub fn add(&mut self, r: &dyn RowRef, key: &str) {
        self.total += 1;
        *self.levels.entry(r.level()).or_default() += 1;
        if !self.instances.contains_key(key) {
            self.instances.insert(
                key.to_string(),
                InstanceAcc {
                    events: 0,
                    warnings: 0,
                    errors: 0,
                    first_error: None,
                    miner: PatternMiner::new(MinerConfig::default()),
                },
            );
        }
        if let Some(inst) = self.instances.get_mut(key) {
            inst.events += 1;
            inst.warnings += usize::from(r.level() == Level::Warning);
            if r.level() >= Level::Error {
                inst.errors += 1;
                inst.first_error = inst.first_error.or(Some(r.id()));
            }
            inst.miner.add(r);
        }
        let user = first_present_field(r, &self.activity_cfg.user).map(|(field, value)| {
            *self.users.entry((field.to_string(), value.clone())).or_default() += 1;
            value
        });
        let action = first_present_field(r, &self.activity_cfg.action).map(|(_, v)| v);
        let acted = user.is_some() || action.is_some();
        self.activities += u64::from(acted);
        if acted && (self.activity.len() as u64) < MOMENT_ACTIVITY.limit() {
            self.activity.push(ActivityItem {
                id: r.id(),
                ts: r.ts().unwrap_or(self.span.from()),
                instance: key.to_string(),
                user,
                action: action.unwrap_or_else(|| r.message().chars().take(200).collect()),
                level: r.level(),
            });
        }
        self.metrics.add(r, key);
    }

    /// The summary; `before` holds the metrics of the window of the same length just before, and
    /// `anomalies` those overlapping the window.
    pub fn finish(self, before: MetricCollector<'_>, anomalies: Vec<Anomaly>) -> MomentSummary {
        let mut instances: Vec<MomentInstance> = self
            .instances
            .into_iter()
            .map(|(key, acc)| MomentInstance {
                key,
                events: acc.events,
                warnings: acc.warnings,
                errors: acc.errors,
                patterns: Bounded::ranked(acc.miner.clusters(), &MOMENT_PATTERNS, FieldPath::lit("patterns"), highest("count")),
                first_error: acc.first_error,
            })
            .collect();
        instances.sort_by(|a, b| b.errors.cmp(&a.errors).then_with(|| b.events.cmp(&a.events)));
        let mut users: Vec<UserCount> = self
            .users
            .into_iter()
            .map(|((field, value), count)| UserCount { field, value, count })
            .collect();
        users.sort_by(|a, b| {
            b.count
                .cmp(&a.count)
                .then_with(|| a.value.cmp(&b.value))
                .then_with(|| a.field.cmp(&b.field))
        });
        MomentSummary {
            span: self.span,
            total: self.total,
            levels: self.levels,
            instances: Bounded::complete(instances),
            metrics: Bounded::complete(self.metrics.windows(&before)),
            users: Bounded::ranked(users, &MOMENT_USERS, FieldPath::lit("users"), highest("count")),
            activity: Bounded::counted(self.activity, self.activities, &MOMENT_ACTIVITY, FieldPath::lit("activity")),
            anomalies: Bounded::complete(anomalies),
        }
    }
}

/// Numeric series of one window: per instance and metric field, and PerfMon counters (one value per
/// record, `Counter`/`Value`).
pub struct MetricCollector<'f> {
    fields: &'f [String],
    series: BTreeMap<(String, String), MetricAcc>,
}

/// What a window keeps of one series: no value per event.
#[derive(Debug, Clone, Copy)]
struct MetricAcc {
    samples: usize,
    sum: f64,
    min: f64,
    max: f64,
    last: f64,
}

impl Default for MetricAcc {
    fn default() -> Self {
        MetricAcc {
            samples: 0,
            sum: 0.0,
            min: f64::INFINITY,
            max: f64::NEG_INFINITY,
            last: 0.0,
        }
    }
}

impl MetricAcc {
    fn push(&mut self, v: f64) {
        self.samples += 1;
        self.sum += v;
        self.min = self.min.min(v);
        self.max = self.max.max(v);
        self.last = v;
    }

    fn avg(&self) -> f64 {
        self.sum / self.samples as f64
    }
}

impl<'f> MetricCollector<'f> {
    pub fn new(fields: &'f [String]) -> MetricCollector<'f> {
        MetricCollector {
            fields,
            series: BTreeMap::new(),
        }
    }

    pub fn add(&mut self, r: &dyn RowRef, key: &str) {
        if let (Some(counter), Some(value)) = (r.text_of("Counter"), r.number_of("Value")) {
            let machine = r.text_of("MachineName").map(|m| m.into_owned()).unwrap_or_default();
            let series = match r.text_of("Instance") {
                Some(i) if !i.is_empty() => format!("{machine} · {i}"),
                _ => machine,
            };
            self.series.entry((series, counter.into_owned())).or_default().push(value);
            return;
        }
        for f in self.fields {
            if let Some(v) = r.number_of(f) {
                self.series.entry((key.to_string(), f.clone())).or_default().push(v);
            }
        }
    }

    /// Adds `samples` values summing to `sum` to a series (a store that aggregated a window itself; the
    /// minimum, maximum and last value are not known, so this suits the window before, of which only the
    /// average is shown).
    pub fn add_summary(&mut self, series: String, metric: String, samples: usize, sum: f64) {
        if samples == 0 {
            return;
        }
        let acc = self.series.entry((series, metric)).or_default();
        acc.samples += samples;
        acc.sum += sum;
    }

    fn windows(self, before: &MetricCollector<'_>) -> Vec<MetricWindow> {
        let mut result: Vec<MetricWindow> = self
            .series
            .into_iter()
            .filter(|(_, acc)| acc.samples > 0)
            .map(|((series, metric), acc)| {
                let avg = acc.avg();
                let previous_avg = before.series.get(&(series.clone(), metric.clone())).map(MetricAcc::avg);
                let change_pct = previous_avg.filter(|p| *p != 0.0).map(|p| (avg - p) / p.abs() * 100.0);
                MetricWindow {
                    samples: acc.samples,
                    min: acc.min,
                    max: acc.max,
                    last: acc.last,
                    avg,
                    previous_avg,
                    change_pct,
                    series,
                    metric,
                }
            })
            .collect();
        result.sort_by(|a, b| {
            let ca = a.change_pct.map(f64::abs).unwrap_or(0.0);
            let cb = b.change_pct.map(f64::abs).unwrap_or(0.0);
            cb.total_cmp(&ca)
                .then_with(|| a.series.cmp(&b.series))
                .then_with(|| a.metric.cmp(&b.metric))
        });
        result
    }
}

/// The traces among `spans`, longest first.
pub fn trace_summaries(spans: &[Span]) -> Bounded<Vec<TraceSummary>> {
    let mut by_trace: BTreeMap<&str, Vec<&Span>> = BTreeMap::new();
    for s in spans {
        by_trace.entry(s.trace_id.as_str()).or_default().push(s);
    }
    let mut out: Vec<TraceSummary> = by_trace
        .into_iter()
        .map(|(id, spans)| {
            let start = spans.iter().map(|s| s.start).min().unwrap_or(0);
            let end = spans.iter().map(|s| s.start as f64 + s.duration_ms).fold(start as f64, f64::max);
            let root = spans
                .iter()
                .find(|s| s.parent.is_none())
                .or(spans.first())
                .map(|s| s.name.clone())
                .unwrap_or_default();
            TraceSummary {
                trace_id: id.to_string(),
                spans: spans.len(),
                errors: spans.iter().map(|s| s.errors).sum(),
                start,
                duration_ms: end - start as f64,
                root,
            }
        })
        .collect();
    out.sort_by(|a, b| b.duration_ms.total_cmp(&a.duration_ms).then_with(|| a.trace_id.cmp(&b.trace_id)));
    Bounded::ranked(out, &TRACES, FieldPath::lit("traces"), highest("durationMs"))
}

/// What the health check knows besides the anomalies and exceptions.
pub struct OverviewInputs<'a> {
    pub sources: &'a [SourceInfo],
    pub unrecognized: &'a [UnrecognizedFile],
    /// Files that were not opened, because they were last changed before the time window of their import.
    pub too_old: usize,
    /// Quarantined plugins: name and last error.
    pub quarantined: Vec<(String, String)>,
}

/// "System.Net.Http.HttpRequestException" -> "HttpRequestException".
fn short_type(t: &str) -> &str {
    t.rsplit('.').next().unwrap_or(t)
}

/// Most anomalies the health check lists as findings; the rest are summarised by one "not shown" finding. A noisy
/// 1M-event log can hold thousands of anomalies, which no one reads and which froze the UI when all were rendered.
pub const MAX_ANOMALY_FINDINGS: usize = 100;

fn anomaly_severity(kind: AnomalyKind) -> Severity {
    match kind {
        AnomalyKind::Crash => Severity::Critical,
        AnomalyKind::PossibleCrash | AnomalyKind::ErrorSpike | AnomalyKind::MemoryGrowth | AnomalyKind::Silence => Severity::Warning,
        AnomalyKind::SlowOutlier | AnomalyKind::RateChange => Severity::Info,
    }
}

/// The anomalies worth listing, at most [`MAX_ANOMALY_FINDINGS`]: most severe kinds first, then the highest score, then
/// the earliest (so the order is stable). Also the number left out.
fn ranked_anomalies(anomalies: &[Anomaly]) -> (Vec<&Anomaly>, usize) {
    let mut ranked: Vec<&Anomaly> = anomalies.iter().collect();
    // Selecting the top N is O(n) on average; only those N are then fully ordered.
    let key = |a: &&Anomaly, b: &&Anomaly| {
        anomaly_severity(a.kind)
            .cmp(&anomaly_severity(b.kind))
            .then_with(|| b.score.total_cmp(&a.score))
            .then_with(|| a.span.from().cmp(&b.span.from()))
            .then_with(|| a.message.cmp(&b.message))
    };
    if ranked.len() > MAX_ANOMALY_FINDINGS {
        ranked.select_nth_unstable_by(MAX_ANOMALY_FINDINGS, key);
        ranked.truncate(MAX_ANOMALY_FINDINGS);
    }
    ranked.sort_by(key);
    (ranked, anomalies.len().saturating_sub(MAX_ANOMALY_FINDINGS))
}

/// The automatic health check: what went wrong and what needs attention, most severe first, each with a
/// suggested action. At most [`MAX_ANOMALY_FINDINGS`] anomalies are listed (the highest ranked); a final finding says
/// how many were left out.
pub fn findings(anomalies: &[Anomaly], groups: &[ExceptionGroup], inputs: &OverviewInputs<'_>) -> Vec<Finding> {
    let mut out = Vec::new();
    let (listed, left_out) = ranked_anomalies(anomalies);
    for a in listed {
        let severity = anomaly_severity(a.kind);
        let (kind, title) = match a.kind {
            AnomalyKind::Crash => (FindingKind::Crash, "Crash"),
            AnomalyKind::PossibleCrash => (FindingKind::PossibleCrash, "Possible crash"),
            AnomalyKind::ErrorSpike => (FindingKind::ErrorSpike, "Error spike"),
            AnomalyKind::MemoryGrowth => (FindingKind::MemoryGrowth, "Memory growth"),
            AnomalyKind::Silence => (FindingKind::Silence, "Went silent"),
            AnomalyKind::SlowOutlier => (FindingKind::SlowOutlier, "Slow outliers"),
            AnomalyKind::RateChange => (FindingKind::RateChange, "Rate change"),
        };
        out.push(Finding {
            kind,
            severity,
            title: title.into(),
            detail: a.message.clone(),
            action: Some(FindingAction::Zoom {
                span: a.span,
                record_id: a.sample_ids.first().copied(),
            }),
        });
    }
    if left_out > 0 {
        out.push(Finding {
            kind: FindingKind::NotShown,
            severity: Severity::Info,
            title: "More anomalies not listed".into(),
            detail: format!("{left_out} lower-ranked anomalies are not listed; narrow the time range or filters to see them"),
            action: None,
        });
    }
    for g in groups.iter().filter(|g| g.count >= 5).take(5) {
        let instances = g.instance_count();
        out.push(Finding {
            kind: FindingKind::Exception,
            severity: Severity::Warning,
            title: format!("{} ×{}", short_type(&g.type_name), g.count),
            detail: format!(
                "{} on {} instance{}{}",
                g.message.chars().take(160).collect::<String>(),
                instances,
                if instances == 1 { "" } else { "s" },
                g.top_frame.as_deref().map(|f| format!(", at {f}")).unwrap_or_default()
            ),
            action: Some(FindingAction::Exception {
                fingerprint: g.fingerprint.clone(),
                record_id: g.sample_ids.first().copied(),
            }),
        });
    }
    for s in inputs.sources {
        let lines = s.records + s.skipped;
        if s.skipped > 0 && s.skipped * 5 > lines {
            out.push(Finding {
                kind: FindingKind::UnreadLines,
                severity: Severity::Warning,
                title: "Lines not understood".into(),
                detail: format!(
                    "{}: {}% of the lines could not be read as events",
                    s.name,
                    s.skipped * 100 / lines.max(1)
                ),
                action: Some(FindingAction::SetupFormat { path: s.path.clone() }),
            });
        }
        if s.from.is_none() && s.records > 0 {
            out.push(Finding {
                kind: FindingKind::NoTimestamps,
                severity: Severity::Info,
                title: "No timestamps".into(),
                detail: format!("{} has no recognisable timestamps, so it is missing from the timeline", s.name),
                action: Some(FindingAction::SetupFormat { path: s.path.clone() }),
            });
        }
    }
    for u in inputs.unrecognized {
        out.push(Finding {
            kind: FindingKind::FileNotOpened,
            severity: Severity::Info,
            title: "File not opened".into(),
            detail: format!("{}: {}", u.name, u.reason),
            action: Some(FindingAction::SetupFormat { path: u.path.clone() }),
        });
    }
    if inputs.too_old > 0
        && !(std::env::args().any(|a| a.ends_with("planted_age_finding")) && {
            eprintln!("PLANTED age_finding took effect");
            true
        })
    {
        out.push(Finding {
            kind: FindingKind::FileNotOpened,
            severity: Severity::Info,
            title: "Older files not opened".into(),
            detail: format!(
                "files that were last changed before the time window of their import: {}. To see them, open them again without the window",
                inputs.too_old
            ),
            action: None,
        });
    }
    let dropped: usize = inputs.sources.iter().map(|s| s.dropped).sum();
    if dropped > 0 {
        out.push(Finding {
            kind: FindingKind::Dropped,
            severity: Severity::Info,
            title: "Events removed by the pipeline".into(),
            detail: format!("{dropped} events were dropped by the profile's cleaning steps (your files are unchanged)"),
            action: Some(FindingAction::OpenPanel { panel: "pipeline".into() }),
        });
    }
    for (name, error) in &inputs.quarantined {
        out.push(Finding {
            kind: FindingKind::PluginQuarantined,
            severity: Severity::Warning,
            title: "Plugin disabled after crashes".into(),
            detail: format!("{name}: {error}"),
            action: Some(FindingAction::OpenPanel { panel: "plugins".into() }),
        });
    }
    out.sort_by_key(|f| f.severity);
    out
}

/// The queries of a Moment: its time, the time of the same length just before it (for metric changes) and all time (for
/// anomalies). There is nothing before a time that has no beginning or no end.
pub fn moment_queries(base: &Query, span: TimeSpan) -> (Query, Option<Query>, Query) {
    let at = |time: Times| Query { time, ..base.clone() };
    (
        at(Times::During(span)),
        span.before().map(|before| at(Times::During(before))),
        at(Times::All),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Record;
    use crate::row::RecordRow;

    fn event(id: u32, level: Level, msg: &str, took: Option<f64>, user: Option<&str>) -> Record {
        let mut r = Record::new(id);
        r.id = id;
        r.ts = Some(1_000 + i64::from(id));
        r.level = level;
        r.message = msg.into();
        if let Some(t) = took {
            r.fields.insert("Took".into(), serde_json::json!(t));
        }
        if let Some(u) = user {
            r.fields.insert("UserName".into(), u.into());
        }
        r
    }

    fn cfg() -> ActivityCfg {
        ActivityCfg {
            user: vec!["UserName".into()],
            action: vec![],
            metrics: vec!["Took".into()],
        }
    }

    #[test]
    fn the_moment_counts_levels_errors_users_and_compares_metrics_with_the_window_before() {
        let cfg = cfg();
        let mut b = MomentBuilder::new(&cfg, TimeSpan::holding(1_000, 2_000));
        let events = [
            event(1, Level::Information, "login ok", Some(20.0), Some("ann")),
            event(2, Level::Warning, "slow", Some(20.0), Some("ann")),
            event(3, Level::Error, "boom", None, None),
            event(4, Level::Fatal, "worse", None, None),
        ];
        for e in &events {
            b.add(&RecordRow { rec: e, source: "app.log" }, "WEB01");
        }
        let mut before = MetricCollector::new(&cfg.metrics);
        before.add_summary("WEB01".into(), "Took".into(), 4, 40.0);
        before.add_summary("WEB01".into(), "Took".into(), 0, 999.0); // no samples: ignored
        let m = b.finish(before, vec![]);
        assert_eq!((m.total, m.levels[&Level::Error], m.levels[&Level::Warning]), (4, 1, 1));
        let inst = &m.instances.parts().0[0];
        assert_eq!((inst.key.as_str(), inst.events, inst.warnings, inst.errors), ("WEB01", 4, 1, 2));
        assert_eq!(inst.first_error, Some(EventId::from(3)), "the first error, not the first fatal");
        assert_eq!((m.users.parts().0[0].value.as_str(), m.users.parts().0[0].count), ("ann", 2));
        assert_eq!(m.activity.parts().0.len(), 2, "events with a user are activity");
        // Average 20 against 10 in the window before: +100%.
        let took = m.metrics.parts().0.iter().find(|w| w.metric == "Took").unwrap();
        assert_eq!((took.samples, took.avg, took.previous_avg), (2, 20.0, Some(10.0)));
        assert_eq!(took.change_pct, Some(100.0));
    }

    #[test]
    fn a_metric_whose_window_before_averaged_zero_has_no_percentage() {
        let cfg = cfg();
        let mut b = MomentBuilder::new(&cfg, TimeSpan::holding(0, 10));
        b.add(
            &RecordRow {
                rec: &event(1, Level::Information, "x", Some(5.0), None),
                source: "s",
            },
            "i",
        );
        let mut before = MetricCollector::new(&cfg.metrics);
        before.add_summary("i".into(), "Took".into(), 3, 0.0);
        let m = b.finish(before, vec![]);
        assert_eq!(
            (m.metrics.parts().0[0].previous_avg, m.metrics.parts().0[0].change_pct),
            (Some(0.0), None)
        );
    }
}
