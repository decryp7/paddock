//! The extras (WP-13) on the agent side: runs the read-only OS tools behind a [`ToolRunner`],
//! keeps the few results worth caching, records the changes the "What changed" timeline needs, and answers the requests.
//! Everything is observe-only: nothing here moves or removes a file ([`finder`] only lists).

pub mod finder;

use crate::agent::{lock, now, Shared};
use crate::helper_first::HelperPort;
use crate::helper_readers::extras::HelperExtras;
use crate::keeps::{Keeps, Readers};
use crate::store::{Store, StoreError};
use dyno_core::extras::boot::{self, BootReport, BootRow, SettleTracker};
use dyno_core::extras::changes::{diff_software, diff_startup, timeline, Change, ChangesQuery};
use dyno_core::extras::gpu::GpuReport;
use dyno_core::extras::sleep::SleepReport;
use dyno_core::extras::software::{render_report, validate_destination, InventoryFormat, SoftwareInventory, SoftwareItem};
use dyno_core::extras::usage::{self, UsageReport};
use dyno_core::metrics::{Reading, SystemSample};
use dyno_core::ports::Unread;
use dyno_core::protocol::{AgentError, BootRecord, ErrorCode, Reply, Request, SavedInventory};
use dyno_core::read_at::{ReadAt, Wants};
use dyno_core::read_via::ReadVia;
use dyno_core::time::{Timestamp, DAY, HOUR, SECOND};
use dyno_platform::runner::{SystemRunner as OsRunner, ToolRunner};
use std::collections::{BTreeSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a software list is reused (reading it takes seconds to minutes).
const SOFTWARE_TTL: Duration = Duration::from_secs(10 * 60);
/// How often the background work runs (change recording).
pub const BACKGROUND_EVERY: Duration = Duration::from_secs(6 * 60 * 60);
/// The first background run waits this long after the agent starts.
pub const FIRST_RUN_AFTER: Duration = Duration::from_secs(90);
/// How long to look for the desktop settling after start, and what counts as settled.
const SETTLE_WITHIN: Duration = Duration::from_secs(10 * 60);
const SETTLE_CPU: f32 = 30.0;
const SETTLE_HOLD_MS: i64 = 30 * SECOND;
/// A boot is recorded only when the agent starts this soon after it (otherwise the agent was merely restarted).
const BOOT_WINDOW_MS: i64 = 15 * 60 * SECOND;
/// Two times that are no further apart are the same start: clocks differ a little, and a log is written a moment later.
const SAME_START_MS: i64 = 5 * 60 * SECOND;

const KEY_SOFTWARE: &str = "changes.software";
const KEY_STARTUP: &str = "changes.startup";
const KEY_STARTUP_UNREAD: &str = "changes.startup.unread";
/// Since when changes are noted.
pub(crate) const KEY_SINCE: &str = "changes.since";

/// Whether Dyno may start heavier background work now (always, unless the user set maintenance windows).
pub fn maintenance_open(shared: &Shared) -> bool {
    let core = lock(&shared.core);
    core.settings.maintenance.is_open(now(), core.zone.as_ref())
}

fn bad(msg: impl Into<String>) -> AgentError {
    AgentError::new(ErrorCode::BadRequest, msg)
}

fn internal(msg: impl std::fmt::Display) -> AgentError {
    AgentError::new(ErrorCode::Internal, msg.to_string())
}

impl Readers for SoftwareInventory {}

/// See the module docs.
pub struct ExtrasCentre {
    tools: Mutex<Arc<dyn ToolRunner>>,
    os: Mutex<&'static str>,
    own_folder: bool,
    /// The software list. Its reader ends with a sentence for the person.
    software: Keeps<SoftwareInventory, String>,
    /// The readings the helper can give better (what keeps Windows awake); none until the agent is
    /// composed with a helper port ([`ExtrasCentre::use_helper`]), and then everything is read on this computer as before.
    pub(crate) helper: Mutex<Option<HelperExtras>>,
    /// The port the helper readings go through, to ask whether the helper changed since a report was made.
    helper_port: Mutex<Option<Arc<dyn HelperPort>>>,
    counter: AtomicU64,
}

/// An agent of a test asks no tool of this computer: each one says nothing until the test brings its own.
fn tools(own_folder: bool) -> Arc<dyn ToolRunner> {
    #[cfg(any(test, feature = "test-support"))]
    if !own_folder {
        use dyno_core::ports::PlatformError;
        use dyno_platform::runner::{Tool, ToolOutput};
        struct Silent;
        impl ToolRunner for Silent {
            fn run_tool(&self, _: &Tool, _: Duration) -> Result<ToolOutput, PlatformError> {
                Ok(ToolOutput {
                    ok: true,
                    stdout: String::new(),
                    error: String::new(),
                })
            }
        }
        return Arc::new(Silent);
    }
    let _ = own_folder;
    Arc::new(OsRunner)
}

impl ExtrasCentre {
    /// The real tools. `own_folder` is whether this agent uses the real data folder; only then do background checks run.
    pub fn new(own_folder: bool) -> ExtrasCentre {
        ExtrasCentre {
            tools: Mutex::new(tools(own_folder)),
            os: Mutex::new(std::env::consts::OS),
            own_folder,
            software: Keeps::new(SOFTWARE_TTL),
            helper: Mutex::new(None),
            helper_port: Mutex::new(None),
            counter: AtomicU64::new(1),
        }
    }

    /// Tests: waits for the background read of the software list, if one is running.
    pub fn wait_background_software(&self) {
        assert!(self.software.is_quiet(Duration::from_secs(300)), "a hang guard");
    }

    /// Gives the extras the helper: what keeps Windows awake is then read helper first, and say
    /// which path answered (`blockers_via`). Composition calls this once (`agent.rs`).
    pub fn use_helper(&self, port: Arc<dyn HelperPort>) {
        *lock(&self.helper_port) = Some(port.clone());
        *lock(&self.helper) = Some(HelperExtras::new(port, dyno_platform::extras::windows_wake_refused));
    }

    /// Where the helper stands now: moves whenever it is turned on, off, repaired or updated (0 without a helper port).
    pub fn helper_epoch(&self) -> u64 {
        lock(&self.helper_port).as_ref().map_or(0, |p| p.epoch())
    }

    /// What keeps the computer awake and the last wakes. On Windows the blockers are read helper first.
    pub fn sleep_report(&self) -> SleepReport {
        let (tools, os) = (self.tools(), self.os());
        let mut helper = lock(&self.helper);
        let Some(h) = helper.as_mut().filter(|_| os == "windows") else {
            return dyno_platform::extras::sleep_report(tools.as_ref(), os, now());
        };
        let mut via = ReadVia::Local;
        // This runs as the job a person started (the Sleep tab's refresh): a helper left alone after a hang is asked again now.
        h.wakes.retry_now();
        let mut report = dyno_platform::extras::sleep_report_with(tools.as_ref(), os, now(), &mut || {
            let own = tools.clone();
            h.wakes
                .reading_mut()
                .set_local(Box::new(move || dyno_platform::extras::windows_wake_requests(own.as_ref())));
            let got = h.wakes.read();
            via = got.via;
            match got.value {
                Reading::Available(list) => Ok(list),
                Reading::Unavailable(why) => Err(why),
            }
        });
        report.blockers_via = via;
        report
    }

    /// Tests: replaces the tool runner for system tools.
    pub fn use_tools(&self, tools: Arc<dyn ToolRunner>) {
        *lock(&self.tools) = tools;
        self.software.forget();
    }

    /// Tests: how long the page gets what was read for it in the background.
    pub fn use_awaited(&self, longest: Duration) {
        self.software.remembers_failures_for(longest);
    }

    /// Tests: pretend to be another OS (`macos`, `windows`, `linux`).
    pub fn use_os(&self, os: &'static str) {
        *lock(&self.os) = os;
    }

    pub(crate) fn tools(&self) -> Arc<dyn ToolRunner> {
        lock(&self.tools).clone()
    }

    pub(crate) fn os(&self) -> &'static str {
        *lock(&self.os)
    }

    /// An id for one finder result.
    pub fn next_scan_id(&self, t: Timestamp) -> String {
        format!("f{}-{}", t.millis(), self.counter.fetch_add(1, Ordering::Relaxed))
    }
}

/// Answers an extras request.
pub fn handle(shared: &Arc<Shared>, request: Request) -> Result<Reply, AgentError> {
    match request {
        Request::Changes { query } => changes(shared, query).map(|t| Reply::Changes(Box::new(t))),
        Request::GpuProcesses => Ok(Reply::Gpu(Box::new(gpu(shared)))),
        Request::SaveInventoryReport { path, format } => save_inventory(shared, &path, format).map(Reply::InventorySaved),
        Request::Maintenance => {
            let core = lock(&shared.core);
            Ok(Reply::Maintenance(core.settings.maintenance.status(now(), core.zone.as_ref())))
        }
        other => Err(bad(format!("{other:?} is not an extras request."))),
    }
}

/// The key of the saved software list in the cache (`view_saved`) and its document format.
const SAVED_SOFTWARE: &str = "extras.software";
const SAVED_FORMAT: u32 = 2;

/// Reads the list from the system and saves it for the next run.
fn reads_software(shared: &Shared) -> impl FnOnce(Timestamp) -> Result<SoftwareInventory, String> + Send + 'static {
    let (tools, os, cache) = (shared.extras.tools(), shared.extras.os(), shared.cache.clone());
    move |began| {
        let list = dyno_platform::extras::software_list(tools.as_ref(), os, &dyno_platform::extras::registry_has)
            .inspect_err(|why| log::warn!("dyno-agent: the installed software could not be listed: {why}"))?;
        if let Some(cache) = cache {
            match serde_json::to_string(&ReadAt::new(&list, began)) {
                Ok(json) => cache.put_view(SAVED_SOFTWARE, SAVED_FORMAT, json),
                Err(e) => log::warn!("dyno-agent: the software list could not be saved for the next start: {e}"),
            }
        }
        Ok(list)
    }
}

/// The software list as read now, or from the last ten minutes. Always one that was read in this run (the changes timeline
/// compares it with the last baseline, which a saved list would make look like nothing changed).
///
/// # Errors
/// It could not be read.
pub fn software(shared: &Shared, wants: Wants) -> Result<ReadAt<SoftwareInventory>, String> {
    shared.extras.software.get(wants, reads_software(shared))
}

/// The software list for the Extras page: at once the one there is, also of an earlier run, while a newer one is read. A person who reads
/// again gets what is there now.
///
/// # Errors
/// It could not be read, and there is none from before.
pub fn software_for_page(shared: &Shared, wants: Wants) -> Result<ReadAt<SoftwareInventory>, String> {
    let kept = &shared.extras.software;
    if wants == Wants::WhatIsKept {
        if kept.is_empty() {
            if let Some(saved) = saved_software(shared) {
                kept.of_an_earlier_run(saved);
            }
        }
        if !kept.is_empty() {
            if let Ok(list) = kept.meanwhile("dyno-software-refresh", reads_software(shared)) {
                return Ok(list);
            }
        }
    }
    software(shared, wants)
}

/// The list an earlier run saved; `None` when there is none or it does not parse.
fn saved_software(shared: &Shared) -> Option<ReadAt<SoftwareInventory>> {
    let (format, _, data) = shared.cache.as_ref()?.view(SAVED_SOFTWARE)?;
    if format != SAVED_FORMAT {
        return None;
    }
    let parsed: ReadAt<SoftwareInventory> = serde_json::from_str(&data)
        .inspect_err(|e| log::warn!("dyno-agent: the saved software list can't be used, so it is read anew: {e}"))
        .ok()?;
    // Bound it again as the system's answer is: the file is not trusted more.
    Some(parsed.map(|list| SoftwareInventory {
        left_out: list.left_out,
        ..SoftwareInventory::from_items(list.items)
    }))
}

fn changes(shared: &Shared, query: ChangesQuery) -> Result<dyno_core::extras::changes::ChangeTimeline, AgentError> {
    let t = now();
    let (from, to) = query.window(t);
    let core = lock(&shared.core);
    let all = core.store.changes(from, to).map_err(internal)?;
    let since = core
        .store
        .meta(KEY_SINCE)
        .ok()
        .flatten()
        .and_then(|v| v.parse::<i64>().ok())
        .map(Timestamp);
    Ok(timeline(&query, t, since, all))
}

/// Compares the software and startup lists with the last ones and stores what changed. The first call stores the lists
/// as the baseline (a baseline is not a change). Slow (it reads the software list): background only.
pub fn record_changes(shared: &Shared) {
    let t = now();
    // A list with a hole would make every program in the hole look removed. That it failed is in the log.
    let software = software(shared, Wants::WhatIsKept).ok().map(ReadAt::into_value).filter(|list| {
        if let Some(why) = &list.left_out {
            log::warn!("dyno-agent: programs are not compared with the last time, because the list has a hole: {why}");
        }
        list.left_out.is_none()
    });
    let startup = {
        let mut items = lock(&shared.ports.startup);
        items.list().map(|list| Startup {
            entries: list.into_iter().map(|e| (e.id, e.name)).collect(),
            unread: Unread::parts(&items.unavailable()),
        })
    };
    let startup = startup
        .inspect_err(|why| log::warn!("dyno-agent: what starts with the computer is not compared with the last time: {why}"))
        .ok();
    if let Err(e) = keep_changes(&lock(&shared.core).store, software, startup, t) {
        log::error!("dyno-agent: what changed on the computer could not be stored, so it is compared again the next time: {e}");
    }
}

/// What starts with the computer, and the parts of it that could not be read.
struct Startup {
    entries: Vec<(String, String)>,
    unread: BTreeSet<String>,
}

/// One whole: a list that is kept without its changes would hide them for good.
fn keep_changes(store: &Store, software: Option<SoftwareInventory>, startup: Option<Startup>, t: Timestamp) -> Result<(), StoreError> {
    store.atomic(|| keeps_each(store, software, startup, t))
}

fn keeps_each(store: &Store, software: Option<SoftwareInventory>, startup: Option<Startup>, t: Timestamp) -> Result<(), StoreError> {
    let mut found: Vec<Change> = Vec::new();
    let mut baseline = false;
    if let Some(list) = software {
        match last_list::<Vec<SoftwareItem>>(store, KEY_SOFTWARE)? {
            Some(prev) => found.extend(diff_software(&prev, &list.items, t)),
            None => baseline = true,
        }
        store.set_meta(KEY_SOFTWARE, &serde_json::to_string(&list.items)?)?;
    }
    if let Some(list) = startup {
        // With another hole than the last time, what is in one of them would look new or removed.
        let same_parts = last_list::<BTreeSet<String>>(store, KEY_STARTUP_UNREAD)?.is_none_or(|unread| unread == list.unread);
        match last_list::<Vec<(String, String)>>(store, KEY_STARTUP)? {
            Some(prev) if same_parts => found.extend(diff_startup(&prev, &list.entries, t)),
            Some(_) => {
                log::info!("dyno-agent: another part of what starts with the computer could be read, so it is not compared this time")
            }
            None => baseline = true,
        }
        store.set_meta(KEY_STARTUP, &serde_json::to_string(&list.entries)?)?;
        store.set_meta(KEY_STARTUP_UNREAD, &serde_json::to_string(&list.unread)?)?;
    }
    if baseline && store.meta(KEY_SINCE)?.is_none() {
        store.set_meta(KEY_SINCE, &t.millis().to_string())?;
    }
    if !found.is_empty() {
        store.put_changes(&found, t)?;
    }
    Ok(())
}

/// The list of the last time. `None`: there is none yet, or it is damaged, and then this one is the first again.
fn last_list<T: serde::de::DeserializeOwned>(store: &Store, key: &str) -> Result<Option<T>, StoreError> {
    let Some(text) = store.meta(key)? else { return Ok(None) };
    Ok(serde_json::from_str(&text)
        .inspect_err(|e| log::warn!("dyno-agent: the last list {key} is damaged, so nothing is compared with it: {e}"))
        .ok())
}

/// Boot history and what slowed the last start (runs OS tools).
pub fn boot_report(shared: &Shared) -> Result<BootReport, AgentError> {
    let x = &shared.extras;
    let facts = dyno_platform::extras::boot_facts(x.tools().as_ref(), x.os());
    let t = now();
    let mut rows: Vec<BootRow> = lock(&shared.core)
        .store
        .boots(t.minus(90 * DAY), t.plus(HOUR))
        .map_err(internal)?
        .into_iter()
        .map(|b| BootRow {
            at: b.at,
            boot_secs: b.boot_secs,
            ready_secs: b.ready_secs,
        })
        .collect();
    rows.sort_by_key(|b| std::cmp::Reverse(b.at));
    let verdict = boot::verdict(&rows);
    Ok(BootReport {
        boots: rows,
        slowest: facts.steps,
        system: facts.system,
        verdict,
        steps_unavailable: facts.unavailable,
    })
}

/// Network and energy use per app (runs OS tools).
pub fn app_usage(shared: &Shared) -> UsageReport {
    let x = &shared.extras;
    let apps: Vec<(String, Vec<u32>)> = lock(&shared.core)
        .latest
        .groups
        .iter()
        .map(|g| (g.name.clone(), g.pids.clone()))
        .collect();
    let (counters, network_unavailable) = match shared.network.counters() {
        Ok(c) => (Some(c), None),
        Err(e) => (None, Some(e.to_string())),
    };
    let (energy, energy_unavailable) = match dyno_platform::extras::energy(x.tools().as_ref(), x.os()) {
        Ok(e) => (Some(e), None),
        Err(why) => (None, Some(why)),
    };
    let apps = usage::build(&apps, counters.as_deref(), energy.as_deref());
    UsageReport {
        apps: apps.rows,
        left_out: apps.left_out,
        network_unavailable,
        energy_unavailable,
    }
}

fn gpu(shared: &Shared) -> GpuReport {
    let x = &shared.extras;
    let mut report = dyno_platform::extras::gpu_report(x.tools().as_ref(), x.os(), Duration::from_secs(1));
    let core = lock(&shared.core);
    for p in report.processes.iter_mut().filter(|p| p.name.is_empty()) {
        if let Some(s) = core.latest.processes.iter().find(|s| s.pid == p.pid) {
            p.name = s.name.clone();
        }
    }
    report
}

fn save_inventory(shared: &Shared, path: &str, format: InventoryFormat) -> Result<SavedInventory, AgentError> {
    let dest = validate_destination(path, format).map_err(bad)?;
    if !dest.parent().is_some_and(std::path::Path::is_dir) {
        return Err(bad("The folder to save the report in does not exist."));
    }
    let text = render_report(
        format,
        now(),
        &crate::inventory::get(shared, Wants::WhatIsKept),
        &Reading::from_result(software(shared, Wants::WhatIsKept)),
    );
    std::fs::write(&dest, text.as_bytes()).map_err(|e| {
        let code = if e.kind() == std::io::ErrorKind::PermissionDenied {
            ErrorCode::AccessDenied
        } else {
            ErrorCode::Internal
        };
        AgentError::new(code, format!("Dyno could not write the report ({e}). Choose another folder."))
    })?;
    Ok(SavedInventory {
        path: dest.to_string_lossy().into_owned(),
        bytes: text.len() as u64,
    })
}

/// The last start of the computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Started {
    pub at: Timestamp,
    /// The counter began then. No: only the log has this start, and how exactly it tells the moment nobody has measured.
    pub is_exact: bool,
}

/// The newer of the two: the counter of Windows goes on over a shutdown with Fast Startup, and the log then has the start.
fn newest_start(counter: Option<Timestamp>, log: Option<Timestamp>) -> Option<Started> {
    let exact = |at| Started { at, is_exact: true };
    let logged = |at| Started { at, is_exact: false };
    match (counter, log) {
        (Some(began), Some(at)) if at.since(began) > SAME_START_MS => Some(logged(at)),
        (Some(began), _) => Some(exact(began)),
        (None, at) => at.map(logged),
    }
}

/// When the computer was switched on or restarted last, as far as the system says it.
struct LastStart {
    newest: Option<Started>,
    /// Why the log of the starts could not be read, if so. Then there may be a newer one.
    unread: Option<String>,
}

impl LastStart {
    /// On Windows this runs a tool that reads the log, so it belongs on a thread that nobody waits for.
    fn asked(tools: &dyn ToolRunner, os: &str) -> LastStart {
        let (log, unread) = match dyno_platform::extras::logged_start(tools, os) {
            Ok(log) => (log, None),
            Err(why) => (None, Some(why)),
        };
        LastStart {
            newest: newest_start(counter_began(), log),
            unread,
        }
    }

    /// Alarms that were put aside "until the computer restarts" before this moment are back. When nobody can say whether it was started
    /// anew since, they are back as well: better one alarm too many than a full disk without a word.
    fn shelves_end(&self, dyno: Timestamp) -> Timestamp {
        let why = match (&self.newest, &self.unread) {
            (Some(start), None) => return start.at,
            (_, Some(why)) => why.as_str(),
            (None, None) => "the system does not say when it began",
        };
        log::warn!("it is not known whether the computer was started anew, so alarms put aside until then are back: {why}");
        dyno
    }
}

/// When the system's counter of the time since the start began.
fn counter_began() -> Option<Timestamp> {
    let secs = sysinfo::System::boot_time()
        .inspect_err(|why| log::warn!("the time when the computer started is unavailable (sysinfo): {why}"))
        .ok()?;
    let millis = i64::try_from(secs).ok()?.checked_mul(SECOND)?;
    (millis > 0).then_some(Timestamp(millis))
}

/// How long the start took until Dyno ran, `None` when nobody knows it. Nothing at all: Dyno did not start soon after the computer, so this
/// is no start to record.
fn took(boot: Started, dyno: Timestamp) -> Option<Option<f32>> {
    let millis = dyno.since(boot.at);
    (0..=BOOT_WINDOW_MS)
        .contains(&millis)
        .then_some(boot.is_exact.then_some(millis as f32 / 1000.0))
}

/// When Dyno started, and then when the computer did. In this order: Windows' log can take many seconds to answer, and they belong to neither.
fn both_starts(clock: impl Fn() -> Timestamp, tools: &dyn ToolRunner, os: &str) -> (Timestamp, LastStart) {
    let dyno = clock();
    (dyno, LastStart::asked(tools, os))
}

/// The seconds until the desktop settled, when these samples show it. All that weren't looked at yet count, not only the newest: while the
/// log of Windows was read, the sampler went on.
fn settled(tracker: &mut SettleTracker, seen: &mut Timestamp, recent: &VecDeque<SystemSample>) -> Option<f32> {
    recent.iter().find_map(|sample| {
        if sample.at <= *seen {
            return None;
        }
        *seen = sample.at;
        tracker.observe(sample.at, sample.cpu.total)
    })
}

/// What depends on the last start of the computer: the alarms that were put aside until then, and the history of the starts.
pub fn look_at_start(shared: &Shared, tools: &dyn ToolRunner, os: &str) {
    let deadline = Instant::now() + SETTLE_WITHIN;
    let (dyno, computer) = both_starts(now, tools, os);
    let back = shared.write_unless_stopped(|core| core.alarms.restarted(&core.store, computer.shelves_end(dyno)));
    let Some(back) = back else { return };
    crate::sampler::push_alarm_changes(shared, back);
    if shared.extras.own_folder {
        record_boot(shared, dyno, computer.newest, deadline);
    }
}

/// Records this boot (once) and finds when the desktop settled after login, so Boot analysis has a history. Runs once at
/// agent start; a restart of the agent in the middle of a session records nothing.
fn record_boot(shared: &Shared, started: Timestamp, boot: Option<Started>, deadline: Instant) {
    let Some(boot) = boot else {
        log::warn!("this boot is not recorded");
        return;
    };
    let Some(took) = took(boot, started) else { return };
    let at = boot.at;
    let recorded = shared.write_unless_stopped(|core| {
        // The OS clock jitters by a second between reads on some systems: the same boot is one row.
        match core.store.boots(at.minus(SAME_START_MS), at.plus(SAME_START_MS)) {
            Ok(recent) if recent.is_empty() => {}
            Ok(_) => return false,
            Err(e) => {
                log::error!("this boot is not recorded, because the earlier ones could not be read: {e}");
                return false;
            }
        }
        let record = BootRecord {
            at,
            boot_secs: took,
            ready_secs: None,
        };
        if let Err(e) = core.store.put_boot(&record) {
            log::error!("this boot could not be recorded: {e}");
            return false;
        }
        true
    });
    let Some(took) = took.filter(|_| recorded == Some(true)) else {
        return;
    };
    let mut tracker = SettleTracker::new(started, SETTLE_CPU, SETTLE_HOLD_MS);
    let mut seen = Timestamp(0);
    while Instant::now() < deadline && !shared.stopped() {
        let ended = shared.write_unless_stopped(|core| {
            let secs = settled(&mut tracker, &mut seen, &core.recent)?;
            if let Err(e) = core.store.set_boot_ready(at, took + secs) {
                log::error!("how long this boot took could not be recorded: {e}");
            }
            Some(())
        });
        if ended.flatten().is_some() {
            return;
        }
        wait(shared, Duration::from_secs(5));
    }
}

fn wait(shared: &Shared, d: Duration) {
    let mut waited = Duration::ZERO;
    while waited < d && !shared.stopped() {
        std::thread::sleep(Duration::from_millis(250));
        waited += Duration::from_millis(250);
    }
}

/// The background thread: looks at the last start, then every [`BACKGROUND_EVERY`] (inside the maintenance windows) compares the software
/// lists. On a data folder of its own (tests, `PADDOCK_DYNO_DATA_DIR`) only the first.
pub fn run(shared: &Arc<Shared>, tools: Arc<dyn ToolRunner>, os: &'static str) {
    // Watching for the desktop to settle can take minutes, and Windows' log many seconds; neither must delay the checks below or a stop.
    let s = shared.clone();
    let look = std::thread::Builder::new().name("dyno-boot".into()).spawn(move || {
        dyno_platform::priority::lower_current_thread();
        look_at_start(&s, tools.as_ref(), os)
    });
    if let Err(e) = look {
        log::error!("the last start of the computer is not looked at, because no thread could be started: {e}");
    }
    if !shared.extras.own_folder {
        return;
    }
    wait(shared, FIRST_RUN_AFTER);
    while !shared.stopped() {
        if maintenance_open(shared) {
            record_changes(shared);
            wait(shared, BACKGROUND_EVERY);
        } else {
            // Closed: look again in a few minutes.
            wait(shared, Duration::from_secs(5 * 60));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dyno_core::ports::PlatformError;
    use dyno_platform::runner::{Tool, ToolOutput};
    use std::sync::atomic::AtomicI64;

    const MINUTE: i64 = 60 * SECOND;

    fn sample(at: i64, cpu: f32) -> SystemSample {
        let mut sample = dyno_platform::fake::quiet_sample(Timestamp(at));
        sample.cpu.total = cpu;
        sample
    }

    /// A list that is kept without its changes hides them for good (R27).
    #[test]
    fn a_list_is_kept_only_with_its_changes() {
        let store = Store::memory().unwrap();
        let list = |ids: &[&str]| {
            Some(Startup {
                entries: ids.iter().map(|id| (id.to_string(), id.to_string())).collect(),
                unread: BTreeSet::new(),
            })
        };
        let kept = || last_list::<Vec<(String, String)>>(&store, KEY_STARTUP).unwrap().unwrap().len();
        keep_changes(&store, None, list(&["a"]), Timestamp(DAY)).unwrap();
        assert_eq!(kept(), 1);
        store.loses("changes");
        assert!(keep_changes(&store, None, list(&["a", "b"]), Timestamp(2 * DAY)).is_err());
        assert_eq!(kept(), 1, "the next look finds \"b\" again");
    }

    /// On a PC with Fast Startup the counter goes on for weeks (889, 1980).
    #[test]
    fn the_last_start_is_the_newer_of_counter_and_log() {
        let (old, new) = (Timestamp(0), Timestamp(21 * DAY));
        let start = |at, is_exact| Some(Started { at, is_exact });
        assert_eq!(newest_start(Some(old), Some(new)), start(new, false));
        assert_eq!(newest_start(Some(new), Some(old)), start(new, true), "the log has no newer one");
        assert_eq!(newest_start(Some(new), Some(new.plus(20 * SECOND))), start(new, true), "one start");
        assert_eq!(newest_start(Some(new), None), start(new, true));
        assert_eq!(newest_start(None, Some(new)), start(new, false));
        assert_eq!(newest_start(None, None), None);
    }

    /// 889: a shelf "until the computer restarts" ends when nobody can say whether it did.
    #[test]
    fn a_shelf_until_a_restart_ends_after_one_or_when_nobody_knows() {
        let (began, dyno) = (Timestamp(DAY), Timestamp(2 * DAY));
        let ends = |at: Option<Timestamp>, unread: Option<&str>| {
            let last = LastStart {
                newest: at.map(|at| Started { at, is_exact: true }),
                unread: unread.map(str::to_owned),
            };
            last.shelves_end(dyno)
        };
        assert_eq!(ends(Some(began), None), began);
        assert_eq!(ends(Some(began), Some("denied")), dyno, "there may be a newer start");
        assert_eq!(ends(None, Some("denied")), dyno);
        assert_eq!(ends(None, None), dyno);
    }

    #[test]
    fn the_time_that_windows_log_takes_is_no_part_of_the_start() {
        struct Slow(AtomicI64);
        impl ToolRunner for Slow {
            fn run_tool(&self, _: &Tool, _: Duration) -> Result<ToolOutput, PlatformError> {
                self.0.fetch_add(45 * SECOND, Ordering::SeqCst);
                Ok(ToolOutput {
                    ok: true,
                    stdout: String::new(),
                    error: String::new(),
                })
            }
        }
        let tools = Slow(DAY.into());
        let clock = || Timestamp(tools.0.load(Ordering::SeqCst));
        let (dyno, _) = both_starts(clock, &tools, "windows");
        assert_eq!(clock(), Timestamp(DAY + 45 * SECOND), "the log was asked");
        // The computer started 30 s before Dyno, and it was calm from the fifth second of Dyno on (1167).
        let boot = Started {
            at: Timestamp(DAY - 30 * SECOND),
            is_exact: true,
        };
        assert_eq!(took(boot, dyno), Some(Some(30.0)));
        let recent = (0..=45).map(|sec| sample(DAY + sec * SECOND, if sec < 5 { 90.0 } else { 3.0 }));
        let (mut tracker, mut seen) = (SettleTracker::new(dyno, SETTLE_CPU, SETTLE_HOLD_MS), Timestamp(0));
        assert_eq!(settled(&mut tracker, &mut seen, &recent.collect()), Some(5.0));
    }

    #[test]
    fn each_sample_is_looked_at_once() {
        let (mut tracker, mut seen) = (SettleTracker::new(Timestamp(0), SETTLE_CPU, SETTLE_HOLD_MS), Timestamp(0));
        let mut recent = VecDeque::new();
        let mut comes = |recent: &mut VecDeque<SystemSample>, secs: std::ops::RangeInclusive<i64>, cpu: f32| {
            recent.extend(secs.map(|sec| sample(sec * SECOND, cpu)));
            settled(&mut tracker, &mut seen, recent)
        };
        assert_eq!(comes(&mut recent, 1..=20, 3.0), None);
        assert_eq!(comes(&mut recent, 21..=21, 90.0), None);
        assert_eq!(comes(&mut recent, 22..=52, 3.0), Some(22.0));
    }

    #[test]
    fn a_start_is_recorded_soon_after_it_and_its_length_only_when_it_is_known() {
        let boot = |is_exact| Started {
            at: Timestamp(DAY),
            is_exact,
        };
        assert_eq!(took(boot(true), Timestamp(DAY + MINUTE)), Some(Some(60.0)));
        assert_eq!(took(boot(false), Timestamp(DAY + MINUTE)), Some(None));
        assert_eq!(took(boot(true), Timestamp(DAY + 16 * MINUTE)), None, "only Dyno was started again");
        assert_eq!(took(boot(true), Timestamp(DAY - 1)), None);
    }
}
