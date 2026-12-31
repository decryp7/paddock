//! The agent's issue centre: reads the OS problem logs (`IssueSource`s from the platform) off the sampling thread, keeps
//! what they say in the store, raises alarms for the serious ones, feeds crash loops to the alerts, and answers the
//! Issues page. Observe-only: nothing here changes the logs or the machine. A source that cannot be read is an
//! "unavailable: reason" entry, never an error for the page.

use crate::agent::{lock, now, Shared};
use crate::store::Store;
use dyno_core::alarms::feed::{alarms_on, from_issue};
use dyno_core::issues::{
    build_overview, collapse_across_sources, crash_loops, to_jsonl, validate_export_path, window_start, Issue, IssueSource, IssueSourceId,
    IssuesOverview, IssuesQuery, ReadControl, ReadTimes, SavedIssues, SourceState, SourceStatus, LOOK_BACK, MAX_DAYS, OVERLAP,
};
use dyno_core::protocol::{AgentError, ErrorCode};
use dyno_core::time::{Timestamp, DAY, HOUR};
use paddock_jobs::{CancelToken, JobContext, JobError, Phase};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};

/// How often the sources are read in the background.
pub const SCAN_EVERY: std::time::Duration = std::time::Duration::from_secs(15 * 60);
/// The first read waits this long after the agent starts, so start-up is not slowed down.
pub const FIRST_SCAN_AFTER: std::time::Duration = std::time::Duration::from_secs(5);
/// Reading more than this again, because an earlier read failed or was not whole, is heavy work: at most every [`AGAIN_AFTER`]. In between
/// only what is new is read.
const MUCH: i64 = 2 * HOUR;
const AGAIN_AFTER: i64 = 6 * HOUR;
/// Serious issues older than this raise no alarm (a first read of a week of history must not announce last Tuesday).
const ALARM_WITHIN_MS: i64 = DAY;
/// Most rows read from the store for a page.
const PAGE_ROWS: u32 = 20_000;

struct State {
    statuses: Vec<SourceStatus>,
    last_scan: Option<Timestamp>,
    tried: HashMap<IssueSourceId, Tried>,
    /// Why what the last read found could not be stored.
    not_stored: Option<String>,
    scanning: bool,
}

/// When a log was read last, whether that worked or not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Tried {
    at: Timestamp,
    /// The last time when more than [`MUCH`] was asked for.
    much: Option<Timestamp>,
    /// Where the log began then, or what its reader told of it: what is older is gone, and nobody asks for it again.
    begins: Option<Timestamp>,
}

impl Tried {
    /// What of it holds at `now`. A time that is still to come is of a clock that was ahead.
    fn at_most(self, now: Timestamp) -> Option<Tried> {
        let begins = self.begins.filter(|at| *at <= now);
        (self.at <= now).then_some(Tried { begins, ..self })
    }
}

/// From when on a log is read, when `gap` is the first moment that nobody has read of it: from there, so that a read that failed is made up
/// for. A person who asks doesn't wait for that (`at_once`).
fn since(gap: Timestamp, until: Timestamp, tried: Option<Tried>, at_once: bool) -> Timestamp {
    let whole = gap.minus(OVERLAP);
    match tried {
        Some(Tried { at, much: Some(much), .. }) if !at_once && until.since(gap) > MUCH && until.since(much) < AGAIN_AFTER => {
            whole.max(at.minus(OVERLAP))
        }
        _ => whole,
    }
}

/// What a read of the logs found.
struct Found {
    statuses: Vec<SourceStatus>,
    issues: Vec<Issue>,
    /// The logs that could be read: from when on, and whether nothing was missing.
    read: Vec<(IssueSourceId, Timestamp, bool)>,
    tried: HashMap<IssueSourceId, Tried>,
}

/// The mark of a read in progress: dropping it brings the flag down and wakes the reads that wait for it.
struct RunningRead<'a> {
    state: &'a Mutex<State>,
    ended: &'a Condvar,
}

impl Drop for RunningRead<'_> {
    fn drop(&mut self) {
        lock(self.state).scanning = false;
        self.ended.notify_all();
    }
}

/// The sources, how they were last read, and the schedule.
pub struct IssueCentre {
    sources: Mutex<Vec<Box<dyn IssueSource>>>,
    state: Arc<Mutex<State>>,
    /// Signalled when a read ends (a read the person asked for waits for the scheduled one on it) and when a waiter is cancelled.
    ended: Arc<Condvar>,
}

impl IssueCentre {
    /// A centre over `sources`.
    pub fn new(sources: Vec<Box<dyn IssueSource>>) -> IssueCentre {
        let statuses = sources.iter().map(|s| SourceStatus::pending(s.id())).collect();
        IssueCentre {
            sources: Mutex::new(sources),
            state: Arc::new(Mutex::new(State {
                statuses,
                last_scan: None,
                tried: HashMap::new(),
                not_stored: None,
                scanning: false,
            })),
            ended: Arc::new(Condvar::new()),
        }
    }

    /// Reads these logs from now on, as an agent that has read none yet. Only tests have it: they read no log of the real computer.
    #[cfg(any(test, feature = "test-support"))]
    pub fn read_with(&self, sources: Vec<Box<dyn IssueSource>>) {
        let mut kept = lock(&self.sources);
        let mut state = lock(&self.state);
        state.statuses = sources.iter().map(|s| SourceStatus::pending(s.id())).collect();
        state.last_scan = None;
        state.tried.clear();
        state.not_stored = None;
        *kept = sources;
    }

    /// Whether the sources have never been read.
    pub fn never_scanned(&self) -> bool {
        lock(&self.state).last_scan.is_none()
    }

    /// Reads every source now, stores what is new and raises alarms. With a `job`, reports each source as a phase with a growing
    /// count and stops when it is cancelled: what was found is then dropped, the sources' last statuses and the time of the last
    /// read stay as they were, and nothing is stored. A read that is already running (the scheduled one) is waited for, not
    /// repeated and not answered with the old state: this returns `false` once that read has ended, `true` after its own read.
    /// Without a job and with a read running it returns `false` at once.
    pub fn scan(&self, shared: &Shared, job: Option<&JobContext>) -> Result<bool, JobError> {
        self.scan_with(shared, job, &|| {})
    }

    /// [`scan`](Self::scan) with `between` run after the first look at whether a read is running and before the read is claimed:
    /// the moment a scheduled read can slip in (tests start one there).
    #[doc(hidden)]
    pub fn scan_with(&self, shared: &Shared, job: Option<&JobContext>, between: &dyn Fn()) -> Result<bool, JobError> {
        self.scan_hooked(shared, job, between, &|| {})
    }

    /// [`scan_with`](Self::scan_with) and `after_read`, run once the sources have been read and before anything is stored: the
    /// moment a read has its results but a store does not yet (tests hold the read there).
    #[doc(hidden)]
    pub fn scan_hooked(
        &self,
        shared: &Shared,
        job: Option<&JobContext>,
        between: &dyn Fn(),
        after_read: &dyn Fn(),
    ) -> Result<bool, JobError> {
        let mut first = true;
        let (tried, running) = loop {
            // A read is already running: wait for it (a job) or leave it (the schedule).
            if let Some(j) = job {
                if lock(&self.state).scanning {
                    j.phase(Phase::discovering("waiting", "Waiting for the system log read that is running"));
                    // The waker goes in BEFORE the lock is taken: a token that is already cancelled runs it on the spot, and it
                    // takes this same lock. Cancel wakes the wait and so does the end of the running read; no polling.
                    let (state, ended) = (self.state.clone(), self.ended.clone());
                    let _wake = j.cancel_token().on_cancel(move || {
                        let _held = lock(&state);
                        ended.notify_all();
                    });
                    let mut st = lock(&self.state);
                    while st.scanning {
                        j.check()?;
                        st = self.ended.wait(st).unwrap_or_else(std::sync::PoisonError::into_inner);
                    }
                    j.check()?;
                    if let Some(why) = &st.not_stored {
                        return Err(JobError::Failed(why.clone()));
                    }
                    return Ok(false);
                }
            }
            if std::mem::take(&mut first) {
                between();
            }
            let mut st = lock(&self.state);
            if st.scanning {
                if job.is_some() {
                    // A scheduled read started since the look above: wait for it too, like the check above does.
                    drop(st);
                    continue;
                }
                return Ok(false);
            }
            // Everything that can fail is done before the flag goes up; setting it and making the guard that brings it down are the last
            // two statements of the critical section, so there is no moment in which the flag is up and nothing will lower it.
            let tried = st.tried.clone();
            st.scanning = true;
            let running = RunningRead {
                state: &self.state,
                ended: &self.ended,
            };
            break (tried, running);
        };
        let until = now();
        // The read stays "running" until its results are stored: the flag comes down (and the waiters are woken) only when `running`
        // is dropped, and on every way out, a cancel and a panic included. A waiter that left earlier answered from a store that did not
        // have them yet.
        let times = lock(&shared.core).store.issues_read(until).unwrap_or_else(|e| {
            log::error!("dyno-agent: which times of the logs were read could not be read from the store: {e}; they are read again");
            ReadTimes::default()
        });
        let found = self.read_all(job, &shared.stop_token, &times, &tried, until)?;
        after_read();
        let stored = record(shared, &collapse_across_sources(found.issues), &found.read, until);
        let mut st = lock(&self.state);
        st.statuses = found.statuses;
        st.tried = found.tried;
        st.last_scan = Some(until);
        let not_stored = stored.err();
        if let Some(why) = &not_stored {
            // What was read is lost, so it was not read.
            for log in st.statuses.iter_mut().filter(|log| log.is_readable()) {
                (log.state, log.missing) = (SourceState::Unavailable(why.clone()), None);
            }
        }
        st.not_stored = not_stored.clone();
        let ended = not_stored.map_or(Ok(true), |why| Err(JobError::Failed(why)));
        // `st` first: dropping `running` takes this same lock to bring the flag down, and the lock is not re-entrant.
        drop(st);
        drop(running);
        ended
    }

    /// Reads the sources one after the other into a result of its own: nothing is shared until the caller keeps it.
    fn read_all(
        &self,
        job: Option<&JobContext>,
        stop: &CancelToken,
        times: &ReadTimes,
        tried: &HashMap<IssueSourceId, Tried>,
        until: Timestamp,
    ) -> Result<Found, JobError> {
        let sources = lock(&self.sources);
        let mut statuses = Vec::new();
        let mut found: Vec<Issue> = Vec::new();
        let mut read = Vec::new();
        let mut tried = tried.clone();
        for source in sources.iter() {
            if let Some(j) = job {
                j.check()?;
            }
            let id = source.id();
            let last = tried.get(&id).and_then(|last| last.at_most(until));
            let begins = last.and_then(|last| last.begins);
            let back = until.minus(source.reaches_back().min(LOOK_BACK));
            let gap = times.first_gap(id, begins.map_or(back, |begins| back.max(begins)));
            let since = since(gap, until, last, job.is_some());
            let much = if until.since(since) > MUCH {
                Some(until)
            } else {
                last.and_then(|last| last.much)
            };
            if let Some(j) = job {
                j.phase(Phase::discovering(
                    &format!("source-{id:?}"),
                    &format!("Reading {}", id.label().to_lowercase()),
                ));
            }
            // A source that streams its tool reports a growing count and stops at Cancel; one that does not is a single step
            // that cannot be interrupted and says so. One misbehaving reader must not take the others (or the agent) down.
            let controllable = source.controllable();
            let _step = job
                .filter(|_| !controllable)
                .map(|j| j.uncancellable("A system log is being read; Cancel takes effect when it has been read."));
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match job {
                Some(j) if controllable => source.read_controlled(since, until, &crate::jobs::JobControl(j)),
                None if controllable => source.read_controlled(since, until, &UntilTheStop(stop)),
                _ => source.read(since, until),
            }))
            .unwrap_or_else(|_| {
                Err(dyno_core::ports::PlatformError::Failed(
                    "This log reader stopped unexpectedly.".into(),
                ))
            });
            drop(_step);
            if job.is_none() {
                stop.check()?;
            }
            if let Some(j) = job {
                // A cancelled read drops what the tool had given so far.
                j.check()?;
                if !controllable {
                    j.set(result.as_ref().map_or(0, |read| read.issues.len() as u64));
                }
            }
            let whole = result.as_ref().ok().filter(|read| read.missing.is_none() && read.from > since);
            let begins = whole.map(|read| read.from).or(begins);
            tried.insert(id, Tried { at: until, much, begins });
            statuses.push(SourceStatus::after(id, until, &result));
            if let Ok(log) = result {
                read.push((id, log.from, log.missing.is_none()));
                found.extend(log.issues);
            }
        }
        Ok(Found {
            statuses,
            issues: found,
            read,
            tried,
        })
    }

    pub(crate) fn snapshot(&self) -> (Vec<SourceStatus>, Option<Timestamp>) {
        let st = lock(&self.state);
        (st.statuses.clone(), st.last_scan)
    }
}

/// Stores `found` and which logs were `read` up to `at`, raises alarms for the serious new ones and refreshes the crash loops the alerts
/// watch.
///
/// # Errors
/// The issues could not be stored: they are lost, and what was read counts as not read.
fn record(shared: &Shared, found: &[Issue], read: &[(IssueSourceId, Timestamp, bool)], at: Timestamp) -> Result<(), String> {
    let mut core = lock(&shared.core);
    let added = core.store.put_issues(found).map_err(|e| {
        log::error!("dyno-agent: could not store issues: {e}; they are read again");
        format!("The issues that were found could not be stored ({e}).")
    })?;
    // Only after the issues themselves: a time that counts as read has all of its issues.
    if let Err(e) = keep_read(&core.store, read, at) {
        log::error!("dyno-agent: could not store which times of the logs were read: {e}; they count as not read");
    }
    for i in added.iter().filter(|i| alarms_on(i.kind) && at.since(i.at) <= ALARM_WITHIN_MS) {
        let core = &mut *core;
        let changes = core.alarms.observe(&core.store, from_issue(i), i.at);
        crate::sampler::push_alarm_changes(shared, changes);
    }
    let recent = core.store.issues(at.minus(2 * HOUR), at, 2_000).unwrap_or_default();
    core.crash_loops = crash_loops(&recent, at);
    Ok(())
}

fn keep_read(store: &Store, logs: &[(IssueSourceId, Timestamp, bool)], at: Timestamp) -> crate::store::Result<()> {
    let mut read = store.issues_read(at)?;
    for (log, from, is_whole) in logs {
        read.add(*log, *from, at, *is_whole);
    }
    // The page asks for this much, and for as much before it.
    read.forget_before(at.minus(i64::from(2 * MAX_DAYS + 1) * DAY));
    store.put_issues_read(read, at)
}

/// The issues from `from` on, at most `most` of them, and which times of the logs they tell of. With more, the oldest are left out, and their
/// time counts as not read.
fn kept(store: &Store, from: Timestamp, now: Timestamp, most: u32) -> Result<(Vec<Issue>, ReadTimes), AgentError> {
    let of_store = |e: crate::store::StoreError| AgentError::new(ErrorCode::Internal, e.to_string());
    let issues = store.issues(from, now, most).map_err(of_store)?;
    let read = store.issues_read(now).map_err(of_store)?;
    match issues.last().filter(|_| issues.len() >= most as usize) {
        Some(oldest) => {
            let read = read.only_from(oldest.at.plus(1));
            Ok((issues, read))
        }
        None => Ok((issues, read)),
    }
}

/// At most this many issues for a file, and why there may be more.
fn to_save(
    store: &Store,
    logs: &[SourceStatus],
    from: Timestamp,
    now: Timestamp,
    most: u32,
) -> Result<(Vec<Issue>, Option<String>), AgentError> {
    let (issues, _) = kept(store, from, now, most)?;
    let read = store
        .issues_read(now)
        .map_err(|e| AgentError::new(ErrorCode::Internal, e.to_string()))?;
    let cut = (issues.len() >= most as usize).then(|| format!("Only the newest {most} issues are saved."));
    let why: Vec<_> = cut.into_iter().chain(dyno_core::issues::left_out(logs, &read, from, now)).collect();
    Ok((issues, (!why.is_empty()).then(|| why.join(" "))))
}

/// The Issues page for `query`.
pub fn overview(shared: &Shared, query: IssuesQuery) -> Result<IssuesOverview, AgentError> {
    let q = query.normalised();
    let t = now();
    let (sources, scanned_at) = shared.issues.snapshot();
    let core = lock(&shared.core);
    let from = t.minus(i64::from(q.days) * 2 * DAY + DAY);
    let (issues, read) = kept(&core.store, from, t, PAGE_ROWS)?;
    Ok(build_overview(t, q.days, core.zone.as_ref(), &issues, sources, scanned_at, &read))
}

/// Writes the issues of the last `days` days as JSON lines to `path` (chosen by the user in the OS save dialog).
pub fn save(shared: &Shared, path: &str, days: u32) -> Result<SavedIssues, AgentError> {
    let dest = validate_export_path(path).map_err(|m| AgentError::new(ErrorCode::BadRequest, m))?;
    if !dest.parent().is_some_and(Path::is_dir) {
        return Err(AgentError::new(
            ErrorCode::BadRequest,
            "The folder to save the issues in does not exist.",
        ));
    }
    let days = days.clamp(1, MAX_DAYS);
    let t = now();
    let (logs, _) = shared.issues.snapshot();
    let (issues, left_out) = {
        let core = lock(&shared.core);
        let from = window_start(t, days, core.zone.as_ref());
        to_save(&core.store, &logs, from, t, PAGE_ROWS)?
    };
    let text = to_jsonl(&issues, left_out.as_deref(), t);
    std::fs::write(&dest, text.as_bytes()).map_err(|e| {
        let code = if e.kind() == std::io::ErrorKind::PermissionDenied {
            ErrorCode::AccessDenied
        } else {
            ErrorCode::Internal
        };
        AgentError::new(code, format!("Dyno could not write the issues ({e}). Choose another folder."))
    })?;
    Ok(SavedIssues {
        path: dest.to_string_lossy().into_owned(),
        bytes: text.len() as u64,
        count: issues.len() as u32,
        left_out,
    })
}

/// The stop of the agent ends the tool of a read that nobody asked for: quitting doesn't wait for a log.
struct UntilTheStop<'a>(&'a CancelToken);

impl ReadControl for UntilTheStop<'_> {
    fn cancelled(&self) -> bool {
        self.0.is_cancelled()
    }

    fn parsed(&self, _: u64) {}

    fn on_cancel(&self, stop: Box<dyn Fn() + Send + Sync>) -> Box<dyn Send> {
        Box::new(self.0.on_cancel(stop))
    }
}

/// The background reader: waits a little, reads, then reads again every [`SCAN_EVERY`] until the agent stops.
pub fn run(shared: &Shared) {
    let wait = |d: std::time::Duration| {
        let mut waited = std::time::Duration::ZERO;
        while waited < d && !shared.stopped() {
            std::thread::sleep(std::time::Duration::from_millis(250));
            waited += std::time::Duration::from_millis(250);
        }
    };
    wait(FIRST_SCAN_AFTER);
    while !shared.stopped() {
        // Reading the OS logs is heavier work: only inside the maintenance windows, when the user set any.
        if crate::extras::maintenance_open(shared) {
            // It ends early at the stop, or when nothing could be stored, and then the page says so.
            match shared.issues.scan(shared, None) {
                Ok(_) => {}
                Err(JobError::Cancelled(_)) => log::info!("dyno-agent: a read of the system's logs was ended by the stop"),
                Err(e) => log::warn!("dyno-agent: the system's logs are read again later: {e}"),
            }
            wait(SCAN_EVERY);
        } else {
            wait(std::time::Duration::from_secs(5 * 60));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::issues::{Begins, IssueKind, Known, LogRead};
    use dyno_core::ports::PlatformError;
    use dyno_platform::fake::Fake;

    #[test]
    fn a_log_is_read_from_its_first_gap_and_a_long_one_not_all_the_time() {
        let now = Timestamp(30 * DAY);
        let ago = |ms| now.minus(ms);
        let tried = |at, much: Option<i64>| {
            Some(Tried {
                at: ago(at),
                much: much.map(ago),
                begins: None,
            })
        };
        let (new, week) = (HOUR / 2, 8 * DAY);
        for (what, gap, last, at_once, from) in [
            ("nobody tried since the start", week, None, false, week),
            ("all is read but the last minutes", new, tried(new, None), false, new),
            ("the computer slept for two days", 2 * DAY, tried(2 * DAY, None), false, 2 * DAY),
            ("a short gap", MUCH, tried(new, Some(new)), false, MUCH),
            ("a long gap, just tried", week, tried(new, Some(new)), false, new),
            ("a long gap, a person asks", week, tried(new, Some(new)), true, week),
            ("a long gap, its time has come", week, tried(new, Some(AGAIN_AFTER)), false, week),
        ] {
            assert_eq!(since(ago(gap), now, last, at_once), ago(from + OVERLAP), "{what}");
        }
    }

    /// Has a crash an hour before it is read, and keeps from when on it was asked. The log begins so long before now.
    struct OneCrash(Arc<Mutex<Vec<Timestamp>>>, i64);
    impl IssueSource for OneCrash {
        fn id(&self) -> IssueSourceId {
            IssueSourceId::MacReports
        }
        fn read(&self, since: Timestamp, until: Timestamp) -> Result<LogRead, PlatformError> {
            lock(&self.0).push(since);
            let crash = Issue::new(self.id(), until.minus(HOUR), IssueKind::AppCrash, "Mail", "t", "", "a");
            LogRead::of(vec![crash], since, Begins::At(until.minus(self.1)))
        }
    }

    /// Lasts until its control ends it, and says when it began.
    struct Lasting(std::sync::mpsc::SyncSender<()>);
    impl IssueSource for Lasting {
        fn id(&self) -> IssueSourceId {
            IssueSourceId::MacLog
        }
        fn read(&self, _: Timestamp, _: Timestamp) -> Result<LogRead, PlatformError> {
            panic!("a read that nothing can end")
        }
        fn controllable(&self) -> bool {
            true
        }
        fn read_controlled(&self, since: Timestamp, until: Timestamp, control: &dyn ReadControl) -> Result<LogRead, PlatformError> {
            let (ended, end) = std::sync::mpsc::sync_channel(1);
            let _on_cancel = control.on_cancel(Box::new(move || ended.send(()).unwrap()));
            self.0.send(()).unwrap();
            end.recv().unwrap();
            // What it says after the stop is not believed: the rest is missing.
            LogRead::of(Vec::new(), since, Begins::At(until))
        }
    }

    #[test]
    fn the_stop_ends_a_read_that_nobody_asked_for() {
        let (_tmp, shared) = agent();
        let (began, begins) = std::sync::mpsc::sync_channel(1);
        shared.issues.read_with(vec![Box::new(Lasting(began))]);
        let s = shared.clone();
        let reader = std::thread::spawn(move || s.issues.scan(&s, None));
        begins.recv().unwrap();
        shared.request_stop();
        let ended = reader.join().unwrap();
        assert!(matches!(ended, Err(JobError::Cancelled(_))), "{ended:?}");
        assert!(shared.issues.never_scanned(), "a read that was ended is not one that was made");
    }

    fn agent() -> (paddock_testkit::PrivateTemp, Arc<Shared>) {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let fake = Fake::new();
        let (shared, _, _) = Shared::build(
            crate::paths::Dirs::at(tmp.path().join("data")),
            fake.platform(),
            Box::new(fake.clone()),
            Box::new(|_| Ok(())),
        )
        .unwrap();
        (tmp, shared)
    }

    /// Reads by itself, and says how long ago that began.
    fn asks_back(shared: &Shared, asked: &Mutex<Vec<Timestamp>>) -> i64 {
        shared.issues.scan(shared, None).unwrap();
        now().since(*lock(asked).last().unwrap())
    }

    /// 831: the clock was a day ahead when the log was read, as after an empty battery, and somebody put it right.
    #[test]
    fn a_time_ahead_of_the_clock_is_no_time_that_was_read() {
        let (_tmp, shared) = agent();
        let asked = Arc::default();
        shared.issues.read_with(vec![Box::new(OneCrash(Arc::clone(&asked), 60 * DAY))]);
        let t = now();
        let mut ahead = ReadTimes::default();
        ahead.add(IssueSourceId::MacReports, t.minus(20 * DAY), t.plus(DAY), true);
        // As a Dyno that didn't look at the clock stored it.
        lock(&shared.core)
            .store
            .set_meta("issues-read", &serde_json::to_string(&ahead).unwrap())
            .unwrap();
        let tomorrow = Tried {
            at: t.plus(DAY),
            much: Some(t.plus(DAY)),
            begins: Some(t.plus(DAY)),
        };
        lock(&shared.issues.state).tried.insert(IssueSourceId::MacReports, tomorrow);
        assert!(asks_back(&shared, &asked) >= LOOK_BACK, "the last week is read again");
        assert!(asks_back(&shared, &asked) < HOUR, "and only once");
        let page = overview(&shared, IssuesQuery { days: 7 }).unwrap();
        assert_eq!((page.total > 0, page.trend.left_out), (true, None));
    }

    /// 832: the system had cleared the log away but for its last hours.
    #[test]
    fn a_log_that_begins_today_tells_nothing_of_yesterday() {
        let (_tmp, shared) = agent();
        let asked = Arc::default();
        shared.issues.read_with(vec![Box::new(OneCrash(Arc::clone(&asked), 2 * HOUR))]);
        assert!(asks_back(&shared, &asked) >= LOOK_BACK, "nobody knew where it begins");
        let page = overview(&shared, IssuesQuery { days: 7 }).unwrap();
        assert_eq!(page.trend.previous, None);
        assert!(page.trend.left_out.unwrap().contains("does not go back that far"));
        assert!(page.daily[..5].iter().all(|day| day.known == Known::Nothing), "{:?}", page.daily);
        // What is gone is not asked for a second time, not even when the time for a long read has come.
        lock(&shared.issues.state).tried.values_mut().for_each(|tried| tried.much = None);
        assert!(asks_back(&shared, &asked) < HOUR);
    }

    /// More issues than a page or a file takes: the time of those left out is not known.
    #[test]
    fn issues_that_are_left_out_are_not_none() {
        let (_tmp, shared) = agent();
        let t = now();
        let of = |ago: i64| {
            Issue::new(
                IssueSourceId::MacReports,
                t.minus(ago),
                IssueKind::AppCrash,
                "a",
                "t",
                "",
                &ago.to_string(),
            )
        };
        let core = lock(&shared.core);
        core.store.put_issues(&[of(3 * HOUR), of(2 * HOUR), of(HOUR)]).unwrap();
        let mut read = ReadTimes::default();
        read.add(IssueSourceId::MacReports, t.minus(DAY), t, true);
        core.store.put_issues_read(read, t).unwrap();
        let known = |most| {
            let (issues, read) = kept(&core.store, t.minus(DAY), t, most).unwrap();
            (issues.len(), read.of(&[IssueSourceId::MacReports], t.minus(DAY), t))
        };
        assert_eq!(known(4), (3, Known::Whole));
        assert_eq!(known(2), (2, Known::Part));
        // 836: a file has both reasons.
        let log = |source: IssueSourceId, state| SourceStatus {
            source,
            label: source.label().into(),
            state,
            at: Some(t),
            missing: None,
        };
        let good = log(IssueSourceId::MacReports, SourceState::Read(3));
        let why = |logs: &[SourceStatus], most| to_save(&core.store, logs, t.minus(DAY), t, most).unwrap().1;
        assert_eq!(why(std::slice::from_ref(&good), 4), None);
        let cut = "Only the newest 2 issues are saved.";
        assert_eq!(why(std::slice::from_ref(&good), 2).unwrap(), cut);
        let refused = log(IssueSourceId::MacLog, SourceState::Unavailable("Refused.".into()));
        let both = why(&[good, refused], 2).unwrap();
        assert!(both.starts_with(cut) && both.contains("Refused."), "{both}");
    }

    /// 815: what could not be stored was not read.
    #[test]
    fn issues_that_could_not_be_stored_are_said_and_read_again() {
        let (_tmp, shared) = agent();
        let asked = Arc::new(Mutex::new(Vec::new()));
        shared.issues.read_with(vec![Box::new(OneCrash(asked.clone(), 60 * DAY))]);
        lock(&shared.core).store.refuse_writes_for_test(true);
        let ended = shared.issues.scan(&shared, None);
        lock(&shared.core).store.refuse_writes_for_test(false);
        assert!(
            matches!(&ended, Err(JobError::Failed(why)) if why.contains("could not be stored")),
            "{ended:?}"
        );
        let query = IssuesQuery { days: 7 };
        let page = overview(&shared, query).unwrap();
        assert!(
            matches!(&page.sources[0].state, SourceState::Unavailable(why) if why.contains("could not be stored")),
            "{page:?}"
        );
        assert_eq!((page.total, page.score), (0, None));
        // The scheduled read doesn't go back at once; a person's does. Here the time for a long one has come.
        lock(&shared.issues.state).tried.clear();
        shared.issues.scan(&shared, None).unwrap();
        let page = overview(&shared, query).unwrap();
        assert_eq!((page.total, page.trend.left_out), (1, None));
        let asked = lock(&asked).clone();
        assert!(asked[1].since(asked[0]) < HOUR, "it went back as far as the first: {asked:?}");
    }
}
