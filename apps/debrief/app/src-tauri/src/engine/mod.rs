//! The engine of every window (ADR 0014 6c): the DuckDB store behind the store ports, hosted by the store
//! worker for all windows ([`WorkerHost`]; in process in tests), plus what stays in the app: the window's plugin
//! registry (tools, configuration parsers, marker kinds, plugin status) and its compiled profile.
//!
//! A window's store lives in a folder: a scratch folder under Debrief's data folder (`stores/<window>-…`) until the
//! user saves a project, or the project's own folder. The store is opened on first use, so a window that never
//! opens anything never starts the worker, and a missing libduckdb is an error of that command with a hint,
//! not of the app.
//!
//! - [`StoreHost`]: how stores are created and opened (port; the worker or in process).
//! - [`Engine`]: one window's store slot (open on first use, swap on opening a project).
//! - [`summary`]: the `WorkspaceSummary` the UI shows, from the store's summary and the host's profile.
//! - [`import`]: imports as jobs with progress, Cancel and the import report.

pub mod annotate;
pub mod import;
pub mod store_failure;
pub mod summary;

use crate::error::{CmdError, CmdResult};
use crate::lifecycle::keep::{Asks, HeldStore, Kept};
use crate::lifecycle::Lifecycle;
use crate::ErrorCode;
use debrief_core::package::ProjectManifest;
use debrief_core::ports::{ScreenStore, Store, StoreError, StoreResult};
use debrief_core::profile::CompiledProfile;
use debrief_core::redact::Redactor;
use debrief_core::{PluginRegistry, Profile};
use paddock_env::{there, There};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

/// A store, shared by the commands of one window.
pub(crate) type SharedStore = Arc<dyn ScreenStore>;

/// How stores are created and opened: the store worker in the app, the store in process in tests.
pub trait StoreHost: Send + Sync {
    /// A new, empty store in `dir` (whatever was there is replaced).
    fn create(&self, dir: &Path, profile: &Profile) -> StoreResult<SharedStore>;
    /// The store already in `dir` (a window restored after a restart).
    fn open(&self, dir: &Path, profile: &Profile) -> StoreResult<SharedStore>;
    /// A project: a `.debrief` folder in place, or an `.debriefz` extracted into a new folder under `dest_root`.
    fn open_project(&self, path: &Path, dest_root: &Path, profile: &Profile) -> StoreResult<(SharedStore, ProjectManifest)>;
    /// The installed third-party plugins that read files now (after a grant change or a removal), for hosts that
    /// start plugins themselves.
    fn set_third_party(&self, _plugins: Vec<debrief_store_client::protocol::ThirdPartyPlugin>) {}
    /// Starts what serves the stores ahead of the first one (a background thread calls it after the first paint).
    fn warm_up(&self) {}
    /// How often the process serving the stores was restarted (0 for a store in process).
    fn restarts(&self) -> usize {
        0
    }
}

/// The store worker of the app: one process for every window's store.
pub(crate) struct WorkerHost {
    worker: debrief_store_client::StoreWorker,
}

impl WorkerHost {
    /// The worker next to Debrief's executable (`DEBRIEF_STORE_WORKER` overrides it in a debug build only), with libduckdb from the installed
    /// resource folder `lib_dir` (installers), next to the worker, or from Debrief's own library path (development
    /// builds, `fetch-libduckdb.sh`). The worker starts the built-in plugins and the installed `third_party` ones
    /// for imports itself (ADR 0027), with `launch` (its cap and tuning from Settings ▸ Performance, ADR 0031) and
    /// `memory_listener` hearing its memory watcher. Its unfinished exports are noted in `part_notes`.
    pub(crate) fn new(
        disabled_plugins: Vec<String>,
        safe_mode: bool,
        lib_dir: Option<PathBuf>,
        part_notes: PathBuf,
        third_party: Vec<debrief_store_client::protocol::ThirdPartyPlugin>,
        launch: debrief_store_client::WorkerLaunch,
        memory_listener: Option<debrief_ipc::memory_watch::MemoryListener>,
    ) -> StoreResult<WorkerHost> {
        let exe = worker_binary();
        let mut cfg = debrief_store_client::WorkerConfig::new(&exe, Some(part_notes));
        cfg.memory_mode = launch.memory_mode;
        cfg.memory_cap = launch.memory_cap;
        cfg.tuning = launch.tuning;
        cfg.memory_listener = memory_listener;
        cfg.lib_dir = lib_dir.filter(|d| d.is_dir()).or_else(|| exe.parent().map(Path::to_path_buf));
        cfg.disabled_plugins = disabled_plugins;
        cfg.safe_mode = safe_mode;
        cfg.third_party = third_party;
        cfg.child_log = true;
        Ok(WorkerHost {
            worker: debrief_store_client::StoreWorker::new(cfg)?,
        })
    }

    /// The supervised worker (Settings ▸ Performance hands it new launch values).
    pub(crate) fn worker(&self) -> debrief_store_client::StoreWorker {
        self.worker.clone()
    }
}

/// Where the store worker's executable is: next to Debrief's own executable (`DEBRIEF_STORE_WORKER` names another one in a
/// debug build only; a release build ignores it, see `paddock_env::dev_override`).
pub(crate) fn worker_binary() -> PathBuf {
    worker_binary_with(cfg!(debug_assertions), std::env::var_os("DEBRIEF_STORE_WORKER"))
}

/// [`worker_binary`] for a given build mode and value of `DEBRIEF_STORE_WORKER`.
fn worker_binary_with(debug: bool, env: Option<std::ffi::OsString>) -> PathBuf {
    if let Some(p) = paddock_env::dev_override::resolve(debug, "DEBRIEF_STORE_WORKER", env) {
        return PathBuf::from(p);
    }
    let name = if cfg!(windows) {
        "debrief-store-worker.exe"
    } else {
        "debrief-store-worker"
    };
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(|d| d.join(name)))
        .unwrap_or_else(|| PathBuf::from(name))
}

impl WorkerHost {
    /// Opening a store is the user's own request (Open, Try again): a worker that was stopped after repeated failures
    /// gets another start, so "Try again" does what it says instead of repeating the quarantine message.
    fn lift_quarantine(&self) {
        if self.worker.status().state == debrief_ipc::supervisor::ChildState::Quarantined {
            log::info!("The store worker was stopped after repeated failures; starting it again on the user's request");
            self.worker.reset();
        }
    }
}

impl StoreHost for WorkerHost {
    fn create(&self, dir: &Path, profile: &Profile) -> StoreResult<SharedStore> {
        self.lift_quarantine();
        Ok(Arc::new(self.worker.open_store(dir, profile.clone(), true, None)?))
    }

    fn open(&self, dir: &Path, profile: &Profile) -> StoreResult<SharedStore> {
        self.lift_quarantine();
        Ok(Arc::new(self.worker.open_store(dir, profile.clone(), false, None)?))
    }

    fn open_project(&self, path: &Path, dest_root: &Path, profile: &Profile) -> StoreResult<(SharedStore, ProjectManifest)> {
        self.lift_quarantine();
        let (store, manifest) = self.worker.open_project(path, dest_root, profile.clone(), None)?;
        Ok((Arc::new(store), manifest))
    }

    fn restarts(&self) -> usize {
        self.worker.status().restarts
    }

    fn warm_up(&self) {
        let started = std::time::Instant::now();
        match self.worker.warm_up() {
            Ok(()) => log::info!(ElapsedMs = started.elapsed().as_millis() as u64; "Store worker started ahead of the first query"),
            Err(e) => log::warn!("The store worker did not start ahead of the first query: {e}"),
        }
    }

    fn set_third_party(&self, plugins: Vec<debrief_store_client::protocol::ThirdPartyPlugin>) {
        if let Err(e) = self.worker.set_third_party(plugins) {
            log::warn!("The store worker did not take the plugin change: {e}");
        }
    }
}

/// What the window's store folder is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum StoreKind {
    /// Debrief's own scratch folder for this window: it goes with the window, unless a saved session still needs it.
    Scratch,
    /// A project folder the user chose or opened (kept).
    Project,
}

/// Which store a window holds: a new number for every store the window opens, creates or is handed, so a table or a
/// job tied to one store can tell that the window now holds another (two stores can have the same catalogue
/// generation, and a freed store's address can be reused, so neither says it).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StoreId(u64);

impl std::fmt::Display for StoreId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.0)
    }
}

impl StoreId {
    /// The next identity; unique in the process.
    fn next() -> StoreId {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        StoreId(NEXT.fetch_add(1, Ordering::SeqCst))
    }

    /// An identity for tests that stand in for a store.
    #[cfg(test)]
    pub(crate) fn for_test(n: u64) -> StoreId {
        StoreId(n)
    }
}

struct Current {
    id: StoreId,
    store: SharedStore,
    kind: StoreKind,
    /// Says that it is open to whoever removes stores; none while the window has nobody to tell.
    held: Option<HeldStore>,
}

/// What a window has of a store. One value under one lock, so no store can come in between a check and the closing.
#[derive(Default)]
enum Slot {
    /// None yet: the first use makes one.
    #[default]
    Unused,
    Open(Current),
    /// The window was closed, or Debrief quits: final. A job that comes late gets [`window_closed`], never a new store.
    Closed,
}

impl Slot {
    fn open(&self) -> Option<&Current> {
        match self {
            Slot::Open(c) => Some(c),
            Slot::Unused | Slot::Closed => None,
        }
    }
}

/// The answer to whoever asks a closed window for its store: an end like a cancel, no failure.
fn window_closed() -> CmdError {
    CmdError::new(crate::ErrorCode::Cancelled, "this window was closed")
}

/// One window's store: opened (created) on first use in the window's scratch folder; replaced when a project
/// opens. Holding the slot's lock never spans a store call: commands clone the store and call it outside.
pub struct Engine {
    host: Arc<dyn StoreHost>,
    /// Where scratch stores of this window are made (`<data>/stores`).
    root: PathBuf,
    label: String,
    /// Who knows what the saved sessions need ([`Engine::kept_by`]). Without it no store is removed.
    life: std::sync::OnceLock<Arc<Lifecycle>>,
    current: RwLock<Slot>,
    /// The profile a new store starts with (the window's).
    profile: Mutex<Profile>,
    /// The parser library every store of the window reads with (ADR 0026; the app's, shared by all windows).
    parsers: Mutex<debrief_core::parser::ParserSetup>,
    /// Sources of the store read with a parser that has since changed (the last library change said so).
    stale_parsers: Mutex<usize>,
    /// The import report of the last import (load time, problems).
    last_report: Mutex<Option<debrief_core::ports::ImportReport>>,
    /// The running import's progress (`import_progress`), as its job last read it.
    progress: Mutex<debrief_core::workspace::ProgressSnapshot>,
    /// The store worker's restarts this window has checked the time order after.
    seen_restarts: std::sync::atomic::AtomicUsize,
    /// Where putting the events in time order stands (`crate::ordering`).
    pub(crate) ordering: Mutex<crate::ordering::State>,
}

/// Scratch folders made by this process (unique per window and store).
static NEXT_SCRATCH: AtomicU64 = AtomicU64::new(1);

impl Engine {
    pub(crate) fn new(host: Arc<dyn StoreHost>, root: PathBuf, label: &str, profile: Profile) -> Engine {
        Engine {
            root,
            label: label.to_string(),
            life: Default::default(),
            current: RwLock::default(),
            profile: Mutex::new(profile),
            parsers: Mutex::new(debrief_core::parser::ParserSetup::builtins()),
            stale_parsers: Mutex::new(0),
            last_report: Mutex::default(),
            progress: Mutex::new(debrief_core::workspace::ProgressSnapshot::stopped()),
            seen_restarts: std::sync::atomic::AtomicUsize::new(host.restarts()),
            ordering: Mutex::new(crate::ordering::State::default()),
            host,
        }
    }

    /// The window's stores are kept and removed with what `life` knows of the saved sessions. Once.
    pub(crate) fn kept_by(&self, life: &Arc<Lifecycle>) {
        let _ = self.life.set(life.clone()); // it has one already: the app's one
    }

    fn hold(&self, dir: &Path) -> Option<HeldStore> {
        self.life.get().map(|life| life.hold(dir))
    }

    /// The folder of this window's scratch stores.
    pub(crate) fn scratch_root(&self) -> &Path {
        &self.root
    }

    pub(crate) fn host(&self) -> &Arc<dyn StoreHost> {
        &self.host
    }

    /// The window's store, opened in a new scratch folder on first use.
    pub(crate) fn store(&self) -> CmdResult<SharedStore> {
        self.tagged_store().map(|(_, store)| store)
    }

    /// The window's store with its identity ([`StoreId`]): what a job tied to one store keeps to notice a replacement. An error
    /// that is a cancel ([`ErrorCode::Cancelled`](crate::ErrorCode::Cancelled)) once the window is closed.
    pub(crate) fn tagged_store(&self) -> CmdResult<(StoreId, SharedStore)> {
        if let Some(c) = crate::sync::read(&self.current).open() {
            return Ok((c.id, c.store.clone()));
        }
        let mut slot = crate::sync::write(&self.current);
        match &*slot {
            Slot::Open(c) => return Ok((c.id, c.store.clone())),
            Slot::Closed => return Err(window_closed()),
            Slot::Unused => {}
        }
        let dir = self.scratch_dir();
        let held = self.hold(&dir);
        let profile = crate::sync::lock(&self.profile).clone();
        let store = self.host.create(&dir, &profile).map_err(|e| unavailable(&e))?;
        self.hand_parsers(store.as_ref());
        self.new_ordering_episode();
        let id = StoreId::next();
        *slot = Slot::Open(Current {
            id,
            store: store.clone(),
            kind: StoreKind::Scratch,
            held,
        });
        Ok((id, store))
    }

    /// Another store in the window (opened, created, replaced or closed): a new ordering episode (`crate::ordering`,
    /// `Event::Opened`), so an earlier episode's Cancel or failure does not keep this store from being ordered.
    fn new_ordering_episode(&self) {
        let mut o = crate::sync::lock(&self.ordering);
        *o = crate::ordering::step(*o, crate::ordering::Event::Opened).0;
    }

    /// Hands the window's parser library to `store`; remembers how many of its sources need reading again.
    fn hand_parsers(&self, store: &dyn Store) {
        let setup = crate::sync::lock(&self.parsers).clone();
        match store.set_parsers(&setup) {
            Ok(stale) => {
                *crate::sync::lock(&self.stale_parsers) = match debrief_core::limits::found(&stale) {
                    debrief_core::ports::Total::Exact { n } => usize::try_from(n).unwrap_or(usize::MAX),
                    _ => stale.without_cuts("the number only asks to read again").len(),
                }
            }
            Err(e) => log::warn!("the parser library could not be handed to the store: {e}"),
        }
    }

    /// The parser library changed: new stores read with `setup`, and the open store is told at once.
    pub(crate) fn set_parsers(&self, setup: debrief_core::parser::ParserSetup) {
        *crate::sync::lock(&self.parsers) = setup;
        if let Some(store) = self.opened() {
            self.hand_parsers(store.as_ref());
        }
    }

    /// Sources of the open store read with a parser that has since changed.
    pub(crate) fn stale_parsers(&self) -> usize {
        *crate::sync::lock(&self.stale_parsers)
    }

    /// The stale sources were read again.
    pub(crate) fn clear_stale_parsers(&self) {
        *crate::sync::lock(&self.stale_parsers) = 0;
    }

    /// The store if one is open (no worker start): for cheap questions such as "is anything loaded".
    pub(crate) fn opened(&self) -> Option<SharedStore> {
        crate::sync::read(&self.current).open().map(|c| c.store.clone())
    }

    /// The folder that goes when the window lets go of its store: none for a project that the person opened.
    pub(crate) fn goes_with_its_store(&self) -> Option<PathBuf> {
        let slot = crate::sync::read(&self.current);
        slot.open()
            .filter(|c| Folder::of(c.kind) == Folder::Goes)
            .map(|c| c.store.store_dir())
    }

    /// The identity of the open store, if one is open (no worker start, nothing created): for a key that must not open a store.
    pub(crate) fn opened_id(&self) -> Option<StoreId> {
        crate::sync::read(&self.current).open().map(|c| c.id)
    }

    /// What the store's folder is (`None` before the first use).
    #[cfg(test)]
    pub(crate) fn kind(&self) -> Option<StoreKind> {
        crate::sync::read(&self.current).open().map(|c| c.kind)
    }

    /// A new folder's path. One that is there already is an earlier process's with the same number, and a session may name it.
    fn scratch_dir(&self) -> PathBuf {
        loop {
            let n = NEXT_SCRATCH.fetch_add(1, Ordering::SeqCst);
            let dir = self.root.join(format!("{}-{}-{n}", self.label, std::process::id()));
            // Where nobody can look, nothing can be made either: that says so to the user.
            if !matches!(there(dir.symlink_metadata()), There::Yes(_)) {
                return dir;
            }
        }
    }

    /// Where an opened `.debriefz` project is extracted (a new folder under the stores folder).
    pub(crate) fn unpack_root(&self) -> PathBuf {
        self.scratch_dir()
    }

    /// Makes `store` the window's store; the one before is closed (and its scratch folder deleted).
    /// An error like [`Engine::tagged_store`]'s when the window was closed meanwhile: the store is closed then, and its folder stays,
    /// because a saved session may name it (a start removes it when none does).
    pub(crate) fn replace(&self, store: SharedStore, kind: StoreKind) -> CmdResult<()> {
        self.hand_parsers(store.as_ref());
        self.new_ordering_episode();
        let held = self.hold(&store.store_dir());
        let next = Slot::Open(Current {
            id: StoreId::next(),
            store: store.clone(),
            kind,
            held,
        });
        let previous = {
            let mut slot = crate::sync::write(&self.current);
            (!matches!(*slot, Slot::Closed)).then(|| std::mem::replace(&mut *slot, next))
        };
        let Some(previous) = previous else {
            store.close();
            return Err(window_closed());
        };
        // Else a store that is let go of below would still be held here.
        drop(store);
        if let Slot::Open(p) = previous {
            let folder = Folder::of(p.kind);
            self.retire(p, folder);
        }
        Ok(())
    }

    /// Whether the store worker restarted since the last call (it reopened the store; an ordering it was running is
    /// gone, so the time order may be incomplete).
    pub(crate) fn worker_restarted(&self) -> bool {
        let now = self.host.restarts();
        now > self.seen_restarts.swap(now, std::sync::atomic::Ordering::SeqCst)
    }

    /// Opens the store already in `dir` (a restored window) as the window's store.
    /// While another process has its files locked, `again` is asked each time whether to try once more: the worker of a Debrief that
    /// was ended may need a moment to go.
    pub(crate) fn reopen(&self, dir: &Path, kind: StoreKind, mut again: impl FnMut() -> CmdResult<bool>) -> CmdResult<SharedStore> {
        let profile = crate::sync::lock(&self.profile).clone();
        // Until the window has it.
        let _held = self.hold(dir);
        let store = loop {
            match self.host.open(dir, &profile) {
                Ok(store) => break store,
                Err(StoreError::Locked(_))
                    if crate::lifecycle::sessions::planted("a_cancelled_wait_for_a_locked") && !again().unwrap_or(false) =>
                {
                    return Err(CmdError::new(ErrorCode::Busy, "locked"))
                }
                Err(StoreError::Locked(_)) if !crate::lifecycle::sessions::planted("a_locked_store_is_tried_again") && again()? => {}
                Err(e) => return Err(unavailable(&e)),
            }
        };
        self.replace(store.clone(), kind)?;
        Ok(store)
    }

    /// The profile new stores start with (after the window's profile changed).
    pub(crate) fn set_profile(&self, profile: Profile) {
        *crate::sync::lock(&self.profile) = profile;
    }

    pub(crate) fn profile(&self) -> Profile {
        crate::sync::lock(&self.profile).clone()
    }

    pub(crate) fn note_report(&self, report: debrief_core::ports::ImportReport) {
        *crate::sync::lock(&self.last_report) = Some(report);
    }

    pub(crate) fn note_progress(&self, p: debrief_core::workspace::ProgressSnapshot) {
        *crate::sync::lock(&self.progress) = p;
    }

    pub(crate) fn progress(&self) -> debrief_core::workspace::ProgressSnapshot {
        crate::sync::lock(&self.progress).clone()
    }

    pub(crate) fn last_report(&self) -> Option<debrief_core::ports::ImportReport> {
        crate::sync::lock(&self.last_report).clone()
    }

    /// Lets go of a store, and with [`Folder::Goes`] of its folder too, as soon as nobody works with the store any more: at once, or in a
    /// thread that waits for the last one. Until then the store counts as in use, whoever else wants to remove it.
    fn retire(&self, c: Current, folder: Folder) {
        if let Some(held) = &c.held {
            held.only_for_work();
        }
        if folder == Folder::Stays {
            c.store.close();
        }
        let mut leaving = Leaving {
            dir: c.store.store_dir(),
            store: Some(c.store),
            held: c.held,
            folder,
            life: self.life.get().cloned(),
            root: self.root.clone(),
            label: self.label.clone(),
        };
        if leaving.has_gone() {
            return;
        }
        let waits = std::thread::Builder::new()
            .name("debrief-store-leaves".into())
            .spawn(move || leaving.go_after_the_last(LONGEST_HELD));
        if let Err(e) = waits {
            log::warn!("Nobody can wait for the work with a window's store ({e}): it stays until the next start");
        }
    }

    /// Closes the store (the window closed). A scratch folder is deleted unless Debrief is quitting (then the
    /// session restores it).
    pub(crate) fn shutdown(&self, keep: bool) {
        let last = std::mem::replace(&mut *crate::sync::write(&self.current), Slot::Closed);
        if let Slot::Open(c) = last {
            let folder = if keep { Folder::Stays } else { Folder::of(c.kind) };
            self.retire(c, folder);
        }
    }
}

/// How long a store that its window let go of waits for the last one that works with it. Such work hears of the closed window within
/// seconds or is a single long call, so this is for one that hangs; its end removes nothing.
const LONGEST_HELD: Duration = Duration::from_secs(600);

/// What becomes of a store's folder when its window lets go of the store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Folder {
    Stays,
    /// When nothing else needs it.
    Goes,
}

impl Folder {
    fn of(kind: StoreKind) -> Folder {
        match kind {
            StoreKind::Scratch => Folder::Goes,
            StoreKind::Project => Folder::Stays,
        }
    }
}

/// A store that its window let go of. A job may still work with it, and a folder that is written to can't be removed whole: so a folder
/// that goes does so after the last call, also of a job that another window began.
struct Leaving {
    /// None once its last user has gone.
    store: Option<SharedStore>,
    held: Option<HeldStore>,
    dir: PathBuf,
    folder: Folder,
    life: Option<Arc<Lifecycle>>,
    root: PathBuf,
    label: String,
}

impl Leaving {
    /// One look: whether nothing is left to do. Else work still uses the store.
    fn has_gone(&mut self) -> bool {
        if let Some(store) = &mut self.store {
            // It stays so: only who has it can hand it on.
            if Arc::get_mut(store).is_none() {
                return false;
            }
            if self.folder == Folder::Goes {
                store.close();
            }
            // The window's hold on the store, before its folder goes.
            self.store = None;
            self.held = None;
        }
        self.folder == Folder::Stays || self.folder_has_gone()
    }

    /// Removes the folder when nothing else needs it. False while work that another window began uses it.
    fn folder_has_gone(&self) -> bool {
        let Some(life) = &self.life else {
            log::warn!("A window's store stays until the next start: whether a saved session needs it is not known");
            return true;
        };
        match life.free_store(&self.root, &self.dir, &Asks::Window(&self.label)) {
            Ok(free) => {
                if let Err(e) = free.set_aside().and_then(|store| store.remove(|dir| paddock_env::remove_tree(dir))) {
                    log::warn!("The folder of a window's store could not be removed ({e}); the next start tries again");
                }
            }
            Err(Kept::InUse) => return false,
            Err(why @ Kept::NotKnown(_)) => log::warn!("A window's store stays until a later start: {why}"),
            Err(why) => log::info!("A window's store stays: {why}"),
        }
        true
    }

    /// Waits for the last one that has the store. After `longest` the folder stays.
    fn go_after_the_last(mut self, longest: Duration) {
        let since = Instant::now();
        log::info!("A window's store waits for the work that still uses it");
        while !self.has_gone() {
            if since.elapsed() >= longest {
                log::warn!(WaitMs = since.elapsed().as_millis() as u64;
                    "A window's store is still in use by other work: its folder stays until the next start");
                if let Some(store) = &self.store {
                    store.close();
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        log::info!(WaitMs = since.elapsed().as_millis() as u64; "Nobody uses the window's store any more");
    }
}

impl Drop for Leaving {
    /// Nobody waits any more, and work still has the store: it counts as in use for the rest of this run, so that nothing removes its
    /// folder under that work.
    fn drop(&mut self) {
        if self.store.is_some() {
            std::mem::forget(self.held.take());
        }
    }
}

/// Removes the store folders in `root` that nothing needs (left by a crash or a busy folder). `may_run` looks at a process.
pub(crate) fn sweep_scratch(root: &Path, life: &Lifecycle, may_run: &dyn Fn(u32) -> bool) {
    paddock_env::test_guard::before_sweep(root);
    let entries = match there(std::fs::read_dir(root)) {
        There::Yes(entries) => entries,
        There::No => return,
        There::NotKnown(e) => {
            return log::warn!("The left-over stores could not be listed ({e}): none was removed; the next start tries again")
        }
    };
    // per-item: each one is asked about right before it goes; a start finds a handful.
    for entry in entries {
        let path = match entry.and_then(|e| Ok((e.file_type()?.is_dir(), e.path()))) {
            Ok((true, path)) => path,
            // A link is no store folder, whatever it points to.
            Ok((false, _)) => continue,
            Err(e) => {
                log::warn!("A left-over store could not be looked at ({e}) and stays; the next start tries again");
                continue;
            }
        };
        match life.free_store(root, &path, &Asks::CleanUp(may_run)) {
            Ok(free) => {
                if let Err(e) = free.set_aside().and_then(|store| store.remove(|dir| paddock_env::remove_tree(dir))) {
                    // The next start tries again.
                    log::debug!("a scratch store is still in use ({e})");
                }
            }
            Err(why @ Kept::NotKnown(_)) => log::warn!("A left-over store stays, and the next start tries again: {why}"),
            Err(_) => {}
        }
    }
}

/// The process id in a scratch folder's name (`<window>-<pid>-<n>`).
pub(crate) fn scratch_pid(path: &Path) -> Option<u32> {
    let name = path.file_name()?.to_str()?;
    let mut parts = name.rsplitn(3, '-');
    let _n = parts.next()?;
    parts.next()?.parse().ok()
}

/// A store that cannot be started: the worker is missing or failed to start (e.g. libduckdb missing).
fn unavailable(e: &StoreError) -> CmdError {
    match e {
        StoreError::Engine(raw) => worker_failure(raw),
        other => store_error(other.clone()),
    }
}

/// The error of a store worker that cannot start or stopped: a plain message and next step by cause, the raw chain and
/// the worker's recent standard error as the technical detail, and retryable (opening a store lifts a quarantine).
fn worker_failure(raw: &str) -> CmdError {
    let (cause, detail) = classify_worker_failure(raw);
    // Service health states the outage once (status bar, one notification); the error only points at it.
    crate::health::hub::report_store_failed(cause, &detail);
    let mut err = CmdError::new(ErrorCode::Unavailable, cause.message())
        .hint(cause.hint())
        .detail(Some(detail))
        .caused_by(crate::error::ServiceCause::Store);
    err.retryable = true;
    err
}

/// The cause of a store worker failure and its technical detail (the raw chain and the worker's recent standard error).
pub(crate) fn classify_worker_failure(raw: &str) -> (store_failure::StoreFailure, String) {
    let stderr = debrief_ipc::child_log::find("store-worker")
        .map(|l| l.tail_text())
        .unwrap_or_default();
    let cause = store_failure::StoreFailure::classify(raw, &stderr);
    let detail = if stderr.trim().is_empty() {
        raw.to_string()
    } else {
        format!("{raw}\n\n{}", stderr.trim_end())
    };
    (cause, detail)
}

/// Whether an engine error is the store worker's own failure (it did not start, stopped or was quarantined).
fn is_worker_failure(m: &str) -> bool {
    m.starts_with(debrief_store_client::client::CRASHED) || m.contains("store worker")
}

/// A store error as a command error (typed: the UI shows the message and offers Retry when retryable).
pub(crate) fn store_error(e: StoreError) -> CmdError {
    match e {
        StoreError::Unsupported { operation, phase } => CmdError::new(
            ErrorCode::Unsupported,
            format!("{operation} is not available yet with the new log store"),
        )
        .detail(Some(format!("planned for phase {phase}"))),
        StoreError::Invalid(m) => CmdError::invalid(m),
        StoreError::Query(q) => {
            let mut e = CmdError::invalid(q.message.clone()).field("ql");
            e.detail = serde_json::to_string(&q).ok();
            e
        }
        StoreError::NotFound(m) => CmdError::not_found(m),
        StoreError::Busy(m) => CmdError::busy(m),
        StoreError::Cancelled => CmdError::new(ErrorCode::Cancelled, "cancelled"),
        StoreError::Io(m) => CmdError::new(ErrorCode::Io, m),
        // The store worker failing is one condition however a call met it: one message, details folded away.
        StoreError::Engine(m) if is_worker_failure(&m) => worker_failure(&m),
        StoreError::Engine(m) => CmdError::new(ErrorCode::Failed, m),
        StoreError::Damaged(m) => {
            // Retrying reads the same damaged file.
            let mut e = CmdError::new(ErrorCode::Failed, m)
                .hint("Open the original log files again, or open the project's .debriefz export: its copy is intact.");
            e.retryable = false;
            e
        }
        StoreError::Locked(m) => {
            CmdError::new(ErrorCode::Busy, m).hint("Close the other Debrief window or program that has this project open, then try again.")
        }
        e @ (StoreError::EventGone(_) | StoreError::ResultGone | StoreError::RuleChanged) => CmdError::not_found(e.to_string()),
        e @ StoreError::PlaceNotKnown => CmdError::busy(e.to_string()),
    }
}

impl From<StoreError> for CmdError {
    fn from(e: StoreError) -> CmdError {
        store_error(e)
    }
}

/// The window's host side: its plugin registry (tools, configuration parsers, marker kinds, plugin status;
/// importers run in the store worker), its profile compiled with it, and the redacted view while it is on.
pub struct Host {
    pub(crate) registry: Arc<PluginRegistry>,
    compiled: RwLock<Arc<CompiledProfile>>,
    /// The redacted view's redactor (the profile's rules) while the user has it on; the store's replies that show
    /// event text pass through it ([`debrief_core::redact::view`]).
    view: RwLock<Option<Arc<Redactor>>>,
}

impl Host {
    pub(crate) fn new(registry: PluginRegistry, profile: Profile) -> anyhow::Result<Host> {
        let compiled = registry.compile_profile(profile)?;
        Ok(Host {
            registry: Arc::new(registry),
            compiled: RwLock::new(Arc::new(compiled)),
            view: RwLock::default(),
        })
    }

    /// Switches the redacted view on (with the profile's rules) or off. Fails, saying what to add, when the profile
    /// has no rules.
    pub(crate) fn set_redacted_view(&self, on: bool) -> anyhow::Result<()> {
        let view = if on {
            Some(Arc::new(debrief_core::redact::view_redactor(&self.compiled().profile.redact)?))
        } else {
            None
        };
        *crate::sync::write(&self.view) = view;
        Ok(())
    }

    /// The redacted view's redactor, when it is on.
    pub(crate) fn redacted_view(&self) -> Option<Arc<Redactor>> {
        crate::sync::read(&self.view).clone()
    }

    pub(crate) fn compiled(&self) -> Arc<CompiledProfile> {
        crate::sync::read(&self.compiled).clone()
    }

    /// Compiles `profile` with the window's plugins (fails like the store would: unknown fields, bad regexes).
    pub(crate) fn compile(&self, profile: Profile) -> anyhow::Result<CompiledProfile> {
        self.registry.compile_profile(profile)
    }

    /// The window's profile changed: a redacted view that is on takes the new rules (and goes off when the new
    /// profile has none).
    pub(crate) fn set_compiled(&self, compiled: CompiledProfile) {
        let mut view = crate::sync::write(&self.view);
        if view.is_some() {
            *view = match debrief_core::redact::view_redactor(&compiled.profile.redact) {
                Ok(r) => Some(Arc::new(r)),
                Err(e) => {
                    log::info!("The redacted view is off: {e}");
                    None
                }
            };
        }
        *crate::sync::write(&self.compiled) = Arc::new(compiled);
    }
}

/// Runs `f` with the window's store on the blocking pool (a store call may wait for the worker).
pub(crate) async fn with_store<T: Send + 'static>(
    win: &crate::windows::WindowState,
    f: impl FnOnce(&dyn ScreenStore) -> StoreResult<T> + Send + 'static,
) -> CmdResult<T> {
    let store = win.engine.store()?;
    crate::sync::blocking("the log store", move || f(store.as_ref()).map_err(CmdError::from)).await
}

#[cfg(test)]
pub(crate) mod local;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lifecycle::keep::tests::knows;

    /// A window's store has an identity that changes with the store, so a job tied to one store sees that the window now holds
    /// another (two stores can be at the same catalogue generation).
    #[test]
    fn the_window_store_has_an_identity_that_changes_when_the_store_is_replaced() {
        let state = crate::windows::tests::window_state("engine-store-id", debrief_core::PluginRegistry::new());
        let engine = &state.engine;
        let (first_id, first) = engine.tagged_store().unwrap();
        let (again_id, again) = engine.tagged_store().unwrap();
        assert_eq!(first_id, again_id, "the same store keeps its identity");
        assert!(Arc::ptr_eq(&first, &again));
        let second = engine.host().create(&engine.unpack_root(), &engine.profile()).unwrap();
        engine.replace(second.clone(), StoreKind::Project).unwrap();
        let (second_id, current) = engine.tagged_store().unwrap();
        assert_ne!(second_id, first_id, "another store, another identity");
        assert!(Arc::ptr_eq(&current, &second), "the window holds the store it was given");
        assert_eq!(engine.kind(), Some(StoreKind::Project));
    }

    #[test]
    fn a_release_build_ignores_debrief_store_worker() {
        let evil = Some(std::ffi::OsString::from("/evil/store-worker"));
        assert_eq!(worker_binary_with(true, evil.clone()), PathBuf::from("/evil/store-worker"));
        let release = worker_binary_with(false, evil);
        assert_ne!(release, PathBuf::from("/evil/store-worker"));
        assert!(release.file_name().unwrap().to_string_lossy().starts_with("debrief-store-worker"));
    }

    /// A page that was loaded again restores the session of this run, whose store its window still has open.
    #[test]
    fn a_store_that_is_reopened_in_its_own_window_stays() {
        let t = crate::test_support::TempDir::new("engine-reopen-own");
        let engine = Engine::new(local::host(), t.0.join("stores"), "main", Profile::default_profile());
        engine.kept_by(&knows(&[], &[]).life);
        let dir = engine.store().unwrap().store_dir();
        engine.reopen(&dir, StoreKind::Scratch, at_once).unwrap();
        assert!(dir.try_exists().unwrap(), "the window has it open");
        engine.shutdown(false);
        assert!(!dir.try_exists().unwrap(), "it goes with the window");
    }

    /// A window that closes takes its scratch store along, and no project, and nothing while nobody can say what the sessions need.
    #[test]
    fn a_store_goes_with_its_window_only_when_it_may() {
        let t = crate::test_support::TempDir::new("engine-owns");
        for (kind, asked, needed, goes) in [
            (StoreKind::Scratch, true, false, true),
            (StoreKind::Scratch, true, true, false),
            (StoreKind::Project, true, false, false),
            (StoreKind::Scratch, false, false, false),
        ] {
            let engine = Engine::new(local::host(), t.0.join("stores"), "main", Profile::default_profile());
            let dir = engine.store().unwrap().store_dir();
            // A session of another window may name it.
            let knows = knows(&[], if needed { std::slice::from_ref(&dir) } else { &[] });
            if asked {
                engine.kept_by(&knows.life);
            }
            engine.reopen(&dir, kind, at_once).unwrap();
            engine.shutdown(false);
            assert_eq!(dir.try_exists().unwrap(), !goes, "{kind:?}, asked: {asked}, needed: {needed}");
        }
    }

    /// A job that still works with the store of a closed window: the folder goes when the job is done, not under its hands.
    #[test]
    fn the_store_of_a_closed_window_goes_after_the_last_work_with_it() {
        let t = crate::test_support::TempDir::new("engine-last-work");
        let engine = Engine::new(local::host(), t.0.join("stores"), "main", Profile::default_profile());
        let life = knows(&[], &[]).life;
        engine.kept_by(&life);
        let held = engine.store().unwrap();
        let dir = held.store_dir();
        engine.shutdown(false);
        assert!(dir.try_exists().unwrap(), "somebody works with it");
        assert!(held.summary().is_ok(), "and still can");
        assert_eq!(
            life.why_kept(engine.scratch_root(), &dir, &Asks::CleanUp(&|_| false)),
            Some(Kept::InUse),
            "no clean-up takes it meanwhile"
        );
        drop(held);
        // Nothing of it stays, under its own name or another.
        paddock_testkit::wait_until("the store's folder to go", || {
            std::fs::read_dir(engine.scratch_root()).unwrap().next().is_none()
        });
    }

    /// No test here waits for a lock: nobody else has the store.
    fn at_once() -> CmdResult<bool> {
        Ok(false)
    }

    /// Stores that another process still has locked for the next `left` openings.
    struct Locked {
        host: Arc<dyn StoreHost>,
        left: AtomicU64,
    }

    impl StoreHost for Locked {
        fn create(&self, dir: &Path, profile: &Profile) -> StoreResult<SharedStore> {
            self.host.create(dir, profile)
        }

        fn open(&self, dir: &Path, profile: &Profile) -> StoreResult<SharedStore> {
            let was = self.left.load(Ordering::SeqCst);
            if was > 0 {
                self.left.store(was - 1, Ordering::SeqCst);
                return Err(StoreError::Locked("another program has it".into()));
            }
            self.host.open(dir, profile)
        }

        fn open_project(&self, path: &Path, dest_root: &Path, profile: &Profile) -> StoreResult<(SharedStore, ProjectManifest)> {
            self.host.open_project(path, dest_root, profile)
        }
    }

    /// Another process has the store locked for so many tries, and the window asks at most three times more.
    #[test]
    fn a_locked_store_is_tried_again_until_the_wait_ends() {
        for (locked_for, opens, asked) in [(0, true, 0), (2, true, 2), (3, true, 3), (4, false, 4)] {
            let t = crate::test_support::TempDir::new("engine-locked");
            let host = Arc::new(Locked {
                host: local::host(),
                left: AtomicU64::new(locked_for),
            });
            let engine = Engine::new(host.clone(), t.0.join("stores"), "main", Profile::default_profile());
            let dir = engine.scratch_dir();
            drop(local::host().create(&dir, &Profile::default_profile()).unwrap());
            let mut times = 0;
            let opened = engine.reopen(&dir, StoreKind::Scratch, || {
                times += 1;
                Ok(times <= 3)
            });
            assert_eq!(times, asked, "locked for {locked_for}");
            match opened {
                Ok(store) => assert!(opens && store.store_dir() == dir, "locked for {locked_for}"),
                Err(e) => {
                    assert!(!opens, "locked for {locked_for}: {e}");
                    assert_eq!(e.code, ErrorCode::Busy);
                    assert!(engine.opened().is_none(), "no other store takes its place");
                }
            }
            assert_eq!(std::fs::read_dir(engine.scratch_root()).unwrap().count(), 1, "one store");
        }
    }

    /// Cancel ends the wait, with its own answer.
    #[test]
    fn a_cancelled_wait_for_a_locked_store_opens_nothing() {
        let t = crate::test_support::TempDir::new("engine-locked-cancel");
        let host = Arc::new(Locked {
            host: local::host(),
            left: AtomicU64::new(u64::MAX),
        });
        let engine = Engine::new(host, t.0.join("stores"), "main", Profile::default_profile());
        let dir = engine.scratch_dir();
        drop(local::host().create(&dir, &Profile::default_profile()).unwrap());
        let refused = engine.reopen(&dir, StoreKind::Scratch, || Err(CmdError::new(ErrorCode::Cancelled, "cancelled")));
        assert_eq!(refused.err().map(|e| e.code), Some(ErrorCode::Cancelled));
        assert!(engine.opened().is_none() && dir.try_exists().unwrap());
    }

    /// Two windows had one store. The first let go of it and keeps its folder, but a job of it still works there: the second one's
    /// removal waits for that job too.
    #[test]
    fn a_store_goes_after_the_last_work_of_every_window_that_had_it() {
        let t = crate::test_support::TempDir::new("engine-two-windows");
        let life = knows(&[], &[]).life;
        let engine = |label: &str| {
            let engine = Engine::new(local::host(), t.0.join("stores"), label, Profile::default_profile());
            engine.kept_by(&life);
            engine
        };
        for (kind, keep) in [(StoreKind::Scratch, true), (StoreKind::Project, false), (StoreKind::Project, true)] {
            let (first, second) = (engine("main"), engine("w-2"));
            let dir = first.scratch_dir();
            drop(local::host().create(&dir, &Profile::default_profile()).unwrap());
            let job = first.reopen(&dir, kind, at_once).unwrap();
            first.shutdown(keep);
            second.reopen(&dir, StoreKind::Scratch, at_once).unwrap();
            second.shutdown(false);
            assert_eq!(
                life.why_kept(second.scratch_root(), &dir, &Asks::CleanUp(&|_| false)),
                Some(Kept::InUse),
                "{kind:?}, keep {keep}: the job of the first window has it"
            );
            assert!(dir.try_exists().unwrap(), "{kind:?}, keep {keep}");
            assert!(job.summary().is_ok(), "{kind:?}, keep {keep}: the job goes on");
            drop(job);
            paddock_testkit::wait_until("the store's folder to go", || {
                std::fs::read_dir(second.scratch_root()).unwrap().next().is_none()
            });
        }
    }

    /// Work that never ends: the wait has an end, and nothing is removed then.
    #[test]
    fn a_store_that_somebody_keeps_stays_after_the_longest_wait() {
        let t = crate::test_support::TempDir::new("engine-kept-work");
        let engine = Engine::new(local::host(), t.0.join("stores"), "main", Profile::default_profile());
        let life = knows(&[], &[]).life;
        engine.kept_by(&life);
        let held = engine.store().unwrap();
        let dir = held.store_dir();
        let Slot::Open(current) = std::mem::replace(&mut *crate::sync::write(&engine.current), Slot::Closed) else {
            panic!("the window has a store");
        };
        current.held.as_ref().unwrap().only_for_work();
        let leaving = Leaving {
            store: Some(current.store),
            held: current.held,
            dir: dir.clone(),
            folder: Folder::Goes,
            life: Some(life.clone()),
            root: engine.root.clone(),
            label: engine.label.clone(),
        };
        leaving.go_after_the_last(Duration::ZERO);
        assert!(dir.try_exists().unwrap());
        assert_eq!(
            life.why_kept(engine.scratch_root(), &dir, &Asks::CleanUp(&|_| false)),
            Some(Kept::InUse),
            "nobody else takes it either"
        );
        assert!(held.summary().is_ok(), "the work goes on");
    }

    /// The store worker gives an opened `.debriefz` its resolved name, on Windows with `\\?\` in front.
    #[test]
    fn a_store_that_is_reopened_by_its_other_name_stays() {
        let t = crate::test_support::TempDir::new("engine-reopen-name");
        let root = t.0.join("stores");
        std::fs::create_dir(&root).unwrap();
        let [one, other] = crate::test_support::both_names(&t, &root);
        let engine = Engine::new(local::host(), one, "main", Profile::default_profile());
        engine.kept_by(&knows(&[], &[]).life);
        let dir = engine.store().unwrap().store_dir();
        let by_other_name = other.join(dir.file_name().unwrap());
        for name in [&by_other_name, &dir] {
            engine.reopen(name, StoreKind::Scratch, at_once).unwrap();
            assert!(dir.try_exists().unwrap(), "the window has it open");
        }
        engine.shutdown(false);
        assert!(!dir.try_exists().unwrap(), "it goes with the window");
    }

    /// A job that outlives its window asks for the store once more: a new one would stay open, with its folder.
    #[test]
    fn a_closed_window_opens_no_new_store() {
        let t = crate::test_support::TempDir::new("engine-closed");
        let root = t.0.join("stores");
        for keep in [true, false] {
            let engine = Engine::new(local::host(), root.clone(), "main", Profile::default_profile());
            engine.shutdown(keep);
            let refused = engine.store().err().map(|e| (e.code, e.message));
            assert_eq!(
                refused,
                Some((ErrorCode::Cancelled, "this window was closed".into())),
                "keep {keep}"
            );
            assert!(engine.opened().is_none(), "keep {keep}");
        }
        assert!(!root.try_exists().unwrap(), "no folder was made");
    }

    /// A project that finished opening after its window closed: nobody would close its store any more, and its folder is not this
    /// window's to delete.
    #[test]
    fn a_closed_window_keeps_no_store_that_comes_late() {
        let t = crate::test_support::TempDir::new("engine-late");
        let engine = Engine::new(local::host(), t.0.join("stores"), "main", Profile::default_profile());
        engine.shutdown(true);
        let late = t.0.join("stores").join(format!("main-{}-0", std::process::id()));
        let store = local::host().create(&late, &Profile::default_profile()).unwrap();
        let refused = engine.replace(store, StoreKind::Scratch);
        assert_eq!(refused.unwrap_err().code, ErrorCode::Cancelled);
        assert!(engine.opened().is_none(), "the store was let go of");
        assert!(late.try_exists().unwrap(), "its folder stays: a session may name it");
    }

    /// The number of a process comes back: a store of an earlier process with the same number may still be needed.
    #[test]
    fn a_new_store_never_takes_the_folder_of_an_old_one() {
        let t = crate::test_support::TempDir::new("engine-old-name");
        let engine = Engine::new(local::host(), t.0.join("stores"), "main", Profile::default_profile());
        let old: Vec<PathBuf> = (0..50)
            .map(|n| t.0.join("stores").join(format!("main-{}-{n}", std::process::id())))
            .collect();
        for dir in &old {
            std::fs::create_dir_all(dir).unwrap();
        }
        let new = engine.store().unwrap().store_dir();
        assert!(!old.contains(&new), "{new:?}");
    }

    #[test]
    fn asking_for_the_open_stores_identity_opens_nothing() {
        let state = crate::windows::tests::window_state("engine-opened-id", debrief_core::PluginRegistry::new());
        let engine = &state.engine;
        assert_eq!(engine.opened_id(), None, "no store is open yet");
        assert!(engine.opened().is_none(), "and asking did not create one");
        let (id, _) = engine.tagged_store().unwrap();
        assert_eq!(engine.opened_id(), Some(id));
    }

    #[test]
    fn store_errors_become_typed_command_errors() {
        let e: CmdError = StoreError::Busy("an import runs".into()).into();
        assert_eq!(e.code, ErrorCode::Busy);
        assert!(e.retryable);
        let e: CmdError = StoreError::Cancelled.into();
        assert_eq!(e.code, ErrorCode::Cancelled);
        let e: CmdError = StoreError::unsupported("live tail", "6c").into();
        assert_eq!(e.code, ErrorCode::Unsupported);
        let e: CmdError = StoreError::Damaged("a data file is damaged".into()).into();
        assert_eq!((e.code, e.retryable), (ErrorCode::Failed, false));
        assert!(e.hint.as_deref().is_some_and(|h| h.contains(".debriefz")));
        let e: CmdError = StoreError::Locked("open elsewhere".into()).into();
        assert_eq!((e.code, e.retryable), (ErrorCode::Busy, true));
        assert!(e.hint.as_deref().is_some_and(|h| h.contains("Close")));
        let e: CmdError = StoreError::Query(debrief_core::ql::QlError {
            message: "unknown field".into(),
            offset: 3,
            len: 2,
            suggestions: vec![],
        })
        .into();
        assert_eq!((e.code, e.field.as_deref()), (ErrorCode::Invalid, Some("ql")));
        let e = unavailable(&StoreError::Engine("cannot load duckdb.dll".into()));
        assert_eq!(e.code, ErrorCode::Unavailable);
        assert!(e.message.starts_with("Debrief's log store"), "{}", e.message);
        assert!(e.retryable && e.hint.is_some());
        assert!(e.detail.unwrap().contains("cannot load duckdb.dll"));
        // Every route to the same failure gives the same single, plain error (no nested "try again; try again").
        let chain = "the store worker stopped (the store worker failed 3 times in 5 minutes (last: signal: 6 (SIGABRT)) and was stopped; reset it to try again); try again";
        let via_command = store_error(StoreError::Engine(chain.into()));
        assert_eq!((via_command.code, via_command.retryable), (ErrorCode::Unavailable, true));
        assert!(!via_command.message.contains("SIGABRT") && !via_command.hint.clone().unwrap().contains("try again;"));
        assert!(via_command.detail.unwrap().contains("SIGABRT"));
        assert_eq!(store_error(StoreError::Engine("disk exploded".into())).code, ErrorCode::Failed);
        assert_eq!(unavailable(&StoreError::Io("disk".into())).code, ErrorCode::Io);
    }

    #[test]
    fn a_missing_worker_is_unavailable_with_a_hint_and_nothing_else_breaks() {
        let t = crate::test_support::TempDir::new("missing-worker");
        let mut cfg = debrief_store_client::WorkerConfig::new(t.0.join("no-such-worker.exe"), None);
        cfg.supervisor.max_crashes = 1;
        let host = WorkerHost {
            worker: debrief_store_client::StoreWorker::new(cfg).unwrap(),
        };
        let engine = Engine::new(Arc::new(host), t.0.join("stores"), "main", Profile::default_profile());
        let e = engine.store().err().unwrap();
        assert!(matches!(e.code, ErrorCode::Unavailable | ErrorCode::Failed), "{e:?}");
        assert!(engine.opened().is_none());
        assert!(engine.kind().is_none());
    }

    #[test]
    fn scratch_stores_are_made_once_swapped_and_removed() {
        paddock_testkit::only_on_ci!("cleans up folders");
        let t = crate::test_support::TempDir::new("engine-slot");
        let root = t.0.join("stores");
        let engine = Engine::new(local::host(), root.clone(), "main", Profile::default_profile());
        engine.kept_by(&knows(&[], &[]).life);
        assert!(engine.opened().is_none());
        let a = engine.store().unwrap();
        assert!(Arc::ptr_eq(&a, &engine.store().unwrap()), "one store per window");
        assert!(matches!(engine.kind(), Some(StoreKind::Scratch)));
        let first = a.store_dir();
        assert!(first.starts_with(&root));
        drop(a);
        // Another store replaces it; the scratch folder goes.
        let other = local::host().create(&root.join("other"), &Profile::default_profile()).unwrap();
        // An ordering left to the user belongs to the store it was about: the next store starts a new episode.
        *crate::sync::lock(&engine.ordering) = crate::ordering::State::LeftToUser;
        engine.replace(other, StoreKind::Project).unwrap();
        assert_eq!(*crate::sync::lock(&engine.ordering), crate::ordering::State::Ready);
        assert_eq!(engine.kind(), Some(StoreKind::Project));
        assert!(!first.exists(), "the scratch folder was removed");
        // A project folder stays when the window closes.
        let kept = engine.opened().unwrap().store_dir();
        engine.shutdown(false);
        assert!(kept.exists());
        // Sweeping removes what no window uses, but not a running Debrief's or a session's.
        std::fs::create_dir_all(root.join("stale")).unwrap();
        let dead = root.join("w-2-4294967294-1");
        let mine = root.join(format!("main-{}-9", std::process::id()));
        // What a removal left that was interrupted.
        let rest = root.join("w-7-4294967290-2.going");
        std::fs::create_dir_all(rest.join("segments")).unwrap();
        std::fs::create_dir_all(&dead).unwrap();
        std::fs::create_dir_all(&mine).unwrap();
        sweep_scratch(&root, &knows(&[], std::slice::from_ref(&kept)).life, &|pid| {
            pid == std::process::id()
        });
        assert!(!root.join("stale").exists() && !dead.exists() && !rest.exists());
        assert!(kept.exists() && mine.exists());
        assert_eq!(scratch_pid(Path::new("main-123-4")), Some(123));
        assert_eq!(scratch_pid(Path::new("stale")), None);
    }

    /// A link that leads to itself: where the store of a session is cannot be found out, for an administrator neither.
    #[cfg(unix)]
    #[test]
    fn no_scratch_folder_is_removed_while_it_is_not_known_where_a_kept_one_is() {
        paddock_testkit::only_on_ci!("cleans up folders");
        let t = crate::test_support::TempDir::new("engine-sweep-loop");
        let store = t.0.join("stores").join("w-7-4294967290-1");
        std::fs::create_dir_all(&store).unwrap();
        let looped = t.0.join("loop");
        std::os::unix::fs::symlink(&looped, &looped).unwrap();
        sweep_scratch(&t.0.join("stores"), &knows(&[], &[looped]).life, &|_| false);
        assert!(store.try_exists().unwrap());
    }

    /// An opened `.debriefz` is unpacked one folder deeper (`<window>-<pid>-<n>/x.debrief`), and that is the store its session names.
    #[test]
    fn a_folder_that_holds_a_needed_store_is_not_swept() {
        paddock_testkit::only_on_ci!("cleans up folders");
        let t = crate::test_support::TempDir::new("engine-sweep-unpacked");
        let root = t.0.join("stores");
        let unpacked = root.join("w-7-4294967290-1").join("x.debrief");
        let neighbour = root.join("w-7-4294967290-10");
        std::fs::create_dir_all(&unpacked).unwrap();
        std::fs::create_dir_all(&neighbour).unwrap();
        sweep_scratch(&root, &knows(&[], std::slice::from_ref(&unpacked)).life, &|_| false);
        assert!(unpacked.try_exists().unwrap(), "a session names it");
        assert!(!neighbour.try_exists().unwrap(), "nobody names it");
    }

    #[test]
    fn a_needed_store_is_not_swept_whichever_name_the_session_has_for_it() {
        paddock_testkit::only_on_ci!("cleans up folders");
        let t = crate::test_support::TempDir::new("engine-sweep-names");
        let root = t.0.join("stores");
        let (needed, neighbour) = (root.join("w-7-4294967290-1"), root.join("w-7-4294967290-2"));
        std::fs::create_dir_all(&needed).unwrap();
        let names = crate::test_support::both_names(&t, &root);
        for (swept, named) in names.iter().flat_map(|a| names.iter().map(move |b| (a, b))) {
            std::fs::create_dir(&neighbour).unwrap();
            sweep_scratch(swept, &knows(&[], &[named.join("w-7-4294967290-1")]).life, &|_| false);
            assert!(needed.try_exists().unwrap(), "{swept:?} {named:?}: a session names it");
            assert!(!neighbour.try_exists().unwrap(), "{swept:?} {named:?}: nobody names it");
        }
    }

    /// Rule 105 (3), rule 53: a scratch folder whose owner cannot be looked at (`Unknown`) stays; only a proven `Gone` removes it.
    #[test]
    fn a_scratch_folder_is_removed_only_when_its_owner_is_proven_gone() {
        paddock_testkit::only_on_ci!("cleans up folders");
        let t = crate::test_support::TempDir::new("engine-sweep-look");
        let root = t.0.join("stores");
        let owner = root.join("w-7-4294967290-1");
        std::fs::create_dir_all(&owner).unwrap();
        let knows = knows(&[], &[]);
        sweep_scratch(&root, &knows.life, &|_| true);
        assert!(owner.exists(), "an owner that may be running keeps its folder");
        sweep_scratch(&root, &knows.life, &|_| false);
        assert!(!owner.exists(), "a proven-gone owner's folder goes");
    }
}
