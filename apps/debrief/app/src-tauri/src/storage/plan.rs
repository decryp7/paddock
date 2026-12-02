//! What each storage category holds, what clearing it may remove, and the clearing itself. Works on
//! folders resolved by the caller ([`Folders`]), so it is tested with temporary folders.

use super::model::{CategoryClearResult, CategoryId, StorageCategory};
use super::walk::{confined, remove, size_of, Budget};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

/// Top-level entries one category lists at most (a folder with more is cleared in several goes).
pub const MAX_ITEMS: usize = 10_000;

/// The folders and facts the categories are computed from. `None` folders could not be resolved.
pub struct Folders {
    /// Where `.debriefz` bundles are extracted (`share::bundles_root`).
    pub bundles: Option<PathBuf>,
    /// The webview's user data folder.
    pub webview: Option<PathBuf>,
    pub data: Option<PathBuf>,
    pub log: Option<PathBuf>,
    /// Today's log file (never removed).
    pub active_log: Option<PathBuf>,
    /// When this process started; sessions and bundles from this run are kept. `None`: keep them all.
    pub session_start: Option<SystemTime>,
    /// This process is the single (main) instance, which owns the data folder's sessions.
    pub main_instance: bool,
    /// The previous run crashed: its sessions are kept so they can be restored.
    pub previous_crash: bool,
    /// Reads the opened files and folders the saved sessions of every instance name, from the disk each time it is called
    /// (main instance only: `None` here is a separate instance); its answer `None` is "not known".
    pub kept_sources: Option<KeptSources>,
    /// What the bundles row says when `kept_sources` answers "not known" ([`unknown_text`]).
    pub keep_unknown: &'static str,
}

/// See [`Folders::kept_sources`].
pub type KeptSources = std::sync::Arc<dyn Fn() -> Option<Vec<PathBuf>> + Send + Sync>;

/// A [`KeptSources`] that always answers `sources` (tests).
#[cfg(test)]
pub fn known(sources: Vec<PathBuf>) -> KeptSources {
    std::sync::Arc::new(move || Some(sources.clone()))
}

/// One top-level thing in a category.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub path: PathBuf,
    /// Why it must stay; `None` when clearing may remove it.
    pub protect: Option<String>,
}

impl Item {
    fn path(path: PathBuf) -> Item {
        Item { path, protect: None }
    }

    fn protected(mut self, reason: Option<String>) -> Item {
        if self.protect.is_none() {
            self.protect = reason;
        }
        self
    }
}

/// A category with what it holds.
#[derive(Clone)]
pub struct Category {
    pub id: CategoryId,
    /// The folder shown to the user (and opened by "Show in folder").
    pub shown: Option<PathBuf>,
    /// Everything removed must be inside this folder.
    pub root: Option<PathBuf>,
    pub items: Vec<Item>,
    /// `Err` with the reason when the category cannot be cleared at all.
    pub clearable: Result<(), String>,
    /// What clearing keeps (shown under the row).
    pub note: Option<String>,
    /// Asked again right before each item is removed: a reason it must stay now, which the list made earlier could not know
    /// (a session saved, a bundle opened, while a long clear runs).
    pub recheck: Option<Recheck>,
}

/// The question [`Category::recheck`] asks about one path.
pub type Recheck = std::sync::Arc<dyn Fn(&Path) -> Option<String> + Send + Sync>;

impl std::fmt::Debug for Category {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Category")
            .field("id", &self.id)
            .field("items", &self.items)
            .field("clearable", &self.clearable)
            .finish()
    }
}

impl Category {
    fn new(id: CategoryId, shown: Option<PathBuf>, root: Option<PathBuf>) -> Category {
        let clearable = match &root {
            Some(_) => Ok(()),
            None => Err("Debrief cannot find this folder on this computer".to_string()),
        };
        Category {
            id,
            shown,
            root,
            items: Vec::new(),
            clearable,
            note: None,
            recheck: None,
        }
    }
}

/// The entries of `dir` (at most [`MAX_ITEMS`]), sorted; nothing when it is missing.
fn entries(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|it| it.flatten().take(MAX_ITEMS).map(|e| e.path()).collect())
        .unwrap_or_default();
    out.sort();
    out
}

fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

fn is_dir(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

/// The newest modification time of a file, or of the files directly in a folder (the folder's own when
/// it holds none).
fn newest(p: &Path) -> Option<SystemTime> {
    let modified = |p: &Path| std::fs::symlink_metadata(p).and_then(|m| m.modified()).ok();
    if !is_dir(p) {
        return modified(p);
    }
    let files = entries(p)
        .into_iter()
        .filter(|e| std::fs::symlink_metadata(e).is_ok_and(|m| m.is_file()));
    files.filter_map(|e| modified(&e)).max().or_else(|| modified(p))
}

/// Kept when written in this run, or when that cannot be told (unknown start or modification time).
fn from_this_run(p: &Path, start: Option<SystemTime>, what: &str) -> Option<String> {
    match (start, newest(p)) {
        (Some(start), Some(t)) if t < start => None,
        _ => Some(format!("{what} in this session")),
    }
}

/// The webview's cache folders under its user data folder, per engine. What is not listed (cookies,
/// local storage with the UI's preferences, IndexedDB) is never touched.
fn webview_cache_dirs(webview: &Path) -> Vec<PathBuf> {
    let rel: &[&str] = if cfg!(windows) {
        &[
            "EBWebView/Default/Cache",
            "EBWebView/Default/Code Cache",
            "EBWebView/Default/GPUCache",
            "EBWebView/Default/DawnGraphiteCache",
            "EBWebView/Default/DawnWebGPUCache",
            "EBWebView/GrShaderCache",
            "EBWebView/GraphiteDawnCache",
            "EBWebView/ShaderCache",
        ]
    } else if cfg!(target_os = "linux") {
        &["WebKitCache", "CacheStorage"]
    } else {
        &[]
    };
    rel.iter().map(|r| webview.join(r)).collect()
}

/// Every category, in display order. The stores entry is listed only when its folder exists.
pub fn categories(f: &Folders) -> Vec<Category> {
    let mut out = vec![bundle_extracts(f), webview_cache(f), logs(f), error_snapshots(f), sessions(f)];
    if let Some(stores) = stores(f) {
        out.push(stores);
    }
    out
}

/// Main instance, a session of its own cannot be read: the keep set is not known, so everything is kept; this is the way out.
pub const MAIN_OWN_UNREADABLE: &str =
    "A saved session cannot be read, so Debrief keeps every store and bundle. Clear Sessions here (saved sessions are lost), then try again";

/// Main instance, another instance's folder or session cannot be read: the same, with that way out.
pub const MAIN_OTHER_UNREADABLE: &str =
    "A session of another Debrief window cannot be read, so Debrief keeps every store and bundle. Quit the other Debrief windows first, then try again";

/// What to tell when the keep set is not known, for the asking instance: a separate one cannot read the main one's sessions
/// ([`SEPARATE_REFUSAL`]); the main one says whose session it could not read and the way out of that.
pub fn unknown_text(keep: Option<&crate::lifecycle::KeepSource>) -> &'static str {
    match keep {
        Some(k) if k.is_main() => match k.unknown_why() {
            Some(crate::lifecycle::UnknownKeep::OtherInstance) => MAIN_OTHER_UNREADABLE,
            _ => MAIN_OWN_UNREADABLE,
        },
        _ => SEPARATE_REFUSAL,
    }
}

/// The one sentence for every place that cannot clear here: a separate instance (or a main one that cannot read the others'
/// sessions) does not know what other instances still need. It is also the way out: the main Debrief clears.
pub const SEPARATE_REFUSAL: &str = "Only the main Debrief can clear these. Close this window, start Debrief normally (not in safe mode, not with --new-instance, and with DEBRIEF_SAFE_MODE unset) and clear them there";

/// An extraction touched within this long is kept: its owner may have opened it without saving a session yet (the first
/// autosave comes after ten seconds, later while a crash offer holds it).
const BUNDLE_RECENT: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

/// Why the extraction `p` must stay given the sources saved sessions name (`None` there is "not known"), or `None`.
fn bundle_guard(kept: Option<&[PathBuf]>, p: &Path, now: SystemTime) -> Option<String> {
    let Some(kept) = kept else {
        return Some("a saved session cannot be read".into());
    };
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let me = canon(p);
    if kept.iter().any(|s| canon(s).starts_with(&me)) {
        return Some("a saved session reopens it".into());
    }
    let touched = std::fs::symlink_metadata(p).and_then(|m| m.modified()).ok();
    // A touch that cannot be read, or lies in the future, keeps it too.
    match touched.map(|t| now.duration_since(t)) {
        Some(Ok(age)) if age >= BUNDLE_RECENT => None,
        _ => Some("opened within the last day".into()),
    }
}

fn bundle_extracts(f: &Folders) -> Category {
    let mut c = Category::new(CategoryId::BundleExtracts, f.bundles.clone(), f.bundles.clone());
    if let Some(root) = &f.bundles {
        // Only the main instance knows every instance's sessions: a separate one cannot tell which extraction another
        // instance's window reopens, and "this run" is only its own.
        let kept_now = f.kept_sources.clone();
        let snapshot = kept_now.as_ref().and_then(|k| k());
        if !f.main_instance {
            c.clearable = Err(SEPARATE_REFUSAL.into());
        } else if snapshot.is_none() {
            c.clearable = Err(f.keep_unknown.into());
        }
        let now = SystemTime::now();
        c.items = entries(root)
            .into_iter()
            .map(|p| {
                let named = bundle_guard(snapshot.as_deref(), &p, now);
                let keep = from_this_run(&p, f.session_start, "opened");
                Item::path(p).protected(keep).protected(named)
            })
            .collect();
        // Read again at each removal, with the clock of that moment: a clear of many GB takes a while.
        c.recheck = Some(std::sync::Arc::new(move |p: &Path| {
            let kept = kept_now.as_ref().and_then(|k| k());
            bundle_guard(kept.as_deref(), p, SystemTime::now())
        }));
        c.note = Some("Bundles opened in this session, within the last day, or named by a saved session, are kept.".into());
    }
    c
}

fn webview_cache(f: &Folders) -> Category {
    let mut c = Category::new(CategoryId::WebviewCache, f.webview.clone(), f.webview.clone());
    if let Some(root) = &f.webview {
        c.items = webview_cache_dirs(root)
            .into_iter()
            .filter(|p| p.exists())
            .map(Item::path)
            .collect();
        if cfg!(target_os = "macos") {
            c.clearable = Err("macOS manages the web view's cache".into());
        } else {
            c.note = Some("Files the running web view holds open are removed after Debrief restarts.".into());
        }
    }
    c
}

fn logs(f: &Folders) -> Category {
    let mut c = Category::new(CategoryId::Logs, f.log.clone(), f.log.clone());
    if let Some(dir) = &f.log {
        let prefix = format!("{}.", crate::diagnostics::LOG_NAME);
        c.items = entries(dir)
            .into_iter()
            .filter(|p| {
                let n = name_of(p);
                !is_dir(p) && n.starts_with(&prefix) && n.ends_with(".log")
            })
            .map(|p| {
                let current =
                    f.active_log.as_ref().is_some_and(|a| a == &p) || name_of(&p) == format!("{}.log", crate::diagnostics::LOG_NAME);
                Item::path(p).protected(current.then(|| "Debrief is writing to it".to_string()))
            })
            .collect();
        c.note = Some("Today's log is kept.".into());
    }
    c
}

fn error_snapshots(f: &Folders) -> Category {
    let dir = f.log.as_ref().map(|d| d.join("snapshots"));
    let mut c = Category::new(CategoryId::ErrorSnapshots, dir.clone(), dir.clone());
    if let Some(dir) = &dir {
        // Images and their sidecars; the "notice shown" marker is a preference, not a snapshot.
        c.items = entries(dir)
            .into_iter()
            .filter(|p| !is_dir(p) && name_of(p) != "notice-shown")
            .map(Item::path)
            .collect();
    }
    c
}

fn sessions(f: &Folders) -> Category {
    let shown = f.data.as_ref().map(|d| d.join("sessions"));
    let mut c = Category::new(CategoryId::Sessions, shown, f.data.clone());
    let Some(data) = &f.data else { return c };
    if !f.main_instance {
        c.clearable = Err(SEPARATE_REFUSAL.into());
    }
    let mut items: Vec<Item> = Vec::new();
    for folder in ["sessions", "recovered"] {
        let crash = (folder == "recovered" && f.previous_crash).then(|| "kept to restore the session after the crash".to_string());
        for p in entries(&data.join(folder)).into_iter().filter(|p| is_dir(p)) {
            let keep = from_this_run(&p, f.session_start, "saved");
            items.push(Item::path(p).protected(crash.clone()).protected(keep));
        }
    }
    c.items = items;
    c.note = Some("Sessions of this run are kept.".into());
    c
}

fn stores(f: &Folders) -> Option<Category> {
    let dir = f.data.as_ref().map(|d| d.join("stores")).filter(|d| d.is_dir())?;
    let mut c = Category::new(CategoryId::Stores, Some(dir.clone()), Some(dir.clone()));
    c.items = entries(&dir).into_iter().map(Item::path).collect();
    c.clearable = Err("persistent stores are removed with their project; clearing them here is not available yet".into());
    Some(c)
}

/// A category's row: sizes from a bounded traversal shared through `budget`.
pub fn usage(c: &Category, budget: &mut Budget) -> StorageCategory {
    let mut bytes = 0;
    let mut files = 0;
    let mut clearable_bytes = 0;
    let mut capped = c.items.len() >= MAX_ITEMS;
    for item in &c.items {
        let s = size_of(&item.path, budget);
        bytes += s.bytes;
        files += s.files;
        capped |= s.capped;
        if item.protect.is_none() {
            clearable_bytes += s.bytes;
        }
    }
    let clearable = c.clearable.is_ok();
    StorageCategory {
        id: c.id,
        label: c.id.label().to_string(),
        kind: c.id.kind(),
        path: c.shown.as_ref().map(|p| p.to_string_lossy().into_owned()),
        exists: c.shown.as_ref().is_some_and(|p| p.is_dir()),
        bytes,
        files,
        clearable_bytes: if clearable { clearable_bytes } else { 0 },
        capped,
        clearable,
        note: match &c.clearable {
            Err(e) => Some(e.clone()),
            Ok(()) => c.note.clone(),
        },
    }
}

/// Clears one category: every unprotected item, confined to the canonical root. `step` is called after
/// each item (progress). Things that stay are reported in the result.
pub fn clear(c: &Category, cancel: &AtomicBool, step: &mut dyn FnMut()) -> CategoryClearResult {
    if let Err(e) = &c.clearable {
        return CategoryClearResult::failed(c.id, e.clone());
    }
    let mut out = CategoryClearResult::new(c.id);
    let Some(root) = &c.root else {
        return CategoryClearResult::failed(c.id, "Debrief cannot find this folder on this computer");
    };
    let root = match std::fs::canonicalize(root) {
        Ok(r) => r,
        // Nothing there yet: nothing to clear.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return out,
        Err(e) => return CategoryClearResult::failed(c.id, format!("cannot open {} ({e})", root.display())),
    };
    for item in &c.items {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        if let Some(reason) = item.protect.clone().or_else(|| c.recheck.as_ref().and_then(|r| r(&item.path))) {
            out.skip(&item.path, reason);
        } else {
            match confined(&root, &item.path) {
                Err(e) => out.skip(&item.path, e),
                Ok(path) => {
                    remove(&path, cancel, &mut out);
                }
            }
        }
        step();
    }
    out
}

/// The categories to clear for `ids`: unknown ids are refused, duplicates dropped.
pub fn parse_ids(ids: &[String]) -> Result<Vec<CategoryId>, String> {
    if ids.is_empty() {
        return Err("choose what to clear".into());
    }
    if ids.len() > CategoryId::ALL.len() * 2 {
        return Err("too many storage categories".into());
    }
    let mut out = Vec::new();
    for raw in ids {
        let id = CategoryId::parse(raw).ok_or_else(|| {
            let shown: String = raw.chars().filter(|c| !c.is_control()).take(40).collect();
            format!("unknown storage category '{shown}'")
        })?;
        if !out.contains(&id) {
            out.push(id);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
