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

use crate::analysis::util::{fmt_clock, fmt_duration};
use crate::analysis::AnomalyKind;
use crate::api::{QueryRequest, Severity, TimelineRequest, MAX_LANES};
use crate::batch::SourceId;
use crate::ports::{
    Analysis, Ingest, PageQuery, Profiles, Query as QueryPort, StoreResult, Tail, TailAppend, TailFile, TailRead, MAX_PAGE_ROWS,
};
use crate::query::Query;
use crate::query::Times;
use crate::time_span::TimeSpan;
use crate::workspace::AlertRule;
use crate::workspace::{
    group_of, AlertMutes, AlertTarget, DeletedFiles, LiveAlert, LiveRules, NotJudged, TailFileChange, TailFileState, TailFileStatus,
    TailOptions, TailReport, TailStatus, TailTotals, WatchMode, UNWATCHED,
};
use anyhow::Result;
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::Path;
use std::time::{Duration, Instant};

/// Cooldown entries kept before old ones are pruned.
const MAX_COOLDOWNS: usize = 10_000;
/// Windows that the detectors judge one after the other when they could not look for a while; of a longer time the beginning is
/// named as not judged.
const MAX_CATCH_UP: usize = 20;
/// Events read to find when a rule's threshold was reached between two rounds: twice the highest threshold.
const MAX_RULE_EVENTS: usize = 20_000;
/// How the alarms are called in [`NotJudged`]; a rule goes by its own name.
const ALERTS: &str = "live alerts";
const SILENCE: &str = "instances that fall silent";
const DETECTORS: &str = "the live detectors";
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
    /// The crashes that the detectors found so far, by time and instance, as long as their window can show one again.
    crashes: BTreeSet<(i64, Option<String>)>,
    last_detect_at: Option<Instant>,
    /// Up to when each rule has looked, by its name. It moves only when the rule really looked, as [`Self::silence_judged`].
    rules_looked: HashMap<String, i64>,
    /// The rules, or the detectors, could not look at what the last round brought.
    rules_owed: bool,
    detectors_owed: bool,
    /// What can't look at the moment, and for how many rounds already.
    faults: BTreeMap<String, u32>,
    files: HashMap<u32, FileSeen>,
    /// Whether it was said that there are more instances than the silence alarm can watch.
    unwatched_told: bool,
}

/// How a rule is called in [`NotJudged`].
fn rule_name(rule: &AlertRule) -> String {
    format!("the rule \"{}\"", rule.name)
}

/// The last time after `looked` at which the rule's threshold was reached within its window: how many events, and from when to
/// when. `newest_first` are the times of the matching events.
fn last_reached(newest_first: &[i64], rule: &AlertRule, looked: Option<i64>) -> Option<(usize, TimeSpan)> {
    let mut oldest = 0;
    for (newest, &end) in newest_first.iter().enumerate() {
        if looked.is_some_and(|at| end <= at) {
            break;
        }
        while newest_first.get(oldest).is_some_and(|ts| *ts >= end.saturating_sub(rule.window)) {
            oldest += 1;
        }
        if oldest - newest >= rule.threshold.max(1) {
            return Some((oldest - newest, TimeSpan::holding(newest_first[oldest - 1], end)));
        }
    }
    None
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
            crashes: BTreeSet::new(),
            last_detect_at: None,
            rules_owed: false,
            detectors_owed: false,
            rules_looked: HashMap::new(),
            faults: BTreeMap::new(),
            files: HashMap::new(),
            unwatched_told: false,
        }
    }

    /// Live tail starts (again): only events newer than the store's newest one count for alert rules.
    pub fn start(&mut self, store: &(impl LivePorts + ?Sized)) -> StoreResult<()> {
        self.baseline = store.summary()?.to;
        self.silence_judged = None;
        self.prev_detect = None;
        self.crashes.clear();
        self.last_detect_at = None;
        self.rules_owed = false;
        self.detectors_owed = false;
        self.rules_looked.clear();
        self.faults.clear();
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

    /// What a refresh changed: `appended` is what the store read. An alert in it counts as given, and its pause has begun.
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
        let looked = self.look(store, appended, options, &mut report);
        if looked.is_err() {
            self.rules_owed |= !appended.is_empty();
            self.detectors_owed |= appended.appended > 0;
        }
        self.note(ALERTS, looked, &mut report);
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

    /// Whether `what` could look. A fault is told when it begins and when it ends, not in every round between.
    fn note(&mut self, what: &str, looked: Result<()>, report: &mut TailReport) {
        match looked {
            Ok(()) => {
                if let Some(rounds) = self.faults.remove(what) {
                    let what = what.to_string();
                    report.not_judged.push(NotJudged::Ended { what, rounds });
                }
            }
            Err(why) => {
                let rounds = self.faults.entry(what.to_string()).or_default();
                *rounds = rounds.saturating_add(1);
                if *rounds == 1 {
                    let (what, why) = (what.to_string(), why.to_string());
                    report.not_judged.push(NotJudged::Began { what, why });
                }
            }
        }
    }

    /// Whether no alert for this key may go out now: its kind (or rule) is muted, or one was given within the cooldown.
    fn held_back(&self, rules: &LiveRules, now: i64, key: &(String, Option<String>)) -> bool {
        self.mutes.covers(&key.0, key.1.as_deref())
            || self
                .cooldowns
                .get(key)
                .is_some_and(|last| now - last < rules.cooldown && now >= *last)
    }

    /// Gives the alert out and begins its pause, unless it is held back. This is the only way an alert gets out.
    fn raise(&mut self, rules: &LiveRules, now: i64, mut alert: LiveAlert, out: &mut Vec<LiveAlert>) -> bool {
        let key = pause_key(&alert);
        if self.held_back(rules, now, &key) {
            return false;
        }
        alert.id = format!(
            "{}:{}:{}",
            key.0,
            key.1.as_deref().unwrap_or(""),
            alert.span.from().div_euclid(rules.cooldown.max(1))
        );
        self.pause(key, now);
        out.push(alert);
        true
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
            self.rules_looked.retain(|name, _| rules.rules.iter().any(|r| r.name == *name));
            self.faults.retain(|what, _| {
                [ALERTS, SILENCE, DETECTORS].contains(&what.as_str()) || rules.rules.iter().any(|r| rule_name(r) == *what)
            });
            for rule in &rules.rules {
                let looked = self.rule(store, &rules, rule, now, report);
                match looked {
                    Ok(()) => {
                        self.rules_looked.insert(rule.name.clone(), now);
                    }
                    Err(_) => {
                        self.rules_owed = true;
                        let never = self.baseline.unwrap_or(now);
                        self.rules_looked.entry(rule.name.clone()).or_insert(never);
                    }
                }
                self.note(&rule_name(rule), looked, report);
            }
        }
        match self.silence_judged {
            Some(judged) if judged != now && rules.kinds.contains(&AnomalyKind::Silence) => {
                let looked = self.silences(store, &rules, judged, now, &summary.default_group_by, &mut report.alerts);
                if looked.is_ok() {
                    self.silence_judged = Some(now);
                }
                self.note(SILENCE, looked, report);
            }
            _ => self.silence_judged = Some(now),
        }
        self.detectors_owed |= appended.appended > 0;
        if self.detectors_owed && self.detect_due(options.detect_every_ms) {
            let looked = self.detectors(store, &rules, now, report);
            self.detectors_owed = looked.is_err();
            self.note(DETECTORS, looked, report);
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

    /// Whether the rule's threshold was reached within its window, now or at any time since it last looked.
    fn rule(
        &mut self,
        store: &(impl LivePorts + ?Sized),
        rules: &LiveRules,
        rule: &AlertRule,
        now: i64,
        report: &mut TailReport,
    ) -> Result<()> {
        if self.held_back(rules, now, &("rule".to_string(), Some(rule.name.clone()))) {
            return Ok(());
        }
        let looked = self.rules_looked.get(&rule.name).copied().or(self.baseline);
        // Nothing that was there when live tail started counts.
        let since = |at: i64| {
            let from = at.saturating_sub(rule.window);
            TimeSpan::including(self.baseline.map_or(from, |b| from.max(b.saturating_add(1))), now).ok()
        };
        let Some(unjudged) = since(looked.map_or(now, |at| at.min(now))) else {
            return Ok(());
        };
        let page = |span: TimeSpan, offset: usize, limit: usize, descending: bool| {
            store.page(&PageQuery {
                query: Query {
                    ql: rule.query.ql.clone(),
                    time: Times::During(span),
                    ..Query::default()
                },
                offset,
                limit,
                descending,
                anchor: None,
            })
        };
        let first = page(unjudged, 0, 1, false)?;
        if first.total < rule.threshold {
            return Ok(());
        }
        let recent = since(now).unwrap_or(unjudged);
        let last = if recent == unjudged { first } else { page(recent, 0, 1, false)? };
        let (count, span) = if last.total >= rule.threshold {
            let begin = last.rows.first().and_then(|r| r.ts).unwrap_or(recent.from());
            (last.total, TimeSpan::holding(begin, now))
        } else {
            let mut times: Vec<i64> = Vec::new();
            loop {
                let more = page(unjudged, times.len(), MAX_PAGE_ROWS, true)?;
                times.extend(more.rows.iter().filter_map(|r| r.ts));
                if more.rows.is_empty() || times.len() >= more.total {
                    break;
                }
                if times.len() >= MAX_RULE_EVENTS {
                    // Older ones stay unread: unless the newer ones reach the threshold, nobody can say whether they did.
                    if let (None, Some(oldest)) = (last_reached(&times, rule, looked), times.last()) {
                        report.not_judged.push(NotJudged::Lost {
                            what: rule_name(rule),
                            span: TimeSpan::holding(unjudged.from(), *oldest),
                        });
                    }
                    break;
                }
            }
            match last_reached(&times, rule, looked) {
                Some(reached) => reached,
                None => return Ok(()),
            }
        };
        let window = fmt_duration(rule.window);
        let when = match span.last() == now {
            true => format!("in the last {window}"),
            false => format!("within {window} up to {}", fmt_clock(span.last())),
        };
        let alert = LiveAlert {
            id: String::new(),
            kind: "rule".into(),
            rule: Some(rule.name.clone()),
            instance: None,
            severity: rule.severity,
            span,
            message: format!("{}: {count} matching events {when}", rule.name),
            evidence_query: Query {
                ql: rule.query.ql.clone(),
                time: Times::During(span),
                ..Query::default()
            },
        };
        self.raise(rules, now, alert, &mut report.alerts);
        Ok(())
    }

    /// Instances whose silence passed its limit between `judged` and `now`.
    fn silences(
        &mut self,
        store: &(impl LivePorts + ?Sized),
        rules: &LiveRules,
        judged: i64,
        now: i64,
        group_by: &[String],
        out: &mut Vec<LiveAlert>,
    ) -> Result<()> {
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
        } else if !self.unwatched_told {
            self.unwatched_told = self.raise(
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
                out,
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
                    message: format!("{key} has not logged for {}", fmt_duration(now - last)),
                    evidence_query: Query {
                        time: Times::During(TimeSpan::holding(last - rules.window, now)),
                        groups: vec![key],
                        ..Query::default()
                    },
                },
                out,
            );
        }
        Ok(())
    }

    /// The detectors over the recent window, and before it over those that passed since they last looked. Each window holds half of
    /// the one before, so that what happened at the edge of one stands in the middle of another.
    fn detectors(&mut self, store: &(impl LivePorts + ?Sized), rules: &LiveRules, now: i64, report: &mut TailReport) -> Result<()> {
        let since = self.prev_detect;
        // A first look that fails is made up for from the beginning of its window on.
        self.prev_detect.get_or_insert(now.saturating_sub(rules.window));
        let looked = since.unwrap_or(now);
        let (mut ends, mut end) = (vec![now], now.saturating_sub(rules.window.max(2) / 2));
        while end > looked && ends.len() < MAX_CATCH_UP {
            ends.push(end);
            end = end.saturating_sub(rules.window.max(2) / 2);
        }
        let mut lost = None;
        let begin = ends.last().map_or(now, |end| end.saturating_sub(rules.window));
        if begin > looked {
            let span = TimeSpan::holding(looked, begin);
            let any = store.page(&PageQuery {
                query: Query {
                    time: Times::During(span),
                    ..Query::default()
                },
                offset: 0,
                limit: 1,
                descending: false,
                anchor: None,
            })?;
            lost = (any.total > 0).then(|| NotJudged::Lost {
                what: DETECTORS.into(),
                span,
            });
        }
        for end in ends.into_iter().rev() {
            self.detect(
                store,
                rules,
                TimeSpan::holding(end.saturating_sub(rules.window), end),
                since,
                now,
                &mut report.alerts,
            )?;
        }
        self.prev_detect = Some(now);
        self.crashes.retain(|(at, _)| *at >= now.saturating_sub(rules.window));
        report.not_judged.extend(lost);
        Ok(())
    }

    /// What the detectors find in `window` that ended after `since`.
    fn detect(
        &mut self,
        store: &(impl LivePorts + ?Sized),
        rules: &LiveRules,
        window: TimeSpan,
        since: Option<i64>,
        now: i64,
        out: &mut Vec<LiveAlert>,
    ) -> Result<()> {
        let found = store.anomalies(&QueryRequest {
            query: Query {
                time: Times::During(window),
                ..Query::default()
            },
        })?;
        for a in found.result {
            // Silence has its own live detector.
            if a.kind == AnomalyKind::Silence || !rules.kinds.contains(&a.kind) {
                continue;
            }
            // Older findings were reported (or not) before. A crash is seen only when the program has ended, so it can be older
            // than the last look: it is new when it was not among the crashes seen so far.
            let seen = match a.kind {
                AnomalyKind::Crash => !self.crashes.insert((a.span.from(), a.instance.clone())),
                _ => since.is_some_and(|p| a.span.last() < p),
            };
            if seen {
                continue;
            }
            let kind = crate::workspace::kind_name(a.kind);
            if out.iter().any(|o| o.kind == kind && o.instance == a.instance) {
                // The window before this one held it too.
                continue;
            }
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
                out,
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

    /// Whether an alert raised at `now` goes out.
    fn given(s: &mut LiveSession, kind: &str, who: &str, now: i64, cooldown: i64) -> bool {
        let mut out = Vec::new();
        s.raise(&rules(cooldown), now, alert(kind, who), &mut out) && out.len() == 1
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
    fn the_pauses_are_bounded() {
        let mut s = LiveSession::default();
        for i in 0..=MAX_COOLDOWNS as i64 {
            s.pause(("rule".into(), Some(format!("r{i}"))), i);
        }
        assert!(s.cooldowns.len() <= MAX_COOLDOWNS / 2 + 2, "{}", s.cooldowns.len());
        assert!(s.cooldowns.contains_key(&("rule".to_string(), Some(format!("r{MAX_COOLDOWNS}")))));
    }

    #[test]
    fn a_threshold_reached_between_two_rounds_is_found_and_events_of_two_windows_are_not_added_up() {
        let toml = "[[live.rule]]\nname = 'r'\nwhen = 'level = \"Error\"'\nthreshold = 3\nwindow = \"10ms\"\n";
        let rule = crate::Profile::from_toml(toml).unwrap().live.compile().unwrap().rules.remove(0);
        let at = |times: &[i64], looked| last_reached(times, &rule, looked);
        assert_eq!(at(&[120, 110, 108, 101], None), Some((3, TimeSpan::holding(101, 110))));
        assert_eq!(at(&[120, 109, 98, 87], None), None, "three events, never within one window");
        assert_eq!(at(&[120, 110, 108, 101], Some(110)), None, "that time was judged already");
        assert_eq!(at(&[], None), None);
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
