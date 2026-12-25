//! The removal of what builds and tests leave behind: the only one `disk clean` has. Every question is asked by the function that
//! deletes, right before it does, whoever calls it; [`check`] asks the same ones and deletes nothing. **An answer that cannot be had
//! keeps the folder.**
//!
//! | question | build output | test leftover (`tt`) |
//! |---|---|---|
//! | ours? | only names cargo and npm use ([`super::made_again`]); inside a worktree git ignores it and tracks nothing in it | the owner record |
//! | old? | nothing written for 7 days at any depth; for one inside a worktree: anywhere in the worktree | the same, in the folder |
//! | in use? | no open file or current folder of a process in it or in its worktree, no lock, claim or `land` run on that worktree, no build that holds cargo's lock | the same, without cargo's lock |
//! | a repository inside? | keeps it | keeps it when it has something outside: a server, a path, a worktree |
//!
//! **What stays unseen in a test leftover:** files without a repository, and a repository that never got a remote. They go 7 days after
//! the last write.
//!
//! **Something that starts meanwhile** never works with half of the files:
//!
//! - **Cargo** waits. Its own locks are taken before the first question and held to the end. The lock files stay in the folder, with
//!   cargo's marks and our owner record (a few bytes): cargo locks the file it opened, so with a new file under the old name two builds
//!   would write into the folder at once.
//! - **npm and test runs** have no lock. Their folder is moved away whole, below `tt`, and deleted there: who comes later finds none and
//!   makes a new one. Whether something uses it is asked before the move and again after it, and then it is moved back.
//!
//! **A removal that stops** is finished by a later clean: what stays in place is still a build folder, and what was moved away is a test
//! leftover.

use super::made_again::{CARGO_MARKS, made_again};
use super::{ProcessFolders, WALK_ENTRIES, WALK_LIMIT, home_dir, remove_under, under_root};
use crate::disk::measure::{disk_bytes, link_id};
use crate::disk::record::{self, Kind};
use crate::env_health::folders::{LOCK_FILES, hold_locks};
use crate::kept_folders::{TEST_TMP_CONTAINER, TEST_TMP_OWNER, lanes};
use crate::worktree::git::git_at;
use crate::worktree::{expiry, procs};
use paddock_env::winpath;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

/// Nothing was written for this long: seven days.
pub const IDLE_SECS: u64 = 7 * 24 * 3600;

/// Names (and `name-...`) directly under a root that are no build output of ours whatever they hold: CI, caches, virtual machines.
const PROTECTED: [&str; 19] = [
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
    Partly(String),
}

/// What the questions read from outside.
pub struct Look<'a> {
    /// Now, seconds since the epoch.
    pub now: u64,
    /// The paths processes have open, their current folders among them.
    pub open: &'a dyn Fn() -> ProcessFolders,
    /// Called with each path right before it is moved or deleted, and with the moved one before the last question (a test acts there).
    pub step: &'a dyn Fn(&Path),
}

/// Asks everything [`remove`] asks and deletes nothing. The bytes it would free.
pub fn check(what: What<'_>, path: &Path, roots: &[PathBuf], look: &Look<'_>) -> Result<u64, Stays> {
    questions(what, path, roots, look).map(|r| r.bytes)
}

/// Removes `path` when every question of the module's table, asked now, allows it. The bytes it freed.
pub fn remove(what: What<'_>, path: &Path, roots: &[PathBuf], look: &Look<'_>) -> Result<u64, Stays> {
    questions(what, path, roots, look)?.delete(look)
}

/// A folder that may go, with what keeps it so until the value is dropped.
struct Ready {
    path: PathBuf,
    /// The allowed root it lies under.
    root: PathBuf,
    /// The worktree it belongs to.
    worktree: Option<PathBuf>,
    bytes: u64,
    /// What goes in a folder that cargo may build in, as it was before the last question. `None`: the folder goes whole.
    parts: Option<Vec<PathBuf>>,
    _builds: Vec<paddock_env::held_lock::HeldLock>,
    _lane: Option<paddock_proc::InstanceLock>,
}

fn questions(what: What<'_>, path: &Path, roots: &[PathBuf], look: &Look<'_>) -> Result<Ready, Stays> {
    let kept = Stays::Kept;
    let real = under_root(path, roots, home_dir().as_deref()).map_err(kept)?;
    let roots: Vec<PathBuf> = roots.iter().filter_map(|r| winpath::real_verbatim(r).ok()).collect();
    let root = roots.iter().find(|r| real.starts_with(r)).cloned();
    let root = root.ok_or_else(|| kept("its root cannot be resolved".into()))?;
    let worktree = ours(what, &real, &roots)?;

    let lane = match worktree.as_deref().map(lanes::hold) {
        Some(Ok(lanes::Hold::Held)) => return Err(kept("a `merge ready-check` or `land` run holds its worktree".into())),
        Some(Err(why)) => return Err(kept(format!("whether a run holds its worktree is not known ({why})"))),
        Some(Ok(lanes::Hold::Taken(l))) => Some(l),
        Some(Ok(lanes::Hold::NotALane)) | None => None,
    };
    let builds = match what {
        What::TestTmp => Vec::new(),
        _ => hold_locks(&real).map_err(|lock| {
            kept(format!(
                "a build holds {}, or it cannot be read and that is not known",
                lock.display()
            ))
        })?,
    };

    let since = look.now.saturating_sub(IDLE_SECS) + 1;
    let seen = match what {
        What::InWorktree(w) => idle_worktree(w, &real, look.now),
        _ => walk(&real, &real, since, WALK_LIMIT, WALK_ENTRIES),
    };
    let seen = seen.map_err(kept)?.ok_or(Stays::Young)?;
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
    let gone = worktree.as_deref().is_some_and(|w| matches!(w.try_exists(), Ok(false)));
    let whole = what == What::TestTmp || gone || real.file_name().is_some_and(|n| n == "node_modules");
    let parts = if whole {
        None
    } else {
        // What is there now; a file that comes later is not in it.
        let mut parts = Vec::new();
        beside_locks(&real, 4, &mut parts).map_err(|e| kept(format!("it cannot be listed ({e})")))?;
        if parts.is_empty() {
            return Err(Stays::Empty);
        }
        Some(parts)
    };
    let ready = Ready {
        path: real,
        root,
        worktree,
        bytes: seen.bytes,
        parts,
        _builds: builds,
        _lane: lane,
    };
    ready.in_use(&[path, &ready.path], look).map_err(kept)?;
    Ok(ready)
}

impl Ready {
    /// Whether something uses the folder (at one of `paths`) or its worktree now: `Err` says what, or why that is not known.
    fn in_use(&self, paths: &[&Path], look: &Look<'_>) -> Result<(), String> {
        let open = (look.open)().map_err(|e| format!("what the processes have open cannot be read ({e})"))?;
        if paths.iter().any(|p| procs::any_inside(&open, p)) {
            return Err("a process has something in it open".into());
        }
        self.worktree
            .as_deref()
            .and_then(|w| expiry::held_reason(w, &open))
            .map_or(Ok(()), Err)
    }

    fn delete(self, look: &Look<'_>) -> Result<u64, Stays> {
        #[cfg(test)]
        super::only_a_tests_own(&self.path).map_err(Stays::Kept)?;
        let home = home_dir();
        let gone = |p: &Path| {
            (look.step)(p);
            let done = same_time(p, || remove_under(&self.root, p, home.as_deref()));
            done.map_err(|e| Stays::Partly(format!("{}: {e}; what is left goes with a later clean", p.display())))
        };
        let Some(parts) = &self.parts else {
            let away = self.move_away(look)?;
            // The owner record last: it is what the next clean knows the rest by.
            gone(&away.join("it"))?;
            gone(&away)?;
            return Ok(self.bytes);
        };
        for p in parts {
            gone(p)?;
        }
        Ok(self.bytes)
    }

    /// Moves the folder to `it` in a new test leftover, and back when somebody turns out to use it. The test leftover.
    fn move_away(&self, look: &Look<'_>) -> Result<PathBuf, Stays> {
        let now = std::time::SystemTime::now();
        let nanos = now.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let away = self
            .root
            .join(TEST_TMP_CONTAINER)
            .join(format!("removing-{}-{nanos}", std::process::id()));
        let it = away.join("it");
        let to = |what: &str, e: &dyn std::fmt::Display| format!("{what} {} ({e})", away.display());
        std::fs::create_dir_all(&away).map_err(|e| Stays::Kept(to("there is no place to move it to:", &e)))?;
        record::write(&away, &record::Record::new(Kind::Build, TEST_TMP_OWNER)).map_err(|e| Stays::Kept(to("no owner record in", &e)))?;
        (look.step)(&self.path);
        same_time(&self.path, || std::fs::rename(&self.path, &it)).map_err(|e| Stays::Kept(to("it cannot be moved to", &e)))?;
        (look.step)(&it);
        let Err(why) = self.in_use(&[&self.path, &it], look) else {
            return Ok(away);
        };
        match same_time(&self.path, || std::fs::rename(&it, &self.path)) {
            Ok(()) => Err(Stays::Kept(why)),
            Err(e) => Err(Stays::Partly(format!(
                "{why}, and there is a new one already; the old one is {} and goes with a later clean ({e})",
                it.display()
            ))),
        }
    }
}

/// Runs `change`, which takes `p` out of its folder or puts it there, and gives the folder its time back: a clean is no use of it, or the
/// other outputs of an idle worktree would wait 7 more days.
fn same_time<T>(p: &Path, change: impl FnOnce() -> T) -> T {
    let around = p
        .parent()
        .and_then(|d| Some((d, d.symlink_metadata().and_then(|m| m.modified()).ok()?)));
    let done = change();
    if let Some((d, t)) = around {
        let _ = paddock_env::file_time::set_modified(d, t);
    }
    done
}

/// Whether the folder is of the kind the caller says; the worktree it belongs to, when it names one.
fn ours(what: What<'_>, real: &Path, roots: &[PathBuf]) -> Result<Option<PathBuf>, Stays> {
    let not = |why: &str| Err(Stays::NotOurs(why.to_string()));
    let parent = real.parent().unwrap_or(real);
    let under = |container: &str| roots.iter().any(|r| r.join(container) == parent);
    let read = |dir: &Path| record::read(dir).map_err(|e| Stays::Kept(format!("its owner record is unreadable ({e})")));
    let link = |r: record::Record| (!r.link.is_empty()).then(|| PathBuf::from(r.link));
    if let What::InWorktree(w) = what {
        if read(w)?.is_none_or(|r| r.kind != Kind::Worktree) || !w.join(".git").symlink_metadata().is_ok_and(|m| m.is_file()) {
            return not("it is in no linked worktree of ours");
        }
        in_worktree(w, real)?;
        return Ok(Some(w.to_path_buf()));
    }
    let rec = read(real)?;
    if what == What::TestTmp {
        return match rec {
            Some(r) if r.owner == TEST_TMP_OWNER && under(TEST_TMP_CONTAINER) => Ok(link(r)),
            _ => not("it is no recorded folder of test temp folders"),
        };
    }
    let name = real.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    let protected = name.starts_with('.') || PROTECTED.iter().any(|p| name == *p || name.starts_with(&format!("{p}-")));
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
    if output
        .ancestors()
        .skip(1)
        .take_while(|a| *a != tree)
        .any(|a| a.join(".git").symlink_metadata().is_ok())
    {
        return not("it is in a repository inside the worktree");
    }
    // npm owns the name `node_modules`; `target` is a word that people use too.
    let last = output.file_name().unwrap_or_default();
    if last != "node_modules" && !(last == "target" && made_again(output, false).map_err(Stays::Kept)?) {
        return not("it is no output of cargo or npm");
    }
    let name = name.to_string_lossy().replace('\\', "/");
    let ask = |args: &[&str]| {
        let out = git_at(&tree).output(args);
        out.map_err(|e| Stays::Kept(format!("git could not be asked about it ({e})")))
    };
    let tracked = ask(&["ls-files", "-z", "--", &name])?;
    if !tracked.ok {
        return Err(Stays::Kept("git could not say what it tracks in it".into()));
    }
    if !tracked.stdout.is_empty() {
        return not("git tracks files in it");
    }
    if !ask(&["check-ignore", "--quiet", "--no-index", "--", &name])?.ok {
        return not("git does not ignore it");
    }
    Ok(())
}

fn written(m: &std::fs::Metadata) -> u64 {
    let t = m.modified().ok();
    // A time that cannot be had counts as now.
    t.map_or(u64::MAX, |t| t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()))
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
    let head = written(&head.symlink_metadata().map_err(|e| unread(&head, e))?);
    // A repository can be set to keep no log.
    Ok(head.max(git.join("logs/HEAD").symlink_metadata().map_or(0, |m| written(&m))))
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
/// followed. What cannot be read, and a walk that takes too long, are errors: what was not seen may be new.
fn walk(dir: &Path, count: &Path, since: u64, limit: Duration, max_entries: u64) -> Result<Option<Walked>, String> {
    let unread = |p: &Path, e: std::io::Error| format!("{} cannot be read ({e}), so its age is not known", p.display());
    let end = Instant::now() + limit;
    if written(&dir.symlink_metadata().map_err(|e| unread(dir, e))?) >= since {
        return Ok(None);
    }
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
            if !m.is_symlink() && written(&m) >= since {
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
                stack.push(e.path());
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
    // It asks where the system's temp folder is; nothing is made there.
    #[allow(clippy::disallowed_methods)]
    temp.push(std::env::temp_dir());
    let base = git.parent().unwrap_or(git);
    let inside = |p: &str| {
        let mut plain = PathBuf::new();
        for c in base.join(p).components() {
            match c {
                Component::ParentDir => {
                    plain.pop();
                }
                c => plain.push(c),
            }
        }
        let real = winpath::real(&plain).unwrap_or(plain);
        temp.iter()
            .any(|t| real.starts_with(t) || winpath::real(t).is_ok_and(|t| real.starts_with(t)))
    };
    let read = |p: &Path| std::fs::read_to_string(p).map_err(|e| format!("{} cannot be read ({e})", p.display()));
    let leads = |what: &str, to: &str| (!inside(to)).then(|| format!("{what} {to}"));
    if !git.is_dir() {
        let text = read(git)?;
        let to = text.trim().strip_prefix("gitdir:").ok_or("its `.git` file names no repository")?;
        return Ok(leads("it belongs to", to.trim()));
    }
    let trees = git.join("worktrees");
    for t in std::fs::read_dir(&trees).into_iter().flatten().flatten() {
        if let Some(why) = leads("it has a worktree at", read(&t.path().join("gitdir"))?.trim()) {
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
        if server || !inside(path) {
            return Ok(Some(format!("it is connected to {value}")));
        }
    }
    Ok(None)
}

/// Everything at `dir` but cargo's locks and marks, the owner record and the folders around them, down to `depth`. Whether one of those
/// is there.
fn beside_locks(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) -> std::io::Result<bool> {
    let mut stays = false;
    for e in std::fs::read_dir(dir)? {
        let e = e?;
        let (path, name) = (e.path(), e.file_name());
        let is = |names: &[&str]| names.iter().any(|n| name == *n);
        let at = out.len();
        let stay = if e.file_type()?.is_dir() {
            depth > 0 && !is(&["incremental", "build", "deps"]) && beside_locks(&path, depth - 1, out)?
        } else {
            is(&LOCK_FILES) || is(&CARGO_MARKS) || name == record::FILE
        };
        if !stay {
            out.truncate(at);
            out.push(path);
        }
        stays |= stay;
    }
    Ok(stays)
}

#[cfg(test)]
mod tests;
