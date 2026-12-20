//! The test temp folder of a worktree that no longer exists (decision of 2026-12-20, in chat): `<dev-targets>/tt/<hash>` goes when our
//! tool recorded it as a test temp folder of a worktree that is gone, and nothing else. Until then the clean-up kept it, because
//! [`crate::safe_remove`]'s git proof takes the test repositories inside (the `full-checkout-*` clones) for real work: 105 of them were
//! left under `tt` after 9 of 9 landings. `safe_remove`'s proof is unchanged for every other caller; this module is the one place that
//! judges these folders, and `worktree drop`, the landing's clean-up and `disk clean --only orphan-test-temp` all call it (ER-22).
//!
//! A folder is removed only when ALL of these hold ([`judge`]); anything else is kept, with the reason:
//!
//! 1. it is a real folder (not a link) directly under the `tt` folder of the dev-targets folder, which is itself not a link;
//! 2. its name is 8 lowercase hex digits and its owner record is readable, written by the tool for a test temp folder
//!    ([`TEST_TMP_OWNER`]) and names a worktree, and that worktree's name hash is the folder's name;
//! 3. that worktree is gone: [`crate::presence::here`] says `Gone` (only "no such file"; any other error keeps the folder), the
//!    nearest folder above it that exists is on the dev-targets disk (a disk that is not mounted is not "gone"), the repositories' `git
//!    worktree list` does not name it, and no repository that could have owned it is missing (a worktree under the folder of a
//!    repository that is not there is kept);
//! 4. no worktree git lists is at or below it, and no repository inside it is real work or unsaved: each has only commits whose author
//!    is a test identity ([`TEST_AUTHORS`], a fixture mark does not skip this) and no changed, staged or untracked file (an empty
//!    repository with files counts); any other is named and kept;
//! 5. nothing in it was used in the last [`RECENT_SECS`] (the record's last use and every entry's modification time);
//! 6. no process has its current folder or an open file inside it (a list that cannot be read keeps everything);
//! 7. when a repository's folder is not there (an old disk, an empty mount point), the worktree is under a folder that holds the listed
//!    worktrees of a repository that was read, or under the `tt` folder itself.
//!
//! Every path is turned into a [`CheckedPath`] first (exact form, strictly below `tt`, no link on the way, checked again at the delete),
//! and [`judge`], [`remove`] and the list of `disk clean --only orphan-test-temp` take only that type.
//!
//! Removal re-reads the facts (worktree list, processes) at most [`FACTS_MAX_AGE`] before each delete, judges again, then empties the
//! folder entry by entry through [`crate::safe_remove::remove_under`] and takes the owner record away LAST, so a delete that stops
//! halfway leaves a folder that is still recorded and is judged again next time. It follows no link.
//!
//! The rule is a command of its own, `./dev disk clean --only orphan-test-temp`: a dry run lists (path, size, worktree, why, and what is
//! kept with its reason); `--apply --list <file>` removes only the paths on a list the user has seen, each judged again. A plain
//! `disk clean` does not use it, and the self-scheduled clean never starts it. [`ACTIVE`] is off, so `worktree drop` and the landing's
//! clean-up only report these folders until that one constant is turned on in a reviewed change.
//!
//! Limits (said in the command's text too): a repository counts as a test's by who made its commits, so a real commit made under a test
//! identity would pass; a process that starts using a folder after the last read is not seen (the facts are read again after the walk,
//! right before the first delete), and not seen at all are processes of other users, a folder named only in a process's environment and
//! memory-mapped files on Linux; the rule reads only repositories and worktrees the owner records and the current checkout name; and a
//! worktree moved with `git worktree move` counts as gone, so the old path's test temp folder is judged removable (only test temp is lost).

use super::{TEST_TMP_CONTAINER, TEST_TMP_OWNER, test_tmp_folder, worktree_key};
use crate::disk::measure::folder_size;
use crate::disk::record::{self, Kind};
use crate::presence::{Here, here};
use crate::safe_remove::{CheckError, CheckedPath};
use crate::worktree::git::{Repo, git_at, key, worktrees};
use crate::worktree::procs;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

/// Whether the callers that apply on their own (`worktree drop`, the landing's clean-up) remove these folders. Off until the user has seen
/// the list of a dry run; then this one constant is the change that turns the rule on there. The `--only orphan-test-temp --apply --list`
/// command does not read it: it acts only on a list the user hands it.
pub const ACTIVE: bool = false;

/// The authors of the commits of the test kits' repositories (`git commit` under `-c user.name=...` in the tests and the fixtures).
pub const TEST_AUTHORS: &[&str] = &["t", "test", "Paddock Test", "ready-check"];

/// Nothing used in this many seconds goes: 48 hours (189 of the first 918 folders had been used in the last 48 hours).
pub const RECENT_SECS: u64 = 48 * 3600;

/// How old the worktree list and the process list may be when a folder is deleted.
pub const FACTS_MAX_AGE: Duration = Duration::from_secs(20);

/// How long the size of one folder is measured for the list.
const MEASURE_LIMIT: Duration = Duration::from_secs(120);

/// The worktrees git lists and what the processes hold, read at `now`.
#[derive(Debug, Clone)]
pub struct Facts {
    /// The worktrees of the repositories that are there, or why they cannot be read.
    pub listed: Result<Listed, String>,
    /// The current folders of the processes, or why they cannot be read.
    pub folders: Result<Vec<PathBuf>, String>,
    /// Every path a process has open, or why that cannot be read.
    pub open: Result<Vec<PathBuf>, String>,
    /// Seconds since the epoch.
    pub now: u64,
}

/// What `git worktree list` said, for every repository that is there.
#[derive(Debug, Clone, Default)]
pub struct Listed {
    /// The keys of the listed worktrees ([`key`]).
    pub keys: HashSet<String>,
    /// The folders that were not there (a repository's folder is gone): a worktree below one could belong to that repository.
    pub missing: Vec<PathBuf>,
    /// The folders that hold the listed worktrees (their parents): a repository that was read has worktrees there.
    pub roots: Vec<PathBuf>,
}

impl Facts {
    /// The live facts, for the repositories at `commons` (their git common dirs).
    pub fn live(commons: &[PathBuf]) -> Facts {
        Facts {
            listed: listed_of(commons),
            folders: procs::process_folders(),
            open: procs::open_paths(),
            now: crate::worktree::note::now_secs(),
        }
    }
}

/// Facts that are read again when they are older than [`FACTS_MAX_AGE`]: held across a run of deletes, never trusted for long.
pub struct Fresh {
    make: Box<dyn Fn() -> Facts>,
    max_age: Duration,
    held: Option<(Instant, Facts)>,
}

impl Fresh {
    /// Facts read from the machine for `commons`.
    pub fn live(commons: Vec<PathBuf>) -> Fresh {
        Fresh {
            make: Box::new(move || Facts::live(&commons)),
            max_age: FACTS_MAX_AGE,
            held: None,
        }
    }

    /// Facts read by `make` and read again whenever they are older than `max_age` (tests count the reads).
    pub fn with(max_age: Duration, make: impl Fn() -> Facts + 'static) -> Fresh {
        Fresh {
            make: Box::new(make),
            max_age,
            held: None,
        }
    }

    /// Facts that never change (tests, and a plan that only reads).
    pub fn fixed(facts: Facts) -> Fresh {
        Fresh {
            make: Box::new(move || facts.clone()),
            max_age: Duration::MAX,
            held: None,
        }
    }

    /// The facts, read again when none are held or the held ones are too old.
    pub fn get(&mut self) -> &Facts {
        let fresh = self.held.take().filter(|(at, _)| at.elapsed() <= self.max_age);
        let (_, facts) = self.held.insert(fresh.unwrap_or_else(|| (Instant::now(), (self.make)())));
        facts
    }
}

/// The worktrees of every repository in `commons`. A repository whose folder is not there lists nothing and is recorded in
/// [`Listed::missing`]; one that is there and cannot be read, or an error other than "no such file", makes the list unreadable.
pub fn listed_of(commons: &[PathBuf]) -> Result<Listed, String> {
    let mut out = Listed::default();
    let mut read = 0;
    for c in commons {
        match here(c) {
            Here::Gone => {
                out.missing.push(missing_top(c));
                continue;
            }
            Here::Unknown(why) => return Err(format!("the repository {} cannot be looked at ({why})", c.display())),
            Here::There => {}
        }
        // per-item: one `git worktree list` per repository (one or two repositories, never one per folder)
        let repo = Repo::discover(c).map_err(|e| format!("the repository {} cannot be read ({e})", c.display()))?;
        let list = worktrees(&repo).map_err(|e| format!("the worktrees of {} cannot be listed ({e:?})", c.display()))?;
        for w in list {
            if let Some(parent) = Path::new(&w.path).parent() {
                let parent = parent.to_path_buf();
                if !out.roots.contains(&parent) {
                    out.roots.push(parent);
                }
            }
            out.keys.insert(key(Path::new(&w.path)));
        }
        read += 1;
    }
    if read == 0 {
        return Err("no repository could be read, so which worktrees exist is not known".into());
    }
    Ok(out)
}

/// The topmost folder of `path` that is not there: the nearest existing ancestor joined with the next name.
fn missing_top(path: &Path) -> PathBuf {
    let mut top = path.to_path_buf();
    let mut cur = path.parent();
    while let Some(p) = cur {
        if here(p) == Here::There {
            break;
        }
        top = p.to_path_buf();
        cur = p.parent();
    }
    top
}

/// A folder that may go, with why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Orphan {
    /// The folder.
    pub path: PathBuf,
    /// The worktree it belonged to (the owner record's link).
    pub worktree: String,
    /// Why it may go.
    pub why: String,
}

/// What a scan found.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    /// The folders that may go, with their size in bytes.
    pub orphans: Vec<(Orphan, u64)>,
    /// The folders that stay, with the reason.
    pub kept: Vec<(PathBuf, String)>,
}

impl Found {
    /// The bytes of the folders that may go.
    pub fn bytes(&self) -> u64 {
        self.orphans.iter().map(|(_, b)| b).sum()
    }
}

/// The `tt` folder of a dev-targets folder.
pub fn container(dev_targets: &Path) -> PathBuf {
    dev_targets.join(TEST_TMP_CONTAINER)
}

fn is_hash(name: &str) -> bool {
    name.len() == 8 && name.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// What a walk of the folder found.
struct Inside {
    /// The folders that hold a repository (a `.git` entry, or a bare repository's `HEAD`, `objects` and `refs`).
    repos: Vec<PathBuf>,
    /// The newest modification time of anything inside (seconds since the epoch), the owner record excluded.
    newest: u64,
}

/// Walks `dir` without following a link. A walk that runs out of time or entries, or meets an entry it cannot read, is an error.
fn walk(dir: &Path) -> Result<Inside, String> {
    let deadline = Instant::now() + crate::safe_remove::WALK_LIMIT;
    let (mut seen, mut newest, mut repos) = (0u64, 0u64, Vec::new());
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let entries = std::fs::read_dir(&d).map_err(|e| format!("{} cannot be read ({e})", d.display()))?;
        let (mut has_git, mut head, mut objects, mut refs) = (false, false, false, false);
        for entry in entries {
            let entry = entry.map_err(|e| format!("{} cannot be listed ({e})", d.display()))?;
            seen += 1;
            if seen > crate::safe_remove::WALK_ENTRIES || (seen.is_multiple_of(512) && Instant::now() >= deadline) {
                return Err("looking inside took too long, so what is in it is not known".into());
            }
            let name = entry.file_name();
            let meta = entry
                .metadata()
                .map_err(|e| format!("{} cannot be read ({e})", entry.path().display()))?;
            if !(d == dir && name == record::FILE) {
                let m = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
                    .map_or(0, |t| t.as_secs());
                newest = newest.max(m);
            }
            match name.to_string_lossy().as_ref() {
                ".git" => {
                    has_git = true;
                    continue;
                }
                "HEAD" if meta.is_file() => head = true,
                "objects" if meta.is_dir() => objects = true,
                "refs" if meta.is_dir() => refs = true,
                _ => {}
            }
            if meta.is_dir() && !meta.file_type().is_symlink() {
                stack.push(entry.path());
            }
        }
        if has_git || (head && objects && refs) {
            repos.push(d);
        }
    }
    repos.sort();
    Ok(Inside { repos, newest })
}

/// Whether the repository at `repo` holds nothing anyone would miss: every commit is by a test identity (a fixture mark does not skip
/// this), and a repository with a working tree has no changed, staged or untracked file (an empty one with files counts: unsaved
/// work). Any other is named in the reason.
fn repo_is_safe_to_lose(repo: &Path) -> Result<(), String> {
    // per-item: one `git log` and one `git status` per repository inside the folder being judged (about eight, and only for a folder that
    // passed the cheap checks)
    let out = git_at(repo)
        .text(&["log", "--all", "--format=%an"])
        .map_err(|e| format!("the repository {} cannot be read ({})", repo.display(), e.stderr.trim()))?;
    let others: std::collections::BTreeSet<&str> = out.lines().filter(|a| !TEST_AUTHORS.contains(a)).collect();
    if !others.is_empty() {
        let marked = if paddock_env::test_fixture::is_marked(repo) {
            "marked as a test fixture but "
        } else {
            "not marked as a test fixture and "
        };
        return Err(format!(
            "the repository {} is {marked}has commits by {}, so it may be real work",
            repo.display(),
            others.into_iter().collect::<Vec<_>>().join(", ")
        ));
    }
    if repo.join(".git").symlink_metadata().is_ok() {
        let status = git_at(repo)
            .text(&["status", "--porcelain"])
            .map_err(|e| format!("the status of {} cannot be read ({})", repo.display(), e.stderr.trim()))?;
        let n = status.lines().count();
        if n > 0 {
            let what = if out.trim().is_empty() { "no commit and" } else { "unsaved work:" };
            return Err(format!(
                "the repository {} has {what} {n} changed or untracked file(s)",
                repo.display()
            ));
        }
    }
    Ok(())
}

/// Whether `dir` may go: the one judgement. Reads, removes nothing.
pub fn judge(dev_targets: &Path, dir: &CheckedPath, facts: &Facts) -> Result<Orphan, String> {
    let dir = dir.as_path();
    let tt = container(dev_targets);
    let tt_meta = tt
        .symlink_metadata()
        .map_err(|e| format!("the test temp container {} cannot be read ({e})", tt.display()))?;
    if tt_meta.file_type().is_symlink() || !tt_meta.is_dir() {
        return Err("the test temp container is a link or not a folder".into());
    }
    if dir.parent() != Some(tt.as_path()) {
        return Err("it is not directly under the test temp container".into());
    }
    let meta = dir.symlink_metadata().map_err(|e| format!("it cannot be read ({e})"))?;
    if meta.file_type().is_symlink() {
        return Err("it is a link".into());
    }
    if !meta.is_dir() {
        return Err("it is not a folder".into());
    }
    let name = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    if !is_hash(&name) {
        return Err("its name is not a test temp folder's (8 hex digits)".into());
    }
    let rec = match record::read(dir) {
        Ok(Some(r)) => r,
        Ok(None) => return Err("it has no owner record".into()),
        Err(e) => return Err(format!("its owner record is unreadable ({e})")),
    };
    if rec.owner != TEST_TMP_OWNER || rec.kind != Kind::Build {
        return Err(format!(
            "its owner record names {} ({}), not a test temp folder",
            rec.owner,
            rec.kind.word()
        ));
    }
    if rec.link.is_empty() {
        return Err("its owner record names no worktree".into());
    }
    if facts.now < rec.last_used.saturating_add(RECENT_SECS) {
        return Err(format!("it was used in the last {} hours", RECENT_SECS / 3600));
    }
    let wt = Path::new(&rec.link);
    if !wt.is_absolute() {
        return Err(format!("its worktree {} is not an absolute path", rec.link));
    }
    if worktree_key(wt).rsplit('-').next() != Some(name.as_str()) {
        return Err(format!("its name does not match the hash of its worktree {}", rec.link));
    }
    match here(wt) {
        Here::Gone => {}
        Here::There => return Err(format!("its worktree {} still exists", rec.link)),
        Here::Unknown(why) => return Err(format!("whether its worktree {} exists cannot be read ({why})", rec.link)),
    }
    // A worktree on a disk that is not mounted reads as gone: the nearest folder that exists above it must be on the dev-targets disk.
    if !on_same_disk(dev_targets, wt) {
        return Err(format!(
            "the nearest folder above its worktree {} that exists is not on the dev-targets disk, so it may be a disk that is not mounted",
            rec.link
        ));
    }
    let listed = facts
        .listed
        .as_ref()
        .map_err(|e| format!("git's worktree list cannot be read ({e})"))?;
    if listed.keys.contains(&key(wt)) || listed.keys.contains(&rec.link) {
        return Err(format!("git still lists its worktree {}", rec.link));
    }
    if let Some(m) = listed.missing.iter().find(|m| wt.starts_with(m)) {
        return Err(format!(
            "its worktree {} is under {}, where a repository that could have owned it is not there",
            rec.link,
            m.display()
        ));
    }
    if !listed.missing.is_empty() {
        let tt_root = container(dev_targets);
        if !listed.roots.iter().chain(std::iter::once(&tt_root)).any(|r| wt.starts_with(r)) {
            return Err(format!(
                "a repository is not there, and its worktree {} is not under a repository that was read (an empty mount point reads as gone too)",
                rec.link
            ));
        }
    }
    let here_key = key(dir);
    if let Some(k) = listed.keys.iter().find(|k| Path::new(k.as_str()).starts_with(&here_key)) {
        return Err(format!("git lists a worktree at or below it: {k}"));
    }
    let inside = walk(dir)?;
    for r in &inside.repos {
        repo_is_safe_to_lose(r)?;
    }
    let newest = inside.newest.max(rec.last_used);
    if facts.now < newest.saturating_add(RECENT_SECS) {
        return Err(format!("something in it was used in the last {} hours", RECENT_SECS / 3600));
    }
    in_use(dir, facts)?;
    Ok(Orphan {
        path: dir.to_path_buf(),
        worktree: rec.link.clone(),
        why: format!(
            "recorded as the test temp folder of {}, which is gone from disk and from git's list; {} test repositor{} inside; unused for {}+ hours; no process uses it",
            rec.link,
            inside.repos.len(),
            if inside.repos.len() == 1 { "y" } else { "ies" },
            RECENT_SECS / 3600
        ),
    })
}

/// Whether a process uses `dir` (a list that cannot be read keeps the folder).
fn in_use(dir: &Path, facts: &Facts) -> Result<(), String> {
    let folders = facts
        .folders
        .as_ref()
        .map_err(|e| format!("the process list cannot be read ({e}), so whether something uses it is not known"))?;
    let open = facts
        .open
        .as_ref()
        .map_err(|e| format!("the open files cannot be read ({e}), so whether something uses it is not known"))?;
    if procs::any_inside(folders, dir) || procs::any_inside(open, dir) {
        return Err("a process has its current folder or a file inside".into());
    }
    Ok(())
}

/// Whether the nearest existing folder above `path` is on the same disk as `dev_targets` (unix: the same device; elsewhere not known,
/// so no).
fn on_same_disk(dev_targets: &Path, path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let Ok(base) = dev_targets.metadata() else { return false };
        let mut cur = path.parent();
        while let Some(p) = cur {
            match here(p) {
                Here::There => return p.symlink_metadata().is_ok_and(|m| m.is_dir() && m.dev() == base.dev()),
                Here::Gone => cur = p.parent(),
                Here::Unknown(_) => return false,
            }
        }
        false
    }
    #[cfg(not(unix))]
    {
        let _ = (dev_targets, path);
        false
    }
}

/// Judges every entry directly under the `tt` folder of `dev_targets`, measuring the ones that may go. A missing `tt` folder is
/// nothing to do.
pub fn scan(dev_targets: &Path, facts: &Facts) -> Found {
    let mut out = Found::default();
    let tt = container(dev_targets);
    let Ok(rd) = std::fs::read_dir(&tt) else { return out };
    let mut entries: Vec<PathBuf> = rd.filter_map(Result::ok).map(|e| e.path()).collect();
    entries.sort();
    for p in entries {
        let checked = match CheckedPath::below(&tt, &p) {
            Ok(c) => c,
            Err(CheckError::NotThere) => continue,
            Err(e) => {
                out.kept.push((p, e.to_string()));
                continue;
            }
        };
        match judge(dev_targets, &checked, facts) {
            Ok(o) => {
                let bytes = folder_size(&p, MEASURE_LIMIT).bytes;
                out.orphans.push((o, bytes));
            }
            Err(why) => out.kept.push((p, why)),
        }
    }
    out
}

/// The folder of `worktree` alone (for a drop): judged like every other, so a drop and a clean never disagree.
pub fn for_worktree(dev_targets: &Path, worktree: &Path, facts: &Facts) -> Found {
    let dir = test_tmp_folder(dev_targets, worktree);
    let mut out = Found::default();
    let checked = match CheckedPath::below(&container(dev_targets), &dir) {
        Ok(c) => c,
        Err(CheckError::NotThere) => return out,
        Err(e) => {
            out.kept.push((dir, e.to_string()));
            return out;
        }
    };
    match judge(dev_targets, &checked, facts) {
        Ok(o) => {
            let bytes = folder_size(&dir, MEASURE_LIMIT).bytes;
            out.orphans.push((o, bytes));
        }
        Err(why) => out.kept.push((dir, why)),
    }
    out
}

/// What [`remove`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Removal {
    /// The folder was removed.
    Removed(Orphan),
    /// The folder was not there any more: nothing was removed by this call.
    AlreadyGone,
}

/// Removes `dir` when [`judge`] says so now, with facts read again if they are older than [`FACTS_MAX_AGE`]. The folder is emptied entry
/// by entry through [`crate::safe_remove::remove_under`] and its owner record goes last. Call it only when the caller is allowed to
/// remove (see [`ACTIVE`], or a list the user has seen).
pub fn remove(dev_targets: &Path, dir: &CheckedPath, facts: &mut Fresh) -> Result<Removal, String> {
    let tt = container(dev_targets);
    // Checked again now: the folder may have been swapped for a link since the caller checked it.
    let dir = match CheckedPath::below(&tt, dir.as_path()) {
        Ok(c) => c,
        Err(CheckError::NotThere) => return Ok(Removal::AlreadyGone),
        Err(e) => return Err(e.to_string()),
    };
    let o = judge(dev_targets, &dir, facts.get())?;
    // The walk of a big folder takes long: the processes and the worktree list are read again after it, right before the first delete.
    let late = facts.get();
    in_use(dir.as_path(), late)?;
    if let Ok(listed) = &late.listed
        && (listed.keys.contains(&key(Path::new(&o.worktree)))
            || listed.keys.iter().any(|k| Path::new(k.as_str()).starts_with(key(dir.as_path()))))
    {
        return Err("git lists its worktree, or one below it, now".into());
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let refused = |e: crate::safe_remove::RemoveError| format!("it could not be removed: {e}");
    let mut children: Vec<PathBuf> = std::fs::read_dir(dir.as_path())
        .map_err(|e| format!("it cannot be read ({e})"))?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.file_name().is_none_or(|n| n != record::FILE))
        .collect();
    children.sort();
    for c in children {
        // per-item: one guarded removal per entry of the folder, so the owner record can go last
        crate::safe_remove::remove_under(dir.as_path(), &c, home.as_deref()).map_err(refused)?;
    }
    crate::safe_remove::remove_under(&tt, dir.as_path(), home.as_deref()).map_err(refused)?;
    Ok(Removal::Removed(o))
}

#[cfg(test)]
mod tests;
