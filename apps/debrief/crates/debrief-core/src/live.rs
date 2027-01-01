//! Live tail over a store (the ports): the live alerts raised after each refresh, alert mutes, and the per-file
//! tail status with lines per second. A [`LiveSession`] is one window's; the store reads the files
//! ([`crate::ports::Ingest::append_tail`]) and answers the queries the alerts are made of:
//!
//! - **alert rules** (`[[live.rule]]`): the events matching the rule's condition within its window, counted by the
//!   store, among the events newer than the newest one when the session started (so history opened with the files
//!   does not alert);
//! - **silence**: instances (the profile's group-by key) with a few recent events whose last event crossed
//!   `silence_after` since the previous evaluation (from the timeline's lanes over the recent window). Of more than
//!   [`MAX_LANES`] instances the rest isn't watched, and an alert says how many that are;
//! - **detectors** (error spike, crash, slow outlier, rate change, memory growth): the store's anomaly analysis
//!   over the recent window, throttled to `detect_every_ms`, reporting only findings that end after the previous
//!   run.
//!
//! An alert is raised at most once per cooldown for a kind and instance (or rule) and not at all while its kind or
//! rule is muted ([`AlertMutes`]). "Now" is the newest event's time, or the wall clock with `[live] clock = "wall"`.
//! (The in-memory workspace computes the same alerts from its records; this is the store's version of it.)

use crate::analysis::AnomalyKind;
use crate::api::{QueryRequest, Severity, TimelineRequest, MAX_LANES};
use crate::batch::SourceId;
use crate::ports::{Analysis, Ingest, PageQuery, Profiles, Query as QueryPort, StoreResult, Tail, TailAppend, TailFile, TailRead};
use crate::query::Query;
use crate::query::Times;
use crate::time_span::TimeSpan;
use crate::workspace::AlertRule;
use crate::workspace::{
    group_of, AlertMutes, AlertTarget, DeletedFiles, LiveAlert, LiveRules, TailFileChange, TailFileState, TailFileStatus, TailOptions,
    TailReport, TailStatus, TailTotals, WatchMode, UNWATCHED,
};
use anyhow::Result;
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::time::{Duration, Instant};

/// Cooldown entries kept before old ones are pruned.
const MAX_COOLDOWNS: usize = 10_000;
/// Alerts kept until somebody has taken them.
const MAX_WAITING: usize = 10_000;
/// An instance needs this many recent events before its silence is worth reporting.
const MIN_EVENTS_FOR_SILENCE: usize = 3;
/// Window of the lines-per-second rate.
const RATE_WINDOW: Duration = Duration::from_secs(10);
const RATE_SAMPLES: usize = 64;

/// The store ports a live session reads.
pub trait LivePorts: QueryPort + Analysis + Profiles + Tail + Ingest {}

impl<T: QueryPort + Analysis + Profiles + Tail + Ingest + ?Sized> LivePorts for T {}

/// Lines per second over the last seconds.
#[derive(Debug, Clone, Default)]
struct Rate {
    samples: VecDeque<(Instant, u64)>,
}

impl Rate {
    fn add(&mut self, now: Instant, lines: u64) {
        self.samples.push_back((now, lines));
        if self.samples.len() > RATE_SAMPLES {
            self.samples.pop_front();
        }
    }

    fn per_sec(&self, now: Instant) -> f64 {
        let lines: u64 = self
            .samples
            .iter()
            .filter(|(t, _)| now.duration_since(*t) <= RATE_WINDOW)
            .map(|(_, n)| n)
            .sum();
        lines as f64 / RATE_WINDOW.as_secs_f64()
    }
}

/// What the session last saw of a file.
#[derive(Debug, Clone, Default)]
struct FileSeen {
    lines: u64,
    rate: Rate,
}

/// One window's live tail: alert state, mutes and file rates. Mutes and cooldowns outlive stopping and starting
/// live tail; [`LiveSession::start`] only resets where new events begin.
pub struct LiveSession {
    mutes: AlertMutes,
    cooldowns: HashMap<(String, Option<String>), i64>,
    /// The newest event's time when the session started: rules count only events after it.
    baseline: Option<i64>,
    /// Up to when each instance's silence was judged. It moves only with a judgement, so a round that could not look is made
    /// up for by the next one.
    silence_judged: Option<i64>,
    prev_detect: Option<i64>,
    last_detect_at: Option<Instant>,
    /// The rules, or the detectors, could not look at what the last round brought.
    rules_owed: bool,
    detectors_owed: bool,
    /// Alerts that were found and that nobody has taken yet.
    waiting: Vec<Waiting>,
    files: HashMap<u32, FileSeen>,
    /// Whether it was said that there are more instances than the silence alarm can watch.
    unwatched_told: bool,
}

/// An alert on its way, and when it was found: its pause is counted from there once it has arrived.
struct Waiting {
    alert: LiveAlert,
    found_at: i64,
}

/// What an alert's pause goes by: its kind, and the rule or the instance.
fn pause_key(a: &LiveAlert) -> (String, Option<String>) {
    (a.kind.clone(), a.rule.clone().or_else(|| a.instance.clone()))
}

impl Default for LiveSession {
    fn default() -> Self {
        LiveSession::with_mutes(AlertMutes::default())
    }
}

/// The wall clock in epoch ms.
fn wall_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

fn kind_severity(kind: AnomalyKind) -> Severity {
    match kind {
        AnomalyKind::Crash | AnomalyKind::ErrorSpike => Severity::Critical,
        AnomalyKind::Silence | AnomalyKind::SlowOutlier | AnomalyKind::MemoryGrowth => Severity::Warning,
        AnomalyKind::RateChange => Severity::Info,
    }
}

impl LiveSession {
    /// A session whose mutes are timed with their own clock (tests pass a fake one).
    pub fn with_mutes(mutes: AlertMutes) -> LiveSession {
        LiveSession {
            mutes,
            cooldowns: HashMap::new(),
            baseline: None,
            silence_judged: None,
            prev_detect: None,
            last_detect_at: None,
            rules_owed: false,
            detectors_owed: false,
            waiting: Vec::new(),
            files: HashMap::new(),
            unwatched_told: false,
        }
    }

    /// Live tail starts (again): only events newer than the store's newest one count for alert rules.
    pub fn start(&mut self, store: &(impl LivePorts + ?Sized)) -> StoreResult<()> {
        self.baseline = store.summary()?.to;
        self.silence_judged = None;
        self.prev_detect = None;
        self.last_detect_at = None;
        self.rules_owed = false;
        self.detectors_owed = false;
        self.unwatched_told = false;
        Ok(())
    }

    /// Mutes alerts of one kind or rule until `until_ms` (wall clock, at most a day ahead).
    pub fn mute(&mut self, target: AlertTarget, until_ms: i64) -> Result<()> {
        self.mutes.mute(target, until_ms)
    }

    /// Lifts a mute; true when there was one.
    pub fn unmute(&mut self, target: &AlertTarget) -> bool {
        self.mutes.unmute(target)
    }

    /// The person has these alerts ([`TailReport::alerts`]). Only this notes an alert as given: its pause begins, and it is not
    /// handed out again. One that nobody says this of comes again with the next refresh, so none is lost on the way.
    pub fn handed_over(&mut self, alerts: &[LiveAlert]) {
        for given in alerts {
            let Some(at) = self.waiting.iter().position(|w| w.alert.id == given.id) else {
                continue;
            };
            let w = self.waiting.remove(at);
            self.unwatched_told |= w.alert.kind == UNWATCHED;
            self.pause(pause_key(&w.alert), w.found_at);
        }
    }

    /// What a refresh changed: `appended` is what the store read. Its alerts are all that nobody has taken yet; say
    /// [`handed_over`](Self::handed_over) when the person has them.
    pub fn after_refresh(&mut self, store: &(impl LivePorts + ?Sized), appended: &TailAppend, options: &TailOptions) -> TailReport {
        let started = Instant::now();
        let mut report = TailReport {
            appended: appended.appended,
            sources_changed: appended.sources_changed.clone(),
            added: appended.added.clone(),
            truncated: appended.truncated.clone(),
            reimported: appended.reimported.clone(),
            deleted: appended.deleted.clone(),
            ..TailReport::default()
        };
        let states = [
            (&appended.added, TailFileState::Tailing),
            (&appended.truncated, TailFileState::Truncated),
            (&appended.reimported, TailFileState::Whole),
            (&appended.deleted, TailFileState::Deleted),
        ];
        for (ids, state) in states {
            report.file_states.extend(ids.iter().map(|id| TailFileChange {
                source_id: *id,
                state: state.clone(),
            }));
        }
        // Files that disappeared lose their source when the option says so (the default keeps the history).
        if options.deleted_files == DeletedFiles::Drop {
            for id in &appended.deleted {
                if let Err(e) = store.remove_source(SourceId(*id)) {
                    log::warn!("the source {id} of a deleted file could not be removed: {e}");
                }
            }
        }
        if !appended.is_empty() {
            if let Ok(files) = store.tail_files() {
                self.observe(&files, Instant::now());
            }
        }
        if let Err(e) = self.look(store, appended, options, &mut report) {
            self.rules_owed |= !appended.is_empty();
            self.detectors_owed |= appended.appended > 0;
            report.not_judged.push(format!("live alerts: {e}"));
        }
        for what in &report.not_judged {
            log::warn!("live alerts could not look: {what}");
        }
        let mutes = &self.mutes;
        self.waiting
            .retain(|w| !mutes.covers(&w.alert.kind, pause_key(&w.alert).1.as_deref()));
        report.alerts = self.waiting.iter().map(|w| w.alert.clone()).collect();
        report.alerts_raised = report.alerts.len();
        report.elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
        report
    }

    /// Per-file live state (watched as `mode_of` says) and totals.
    pub fn status(&mut self, store: &(impl LivePorts + ?Sized), mode_of: impl Fn(&Path) -> WatchMode) -> StoreResult<TailStatus> {
        let files = store.tail_files()?;
        let now = Instant::now();
        self.observe(&files, now);
        let records = store.summary()?.total;
        let files: Vec<TailFileStatus> = files
            .iter()
            .map(|f| {
                let file = f.path.split(crate::archive::ENTRY_SEPARATOR).next().unwrap_or(&f.path);
                let state = if !Path::new(file).exists() {
                    TailFileState::Deleted
                } else if f.read == TailRead::Whole {
                    TailFileState::Whole
                } else {
                    TailFileState::Tailing
                };
                TailFileStatus {
                    source_id: f.source,
                    path: f.path.clone(),
                    name: f.name.clone(),
                    group: group_of(&f.name),
                    mode: mode_of(Path::new(file)),
                    offset: f.offset,
                    size: f.size.max(f.offset),
                    lines_per_sec: self.files.get(&f.source).map_or(0.0, |s| s.rate.per_sec(now)),
                    last_event: f.changed_ms,
                    state,
                }
            })
            .collect();
        let totals = TailTotals {
            files: files.len(),
            tailing: files.iter().filter(|f| f.state == TailFileState::Tailing).count(),
            errors: files.iter().filter(|f| matches!(f.state, TailFileState::Error { .. })).count(),
            bytes: files.iter().map(|f| f.offset).sum(),
            lines_per_sec: files.iter().map(|f| f.lines_per_sec).sum(),
            records,
        };
        Ok(TailStatus { files, totals })
    }

    /// Adds the lines each file grew by to its rate.
    fn observe(&mut self, files: &[TailFile], now: Instant) {
        let live: std::collections::HashSet<u32> = files.iter().map(|f| f.source).collect();
        self.files.retain(|id, _| live.contains(id));
        for f in files {
            match self.files.get_mut(&f.source) {
                Some(seen) => {
                    if f.lines > seen.lines {
                        seen.rate.add(now, f.lines - seen.lines);
                    }
                    seen.lines = f.lines;
                }
                None => {
                    self.files.insert(
                        f.source,
                        FileSeen {
                            lines: f.lines,
                            rate: Rate::default(),
                        },
                    );
                }
            }
        }
    }

    /// Keeps the alert for the person, unless its kind (or rule) is muted, one for the same key is on its way, or one was given
    /// within the cooldown. This is the only way an alert gets out.
    fn raise(&mut self, rules: &LiveRules, now: i64, mut alert: LiveAlert) {
        let key = pause_key(&alert);
        let paused = self
            .cooldowns
            .get(&key)
            .is_some_and(|last| now - last < rules.cooldown && now >= *last);
        if paused || self.mutes.covers(&key.0, key.1.as_deref()) || self.waiting.iter().any(|w| pause_key(&w.alert) == key) {
            return;
        }
        if self.waiting.len() >= MAX_WAITING {
            log::warn!("{MAX_WAITING} live alerts wait for somebody to take them; the oldest is left out");
            self.waiting.remove(0);
        }
        alert.id = format!(
            "{}:{}:{}",
            key.0,
            key.1.as_deref().unwrap_or(""),
            alert.span.from().div_euclid(rules.cooldown.max(1))
        );
        self.waiting.push(Waiting { alert, found_at: now });
    }

    /// Begins the pause of an alert that was found at `now`.
    fn pause(&mut self, key: (String, Option<String>), now: i64) {
        if self.cooldowns.len() >= MAX_COOLDOWNS {
            let mut times: Vec<i64> = self.cooldowns.values().copied().collect();
            times.sort_unstable();
            let cutoff = times[times.len() / 2];
            self.cooldowns.retain(|_, last| *last > cutoff);
        }
        self.cooldowns.insert(key, now);
    }

    /// Looks for alerts. Each rule and each alarm stands by itself: one that can't look is named in the report, and looks again
    /// in the next round.
    fn look(
        &mut self,
        store: &(impl LivePorts + ?Sized),
        appended: &TailAppend,
        options: &TailOptions,
        report: &mut TailReport,
    ) -> Result<()> {
        let summary = store.summary()?;
        report.newest_ts = summary.to;
        let rules = store.active_profile()?.live.compile()?;
        let now = if rules.wall_clock {
            wall_ms()
        } else {
            match summary.to {
                Some(t) => t,
                None => return Ok(()),
            }
        };
        self.cooldowns.retain(|_, last| now - *last < rules.cooldown);
        if !appended.is_empty() || self.rules_owed {
            self.rules_owed = false;
            for rule in &rules.rules {
                if let Err(e) = self.rule(store, &rules, rule, now) {
                    self.rules_owed = true;
                    report.not_judged.push(format!("the rule \"{}\": {e}", rule.name));
                }
            }
        }
        match self.silence_judged {
            Some(judged) if judged != now && rules.kinds.contains(&AnomalyKind::Silence) => {
                match self.silences(store, &rules, judged, now, &summary.default_group_by) {
                    Ok(()) => self.silence_judged = Some(now),
                    Err(e) => report.not_judged.push(format!("instances that fall silent: {e}")),
                }
            }
            _ => self.silence_judged = Some(now),
        }
        self.detectors_owed |= appended.appended > 0;
        if self.detectors_owed && self.detect_due(options.detect_every_ms) {
            match self.detectors(store, &rules, now) {
                Ok(()) => self.detectors_owed = false,
                Err(e) => report.not_judged.push(format!("the live detectors: {e}")),
            }
        }
        Ok(())
    }

    fn detect_due(&mut self, every_ms: u64) -> bool {
        let due = self.last_detect_at.is_none_or(|t| t.elapsed() >= Duration::from_millis(every_ms));
        if due {
            self.last_detect_at = Some(Instant::now());
        }
        due
    }

    fn rule(&mut self, store: &(impl LivePorts + ?Sized), rules: &LiveRules, rule: &AlertRule, now: i64) -> Result<()> {
        let since = now.saturating_sub(rule.window);
        let from = match self.baseline {
            Some(b) => since.max(b.saturating_add(1)),
            None => since,
        };
        let Ok(new) = TimeSpan::including(from, now) else {
            // Nothing is newer than what was there when live tail started.
            return Ok(());
        };
        let query = Query {
            ql: rule.query.ql.clone(),
            time: Times::During(new),
            ..Query::default()
        };
        let page = store.page(&PageQuery {
            query,
            offset: 0,
            limit: 1,
            descending: false,
            anchor: None,
        })?;
        if page.total < rule.threshold {
            return Ok(());
        }
        let first = page.rows.first().and_then(|r| r.ts).unwrap_or(from);
        self.raise(
            rules,
            now,
            LiveAlert {
                id: String::new(),
                kind: "rule".into(),
                rule: Some(rule.name.clone()),
                instance: None,
                severity: rule.severity,
                span: TimeSpan::holding(first, now),
                message: format!(
                    "{}: {} matching events in the last {}",
                    rule.name,
                    page.total,
                    crate::analysis::util::fmt_duration(rule.window)
                ),
                evidence_query: Query {
                    ql: rule.query.ql.clone(),
                    time: Times::During(TimeSpan::holding(first, now)),
                    ..Query::default()
                },
            },
        );
        Ok(())
    }

    /// Instances whose silence passed its limit between `judged` and `now`.
    fn silences(&mut self, store: &(impl LivePorts + ?Sized), rules: &LiveRules, judged: i64, now: i64, group_by: &[String]) -> Result<()> {
        // From the last judgement on, else an instance that fell silent before a round that could not look would be missing.
        let start = judged.min(now).saturating_sub(rules.silence_after.saturating_add(rules.window));
        let timeline = store.timeline(&TimelineRequest {
            query: Query {
                time: Times::During(TimeSpan::holding(start, now)),
                group_by: group_by.to_vec(),
                ..Query::default()
            },
            buckets: 1,
            always_show_lifecycle: false,
            lanes: MAX_LANES,
        })?;
        // Said once, and again only after the instances were few enough in between.
        if timeline.truncated_lanes == 0 {
            self.unwatched_told = false;
            self.waiting.retain(|w| w.alert.kind != UNWATCHED);
        } else if !self.unwatched_told {
            self.raise(
                rules,
                now,
                LiveAlert {
                    id: String::new(),
                    kind: UNWATCHED.into(),
                    rule: None,
                    instance: None,
                    severity: kind_severity(AnomalyKind::Silence),
                    span: TimeSpan::holding(start, now),
                    message: format!(
                        "Too many instances to watch for silence: {} are watched, {} are not",
                        timeline.lanes.len(),
                        timeline.truncated_lanes
                    ),
                    evidence_query: Query {
                        time: Times::During(TimeSpan::holding(start, now)),
                        ..Query::default()
                    },
                },
            );
        }
        let mut silent: Vec<(String, i64)> = timeline
            .lanes
            .into_iter()
            .filter(|l| l.total >= MIN_EVENTS_FOR_SILENCE)
            .filter(|l| now - l.last >= rules.silence_after && judged - l.last < rules.silence_after)
            .map(|l| (l.key, l.last))
            .collect();
        silent.sort();
        for (key, last) in silent {
            self.raise(
                rules,
                now,
                LiveAlert {
                    id: String::new(),
                    kind: "silence".into(),
                    rule: None,
                    instance: Some(key.clone()),
                    severity: kind_severity(AnomalyKind::Silence),
                    span: TimeSpan::holding(last, now),
                    message: format!("{key} has not logged for {}", crate::analysis::util::fmt_duration(now - last)),
                    evidence_query: Query {
                        time: Times::During(TimeSpan::holding(last - rules.window, now)),
                        groups: vec![key],
                        ..Query::default()
                    },
                },
            );
        }
        Ok(())
    }

    fn detectors(&mut self, store: &(impl LivePorts + ?Sized), rules: &LiveRules, now: i64) -> Result<()> {
        let found = store.anomalies(&QueryRequest {
            query: Query {
                time: Times::During(TimeSpan::holding(now.saturating_sub(rules.window), now)),
                ..Query::default()
            },
        })?;
        let prev = self.prev_detect.replace(now);
        for a in found.result {
            // Silence has its own live detector; older findings were reported (or not) before.
            if a.kind == AnomalyKind::Silence || !rules.kinds.contains(&a.kind) || prev.is_some_and(|p| a.span.last() < p) {
                continue;
            }
            let kind = crate::workspace::kind_name(a.kind);
            let levels = match a.kind {
                AnomalyKind::ErrorSpike | AnomalyKind::Crash => vec![crate::model::Level::Error, crate::model::Level::Fatal],
                _ => Vec::new(),
            };
            self.raise(
                rules,
                now,
                LiveAlert {
                    id: String::new(),
                    kind: kind.into(),
                    rule: None,
                    severity: kind_severity(a.kind),
                    span: a.span,
                    message: a.message.clone(),
                    evidence_query: Query {
                        time: Times::During(a.span),
                        groups: a.instance.iter().cloned().collect(),
                        levels,
                        ..Query::default()
                    },
                    instance: a.instance,
                },
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_rate_keeps_a_bounded_history_and_counts_only_its_window() {
        let t0 = Instant::now();
        let mut rate = Rate::default();
        for i in 0..(RATE_SAMPLES as u32 + 20) {
            rate.add(t0, u64::from(i % 2) + 1);
        }
        assert_eq!(rate.samples.len(), RATE_SAMPLES, "the oldest samples are dropped");
        assert!(rate.per_sec(t0) > 0.0);
        // Everything is outside the window a while later.
        assert_eq!(rate.per_sec(t0 + RATE_WINDOW + Duration::from_secs(1)), 0.0);
    }

    fn rules(cooldown: i64) -> LiveRules {
        let mut rules = crate::Profile::default_profile().live.compile().unwrap();
        rules.cooldown = cooldown;
        rules
    }

    fn alert(kind: &str, who: &str) -> LiveAlert {
        let (rule, instance) = match kind {
            "rule" => (Some(who.to_string()), None),
            _ => (None, Some(who.to_string())),
        };
        LiveAlert {
            id: String::new(),
            kind: kind.into(),
            rule,
            instance,
            severity: Severity::Info,
            span: TimeSpan::holding(0, 0),
            message: String::new(),
            evidence_query: Query::default(),
        }
    }

    /// Raises it at `now` and hands it over; whether there was something to hand over.
    fn given(s: &mut LiveSession, kind: &str, who: &str, now: i64, cooldown: i64) -> bool {
        s.raise(&rules(cooldown), now, alert(kind, who));
        let out: Vec<LiveAlert> = s.waiting.iter().map(|w| w.alert.clone()).collect();
        s.handed_over(&out);
        !out.is_empty()
    }

    #[test]
    fn a_cooldown_blocks_repeats_until_it_passes_and_a_mute_does_not_start_one() {
        let mut s = LiveSession::default();
        assert!(given(&mut s, "rule", "a", 1_000, 500));
        assert!(!given(&mut s, "rule", "a", 1_400, 500), "within the cooldown");
        assert!(given(&mut s, "rule", "b", 1_400, 500), "another rule is independent");
        assert!(given(&mut s, "rule", "a", 1_500, 500), "after the cooldown");
        // A clock that went backwards does not block a new alert forever.
        assert!(given(&mut s, "rule", "a", 100, 500));
        s.mute(AlertTarget::Kind(AnomalyKind::Silence), wall_ms() + 60_000).unwrap();
        assert!(!given(&mut s, "silence", "x", 5_000, 500));
        assert!(s.unmute(&AlertTarget::Kind(AnomalyKind::Silence)));
        assert!(
            given(&mut s, "silence", "x", 5_000, 500),
            "the muted attempt left no cooldown behind"
        );
    }

    #[test]
    fn an_alert_that_nobody_took_has_no_pause_and_waits_once() {
        let mut s = LiveSession::default();
        s.raise(&rules(500), 1_000, alert("rule", "a"));
        s.raise(&rules(500), 1_100, alert("rule", "a"));
        assert_eq!((s.waiting.len(), s.cooldowns.len()), (1, 0));
        let out = [s.waiting[0].alert.clone()];
        s.handed_over(&out);
        assert_eq!((s.waiting.len(), s.cooldowns.len()), (0, 1));
        s.handed_over(&out);
        assert_eq!(s.cooldowns.len(), 1, "said twice, it is one");
    }

    #[test]
    fn what_waits_and_what_pauses_is_bounded() {
        let mut s = LiveSession::default();
        for i in 0..=MAX_COOLDOWNS as i64 {
            s.pause(("rule".into(), Some(format!("r{i}"))), i);
        }
        assert!(s.cooldowns.len() <= MAX_COOLDOWNS / 2 + 2, "{}", s.cooldowns.len());
        assert!(s.cooldowns.contains_key(&("rule".to_string(), Some(format!("r{MAX_COOLDOWNS}")))));
        s.waiting = (0..MAX_WAITING)
            .map(|i| Waiting {
                alert: alert("rule", &format!("r{i}")),
                found_at: 0,
            })
            .collect();
        s.cooldowns.clear();
        s.raise(&rules(500), 1, alert("rule", "fresh"));
        assert_eq!(s.waiting.len(), MAX_WAITING);
        assert_eq!(s.waiting.last().unwrap().alert.rule.as_deref(), Some("fresh"));
    }

    #[test]
    fn severities_follow_the_kind_of_finding() {
        assert_eq!(kind_severity(AnomalyKind::Crash), Severity::Critical);
        assert_eq!(kind_severity(AnomalyKind::ErrorSpike), Severity::Critical);
        assert_eq!(kind_severity(AnomalyKind::Silence), Severity::Warning);
        assert_eq!(kind_severity(AnomalyKind::SlowOutlier), Severity::Warning);
        assert_eq!(kind_severity(AnomalyKind::MemoryGrowth), Severity::Warning);
        assert_eq!(kind_severity(AnomalyKind::RateChange), Severity::Info);
    }

    #[test]
    fn the_wall_clock_is_the_current_time() {
        let before = debrief_plugin_api::time::now_ms();
        let now = wall_ms();
        assert!(now >= before && now - before < 5_000);
    }
}
