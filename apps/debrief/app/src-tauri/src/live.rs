//! Live tail in the shell: the `notify` adapter for the engine's watcher port
//! ([`WatcherFactory`]), each window's running session, and the live tail
//! commands. The watcher coalesces changes; the store reads what was appended
//! (`Ingest::append_tail`: new segments, the full-text index follows); this
//! module wires it to the OS, the owning window and the background task registry.
//! Alerts and the per-file tail status come from the window's [`LiveSession`] over the store's ports; an event held back
//! at the end of a file (plain text events may continue on the next lines) is written by a follow-up refresh once the
//! file has been idle for `TailOptions::carry_flush_ms`.

use crate::app::App;
use crate::background::{BackgroundTasks, TaskKind, TaskSpec};
use crate::notify::{notify, NotificationKind};
use crate::windows::{emit_to_window, CurrentWindow, WindowState, Windows};
use crate::{CmdError, CmdResult};
use debrief_core::live::LiveSession;
use debrief_core::workspace::{
    AlertTarget, FileWatcher, LiveTail, StopToken, TailOptions, TailReport, TailStatus, WatchMode, WatchPreference, WatchSettings,
    WatchSignal, WatchSink, WatcherFactory,
};
use notify_debouncer_mini::notify;
use paddock_jobs::{Answer, SingleFlight};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

/// Event telling a window that live tail changed its workspace.
pub(crate) const CHANGED_EVENT: &str = "debrief://workspace-changed";
/// Event carrying one [`debrief_core::workspace::LiveAlert`].
pub(crate) const ALERT_EVENT: &str = "debrief://live-alert";
/// Event telling a window that its live tail was stopped from outside (the tray).
pub(crate) const STOPPED_EVENT: &str = "debrief://live-stopped";
/// Polling interval when none is given.
const DEFAULT_POLL_MS: u64 = 2_000;
/// Change events reach the UI at most about four times per second.
const MIN_EVENT_INTERVAL_MS: u64 = 250;

/// Polling interval accepted (ms); others are clamped into it.
const POLL_RANGE: std::ops::RangeInclusive<u64> = 100..=600_000;

/// Options of `set_live` (all optional; camelCase on the wire).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct LiveOptions {
    /// auto (events, polling for network paths and after errors) | events | polling.
    pub watch: WatchPreference,
    pub poll_interval_ms: Option<u64>,
    #[serde(flatten)]
    pub tail: TailOptions,
}

impl LiveOptions {
    /// The options in effect: defaults filled in and every value clamped to its range.
    pub(crate) fn resolved(self) -> LiveOptions {
        LiveOptions {
            watch: self.watch,
            poll_interval_ms: Some(
                self.poll_interval_ms
                    .unwrap_or(DEFAULT_POLL_MS)
                    .clamp(*POLL_RANGE.start(), *POLL_RANGE.end()),
            ),
            tail: self.tail.clamped(),
        }
    }
}

/// Reply of `live_state`: whether the window's live tail runs, and its options.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveState {
    pub enabled: bool,
    pub options: LiveOptions,
}

/// A window's running live session, if any, and the options it was last started with.
#[derive(Default)]
pub(crate) struct LiveSlot {
    running: Mutex<Option<LiveTail>>,
    options: Mutex<Option<LiveOptions>>,
    /// Alert state, mutes and file rates; outlives stopping and starting live tail.
    session: Mutex<LiveSession>,
    /// A refresh left an event held back: ask again once the file is idle.
    flush_wanted: AtomicBool,
    /// Files whose change wasn't read, because no store worker started while an update was about to be installed. The next refresh reads them.
    missed: Mutex<BTreeSet<PathBuf>>,
    /// The single-flight guard of the follow-up refresh that waits for the idle time (Debrief's instance of Dyno ADR 0034, decision 3).
    /// The loop is per window and a stop is per session: a session that stops while the loop waits must not take a newer session's request
    /// with it. So a request carries its session, the newest one is kept, and the loop hands over to it, or ends, under the guard's lock.
    flush: SingleFlight<StopToken>,
    /// The annotators' pending cursor (first new event since they last ran) and when they last ran.
    /// Held for a whole refresh: two refreshes at once (the watcher, the follow-up flush, a manual one) would leave
    /// `flush_wanted` with the answer of whichever finished first, and a held event could wait for nothing.
    refreshing: Mutex<()>,
    annotating: Mutex<(Option<debrief_core::plugin::annotate::RecordCursor>, Option<std::time::Instant>)>,
    /// What refreshes said the user should know (the store's notices), posted by the refresh's caller.
    notices: Mutex<Vec<String>>,
    /// A refresh found the events' time order incomplete: the refresh's caller starts the ordering job.
    order_wanted: AtomicBool,
}

impl LiveSlot {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<LiveTail>> {
        crate::sync::lock(&self.running)
    }

    fn options(&self) -> std::sync::MutexGuard<'_, Option<LiveOptions>> {
        crate::sync::lock(&self.options)
    }

    fn session(&self) -> std::sync::MutexGuard<'_, LiveSession> {
        crate::sync::lock(&self.session)
    }

    /// Whether live tail runs and the options in effect (defaults until it was first started).
    pub(crate) fn state(&self) -> LiveState {
        LiveState {
            enabled: self.lock().is_some(),
            options: self.options().clone().unwrap_or_else(|| LiveOptions::default().resolved()),
        }
    }

    #[cfg(test)]
    pub(crate) fn is_running(&self) -> bool {
        self.lock().is_some()
    }
}

/// Id of a window's live tail in the background task registry.
pub(crate) fn task_id(label: &str) -> String {
    format!("live:{label}")
}

/// `notify` watchers behind the engine's port.
struct NotifyFactory;

struct Notified<W>(W);

impl<W: notify::Watcher + Send> FileWatcher for Notified<W> {
    fn watch(&mut self, path: &Path, recursive: bool) -> anyhow::Result<()> {
        let mode = if recursive {
            notify::RecursiveMode::Recursive
        } else {
            notify::RecursiveMode::NonRecursive
        };
        self.0.watch(path, mode).map_err(anyhow::Error::from)
    }
}

/// What a result of `notify` means for the live tail; `None` for what changes nothing.
fn signal_of(res: notify::Result<notify::Event>) -> Option<WatchSignal> {
    match res {
        // No path: the system lost changes, and this can come on an event of any kind.
        Ok(ev) if ev.need_rescan() => {
            log_watcher("Changes lost", std::time::Instant::now());
            Some(WatchSignal::Everything)
        }
        // Opening or reading a file changes nothing.
        Ok(ev) if matches!(ev.kind, notify::EventKind::Access(_)) => None,
        Ok(ev) => Some(WatchSignal::Paths(ev.paths)),
        Err(e) => {
            log_watcher_error(&e, std::time::Instant::now());
            Some(WatchSignal::Error(e.to_string()))
        }
    }
}

impl WatcherFactory for NotifyFactory {
    fn create(&self, mode: WatchMode, poll: Duration, sink: WatchSink) -> anyhow::Result<Box<dyn FileWatcher>> {
        let handler = move |res| {
            if let Some(signal) = signal_of(res) {
                sink(signal);
            }
        };
        Ok(match mode {
            WatchMode::Polling => Box::new(Notified(notify::PollWatcher::new(
                handler,
                notify::Config::default().with_poll_interval(poll),
            )?)),
            WatchMode::Events | WatchMode::Off => Box::new(Notified(notify::recommended_watcher(handler)?)),
        })
    }
}

/// File watcher errors are logged at most once per this interval (a broken watcher reports continuously).
const WATCHER_ERROR_INTERVAL: Duration = Duration::from_secs(10);

/// Logs a file watcher error: its kind only (the message may name paths). Returns whether it logged.
fn log_watcher_error(e: &notify::Error, now: std::time::Instant) -> bool {
    let kind = match &e.kind {
        notify::ErrorKind::Io(io) => format!("Io({:?})", io.kind()),
        other => format!("{other:?}").chars().take(80).collect(),
    };
    log_watcher(&kind, now)
}

/// Logs a problem of the file watcher, throttled, with how many were left out since the last entry. Returns whether it logged.
fn log_watcher(kind: &str, now: std::time::Instant) -> bool {
    static LAST: std::sync::Mutex<(Option<std::time::Instant>, u64)> = std::sync::Mutex::new((None, 0));
    let mut last = crate::sync::lock(&LAST);
    if last.0.is_some_and(|t| now.duration_since(t) < WATCHER_ERROR_INTERVAL) {
        last.1 += 1;
        return false;
    }
    let suppressed = std::mem::take(&mut last.1);
    last.0 = Some(now);
    drop(last);
    log::warn!(ErrorKind = kind, Suppressed = suppressed; "File watcher error; live tail looks at every watched folder");
    true
}

/// Watcher settings from the user's debounce setting and the request.
fn watch_settings(debounce: Duration, options: &LiveOptions) -> WatchSettings {
    let debounce = debounce.as_millis().clamp(1, 10_000) as u64;
    WatchSettings {
        preference: options.watch,
        poll_interval_ms: options
            .poll_interval_ms
            .unwrap_or(DEFAULT_POLL_MS)
            .clamp(*POLL_RANGE.start(), *POLL_RANGE.end()),
        quiet_ms: debounce.min(100),
        max_delay_ms: debounce,
        min_interval_ms: debounce.max(MIN_EVENT_INTERVAL_MS),
        tick_ms: 1_000,
    }
}

/// Tells the owning window what a refresh changed, and raises its alerts
/// (also as a desktop notification while the window is hidden or minimised).
pub(crate) fn emit_report(app: &App, label: &str, report: &TailReport) {
    if report.is_empty() {
        return;
    }
    emit_to_window(app, label, CHANGED_EVENT, report);
    if report.alerts.is_empty() {
        return;
    }
    let mut news = 0;
    for alert in &report.alerts {
        log::info!(Kind = alert.kind.as_str(), Count = alert.count; "Live alert");
        emit_to_window(app, label, ALERT_EVENT, alert);
        let posted = crate::notification_centre::post(app, Some(label), alert_notice(alert), None);
        news += usize::from(!posted.silent && !alert.quiet);
    }
    let body = match news {
        // Each of them only counts in a message that nobody has read yet.
        0 => return,
        1 => "A live tail alert was raised. Open Debrief to see it.".to_string(),
        n => format!("{n} live tail alerts were raised. Open Debrief to see them."),
    };
    let label = label.to_string();
    let seen = app.desk().look(&label).is_some_and(|w| w.visible && !w.minimized);
    notify(app, NotificationKind::LiveAlert, seen, "Debrief live alert", &body);
}

/// A live alert as a notification-centre message: repeats of the same kind on the same instance (or rule)
/// merge into one with a count. (Muted alerts never get here; the OS notification is raised below.)
pub(crate) fn alert_notice(alert: &debrief_core::workspace::LiveAlert) -> crate::notification_centre::centre::NewNotice {
    use crate::notification_centre::centre::{NewNotice, NoticeAction, NoticeScope, NoticeSeverity, NoticeSource};
    let what = match alert.kind.as_str() {
        "errorSpike" => "Error spike".to_string(),
        "silence" => "Silence".into(),
        debrief_core::workspace::UNWATCHED => "Not all instances are watched".into(),
        "crash" => "Crash".into(),
        "possibleCrash" => "Possible crash".into(),
        "slowOutlier" => "Slow outlier".into(),
        "rateChange" => "Rate change".into(),
        "memoryGrowth" => "Memory growth".into(),
        "rule" => alert.rule.clone().unwrap_or_else(|| "Alert rule".into()),
        other => other.to_string(),
    };
    let who = alert.rule.clone().or_else(|| alert.instance.clone()).unwrap_or_default();
    let title = match &alert.instance {
        Some(i) if !i.is_empty() => format!("{what} on {i}"),
        _ => what,
    };
    let severity = match alert.severity {
        debrief_core::api::Severity::Critical => NoticeSeverity::Error,
        debrief_core::api::Severity::Warning => NoticeSeverity::Warning,
        debrief_core::api::Severity::Info => NoticeSeverity::Info,
    };
    let cause = format!("live:{}:{who}", alert.kind);
    let notice = NewNotice::new(cause, NoticeSource::LiveAlert, severity, title, NoticeScope::Project)
        .body(alert.message.clone())
        .primary(NoticeAction::ShowAlert {
            alert_id: alert.id.clone(),
        });
    match alert.kind.as_str() {
        // No pause holds these back, and a program can be in a restart loop.
        "crash" | "possibleCrash" => notice.counted(alert.count, alert.span.from()),
        _ => notice,
    }
}

/// Turns a window's live tail on (replacing a running session) or off;
/// returns how many folders are watched. Never waits for a batch in flight: stopping a session only
/// sets its stop token (see [`LiveTail`]), and the workspace is touched without holding the session lock.
pub(crate) fn set(app: &App, state: &Arc<WindowState>, enabled: bool, options: LiveOptions) -> CmdResult<usize> {
    let label = state.label().to_string();
    // Stops the previous session; its batch in flight, if any, sees the stop token and applies nothing.
    let previous = state.live.lock().take();
    drop(previous);
    if !enabled {
        let tasks = app.state::<BackgroundTasks>();
        tasks.remove(&task_id(&label));
        return Ok(0);
    }
    let options = options.resolved();
    *state.live.options() = Some(options.clone());
    // The opened roots, as the store remembers them for refresh.
    let store = state.engine.store()?;
    // Alerts count the events newer than the store's newest one from now on.
    if let Err(e) = state.live.session().start(&*store) {
        log::warn!("live alerts could not start: {e}");
    }
    let saved = store
        .save_project(&debrief_core::package::ProjectManifest::default())
        .map_err(CmdError::from)?;
    let roots: Vec<PathBuf> = saved
        .roots
        .iter()
        .map(|r| PathBuf::from(r.split(debrief_core::archive::ENTRY_SEPARATOR).next().unwrap_or(r)))
        .collect();
    let settings = watch_settings(crate::settings::live_tail_debounce(app), &options);
    let handle = app.clone();
    // Weak: the session lives inside the window state and must not keep it alive.
    let weak: Weak<WindowState> = Arc::downgrade(state);
    let owner = label.clone();
    let stop = StopToken::default();
    let batch_stop = stop.clone();
    let live = LiveTail::start_with(
        &roots,
        settings,
        Arc::new(NotifyFactory),
        Box::new(move |paths| {
            if batch_stop.is_stopped() {
                return;
            }
            let Some(state) = weak.upgrade() else { return };
            if let Some(report) = apply_unless_stopped(&state, &paths, &batch_stop) {
                emit_report(&handle, &owner, &report);
            }
            post_notices(&handle, &owner, &state);
            if state.live.flush_wanted.load(Ordering::SeqCst) {
                schedule_flush(&handle, &weak, &owner, &batch_stop);
            }
            release_off_worker(state);
        }),
        // Paths stay out of the logs; the reason is enough to diagnose.
        Box::new(|_root, why| log::warn!(Reason = why; "Live tail falls back to polling")),
        stop,
    );
    let watched = live.roots().iter().filter(|r| r.mode != WatchMode::Off).count();
    let polling = live.roots().iter().filter(|r| r.mode == WatchMode::Polling).count();
    let replaced = state.live.lock().replace(live);
    drop(replaced);
    register_task(app, &label);
    log::info!(Watched = watched as u64, Polling = polling as u64; "Live tail on");
    Ok(watched)
}

/// Lists the window's live tail as background work that the tray can stop.
fn register_task(app: &App, label: &str) {
    let tasks = app.state::<BackgroundTasks>();
    let title = app.state::<Windows>().get(label).map(|w| w.title()).unwrap_or_default();
    let spec = TaskSpec {
        id: task_id(label),
        label: if title.is_empty() {
            "Live tail".into()
        } else {
            format!("Live tail — {title}")
        },
        kind: TaskKind::LiveTail,
        window: Some(label.to_string()),
    };
    let handle = app.clone();
    let owner = label.to_string();
    let stop = Arc::new(move || {
        stop(&handle, &owner);
        Ok(())
    });
    if let Err(e) = tasks.register(spec, Some(stop)) {
        log::warn!("could not list live tail as background work: {e:#}");
    }
}

/// Stops a window's live tail from outside its UI and tells the window.
pub(crate) fn stop(app: &App, label: &str) {
    if let Some(state) = app.state::<Windows>().get(label) {
        *state.live.lock() = None;
        log::info!("Live tail stopped from the tray");
    }
    emit_to_window(app, label, STOPPED_EVENT, ());
}

/// Posts what refreshes said the user should know as messages, each once (a refresh repeats it while it holds), and starts
/// the ordering job when a refresh found the time order incomplete (at most one per window).
fn post_notices(app: &App, label: &str, state: &WindowState) {
    use crate::notification_centre::centre::{NewNotice, NoticeScope, NoticeSeverity, NoticeSource};
    let notices = std::mem::take(&mut *crate::sync::lock(&state.live.notices));
    let mut unique: Vec<String> = Vec::new();
    for n in notices {
        if !unique.contains(&n) {
            unique.push(n);
        }
    }
    for text in unique {
        let notice = NewNotice::new(
            format!("live:notice:{text}"),
            NoticeSource::Workspace,
            NoticeSeverity::Warning,
            "Live follow needs attention",
            NoticeScope::Project,
        )
        .body(text)
        .once();
        crate::notification_centre::post(app, Some(label), notice, None);
    }
    if state.live.order_wanted.swap(false, Ordering::SeqCst) {
        match crate::windows::CurrentWindow::of(app, label) {
            Ok(win) => crate::store_pane::order_events_if_incomplete(app, &win),
            Err(e) => log::warn!("the ordering job could not start: {}", e.message),
        }
    }
}

/// [`apply_changes`] unless the session stopped. `None`: stopped, nothing applied.
fn apply_unless_stopped(state: &WindowState, paths: &[PathBuf], stop: &StopToken) -> Option<TailReport> {
    if stop.is_stopped() {
        return None;
    }
    Some(apply_changes(state, paths))
}

/// Lets go of the window state from the live tail worker: when the window closed meanwhile, this is the
/// last reference, and the workspace is dropped on a thread of its own rather than on the worker.
fn release_off_worker(state: Arc<WindowState>) {
    if Arc::strong_count(&state) > 1 {
        return;
    }
    // If no thread can start, the state is dropped here (dropping a session never blocks).
    let _ = std::thread::Builder::new()
        .name("debrief-window-drop".into())
        .spawn(move || drop(state));
}

/// The engine-side tail options in effect for a window.
fn tail_options(state: &WindowState) -> TailOptions {
    state
        .live
        .options()
        .clone()
        .unwrap_or_else(|| LiveOptions::default().resolved())
        .tail
}

/// Reads what was appended to `paths` (the store writes new segments) and evaluates the live alerts; a failure is
/// logged and reported as no change.
pub(crate) fn apply_changes(state: &WindowState, paths: &[PathBuf]) -> TailReport {
    apply_changes_at(state, paths, std::time::Instant::now())
}

/// [`apply_changes`] at the moment `now`, which decides whether the annotators may run again.
fn apply_changes_at(state: &WindowState, paths: &[PathBuf], now: std::time::Instant) -> TailReport {
    let _one_at_a_time = crate::sync::lock(&state.live.refreshing);
    let options = tail_options(state);
    let mut missed = crate::sync::lock(&state.live.missed);
    let with_missed: Vec<PathBuf>;
    let paths = if missed.is_empty() {
        paths
    } else {
        with_missed = missed
            .iter()
            .cloned()
            .chain(paths.iter().cloned())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        &with_missed
    };
    let since = debrief_ipc::gate::now();
    let store = state.engine.store();
    if matches!(&store, Err(e) if e.code == crate::ErrorCode::Cancelled) {
        log::info!("Live tail stopped: this window was closed");
        return TailReport::default();
    }
    let done = store.map_err(|e| e.message).and_then(|store| {
        let appended = store.append_tail(paths).map_err(|e| {
            let why = e.to_string();
            state.live.session().could_not_read(&why);
            why
        })?;
        // E.g. the new events could not be put in time order: the store marked it and the ordering job repairs it.
        crate::sync::lock(&state.live.notices).extend(appended.notices.iter().cloned());
        if appended.order_incomplete {
            state.live.order_wanted.store(true, Ordering::SeqCst);
        }
        let (report, waits) = {
            let mut session = state.live.session();
            (session.after_refresh(&*store, &appended, &options), session.waits())
        };
        log_not_judged(&report.not_judged);
        let annotating_later = {
            let mut a = crate::sync::lock(&state.live.annotating);
            let (pending, last) = &mut *a;
            crate::engine::annotate::after_tail(state, &*store, pending, last, appended.first_new, now)
        };
        // Held events, throttled annotators and programs that may fall silent are all picked up by asking again after the wait.
        state
            .live
            .flush_wanted
            .store(!appended.held.is_empty() || annotating_later || waits, Ordering::SeqCst);
        Ok(report)
    });
    match done {
        Ok(report) => {
            missed.clear();
            report
        }
        Err(e) => {
            if since.was_shut() {
                // Debrief may stay, and these files may never change again.
                missed.extend(paths.iter().cloned());
                state.live.flush_wanted.store(true, Ordering::SeqCst);
            }
            log::warn!(Files = paths.len() as u64; "Live tail refresh failed: {}", crate::activity::privacy::redact(&e));
            TailReport::default()
        }
    }
}

/// Logs each alarm that could not look. The reason comes from the store and can name files and quote log lines.
fn log_not_judged(alarms: &[debrief_core::workspace::NotJudged]) {
    for alarm in alarms {
        log::warn!("Live alerts: {}", crate::activity::privacy::redact(&alarm.to_string()));
    }
}

/// After `carry_flush_ms` (the tail option) asks the store again, with no paths, for the events it held back at the end of idle files
/// (once per wait, however many refreshes asked); repeats while it still holds some. Ends when the session of the newest request stops.
fn schedule_flush(app: &App, state: &Weak<WindowState>, label: &str, stop: &StopToken) {
    let Some(strong) = state.upgrade() else { return };
    if strong.live.flush.ask(stop.clone()) != Answer::Start {
        return;
    }
    let first = stop.clone();
    let (app, weak, label) = (app.clone(), state.clone(), label.to_string());
    let spawned = std::thread::Builder::new()
        .name("debrief-live-flush".into())
        .spawn(move || flush_loop(&app, &weak, &label, first, &|wait| std::thread::sleep(wait)));
    if let Err(e) = spawned {
        // Nothing serves the request: the next refresh that wants a follow-up asks again.
        strong.live.flush.abandon();
        log::warn!("could not schedule the follow-up live refresh: {e}");
    }
}

/// The follow-up loop of [`schedule_flush`] for the session `first`: `wait` waits for the idle time (tests run it on their own thread and
/// ask in it).
fn flush_loop(app: &App, state: &Weak<WindowState>, label: &str, first: StopToken, wait: &dyn Fn(Duration)) {
    let mut stop = first;
    loop {
        let Some(win) = state.upgrade() else { return };
        let idle = Duration::from_millis(tail_options(&win).carry_flush_ms);
        drop(win);
        wait(idle + Duration::from_millis(100));
        let Some(win) = state.upgrade() else { return };
        // A session that stopped while the loop waited hands over to the newest request's session, or the loop ends.
        while stop.is_stopped() {
            match win.live.flush.end() {
                Some(newer) => stop = newer,
                None => return,
            }
        }
        if let Some(report) = apply_unless_stopped(&win, &[], &stop) {
            emit_report(app, label, &report);
        }
        post_notices(app, label, &win);
        // Read under the lock a request asks under, so a request that came after the refresh is seen here or starts a loop of its own.
        let wanted = &win.live.flush_wanted;
        match win.live.flush.end_with(|_, _| wanted.load(Ordering::SeqCst).then(|| stop.clone())) {
            Some(next) => stop = next,
            None => return,
        }
    }
}

/// Per-file live tail state (offset, size, lines/s, rotation...) and totals,
/// with how each file is watched.
pub async fn tail_status(state: CurrentWindow) -> CmdResult<TailStatus> {
    let win = state.arc().clone();
    crate::engine::with_store(&state, move |s| {
        let running = win.live.lock();
        let mode_of = |p: &Path| running.as_ref().map_or(WatchMode::Off, |l| l.mode_of(p));
        win.live.session().status(s, mode_of)
    })
    .await
}

/// Whether the calling window's live tail runs, and the options in effect
/// (as last given to `set_live`, with defaults filled in and values clamped).
/// The UI restores its live controls from it (e.g. after a webview reload).
pub async fn live_state(state: CurrentWindow) -> LiveState {
    state.live.state()
}

/// Mutes the calling window's live alerts of one kind or rule until
/// `untilMs` (wall clock, at most a day ahead); they are not raised meanwhile.
pub async fn mute_alerts(state: CurrentWindow, target: AlertTarget, until_ms: i64) -> CmdResult<()> {
    state
        .live
        .session()
        .mute(target, until_ms)
        .map_err(|e| CmdError::invalid(e.to_string()))
}

/// Lifts a mute set with `mute_alerts`.
pub async fn unmute_alerts(state: CurrentWindow, target: AlertTarget) -> CmdResult<()> {
    state.live.session().unmute(&target);
    Ok(())
}

/// Opens files and folders for live tail. With `startAtEnd` only the lines written from now on are read (files that
/// cannot be followed from the middle, such as archives and JSON documents, are read in full).
pub async fn open_paths_live(app: App, state: CurrentWindow, paths: Vec<String>, start_at_end: Option<bool>) -> CmdResult<u64> {
    let paths: Vec<String> = crate::workspace_commands::open_request(&app, state.label(), paths)?
        .into_iter()
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let (recorder, recorded) = (app.clone(), paths.clone());
    let at_end = start_at_end.unwrap_or(false);
    // An import job does the opening and the command returns its id at once.
    crate::workspace_commands::start_open_at(&app, &state, paths, at_end, move |summary| {
        log::info!(Sources = summary.sources.len() as u64, StartAtEnd = at_end; "Workspace opened for live tail");
        crate::recent::opened_files(&recorder, &recorded);
    })
}

#[cfg(test)]
mod tests {
    /// A loaded CI runner can stall these tests for many seconds: the bound only turns a hang into a message.
    const LOADED_CI: Duration = Duration::from_secs(90);

    use super::*;
    use crate::test_support::Json as _;
    use crate::test_support::Now as _;
    use debrief_core::time_span::TimeSpan;

    #[test]
    fn the_log_names_an_alarm_that_cannot_look_without_what_the_error_quotes() {
        let why = "could not read: login of jane.doe@example.com failed, password=Sommer2026".to_string();
        let what = "the live detectors".to_string();
        let _log = crate::activity::test_capture();
        log_not_judged(&[debrief_core::workspace::NotJudged::Began { what, why }]);
        let logged = crate::activity::captured();
        let text = &logged
            .iter()
            .find(|c| c.message.starts_with("Live alerts"))
            .expect("it is logged")
            .message;
        assert!(
            text.starts_with("Live alerts: the live detectors can't look at the events: could not read"),
            "{text}"
        );
        assert!(!text.contains("jane.doe") && !text.contains("Sommer2026"), "{text}");
    }

    #[test]
    fn lost_changes_ask_for_a_look_at_everything() {
        use notify::event::{AccessKind, Event, EventKind, Flag};
        for kind in [EventKind::Other, EventKind::Access(AccessKind::Any)] {
            let lost = Event::new(kind).set_flag(Flag::Rescan);
            assert_eq!(signal_of(Ok(lost)), Some(WatchSignal::Everything), "{kind:?}");
        }
        let named = |kind| Event::new(kind).add_path("a.log".into());
        assert_eq!(signal_of(Ok(named(EventKind::Any))), Some(WatchSignal::Paths(vec!["a.log".into()])));
        assert_eq!(signal_of(Ok(named(EventKind::Access(AccessKind::Any)))), None);
        assert!(matches!(
            signal_of(Err(notify::Error::generic("gone"))),
            Some(WatchSignal::Error(_))
        ));
    }

    #[test]
    fn options_and_settings() {
        let o: LiveOptions = serde_json::from_value(serde_json::json!({
            "watch": "polling",
            "pollIntervalMs": 5,
            "deletedFiles": "drop",
            "carryFlushMs": 50
        }))
        .unwrap();
        assert_eq!(o.watch, WatchPreference::Polling);
        assert_eq!(o.tail.carry_flush_ms, 50);
        let s = watch_settings(Duration::from_millis(750), &o);
        assert_eq!(
            (s.poll_interval_ms, s.quiet_ms, s.max_delay_ms, s.min_interval_ms),
            (100, 100, 750, 750)
        );
        let s = watch_settings(Duration::from_millis(100), &LiveOptions::default());
        assert_eq!(
            (s.poll_interval_ms, s.max_delay_ms, s.min_interval_ms),
            (DEFAULT_POLL_MS, 100, MIN_EVENT_INTERVAL_MS)
        );
    }

    #[test]
    fn notify_factory_creates_both_kinds() {
        let scratch = tempfile::tempdir().unwrap();
        let dir = scratch.path().to_path_buf();
        let sink: WatchSink = Arc::new(|_| {});
        for mode in [WatchMode::Events, WatchMode::Polling] {
            let mut w = NotifyFactory.create(mode, Duration::from_millis(100), sink.clone()).unwrap();
            w.watch(&dir, false).unwrap();
        }
    }

    use crate::test_support::{block, main_window, test_app, window, TempDir};
    use crate::workspace_commands::{open_paths, set_live, workspace_summary};
    use std::sync::Mutex as StdMutex;

    /// An app whose `label` window has `dir` opened.
    fn opened(app: &App, label: &str, dir: &Path) -> CurrentWindow {
        let win = CurrentWindow::of(app.handle(), label).unwrap();
        crate::paths::allow_under(app.handle(), label, dir);
        crate::test_support::finished(
            app,
            block(open_paths(
                app.handle().clone(),
                win.clone(),
                vec![dir.to_string_lossy().into_owned()],
            )),
        )
        .unwrap()
        .json();
        win
    }

    #[test]
    fn live_tail_per_window() {
        let dir = TempDir::new("live");
        std::fs::write(dir.0.join("a.log"), "2026-10-14 10:00:00 INFO first\n").unwrap();
        let app = test_app(None);
        let st = || main_window(&app);
        opened(&app, "main", &dir.0);
        assert_eq!(block(set_live(app.handle().clone(), st(), true, None)).unwrap(), 1);
        assert!(st().live.is_running());
        // Listed as background work for this window.
        let tasks = app.state::<BackgroundTasks>().list();
        assert_eq!((tasks[0].id.as_str(), tasks[0].window.as_deref()), ("live:main", Some("main")));
        std::fs::write(
            dir.0.join("a.log"),
            "2026-10-14 10:00:00 INFO first\n2026-10-14 10:00:01 INFO second\n",
        )
        .unwrap();
        let report = apply_changes(&st(), &[dir.0.join("a.log")]);
        // The running watcher may pick the change up first; then this refresh finds nothing new.
        assert!([1, 0].contains(&report.appended), "{report:?}");
        emit_report(app.handle(), "main", &report);
        emit_report(app.handle(), "main", &TailReport::default());
        paddock_testkit::wait_until_within("the second event to reach the store", LOADED_CI, || {
            crate::test_support::store_summary(&st()).total >= 2
        });
        assert_eq!(block(workspace_summary(st())).unwrap().json()["total"], 2);
        // The store lists the followed file with where it was last read; the session's watcher mode is shown.
        let status = block(tail_status(st())).unwrap();
        assert_eq!(status.files.len(), 1);
        assert_eq!((status.files[0].name.as_str(), status.totals.files), ("a.log", 1));
        assert!(status.files[0].size > 0 && status.files[0].offset <= status.files[0].size);
        assert_eq!(block(set_live(app.handle().clone(), st(), false, None)).unwrap(), 0);
        assert!(!st().live.is_running());
        assert!(app.state::<BackgroundTasks>().list().is_empty());

        // Opening for live tail at the end reads nothing of what is there; the file is followed from now on.
        let other = TempDir::new("live-end");
        std::fs::write(other.0.join("b.log"), "2026-10-14 10:00:00 INFO old\n").unwrap();
        crate::paths::allow_under(app.handle(), st().label(), &other.0);
        let summary = crate::test_support::finished(
            &app,
            crate::test_support::returns_while_its_job_is_queued(
                &app,
                st().label(),
                crate::jobs::JobKind::Import,
                "open_paths_live",
                open_paths_live(app.handle().clone(), st(), vec![other.0.to_string_lossy().into_owned()], Some(true)),
            ),
        )
        .unwrap()
        .json();
        assert_eq!(summary["total"], 2, "the old line of b.log was not read");
        assert_eq!(summary["sources"].as_array().unwrap().len(), 2);
        let b = other.0.join("b.log");
        std::fs::write(&b, "2026-10-14 10:00:00 INFO old\n2026-10-14 10:00:05 ERROR new\n").unwrap();
        let report = apply_changes(&st(), std::slice::from_ref(&b));
        assert_eq!(report.appended, 0, "the last line is held back until the file is idle: {report:?}");
        assert!(st().live.flush_wanted.load(Ordering::SeqCst));
        std::thread::sleep(Duration::from_millis(
            debrief_core::workspace::TailOptions::default().carry_flush_ms + 200,
        ));
        // The follow-up flush thread may deliver the held line before this refresh does; either way it arrives once.
        let report = apply_changes(&st(), &[]);
        assert!([0, 1].contains(&report.appended), "{report:?}");
        paddock_testkit::wait_until_within("the third event to reach the store", LOADED_CI, || {
            crate::test_support::store_summary(&st()).total >= 3
        });
        assert_eq!(crate::test_support::store_summary(&st()).total, 3);
        // A throttled annotator (at most one run a second) asks for another refresh: do what the follow-up flush does
        // until nothing is wanted, within a bound.
        paddock_testkit::wait_until_within("no follow-up refresh to be wanted", LOADED_CI, || {
            if !st().live.flush_wanted.load(Ordering::SeqCst) {
                return true;
            }
            apply_changes(&st(), &[]);
            false
        });
        // A refresh that changes nothing is reported as no change.
        assert!(apply_changes(&st(), &[]).is_empty());
    }

    /// The follow-up's single-flight guard as the loop uses it, one row per case (Dyno ADR 0034, decision 3): a request starts the loop or
    /// is served by the waiting one, and a session that stopped meanwhile hands over to the newest request's session instead of ending it.
    #[test]
    fn the_follow_up_guard_serves_the_newest_requests_session() {
        let flight = SingleFlight::<StopToken>::default();
        // The loop's own look when a refresh is done: whether a follow-up is still wanted, as `flush_loop` reads it.
        let end_wanting = |wanted: bool, stop: &StopToken| flight.end_with(|_, _| wanted.then(|| stop.clone()));
        // Idle: a request starts the loop; a second one while it waits is served by it.
        let a = StopToken::default();
        assert_eq!(flight.ask(a.clone()), Answer::Start, "the first request starts the loop");
        assert_eq!(flight.ask(a.clone()), Answer::Remember, "a request while it waits is served by it");
        assert!(end_wanting(false, &a).is_some(), "the kept request is served: it waits once more");
        assert!(end_wanting(true, &a).is_some(), "still wanted: it waits once more");
        assert!(end_wanting(false, &a).is_none(), "nothing wanted: it ends");
        assert_eq!(
            flight.ask(a.clone()),
            Answer::Start,
            "and the next request starts a loop of its own"
        );
        // The session stops while the loop waits, and nothing newer asked: the loop ends.
        a.stop();
        assert!(flight.end().is_none(), "the stopped session's loop ends");
        assert!(!flight.is_running());
        // The session stops while the loop waits, and a new session asks: the waiting loop hands over to the new one.
        let (old, new) = (StopToken::default(), StopToken::default());
        assert_eq!(flight.ask(old.clone()), Answer::Start);
        old.stop();
        assert_eq!(
            flight.ask(new.clone()),
            Answer::Remember,
            "the waiting loop serves the new session's request"
        );
        let served = flight.end();
        assert!(
            served.as_ref().is_some_and(|s| !s.is_stopped()),
            "it refreshes for the new session instead of ending with the old one's stop"
        );
    }

    /// Debrief's instance of Dyno ADR 0034 (decision 3): live tail stops while the follow-up refresh waits, and a new session's refresh
    /// held an event back and asks for one. The waiting loop serves that request instead of ending with the old session's stop.
    #[test]
    fn a_follow_up_asked_by_a_new_session_while_the_old_one_stops_is_served() {
        let dir = TempDir::new("live-flush-handover");
        std::fs::write(dir.0.join("a.log"), "2026-10-14 10:00:00 INFO first\n").unwrap();
        let app = test_app(None);
        let win = opened(&app, "main", &dir.0).arc().clone();
        let (old, new) = (StopToken::default(), StopToken::default());
        win.live.flush_wanted.store(true, Ordering::SeqCst);
        assert!(
            win.live.flush.ask(old.clone()) == Answer::Start,
            "the old session's refresh starts the loop"
        );
        let waits = std::cell::Cell::new(0);
        flush_loop(app.handle(), &Arc::downgrade(&win), "main", old.clone(), &|_| {
            waits.set(waits.get() + 1);
            if waits.get() == 1 {
                old.stop();
                win.live.flush_wanted.store(true, Ordering::SeqCst);
                assert_eq!(
                    win.live.flush.ask(new.clone()),
                    Answer::Remember,
                    "the waiting loop serves the new request"
                );
            } else {
                // Bounds the loop when the follow-up never ran (the defect): nothing else would end it.
                new.stop();
            }
        });
        assert!(
            !win.live.flush_wanted.load(Ordering::SeqCst),
            "the follow-up refresh ran for the new session: nothing is left waiting"
        );
        assert_eq!(waits.get(), 1, "one wait, one refresh");
        assert!(!win.live.flush.is_running(), "and the loop ended");
    }

    /// Two refreshes never overlap, so the last one's answer to "is a follow-up wanted" is the one that stays.
    #[test]
    fn refreshes_run_one_at_a_time() {
        let app = test_app(None);
        let win = main_window(&app).arc().clone();
        let held = crate::sync::lock(&win.live.refreshing);
        let (tx, rx) = std::sync::mpsc::channel();
        let other = win.clone();
        let t = std::thread::spawn(move || {
            let _ = apply_changes(&other, &[]);
            tx.send(()).unwrap();
        });
        assert!(
            rx.recv_timeout(Duration::from_millis(300)).is_err(),
            "a refresh waits while another one runs"
        );
        drop(held);
        rx.recv_timeout(Duration::from_secs(60))
            .expect("the refresh ran once the other ended");
        t.join().unwrap();
    }

    /// Annotators run at most once a second while live tail appends. A refresh that has to wait for that keeps what
    /// arrived pending and asks for a follow-up (`flush_wanted`); the follow-up runs them and stops asking.
    #[test]
    fn throttled_annotators_ask_for_a_follow_up_refresh_that_runs_them() {
        use crate::engine::annotate::{tests::recording_registry, TAIL_EVERY};
        let (registry, recorder) = recording_registry();
        // No silence alarm: it asks for follow-ups of its own while it watches a program.
        let quiet = debrief_core::Profile::from_toml("[live]\nalerts = [\"error_spike\"]\n").unwrap();
        let win = crate::windows::tests::window_state_with("live-annotate", registry, quiet);
        let dir = TempDir::new("live-annotate");
        let log = dir.0.join("a.log");
        let line = |s: u32| format!("2026-10-14 10:{s}0:00 INFO event {s}\n");
        std::fs::write(&log, line(0)).unwrap();
        crate::test_support::import(&win, std::slice::from_ref(&log));
        let runs = || recorder.0.lock().unwrap().len();
        let pending = || crate::sync::lock(&win.live.annotating).0.is_some();
        let grow = |lines: &[u32]| {
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
            for s in lines {
                f.write_all(line(*s).as_bytes()).unwrap();
            }
        };
        // The newest event of a refresh is held back until the file is idle, so each refresh writes the one before.
        grow(&[1, 2]);
        let started = std::time::Instant::now();
        let first = apply_changes_at(&win, std::slice::from_ref(&log), started);
        assert_eq!(first.appended, 1, "{first:?}");
        assert_eq!(runs(), 1, "the first refresh runs the annotators at once");
        assert!(!pending());

        // Another refresh right away is throttled: its events wait, and a follow-up is wanted.
        grow(&[3]);
        let second = apply_changes_at(&win, std::slice::from_ref(&log), started + TAIL_EVERY / 2);
        assert_eq!(second.appended, 1, "{second:?}");
        assert_eq!(runs(), 1, "throttled");
        assert!(pending(), "what arrived waits for the next run");
        assert!(win.live.flush_wanted.load(Ordering::SeqCst), "the follow-up is wanted");

        // The follow-up (no paths) once the window is over writes the held event, runs the annotators and stops asking.
        let again = apply_changes_at(&win, &[], started + TAIL_EVERY);
        assert_eq!(again.appended, 1, "{again:?}");
        assert_eq!(runs(), 2, "the waiting events were annotated by the follow-up");
        assert!(!pending());
        assert!(!win.live.flush_wanted.load(Ordering::SeqCst), "nothing is left to follow up");
    }

    /// An update was about to be installed, and then Debrief stayed. The log never changes again.
    #[test]
    fn build_lines_that_came_while_no_store_worker_started_are_read_afterwards() {
        use std::io::Write as _;
        let Some(exe) = crate::health::commands::tests::built_store_worker() else {
            return;
        };
        paddock_proc::warm_up(&exe, &["--self-test"]).unwrap_or_else(|e| panic!("{e}"));
        let dir = TempDir::new("live-update");
        let worker = debrief_store_client::StoreWorker::new(debrief_store_client::WorkerConfig::for_tests(exe)).unwrap();
        let store = worker
            .open_store(&dir.0.join("store"), debrief_core::Profile::default_profile(), true, None)
            .unwrap();
        let win = crate::windows::tests::window_state("live-update", debrief_core::PluginRegistry::new());
        win.engine.replace(Arc::new(store), crate::engine::StoreKind::Project).unwrap();
        let log = dir.0.join("a.log");
        std::fs::write(&log, "2026-10-14 10:00:00 INFO first\n").unwrap();
        crate::test_support::import(&win, std::slice::from_ref(&log));
        let shut = debrief_ipc::gate::shut();
        shut.wait(LOADED_CI, &|| None).unwrap();
        let mut file = std::fs::OpenOptions::new().append(true).open(&log).unwrap();
        // The newest event is held back until the file is idle, so the line after it brings it.
        file.write_all(b"2026-10-14 10:00:01 INFO second\n2026-10-14 10:00:02 INFO third\n")
            .unwrap();
        assert!(apply_changes(&win, std::slice::from_ref(&log)).is_empty());
        assert!(win.live.flush_wanted.load(Ordering::SeqCst), "the follow-up is wanted");
        drop(shut);
        let report = apply_changes(&win, &[]);
        assert_eq!(report.appended, 1, "{report:?}");
        assert!(crate::sync::lock(&win.live.missed).is_empty());
        worker.shutdown();
    }

    /// The tray (main thread) and `set_live` stop a session at once; a stopped session applies nothing.
    #[test]
    fn stopping_returns_at_once_and_a_stopped_session_applies_nothing() {
        let dir = TempDir::new("live-stop");
        let log = dir.0.join("a.log");
        std::fs::write(&log, "2026-10-14 10:00:00 INFO first\n").unwrap();
        let app = test_app(None);
        let state = opened(&app, "main", &dir.0);
        block(set_live(app.handle().clone(), state.clone(), true, None)).unwrap();
        let started = std::time::Instant::now();
        stop(app.handle(), "main");
        assert!(started.elapsed() < Duration::from_secs(1), "the tray did not wait");
        assert!(!state.live.is_running());
        let token = StopToken::default();
        token.stop();
        std::fs::write(&log, "2026-10-14 10:00:00 INFO first\n2026-10-14 10:00:01 INFO second\n").unwrap();
        assert!(apply_unless_stopped(&state, std::slice::from_ref(&log), &token).is_none());
        assert_eq!(
            crate::test_support::store_summary(&state).total,
            1,
            "a stopped session applies nothing"
        );
        // Again through the command, with a session restarted.
        block(set_live(app.handle().clone(), state.clone(), true, None)).unwrap();
        assert_eq!(block(set_live(app.handle().clone(), state.clone(), false, None)).unwrap(), 0);
    }

    /// Events go to the owning window only, and the tray can stop a window's live tail.
    #[test]
    fn events_reach_the_owning_window_only_and_the_tray_stops_live_tail() {
        let dir = TempDir::new("live-route");
        std::fs::write(dir.0.join("a.log"), "2026-10-14 10:00:00 INFO first\n").unwrap();
        let app = test_app(None);
        let a = window(&app, "main");
        let b = window(&app, "w-2");
        let heard = Arc::new(StdMutex::new(Vec::<String>::new()));
        for (w, name) in [(&a, "main"), (&b, "w-2")] {
            for event in [CHANGED_EVENT, STOPPED_EVENT, crate::snapshots::ERROR_EVENT] {
                let h = heard.clone();
                w.listen(event, move |_| h.lock().unwrap().push(format!("{name} {event}")));
            }
        }
        let main = opened(&app, "main", &dir.0);
        block(set_live(app.handle().clone(), main.clone(), true, None)).unwrap();
        std::fs::write(
            dir.0.join("a.log"),
            "2026-10-14 10:00:00 INFO first\n2026-10-14 10:00:01 INFO second\n",
        )
        .unwrap();
        // What the tail applied (the running watcher may take the change first, so the report is made here):
        // this test is about where events go.
        let report = TailReport {
            appended: 2,
            ..TailReport::default()
        };
        emit_report(app.handle(), "main", &report);
        crate::snapshots::emit_engine_error(
            app.handle(),
            "w-2",
            &crate::snapshots::EngineError {
                kind: crate::snapshots::EngineErrorKind::ImportCrash,
                message: "m".into(),
                plugin: None,
            },
        );
        app.state::<BackgroundTasks>().stop("live:main").unwrap();
        assert!(!main.live.is_running());
        assert!(app.state::<BackgroundTasks>().list().is_empty());
        assert_eq!(
            *heard.lock().unwrap(),
            [
                format!("main {CHANGED_EVENT}"),
                format!("w-2 {}", crate::snapshots::ERROR_EVENT),
                format!("main {STOPPED_EVENT}"),
            ]
        );
        // Closing the window frees it; its live tail ends with it.
        let weak = Arc::downgrade(main.arc());
        drop(main);
        app.screen().gone(&app, "main", crate::desk::Gone::Closed);
        // A batch the watcher had in flight (the store re-reading the file) finishes, then lets go.
        paddock_testkit::wait_until("the last reference to the window state to go", || weak.upgrade().is_none());
        assert!(weak.upgrade().is_none());
    }

    /// `live_state` reflects the window's live tail and its resolved options, across stop and restart.
    #[test]
    fn live_state_reports_enabled_and_resolved_options() {
        let dir = TempDir::new("live-state");
        std::fs::write(dir.0.join("a.log"), "2026-10-14 10:00:00 INFO first\n").unwrap();
        let app = test_app(None);
        let st = || main_window(&app);
        // Never started: off, with the defaults resolved.
        let fresh = live_state(st()).now();
        assert!(!fresh.enabled);
        assert_eq!(fresh.options.poll_interval_ms, Some(DEFAULT_POLL_MS));
        assert_eq!(fresh.options.tail, TailOptions::default());
        let json = serde_json::to_value(&fresh).unwrap();
        assert_eq!(json["options"]["detectEveryMs"], 1000);
        assert_eq!(json["options"]["watch"], "auto");
        assert_eq!(json["enabled"], false);

        opened(&app, "main", &dir.0);
        let options: LiveOptions = serde_json::from_value(serde_json::json!({
            "watch": "polling", "pollIntervalMs": 5, "detectEveryMs": 999_999_999u64, "carryFlushMs": 300
        }))
        .unwrap();
        block(set_live(app.handle().clone(), st(), true, Some(options))).unwrap();
        let on = live_state(st()).now();
        assert!(on.enabled);
        assert_eq!(on.options.watch, WatchPreference::Polling);
        assert_eq!(on.options.poll_interval_ms, Some(100));
        assert_eq!(on.options.tail.detect_every_ms, debrief_core::workspace::MAX_DETECT_EVERY_MS);
        assert_eq!(on.options.tail.carry_flush_ms, 300);
        // Off keeps the options for the next start.
        block(set_live(app.handle().clone(), st(), false, None)).unwrap();
        let off = live_state(st()).now();
        assert!(!off.enabled);
        assert_eq!(off.options, on.options);
        // Stopped from the tray: off.
        block(set_live(app.handle().clone(), st(), true, None)).unwrap();
        assert!(live_state(st()).now().enabled);
        assert_eq!(live_state(st()).now().options.poll_interval_ms, Some(DEFAULT_POLL_MS));
        stop(app.handle(), "main");
        assert!(!live_state(st()).now().enabled);
    }

    /// Mutes belong to the window's live session: they validate like the engine's, and unmuting lifts them.
    #[test]
    fn mute_and_unmute_alerts() {
        let app = test_app(None);
        let st = || main_window(&app);
        let rule = AlertTarget::Rule("payment errors".into());
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        let e = block(mute_alerts(st(), rule.clone(), 0)).unwrap_err();
        assert_eq!(e.code, crate::ErrorCode::Invalid);
        assert!(e.message.contains("future"), "{}", e.message);
        let e = block(mute_alerts(st(), rule.clone(), now + 3 * 24 * 3_600_000)).unwrap_err();
        assert!(e.message.contains("24 hours"), "{}", e.message);
        block(mute_alerts(st(), rule.clone(), now + 60_000)).unwrap();
        assert!(
            st().live.session().mute(rule.clone(), now + 120_000).is_ok(),
            "a second mute replaces the first"
        );
        block(unmute_alerts(st(), rule)).unwrap();
        // The wire format names exactly one target.
        assert!(serde_json::from_value::<AlertTarget>(serde_json::json!({ "kind": "crash" })).is_ok());
        assert!(serde_json::from_value::<AlertTarget>(serde_json::json!({ "kind": "crash", "rule": "x" })).is_err());
    }

    /// Smoke test with the real (polling) watcher: an appended line arrives on its own.
    #[test]
    fn live_tail_watcher_smoke() {
        let dir = TempDir::new("live-smoke");
        let file = dir.0.join("a.log");
        std::fs::write(&file, "2026-10-14 10:00:00 INFO first\n").unwrap();
        let app = test_app(None);
        let st = || main_window(&app);
        opened(&app, "main", &dir.0);
        let options: LiveOptions = serde_json::from_value(serde_json::json!({ "watch": "polling", "pollIntervalMs": 100 })).unwrap();
        assert_eq!(block(set_live(app.handle().clone(), st(), true, Some(options))).unwrap(), 1);
        // The session follows the file from its end: only then does an appended line count as new.
        paddock_testkit::wait_until("the session to follow the file from its end", || {
            block(tail_status(st())).is_ok_and(|s| s.files.len() == 1 && s.files[0].size > 0 && s.files[0].offset == s.files[0].size)
        });
        let mut f = std::fs::OpenOptions::new().append(true).open(&file).unwrap();
        std::io::Write::write_all(&mut f, b"2026-10-14 10:00:01 INFO second\n").unwrap();
        paddock_testkit::wait_until_within("the appended event to reach the store", LOADED_CI, || {
            crate::test_support::store_summary(&st()).total >= 2
        });
        assert_eq!(crate::test_support::store_summary(&st()).total, 2);
        block(set_live(app.handle().clone(), st(), false, None)).unwrap();
    }

    #[test]
    fn watcher_errors_are_logged_by_kind_and_throttled() {
        let _g = crate::activity::test_capture();
        let t0 = std::time::Instant::now() + Duration::from_secs(3600);
        let e = notify::Error::path_not_found().add_path(PathBuf::from("/secret/dir/a.log"));
        assert!(log_watcher_error(&e, t0));
        assert!(!log_watcher_error(&e, t0 + Duration::from_secs(1)));
        let io = notify::Error::io(std::io::Error::new(std::io::ErrorKind::PermissionDenied, "/secret/dir"));
        assert!(log_watcher_error(&io, t0 + WATCHER_ERROR_INTERVAL * 2));
        let logged: Vec<_> = crate::activity::captured()
            .into_iter()
            .filter(|c| c.message.starts_with("File watcher error"))
            .collect();
        assert_eq!(logged.len(), 2);
        assert_eq!(
            (logged[0].level, logged[0].props["ErrorKind"].as_str()),
            (log::Level::Warn, "PathNotFound")
        );
        assert_eq!(
            (logged[1].props["ErrorKind"].as_str(), logged[1].props["Suppressed"].as_str()),
            ("Io(PermissionDenied)", "1")
        );
        assert!(logged.iter().all(|c| !format!("{:?}", c.props).contains("secret")));
    }

    #[test]
    fn live_alerts_become_messages_that_merge_per_kind_and_instance() {
        let alert = |kind: &str, instance: Option<&str>, rule: Option<&str>| debrief_core::workspace::LiveAlert {
            id: format!("{kind}:x:1"),
            count: 1,
            quiet: false,
            kind: kind.into(),
            rule: rule.map(String::from),
            instance: instance.map(String::from),
            severity: debrief_core::api::Severity::Critical,
            span: TimeSpan::holding(0, 1),
            message: "12 errors in a minute".into(),
            evidence_query: Default::default(),
        };
        let n = alert_notice(&alert("errorSpike", Some("WEB02"), None));
        assert_eq!(n.title, "Error spike on WEB02");
        assert_eq!(n.cause, "live:errorSpike:WEB02");
        assert_eq!(n.severity, crate::notification_centre::centre::NoticeSeverity::Error);
        let r = alert_notice(&alert("rule", None, Some("payment errors")));
        assert_eq!((r.title.as_str(), r.cause.as_str()), ("payment errors", "live:rule:payment errors"));
        assert_eq!(alert_notice(&alert("unwatched", None, None)).title, "Not all instances are watched");
        for k in ["silence", "crash", "slowOutlier", "rateChange", "memoryGrowth", "other"] {
            assert!(!alert_notice(&alert(k, None, None)).title.is_empty());
        }
        let app = crate::test_support::test_app(None);
        let a = alert("errorSpike", Some("WEB02"), None);
        let report = TailReport {
            alerts: vec![a.clone(), a],
            ..TailReport::default()
        };
        emit_report(app.handle(), "main", &report);
        let list = app.state::<crate::notification_centre::NotificationCentre>().snapshot("main");
        assert_eq!(
            (list.notices.len(), list.notices[0].count),
            (1, 2),
            "merged: ERROR spike on WEB02 (×2)"
        );
    }

    #[test]
    fn a_program_in_a_restart_loop_is_one_message_that_counts() {
        let app = crate::test_support::test_app(None);
        let crash = |instance: &str, count: u32, first: i64, last: i64| debrief_core::workspace::LiveAlert {
            id: format!("crash:{instance}:{first}"),
            count,
            quiet: false,
            kind: "crash".into(),
            rule: None,
            instance: Some(instance.into()),
            severity: debrief_core::api::Severity::Critical,
            span: TimeSpan::holding(first, last),
            message: format!("{instance} crashed at {last}"),
            evidence_query: Default::default(),
        };
        let centre = app.state::<crate::notification_centre::NotificationCentre>();
        for alerts in [
            vec![crash("WEB02", 1, 10, 10), crash("WEB01", 1, 12, 12)],
            vec![crash("WEB02", 3, 20, 40)],
        ] {
            let report = TailReport {
                alerts,
                ..TailReport::default()
            };
            emit_report(app.handle(), "main", &report);
        }
        let notices = centre.snapshot("main").notices;
        let mut said: Vec<_> = notices.iter().map(|n| (n.body.as_str(), n.count, n.first_at)).collect();
        said.sort_unstable();
        assert_eq!(said, [("WEB01 crashed at 12", 1, 12), ("WEB02 crashed at 40", 4, 10)]);
        let web02 = notices.iter().find(|n| n.count == 4).unwrap();
        let alert_id = "crash:WEB02:20".to_string();
        assert_eq!(
            web02.primary,
            Some(crate::notification_centre::centre::NoticeAction::ShowAlert { alert_id })
        );
    }
}
