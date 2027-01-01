//! Settings ▸ Storage: what Debrief keeps on disk, and clearing it.
//!
//! Categories ([`model::CategoryId`]): temporary copies of opened bundles, the webview's caches and
//! are `cache` (rebuilt when needed, cleared together by
//! "Clear cache"); the internal browser's profile, Debrief's logs, error
//! snapshots, session backups and (once they exist) persistent stores are `data` (each cleared on its own,
//! after a confirmation in the UI).
//!
//! Folders come from [`crate::app_dirs`] (and `share::bundles_root` for the bundles, below the local data folder); the UI only ever
//! names category ids, never paths. Sizes are computed off the UI thread with a bounded traversal
//! ([`walk`]); clearing runs as a background task (progress, stoppable from the tray) and deletes only
//! inside each category's canonical root, never follows links, skips and reports files in use, and keeps
//! today's log and this run's sessions ([`plan`]).
//!
//! Commands: `storage_usage`, `storage_clear`, `storage_reveal`.

use crate::app::App;
pub mod model;
pub mod plan;
pub mod stores;
pub mod walk;

use crate::activity::{domain_event, OpId};
use crate::jobs::{Controls, Done, JobKind, JobProgress, JobResult, JobSpec};
use crate::lifecycle::Lifecycle;
use crate::{err, CmdResult};
use model::{CategoryClearResult, CategoryId, StorageClearResult, StorageUsage};
use plan::{Category, Folders, Guard, Step};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use walk::Budget;

/// When this process started (whole seconds, rounded down), so files of this run are recognised.
fn session_start() -> Option<SystemTime> {
    crate::lifecycle::os_probe(std::process::id())
        .started()
        .map(|secs| UNIX_EPOCH + Duration::from_secs(secs))
}

/// Resolves every folder of the categories (see the module docs).
fn folders(app: &App) -> Folders {
    let log = crate::app_dirs::log(app).ok();
    Folders {
        bundles: crate::share::bundles_root(),
        webview: crate::app_dirs::webview_data(app).ok(),
        data: crate::app_dirs::data(app).ok(),
        active_log: log.as_deref().map(crate::logging::active_log_file),
        log,
        session_start: session_start(),
        main_instance: Some(app.state::<crate::instance::SingleInstance>().0),
        waiting_sessions: app.state::<Lifecycle>().waiting_folders(),
        bundle_sources: app.state::<Lifecycle>().session_sources(&process_alive),
    }
}

/// Every category's row, sized within one shared budget.
fn usage_of(categories: &[Category], budget: &mut Budget) -> StorageUsage {
    let rows: Vec<_> = categories.iter().map(|c| plan::usage(c, budget)).collect();
    StorageUsage {
        total_bytes: rows.iter().map(|r| r.bytes).sum(),
        capped: rows.iter().any(|r| r.capped),
        categories: rows,
    }
}

/// Shows how far a clean-up of `total` items is: the part that is done, and in words what it is looking at meanwhile.
fn steps(ctx: &crate::jobs::JobCtx, total: usize) -> impl FnMut(Step) + '_ {
    let mut done = 0usize;
    let mut looked = Looked::default();
    move |step| match step {
        Step::Looked(n) => ctx.message(&format!(
            "Looking at what goes: {} files and folders so far",
            debrief_plugin_api::units::count(looked.in_all(n))
        )),
        Step::Item => {
            done += 1;
            ctx.progress(JobProgress::fraction(done as f32 / total.max(1) as f32));
        }
    }
}

/// Counts on over the items of a clean-up, each of which counts from its own beginning.
#[derive(Default)]
struct Looked {
    before: u64,
    now: u64,
}

impl Looked {
    fn in_all(&mut self, n: u64) -> u64 {
        if n <= self.now {
            self.before += self.now;
        }
        self.now = n;
        self.before + n
    }
}

/// How many items clearing `ids` goes through.
fn items_of(categories: &[Category], ids: &[CategoryId]) -> usize {
    categories.iter().filter(|c| ids.contains(&c.id)).map(|c| c.items.len()).sum()
}

/// Asks for each item, as it goes, whether it may: of the saved sessions that is the lifecycle's to say.
fn guard(life: &Lifecycle) -> impl Fn(CategoryId, &std::path::Path, &mut dyn FnMut()) -> Result<(), String> + '_ {
    |id, path, remove| match id {
        CategoryId::Sessions => life.remove_session(path, false, remove),
        CategoryId::WaitingSessions => life.remove_session(path, true, remove),
        CategoryId::BundleExtracts | CategoryId::WebviewCache | CategoryId::Logs | CategoryId::ErrorSnapshots | CategoryId::Stores => {
            remove();
            Ok(())
        }
    }
}

/// Clears `ids` among `categories` in order; `step` says how far it is.
fn clear_all(
    categories: &[Category],
    ids: &[CategoryId],
    cancel: &AtomicBool,
    step: &mut dyn FnMut(Step),
    guard: &Guard,
) -> StorageClearResult {
    let mut results: Vec<CategoryClearResult> = Vec::new();
    let mut cancelled = false;
    for id in ids {
        if cancel.load(Ordering::Relaxed) {
            cancelled = true;
            break;
        }
        let result = match categories.iter().find(|c| c.id == *id) {
            Some(c) => plan::clear(c, cancel, step, guard),
            // Not on this computer (e.g. no stores yet): nothing to clear.
            None => CategoryClearResult::new(*id),
        };
        results.push(result);
    }
    StorageClearResult {
        freed_bytes: results.iter().map(|r| r.freed_bytes).sum(),
        cancelled: cancelled || results.iter().any(|r| r.cut_short),
        categories: results,
    }
}

/// The single clear slot (one clear at a time), managed on first use.
#[derive(Default)]
pub struct StorageJobs {
    running: Mutex<bool>,
}

/// Holds the slot while a clear runs; releases it when dropped. The clear itself is a maintenance job.
struct Job {
    app: App,
    cancel: Arc<AtomicBool>,
}

impl Job {
    fn begin(app: &App) -> CmdResult<Job> {
        let jobs = app.state::<StorageJobs>();
        let mut running = crate::sync::lock(&jobs.running);
        if *running {
            return Err("Debrief is already clearing its storage; wait for it to finish".into());
        }
        *running = true;
        Ok(Job {
            app: app.clone(),
            cancel: Arc::new(AtomicBool::new(false)),
        })
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        let jobs = self.app.state::<StorageJobs>();
        *crate::sync::lock(&jobs.running) = false;
    }
}

/// What Debrief stores, per category (sizes are lower bounds when `capped`).
pub async fn storage_usage(app: App) -> CmdResult<StorageUsage> {
    crate::error::lift(
        crate::runtime::spawn_blocking(move || {
            let folders = folders(&app);
            usage_of(&plan::categories(&folders), &mut Budget::standard())
        })
        .await
        .map_err(err),
    )
}

/// Starts clearing the categories `ids` (validated here) as a background maintenance job and returns it at
/// once: Settings may be closed meanwhile. What was freed and what stayed, per category, is the job's result
/// (`jobs_wait`; "Finished · View" opens Settings ▸ Storage with it).
pub async fn storage_clear(app: App, op: OpId, ids: Vec<String>) -> CmdResult<u64> {
    let ids = plan::parse_ids(&ids)?;
    let job = Job::begin(&app)?;
    let started = Instant::now();
    let names = ids.iter().map(|c| c.as_str()).collect::<Vec<_>>().join(",");
    let flag = job.cancel.clone();
    let spec = JobSpec::new(JobKind::Maintenance, "Clear Debrief's storage");
    crate::error::lift(
        crate::jobs::spawn(
            &app,
            spec,
            Controls::cancel(move || flag.store(true, Ordering::Relaxed)),
            move |ctx| {
                let folders = folders(&job.app);
                let categories = plan::categories(&folders);
                let life = job.app.state::<Lifecycle>();
                let step = &mut steps(ctx, items_of(&categories, &ids));
                let r = clear_all(&categories, &ids, &job.cancel, step, &guard(life));
                let freed = r.freed_bytes.to_string();
                let skipped = r.categories.iter().map(|c| c.skipped_count).sum::<u64>();
                let ms = started.elapsed().as_millis().to_string();
                domain_event(
                    "storage.cleared",
                    op.as_deref(),
                    &[
                        ("Categories", &names),
                        ("FreedBytes", &freed),
                        ("Skipped", &skipped.to_string()),
                        ("ElapsedMs", &ms),
                    ],
                );
                ctx.message(&cleared_line(r.freed_bytes, skipped));
                let cancelled = r.cancelled;
                let result = serde_json::to_value(&r).map_err(|e| e.to_string())?;
                Ok::<_, String>(Done::new(()).with_result(JobResult::Storage { result }).cancelled_if(cancelled))
            },
        )
        .map(|id| id.0),
    )
}

/// "Freed 12 MB; 3 items stayed": the line the job's message shows.
fn cleared_line(freed: u64, skipped: u64) -> String {
    let freed = debrief_plugin_api::units::bytes(freed);
    match skipped {
        0 => format!("Freed {freed}."),
        1 => format!("Freed {freed}; 1 item stayed (in use or not allowed)."),
        n => format!(
            "Freed {freed}; {} items stayed (in use or not allowed).",
            debrief_plugin_api::units::count(n)
        ),
    }
}

/// Shows a category's folder in the OS file manager; returns its path.
pub async fn storage_reveal(app: App, id: String) -> CmdResult<String> {
    let id = CategoryId::parse(&id).ok_or_else(|| "unknown storage category".to_string())?;
    let dir = crate::runtime::spawn_blocking(move || {
        let folders = folders(&app);
        plan::categories(&folders).into_iter().find(|c| c.id == id).and_then(|c| c.shown)
    })
    .await
    .map_err(err)?
    .ok_or_else(|| "Debrief cannot find this folder on this computer".to_string())?;
    if !dir.is_dir() {
        return Err(crate::CmdError::from(format!(
            "{} does not exist yet: Debrief has not stored anything there",
            dir.display()
        )));
    }
    open_in_file_manager(&dir).map_err(|e| format!("could not open the folder ({e}); it is at {}", dir.display()))?;
    Ok(dir.to_string_lossy().into_owned())
}

/// Starts the OS file manager on `dir` without waiting (see [`crate::opener`]).
fn open_in_file_manager(dir: &std::path::Path) -> std::io::Result<()> {
    crate::opener::start(&crate::opener::open_folder(crate::opener::Os::CURRENT, dir))
}

#[cfg(test)]
mod tests;

// ---- store folders (housekeeping) ----

const POLICY_FILE: &str = "storage-policy.json";
const POLICY_VERSION: u32 = 1;

/// Whether a Debrief process with this id may run (the owner of a scratch store folder): only a proven `Gone` says no, so a
/// store folder is never removed because the process table could not be read (rule 53; the one look the sweep uses).
pub(crate) fn process_alive(pid: u32) -> bool {
    // conformance: pid-liveness — a scratch folder's name holds only the owner's pid (no start time to compare); Unknown and Running keep it
    pid == std::process::id() || paddock_proc::presence(pid).may_be_alive()
}

fn store_root_of(app: &App) -> Option<PathBuf> {
    Some(app.state::<crate::AppState>().store_root.clone())
}

/// The store folders: size, last use and why each is kept or may go.
pub async fn storage_stores(app: App) -> CmdResult<stores::StoreFolders> {
    let Some(root) = store_root_of(&app) else {
        return Ok(stores::StoreFolders::default());
    };
    let life = app.state::<Arc<Lifecycle>>().clone();
    crate::sync::blocking("listing the stores", move || {
        let needs = stores::Needs {
            root: &root,
            life: &life,
            may_run: &process_alive,
        };
        stores::list(&needs, &mut Budget::standard()).map_err(|e| {
            crate::CmdError::new(
                crate::ErrorCode::Io,
                format!("The folder of the stores cannot be read: {}", walk::reason(&e)),
            )
            .hint("Check the rights on Debrief's data folder and try again.")
        })
    })
    .await
}

/// Starts removing the orphaned store folders `ids` (folder names from `storage_stores`) as a background maintenance job, which can be
/// cancelled, and returns it at once. Anything still needed stays, with why: the job's value is the [`stores::StoreClearResult`].
pub async fn storage_stores_clear(app: App, op: OpId, ids: Vec<String>) -> CmdResult<u64> {
    let job = Job::begin(&app)?;
    let flag = job.cancel.clone();
    let spec = JobSpec::new(JobKind::Maintenance, "Remove unused stores");
    crate::jobs::start_value(
        &app,
        spec,
        Controls::cancel(move || flag.store(true, Ordering::Relaxed)),
        move |ctx| {
            let result = match store_root_of(&job.app) {
                None => stores::StoreClearResult::default(),
                Some(root) => {
                    let needs = stores::Needs {
                        root: &root,
                        life: job.app.state::<Lifecycle>(),
                        may_run: &process_alive,
                    };
                    stores::clear(&needs, &ids, &job.cancel, &mut steps(ctx, ids.len()))
                }
            };
            domain_event(
                "storage.stores-cleared",
                op.as_deref(),
                &[
                    ("Removed", &result.removed.len().to_string()),
                    ("FreedBytes", &result.freed_bytes.to_string()),
                ],
            );
            ctx.message(&cleared_line(result.freed_bytes, result.skipped.len() as u64));
            let cancelled = result.cancelled;
            Ok(Done::new(result).cancelled_if(cancelled))
        },
    )
}

fn policy_store(app: &App) -> crate::config_store::ConfigStore {
    crate::config_store::ConfigStore::new(crate::app_dirs::config(app).ok())
}

/// The automatic clean-up policy (off by default).
pub async fn storage_policy(app: App) -> CmdResult<stores::StoragePolicy> {
    let policy = policy_store(&app).load(POLICY_FILE, POLICY_VERSION);
    crate::config_store::tell_troubles(&app);
    Ok(policy)
}

/// Sets the automatic clean-up policy; refused with what to enter when out of range.
pub async fn storage_set_policy(app: App, policy: stores::StoragePolicy) -> CmdResult<stores::StoragePolicy> {
    let policy = policy.checked().map_err(crate::CmdError::invalid)?;
    policy_store(&app)
        .save(POLICY_FILE, POLICY_VERSION, &policy)
        .map_err(|e| crate::CmdError::new(crate::ErrorCode::Io, format!("cannot save the setting: {e}")))?;
    Ok(policy)
}

/// At start-up: removes the store folders a crash left, then the orphaned ones the automatic clean-up may take, on a thread of its own.
/// What the saved sessions need is asked once here: when that is not known, every store would stay, so nothing is started and the answer
/// is `None`. Each store is asked about again as it goes.
pub(crate) fn clean_stores_at_start(
    config: Option<PathBuf>,
    root: &std::path::Path,
    life: &Arc<Lifecycle>,
) -> Option<std::thread::JoinHandle<()>> {
    if let Err(unread) = life.session_sources(&process_alive) {
        unread.log_kept_at_start("left-over store");
        return None;
    }
    let (root, life) = (root.to_path_buf(), life.clone());
    Some(std::thread::spawn(move || {
        crate::engine::sweep_scratch(&root, &life, &process_alive);
        auto_clean_stores(config, &root, &life);
    }))
}

/// At start-up, after the sweep: removes orphaned store folders unused for the policy's number of days.
fn auto_clean_stores(config: Option<PathBuf>, root: &std::path::Path, life: &Lifecycle) {
    let policy: stores::StoragePolicy = crate::config_store::ConfigStore::new(config).load(POLICY_FILE, POLICY_VERSION);
    if policy.auto_clean_days == 0 {
        return;
    }
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
    let needs = stores::Needs {
        root,
        life,
        may_run: &process_alive,
    };
    let r = stores::clear_unused_for(&needs, policy.auto_clean_days, now, &AtomicBool::new(false));
    if let Some(first) = r.skipped.first() {
        log::warn!(Kept = r.skipped.len() as u64; "The automatic clean-up kept a store it could not judge or remove: {}. The next start tries again", first.reason);
    }
    if !r.removed.is_empty() || !r.skipped.is_empty() {
        log::info!(Removed = r.removed.len() as u64, FreedBytes = r.freed_bytes, Kept = r.skipped.len() as u64; "Unused stores cleaned up");
    }
}
