//! The removal of what builds and tests leave behind: the only one `disk clean` has. Every question is asked by the function that
//! deletes, right before it does, whoever calls it; [`check`] asks the same ones and deletes nothing. **An answer that cannot be had
//! keeps the folder.**
//!
//! | question | build output | test leftover (`tt`) |
//! |---|---|---|
//! | ours? | only names cargo and npm use ([`super::made_again`]), or the rest of a removal ([`super::GOING`]), of a worktree too; inside a worktree git ignores it and tracks nothing in it | the owner record |
//! | old? | nothing written for 7 days at any depth; for one inside a worktree: anywhere in the worktree | the same, in the folder |
//! | in use? | no open file or current folder of a process in it or in its worktree, no lock, claim or `land` run on that worktree, no build that holds cargo's lock | the same, without cargo's lock |
//! | a repository inside? | keeps it | keeps it when it has something outside: a server, a path, a worktree |
//!
//! **What stays unseen in a test leftover:** files without a repository, and a repository that never got a remote. They go 7 days after
//! the last write.
//!
//! How it goes, and what happens to something that starts meanwhile: [`super::away`].

use super::away::{Going, Gone, beside_locks};
use super::made_again::made_again;
use super::{ProcessFolders, WALK_ENTRIES, WALK_LIMIT, home_dir, under_root};
use crate::disk::measure::{disk_bytes, link_id};
use crate::disk::record::{self, Kind};
use crate::env_health::folders::{CargoLocks, hold_locks};
use crate::kept_folders::{TEST_TMP_CONTAINER, TEST_TMP_OWNER, land_slots};
use crate::look::{listing, written};
use crate::worktree::git::git_at;
use crate::worktree::{expiry, procs};
use paddock_env::{There, there, winpath};
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

/// Nothing was written for this long: seven days.
pub const IDLE_SECS: u64 = 7 * 24 * 3600;

/// Names (and `name-...`) directly under a root that are no build output of ours whatever they hold: CI, caches, virtual machines.
const PROTECTED: [&str; 20] = [
    "ci",
    "runner",
    "runners",
    "slot",
    "slots",
    "sccache",
    "vm",
    "vm-data",
    // conformance: no-local-vm — a folder name the cleaner never judges, not a start
    "docker",
    "orbstack",
    "cache",
    "runs",
    "trials",
    "throttle",
    "run",
    "pre-push",
    "wt",
    "gen-check",
    "tt",
    "mutants",
];

/// What a folder is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What<'a> {
    /// A build folder: with an owner record under a root or in `gen-check`, or without one directly under a root.
    Build,
    /// A `target` or `node_modules` of the linked worktree named.
    InWorktree(&'a Path),
    /// A worktree's folder of test temp folders.
    TestTmp,
}

/// Why a folder is still there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stays {
    /// It is not of this kind.
    NotOurs(String),
    /// Something was written within [`IDLE_SECS`].
    Young,
    /// It holds nothing but cargo's locks and marks.
    Empty,
    /// It is old and ours, and something keeps it.
    Kept(String),
    /// The removal began and did not finish.
    Partly {
        /// The bytes that went; `None`: not known.
        freed: Option<u64>,
        /// The bytes that were moved away and are still there; `None`: not known.
        left: Option<u64>,
        /// Why, where the rest is and what becomes of it.
        why: String,
    },
}

/// What the questions read from outside.
pub struct Look<'a> {
    /// Now, seconds since the epoch.
    pub now: u64,
    /// The paths processes have open, their current folders among them.
    pub open: &'a dyn Fn() -> ProcessFolders,
    /// [`Going::step`]; before that with the folder itself, once its locks are held and before its age is asked again.
    pub step: &'a dyn Fn(&Path),
}

/// Asks everything [`remove`] asks before its first move, and changes nothing. The bytes in the folder.
pub fn check(what: What<'_>, path: &Path, roots: &[PathBuf], look: &Look<'_>) -> Result<u64, Stays> {
    questions(what, path, roots, look, false).map(|r| r.bytes)
}

/// Removes `path` when every question of the module's table, asked now, allows it.
pub fn remove(what: What<'_>, path: &Path, roots: &[PathBuf], look: &Look<'_>) -> Result<Gone, Stays> {
    let r = questions(what, path, roots, look, true)?;
    let going = Going {
        path: &r.path,
        root: &r.root,
        bytes: r.bytes,
        parts: r.parts,
        locks: r.builds,
        slot: r.slot,
        // Also by the name the caller has: a process may know it by that.
        free: &|paths| in_use(&[paths, &[path]].concat(), r.worktree.as_deref(), look),
        step: look.step,
    };
    going.remove()
}

/// A folder that may go, with what keeps it so until the value is dropped.
struct Ready {
    path: PathBuf,
    /// The allowed root it lies under.
    root: PathBuf,
    /// The worktree it belongs to.
    worktree: Option<PathBuf>,
    bytes: u64,
    parts: Vec<PathBuf>,
    builds: CargoLocks,
    slot: Option<paddock_proc::InstanceLock>,
}

/// `real_run`: the removal follows, so the lock files that cargo's folders lack are made.
fn questions(what: What<'_>, path: &Path, roots: &[PathBuf], look: &Look<'_>, real_run: bool) -> Result<Ready, Stays> {
    let kept = Stays::Kept;
    let real = under_root(path, roots, home_dir().as_deref()).map_err(kept)?;
    // conformance: dropped-error — `under_root` has just found the one around it, and has named the others when it found none
    let roots: Vec<PathBuf> = roots.iter().filter_map(|r| winpath::real_verbatim(r).ok()).collect();
    let root = roots.iter().find(|r| real.starts_with(r)).cloned();
    let root = root.ok_or_else(|| kept("its root cannot be resolved".into()))?;
    let worktree = ours(what, &real, &roots)?;

    let since = look.now.saturating_sub(IDLE_SECS) + 1;
    let old = || {
        let seen = match what {
            // One form of the path for both, or nothing in the worktree would be in the folder.
            What::InWorktree(w) => winpath::real_verbatim(w)
                .map_err(|e| format!("its worktree cannot be resolved ({e})"))
                .and_then(|w| idle_worktree(&w, &real, look.now)),
            _ => walk(&real, &real, since, WALK_LIMIT, WALK_ENTRIES),
        };
        seen.map_err(Stays::Kept)?.ok_or(Stays::Young)
    };
    // Before anything is held: a folder in daily use is never locked, and an old one is held for one walk and not two.
    let mut seen = old()?;

    let slot = match worktree.as_deref().map(land_slots::hold) {
        Some(Ok(land_slots::Hold::Held)) => return Err(kept("a `land` run holds its worktree".into())),
        Some(Err(why)) => return Err(kept(format!("whether a run holds its worktree is not known ({why})"))),
        Some(Ok(land_slots::Hold::Taken(l))) => Some(l),
        Some(Ok(land_slots::Hold::NotASlot)) | None => None,
    };
    // Nobody builds in either: npm has no lock, and no build knows the name of a rest.
    let no_build = super::is_going(&real) || real.file_name().is_some_and(|n| n == "node_modules");
    let mut builds = CargoLocks::default();
    if what != What::TestTmp && !no_build {
        builds = hold_locks(&real).map_err(kept)?;
        if real_run {
            builds.make_missing(&real).map_err(kept)?;
        }
    }
    // Again: something may have been written until the locks were held.
    if real_run {
        (look.step)(&real);
        seen = old()?;
    }
    for repo in seen.repos.iter().filter(|r| r.starts_with(&real)) {
        let why = match what {
            What::TestTmp => outside_of(repo, &roots).map_err(|e| kept(format!("{}: {e}", repo.display())))?,
            _ => Some("it is a repository".to_string()),
        };
        if let Some(why) = why {
            return Err(kept(format!("{}: {why}", repo.display())));
        }
    }

    // Nobody builds for a worktree that is gone. A folder without a record may be anybody's.
    // conformance: dropped-error — one that can't be looked at counts as there, and `in_use` below then keeps the folder and says why
    let gone = worktree.as_deref().is_some_and(|w| matches!(w.try_exists(), Ok(false)));
    let whole = what == What::TestTmp || gone || no_build;
    // What is there now; a file that comes later is not in it.
    let parts = if whole {
        vec![real.clone()]
    } else {
        beside_locks(&real).map_err(|e| kept(format!("it cannot be listed ({e})")))?
    };
    if parts.is_empty() {
        return Err(Stays::Empty);
    }
    in_use(&[path, &real], worktree.as_deref(), look).map_err(kept)?;
    Ok(Ready {
        path: real,
        root,
        worktree,
        bytes: seen.bytes,
        parts,
        builds,
        slot,
    })
}

/// Whether something uses the folder (at one of `paths`) or its worktree now: `Err` says what, or why that is not known.
fn in_use(paths: &[&Path], worktree: Option<&Path>, look: &Look<'_>) -> Result<(), String> {
    let open = (look.open)().map_err(|e| format!("what the processes have open cannot be read ({e})"))?;
    if paths.iter().any(|p| procs::any_inside(&open, p)) {
        return Err("a process has something in it open".into());
    }
    worktree.and_then(|w| expiry::held_reason(w, &open)).map_or(Ok(()), Err)
}

/// The bytes at and below `dir`, none when it is not there. `Err`: what in it cannot be read, or that another volume is mounted in it.
pub fn looked_through(dir: &Path) -> Result<u64, String> {
    match dir.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(0),
        Err(e) => Err(format!("{} cannot be read ({e})", dir.display())),
        Ok(_) => walk(dir, dir, u64::MAX, WALK_LIMIT, WALK_ENTRIES)?
            .map(|w| w.bytes)
            .ok_or_else(|| format!("a time in {} cannot be read", dir.display())),
    }
}

/// [`looked_through`]; `None`: not known.
pub fn bytes_in(dir: &Path) -> Option<u64> {
    // conformance: dropped-error — only a size that is shown, as "not known"; nothing is removed by it
    looked_through(dir).ok()
}

/// The name of a folder that a test says another volume is mounted at.
#[cfg(test)]
pub(crate) const MOUNTED: &str = "mounted-in-a-test";

/// The number of the volume that holds the folder `path`. Windows has no number to compare; a mounted volume is a link there, and no walk or
/// delete follows one.
fn volume(path: &Path, m: &std::fs::Metadata) -> u64 {
    // A test cannot mount one.
    #[cfg(test)]
    if path.ends_with(MOUNTED) {
        return u64::MAX;
    }
    let _ = path;
    #[cfg(unix)]
    let number = std::os::unix::fs::MetadataExt::dev(m);
    #[cfg(not(unix))]
    let number = {
        let _ = m;
        0
    };
    number
}

/// Whether the folder is of the kind the caller says; the worktree it belongs to, when it names one.
fn ours(what: What<'_>, real: &Path, roots: &[PathBuf]) -> Result<Option<PathBuf>, Stays> {
    let not = |why: &str| Err(Stays::NotOurs(why.to_string()));
    let parent = real.parent().unwrap_or(real);
    let under = |container: &str| roots.iter().any(|r| r.join(container) == parent);
    let read = |dir: &Path| record::read(dir).map_err(|e| Stays::Kept(format!("its owner record is unreadable ({e})")));
    let link = |r: record::Record| (!r.link.is_empty()).then(|| PathBuf::from(r.link));
    if let What::InWorktree(w) = what {
        let recorded = read(w)?.is_some_and(|r| r.kind == Kind::Worktree);
        let linked = match there(w.join(".git").symlink_metadata()) {
            There::Yes(m) => m.is_file(),
            There::No => false,
            There::NotKnown(e) => return Err(Stays::Kept(format!("whether it is in a linked worktree is not known ({e})"))),
        };
        if !(linked && recorded) {
            return not("it is in no linked worktree of ours");
        }
        in_worktree(w, real)?;
        return Ok(Some(w.to_path_buf()));
    }
    let rec = read(real)?;
    if what == What::TestTmp {
        return match rec {
            Some(r) if r.owner == TEST_TMP_OWNER && under(TEST_TMP_CONTAINER) => Ok(link(r)),
            None if super::is_going(real) && under(TEST_TMP_CONTAINER) => Ok(None),
            _ => not("it is no recorded folder of test temp folders"),
        };
    }
    let name = real.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    let protected = name.starts_with('.') || PROTECTED.iter().any(|p| name == *p || name.starts_with(&format!("{p}-")));
    // Only a removal of ours gives such a name, and it had asked whether the folder may go; cargo's marks and our record may be gone already.
    if under(crate::disk::config::WORKTREES) {
        let gone = super::is_going(real) && rec.as_ref().is_none_or(|r| r.kind == Kind::Worktree);
        if gone || crate::worktree::away::is_rest(real, rec.as_ref()).map_err(Stays::Kept)? {
            return Ok(None);
        }
    }
    if super::is_going(real) && rec.as_ref().is_none_or(|r| r.kind == Kind::Build) {
        let gen_check = under(crate::kept_folders::GEN_CHECK_CONTAINER);
        if gen_check || (under("") && !protected) {
            return Ok(rec.and_then(link));
        }
    }
    let place = match &rec {
        Some(r) => r.kind == Kind::Build && (under("") || under(crate::kept_folders::GEN_CHECK_CONTAINER)),
        None => under("") && !protected,
    };
    if !place {
        return not("it is no build folder of ours");
    }
    if !made_again(real, rec.is_some()).map_err(Stays::Kept)? {
        return not("it holds something that cargo and npm do not make");
    }
    Ok(rec.and_then(link))
}

/// Whether `output` is a `target` or `node_modules` of `worktree` itself that git ignores and tracks nothing in.
fn in_worktree(worktree: &Path, output: &Path) -> Result<(), Stays> {
    let not = |why: &str| Err(Stays::NotOurs(why.to_string()));
    let tree = winpath::real_verbatim(worktree).map_err(|e| Stays::Kept(format!("its worktree cannot be resolved ({e})")))?;
    let Some(name) = output.strip_prefix(&tree).ok().filter(|n| !n.as_os_str().is_empty()) else {
        return not("it is not in its worktree");
    };
    for dir in output.ancestors().skip(1).take_while(|a| *a != tree) {
        match there(dir.join(".git").symlink_metadata()) {
            There::Yes(_) => return not("it is in a repository inside the worktree"),
            There::No => {}
            There::NotKnown(e) => {
                return Err(Stays::Kept(format!(
                    "whether {} is a repository of its own is not known ({e})",
                    dir.display()
                )));
            }
        }
    }
    // npm owns the name `node_modules`; `target` is a word that people use too.
    let last = output.file_name().unwrap_or_default();
    if last != "node_modules" && !(last == "target" && made_again(output, false).map_err(Stays::Kept)?) {
        return not("it is no output of cargo or npm");
    }
    let name = name.to_string_lossy().replace('\\', "/");
    let git = git_at(&tree);
    let unknown = |why: String| Stays::Kept(format!("git could not say what it tracks or ignores in it ({why})"));
    let tracked = git.text(&["ls-files", "-z", "--", &name]).map_err(|e| unknown(e.into()))?;
    if !tracked.is_empty() {
        return not("git tracks files in it");
    }
    if !git.ignores(&name).map_err(unknown)? {
        return not("git does not ignore it");
    }
    Ok(())
}

/// What is in the worktree at `dir`, with the bytes at and below `count`; `None` when it was used within [`IDLE_SECS`] before `now`.
pub fn idle_worktree(dir: &Path, count: &Path, now: u64) -> Result<Option<Walked>, String> {
    let since = now.saturating_sub(IDLE_SECS) + 1;
    if last_checkout(dir)? >= since {
        return Ok(None);
    }
    walk(dir, count, since, WALK_LIMIT, WALK_ENTRIES)
}

/// The last commit or checkout in the linked worktree at `dir` (the `HEAD` of its git folder and the log of it).
fn last_checkout(dir: &Path) -> Result<u64, String> {
    let unread = |p: &Path, e: std::io::Error| format!("{} cannot be read ({e}), so its age is not known", p.display());
    let file = dir.join(".git");
    let text = std::fs::read_to_string(&file).map_err(|e| unread(&file, e))?;
    let git = dir.join(text.trim().strip_prefix("gitdir:").unwrap_or_default().trim());
    let head = git.join("HEAD");
    let at = head.symlink_metadata().and_then(|m| written(&m)).map_err(|e| unread(&head, e))?;
    let log = git.join("logs/HEAD");
    match there(log.symlink_metadata().and_then(|m| written(&m))) {
        There::Yes(logged) => Ok(at.max(logged)),
        // A repository can be set to keep no log.
        There::No => Ok(at),
        There::NotKnown(e) => Err(unread(&log, e)),
    }
}

/// What a walk through a folder found.
#[derive(Debug, PartialEq, Eq)]
pub struct Walked {
    /// The `.git` files and the git folders (bare ones too).
    repos: Vec<PathBuf>,
    /// The bytes at and below the folder that was counted.
    pub bytes: u64,
}

/// Looks at everything at and below `dir`: `None` when something was written at or after `since` (the walk ends there). Links are not
/// followed. What cannot be read, and a walk that takes too long, are errors: what was not seen may be new. So is another volume that is
/// mounted in it, because the delete would empty it. Only folders are asked: in a container a file can have another number than its folder.
fn walk(dir: &Path, count: &Path, since: u64, limit: Duration, max_entries: u64) -> Result<Option<Walked>, String> {
    let unread = |p: &Path, e: std::io::Error| format!("{} cannot be read ({e}), so its age is not known", p.display());
    // clock: matter — a walk that takes longer is an error, so nothing is deleted
    let end = Instant::now() + limit;
    let start = dir.symlink_metadata().map_err(|e| unread(dir, e))?;
    if written(&start).map_err(|e| unread(dir, e))? >= since {
        return Ok(None);
    }
    let on = volume(dir, &start);
    let mut out = Walked {
        repos: Vec::new(),
        bytes: 0,
    };
    let mut names = std::collections::HashSet::new();
    let (mut stack, mut seen) = (vec![dir.to_path_buf()], 0u64);
    while let Some(d) = stack.pop() {
        let counted = d.starts_with(count);
        let mut git_parts = 0;
        for e in std::fs::read_dir(&d).map_err(|e| unread(&d, e))? {
            let e = e.map_err(|e| unread(&d, e))?;
            seen += 1;
            if seen > max_entries || (seen.is_multiple_of(512) && Instant::now() >= end) {
                return Err("looking at everything in it took too long, so its age is not known".into());
            }
            let m = e.metadata().map_err(|err| unread(&e.path(), err))?;
            // Making a link writes the folder that holds it; the link's own time says nothing more.
            if !m.is_symlink() && written(&m).map_err(|err| unread(&e.path(), err))? >= since {
                return Ok(None);
            }
            if counted && link_id(&m).is_none_or(|id| names.insert(id)) {
                out.bytes += disk_bytes(&m);
            }
            let name = e.file_name();
            git_parts += usize::from(["HEAD", "objects", "refs"].iter().any(|n| name == *n));
            if name == ".git" {
                out.repos.push(e.path());
            }
            if m.is_dir() {
                let path = e.path();
                if volume(&path, &m) != on {
                    return Err(format!("another volume is mounted at {}: unmount it", path.display()));
                }
                stack.push(path);
            }
        }
        // A bare repository.
        if git_parts == 3 && d.file_name().is_none_or(|n| n != ".git") {
            out.repos.push(d);
        }
    }
    Ok(Some(out))
}

/// What the repository at `git` (a git folder, or the `.git` file of a linked one) has outside the test temp folders and the system's temp
/// folders: then it may be somebody's work. An error says what could not be read.
fn outside_of(git: &Path, roots: &[PathBuf]) -> Result<Option<String>, String> {
    let mut temp: Vec<PathBuf> = roots.iter().map(|r| r.join(TEST_TMP_CONTAINER)).collect();
    temp.extend(["/tmp", "/private/tmp", "/var/folders", "/private/var/folders"].map(PathBuf::from));
    #[expect(
        clippy::disallowed_methods,
        reason = "it asks where the system's temp folder is; nothing is made there"
    )]
    temp.push(std::env::temp_dir());
    let base = git.parent().unwrap_or(git);
    let inside = |p: &str| -> Result<bool, String> {
        let mut plain = PathBuf::new();
        for c in base.join(p).components() {
            match c {
                Component::ParentDir => {
                    plain.pop();
                }
                c => plain.push(c),
            }
        }
        let real = match there(winpath::real(&plain)) {
            There::Yes(real) => real,
            There::No => plain,
            There::NotKnown(e) => return Err(format!("where {} really is is not known ({e})", plain.display())),
        };
        Ok(temp
            .iter()
            // conformance: dropped-error — a temp folder that can't be resolved has only the one name, and what is elsewhere stays
            .any(|t| real.starts_with(t) || winpath::real(t).is_ok_and(|t| real.starts_with(t))))
    };
    let read = |p: &Path| std::fs::read_to_string(p).map_err(|e| format!("{} cannot be read ({e})", p.display()));
    let leads = |what: &str, to: &str| inside(to).map(|inside| (!inside).then(|| format!("{what} {to}")));
    let kind = git.metadata().map_err(|e| format!("{} cannot be looked at ({e})", git.display()))?;
    if !kind.is_dir() {
        let text = read(git)?;
        let to = text.trim().strip_prefix("gitdir:").ok_or("its `.git` file names no repository")?;
        return leads("it belongs to", to.trim());
    }
    let trees = git.join("worktrees");
    let own = match there(listing(&trees)) {
        There::Yes(own) => own,
        There::No => Vec::new(),
        There::NotKnown(e) => return Err(format!("{} cannot be listed ({e})", trees.display())),
    };
    for t in own {
        if let Some(why) = leads("it has a worktree at", read(&t.path().join("gitdir"))?.trim())? {
            return Ok(Some(why));
        }
    }
    for line in read(&git.join("config"))?.lines().map(str::trim) {
        let low = line.to_ascii_lowercase();
        if low.starts_with("[include") || low.starts_with("[url") {
            return Ok(Some(format!("its settings lead elsewhere: {line}")));
        }
        let Some((key, value)) = line.split_once('=').filter(|_| !line.starts_with(['#', ';'])) else {
            continue;
        };
        if !["url", "pushurl", "worktree"].contains(&key.trim().to_ascii_lowercase().as_str()) && !low.starts_with('[') {
            continue;
        }
        // Quotes, escapes and a setting behind its section are git's to read, not ours.
        if low.starts_with('[') || value.contains(['"', '\\', '#', ';']) {
            return Err(format!("a line of its settings cannot be read: {line}"));
        }
        let value = value.trim();
        let path = value.strip_prefix("file://").unwrap_or(value);
        let server = path.contains("://") || path.split('/').next().is_some_and(|h| h.contains(':'));
        if server || !inside(path)? {
            return Ok(Some(format!("it is connected to {value}")));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests;
