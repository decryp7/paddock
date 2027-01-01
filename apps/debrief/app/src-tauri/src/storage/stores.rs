//! Housekeeping for the store folders (`<data>/stores/<window>-<pid>-<n>`): what each one weighs, when it was last
//! used and whether anything still needs it, and removing the ones nothing needs.
//!
//! A folder is
//! - `open`: a window has it open (never removed),
//! - `session`: an autosaved session reopens it after a crash (kept, so the session can be restored),
//! - `running`: another Debrief process (its pid is in the name) is still using it,
//! - `orphaned`: nothing references it; typically the extraction of a project that was closed, or a store a busy
//!   file system could not remove when its window closed.
//!
//! Only orphaned folders are ever removed, and the state is decided again at the moment of removal, so a store opened
//! (or a process started) since the list was shown is skipped with a reason. Ids are folder names, checked to be one
//! plain path component of the stores folder; links are never followed ([`super::walk`]). A missing stores folder is an
//! empty list, a locked file is a skipped item with its reason.

use super::model::{CategoryClearResult, CategoryId};
use super::plan::Step;
use super::walk::{self, Budget, Stays};
use crate::lifecycle::{NeededStores, SessionUnread};
use crate::paths::resolved;
use paddock_env::{there, There};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::time::SystemTime;

/// Why a store folder is kept or may go.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum StoreState {
    Open,
    Session,
    Running,
    Orphaned,
}

/// One store folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreFolder {
    /// The folder's name (what `storage_stores_clear` takes).
    pub id: String,
    pub bytes: u64,
    pub files: u64,
    /// When something in it last changed (ms since the epoch); `None` when the file system does not say.
    pub last_used_ms: Option<i64>,
    pub state: StoreState,
}

/// Every store folder, newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreFolders {
    pub folders: Vec<StoreFolder>,
    pub total_bytes: u64,
    /// What removing every orphaned folder would free.
    pub orphaned_bytes: u64,
    /// The scan stopped at its limits: sizes are lower bounds.
    pub capped: bool,
}

/// A folder that stayed, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreSkipped {
    pub id: String,
    pub reason: String,
}

/// What removing store folders did.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StoreClearResult {
    pub freed_bytes: u64,
    pub removed: Vec<String>,
    pub skipped: Vec<StoreSkipped>,
    pub cancelled: bool,
}

/// The automatic clean-up: orphaned store folders unused for this many days are removed when Debrief starts. 0 = off.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StoragePolicy {
    pub auto_clean_days: u32,
}

/// Longest automatic clean-up age accepted (a year).
pub const MAX_AUTO_CLEAN_DAYS: u32 = 365;

impl StoragePolicy {
    /// Refuses an age past [`MAX_AUTO_CLEAN_DAYS`] with what to enter.
    pub fn checked(self) -> Result<StoragePolicy, String> {
        if self.auto_clean_days > MAX_AUTO_CLEAN_DAYS {
            return Err(format!(
                "the automatic clean-up age is at most {MAX_AUTO_CLEAN_DAYS} days; use 0 to switch it off"
            ));
        }
        Ok(self)
    }
}

/// What decides whether a folder is needed.
pub struct Needs<'a> {
    /// The stores folder.
    pub root: &'a Path,
    /// Store folders windows have open; `None` when that is not known, and then no folder may go.
    pub open: Option<&'a [PathBuf]>,
    /// Store folders autosaved sessions reopen; an error when a session cannot be read, and then no folder may go.
    pub kept: Result<&'a NeededStores, &'a SessionUnread>,
    /// Whether a Debrief process with this id is running.
    pub alive: &'a dyn Fn(u32) -> bool,
}

/// What still needs `dir`; an error with the reason when that is not known.
fn state_of(needs: &Needs, dir: &Path) -> Result<StoreState, String> {
    let real = |p: &Path| resolved(p).map_err(|e| format!("whether something still needs it is not known ({})", walk::reason(&e)));
    let dir = real(dir)?;
    // An opened `.debriefz` is a store one folder deeper.
    let holds_one_of = |list: &[PathBuf]| -> Result<bool, String> {
        for p in list {
            if real(p)?.starts_with(&dir) {
                return Ok(true);
            }
        }
        Ok(false)
    };
    let open = needs.open.ok_or("which stores the windows have open is not known")?;
    if holds_one_of(open)? {
        return Ok(StoreState::Open);
    }
    let by_session = needs.kept.map_err(ToString::to_string).and_then(|kept| holds_one_of(kept));
    if by_session == Ok(true) {
        return Ok(StoreState::Session);
    }
    if crate::engine::scratch_pid(&dir).is_some_and(|pid| (needs.alive)(pid)) {
        return Ok(StoreState::Running);
    }
    by_session.map(|_| StoreState::Orphaned)
}

/// The newest change among the folder and its direct entries (cheap: one level), in ms. An error when one of them cannot be read: it
/// may be the newest.
fn last_used(dir: &Path) -> std::io::Result<i64> {
    let mut newest = std::fs::metadata(dir)?.modified()?;
    for entry in std::fs::read_dir(dir)? {
        match there(entry?.metadata()) {
            There::Yes(m) => newest = newest.max(m.modified()?),
            There::No => {}
            There::NotKnown(why) => return Err(why),
        }
    }
    let since = newest.duration_since(SystemTime::UNIX_EPOCH).map_err(std::io::Error::other)?;
    Ok(since.as_millis() as i64)
}

/// The store folders under `needs.root` (real folders only; files and links in it are not stores). What cannot be looked at makes the
/// sizes lower bounds (`capped`). A folder of which it is not known whether something needs it is listed as orphaned: [`clear`] keeps it
/// and says why.
pub fn list(needs: &Needs, budget: &mut Budget) -> std::io::Result<StoreFolders> {
    let mut out = StoreFolders::default();
    let entries = match there(std::fs::read_dir(needs.root)) {
        There::Yes(entries) => entries,
        There::No => return Ok(out),
        There::NotKnown(why) => return Err(why),
    };
    for e in entries {
        let e = e?;
        let path = e.path();
        match there(path.symlink_metadata()) {
            There::Yes(m) if m.is_dir() => {}
            There::Yes(_) | There::No => continue,
            There::NotKnown(_) => {
                out.capped = true;
                continue;
            }
        }
        // Debrief gives every store an ASCII name.
        let Some(id) = e.file_name().to_str().map(String::from) else {
            continue;
        };
        let size = walk::size_of(&path, budget);
        let folder = StoreFolder {
            id,
            bytes: size.bytes,
            files: size.files,
            last_used_ms: last_used(&path).ok(),
            state: state_of(needs, &path).unwrap_or(StoreState::Orphaned),
        };
        out.capped |= size.capped || size.unread > 0;
        out.total_bytes += folder.bytes;
        if folder.state == StoreState::Orphaned {
            out.orphaned_bytes += folder.bytes;
        }
        out.folders.push(folder);
    }
    out.folders
        .sort_by(|a, b| b.last_used_ms.cmp(&a.last_used_ms).then_with(|| a.id.cmp(&b.id)));
    Ok(out)
}

/// `id` as a path under the stores folder, if it is one plain folder name.
fn folder_of(root: &Path, id: &str) -> Option<PathBuf> {
    let mut parts = Path::new(id).components();
    match (parts.next(), parts.next()) {
        (Some(std::path::Component::Normal(name)), None) if name == std::ffi::OsStr::new(id) => Some(root.join(id)),
        _ => None,
    }
}

fn why(state: StoreState) -> &'static str {
    match state {
        StoreState::Open => "a window has this store open",
        StoreState::Session => "a saved session reopens this store; restore or discard the session first",
        StoreState::Running => "another Debrief process is using this store",
        StoreState::Orphaned => "",
    }
}

/// Removes the orphaned folders among `ids`; every other id stays with the reason.
/// `step` says how far it is.
pub fn clear(needs: &Needs, ids: &[String], cancel: &AtomicBool, step: &mut dyn FnMut(Step)) -> StoreClearResult {
    clear_if(needs, ids, cancel, step, |_| Ok(true))
}

fn clear_if(
    needs: &Needs,
    ids: &[String],
    cancel: &AtomicBool,
    step: &mut dyn FnMut(Step),
    wanted: impl Fn(&Path) -> Result<bool, String>,
) -> StoreClearResult {
    let mut result = StoreClearResult::default();
    let skip = |result: &mut StoreClearResult, id: &str, reason: String| {
        result.skipped.push(StoreSkipped {
            id: id.to_string(),
            reason,
        });
    };
    for (n, id) in ids.iter().enumerate() {
        if n > 0 {
            step(Step::Item);
        }
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            result.cancelled = true;
            break;
        }
        let Some(dir) = folder_of(needs.root, id) else {
            skip(&mut result, id, "not a store folder name".into());
            continue;
        };
        match std::fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                skip(&mut result, id, "already gone".into());
                continue;
            }
            Ok(m) if m.is_dir() => {}
            Err(e) => {
                skip(&mut result, id, format!("it could not be looked at ({})", walk::reason(&e)));
                continue;
            }
            Ok(_) => {
                skip(&mut result, id, "not a store folder".into());
                continue;
            }
        }
        match state_of(needs, &dir) {
            Ok(StoreState::Orphaned) => {}
            Ok(needed) => {
                skip(&mut result, id, why(needed).into());
                continue;
            }
            Err(not_known) => {
                skip(&mut result, id, not_known);
                continue;
            }
        }
        match wanted(&dir) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(not_known) => {
                skip(&mut result, id, not_known);
                continue;
            }
        }
        let whole = match walk::whole(&dir, cancel, &mut |n| step(Step::Looked(n))) {
            Ok(whole) => whole,
            Err(Stays::Cancelled) => {
                result.cancelled = true;
                break;
            }
            Err(stays) => {
                skip(&mut result, id, stays.reason().into());
                continue;
            }
        };
        let mut part = CategoryClearResult::new(CategoryId::Stores);
        if walk::remove(&whole, cancel, &mut part) {
            result.freed_bytes += whole.size.bytes;
            result.removed.push(id.clone());
        } else {
            let reason = part
                .skipped
                .first()
                .map_or_else(|| "could not be removed".to_string(), |s| s.reason.clone());
            result.cancelled |= part.cut_short;
            skip(&mut result, id, reason);
        }
    }
    result
}

/// Removes orphaned folders not used for `days` days (the automatic policy, run at start-up).
pub fn clear_unused_for(needs: &Needs, days: u32, now_ms: i64, cancel: &AtomicBool) -> StoreClearResult {
    let ids = match there(std::fs::read_dir(needs.root)) {
        There::Yes(entries) => entries
            // Debrief gives every store an ASCII name.
            .filter_map(|e| e.map(|e| e.file_name().into_string().ok()).transpose())
            .collect::<std::io::Result<Vec<String>>>(),
        There::No => Ok(Vec::new()),
        There::NotKnown(why) => Err(why),
    };
    let ids = match ids {
        Ok(ids) => ids,
        Err(e) => {
            return StoreClearResult {
                skipped: vec![StoreSkipped {
                    id: "stores".into(),
                    reason: format!("the folder of the stores could not be read ({})", walk::reason(&e)),
                }],
                ..StoreClearResult::default()
            }
        }
    };
    let limit = i64::from(days) * 86_400_000;
    clear_if(needs, &ids, cancel, &mut |_| {}, |dir| {
        let last = last_used(dir).map_err(|e| format!("when it was last used is not known ({})", walk::reason(&e)))?;
        Ok(now_ms.saturating_sub(last) >= limit)
    })
    .without_skips()
}

impl StoreClearResult {
    /// The automatic run reports only what it removed and what it could not remove, not the folders still needed.
    fn without_skips(mut self) -> StoreClearResult {
        self.skipped
            .retain(|s| !s.reason.starts_with("a window") && !s.reason.starts_with("a saved") && !s.reason.starts_with("another"));
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::walk::tests::write;
    use crate::test_support::TempDir;

    fn no_one(_: u32) -> bool {
        false
    }

    fn needs<'a>(root: &'a Path, open: &'a [PathBuf], kept: &'a NeededStores, alive: &'a dyn Fn(u32) -> bool) -> Needs<'a> {
        Needs {
            root,
            open: Some(open),
            kept: Ok(kept),
            alive,
        }
    }

    fn make(root: &Path, name: &str, bytes: usize) -> PathBuf {
        let dir = root.join(name);
        write(&dir.join("data.duckdb"), bytes);
        dir
    }

    #[test]
    fn folders_are_sized_classified_and_listed_newest_first() {
        let d = TempDir::new("stores-list");
        let open = make(&d.0, "main-1-1", 100);
        let kept = make(&d.0, "w-2-1", 200);
        make(&d.0, "w-3-4", 300);
        make(&d.0, "w-777-1", 400);
        write(&d.0.join("stray.txt"), 5);
        let (open_l, kept_l) = ([open], vec![kept].into());
        let alive = |pid: u32| pid == 777;
        let l = list(&needs(&d.0, &open_l, &kept_l, &alive), &mut Budget::standard()).unwrap();
        let by = |id: &str| l.folders.iter().find(|f| f.id == id).unwrap();
        assert_eq!(l.folders.len(), 4, "the stray file is not a store");
        assert_eq!((by("main-1-1").state, by("main-1-1").bytes), (StoreState::Open, 100));
        assert_eq!(by("w-2-1").state, StoreState::Session);
        assert_eq!(by("w-3-4").state, StoreState::Orphaned);
        assert_eq!(by("w-777-1").state, StoreState::Running);
        assert_eq!((l.total_bytes, l.orphaned_bytes), (1000, 300));
        assert!(by("w-3-4").last_used_ms.is_some());
        assert!(!l.capped);
    }

    #[test]
    fn a_missing_stores_folder_is_an_empty_list_and_nothing_to_clear() {
        let d = TempDir::new("stores-missing");
        let root = d.0.join("nope");
        let l = list(&needs(&root, &[], &Vec::new().into(), &no_one), &mut Budget::standard()).unwrap();
        assert_eq!(l, StoreFolders::default());
        let r = clear(
            &needs(&root, &[], &Vec::new().into(), &no_one),
            &["w-1-1".into()],
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert_eq!((r.removed.len(), r.skipped[0].reason.as_str()), (0, "already gone"));
    }

    #[test]
    fn only_orphaned_folders_are_removed_and_the_others_say_why() {
        let d = TempDir::new("stores-clear");
        let open = make(&d.0, "main-1-1", 10);
        let kept = make(&d.0, "w-2-1", 10);
        let gone = make(&d.0, "w-3-4", 50);
        make(&d.0, "w-777-1", 10);
        let (open_l, kept_l) = ([open.clone()], vec![kept.clone()].into());
        let alive = |pid: u32| pid == 777;
        let ids: Vec<String> = ["main-1-1", "w-2-1", "w-3-4", "w-777-1", "../escape", "a/b", "", ".."]
            .map(String::from)
            .to_vec();
        let r = clear(&needs(&d.0, &open_l, &kept_l, &alive), &ids, &AtomicBool::new(false), &mut |_| {});
        assert_eq!(r.removed, ["w-3-4"]);
        assert_eq!(r.freed_bytes, 50);
        assert!(!gone.exists() && open.exists() && kept.exists() && d.0.join("w-777-1").exists());
        let reasons: std::collections::HashMap<&str, &str> = r.skipped.iter().map(|s| (s.id.as_str(), s.reason.as_str())).collect();
        assert!(reasons["main-1-1"].contains("open"));
        assert!(reasons["w-2-1"].contains("session"));
        assert!(reasons["w-777-1"].contains("another Debrief"));
        for bad in ["../escape", "a/b", "", ".."] {
            assert_eq!(reasons[bad], "not a store folder name", "{bad:?}");
        }
    }

    /// Nobody could say what the windows have open: a click and the automatic clean-up keep every store, and the click says why.
    #[test]
    fn without_knowing_the_open_stores_every_store_stays() {
        let d = TempDir::new("stores-open-unknown");
        let dir = make(&d.0, "w-3-4", 10);
        let kept = Vec::new().into();
        for (open, removed) in [(None, 0), (Some(&[] as &[PathBuf]), 1)] {
            let needs = Needs {
                open,
                ..needs(&d.0, &[], &kept, &no_one)
            };
            if open.is_none() {
                clear_unused_for(&needs, 0, i64::MAX, &AtomicBool::new(false));
                assert!(dir.try_exists().unwrap(), "the automatic clean-up");
            }
            let r = clear(&needs, &["w-3-4".into()], &AtomicBool::new(false), &mut |_| {});
            assert_eq!((r.removed.len(), dir.try_exists().unwrap()), (removed, removed == 0));
            if open.is_none() {
                assert!(r.skipped[0].reason.contains("not known"), "{r:?}");
            }
        }
    }

    #[test]
    fn a_store_opened_after_the_list_was_shown_is_not_removed() {
        let d = TempDir::new("stores-race");
        let dir = make(&d.0, "w-3-4", 10);
        let shown = list(&needs(&d.0, &[], &Vec::new().into(), &no_one), &mut Budget::standard()).unwrap();
        assert_eq!(shown.folders[0].state, StoreState::Orphaned);
        // A window opens it before the user confirms.
        let open = [dir.clone()];
        let r = clear(
            &needs(&d.0, &open, &Vec::new().into(), &no_one),
            &["w-3-4".into()],
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert!(r.removed.is_empty() && dir.exists());
    }

    #[test]
    fn a_plain_file_or_a_link_is_not_a_store_and_a_link_target_stays() {
        let d = TempDir::new("stores-links");
        let target = d.0.join("elsewhere");
        write(&target.join("keep.txt"), 5);
        let root = d.0.join("stores");
        std::fs::create_dir_all(&root).unwrap();
        write(&root.join("file.txt"), 5);
        if walk::tests::link_dir(&target, &root.join("w-9-9")) {
            let r = clear(
                &needs(&root, &[], &Vec::new().into(), &no_one),
                &["w-9-9".into(), "file.txt".into()],
                &AtomicBool::new(false),
                &mut |_| {},
            );
            assert!(r.removed.is_empty());
            assert!(target.join("keep.txt").exists());
            assert!(list(&needs(&root, &[], &Vec::new().into(), &no_one), &mut Budget::standard())
                .unwrap()
                .folders
                .is_empty());
        }
    }

    #[test]
    fn a_locked_folder_stays_with_its_reason_and_the_others_still_go() {
        let d = TempDir::new("stores-locked");
        let locked = make(&d.0, "w-3-1", 10);
        let free = make(&d.0, "w-3-2", 10);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // A folder that cannot be modified: its entries cannot be deleted.
            std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o500)).unwrap();
            let r = clear(
                &needs(&d.0, &[], &Vec::new().into(), &no_one),
                &["w-3-1".into(), "w-3-2".into()],
                &AtomicBool::new(false),
                &mut |_| {},
            );
            // (Root may have deleted the folder already: then there is nothing to unlock.)
            let _ = std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o700));
            // Root may delete anyway (CI containers): the contract is that nothing panics and the free one goes.
            assert!(r.removed.contains(&"w-3-2".to_string()));
            if locked.exists() {
                assert_eq!(r.skipped.len(), 1);
                assert!(!r.skipped[0].reason.is_empty());
            }
            assert!(!free.exists());
        }
        #[cfg(not(unix))]
        let _ = (locked, free);
    }

    /// An opened `.debriefz` is unpacked one folder deeper, and that is the store its session and its window name.
    #[test]
    fn a_folder_that_holds_a_needed_store_stays() {
        let d = TempDir::new("stores-unpacked");
        let unpacked = make(&d.0, "w-3-1", 10).join("x.debrief");
        std::fs::create_dir(&unpacked).unwrap();
        let needed = vec![unpacked.clone()];
        for (n, state) in [
            (needs(&d.0, &needed, &Vec::new().into(), &no_one), StoreState::Open),
            (needs(&d.0, &[], &needed.clone().into(), &no_one), StoreState::Session),
        ] {
            let r = clear(&n, &["w-3-1".into()], &AtomicBool::new(false), &mut |_| {});
            assert!(r.removed.is_empty() && unpacked.try_exists().unwrap(), "{r:?}");
            assert_eq!(list(&n, &mut Budget::standard()).unwrap().folders[0].state, state);
        }
    }

    #[test]
    fn a_needed_store_stays_whichever_name_a_window_or_a_session_has_for_it() {
        let d = TempDir::new("stores-names");
        let root = d.0.join("stores");
        make(&root, "w-3-1", 10);
        let names = crate::test_support::both_names(&d, &root);
        for (root, name) in names.iter().flat_map(|a| names.iter().map(move |b| (a, b))) {
            let needed = vec![name.join("w-3-1")];
            for (n, state) in [
                (needs(root, &needed, &Vec::new().into(), &no_one), StoreState::Open),
                (needs(root, &[], &needed.clone().into(), &no_one), StoreState::Session),
            ] {
                let r = clear(&n, &["w-3-1".into()], &AtomicBool::new(false), &mut |_| {});
                assert!(r.removed.is_empty() && needed[0].try_exists().unwrap(), "{root:?} {name:?}: {r:?}");
                assert_eq!(list(&n, &mut Budget::standard()).unwrap().folders[0].state, state);
            }
        }
    }

    #[test]
    fn cancelling_stops_before_the_next_folder() {
        let d = TempDir::new("stores-cancel");
        make(&d.0, "w-3-1", 10);
        let r = clear(
            &needs(&d.0, &[], &Vec::new().into(), &no_one),
            &["w-3-1".into()],
            &AtomicBool::new(true),
            &mut |_| {},
        );
        assert!(r.cancelled && r.removed.is_empty());
        assert!(d.0.join("w-3-1").exists());
    }

    #[test]
    fn the_automatic_policy_removes_only_old_orphans() {
        let d = TempDir::new("stores-auto");
        make(&d.0, "w-3-1", 10);
        let kept = make(&d.0, "w-4-1", 10);
        let kept_l = vec![kept].into();
        let day = 86_400_000i64;
        let now = last_used(&d.0.join("w-3-1")).unwrap();
        // Two days later, a 7-day policy keeps everything; a 1-day policy removes the orphan, never the session's.
        let young = clear_unused_for(&needs(&d.0, &[], &kept_l, &no_one), 7, now + 2 * day, &AtomicBool::new(false));
        assert!(young.removed.is_empty() && young.skipped.is_empty());
        let old = clear_unused_for(&needs(&d.0, &[], &kept_l, &no_one), 1, now + 2 * day, &AtomicBool::new(false));
        assert_eq!(old.removed, ["w-3-1"]);
        assert!(d.0.join("w-4-1").exists());
        assert!(old.skipped.is_empty(), "folders still needed are not reported by the automatic run");
    }

    /// What is inside a shut folder may be newer than the folder.
    #[cfg(unix)]
    #[test]
    fn the_automatic_policy_keeps_a_store_whose_age_is_not_known() {
        let d = TempDir::new("stores-auto-shut");
        let shut = d.0.join("w-3-1");
        // Empty, so that it could be removed without being listed.
        std::fs::create_dir(&shut).unwrap();
        let _rights = paddock_testkit::shut_folder(&shut, 0o300);
        if std::fs::read_dir(&shut).is_ok() {
            paddock_testkit::not_measured!("this user (root) reads what nobody may read");
        }
        let r = clear_unused_for(&needs(&d.0, &[], &Vec::new().into(), &no_one), 1, i64::MAX, &AtomicBool::new(false));
        assert!(
            r.removed.is_empty() && r.skipped[0].reason.contains("last used is not known"),
            "{r:?}"
        );
    }

    #[test]
    fn a_folder_of_stores_that_cannot_be_read_is_an_error_not_an_empty_list() {
        let d = TempDir::new("stores-no-folder");
        let root = d.0.join("stores");
        write(&root, 1);
        assert!(list(&needs(&root, &[], &Vec::new().into(), &no_one), &mut Budget::standard()).is_err());
        let r = clear_unused_for(
            &needs(&root, &[], &Vec::new().into(), &no_one),
            1,
            i64::MAX,
            &AtomicBool::new(false),
        );
        assert!(r.skipped[0].reason.contains("could not be read"), "{r:?}");
    }

    #[cfg(unix)]
    #[test]
    fn a_store_with_a_part_that_cannot_be_read_stays_whole() {
        let d = TempDir::new("stores-part");
        let store = make(&d.0, "w-3-1", 10);
        let shut = store.join("shut");
        std::fs::create_dir(&shut).unwrap();
        let _rights = paddock_testkit::shut_folder(&shut, 0o300);
        if std::fs::read_dir(&shut).is_ok() {
            paddock_testkit::not_measured!("this user (root) reads what nobody may read");
        }
        let r = clear(
            &needs(&d.0, &[], &Vec::new().into(), &no_one),
            &["w-3-1".into()],
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert!(r.removed.is_empty() && store.join("data.duckdb").try_exists().unwrap(), "{r:?}");
    }

    /// A link that leads to itself: where it points cannot be found out, for an administrator neither.
    #[cfg(unix)]
    #[test]
    fn a_store_stays_while_it_is_not_known_where_a_needed_one_is() {
        let d = TempDir::new("stores-loop");
        let store = make(&d.0, "w-3-1", 10);
        let looped = d.0.join("loop");
        std::os::unix::fs::symlink(&looped, &looped).unwrap();
        let needed = vec![looped];
        for n in [
            needs(&d.0, &needed, &Vec::new().into(), &no_one),
            needs(&d.0, &[], &needed.clone().into(), &no_one),
        ] {
            let r = clear(&n, &["w-3-1".into()], &AtomicBool::new(false), &mut |_| {});
            assert!(r.removed.is_empty() && r.skipped[0].reason.contains("is not known"), "{r:?}");
        }
        assert!(store.try_exists().unwrap());
    }

    #[test]
    fn the_policy_is_bounded() {
        assert!(StoragePolicy { auto_clean_days: 30 }.checked().is_ok());
        assert!(StoragePolicy { auto_clean_days: 0 }.checked().is_ok());
        assert!(StoragePolicy { auto_clean_days: 366 }.checked().unwrap_err().contains("365"));
    }

    /// A store nested deeper than is looked at was not looked at in full: nothing of it goes.
    #[test]
    fn a_store_over_the_depth_limit_stays_whole() {
        let d = TempDir::new("stores-too-deep");
        write(&d.0.join("w-3-1").join("data.duckdb"), 10);
        let deep = crate::storage::walk::tests::write_too_deep(&d.0.join("w-3-1"));
        let kept = Vec::new().into();
        let r = clear(
            &needs(&d.0, &[], &kept, &no_one),
            &["w-3-1".into()],
            &AtomicBool::new(false),
            &mut |_| {},
        );
        assert!(r.removed.is_empty() && r.skipped[0].reason.contains("nested too deeply"), "{r:?}");
        assert!(d.0.join("w-3-1").join("data.duckdb").is_file() && deep.is_file());
    }
}
