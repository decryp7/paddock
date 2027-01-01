//! Live tail over a store (the ports): the live alerts raised after each refresh, alert mutes, and the per-file
//! tail status with lines per second. A [`LiveSession`] is one window's; the store reads the files
//! ([`crate::ports::Ingest::append_tail`]) and answers the queries the alerts are made of:
//!
//! - **alert rules** (`[[live.rule]]`): the events matching the rule's condition within its window, counted by the
//!   store, among the events newer than the rule: than the newest one when the session started (so history opened with the
//!   files does not alert), or when the rule was written;
//! - **silence**: instances (the profile's group-by key) with a few recent events whose last event crossed
//!   `silence_after` since live tail started (from the timeline's lanes over the recent window). Of more than
//!   [`MAX_LANES`] instances the rest isn't watched, and an alert says how many that are;
//! - **detectors** (error spike, slow outlier, rate change, memory growth): the store's anomaly analysis
//!   over the recent window, and over those since the last look, throttled to `detect_every_ms`;
//! - **ends of programs**, as often as the detectors: an instance that logged a fatal event or an exception is followed. It has
//!   crashed when its own log names the end, or shows that it started again: by a new process number or a start line. When
//!   nothing came of it for longer than it was ever silent before, that is told as a possible crash, and taken back when it
//!   writes again. What was there before live tail began is not told. What can't be seen stands in [`endings`].
//!
//! What of it is new, what is told and what nobody could judge decides one function for all of them, [`watch::Watch::judge`]; here
//! is only what asks the store. Nothing is told while its kind or rule is muted ([`AlertMutes`]). "Now" is the newest event's time,
//! or the wall clock with `[live] clock = "wall"`.
//! (The in-memory workspace has alerts of its own, from its records and without this function.)

use crate::analysis::util::{fmt_clock, fmt_duration};
use crate::analysis::{Anomaly, AnomalyConfig, AnomalyKind, LastWords, LifeState};
use crate::api::{QueryRequest, Severity, TimelineRequest, MAX_LANES};
use crate::batch::SourceId;
use crate::ports::{
    Analysis, EventView, Ingest, PageQuery, PageReply, Profiles, Query as QueryPort, StoreResult, Tail, TailAppend, TailFile, TailRead,
    MAX_PAGE_ROWS,
};
use crate::query::{FieldFilter, Query, Times};
use crate::time_span::TimeSpan;
use crate::workspace::{
    group_of, AlertMutes, AlertRule, AlertTarget, DeletedFiles, LiveAlert, LiveRules, TailFileChange, TailFileState, TailFileStatus,
    TailOptions, TailReport, TailStatus, TailTotals, WatchMode, WritesAgain, UNWATCHED,
};
use anyhow::Result;
use endings::{what_came, Change, Endings, Later};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::Path;
use std::time::{Duration, Instant};
use watch::{reached, Finding, Look, Verdict, Watch};

/// Events read to find when a rule's threshold was reached between two rounds: twice the highest threshold.
const MAX_RULE_EVENTS: usize = 20_000;
/// How the alarms are called in [`crate::workspace::NotJudged`]; a rule goes by its own name.
const ALERTS: &str = "live alerts";
const SILENCE: &str = "instances that fall silent";
const DETECTORS: &str = "the live detectors";
mod endings;
mod watch;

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
    /// The newest event's time when the session started: rules count only events after it.
    baseline: Option<i64>,
    /// The end of the last round: a rule that is written while live tail runs counts only events after it.
    last_round: Option<i64>,
    rules: Vec<RuleWatch>,
    silence: Watch,
    /// The end of the first round. Who was silent by then is not news.
    silent_before: Option<i64>,
    /// Whether there are more instances than the silence alarm can watch.
    crowded: bool,
    detectors: Watch,
    /// Whether the detectors have looked, or tried to, since live tail started.
    detectors_begun: bool,
    last_detect_at: Option<Instant>,
    endings: Endings,
    /// Whether the store can be asked at all.
    alerts: Watch,
    /// The rules, or the detectors, still have to look at what an earlier round brought.
    rules_owed: bool,
    detectors_owed: bool,
    files: HashMap<u32, FileSeen>,
}

/// An alert rule and what it has looked at.
struct RuleWatch {
    rule: AlertRule,
    /// Events up to this time don't count.
    floor: Option<i64>,
    watch: Watch,
}

impl RuleWatch {
    /// Whether this is the same rule. Its name and its severity can change without a new beginning.
    fn is(&self, rule: &AlertRule) -> bool {
        self.rule.query.ql == rule.query.ql && self.rule.threshold == rule.threshold && self.rule.window == rule.window
    }
}

/// How a rule is called in [`crate::workspace::NotJudged`].
fn rule_name(rule: &AlertRule) -> String {
    format!("the rule \"{}\"", rule.name)
}

/// The ends of programs need no pause: each has an id of its own.
const NO_PAUSE: i64 = 1;

/// An alert's id: the same for everything that one alert and its pause stand for.
fn alert_id(kind: &str, who: Option<&str>, span: TimeSpan, pause: i64) -> String {
    format!("{kind}:{}:{}", who.unwrap_or(""), span.from().div_euclid(pause.max(1)))
}

/// Events of one instance that are read at most to find out whether its program started again.
const FIRST_EVENTS: usize = 1_000;

/// What ended or fell silent, and the state from which the next round goes on.
struct EndingsLook {
    next: Endings,
    changes: Vec<Change>,
}

/// A time of day, with its date when it isn't from today.
fn clock_of(ts: i64, now: i64) -> String {
    const DAY: i64 = 86_400_000;
    if ts.div_euclid(DAY) == now.div_euclid(DAY) {
        return fmt_clock(ts);
    }
    debrief_plugin_api::time::utc_text(ts, false).unwrap_or_else(|| fmt_clock(ts))
}

/// A look, or why there was none.
fn or_not(look: Result<Look<LiveAlert>>) -> Look<LiveAlert> {
    look.unwrap_or_else(|why| Look::CouldNot(why.to_string()))
}

/// How many events there are in `span`, of these instances (none: of all).
fn events_in(store: &(impl LivePorts + ?Sized), span: TimeSpan, groups: Vec<String>) -> Result<usize> {
    Ok(first_events(store, span, groups, 1)?.total)
}

fn first_events(store: &(impl LivePorts + ?Sized), span: TimeSpan, groups: Vec<String>, limit: usize) -> StoreResult<PageReply> {
    store.page(&PageQuery {
        query: Query {
            time: Times::During(span),
            groups,
            ..Query::default()
        },
        offset: 0,
        limit,
        descending: false,
        anchor: None,
    })
}

fn last_words(store: &(impl LivePorts + ?Sized), span: TimeSpan, groups: Vec<String>) -> StoreResult<Vec<LastWords>> {
    let found = store.last_words(&QueryRequest {
        query: Query {
            time: Times::During(span),
            groups,
            ..Query::default()
        },
    })?;
    Ok(found.result)
}

/// What came of the instances that had these last words.
fn came_after(store: &(impl LivePorts + ?Sized), asked: Vec<LastWords>, answered: i64) -> StoreResult<Vec<(LastWords, Later)>> {
    let Some(first) = asked.iter().map(|w| w.at).min() else {
        return Ok(vec![]);
    };
    let of = |from: i64, groups: Vec<String>, limit: usize| first_events(store, TimeSpan::holding(from, answered), groups, limit);
    let all = of(first, asked.iter().map(|w| w.instance.clone()).collect(), MAX_PAGE_ROWS)?;
    let whole = all.total <= all.rows.len();
    let judge = |w: LastWords| {
        let own;
        let page = if whole {
            &all
        } else {
            // per-item: together they wrote too much for one page
            own = of(w.at, vec![w.instance.clone()], FIRST_EVENTS)?;
            &own
        };
        let rows: Vec<&EventView> = page.rows.iter().filter(|r| r.group == w.instance).collect();
        let is_new = |field: &str, number: &str| -> StoreResult<bool> {
            // per-item: only when the number of the process changed
            let before = store.page(&PageQuery {
                query: Query {
                    time: Times::During(TimeSpan::up_to(w.at)),
                    groups: vec![w.instance.clone()],
                    filters: vec![FieldFilter {
                        field: field.into(),
                        op: "eq".into(),
                        value: Some(number.into()),
                    }],
                    ..Query::default()
                },
                offset: 0,
                limit: 1,
                descending: false,
                anchor: None,
            })?;
            Ok(before.total == 0)
        };
        let more = page.total > page.rows.len();
        let came = what_came(&w, &rows, more, answered, is_new)?;
        Ok((w, came))
    };
    asked.into_iter().map(judge).collect()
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
        AnomalyKind::PossibleCrash | AnomalyKind::Silence | AnomalyKind::SlowOutlier | AnomalyKind::MemoryGrowth => Severity::Warning,
        AnomalyKind::RateChange => Severity::Info,
    }
}

impl LiveSession {
    /// A session whose mutes are timed with their own clock (tests pass a fake one).
    pub fn with_mutes(mutes: AlertMutes) -> LiveSession {
        LiveSession {
            mutes,
            baseline: None,
            last_round: None,
            rules: Vec::new(),
            silence: Watch::new(SILENCE, 0),
            silent_before: None,
            crowded: false,
            detectors: Watch::new(DETECTORS, 0),
            detectors_begun: false,
            last_detect_at: None,
            endings: Endings::default(),
            alerts: Watch::new(ALERTS, 0),
            rules_owed: false,
            detectors_owed: false,
            files: HashMap::new(),
        }
    }

    /// Live tail starts (again): only events newer than the store's newest one count for alert rules.
    pub fn start(&mut self, store: &(impl LivePorts + ?Sized)) -> StoreResult<()> {
        self.baseline = store.summary()?.to;
        self.last_round = None;
        for r in &mut self.rules {
            r.floor = self.baseline;
            r.watch.begin(self.baseline.unwrap_or(i64::MAX));
        }
        self.silence.begin(0);
        self.silent_before = None;
        self.crowded = false;
        self.detectors.begin(0);
        self.detectors_begun = false;
        self.last_detect_at = None;
        self.endings.begin();
        self.alerts.begin(0);
        self.rules_owed = false;
        self.detectors_owed = false;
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
        let look = match self.look(store, appended, options, &mut report) {
            Ok(()) => Look::saw(Vec::new()),
            Err(why) => {
                self.rules_owed |= !appended.is_empty();
                self.detectors_owed |= appended.appended > 0;
                Look::CouldNot(why.to_string())
            }
        };
        let verdict = self.alerts.judge::<LiveAlert>(0, 0, look);
        report.not_judged.extend(verdict.not_judged);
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

    /// Puts what a watch tells into the report. This is the only way an alert gets out.
    fn tell(&self, verdict: Verdict<LiveAlert>, report: &mut TailReport) {
        for (mut alert, older) in verdict.tell {
            if older > 0 {
                alert.message.push_str(&format!("; {older} more before it since the last look"));
            }
            report.alerts.push(alert);
        }
        report.not_judged.extend(verdict.not_judged);
    }

    fn muted(&self, kind: &str, who: Option<&str>) -> bool {
        self.mutes.covers(kind, who)
    }

    /// Takes over the profile's rules. One that is new, or whose condition changed, begins with this round.
    fn follow_rules(&mut self, rules: &[AlertRule], now: i64) {
        let mut before = std::mem::take(&mut self.rules);
        for rule in rules {
            let same = before.iter().position(|r| r.is(rule) && r.rule.name == rule.name);
            // Or it has another name now, and the old name is gone.
            let gone = |r: &RuleWatch| r.is(rule) && !rules.iter().any(|other| other.name == r.rule.name);
            let watch = match same.or_else(|| before.iter().position(gone)) {
                Some(at) => {
                    let mut known = before.swap_remove(at);
                    known.watch.rename(rule_name(rule));
                    known.rule = rule.clone();
                    known
                }
                None => {
                    let floor = self.last_round.or(self.baseline);
                    RuleWatch {
                        rule: rule.clone(),
                        floor,
                        watch: Watch::new(rule_name(rule), floor.unwrap_or(now)),
                    }
                }
            };
            self.rules.push(watch);
        }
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
        self.follow_rules(&rules.rules, now);
        if !appended.is_empty() || self.rules_owed || self.rules.iter().any(|r| r.watch.owes()) {
            self.rules_owed = false;
            for i in 0..self.rules.len() {
                let look = or_not(self.rule(store, &self.rules[i], now, rules.cooldown));
                let r = &mut self.rules[i];
                let verdict = r.watch.judge(now, rules.cooldown.max(r.rule.window), look);
                self.tell(verdict, report);
            }
        }
        self.last_round = Some(now);
        match self.silent_before {
            Some(before) if rules.kinds.contains(&AnomalyKind::Silence) => {
                if self.silence.looked() != now || self.silence.owes() {
                    let look = or_not(self.silences(store, &rules, before, now, &summary.default_group_by));
                    let reach = rules.silence_after.saturating_add(rules.window);
                    let verdict = self.silence.judge(now, rules.cooldown.max(reach), look);
                    self.tell(verdict, report);
                }
            }
            _ => {
                self.silent_before = Some(now);
                self.silence.begin(now);
            }
        }
        self.detectors_owed |= appended.appended > 0;
        if self.detectors_owed && self.detect_due(options.detect_every_ms) {
            if !std::mem::replace(&mut self.detectors_begun, true) {
                // The recent window counts although it was there before, and everything that came since live tail started.
                let recent = now.saturating_sub(rules.window);
                self.detectors.begin(self.baseline.map_or(recent, |b| b.min(recent)));
            }
            let (look, endings) = match self.detect_all(store, &rules, now, summary.to.map_or(now, |newest| newest.min(now))) {
                Ok((look, endings)) => (look, Some(endings)),
                Err(why) => (Look::CouldNot(why.to_string()), None),
            };
            if let Some(EndingsLook { next, changes }) = endings {
                self.endings = next;
                self.tell_endings(changes, &rules, report);
            }
            let verdict = self.detectors.judge(now, rules.cooldown.max(rules.window), look);
            self.detectors_owed = self.detectors.owes();
            self.tell(verdict, report);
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

    /// The times at which a rule's threshold was reached within its window, now or since it last looked.
    fn rule(&self, store: &(impl LivePorts + ?Sized), r: &RuleWatch, now: i64, cooldown: i64) -> Result<Look<LiveAlert>> {
        let rule = &r.rule;
        let since = |at: i64| {
            let from = at.saturating_sub(rule.window);
            TimeSpan::including(r.floor.map_or(from, |f| from.max(f.saturating_add(1))), now).ok()
        };
        let Some(unjudged) = since(r.watch.looked().min(now)) else {
            // Nothing is newer than what was there when the rule began.
            return Ok(Look::saw(Vec::new()));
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
        if page(unjudged, 0, 1, false)?.total < rule.threshold {
            return Ok(Look::saw(Vec::new()));
        }
        let mut unread = None;
        let recent = since(now).filter(|_| r.watch.looked() >= now.saturating_sub(rule.window));
        let newest = recent.map(|span| page(span, 0, 1, true)).transpose()?;
        let reached = match (recent, newest) {
            (Some(recent), Some(newest)) if newest.total >= rule.threshold => {
                let first = page(recent, 0, 1, false)?;
                let time = |rows: &[crate::ports::EventView], other| rows.first().and_then(|r| r.ts).unwrap_or(other);
                vec![(
                    newest.total,
                    TimeSpan::holding(time(&first.rows, recent.from()), time(&newest.rows, now)),
                )]
            }
            _ => {
                let mut times: Vec<i64> = Vec::new();
                let whole = loop {
                    let more = page(unjudged, times.len(), MAX_PAGE_ROWS, true)?;
                    times.extend(more.rows.iter().filter_map(|r| r.ts));
                    if more.rows.is_empty() || times.len() >= more.total {
                        break true;
                    }
                    if times.len() >= MAX_RULE_EVENTS {
                        break false;
                    }
                };
                let reached = reached(&times, rule.threshold, rule.window);
                if let (false, Some(oldest)) = (whole, times.last()) {
                    let after = r.watch.looked().saturating_add(1).max(unjudged.from());
                    unread = TimeSpan::including(after, *oldest).ok();
                }
                reached
            }
        };
        let findings = reached.into_iter().map(|(count, span)| {
            let window = fmt_duration(rule.window);
            let when = match now.saturating_sub(span.from()) <= rule.window {
                true => format!("in the last {window}"),
                false => format!("within {window} up to {}", fmt_clock(span.last())),
            };
            Finding {
                kind: "rule",
                who: None,
                at: span.last(),
                span,
                late: true,
                pause: cooldown,
                muted: self.muted("rule", Some(&rule.name)),
                what: LiveAlert {
                    id: alert_id("rule", Some(&rule.name), span, cooldown),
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
                },
            }
        });
        Ok(Look::Saw {
            findings: findings.collect(),
            unread,
        })
    }

    /// The instances that are silent now and were not at `before`.
    fn silences(
        &mut self,
        store: &(impl LivePorts + ?Sized),
        rules: &LiveRules,
        before: i64,
        now: i64,
        group_by: &[String],
    ) -> Result<Look<LiveAlert>> {
        // From the last look on, else an instance that fell silent before a round that could not look would be missing.
        let looked = self.silence.looked().min(now);
        let span = TimeSpan::holding(looked.saturating_sub(rules.silence_after.saturating_add(rules.window)), now);
        let timeline = store.timeline(&TimelineRequest {
            query: Query {
                time: Times::During(span),
                group_by: group_by.to_vec(),
                ..Query::default()
            },
            buckets: 1,
            always_show_lifecycle: false,
            lanes: MAX_LANES,
        })?;
        let mut findings = Vec::new();
        // Said once, and again only after the instances were few enough in between.
        if timeline.truncated_lanes > 0 && !self.crowded {
            findings.push(Finding {
                kind: UNWATCHED,
                who: None,
                at: now,
                span: TimeSpan::holding(now, now),
                late: true,
                pause: rules.cooldown,
                muted: self.muted(UNWATCHED, None),
                what: LiveAlert {
                    id: alert_id(UNWATCHED, None, span, rules.cooldown),
                    kind: UNWATCHED.into(),
                    rule: None,
                    instance: None,
                    severity: kind_severity(AnomalyKind::Silence),
                    span,
                    message: format!(
                        "Too many instances to watch for silence: {} are watched, {} are not",
                        timeline.lanes.len(),
                        timeline.truncated_lanes
                    ),
                    evidence_query: Query {
                        time: Times::During(span),
                        ..Query::default()
                    },
                },
            });
        }
        self.crowded = timeline.truncated_lanes > 0;
        let silent = timeline.lanes.into_iter().filter(|l| {
            let fell_silent = l.last.saturating_add(rules.silence_after);
            l.total >= MIN_EVENTS_FOR_SILENCE && now >= fell_silent && before < fell_silent
        });
        let kind = crate::workspace::kind_name(AnomalyKind::Silence);
        for l in silent {
            findings.push(Finding {
                kind,
                who: Some(l.key.clone()),
                at: l.last,
                span: TimeSpan::holding(l.last, l.last),
                late: true,
                pause: rules.cooldown,
                muted: self.muted(kind, Some(&l.key)),
                what: LiveAlert {
                    id: alert_id(kind, Some(&l.key), TimeSpan::holding(l.last, now), rules.cooldown),
                    kind: kind.into(),
                    rule: None,
                    instance: Some(l.key.clone()),
                    severity: kind_severity(AnomalyKind::Silence),
                    span: TimeSpan::holding(l.last, now),
                    message: format!("{} has not logged for {}", l.key, fmt_duration(now - l.last)),
                    evidence_query: Query {
                        time: Times::During(TimeSpan::holding(l.last - rules.window, now)),
                        groups: vec![l.key],
                        ..Query::default()
                    },
                },
            });
        }
        Ok(Look::saw(findings))
    }

    /// What the detectors find, and which programs ended or fell silent. Both, or neither: who could not look at all of it looks again.
    /// `answered` is the newest event's time: silence counts only up to there, whatever the clock says.
    fn detect_all(
        &self,
        store: &(impl LivePorts + ?Sized),
        rules: &LiveRules,
        now: i64,
        answered: i64,
    ) -> Result<(Look<LiveAlert>, EndingsLook)> {
        let (look, older) = self.detect(store, rules, now)?;
        let endings = self.look_at_endings(store, rules, &older, answered)?;
        Ok((look, endings))
    }

    /// What the detectors find in the recent window, and in those before it in which something happened since they last looked; and
    /// which ones those were.
    fn detect(&self, store: &(impl LivePorts + ?Sized), rules: &LiveRules, now: i64) -> Result<(Look<LiveAlert>, Vec<TimeSpan>)> {
        let reach = self.detectors.reach(now, rules.window);
        let after = self.detectors.looked().saturating_add(1);
        let mut windows = reach.windows;
        let missed = match TimeSpan::including(after, windows[0].from().saturating_sub(1)) {
            Ok(span) => events_in(store, span, vec![])? > 0,
            Err(_) => false,
        };
        if !missed {
            windows.truncate(1);
        }
        let (mut findings, mut older) = (Vec::new(), Vec::new());
        for (i, window) in windows.into_iter().enumerate() {
            if i > 0 {
                if events_in(store, TimeSpan::holding(window.from().max(after), window.last()), vec![])? == 0 {
                    continue;
                }
                older.push(window);
            }
            let found = store.anomalies(&QueryRequest {
                query: Query {
                    time: Times::During(window),
                    ..Query::default()
                },
            })?;
            // Silence and the ends of programs have alarms of their own.
            let others = [AnomalyKind::Silence, AnomalyKind::Crash, AnomalyKind::PossibleCrash];
            let found = found
                .result
                .into_iter()
                .filter(|a| !others.contains(&a.kind) && rules.kinds.contains(&a.kind));
            findings.extend(found.map(|a| self.finding(a, rules.cooldown)));
        }
        let unread = match reach.beyond.filter(|_| missed) {
            Some(span) if events_in(store, span, vec![])? > 0 => Some(span),
            _ => None,
        };
        Ok((Look::Saw { findings, unread }, older))
    }

    /// Which programs ended, fell silent or write again since the last look (see [`endings`]). `older` are windows before the recent
    /// one that nobody has looked at yet.
    fn look_at_endings(
        &self,
        store: &(impl LivePorts + ?Sized),
        rules: &LiveRules,
        older: &[TimeSpan],
        answered: i64,
    ) -> Result<EndingsLook> {
        let mut next = self.endings.clone();
        if !rules.kinds.contains(&AnomalyKind::Crash) && !rules.kinds.contains(&AnomalyKind::PossibleCrash) {
            return Ok(EndingsLook { next, changes: vec![] });
        }
        let reach = rules.window.saturating_add(AnomalyConfig::default().crash_window);
        let begun = self.baseline.unwrap_or(i64::MIN);
        let looked = next.looked().unwrap_or(begun).min(answered);
        let recent = TimeSpan::holding(looked.saturating_sub(reach), answered);
        let mut by_event = BTreeMap::new();
        for (window, is_recent) in older.iter().map(|w| (*w, false)).chain([(recent, true)]) {
            let words = last_words(store, window, vec![])?.into_iter().filter(|w| w.at > begun);
            by_event.extend(words.map(|w| ((w.at, w.instance.clone()), (w, is_recent))));
        }

        let open: Vec<LastWords> = next.unanswered(by_event.values().map(|(w, _)| w)).cloned().collect();
        let mut later: BTreeMap<String, Later> = open.iter().map(|w| (w.instance.clone(), Later::Nothing)).collect();
        let first = open.iter().map(|w| w.last).min();
        let since = first.and_then(|first| TimeSpan::including(first.max(recent.from()).saturating_add(1), answered).ok());
        let wrote = match since {
            Some(span) => events_in(store, span, open.iter().map(|w| w.instance.clone()).collect())? > 0,
            None => false,
        };
        let asked = open.into_iter().filter(|w| wrote || w.at >= recent.from()).collect();
        for (w, came) in came_after(store, asked, answered)? {
            later.insert(w.instance, came);
        }
        let went_on = |w: &LastWords| w.last > w.at && !w.named && !next.has_judged(w);
        let asked = by_event.values().map(|(w, _)| w).filter(|w| went_on(w)).cloned().collect();
        for (w, came) in came_after(store, asked, answered)? {
            if let (Later::Started(at), Some((found, _))) = (came, by_event.get_mut(&(w.at, w.instance))) {
                found.restart = Some(at);
            }
        }
        let mut found: Vec<LastWords> = by_event
            .into_values()
            .filter(|(w, is_recent)| *is_recent || w.state(0) == LifeState::Ended)
            .map(|(w, _)| w)
            .collect();
        for w in next.falling_silent(&found, answered) {
            if !matches!(later.get(&w.instance), None | Some(Later::Nothing)) {
                continue;
            }
            // per-item: an instance falls silent once. How long it was ever silent before, only its whole log knows.
            let whole = last_words(store, TimeSpan::up_to(answered), vec![w.instance.clone()])?;
            match whole.into_iter().find(|n| n.at == w.at) {
                Some(known) => {
                    found.retain(|f| !(f.instance == known.instance && f.at == known.at));
                    later.remove(&known.instance);
                    found.push(known);
                }
                None => {
                    later.insert(w.instance.clone(), Later::Gone);
                }
            }
        }
        found.sort_by_key(|w| w.at);
        let changes = next.judge(found, &later, answered, reach);
        Ok(EndingsLook { next, changes })
    }

    /// Puts into the report what became of programs. Nothing holds it back but a mute.
    fn tell_endings(&self, changes: Vec<Change>, rules: &LiveRules, report: &mut TailReport) {
        let today = wall_ms();
        for change in changes {
            match change {
                Change::Tell { words, silent, older } => {
                    let found = words.finding(silent, |ts| clock_of(ts, today));
                    let told = found.filter(|a| rules.kinds.contains(&a.kind)).map(|a| self.finding(a, NO_PAUSE));
                    let tell = told.filter(|f| !f.muted).map(|f| (f.what, older)).into_iter().collect();
                    self.tell(Verdict { tell, not_judged: vec![] }, report);
                }
                Change::WritesAgain { words } => report.writes_again.push(WritesAgain {
                    alert: alert_id(
                        crate::workspace::kind_name(AnomalyKind::PossibleCrash),
                        Some(&words.instance),
                        TimeSpan::holding(words.at, words.at),
                        NO_PAUSE,
                    ),
                    instance: words.instance,
                }),
            }
        }
    }

    /// A detector's finding as an alert.
    fn finding(&self, a: Anomaly, pause: i64) -> Finding<LiveAlert> {
        let kind = crate::workspace::kind_name(a.kind);
        let levels = match a.kind {
            AnomalyKind::ErrorSpike | AnomalyKind::Crash | AnomalyKind::PossibleCrash => {
                vec![crate::model::Level::Error, crate::model::Level::Fatal]
            }
            _ => Vec::new(),
        };
        Finding {
            kind,
            who: a.instance.clone(),
            at: a.span.last(),
            span: a.span,
            late: false,
            pause,
            muted: self.muted(kind, a.instance.as_deref()),
            what: LiveAlert {
                id: alert_id(kind, a.instance.as_deref(), a.span, pause),
                kind: kind.into(),
                rule: None,
                severity: kind_severity(a.kind),
                span: a.span,
                message: a.message,
                evidence_query: Query {
                    time: Times::During(a.span),
                    groups: a.instance.iter().cloned().collect(),
                    levels,
                    ..Query::default()
                },
                instance: a.instance,
            },
        }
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

    #[test]
    fn severities_follow_the_kind_of_finding() {
        assert_eq!(kind_severity(AnomalyKind::Crash), Severity::Critical);
        assert_eq!(kind_severity(AnomalyKind::ErrorSpike), Severity::Critical);
        assert_eq!(kind_severity(AnomalyKind::PossibleCrash), Severity::Warning);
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
