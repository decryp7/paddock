//! The agent's side of the IP-list check and the map's data (ADR 0031 and `0031-amendments.md`): the user's lists, their
//! subscriptions, the allow list, the network switches, the matching index, the location databases and the user's own location.
//!
//! - **Storage.** User-made lists, the allow list and the switches are `intel-lists.json` in the data folder (versioned; a missing
//!   or corrupt file gives the defaults). A subscription's fetched text and the location databases are in the cache folder
//!   (`Dirs::intel_cache`); when each was last tried is `intel-fetch.json`, outside the cache.
//! - **Lookups** read an in-memory index swapped in whole (`Arc`): no database query per connection. The index is rebuilt at
//!   start and after an edit, as a job with progress and Cancel; a cancelled or failed build keeps the old index.
//! - **Network.** Every fetch goes through `paddock-net`'s `Egress` as a `paddock-download` job; the Egress objects are built
//!   only when a feature that needs one is on and used. There is no Offline mode; each feature has its own switch, on by default.
//! - **Logs** carry list ids, phases, counts, durations and failure kinds, never an address, entry, name or program.

use crate::geo_db::GeoReader;
use crate::geo_fetch::{self, GeoError, GeoFetcher, ASN, ATTRIBUTION, COUNTRY};
use crate::home_ip::HomeIp;
use crate::intel_fetch::{load_entries, FetchError, FetchState, FetchStore, Fetcher, Outcome};
use crate::paths::Dirs;
use dyno_core::geo::{summarise, GeoLookup, GeoRow, GeoSummary};
use dyno_core::intel::{AllowInput, IntelError, IntelIndex, ListInput};
use dyno_core::intel_lists::{
    apply_edit, parse_allow, EditError, EditOutcome, GeoStatus, IntelEdit, IntelStatus, ListSource, ListStatus, UserLists, MAX_TEXT_BYTES,
};
use dyno_core::intel_sub::Schedule;
use dyno_core::intel_text::parse_list;
use dyno_core::jobs::JobSpec;
use dyno_core::newer::NewerSlot;
use paddock_download::schedule::next_allowed;
use paddock_jobs::time::Clock;
use paddock_jobs::{CancelToken, JobContext, JobError, Phase};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, RwLock};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Largest `intel-lists.json` read.
pub(crate) const MAX_FILE: u64 = (MAX_TEXT_BYTES as u64) * 4;
/// What stands in the name of a file that was put aside.
const DAMAGED: &str = "damaged";
/// The job phase of the index build.
pub const INDEX_PHASE: &str = "index";

/// How the file with the lists was found at the start.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum Found {
    /// There, or not there yet.
    #[default]
    Good,
    /// It holds no lists that this Dyno understands. It was put aside under another name, so nothing writes over it.
    SetAside(String),
    /// It is there, and could be neither read nor put aside. Nothing is written over it.
    InTheWay(String),
}

/// Reads the user's lists. Typed lists exist nowhere else, so a file that can't be used stays on the disk.
fn find_lists(path: &std::path::Path, now_ms: i64) -> (UserLists, Found) {
    let (why, may_move) = match read_lists(path) {
        Ok(lists) => return (lists.unwrap_or_default(), kept_aside(path)),
        Err(e) => e,
    };
    log::warn!(target: "dyno::intel", "the lists file is not used: {why}");
    let blocked = |why: String| {
        Found::InTheWay(format!(
            "{why} Dyno changes no list until it can read {}. Then start Dyno again.",
            path.display()
        ))
    };
    if !may_move {
        return (UserLists::default(), blocked(why));
    }
    let aside = path.with_extension(format!("{DAMAGED}-{now_ms}.json"));
    let found = match std::fs::rename(path, &aside) {
        Ok(()) => Found::SetAside(format!("{why} Dyno has kept it as {} and begins without lists.", aside.display())),
        Err(e) => blocked(format!("{why} It could not be put aside: {e}.")),
    };
    (UserLists::default(), found)
}

/// Whether a file that an earlier start put aside is still there. Whoever opens the page only later has to hear of it too.
fn kept_aside(path: &std::path::Path) -> Found {
    let (Some(folder), Some(name)) = (path.parent(), path.file_stem()) else {
        return Found::Good;
    };
    let begins = format!("{}.{DAMAGED}-", name.to_string_lossy());
    let all = std::fs::read_dir(folder).and_then(|all| all.collect::<Result<Vec<_>, _>>());
    let aside = match all {
        Ok(all) => all.into_iter().filter(|f| f.file_name().to_string_lossy().starts_with(&begins)),
        // No folder yet on the very first start.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Found::Good,
        Err(e) => {
            log::warn!(target: "dyno::intel", "whether an earlier lists file was put aside is not known: {e}");
            return Found::Good;
        }
    };
    let newest = aside.map(|f| f.path()).max();
    newest.map_or(Found::Good, |file| {
        Found::SetAside(format!(
            "An earlier file with your IP lists could not be used, and Dyno has kept it as {}. Dyno says so until you delete or move that \
             file.",
            file.display()
        ))
    })
}

/// The lists in the file, `None` when there is no file, or why they can't be had, and whether the file itself is the reason.
fn read_lists(path: &std::path::Path) -> Result<Option<UserLists>, (String, bool)> {
    let unread = |e: std::io::Error| (format!("The file with your IP lists could not be read: {e}."), false);
    let meta = match std::fs::metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        meta => meta.map_err(unread)?,
    };
    if meta.len() > MAX_FILE {
        return Err(("The file with your IP lists is too large.".into(), true));
    }
    let bytes = std::fs::read(path).map_err(unread)?;
    match serde_json::from_slice::<UserLists>(&bytes) {
        Ok(lists) if lists.version <= 1 => Ok(Some(lists)),
        Ok(_) => Err(("The file with your IP lists is from a newer Dyno.".into(), true)),
        // The reason names a place in the file and may name what stands there, so it stays out of the log and the page.
        Err(e) => {
            log::debug!(target: "dyno::intel", "the lists file is no list at line {}", e.line());
            Err(("The file with your IP lists is damaged.".into(), true))
        }
    }
}

/// The lists as the program would start with them.
#[cfg(test)]
pub fn load_lists(dirs: &Dirs) -> UserLists {
    find_lists(&dirs.intel_lists(), 0).0
}

/// The text of a file that the user picked, and its name.
fn read_picked(path: &std::path::Path) -> Result<(String, String), EditError> {
    use std::io::Read;
    let not = |e: std::io::Error| EditError::File(format!("The file could not be read: {e}."));
    let file = std::fs::File::open(path).map_err(not)?;
    let meta = file.metadata().map_err(not)?;
    if !meta.is_file() {
        return Err(EditError::File("That is no file. Choose a text file.".into()));
    }
    let mut bytes = Vec::new();
    // One more than fits shows that it is too large, also when it grows meanwhile.
    file.take(MAX_TEXT_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(not)?;
    if bytes.len() > MAX_TEXT_BYTES {
        return Err(EditError::File(format!(
            "The file has {:.1} MB, and a list can have at most {} MB. Split it into several files.",
            meta.len().max(bytes.len() as u64) as f64 / f64::from(1 << 20),
            MAX_TEXT_BYTES >> 20
        )));
    }
    // A byte that is no text makes its line one that is not taken, and those are counted.
    let text = String::from_utf8_lossy(&bytes).trim_start_matches('\u{feff}').to_owned();
    let name = path
        .file_name()
        .map_or_else(|| "list.txt".into(), |n| n.to_string_lossy().into_owned());
    Ok((name, text))
}

/// Writes the lists, when they are not larger than the `most` that the next start reads.
fn save_lists(dirs: &Dirs, lists: &UserLists, most: u64) -> Result<(), EditError> {
    let not = |e: std::io::Error| {
        log::warn!(target: "dyno::intel", "lists not saved: {e}");
        EditError::NotSaved(e.to_string())
    };
    let text = serde_json::to_vec_pretty(lists).map_err(|e| not(e.into()))?;
    if text.len() as u64 > most {
        return Err(EditError::TooMuch(most >> 20));
    }
    paddock_env::write_atomic(&dirs.intel_lists(), &text, false).map_err(|e| not(e.into()))
}

/// What the home location says before any lookup ran.
const HOME_NOT_LOOKED_UP: &str = "Your location: not looked up yet";

/// The user's location from the OS region setting: the country of the locale. Nothing is sent anywhere.
fn region_home() -> HomeInfo {
    let env = |k: &str| std::env::var(k).ok();
    match crate::region::region_country(&dyno_platform::runner::SystemRunner, &env) {
        Some(c) => HomeInfo {
            country: Some(c),
            source: "Your location: from your region setting".into(),
        },
        None => HomeInfo {
            country: None,
            source: "Your location: unknown (no region setting found)".into(),
        },
    }
}

/// What the network objects are made of (tests pass fakes; the agent builds the real ones when first needed).
pub struct Net {
    /// List subscriptions.
    pub lists: Option<Arc<Fetcher>>,
    /// The location databases.
    pub geo: Option<Arc<GeoFetcher>>,
    /// The own-address lookup.
    pub home: Option<Arc<HomeIp>>,
}

/// The user's own location, as far as it is known.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HomeInfo {
    /// ISO country code.
    pub country: Option<String>,
    /// In words, for the page.
    pub source: String,
}

#[derive(Default)]
struct RebuildState {
    /// The builds between their start and the decision to end, each with its number and its job's cancel token: a cancelled build is
    /// ending and covers no new request.
    looping: Vec<(u64, CancelToken)>,
    /// The number of the next build that enters its loop.
    next: u64,
    /// A job start asked a running build to cover it.
    dirty: bool,
}

impl RebuildState {
    /// Counts the build `id` out; when it was the last one, a request it was asked to cover goes with it (the job it was answered with
    /// was cancelled), so the next build does not build twice for it.
    fn leave(&mut self, id: u64) {
        self.looping.retain(|(i, _)| *i != id);
        if self.looping.is_empty() {
            self.dirty = false;
        }
    }
}

/// A build counted as in its loop; counted out when dropped (an early error or a panic), or by the normal end under the lock.
struct RebuildLoop<'a> {
    state: &'a Mutex<RebuildState>,
    id: u64,
    /// Counted out already, under the lock, by the decision to end.
    left: bool,
}

impl<'a> RebuildLoop<'a> {
    fn enter(state: &'a Mutex<RebuildState>, cancel: &CancelToken) -> RebuildLoop<'a> {
        let mut s = lock(state);
        let id = s.next;
        s.next += 1;
        s.looping.push((id, cancel.clone()));
        RebuildLoop { state, id, left: false }
    }
}

impl Drop for RebuildLoop<'_> {
    fn drop(&mut self) {
        if !self.left {
            lock(self.state).leave(self.id);
        }
    }
}

/// The lists, the index and the location data.
pub struct IntelCentre {
    dirs: Dirs,
    clock: Arc<dyn Clock>,
    online: bool,
    lists: Mutex<UserLists>,
    /// So many bytes all lists can have together.
    most: u64,
    found: Found,
    fetch: Mutex<FetchStore>,
    /// The installed index, with the revision of the lists it was built from (Dyno ADR 0034).
    index: NewerSlot<Arc<IntelIndex>>,
    index_error: Mutex<Option<String>>,
    /// Which builds are in their loop and whether one was asked to build again (Dyno ADR 0034).
    rebuild_state: Mutex<RebuildState>,
    geo: RwLock<Arc<GeoReader>>,
    home: Mutex<HomeInfo>,
    home_tried_ms: Mutex<Option<i64>>,
    net: Mutex<Net>,
}

impl IntelCentre {
    /// Reads the saved state; no network object exists yet and the index is empty until [`rebuild`](Self::rebuild) runs.
    /// `online`: it may reach the internet. An agent of a test may not.
    pub fn new(dirs: Dirs, clock: Arc<dyn Clock>, online: bool) -> IntelCentre {
        let net = Net {
            lists: None,
            geo: None,
            home: None,
        };
        IntelCentre {
            online,
            ..IntelCentre::with_net(dirs, clock, net)
        }
    }

    /// The one question before anything real of the network is made.
    fn may_go_online(&self) -> Result<(), FetchError> {
        if self.online {
            return Ok(());
        }
        Err(FetchError::Net("This agent doesn't go online.".into()))
    }

    /// As [`new`](Self::new) with given network objects (tests).
    pub fn with_net(dirs: Dirs, clock: Arc<dyn Clock>, net: Net) -> IntelCentre {
        let now_secs = u64::try_from(clock.wall_ms() / 1000).unwrap_or(0);
        let (lists, found) = find_lists(&dirs.intel_lists(), clock.wall_ms());
        IntelCentre {
            online: true,
            lists: Mutex::new(lists),
            most: MAX_FILE,
            found,
            fetch: Mutex::new(FetchStore::load(&dirs)),
            geo: RwLock::new(Arc::new(geo_fetch::load_reader(&dirs, now_secs))),
            index: NewerSlot::new(),
            index_error: Mutex::new(None),
            rebuild_state: Mutex::new(RebuildState::default()),
            home: Mutex::new(HomeInfo {
                country: None,
                source: HOME_NOT_LOOKED_UP.into(),
            }),
            home_tried_ms: Mutex::new(None),
            net: Mutex::new(net),
            dirs,
            clock,
        }
    }

    fn real_lists(&self) -> Result<Arc<Fetcher>, FetchError> {
        let mut n = lock(&self.net);
        if let Some(f) = &n.lists {
            return Ok(f.clone());
        }
        self.may_go_online()?;
        let f = Arc::new(Fetcher::real(self.clock.clone())?);
        n.lists = Some(f.clone());
        Ok(f)
    }

    fn real_geo(&self) -> Result<Arc<GeoFetcher>, GeoError> {
        let mut n = lock(&self.net);
        if let Some(f) = &n.geo {
            return Ok(f.clone());
        }
        self.may_go_online()?;
        let f = Arc::new(GeoFetcher::real(self.clock.clone())?);
        n.geo = Some(f.clone());
        Ok(f)
    }

    /// The current index (cheap to clone).
    pub fn index(&self) -> Arc<IntelIndex> {
        self.index.get().unwrap_or_default()
    }

    /// The current location databases.
    pub fn geo(&self) -> Arc<GeoReader> {
        self.geo.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// Applies a user's edit, saves, and removes the cached text of a removed list. The caller then starts a rebuild job when
    /// [`needs_rebuild`] says so.
    pub fn edit(&self, edit: IntelEdit) -> Result<EditOutcome, EditError> {
        if let Found::InTheWay(why) = &self.found {
            return Err(EditError::NotRead(why.clone()));
        }
        let mut lists = lock(&self.lists);
        let mut next = lists.clone();
        let outcome = apply_edit(&mut next, edit)?;
        if matches!(outcome, EditOutcome::Preview(_)) {
            return Ok(outcome);
        }
        next.revision += 1;
        // First on the disk: what is not saved is not done.
        save_lists(&self.dirs, &next, self.most)?;
        *lists = next;
        if let EditOutcome::Removed { id } = &outcome {
            self.forget_fetched(id);
        }
        Ok(outcome)
    }

    /// The text that was fetched for a list that is gone. What stays there is only read for a list with this id, and ids are never reused.
    fn forget_fetched(&self, id: &str) {
        let folder = self.dirs.intel_cache(id);
        match std::fs::remove_dir_all(&folder) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                log::warn!(target: "dyno::intel", "the fetched text of a removed list stays in {}: {e}", folder.display());
            }
            _ => {}
        }
        let mut fetch = lock(&self.fetch);
        fetch.lists.remove(id);
        let _ = fetch.save(&self.dirs);
    }

    /// Without the file the lists stay as they are. After a restart Dyno only doesn't know when they were fetched and fetches them again.
    #[allow(dead_code)]
    fn save_fetched(&self, fetched: &FetchStore) {
        if let Err(e) = fetched.save(&self.dirs) {
            log::warn!(target: "dyno::intel", "when lists were fetched is not saved: {e}");
        }
    }

    /// Adds a list from the file at `path`, which the user picked.
    pub fn import(&self, name: String, path: &std::path::Path) -> Result<(IntelEdit, EditOutcome), EditError> {
        let (file_name, text) = read_picked(path)?;
        let source = dyno_core::intel_lists::NewSource::File { file_name, text };
        let edit = IntelEdit::AddList { name, source };
        let outcome = self.edit(edit.clone())?;
        Ok((edit, outcome))
    }

    /// The text of what a subscription's fetch tells the page.
    fn state_of(&self, id: &str) -> FetchState {
        lock(&self.fetch).lists.get(id).cloned().unwrap_or_default()
    }

    /// Everything the lists page and the map's settings show.
    pub fn status(&self) -> IntelStatus {
        let lists = lock(&self.lists).clone();
        let now = self.clock.wall_ms();
        let index = self.index();
        let rows: Vec<ListStatus> = lists
            .lists
            .iter()
            .map(|l| {
                let (counts, next) = match &l.source {
                    ListSource::Url { .. } => {
                        let s = self.state_of(&l.id).status;
                        let next = next_allowed(s.last_attempt_ms, now, dyno_core::intel_sub::MIN_INTERVAL);
                        (s, next)
                    }
                    _ => {
                        let p = parse_list(&l.text, dyno_core::intel::MAX_TOTAL_ENTRIES);
                        (
                            // A typed or imported list shows its entries as typed: duplicates are only counted once the user
                            // chose "Remove duplicates" (the preview says what would go).
                            dyno_core::intel_sub::SubscriptionStatus {
                                entries: u32::try_from(p.entries.len() + p.duplicates as usize + p.covered as usize).unwrap_or(u32::MAX),
                                skipped: p.skipped_count,
                                ..Default::default()
                            },
                            None,
                        )
                    }
                };
                ListStatus {
                    id: l.id.clone(),
                    name: l.name.clone(),
                    enabled: l.enabled,
                    source: l.source.clone(),
                    counts,
                    next_allowed_ms: next,
                    text: (!matches!(l.source, ListSource::Url { .. }) && l.text.len() <= dyno_core::intel_lists::EDITABLE_TEXT_BYTES)
                        .then(|| l.text.clone()),
                }
            })
            .collect();
        let geo = self.geo();
        let store = lock(&self.fetch);
        let (note, terms) = IntelStatus::texts();
        IntelStatus {
            lists: rows,
            allow: lists.allow.clone(),
            index_segments: u32::try_from(index.segment_count()).unwrap_or(u32::MAX),
            index_ranges: u32::try_from(index.stored_ranges()).unwrap_or(u32::MAX),
            index_bytes: index.approx_bytes() as u64,
            index_error: lock(&self.index_error).clone(),
            lists_error: match &self.found {
                Found::Good => None,
                Found::SetAside(why) | Found::InTheWay(why) => Some(why.clone()),
            },
            geo: GeoStatus {
                switches: lists.switches,
                database_on: geo.is_on(),
                db_date: geo.built.map(|b| {
                    let (y, m, d) = geo_fetch::civil(b);
                    format!("{y:04}-{m:02}-{d:02}")
                }),
                country: store.lists.get(COUNTRY.id).map(|s| s.status.clone()).unwrap_or_default(),
                asn: store.lists.get(ASN.id).map(|s| s.status.clone()).unwrap_or_default(),
                home_source: self.home().source,
                attribution: ATTRIBUTION.to_string(),
            },
            first_run_note: note,
            terms_notice: terms,
        }
    }

    /// Builds the index from the enabled lists as the job `ctx`: phase `index` counts the entries taken. Cancel stops it and keeps
    /// the old index; a limit reached is reported in the status and keeps the old index too.
    pub fn rebuild(&self, ctx: &JobContext) -> Result<(), JobError> {
        self.rebuild_with(ctx, &|_| {})
    }

    /// [`rebuild`](Self::rebuild) with `after_snapshot(pass)` run once a pass has read the lists and before it builds: the moment an
    /// edit can land while a build runs on the older lists (tests edit there).
    #[doc(hidden)]
    pub fn rebuild_with(&self, ctx: &JobContext, after_snapshot: &dyn Fn(u32)) -> Result<(), JobError> {
        self.rebuild_hooked(ctx, after_snapshot, &|| {})
    }

    /// [`rebuild_with`](Self::rebuild_with) and `before_end`, run each time a pass is done and before the decision whether to build
    /// again: the moment a job start can still ask the running build to cover it (tests ask there).
    #[doc(hidden)]
    pub fn rebuild_hooked(&self, ctx: &JobContext, after_snapshot: &dyn Fn(u32), before_end: &dyn Fn()) -> Result<(), JobError> {
        // A running rebuild covers an edit made after it began (the job start answers the running job), so a build whose lists moved
        // on by its end, or that a job start asked to cover it, builds again from the new ones; the slot refuses an index of an older
        // revision than the installed one. The decision to end is made under the same lock a job start asks under
        // ([`coalesce_into_running`](Self::coalesce_into_running)), so a request is covered or starts a job of its own, never lost
        // between the last look and the end of the job (Dyno ADR 0034).
        let mut in_loop = RebuildLoop::enter(&self.rebuild_state, ctx.cancel_token());
        let mut pass = 0;
        loop {
            let revision = lock(&self.lists).revision;
            self.rebuild_pass(ctx, pass, after_snapshot)?;
            pass += 1;
            before_end();
            let mut state = lock(&self.rebuild_state);
            let moved = lock(&self.lists).revision != revision;
            if (!moved && !state.dirty) || ctx.cancel_token().is_cancelled() {
                // Leaving: counted out under the lock, so a request that comes after this finds no running build.
                state.leave(in_loop.id);
                in_loop.left = true;
                return Ok(());
            }
            state.dirty = false;
            log::info!(target: "dyno::intel", "the lists changed while the index was built; building again");
        }
    }

    /// Asks the running rebuild to cover a rebuild that was just asked for: true when a build whose job is not cancelled is in its loop
    /// (it builds again before it ends), false when none is, and the caller must start a job of its own. A cancelled build is ending: the
    /// loop's end lets `cancelled` win over `dirty`, so it covers nothing (Dyno ADR 0034).
    pub fn coalesce_into_running(&self) -> bool {
        let mut state = lock(&self.rebuild_state);
        if !state.looping.iter().any(|(_, cancel)| !cancel.is_cancelled()) {
            return false;
        }
        state.dirty = true;
        true
    }

    fn rebuild_pass(&self, ctx: &JobContext, pass: u32, after_snapshot: &dyn Fn(u32)) -> Result<(), JobError> {
        let started = self.clock.monotonic();
        let lists = lock(&self.lists).clone();
        after_snapshot(pass);
        let mut inputs = Vec::with_capacity(lists.lists.len());
        for l in &lists.lists {
            let text_entries = match &l.source {
                ListSource::Url { .. } => load_entries(&self.dirs.intel_cache(&l.id)),
                _ => parse_list(&l.text, dyno_core::intel::MAX_TOTAL_ENTRIES).entries,
            };
            inputs.push(ListInput {
                id: l.id.clone(),
                name: l.name.clone(),
                enabled: l.enabled,
                entries: text_entries,
            });
        }
        let (addresses, hosts) = parse_allow(&lists.allow);
        let total: u64 = inputs.iter().map(|i| i.entries.len() as u64).sum();
        ctx.phase(Phase::items(INDEX_PHASE, "Reading the lists", total.max(1)));
        let cancel = ctx.cancel_token().clone();
        let mut last = 0u64;
        let built = IntelIndex::build_with_progress(&inputs, &AllowInput { addresses, hosts }, &mut |_, n| {
            ctx.add(n.saturating_sub(last));
            last = n;
            !cancel.is_cancelled()
        });
        let ms = self.clock.monotonic().saturating_sub(started).as_millis();
        match built {
            Ok(ix) => {
                log::info!(target: "dyno::intel", "index built: lists={} entries={total} ranges={} duration_ms={ms}", inputs.len(), ix.stored_ranges());
                if !self.index.put(lists.revision, Arc::new(ix)) {
                    log::info!(target: "dyno::intel", "index of lists revision {} dropped: a newer one is installed", lists.revision);
                }
                *lock(&self.index_error) = None;
                Ok(())
            }
            Err(IntelError::Cancelled) => Err(JobError::Cancelled(paddock_jobs::CancelReason::User)),
            Err(e) => {
                log::warn!(target: "dyno::intel", "index not built: {e}");
                *lock(&self.index_error) = Some(e.to_string());
                Err(JobError::Failed(e.to_string()))
            }
        }
    }

    /// Updates one subscription as the job `ctx` (download, check, swap), then rebuilds the index.
    pub fn update_list(&self, ctx: &JobContext, id: &str) -> Result<(), JobError> {
        let url = match lock(&self.lists).lists.iter().find(|l| l.id == id).map(|l| l.source.clone()) {
            Some(ListSource::Url { url, .. }) => url,
            _ => return Err(JobError::Failed("That is not a subscription.".into())),
        };
        let mut state = self.state_of(id);
        let result = match self.real_lists() {
            Ok(fetcher) => fetcher.update(id, &url, &mut state, &self.dirs.intel_cache(id), ctx),
            Err(e) => {
                // The page shows it at the list.
                state.status.last_attempt_ms = Some(self.clock.wall_ms());
                state.status.error = Some(e.to_string());
                Err(e)
            }
        };
        {
            let mut store = lock(&self.fetch);
            store.lists.insert(id.to_string(), state);
            let _ = store.save(&self.dirs);
        }
        match result {
            Ok(Outcome::Updated { .. }) => self.rebuild(ctx),
            Ok(Outcome::KeptPrevious { .. }) => Ok(()),
            Err(FetchError::Cancelled) => Err(JobError::Cancelled(paddock_jobs::CancelReason::User)),
            Err(e) => Err(JobError::Failed(e.to_string())),
        }
    }

    /// Updates the location databases (country, then ASN) as the job `ctx`, then loads them. A database that is already of this
    /// month, or not published yet, is not an error.
    pub fn update_geo(&self, ctx: &JobContext) -> Result<(), JobError> {
        let fetcher = self.real_geo();
        // The country database is the one the map needs; the ASN database only adds a network name. A failure of the optional ASN
        // database is logged and shown on the databases' own status line (naming it), and does not fail the job.
        let mut failure = None;
        for source in [COUNTRY, ASN] {
            let mut state = self.state_of(source.id);
            let r = match &fetcher {
                Ok(fetcher) => fetcher.update(source, &mut state, &self.dirs.intel_cache(source.id), ctx),
                Err(why) => {
                    state.status.last_attempt_ms = Some(self.clock.wall_ms());
                    state.status.error = Some(why.to_string());
                    Err(GeoError::Fetch(FetchError::Net(why.to_string())))
                }
            };
            {
                let mut store = lock(&self.fetch);
                store.lists.insert(source.id.to_string(), state);
                let _ = store.save(&self.dirs);
            }
            match r {
                Ok(_) | Err(GeoError::NotPublished) => {}
                Err(GeoError::Fetch(FetchError::Cancelled)) => return Err(JobError::Cancelled(paddock_jobs::CancelReason::User)),
                Err(GeoError::Fetch(FetchError::TooSoon { .. })) => {}
                Err(e) if source.id == ASN.id => {
                    log::warn!(target: "dyno::geo", "optional database failed, job continues: id={} kind={}", source.id, e.kind())
                }
                Err(e) => failure = Some(format!("{}: {e}", source.name)),
            }
        }
        let now_secs = u64::try_from(self.clock.wall_ms() / 1000).unwrap_or(0);
        *self.geo.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(geo_fetch::load_reader(&self.dirs, now_secs));
        failure.map_or(Ok(()), |m| Err(JobError::Failed(m)))
    }

    /// Finds the user's own location: the public address (when the switch is on), located in the local database. Blocks; call it
    /// from a job. The address itself is not kept beyond this call.
    pub fn find_home(&self, ctx: &JobContext) {
        let on = lock(&self.lists).switches.own_location;
        let geo = self.geo();
        let info = if !on {
            // Switched off: the region setting is read locally and sent nowhere.
            let mut h = region_home();
            if h.country.is_none() {
                h.source = "Your location: not asked for (switched off in Settings), and no region setting found".into();
            }
            h
        } else {
            let home = {
                let mut n = lock(&self.net);
                if n.home.is_none() && self.may_go_online().is_ok() {
                    n.home = HomeIp::real(self.clock.clone()).ok().map(Arc::new);
                }
                n.home.clone()
            };
            match home.and_then(|h| h.find(ctx.cancel_token())) {
                Some(found) => match geo.lookup(&found.ip) {
                    Some(tag) => HomeInfo {
                        country: Some(tag.country),
                        source: format!("Your location: from your public IP (via {})", found.via.name()),
                    },
                    None => HomeInfo {
                        country: None,
                        source: "Your location: your public IP is not in the location database yet".into(),
                    },
                },
                None => region_home(),
            }
        };
        *lock(&self.home) = info;
    }

    /// The user's own location as last found. Until a lookup has run, the OS region setting is read (it needs no network).
    pub fn home(&self) -> HomeInfo {
        let mut h = lock(&self.home);
        // The agent of a test reads nothing of the machine it runs on.
        if self.online && h.country.is_none() && h.source == HOME_NOT_LOOKED_UP {
            *h = region_home();
        }
        h.clone()
    }

    /// The jobs that are due now: location databases (when their switch is on and a month is missing), subscriptions on a schedule,
    /// and a first index build.
    pub fn due(&self) -> Vec<JobSpec> {
        let now_ms = self.clock.wall_ms();
        let now_secs = u64::try_from(now_ms / 1000).unwrap_or(0);
        let lists = lock(&self.lists).clone();
        let store = lock(&self.fetch).clone();
        let mut out = Vec::new();
        if lists.switches.location_databases {
            // The first download happens when the map is first opened ([`wants_geo`](Self::wants_geo)); this is the monthly one.
            let have = geo_fetch::newest_month(&self.dirs.intel_cache(COUNTRY.id));
            let last = store.lists.get(COUNTRY.id).and_then(|s| s.status.last_attempt_ms);
            if have.is_some() && geo_fetch::automatic_due(now_secs, last, have) {
                out.push(JobSpec::UpdateGeo);
            }
        }
        for l in &lists.lists {
            if let (
                true,
                ListSource::Url {
                    schedule: Schedule::Automatic { every },
                    ..
                },
            ) = (l.enabled, &l.source)
            {
                let last = store.lists.get(&l.id).and_then(|s| s.status.last_attempt_ms);
                if paddock_download::schedule::automatic_due(last, now_ms, every.duration(), dyno_core::intel_sub::MIN_INTERVAL) {
                    out.push(JobSpec::UpdateList { id: l.id.clone() });
                }
            }
        }
        out
    }

    /// Whether opening the map should start the location job now: the databases are switched on and none is loaded yet, or the
    /// own location was not looked for in the last hour (and its switch is on).
    pub fn wants_geo(&self) -> bool {
        let lists = lock(&self.lists);
        let mut tried = lock(&self.home_tried_ms);
        let now = self.clock.wall_ms();
        let hour = 3_600_000;
        let stale = tried.is_none_or(|t| now.saturating_sub(t) >= hour || t > now);
        let first_db = lists.switches.location_databases && !self.geo().is_on();
        if stale && (first_db || lists.switches.own_location) {
            *tried = Some(now);
            return true;
        }
        false
    }

    /// Knows these places and this home from now on, and looks for nothing: a test agent has neither a database nor the internet.
    #[cfg(any(test, feature = "test-support"))]
    pub fn use_places(&self, places: GeoReader, home: HomeInfo) {
        *self.geo.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(places);
        *lock(&self.home) = home;
        *lock(&self.home_tried_ms) = Some(self.clock.wall_ms());
    }

    /// The map's data for the current connections: aggregated from every row, before any page cap. `flagged` is decided by the
    /// index; no name is looked up.
    pub fn geo_summary(&self, rows: &[(IpAddr, String)], left_out: u32) -> GeoSummary {
        let ix = self.index();
        let geo = self.geo();
        let rows: Vec<GeoRow> = rows
            .iter()
            .map(|(ip, program)| GeoRow {
                remote: *ip,
                program: program.clone(),
                flagged: matches!(ix.check(ip, None), dyno_core::intel::Verdict::Flagged { .. }),
            })
            .collect();
        let date = geo.built.map(|b| {
            let (y, m, d) = geo_fetch::civil(b);
            format!("{y:04}-{m:02}-{d:02}")
        });
        summarise(&rows, geo.is_on().then_some(&*geo as &dyn GeoLookup), date, left_out, &[])
    }

    /// The names of the lists that flag `ip` (empty when none does or the address is allowed); no name is looked up.
    pub fn flagged_by(&self, ip: &IpAddr) -> Vec<String> {
        match self.index().check(ip, None) {
            dyno_core::intel::Verdict::Flagged { matches } => {
                let mut names: Vec<String> = matches.into_iter().map(|m| m.list_name).collect();
                names.dedup();
                names
            }
            _ => Vec::new(),
        }
    }

    /// The folder of a list's cached text.
    pub fn cache_of(&self, id: &str) -> std::path::PathBuf {
        self.dirs.intel_cache(id)
    }
}

/// Whether an edit changes what the index matches (so a rebuild job should follow).
pub fn needs_rebuild(edit: &IntelEdit, outcome: &EditOutcome) -> bool {
    matches!(
        edit,
        IntelEdit::AddList { .. }
            | IntelEdit::RemoveList { .. }
            | IntelEdit::SetEnabled { .. }
            | IntelEdit::SetText { .. }
            | IntelEdit::DedupeApply { .. }
            | IntelEdit::SetAllow { .. }
    ) && !matches!(outcome, EditOutcome::Preview(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geo_db::testdb::{sample_asn, sample_country};
    use crate::intel_fetch::tests::{config, ctx};
    use dyno_core::intel::Verdict;
    use dyno_core::intel_lists::NewSource;
    use flate2::{write::GzEncoder, Compression};
    use paddock_jobs::time::FakeClock;
    use paddock_net::{Egress, FakeWire, Reply, StaticLookup};
    use std::io::Write;
    use std::time::Duration;

    // 2026-11-03 12:00 UTC.
    const NOW_MS: i64 = 1_793_707_200_000;

    struct Rig {
        centre: IntelCentre,
        clock: FakeClock,
        wire: Arc<FakeWire>,
        dirs: Dirs,
        _tmp: paddock_testkit::PrivateTemp,
    }

    fn gz(bytes: &[u8]) -> Vec<u8> {
        let mut e = GzEncoder::new(Vec::new(), Compression::fast());
        e.write_all(bytes).unwrap();
        e.finish().unwrap()
    }

    fn rig(replies: Vec<Reply>) -> Rig {
        let tmp = paddock_testkit::private_tempdir().unwrap();
        let dirs = Dirs::at(tmp.path());
        let clock = FakeClock::at_wall_ms(NOW_MS);
        let mut wire = FakeWire::new();
        for r in replies {
            wire = wire.then(r);
        }
        let wire = Arc::new(wire);
        let lookup = Arc::new(
            StaticLookup::new()
                .with("lists.example", &["93.184.216.34"])
                .with(crate::geo_fetch::HOST, &["93.184.216.35"]),
        );
        let list_egress = Egress::new(crate::intel_fetch::policy(), wire.clone(), lookup.clone(), Arc::new(clock.clone()));
        let geo_egress = Egress::new(crate::geo_fetch::policy(), wire.clone(), lookup, Arc::new(clock.clone()));
        let net = Net {
            lists: Some(Arc::new(Fetcher::new(Arc::new(list_egress), Arc::new(clock.clone()), config()))),
            geo: Some(Arc::new(GeoFetcher::new(Arc::new(geo_egress), Arc::new(clock.clone()), config()))),
            home: None,
        };
        Rig {
            centre: IntelCentre::with_net(dirs.clone(), Arc::new(clock.clone()), net),
            clock,
            wire,
            dirs,
            _tmp: tmp,
        }
    }

    fn add_manual(c: &IntelCentre, name: &str, text: &str) -> String {
        let EditOutcome::Added { id } = c
            .edit(IntelEdit::AddList {
                name: name.into(),
                source: NewSource::Manual { text: text.into() },
            })
            .unwrap()
        else {
            panic!()
        };
        id
    }

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    #[test]
    fn edits_are_saved_and_come_back_after_a_restart() {
        let r = rig(vec![]);
        let id = add_manual(&r.centre, "Work", "8.8.8.8 # dns\n8.8.0.0/16");
        r.centre.edit(IntelEdit::SetAllow { text: "9.9.9.9".into() }).unwrap();
        let again = IntelCentre::new(r.dirs.clone(), Arc::new(r.clock.clone()), true);
        let st = again.status();
        assert_eq!(st.lists.len(), 1);
        assert_eq!((st.lists[0].id.as_str(), st.lists[0].name.as_str()), (id.as_str(), "Work"));
        assert_eq!(
            (st.lists[0].counts.entries, st.lists[0].counts.covered),
            (2, 0),
            "as typed, until duplicates are removed"
        );
        assert_eq!(st.allow, "9.9.9.9");
        assert!(st.geo.switches.location_databases && st.geo.switches.own_location, "on by default");
        assert!(!st.first_run_note.is_empty() && st.geo.attribution.contains("DB-IP"));
    }

    /// The agents of the tests are made so, and a list that can't be fetched says why.
    #[test]
    fn an_agent_that_may_not_go_online_makes_no_connection() {
        let r = rig(vec![]);
        let centre = IntelCentre::new(r.dirs.clone(), Arc::new(r.clock.clone()), false);
        let edit = IntelEdit::AddList {
            name: "Made up".into(),
            source: NewSource::Url {
                url: "https://lists.example/bad.txt".into(),
                every_hours: None,
            },
        };
        let EditOutcome::Added { id } = centre.edit(edit).unwrap() else {
            panic!()
        };
        assert!(centre.update_list(&ctx(), &id).is_err());
        assert!(centre.update_geo(&ctx()).is_err());
        centre.find_home(&ctx());
        let status = centre.status();
        assert_eq!(status.lists[0].counts.error.as_deref(), Some("This agent doesn't go online."));
        assert_eq!(status.lists[0].counts.last_attempt_ms, Some(NOW_MS));
        assert!(status.geo.country.error.is_some());
        let net = lock(&centre.net);
        assert!(net.lists.is_none() && net.geo.is_none() && net.home.is_none());
    }

    /// The lists files in the data folder, with what they hold.
    fn on_disk(dirs: &Dirs) -> Vec<(String, String)> {
        let folder = dirs.intel_lists().parent().unwrap().to_owned();
        let files = std::fs::read_dir(folder).unwrap().map(|e| e.unwrap().path());
        let name = |p: &std::path::Path| p.file_name().unwrap().to_str().unwrap().to_owned();
        let mut all: Vec<_> = files
            .filter(|p| name(p).starts_with("intel-lists"))
            .map(|p| (name(&p), std::fs::read_to_string(&p).unwrap_or_default()))
            .collect();
        all.sort();
        all
    }

    /// Typed lists exist nowhere else, so the next edit may not write over what could not be read.
    #[test]
    fn a_damaged_lists_file_is_kept_beside_and_reported() {
        for (damaged, why) in [("{ nope", "damaged"), (r#"{"version": 7}"#, "from a newer Dyno")] {
            let r = rig(vec![]);
            std::fs::write(r.dirs.intel_lists(), damaged).unwrap();
            let centre = IntelCentre::new(r.dirs.clone(), Arc::new(r.clock.clone()), true);
            let says = centre.status().lists_error.unwrap();
            assert!(says.contains(why) && says.contains("intel-lists.damaged-"), "{says}");
            add_manual(&centre, "Work", "8.8.8.8");
            let files = on_disk(&r.dirs);
            assert_eq!(files.len(), 2, "{files:?}");
            assert_eq!(files[0].1, damaged);
            assert!(files[0].0.starts_with("intel-lists.damaged-") && files[1].1.contains("8.8.8.8"));
            let next = IntelCentre::new(r.dirs.clone(), Arc::new(r.clock.clone()), true).status();
            // As long as that file is there, each start names it (517).
            let says = next.lists_error.unwrap();
            assert!(says.contains(&files[0].0) && next.lists.len() == 1, "{says}");
            std::fs::remove_file(r.dirs.intel_lists().with_file_name(&files[0].0)).unwrap();
            let last = IntelCentre::new(r.dirs.clone(), Arc::new(r.clock.clone()), true).status();
            assert_eq!((last.lists_error, last.lists.len()), (None, 1));
        }
    }

    /// Each list can have its size and all together be more than the next start reads (516).
    #[test]
    fn lists_that_the_next_start_could_not_read_are_refused() {
        let r = rig(vec![]);
        let mut centre = IntelCentre::new(r.dirs.clone(), Arc::new(r.clock.clone()), true);
        assert_eq!(centre.most, MAX_FILE);
        add_manual(&centre, "Work", "8.8.8.8");
        let before = on_disk(&r.dirs);
        centre.most = before[0].1.len() as u64 + 50;
        let text = "9.9.9.9\n".repeat(20);
        let refused = centre.edit(IntelEdit::SetAllow { text });
        assert!(matches!(refused, Err(EditError::TooMuch(_))), "{refused:?}");
        assert_eq!((on_disk(&r.dirs), centre.status().allow), (before, String::new()));
        // What makes them smaller is no trouble.
        let id = centre.status().lists[0].id.clone();
        centre.edit(IntelEdit::RemoveList { id }).unwrap();
    }

    /// A file that is there and can't be read may be whole, so nothing is changed until it can.
    #[test]
    fn a_lists_file_that_cannot_be_read_stops_every_edit() {
        let r = rig(vec![]);
        // A folder in its place can't be read as a file on any system.
        std::fs::create_dir(r.dirs.intel_lists()).unwrap();
        let centre = IntelCentre::new(r.dirs.clone(), Arc::new(r.clock.clone()), true);
        let says = centre.status().lists_error.unwrap();
        assert!(says.contains("could not be read") && says.contains("start Dyno again"), "{says}");
        let refused = centre.edit(IntelEdit::SetAllow { text: "9.9.9.9".into() });
        assert_eq!(refused, Err(EditError::NotRead(says)));
        assert_eq!(centre.status().allow, "");
        assert!(r.dirs.intel_lists().is_dir());
    }

    #[test]
    fn an_edit_that_cannot_be_saved_is_refused_and_changes_nothing() {
        let r = rig(vec![]);
        let id = add_manual(&r.centre, "Work", "8.8.8.8");
        std::fs::remove_file(r.dirs.intel_lists()).unwrap();
        std::fs::create_dir(r.dirs.intel_lists()).unwrap();
        let fetched = r.dirs.intel_cache(&id);
        std::fs::create_dir_all(&fetched).unwrap();
        for edit in [IntelEdit::SetAllow { text: "9.9.9.9".into() }, IntelEdit::RemoveList { id }] {
            let refused = r.centre.edit(edit).unwrap_err();
            assert!(matches!(&refused, EditError::NotSaved(_)), "{refused:?}");
            assert!(refused
                .to_string()
                .starts_with("The lists could not be saved, so nothing was changed: "));
        }
        let status = r.centre.status();
        assert_eq!((status.allow.as_str(), status.lists.len()), ("", 1));
        assert!(fetched.is_dir(), "a list that stays keeps what was fetched for it");
    }

    #[test]
    fn a_picked_file_becomes_a_list_and_one_that_is_too_large_is_refused_with_its_size() {
        let r = rig(vec![]);
        let file = r.dirs.root().join("bad.txt");
        // Larger than a message between the window and the agent.
        let line = "# made up\n";
        let mut text = String::from("\u{feff}8.8.8.8\n");
        text.push_str(&line.repeat(dyno_core::protocol::MAX_FRAME / line.len() + 1));
        std::fs::write(&file, &text).unwrap();
        let (_, added) = r.centre.import("Bad".into(), &file).unwrap();
        assert!(matches!(added, EditOutcome::Added { .. }));
        let status = r.centre.status();
        assert_eq!(status.lists[0].counts.entries, 1, "the mark at the start of the file is not text");
        assert_eq!(status.lists[0].source, ListSource::File { name: "bad.txt".into() });
        let large = std::fs::File::create(&file).unwrap();
        large.set_len(20 << 20).unwrap();
        let refused = r.centre.import("Large".into(), &file).unwrap_err().to_string();
        assert_eq!(
            refused,
            "The file has 20.0 MB, and a list can have at most 16 MB. Split it into several files."
        );
        for (path, why) in [
            (r.dirs.root().join("gone.txt"), "The file could not be read"),
            (r.dirs.root().to_owned(), "file"),
        ] {
            let refused = r.centre.import("Other".into(), &path).unwrap_err().to_string();
            assert!(refused.contains(why), "{refused}");
        }
        assert_eq!(r.centre.status().lists.len(), 1);
    }

    #[test]
    fn the_index_is_built_by_a_job_and_matches_lists_allows_and_names() {
        let r = rig(vec![]);
        add_manual(&r.centre, "A", "8.8.8.0/24 # office scanner\nevil.example");
        add_manual(&r.centre, "B", "8.8.8.0/24");
        r.centre
            .edit(IntelEdit::SetAllow {
                text: "8.8.8.9\nupdate.example".into(),
            })
            .unwrap();
        assert_eq!(
            r.centre.index().check(&ip("8.8.8.8"), None),
            Verdict::Clean,
            "nothing before the build"
        );
        r.centre.rebuild(&ctx()).unwrap();
        let Verdict::Flagged { matches } = r.centre.index().check(&ip("8.8.8.8"), None) else {
            panic!()
        };
        assert_eq!(matches.len(), 2, "both lists are named");
        assert_eq!(matches[0].note.as_deref(), Some("office scanner"));
        assert!(matches!(r.centre.index().check(&ip("8.8.8.9"), None), Verdict::Allowed { .. }));
        assert!(matches!(
            r.centre.index().check(&ip("1.2.3.4"), Some("x.evil.example")),
            Verdict::Flagged { .. }
        ));
        let st = r.centre.status();
        assert_eq!((st.index_ranges, st.index_error), (1, None));
    }

    /// Dyno ADR 0034: an edit lands after a rebuild read the lists; the job start answers the running job, so the edit's own rebuild never
    /// runs. The running build builds again from the new lists, and the disabled list stops matching.
    #[test]
    fn a_rebuild_whose_lists_changed_meanwhile_builds_again() {
        let r = rig(vec![]);
        let id = add_manual(&r.centre, "A", "8.8.8.8");
        let edited = std::cell::Cell::new(false);
        r.centre
            .rebuild_with(&ctx(), &|pass| {
                if pass == 0 {
                    r.centre
                        .edit(IntelEdit::SetEnabled {
                            id: id.clone(),
                            enabled: false,
                        })
                        .unwrap();
                    edited.set(true);
                }
            })
            .unwrap();
        assert!(edited.get());
        assert!(
            !matches!(r.centre.index().check(&ip("8.8.8.8"), None), Verdict::Flagged { .. }),
            "the disabled list no longer matches"
        );
    }

    /// Dyno ADR 0034: a job start asks the running rebuild to cover it. While the build is in its loop it does (and builds again though the
    /// lists did not move); once it decided to end it does not, and the start makes a job of its own.
    #[test]
    fn a_rebuild_asked_to_cover_a_start_builds_again_and_one_that_ended_does_not() {
        let r = rig(vec![]);
        add_manual(&r.centre, "A", "8.8.8.8");
        let passes = std::cell::Cell::new(0);
        let asked = std::cell::Cell::new(false);
        r.centre
            .rebuild_hooked(&ctx(), &|pass| passes.set(pass + 1), &|| {
                if !asked.replace(true) {
                    assert!(r.centre.coalesce_into_running(), "the build is still in its loop");
                }
            })
            .unwrap();
        assert_eq!(passes.get(), 2, "the covered request made it build once more");
        assert!(!r.centre.coalesce_into_running(), "it ended: a start must make a job of its own");
    }

    /// Dyno ADR 0034 (decision 3): a rebuild whose job was cancelled is ending, so it does not cover a start that comes after the cancel:
    /// the start makes a job of its own, and the edit it is for is indexed. A start that came before the cancel is cancelled with the job
    /// it was answered with, which the Jobs view shows.
    #[test]
    fn a_cancelled_rebuild_does_not_cover_a_start() {
        let r = rig(vec![]);
        add_manual(&r.centre, "A", "8.8.8.8");
        let job = ctx();
        let covered = std::cell::Cell::new(None);
        r.centre
            .rebuild_hooked(&job, &|_| {}, &|| {
                if covered.get().is_none() {
                    job.cancel_token().cancel();
                    covered.set(Some(r.centre.coalesce_into_running()));
                }
            })
            .unwrap();
        assert_eq!(covered.get(), Some(false), "a cancelled build does not cover the start");
        assert!(!r.centre.coalesce_into_running(), "it ended: a start makes a job of its own");
    }

    /// Dyno ADR 0034: an index of an older revision does not replace an installed newer one.
    #[test]
    fn an_index_of_an_older_revision_is_refused() {
        let r = rig(vec![]);
        add_manual(&r.centre, "A", "8.8.8.8");
        r.centre.rebuild(&ctx()).unwrap();
        let installed = r.centre.index();
        assert!(!r.centre.index.put(0, Arc::new(IntelIndex::default())));
        assert!(Arc::ptr_eq(&installed, &r.centre.index()));
    }

    #[test]
    fn a_cancelled_build_keeps_the_old_index_and_a_limit_is_reported() {
        let r = rig(vec![]);
        add_manual(&r.centre, "A", "8.8.8.8");
        r.centre.rebuild(&ctx()).unwrap();
        let big: String = (0..40_000)
            .map(|i| format!("{}.{}.{}.1\n", 20 + i / 65_536, (i / 256) % 256, i % 256))
            .collect();
        add_manual(&r.centre, "Big", &big);
        let job = ctx();
        job.cancel_token().cancel();
        assert!(matches!(r.centre.rebuild(&job), Err(JobError::Cancelled(_))));
        assert!(
            matches!(r.centre.index().check(&ip("8.8.8.8"), None), Verdict::Flagged { .. }),
            "the old index is still in use"
        );
        assert_eq!(r.centre.index().stored_ranges(), 1);
    }

    #[test]
    fn a_subscription_is_fetched_as_a_job_then_the_index_includes_it_and_removing_it_deletes_its_text() {
        let r = rig(vec![Reply::ok(b"# list\n1.2.3.0/24 # c2 range\n")]);
        let EditOutcome::Added { id } = r
            .centre
            .edit(IntelEdit::AddList {
                name: "Feed".into(),
                source: NewSource::Url {
                    url: "https://lists.example/feed.txt".into(),
                    every_hours: Some(24),
                },
            })
            .unwrap()
        else {
            panic!()
        };
        r.centre.update_list(&ctx(), &id).unwrap();
        assert!(matches!(r.centre.index().check(&ip("1.2.3.4"), None), Verdict::Flagged { .. }));
        let st = r.centre.status();
        assert_eq!(st.lists[0].counts.entries, 1);
        assert_eq!(st.lists[0].counts.last_fetched_ms, Some(NOW_MS));
        assert!(st.lists[0].next_allowed_ms.is_some(), "the hourly floor is shown");
        assert!(r.dirs.intel_cache(&id).join("list.txt").is_file());
        // The fetch state survives a restart (outside the cache).
        assert!(FetchStore::load(&r.dirs).lists.contains_key(&id));
        r.centre.edit(IntelEdit::RemoveList { id: id.clone() }).unwrap();
        assert!(!r.dirs.intel_cache(&id).exists());
        assert!(!FetchStore::load(&r.dirs).lists.contains_key(&id));
        assert_eq!(r.wire.sends(), 1);
    }

    #[test]
    fn a_failed_subscription_update_fails_the_job_with_the_reason_and_keeps_it_on_the_page() {
        let r = rig(vec![Reply::status(404)]);
        let EditOutcome::Added { id } = r
            .centre
            .edit(IntelEdit::AddList {
                name: "Feed".into(),
                source: NewSource::Url {
                    url: "https://lists.example/gone.txt".into(),
                    every_hours: None,
                },
            })
            .unwrap()
        else {
            panic!()
        };
        let e = r.centre.update_list(&ctx(), &id).unwrap_err();
        assert!(matches!(&e, JobError::Failed(m) if m.contains("404")), "{e:?}");
        assert!(r.centre.status().lists[0].counts.error.as_deref().unwrap().contains("404"));
    }

    #[test]
    fn what_is_due_follows_the_schedules_and_the_switches() {
        let r = rig(vec![]);
        let EditOutcome::Added { id } = r
            .centre
            .edit(IntelEdit::AddList {
                name: "Feed".into(),
                source: NewSource::Url {
                    url: "https://lists.example/feed.txt".into(),
                    every_hours: Some(24),
                },
            })
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(
            r.centre.due(),
            vec![JobSpec::UpdateList { id: id.clone() }],
            "never fetched: due; no database yet: the map's first open starts that"
        );
        r.centre
            .edit(IntelEdit::SetSchedule {
                id: id.clone(),
                every_hours: None,
            })
            .unwrap();
        assert!(r.centre.due().is_empty(), "manual subscriptions never start alone");
        r.centre.edit(IntelEdit::SetSchedule { id, every_hours: Some(24) }).unwrap();
        r.centre
            .edit(IntelEdit::SetEnabled {
                id: "list-1".into(),
                enabled: false,
            })
            .unwrap();
        assert!(r.centre.due().is_empty(), "an off list is not fetched");
    }

    #[test]
    fn opening_the_map_starts_the_location_job_once_an_hour_and_respects_the_switches() {
        let r = rig(vec![]);
        assert!(r.centre.wants_geo(), "no database yet");
        assert!(!r.centre.wants_geo(), "asked just now");
        r.clock.advance(Duration::from_secs(3601));
        assert!(r.centre.wants_geo(), "the own location is looked up again after an hour");
        let off = dyno_core::intel_lists::NetSwitches {
            location_databases: false,
            own_location: false,
            first_run_note_seen: true,
        };
        r.centre.edit(IntelEdit::SetSwitches { switches: off }).unwrap();
        r.clock.advance(Duration::from_secs(7200));
        assert!(!r.centre.wants_geo(), "both switches off: nothing goes online");
        assert!(r.centre.due().is_empty());
    }

    #[test]
    fn an_asn_database_that_fails_does_not_fail_the_job_but_names_itself_on_its_status_line() {
        let built = u64::try_from(NOW_MS / 1000).unwrap() - 3600;
        let r = rig(vec![Reply::ok(&gz(&sample_country(built))), Reply::ok(&gz(&sample_country(built)))]);
        r.centre.update_geo(&ctx()).expect("country is fine");
        let st = r.centre.status();
        assert!(st.geo.database_on);
        assert!(st.geo.country.error.is_none());
        let msg = st.geo.asn.error.expect("the ASN failure is shown");
        assert!(msg.starts_with("IP to ASN database:"), "{msg}");
        // The country database failing is the job's failure, and says which one.
        let r = rig(vec![Reply::ok(&gz(&sample_asn(built))), Reply::ok(&gz(&sample_asn(built)))]);
        let e = r.centre.update_geo(&ctx()).unwrap_err().to_string();
        assert!(e.starts_with("IP to Country database:"), "{e}");
    }

    #[test]
    fn the_location_databases_download_as_a_job_and_the_summary_counts_flagged_connections() {
        let built = u64::try_from(NOW_MS / 1000).unwrap() - 3600;
        let r = rig(vec![Reply::ok(&gz(&sample_country(built))), Reply::ok(&gz(&sample_asn(built)))]);
        add_manual(&r.centre, "A", "8.8.8.0/24");
        r.centre.rebuild(&ctx()).unwrap();
        r.centre.update_geo(&ctx()).unwrap();
        assert!(r.centre.geo().is_on());
        let st = r.centre.status();
        assert!(st.geo.database_on && st.geo.db_date.is_some());
        assert_eq!(st.geo.country.last_fetched_ms, Some(NOW_MS));
        // The sample databases cover documentation ranges, which are never located: everything public is "unknown", the rest local.
        let s = r.centre.geo_summary(
            &[
                (ip("8.8.8.8"), "Firefox".into()),
                (ip("192.0.2.5"), "Mail".into()),
                (ip("10.0.0.2"), "Mail".into()),
            ],
            7,
        );
        assert_eq!((s.unknown, s.truncated, s.database_on), (1, 7, true));
        assert_eq!(s.local.iter().map(|g| g.connections).sum::<u32>(), 2);
        assert_eq!(r.wire.sends(), 2);
    }

    #[test]
    fn without_any_database_the_summary_says_so_and_nothing_is_located() {
        let r = rig(vec![]);
        let s = r.centre.geo_summary(&[(ip("8.8.8.8"), "A".into())], 0);
        assert_eq!((s.database_on, s.unknown, s.countries.len()), (false, 1, 0));
    }

    #[test]
    fn the_own_location_is_not_asked_for_when_its_switch_is_off() {
        let r = rig(vec![]);
        r.centre
            .edit(IntelEdit::SetSwitches {
                switches: dyno_core::intel_lists::NetSwitches {
                    own_location: false,
                    ..Default::default()
                },
            })
            .unwrap();
        r.centre.find_home(&ctx());
        let h = r.centre.home();
        assert!(
            h.source.contains("region setting") || h.source.contains("switched off"),
            "either the region setting named a country or it says why not: {}",
            h.source
        );
        assert!(!h.source.contains("public IP"), "the address lookup was not made");
        assert_eq!(r.wire.sends(), 0);
    }

    #[test]
    fn before_any_lookup_the_home_is_the_region_setting_not_a_blank() {
        let r = rig(vec![]);
        let h = r.centre.home();
        assert!(
            h.source == "Your location: from your region setting" || h.source == "Your location: unknown (no region setting found)",
            "{}",
            h.source
        );
        assert_eq!(h.country.is_some(), h.source.contains("from your region setting"));
        assert_eq!(r.centre.status().geo.home_source, h.source, "the page says the same");
        assert_eq!(r.wire.sends(), 0, "reading the region setting sends nothing");
    }
}
