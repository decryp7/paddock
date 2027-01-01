//! Live tail over a store (the ports): the live alerts raised after each refresh, alert mutes, and the per-file
//! tail status with lines per second. A [`LiveSession`] is one window's; the store reads the files
//! ([`crate::ports::Ingest::append_tail`]) and answers the queries the alerts are made of:
//!
//! - **alert rules** (`[[live.rule]]`): the events matching the rule's condition within its window, counted by the
//!   store, among the events newer than the rule: than the newest one when the session started (so history opened with the
//!   files does not alert), or when the rule was written;
//! - **silence**: instances (the profile's group-by key) with a few recent events of which no line arrived for `silence_after`
//!   ([`arrivals`]). An instance is watched from the first line that arrives after live tail began; one that wrote just before, and
//!   then never again, isn't told. Of more than [`MAX_LANES`] instances in a log the rest isn't watched, and an alert says how many
//!   that are. A round asks one question for each log with new lines, so as many as logs were written to since the last one;
//! - **detectors** (error spike, slow outlier, rate change, memory growth): the store's anomaly analysis
//!   over the recent window, and over those since the last look, throttled to `detect_every_ms`;
//! - **ends of programs**, as often as the detectors: a fatal event or an exception. It is a crash when that event itself says that
//!   its program ended by a fault, else a possible crash: a fatal event at once, an exception when no line follows for longer than
//!   the instance was ever silent before. Each is told once, and several of one program in one look are one alert with a count.
//!   What was there before live tail began is not told. What can't be seen stands in [`endings`].
//!
//! What of it is new, what is told and what nobody could judge decides one function for all of them, [`watch::Watch::judge`]; here
//! is only what asks the store. Nothing is told while its kind or rule is muted ([`AlertMutes`]). Silence and the ends of
//! programs go by the moment at which a line arrived here, never by the time in it. For the alert rules and the detectors "now" is
//! the newest time of all logs, so they don't see a log that is hours behind the others (roadmap 2091). With
//! `[live] clock = "wall"` "now" is the wall clock.
//! (The in-memory workspace has alerts of its own, from its records and without this function.)

use crate::analysis::util::{fmt_clock, fmt_duration};
use crate::analysis::{Anomaly, AnomalyKind, LastWords, SAME_END};
use crate::api::{QueryRequest, Severity, SourceInfo};
use crate::batch::SourceId;
use crate::ports::timeline::{Counted, LaneOrder, LanesRequest};
use crate::ports::{
    Analysis, Ingest, Profiles, Query as QueryPort, ReadQuery, ReadReply, StoreError, StoreResult, Tail, TailAppend, TailFile, TailRead,
    MAX_PAGE_ROWS,
};
use crate::query::{Query, Times};
use crate::time_span::TimeSpan;
use crate::workspace::{
    group_of, AlertMutes, AlertRule, AlertTarget, DeletedFiles, LiveAlert, LiveRules, TailFileChange, TailFileState, TailFileStatus,
    TailOptions, TailReport, TailStatus, TailTotals, WatchMode, UNWATCHED,
};
use anyhow::{anyhow, Result};
use arrivals::{log_of, Answer, Arrivals, Lines, Logs, Question, Silent};
use endings::{End, Endings, Told};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::Path;
use std::time::{Duration, Instant};
use watch::{reached, Finding, Look, Verdict, Watch};

/// Events read to find when a rule's threshold was reached between two rounds: twice the highest threshold.
const MAX_RULE_EVENTS: usize = 20_000;
/// Instances of one log that are watched at most.
const MAX_LANES: u32 = 2_000;
/// How the alarms are called in [`crate::workspace::NotJudged`]; a rule goes by its own name.
const ALERTS: &str = "live alerts";
const SILENCE: &str = "instances that fall silent";
const DETECTORS: &str = "the live detectors";
mod arrivals;
mod endings;
mod watch;

/// Window of the lines-per-second rate.
const RATE_WINDOW: Duration = Duration::from_secs(10);
const RATE_SAMPLES: usize = 64;

/// The store ports a live session reads.
pub trait LivePorts: QueryPort + Analysis + Profiles + Tail + Ingest {}

impl<T: QueryPort + Analysis + Profiles + Tail + Ingest + ?Sized> LivePorts for T {}

/// A moment on this computer (both in ms).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Moment {
    /// On a clock that nobody can set and that never goes back, from whatever beginning. It may stand still while the computer sleeps.
    pub steady: i64,
    /// The time of day, as epoch ms.
    pub wall: i64,
}

impl Moment {
    pub fn now() -> Moment {
        static BEGINNING: std::sync::LazyLock<Instant> = std::sync::LazyLock::new(Instant::now);
        Moment {
            steady: i64::try_from(BEGINNING.elapsed().as_millis()).unwrap_or(i64::MAX),
            wall: wall_ms(),
        }
    }
}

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
    /// When the newest line of each instance arrived.
    arrivals: Arrivals,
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
    /// The ends of programs too.
    endings_owed: bool,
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

/// Which programs ended, and the state from which the next round goes on.
type Ended = (Endings, Vec<Told>);

/// The ends of programs need no pause: each is told once.
const NO_PAUSE: i64 = 1;

/// An alert's id: the same for everything that one alert and its pause stand for.
fn alert_id(kind: &str, who: Option<&str>, span: TimeSpan, pause: i64) -> String {
    format!("{kind}:{}:{}", who.unwrap_or(""), span.from().div_euclid(pause.max(1)))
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
    Ok(first_events(store, span, groups, 1)?.counted()?)
}

fn first_events(store: &(impl LivePorts + ?Sized), span: TimeSpan, groups: Vec<String>, limit: usize) -> StoreResult<ReadReply> {
    let query = Query {
        time: Times::During(span),
        groups,
        ..Query::default()
    };
    store.read(&ReadQuery::first(query, limit))
}

fn last_words(store: &(impl LivePorts + ?Sized), question: Question, groups: Vec<String>) -> StoreResult<Vec<LastWords>> {
    let found = store.last_words(&QueryRequest {
        query: Query {
            time: Times::During(question.span),
            sources: question.sources,
            groups,
            ..Query::default()
        },
    })?;
    for cut in found.result.cuts() {
        log::warn!("live alerts: not every end of a program is looked at; {}", cut.describe());
    }
    Ok(found.result.into_result())
}

fn add_older(alert: &mut LiveAlert, older: usize) {
    if older > 0 {
        alert.message.push_str(&format!("; {older} more before it since the last look"));
    }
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
            arrivals: Arrivals::default(),
            crowded: false,
            detectors: Watch::new(DETECTORS, 0),
            detectors_begun: false,
            last_detect_at: None,
            endings: Endings::default(),
            alerts: Watch::new(ALERTS, 0),
            rules_owed: false,
            detectors_owed: false,
            endings_owed: false,
            files: HashMap::new(),
        }
    }

    /// Live tail starts (again): only events newer than the store's newest one count for alert rules.
    pub fn start(&mut self, store: &(impl LivePorts + ?Sized)) -> StoreResult<()> {
        self.start_at(store, Moment::now())
    }

    /// [`Self::start`] at a moment that the caller names.
    pub fn start_at(&mut self, store: &(impl LivePorts + ?Sized), now: Moment) -> StoreResult<()> {
        let summary = store.summary()?;
        self.baseline = summary.to;
        self.last_round = None;
        for r in &mut self.rules {
            r.floor = self.baseline;
            r.watch.begin(self.baseline.unwrap_or(i64::MAX));
        }
        self.silence.begin(now.steady);
        self.arrivals = Arrivals::begin(&summary.sources, now);
        self.crowded = false;
        self.detectors.begin(0);
        self.detectors_begun = false;
        self.last_detect_at = None;
        self.endings.begin(Logs::begin(&summary.sources));
        self.alerts.begin(0);
        self.rules_owed = false;
        self.detectors_owed = false;
        self.endings_owed = false;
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
        self.after_refresh_at(store, appended, options, Moment::now())
    }

    /// Whether somebody has to look again soon though no line arrives: an instance is watched, or an end waits for its silence.
    pub fn waits(&self) -> bool {
        self.arrivals.watches() || self.endings.waits()
    }

    /// [`Self::after_refresh`] at a moment that the caller names: what is new arrived then.
    pub fn after_refresh_at(
        &mut self,
        store: &(impl LivePorts + ?Sized),
        appended: &TailAppend,
        options: &TailOptions,
        moment: Moment,
    ) -> TailReport {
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
                self.observe(files.result(), Instant::now());
            }
        }
        let look = match self.look(store, appended, options, moment, &mut report) {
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
        let files = store.tail_files()?.into_result();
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
            add_older(&mut alert, older);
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
        moment: Moment,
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
        let silence_told = rules.kinds.contains(&AnomalyKind::Silence);
        let ends_told = rules.kinds.contains(&AnomalyKind::Crash) || rules.kinds.contains(&AnomalyKind::PossibleCrash);
        let heard = match silence_told || ends_told {
            true => self.hear(store, &summary.sources, &summary.default_group_by, rules.window, moment),
            false => Ok(()),
        };
        let heard_all = heard.is_ok();
        let silent = match heard {
            Err(why) => Look::CouldNot(why.to_string()),
            Ok(()) if silence_told => Look::saw(self.silences(&rules, moment)),
            Ok(()) => {
                self.arrivals.watch_nobody();
                Look::saw(vec![])
            }
        };
        let verdict = self.silence.judge(moment.steady, rules.cooldown, silent);
        self.tell(verdict, report);
        self.detectors_owed |= appended.appended > 0;
        self.endings_owed |= appended.appended > 0;
        // Without knowing who was heard of nobody can say which program ended.
        let ends_due = heard_all && (self.endings_owed || self.endings.waits());
        if (self.detectors_owed || ends_due) && self.detect_due(options.detect_every_ms) {
            if !std::mem::replace(&mut self.detectors_begun, true) {
                // The recent window counts although it was there before, and everything that came since live tail started.
                let recent = now.saturating_sub(rules.window);
                self.detectors.begin(self.baseline.map_or(recent, |b| b.min(recent)));
            }
            // Both, or neither: who could not look at all of it looks again.
            let looked = (|| -> Result<_> {
                let detected = match self.detectors_owed {
                    true => Some(self.detect(store, &rules, now)?),
                    false => None,
                };
                let ends = match ends_due {
                    true => Some(self.look_at_endings(store, &rules, &summary.sources, moment.steady)?),
                    false => None,
                };
                Ok((detected, ends))
            })();
            let (detected, ends) = match looked {
                Ok(of) => of,
                Err(why) => (Some(Look::CouldNot(why.to_string())), None),
            };
            if let Some((next, told)) = ends {
                self.endings = next;
                self.endings_owed = false;
                self.tell_endings(told, &rules, report);
            }
            if let Some(look) = detected {
                let verdict = self.detectors.judge(now, rules.cooldown.max(rules.window), look);
                self.detectors_owed = self.detectors.owes();
                self.tell(verdict, report);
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
        let first = |span: TimeSpan, rows: usize| {
            let query = Query {
                ql: rule.query.ql.clone(),
                time: Times::During(span),
                ..Query::default()
            };
            ReadQuery::first(query, rows)
        };
        if store.read(&first(unjudged, 1))?.counted()? < rule.threshold {
            return Ok(Look::saw(Vec::new()));
        }
        let mut unread = None;
        let recent = since(now).filter(|_| r.watch.looked() >= now.saturating_sub(rule.window));
        let newest = match recent {
            None => None,
            Some(span) => {
                let newest = store.read(&first(span, 1).newest_first())?;
                Some((newest.counted()?, newest.rows))
            }
        };
        let reached = match (recent, newest) {
            (Some(recent), Some((count, newest))) if count >= rule.threshold => {
                let first = store.read(&first(recent, 1).rows_only())?;
                let time = |rows: &[crate::ports::EventView], other| rows.first().and_then(|r| r.ts).unwrap_or(other);
                vec![(count, TimeSpan::holding(time(&first.rows, recent.from()), time(&newest, now)))]
            }
            _ => {
                let mut times: Vec<i64> = Vec::new();
                let mut next = first(unjudged, MAX_PAGE_ROWS).newest_first().rows_only();
                let whole = loop {
                    let more = store.read(&next)?;
                    times.extend(more.rows.iter().filter_map(|r| r.ts));
                    match more.rows.last() {
                        Some(last) if more.rows.len() == MAX_PAGE_ROWS => next = next.after(last.key()),
                        _ => break true,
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
                    count: 1,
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

    /// Asks for the recent lines of each log that has new ones, and takes in which programs they are from.
    fn hear(
        &mut self,
        store: &(impl LivePorts + ?Sized),
        sources: &[SourceInfo],
        group_by: &[String],
        window: i64,
        moment: Moment,
    ) -> Result<()> {
        let (logs, asked) = self.arrivals.logs.go_on(sources, window);
        let mut answers = Vec::new();
        for (log, from) in asked {
            let Question { span, sources } = logs.question(&log, Some(from), sources);
            // per-item: one question for each log that was written to; the times of two logs say nothing of each other.
            let query = Query {
                time: Times::During(span),
                sources,
                group_by: group_by.to_vec(),
                ..Query::default()
            };
            let reply = store.timeline_lanes(&LanesRequest::first(query, LaneOrder::FirstSeen, MAX_LANES)?)?;
            // A part of the lines would make the others silent.
            match reply.counted {
                Counted::Exact => {}
                Counted::Counting { looked, of } => {
                    return Err(StoreError::Busy(format!("{looked} of {of} events are counted")).into());
                }
                Counted::NotKnown(why) => return Err(StoreError::Busy(why.into()).into()),
            }
            let lines = reply.lanes.result().iter().map(|l| Lines {
                who: l.key.as_str().to_string(),
                last: l.last,
                total: l.total as usize,
            });
            answers.push(Answer {
                programs: lines.collect(),
                left_out: reply.all.saturating_sub(reply.lanes.result().len() as u64) as usize,
                log,
            });
        }
        self.arrivals.take(moment, group_by, logs, answers);
        Ok(())
    }

    /// The instances that no line came from for too long now, each once until one comes again.
    fn silences(&mut self, rules: &LiveRules, moment: Moment) -> Vec<Finding<LiveAlert>> {
        let time = moment.steady;
        let mut findings = Vec::new();
        let (watched, unwatched) = self.arrivals.numbers();
        // Said once, and again only after the instances were few enough in between.
        if unwatched > 0 && !self.crowded {
            let span = TimeSpan::holding(moment.wall, moment.wall);
            findings.push(Finding {
                kind: UNWATCHED,
                who: None,
                at: time,
                span: TimeSpan::holding(time, time),
                late: true,
                pause: rules.cooldown,
                muted: self.muted(UNWATCHED, None),
                what: LiveAlert {
                    id: alert_id(UNWATCHED, None, span, rules.cooldown),
                    count: 1,
                    kind: UNWATCHED.into(),
                    rule: None,
                    instance: None,
                    severity: kind_severity(AnomalyKind::Silence),
                    span,
                    message: format!("Too many instances to watch for silence: {watched} are watched, {unwatched} are not"),
                    evidence_query: Query::default(),
                },
            });
        }
        self.crowded = unwatched > 0;
        let kind = crate::workspace::kind_name(AnomalyKind::Silence);
        for Silent { who, at, quiet, last } in self.arrivals.silent(time, rules.silence_after) {
            findings.push(Finding {
                kind,
                who: Some(who.clone()),
                at,
                span: TimeSpan::holding(at, at),
                late: true,
                pause: rules.cooldown,
                muted: self.muted(kind, Some(&who)),
                what: LiveAlert {
                    id: alert_id(kind, Some(&who), TimeSpan::holding(last, last), rules.cooldown),
                    count: 1,
                    kind: kind.into(),
                    rule: None,
                    instance: Some(who.clone()),
                    severity: kind_severity(AnomalyKind::Silence),
                    span: TimeSpan::holding(last, last),
                    message: format!("Debrief has received no line from {who} for {}", fmt_duration(quiet)),
                    evidence_query: Query {
                        time: Times::During(TimeSpan::holding(last.saturating_sub(rules.window), last)),
                        groups: vec![who],
                        ..Query::default()
                    },
                },
            });
        }
        findings
    }

    /// What the detectors find in the recent window, and in those before it in which something happened since they last looked.
    fn detect(&self, store: &(impl LivePorts + ?Sized), rules: &LiveRules, now: i64) -> Result<Look<LiveAlert>> {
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
        let mut findings = Vec::new();
        for (i, window) in windows.into_iter().enumerate() {
            if i > 0 && events_in(store, TimeSpan::holding(window.from().max(after), window.last()), vec![])? == 0 {
                continue;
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
                .into_result()
                .into_iter()
                .filter(|a| !others.contains(&a.kind) && rules.kinds.contains(&a.kind));
            findings.extend(found.map(|a| self.finding(a, rules.cooldown)));
        }
        let unread = match reach.beyond.filter(|_| missed) {
            Some(span) if events_in(store, span, vec![])? > 0 => Some(span),
            _ => None,
        };
        Ok(Look::Saw { findings, unread })
    }

    /// Which programs ended or fell silent since the last look (see [`endings`]). `sources` are those of the store.
    fn look_at_endings(&self, store: &(impl LivePorts + ?Sized), rules: &LiveRules, sources: &[SourceInfo], now: i64) -> Result<Ended> {
        let mut next = self.endings.clone();
        let reach = rules.window.saturating_add(SAME_END);
        let asked = next.go_on(sources, reach);
        if !rules.kinds.contains(&AnomalyKind::Crash) && !rules.kinds.contains(&AnomalyKind::PossibleCrash) {
            next.begin(next.logs.clone());
            return Ok((next, vec![]));
        }
        let named = |w: LastWords| match sources.iter().find(|s| s.id == w.source.0) {
            Some(s) => Ok((End::of(&w, &log_of(s), s.offset_ms), w)),
            None => Err(anyhow!("the store read a log again in the meantime")),
        };
        let mut found = Vec::new();
        for (log, from) in &asked {
            let question = next.logs.question(log, Some(*from), sources);
            // per-item: one question for each log that was written to; the times of two logs say nothing of each other.
            found.extend(last_words(store, question, vec![])?);
        }
        next.take(now, &asked, found.into_iter().map(named).collect::<Result<_>>()?);
        for (end, w) in next.falling_silent(&self.arrivals, now) {
            // per-item: an instance falls silent once. How long it was ever silent before, only its whole log knows.
            let whole = last_words(store, next.logs.question(&end.log, None, sources), vec![w.instance])?;
            let mut whole: BTreeMap<End, LastWords> = whole.into_iter().map(named).collect::<Result<_>>()?;
            let words = whole.remove(&end);
            next.answer(end, words);
        }
        let told = next.judge(&self.arrivals, now);
        Ok((next, told))
    }

    /// Puts into the report which programs ended. Nothing holds it back but a mute.
    fn tell_endings(&self, told: Vec<Told>, rules: &LiveRules, report: &mut TailReport) {
        let today = wall_ms();
        for Told { newest, first, count } in told {
            let found = newest
                .finding(i64::MAX, |ts| clock_of(ts, today))
                .filter(|a| rules.kinds.contains(&a.kind));
            let Some(mut found) = found else { continue };
            found.span = TimeSpan::holding(first, newest.at);
            let told = self.finding(found, NO_PAUSE);
            if !told.muted {
                report.alerts.push(LiveAlert { count, ..told.what });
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
                count: 1,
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
