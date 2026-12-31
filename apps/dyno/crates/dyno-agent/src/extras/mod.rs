//! The extras (WP-13) on the agent side: runs the read-only OS tools behind a [`ToolRunner`],
//! keeps the few results worth caching, records the changes the "What changed" timeline needs, and answers the requests.
//! Everything is observe-only: nothing here moves or removes a file ([`finder`] only lists).

pub mod finder;

use crate::agent::{lock, now, Shared};
use crate::helper_first::HelperPort;
use crate::helper_readers::extras::HelperExtras;
use dyno_core::extras::boot::{self, BootReport, BootRow, SettleTracker};
use dyno_core::extras::changes::{diff_software, diff_startup, timeline, Change, ChangesQuery};
use dyno_core::extras::gpu::GpuReport;
use dyno_core::extras::sleep::SleepReport;
use dyno_core::extras::software::{render_report, validate_destination, InventoryFormat, SoftwareInventory, SoftwareItem};
use dyno_core::extras::usage::{self, UsageReport};
use dyno_core::metrics::Reading;
use dyno_core::protocol::{AgentError, BootRecord, ErrorCode, Reply, Request, SavedInventory};
use dyno_core::read_via::ReadVia;
use dyno_core::time::{Timestamp, DAY, HOUR, SECOND};
use dyno_platform::runner::{SystemRunner as OsRunner, ToolRunner};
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

const KEY_SOFTWARE: &str = "changes.software";
const KEY_STARTUP: &str = "changes.startup";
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

/// So long after a reading in the background the page that waits for it gets what it brought. The page asks every ten seconds. Later it is
/// somebody else who asks, and wants to know what is there then.
const AWAITED: Duration = Duration::from_secs(60);

/// The software list as it was read last in this run.
struct KeptSoftware {
    since: Instant,
    read_at: Timestamp,
    /// The page waits for it: it got the list of an earlier run, and this one was read for it meanwhile.
    is_awaited: bool,
    list: SoftwareInventory,
}

impl KeptSoftware {
    /// The list with the time of its reading, so that nobody takes it for one that was read for them. `None` when it is older than this.
    fn given(&self, longest: Duration) -> Option<SoftwareInventory> {
        (self.since.elapsed() < longest).then(|| SoftwareInventory {
            read_at: Some(self.read_at),
            ..self.list.clone()
        })
    }
}

/// See the module docs.
pub struct ExtrasCentre {
    tools: Mutex<Arc<dyn ToolRunner>>,
    os: Mutex<&'static str>,
    own_folder: bool,
    software: Arc<Mutex<Option<KeptSoftware>>>,
    /// A read of the software list for the saved one is under way in the background.
    software_refreshing: Arc<std::sync::atomic::AtomicBool>,
    /// When and why that read brought nothing, until the page has got it.
    software_failed: Arc<Mutex<Option<(Instant, String)>>>,
    /// [`AWAITED`]; a test waits less.
    awaited: Mutex<Duration>,
    /// Its thread, so a test can wait for it to end.
    software_thread: Mutex<Option<std::thread::JoinHandle<()>>>,
    /// The readings the helper can give better (what keeps Windows awake); none until the agent is
    /// composed with a helper port ([`ExtrasCentre::use_helper`]), and then everything is read on this computer as before.
    pub(crate) helper: Mutex<Option<HelperExtras>>,
    /// The port the helper readings go through, to ask whether the helper changed since a report was made.
    helper_port: Mutex<Option<Arc<dyn HelperPort>>>,
    counter: AtomicU64,
}

impl ExtrasCentre {
    /// The real tools. `own_folder` is whether this agent uses the real data folder; only then do background checks run.
    pub fn new(own_folder: bool) -> ExtrasCentre {
        ExtrasCentre {
            tools: Mutex::new(Arc::new(OsRunner)),
            os: Mutex::new(std::env::consts::OS),
            own_folder,
            software: Arc::new(Mutex::new(None)),
            software_refreshing: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            software_failed: Arc::new(Mutex::new(None)),
            awaited: Mutex::new(AWAITED),
            software_thread: Mutex::new(None),
            helper: Mutex::new(None),
            helper_port: Mutex::new(None),
            counter: AtomicU64::new(1),
        }
    }

    /// Waits for the background read of the software list (started to replace a saved list), if one is running.
    pub fn wait_background_software(&self) {
        let handle = lock(&self.software_thread).take();
        if let Some(h) = handle {
            let _ = h.join();
        }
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
            return dyno_platform::extras::sleep_report(tools.as_ref(), os);
        };
        let mut via = ReadVia::Local;
        // This runs as the job a person started (the Sleep tab's refresh): a helper left alone after a hang is asked again now.
        h.wakes.retry_now();
        let mut report = dyno_platform::extras::sleep_report_with(tools.as_ref(), os, &mut || {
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
        *lock(&self.software) = None;
    }

    /// Tests: how long the page gets what was read for it in the background.
    pub fn use_awaited(&self, longest: Duration) {
        *lock(&self.awaited) = longest;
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
const SAVED_FORMAT: u32 = 1;

/// The software list as read now, or from the last ten minutes. Always a list that was read in this run (the changes timeline
/// compares it with the last baseline, which a saved list would make look like nothing changed).
pub fn software(shared: &Shared) -> SoftwareInventory {
    let x = &shared.extras;
    if let Some(list) = lock(&x.software).as_ref().and_then(|kept| kept.given(SOFTWARE_TTL)) {
        return list;
    }
    read_software(&x.software, false, x.tools(), x.os(), shared.cache.as_ref())
}

/// Reads the list from the system, remembers it for [`SOFTWARE_TTL`] and keeps it for the next run.
fn read_software(
    memory: &Mutex<Option<KeptSoftware>>,
    is_awaited: bool,
    tools: Arc<dyn ToolRunner>,
    os: &'static str,
    cache: Option<&crate::cache::Cache>,
) -> SoftwareInventory {
    let list = dyno_platform::extras::software_list(tools.as_ref(), os);
    if list.unavailable.is_none() {
        *lock(memory) = Some(KeptSoftware {
            since: Instant::now(),
            read_at: now(),
            is_awaited,
            list: list.clone(),
        });
        if let (Some(cache), Ok(json)) = (cache, serde_json::to_string(&list)) {
            cache.put_view(SAVED_SOFTWARE, SAVED_FORMAT, json);
        }
    }
    list
}

/// The software list for the Extras page. Before the first read of this run, the list an earlier run saved answers at once (with
/// `saved_at`) and the system is read again in the background, so asking again a moment later gives the fresh one. Otherwise the person
/// wants to know what is there now, so the system is read, however new the kept list is.
pub fn software_for_page(shared: &Shared) -> SoftwareInventory {
    let x = &shared.extras;
    let longest = *lock(&x.awaited);
    let first_of_this_run = lock(&x.software).is_none();
    let saved = first_of_this_run.then(|| saved_software(shared)).flatten();
    let Some(mut saved) = saved else {
        let awaited = lock(&x.software)
            .as_mut()
            .and_then(|kept| std::mem::take(&mut kept.is_awaited).then(|| kept.given(longest)).flatten());
        return awaited.unwrap_or_else(|| read_software(&x.software, false, x.tools(), x.os(), shared.cache.as_ref()));
    };
    // It is said once, and the page asks no more. Whoever wants to try again asks, and the system is read again.
    if let Some((_, why)) = lock(&x.software_failed).take().filter(|(since, _)| since.elapsed() < longest) {
        saved.unavailable = Some(why);
        return saved;
    }
    if !x.software_refreshing.swap(true, std::sync::atomic::Ordering::SeqCst) {
        let (memory, failed, tools, os, cache, flag) = (
            x.software.clone(),
            x.software_failed.clone(),
            x.tools(),
            x.os(),
            shared.cache.clone(),
            x.software_refreshing.clone(),
        );
        let spawned = std::thread::Builder::new().name("dyno-software-refresh".into()).spawn({
            let flag = flag.clone();
            move || {
                match read_software(&memory, true, tools, os, cache.as_ref()).unavailable {
                    None => log::info!("Installed software listed again in the background"),
                    Some(why) => {
                        log::warn!("Installed software could not be listed again in the background: {why}");
                        *lock(&failed) = Some((Instant::now(), why));
                    }
                }
                flag.store(false, std::sync::atomic::Ordering::SeqCst);
            }
        });
        match spawned {
            Ok(h) => *lock(&x.software_thread) = Some(h),
            Err(e) => {
                *lock(&x.software_failed) = Some((Instant::now(), format!("Dyno could not begin to read it: {e}")));
                flag.store(false, std::sync::atomic::Ordering::SeqCst);
            }
        }
    }
    saved
}

/// The list an earlier run saved, with the time it was saved; `None` when there is none or it does not parse.
fn saved_software(shared: &Shared) -> Option<SoftwareInventory> {
    let (format, at, data) = shared.cache.as_ref()?.view(SAVED_SOFTWARE)?;
    if format != SAVED_FORMAT {
        return None;
    }
    let parsed: SoftwareInventory = serde_json::from_str(&data).ok()?;
    // Bound it again as the system's answer is: the file is not trusted more.
    let mut list = SoftwareInventory::from_items(parsed.items);
    list.saved_at = Some(Timestamp(at));
    Some(list)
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
    let list = software(shared);
    let startup: Option<Vec<(String, String)>> = lock(&shared.ports.startup)
        .list()
        .ok()
        .map(|v| v.into_iter().map(|e| (e.id, e.name)).collect());
    let core = lock(&shared.core);
    let store = &core.store;
    let mut found: Vec<Change> = Vec::new();
    let mut baseline = false;
    if list.unavailable.is_none() {
        match store
            .meta(KEY_SOFTWARE)
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str::<Vec<SoftwareItem>>(&s).ok())
        {
            Some(prev) => found.extend(diff_software(&prev, &list.items, t)),
            None => baseline = true,
        }
        if let Ok(json) = serde_json::to_string(&list.items) {
            let _ = store.set_meta(KEY_SOFTWARE, &json);
        }
    }
    if let Some(now_list) = startup {
        match store
            .meta(KEY_STARTUP)
            .ok()
            .flatten()
            .and_then(|s| serde_json::from_str::<Vec<(String, String)>>(&s).ok())
        {
            Some(prev) => found.extend(diff_startup(&prev, &now_list, t)),
            None => baseline = true,
        }
        if let Ok(json) = serde_json::to_string(&now_list) {
            let _ = store.set_meta(KEY_STARTUP, &json);
        }
    }
    if baseline && store.meta(KEY_SINCE).ok().flatten().is_none() {
        let _ = store.set_meta(KEY_SINCE, &t.millis().to_string());
    }
    if !found.is_empty() {
        if let Err(e) = store.put_changes(&found, t) {
            log::error!("dyno-agent: could not store changes: {e}");
        }
    }
}

/// Boot history and what slowed the last start (runs OS tools).
pub fn boot_report(shared: &Shared) -> Result<BootReport, AgentError> {
    let x = &shared.extras;
    let facts = dyno_platform::extras::boot_facts(x.tools().as_ref(), x.os(), computer_started());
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
        last_total_secs: facts.total_secs,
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
    let text = render_report(format, now(), &crate::inventory::get(shared), &software(shared));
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

/// When the computer started, when the system says it.
fn computer_started() -> Option<Timestamp> {
    let secs = sysinfo::System::boot_time()
        .inspect_err(|why| log::warn!("the time when the computer started is unavailable (sysinfo): {why}"))
        .ok()?;
    let millis = i64::try_from(secs).ok()?.checked_mul(SECOND)?;
    (millis > 0).then_some(Timestamp(millis))
}

/// Records this boot (once) and finds when the desktop settled after login, so Boot analysis has a history. Runs once at
/// agent start; a restart of the agent in the middle of a session records nothing.
fn record_boot(shared: &Shared) {
    let Some(Timestamp(boot_ms)) = computer_started() else {
        log::warn!("this boot is not recorded");
        return;
    };
    let started = now();
    if started.millis() - boot_ms > BOOT_WINDOW_MS || started.millis() < boot_ms {
        return;
    }
    let at = Timestamp(boot_ms);
    {
        let core = lock(&shared.core);
        // The OS clock jitters by a second between reads on some systems: the same boot is one row.
        let recent = core
            .store
            .boots(at.minus(5 * 60 * SECOND), at.plus(5 * 60 * SECOND))
            .unwrap_or_default();
        if !recent.is_empty() {
            return;
        }
        let record = BootRecord {
            at,
            boot_secs: Some(((started.millis() - boot_ms) as f32) / 1000.0),
            ready_secs: None,
        };
        if core.store.put_boot(&record).is_err() {
            return;
        }
    }
    let mut tracker = SettleTracker::new(started, SETTLE_CPU, SETTLE_HOLD_MS);
    let deadline = Instant::now() + SETTLE_WITHIN;
    while Instant::now() < deadline && !shared.stopped() {
        let cpu = lock(&shared.core).recent.back().map(|s| (s.at, s.cpu.total));
        if let Some((sample_at, total)) = cpu {
            if let Some(secs) = tracker.observe(sample_at, total) {
                let secs = secs + ((started.millis() - boot_ms) as f32) / 1000.0;
                let _ = lock(&shared.core).store.set_boot_ready(at, secs);
                return;
            }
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

/// The background thread: records the boot, then every [`BACKGROUND_EVERY`] (inside the maintenance windows) checks the
/// compares the software lists. Does nothing on a data folder of its own (tests, `PADDOCK_DYNO_DATA_DIR`).
pub fn run(shared: &Arc<Shared>) {
    if !shared.extras.own_folder {
        return;
    }
    // Watching for the desktop to settle can take minutes; it must not delay the checks below.
    let s = shared.clone();
    let _ = std::thread::Builder::new().name("dyno-boot".into()).spawn(move || {
        dyno_platform::priority::lower_current_thread();
        record_boot(&s)
    });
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
