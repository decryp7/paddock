//! What each storage category holds, what clearing it may remove, and the clearing itself. Works on
//! folders resolved by the caller ([`Folders`]), so it is tested with temporary folders.

use super::model::{CategoryClearResult, CategoryId, StorageCategory};
use super::walk::{confined, reason, remove, size_of, whole, Budget, Stays};
use crate::lifecycle::{NeededSources, SessionUnread, WaitingSessions};
use crate::paths::resolved;
use paddock_env::{there, There};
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
    /// This process is the single (main) instance, which owns the data folder's sessions. `None`, not known: they are not cleared.
    pub main_instance: Option<bool>,
    /// The sessions that still wait to be restored: only their own category clears them. When that is not known, none is
    /// cleared.
    pub waiting_sessions: Result<WaitingSessions, SessionUnread>,
    /// What the saved sessions open again. While one cannot be read, no bundle can be cleared.
    pub bundle_sources: Result<NeededSources, SessionUnread>,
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
#[derive(Debug, Clone, PartialEq, Eq)]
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
    /// `items` does not name everything: a part could not be read, or there is more than [`MAX_ITEMS`]. The sizes are lower bounds then.
    pub partial: bool,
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
            partial: false,
        }
    }

    /// The entries of the category's folder `dir`. When it can't be read, nothing of the category can be cleared.
    fn listed(&mut self, dir: &Path) -> Vec<PathBuf> {
        match entries(dir) {
            Ok(found) => {
                self.partial |= found.more;
                found.paths
            }
            Err(why) => {
                self.partial = true;
                self.clearable = Err(format!(
                    "Debrief cannot read {} ({}), so what is in it is not known",
                    dir.display(),
                    reason(&why)
                ));
                Vec::new()
            }
        }
    }
}

/// The entries of a folder.
#[derive(Debug, Default)]
struct Entries {
    /// Sorted, at most [`MAX_ITEMS`].
    paths: Vec<PathBuf>,
    /// There are more than that.
    more: bool,
}

/// The entries of `dir`; nothing when it is missing. A folder that can't be read to its end is an error, never an empty one.
fn entries(dir: &Path) -> std::io::Result<Entries> {
    let listed = match there(std::fs::read_dir(dir)) {
        There::Yes(listed) => listed,
        There::No => return Ok(Entries::default()),
        There::NotKnown(why) => return Err(why),
    };
    let mut paths: Vec<PathBuf> = listed
        .take(MAX_ITEMS + 1)
        .map(|entry| entry.map(|e| e.path()))
        .collect::<std::io::Result<_>>()?;
    let more = paths.len() > MAX_ITEMS;
    paths.truncate(MAX_ITEMS);
    paths.sort();
    Ok(Entries { paths, more })
}

fn name_of(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Whether `p` itself is a folder (a link is none); `None` when it went meanwhile.
fn is_dir(p: &Path) -> std::io::Result<Option<bool>> {
    match there(p.symlink_metadata()) {
        There::Yes(found) => Ok(Some(found.is_dir())),
        There::No => Ok(None),
        There::NotKnown(why) => Err(why),
    }
}

/// Why something that can't be looked at stays.
fn not_looked_at(why: &std::io::Error) -> String {
    format!("Debrief could not look at it ({}), so it stays", reason(why))
}

/// The newest modification time of a file, or of the files directly in a folder (the folder's own when it holds none). A folder with more
/// than [`MAX_ITEMS`] entries is an error: the newest one may be among those that were not looked at.
fn newest(p: &Path) -> std::io::Result<SystemTime> {
    let own = p.symlink_metadata()?;
    if !own.is_dir() {
        return own.modified();
    }
    let found = entries(p)?;
    if found.more {
        return Err(std::io::Error::other(format!("it holds more than {MAX_ITEMS} files")));
    }
    let mut newest = None;
    for file in found.paths {
        match there(file.symlink_metadata()) {
            There::Yes(m) if m.is_file() => newest = newest.max(Some(m.modified()?)),
            There::Yes(_) | There::No => {}
            There::NotKnown(why) => return Err(why),
        }
    }
    newest.map_or_else(|| own.modified(), Ok)
}

/// Kept when written in this run, or when that cannot be told (unknown start or modification time).
fn from_this_run(p: &Path, start: Option<SystemTime>, what: &str) -> Option<String> {
    match (start, newest(p)) {
        (_, Err(why)) => Some(not_looked_at(&why)),
        (Some(start), Ok(t)) if t < start => None,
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
    out.extend(waiting_sessions(f));
    out
}

fn bundle_extracts(f: &Folders) -> Category {
    let mut c = Category::new(CategoryId::BundleExtracts, f.bundles.clone(), f.bundles.clone());
    if let Some(root) = &f.bundles {
        let found = c.listed(root);
        let named = match named_bundles(root, &f.bundle_sources) {
            Ok(named) => named,
            Err(why) => {
                c.clearable = c.clearable.and(Err(why));
                Vec::new()
            }
        };
        c.items = found
            .into_iter()
            .map(|p| {
                let by_session = match resolved(&p) {
                    Ok(real) => named.contains(&real).then(|| "a saved session opens it again".to_string()),
                    Err(why) => Some(not_looked_at(&why)),
                };
                let keep = marked_in_this_run(&p, f.session_start).or_else(|| from_this_run(&p, f.session_start, "opened"));
                Item::path(p).protected(by_session).protected(keep)
            })
            .collect();
        c.note = Some("Bundles opened in this session or needed by a saved one are kept.".into());
    }
    c
}

/// The bundle folders that saved sessions name; an error with the reason when that is not known.
fn named_bundles(root: &Path, sources: &Result<NeededSources, SessionUnread>) -> Result<Vec<PathBuf>, String> {
    let sources = sources.as_ref().map_err(ToString::to_string)?;
    sources
        .iter()
        .filter_map(|source| crate::share::bundle_folder_of(root, source))
        .map(|folder| {
            resolved(&folder).map_err(|why| format!("Debrief could not look at a bundle that a saved session needs ({})", reason(&why)))
        })
        .collect()
}

/// A bundle folder's own time is the mark of its last use (`share::touch_bundle_folder`), while the files in it keep their old times.
fn marked_in_this_run(bundle: &Path, start: Option<SystemTime>) -> Option<String> {
    match (start, bundle.symlink_metadata().and_then(|m| m.modified())) {
        (_, Err(why)) => Some(not_looked_at(&why)),
        (Some(start), Ok(used)) if used < start => None,
        _ => Some("opened in this session".to_string()),
    }
}

fn webview_cache(f: &Folders) -> Category {
    let mut c = Category::new(CategoryId::WebviewCache, f.webview.clone(), f.webview.clone());
    if let Some(root) = &f.webview {
        c.items = webview_cache_dirs(root)
            .into_iter()
            .filter_map(|p| match there(p.metadata()) {
                There::Yes(_) => Some(Item::path(p)),
                There::No => None,
                There::NotKnown(why) => Some(Item::path(p).protected(Some(not_looked_at(&why)))),
            })
            .collect();
        if cfg!(target_os = "macos") {
            c.clearable = Err("macOS manages the web view's cache".into());
        } else {
            c.note = Some("Files the running web view holds open are removed after Debrief restarts.".into());
        }
    }
    c
}

/// `path` as an item, unless it is a folder or went meanwhile. One that can't be looked at stays, with the reason.
fn files_only(path: PathBuf) -> Option<Item> {
    match is_dir(&path) {
        Ok(Some(false)) => Some(Item::path(path)),
        Ok(Some(true) | None) => None,
        Err(why) => Some(Item::path(path).protected(Some(not_looked_at(&why)))),
    }
}

fn logs(f: &Folders) -> Category {
    let mut c = Category::new(CategoryId::Logs, f.log.clone(), f.log.clone());
    if let Some(dir) = &f.log {
        let prefix = format!("{}.", crate::diagnostics::LOG_NAME);
        c.items = c
            .listed(dir)
            .into_iter()
            .filter(|p| {
                let n = name_of(p);
                n.starts_with(&prefix) && n.ends_with(".log")
            })
            .filter_map(|p| files_only(p).map(|item| (item.path.clone(), item)))
            .map(|(p, item)| {
                let current =
                    f.active_log.as_ref().is_some_and(|a| a == &p) || name_of(&p) == format!("{}.log", crate::diagnostics::LOG_NAME);
                item.protected(current.then(|| "Debrief is writing to it".to_string()))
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
        c.items = c
            .listed(dir)
            .into_iter()
            .filter(|p| name_of(p) != "notice-shown")
            .filter_map(files_only)
            .collect();
    }
    c
}

fn sessions(f: &Folders) -> Category {
    let shown = f.data.as_ref().map(|d| d.join("sessions"));
    let mut c = Category::new(CategoryId::Sessions, shown, f.data.clone());
    let Some(data) = &f.data else { return c };
    if f.main_instance != Some(true) {
        c.clearable = Err("another Debrief instance owns these sessions; clear them from that window".into());
    }
    let waiting: &[PathBuf] = match &f.waiting_sessions {
        Ok(waiting) => waiting,
        Err(unread) => {
            c.clearable = c.clearable.and(Err(unread.to_string()));
            &[]
        }
    };
    let mut items: Vec<Item> = Vec::new();
    for folder in ["sessions", "recovered"] {
        let dir = data.join(folder);
        let found = match entries(&dir) {
            Ok(found) => found,
            Err(why) => {
                // The other folder can still be cleared.
                items.push(Item::path(dir).protected(Some(not_looked_at(&why))));
                continue;
            }
        };
        c.partial |= found.more;
        for p in found.paths {
            let keep = match is_dir(&p) {
                Ok(Some(true)) => from_this_run(&p, f.session_start, "saved"),
                Ok(Some(false) | None) => continue,
                Err(why) => Some(not_looked_at(&why)),
            };
            if !waiting.contains(&p) {
                items.push(Item::path(p).protected(keep));
            }
        }
    }
    c.items = items;
    c.note = Some("Sessions of this run are kept.".into());
    c
}

/// What was not restored yet: on a line of its own, and only there.
fn waiting_sessions(f: &Folders) -> Option<Category> {
    // While they are not known, the line of the other sessions says why.
    let waiting = f.waiting_sessions.as_ref().ok().filter(|waiting| !waiting.is_empty())?;
    let data = f.data.as_ref()?;
    let mut c = Category::new(CategoryId::WaitingSessions, Some(data.join("recovered")), Some(data.clone()));
    c.items = waiting.iter().cloned().map(Item::path).collect();
    c.note = Some(match c.items.len() {
        1 => "1 session that you have not restored yet. Clearing removes it for good.".into(),
        n => format!("{n} sessions that you have not restored yet. Clearing removes them for good."),
    });
    Some(c)
}

fn stores(f: &Folders) -> Option<Category> {
    let dir = f.data.as_ref().map(|d| d.join("stores"))?;
    match there(dir.metadata()) {
        There::Yes(found) if found.is_dir() => {}
        There::Yes(_) | There::No => return None,
        // The listing below fails the same way, and the row says so.
        There::NotKnown(_) => {}
    }
    let mut c = Category::new(CategoryId::Stores, Some(dir.clone()), Some(dir.clone()));
    c.items = c.listed(&dir).into_iter().map(Item::path).collect();
    if c.clearable.is_err() {
        return Some(c);
    }
    c.clearable = Err("persistent stores are removed with their project; clearing them here is not available yet".into());
    Some(c)
}

/// A category's row: sizes from a bounded traversal shared through `budget`.
pub fn usage(c: &Category, budget: &mut Budget) -> StorageCategory {
    let mut bytes = 0;
    let mut files = 0;
    let mut clearable_bytes = 0;
    let mut capped = c.partial;
    let mut unread = 0;
    for item in &c.items {
        let s = size_of(&item.path, budget);
        bytes += s.bytes;
        files += s.files;
        capped |= s.capped;
        unread += s.unread;
        // [`clear`] leaves what was not read whole.
        if item.protect.is_none() && s.unread == 0 {
            clearable_bytes += s.bytes;
        }
    }
    let clearable = c.clearable.is_ok();
    StorageCategory {
        id: c.id,
        label: c.id.label().to_string(),
        kind: c.id.kind(),
        path: c.shown.as_ref().map(|p| p.to_string_lossy().into_owned()),
        exists: c.shown.as_ref().is_some_and(|p| match there(p.metadata()) {
            There::Yes(found) => found.is_dir(),
            There::No => false,
            // Something is there, and the file manager may say more about it.
            There::NotKnown(_) => true,
        }),
        bytes,
        files,
        clearable_bytes: if clearable { clearable_bytes } else { 0 },
        // What could not be read has no size here.
        capped: capped || unread > 0,
        clearable,
        note: match (&c.clearable, unread) {
            (Err(e), _) => Some(e.clone()),
            (Ok(()), 0) => c.note.clone(),
            (Ok(()), n) => {
                let what = if n == 1 { "1 file or folder" } else { "Some files or folders" };
                let note = c.note.as_deref().unwrap_or_default();
                Some(format!("{note} {what} could not be read and will stay.").trim_start().to_string())
            }
        },
    }
}

/// How far a clean-up is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// So many files and folders of the next item were looked at.
    Looked(u64),
    /// An item is done: removed, or it stays.
    Item,
}

/// Asked for each item of a category right before it goes: runs the removal, or says why the item stays.
pub type Guard<'a> = dyn Fn(CategoryId, &Path, &mut dyn FnMut()) -> Result<(), String> + 'a;

/// Clears one category: every unprotected item that `guard` lets go, confined to the canonical root. Things that stay are reported in
/// the result.
pub fn clear(c: &Category, cancel: &AtomicBool, step: &mut dyn FnMut(Step), guard: &Guard) -> CategoryClearResult {
    if let Err(e) = &c.clearable {
        return CategoryClearResult::failed(c.id, e.clone());
    }
    let mut out = CategoryClearResult::new(c.id);
    let Some(root) = &c.root else {
        return CategoryClearResult::failed(c.id, "Debrief cannot find this folder on this computer");
    };
    paddock_env::test_guard::before_sweep(root);
    let root = match std::fs::canonicalize(root) {
        Ok(r) => r,
        // Nothing there yet: nothing to clear.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return out,
        Err(e) => return CategoryClearResult::failed(c.id, format!("cannot open {} ({e})", root.display())),
    };
    for item in &c.items {
        if cancel.load(Ordering::Relaxed) {
            out.cut_short = true;
            break;
        }
        if let Some(reason) = &item.protect {
            out.skip(&item.path, reason.clone());
        } else {
            match confined(&root, &item.path) {
                Err(e) => out.skip(&item.path, e),
                Ok(path) => match whole(&path, cancel, &mut |n| step(Step::Looked(n))) {
                    Ok(all) => {
                        if let Err(why) = guard(c.id, &path, &mut || {
                            remove(&all, cancel, &mut out);
                        }) {
                            out.skip(&item.path, why);
                        }
                    }
                    Err(Stays::Cancelled) => {
                        out.cut_short = true;
                        break;
                    }
                    Err(stays) => out.skip(&item.path, stays.reason()),
                },
            }
        }
        step(Step::Item);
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
    if out.len() > 1 && out.contains(&CategoryId::WaitingSessions) {
        return Err("sessions that wait to be restored are cleared only by themselves: choose nothing else with them".into());
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
