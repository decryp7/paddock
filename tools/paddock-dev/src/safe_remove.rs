//! The one "safe to remove" check (user decision 2026-11-12): every tool that deletes a folder under the work disks' dev-targets
//! roots or a worktree path goes through [`remove`], and it deletes only on positive proof, worked out again right before the
//! removal and never taken from an index or an earlier look:
//!
//! - the folder is ours: it has an owner record ([`crate::disk::record`]), or the row of its class in [`rules`] says what stands for one;
//! - it lies strictly below an allowed root, reached without a symlink (the folder itself is no symlink and its real path is
//!   below the real root);
//! - no process has its current folder at or below it;
//! - and whatever else the row of its class in [`rules`] asks (age, holder, open files);
//! - every git repository or worktree at any depth below it (a `.git` file or folder) holds nothing of its own ([`WorkState`]).
//!   A linked worktree has one door: whoever asks, and whatever its record calls it, git must list it and `worktree_questions` asks
//!   its lock, claim, processes, files, commits and a stash that names its branch. Inside a folder that goes the rule is stricter:
//!   any lock keeps a linked worktree; any stash, no remote, a remote that goes with it, a tag nothing else has or a worktree
//!   elsewhere keeps a repository of its own; one without a working copy, or with a damaged git folder, always keeps it. The one
//!   exception: a folder that is scratch by declaration ([`crate::kept_folders::declared_scratch`]:
//!   a worktree's test temp folder and its agent scratch folder; roadmap 1116 and 1683) needs no git proof and the walk for
//!   repositories is not made (landings and the scheduled clean kept 478 of them with "no remote branch" and "N commits that are
//!   on no remote").
//!
//! [`remove_under`] (in `safe_remove/guard.rs`) is the lighter entry the CI host steps use for paths that are not recorded folders
//! (a file, a link, a cache folder): strictly under an explicit root that is not a home folder, a drive root or a top-level
//! folder, and no link on the way. [`remove`] applies the same root rule to its allowed roots.
//!
//! A fact that cannot be established is a refusal, never a pass: an unreadable process list (every process list on Windows),
//! a git error, a repository without any remote, a walk that hit its limit. `tests/it/safe_remove_lint.rs` fails when other
//! code in `tools/` deletes folders without going through here (apart from the listed callers that adopt it later).
//!
//! What this does not see, or leaves to another place:
//!
//! - `pre_push::sweep_stale` deletes the worktrees of its own dead runs itself, by the run's pid and start time in their name.
//! - A linked worktree inside a temp entry or an agent's build folder goes with it, and git keeps its entry as prunable: `git worktree
//!   prune` is a person's step, because it also drops the entries of worktrees whose disk is away.
//! - A process of root or of a system account that this user may not look at ([`crate::worktree::procs`] says why).
//! - On Windows what other processes use is not known, so every folder that asks for it stays, and a delete goes by path (`held`).
//! - A record names what a recorded folder is: a copy of a folder is noticed by the path in its record, but not when the record is older
//!   than that field.

mod guard;
mod held;
pub mod rules;

use crate::disk::record;
use crate::worktree::git::{Repo, WorkState, key, worktrees};
use crate::worktree::owners::OwnerStore;
use crate::worktree::procs;
use held::{Folder, Looked, What};
use paddock_env::winpath;
use paddock_proc::{Claim, InstanceLock};
pub use rules::Class;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

// The root-and-link guard of the CI host steps (`remove_under`): any path under an explicit root, no owner record needed.
pub use guard::{RemoveError, Rules, check_root, check_root_for, children, remove_in_mount, remove_under, strictly_under};

/// The longest the walk for nested repositories runs for one folder.
pub const WALK_LIMIT: Duration = Duration::from_secs(300);
/// The most entries that walk looks at before it refuses.
pub const WALK_ENTRIES: u64 = 20_000_000;

/// What was proved about a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proof {
    /// The folder is a linked git worktree (its `.git` is a file): it is removed through `git worktree remove`.
    pub linked_worktree: bool,
    /// The folders holding a `.git`, the folder itself included when it is one.
    pub repos: Vec<PathBuf>,
}

/// Why a question keeps a folder: a sentence for a person. Asking deletes nothing, so a question has no other answer.
pub type Reason = String;

/// Why a removal did not remove a folder. A report says "kept" for the first and "failed" for the second.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    /// Nothing of it was touched.
    Kept(Reason),
    /// It stopped part way: some of the folder may be gone.
    Partly(Partly),
}

/// What a removal that stopped part way left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Partly {
    /// The folder.
    pub dir: PathBuf,
    /// The path that stopped it.
    pub at: PathBuf,
    /// Why it did.
    pub why: Reason,
    /// The bytes still in the folder.
    pub left: u64,
    /// What happens to the rest, or what a person does.
    pub next: String,
}

impl Partly {
    /// The refusal of `at` in `dir`, with what is left measured now.
    pub fn left_in(dir: &Path, at: &Path, why: Reason, next: String) -> Partly {
        Partly {
            dir: dir.to_path_buf(),
            at: at.to_path_buf(),
            why,
            left: crate::disk::measure::folder_size(dir, Duration::from_secs(20)).bytes,
            next,
        }
    }
}

impl Refusal {
    /// The word a report's line begins with.
    pub fn word(&self) -> &'static str {
        match self {
            Refusal::Kept(_) => "keep",
            Refusal::Partly(_) => "failed",
        }
    }
}

/// The JSON rows of a report's list for the refusals it names: the ones kept, or the ones that failed part way.
pub fn refused_rows(all: &[(PathBuf, Refusal)], partly: bool) -> Vec<serde_json::Value> {
    all.iter()
        .filter(|(_, why)| matches!(why, Refusal::Partly(_)) == partly)
        .map(|(p, why)| serde_json::json!({"path": p.display().to_string(), "reason": why.to_string()}))
        .collect()
}

impl From<Reason> for Refusal {
    fn from(why: Reason) -> Refusal {
        Refusal::Kept(why)
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Refusal::Kept(why) => f.write_str(why),
            Refusal::Partly(p) => write!(
                f,
                "partly removed: {} refused ({}); {} bytes are left in {}. Next step: {}",
                p.at.display(),
                p.why,
                p.left,
                p.dir.display(),
                p.next
            ),
        }
    }
}

/// The current folders of running processes as [`crate::worktree::procs::process_folders`] answers (an error on Windows).
pub type ProcessFolders = Result<Vec<PathBuf>, String>;

/// Checks `path` against `roots`, reading the process list now.
pub fn check(path: &Path, roots: &[PathBuf]) -> Result<Proof, Reason> {
    check_with(path, roots, procs::process_folders())
}

/// [`check`] with the process list given (tests; [`remove`] reads it fresh).
pub fn check_with(path: &Path, roots: &[PathBuf], processes: ProcessFolders) -> Result<Proof, Reason> {
    check_limited(path, roots, processes, WALK_LIMIT, WALK_ENTRIES)
}

/// What a caller asks to have removed. The function, not the caller, decides what that class needs ([`rules`]); a recorded folder
/// whose record says test temp or agent scratch is judged as that, whatever the caller calls it.
pub enum Kind<'a> {
    /// A folder with an owner record.
    Recorded,
    /// The calling run's own temp folder, with the lock the run holds beside it (`None`: no lock, so nothing is removed).
    RunTmp(Option<&'a InstanceLock>),
    /// A `target` or `node_modules` of `worktree`.
    BuildOutput {
        /// The linked worktree it is in.
        worktree: &'a Path,
    },
    /// The recorded build folder `build`, or an `incremental` cache in it: what `./dev health check` takes when the disk is full.
    KeptBuild {
        /// The build folder.
        build: &'a Path,
    },
    /// An `incremental` cache of `build`, the running job's own build folder.
    OwnCache {
        /// The build folder.
        build: &'a Path,
    },
    /// An entry of the temp folder `root` that `decl` claims; a folder, a file or a link.
    TempEntry {
        /// The temp folder.
        root: &'a Path,
        /// The declared prefixes.
        decl: &'a crate::disk::temp::Decl,
    },
    /// A build folder without an owner record ([`crate::disk::orphan::ours`]).
    Orphan {
        /// The worktree whose key names it; `None`: it lies directly under a root.
        worktree: Option<&'a Path>,
    },
    /// A build folder directly in `root` that an agent left.
    AgentBuild {
        /// The folder the command lists.
        root: &'a Path,
    },
    /// A linked worktree of `repo`.
    Worktree {
        /// Its repository.
        repo: &'a Repo,
        /// What the caller has already established.
        allow: Allow,
    },
}

/// What a caller of a worktree removal has established itself.
#[derive(Debug, Clone, Default)]
pub struct Allow {
    /// The caller named it: its landing, or its own agent that drops it. Neither its lock nor its age keeps it.
    pub lock: bool,
    /// A claim does not keep it: the caller is the claimant, or checked the owner map under its lock.
    pub claim: bool,
    /// Current folders are not asked: the claimant drops its own worktree.
    pub current_folder: bool,
    /// The caller has written the worktree's "being removed" entry ([`mark_removing`]) and takes it off itself, with
    /// [`done_removing`].
    pub marked: bool,
    /// The HEAD a `--kept-in` bundle holds: its commits need not be on a remote.
    pub covered_head: Option<String>,
}

/// What is known about the processes, and the time.
pub struct Seen<'a> {
    /// Their current folders.
    pub processes: ProcessFolders,
    /// Their open files, read only for the classes that ask.
    pub open: &'a dyn Fn() -> Result<Vec<PathBuf>, String>,
    /// Seconds since the epoch.
    pub now: u64,
    /// A worktree to be counted as gone: the dry run of a drop asks about the folders of one that is still there.
    pub going: Option<&'a Path>,
    /// Called once between the questions and the removal (tests: what happens meanwhile); nothing on a machine.
    pub looked: &'a dyn Fn(),
    /// Called right before the delete, for a worktree while its removal is marked (tests); nothing on a machine.
    pub removing: &'a dyn Fn(),
}

impl Seen<'static> {
    /// `processes`, with the open files and the clock of this machine.
    pub fn with(processes: ProcessFolders) -> Self {
        Seen {
            processes,
            open: &procs::open_paths,
            now: crate::worktree::note::now_secs(),
            going: None,
            looked: &|| {},
            removing: &|| {},
        }
    }
}

/// [`check_with`] with the walk's limits given.
pub fn check_limited(path: &Path, roots: &[PathBuf], processes: ProcessFolders, limit: Duration, entries: u64) -> Result<Proof, Reason> {
    let kind = Kind::Recorded;
    judge(
        &kind,
        linked_target(&kind, path)?.as_ref(),
        path,
        roots,
        &Seen::with(processes),
        limit,
        entries,
        false,
    )
}

/// Every question of the class, and no delete: what [`remove_kind`] would answer now.
pub fn check_kind(kind: &Kind<'_>, path: &Path, roots: &[PathBuf], seen: &Seen<'_>) -> Result<Proof, Reason> {
    judge(
        kind,
        linked_target(kind, path)?.as_ref(),
        path,
        roots,
        seen,
        WALK_LIMIT,
        WALK_ENTRIES,
        false,
    )
}

/// A linked worktree a removal is about, with what the caller established.
struct Linked {
    repo: Repo,
    allow: Allow,
}

/// The linked worktree at `path`, when the removal is about one. The caller says so ([`Kind::Worktree`]), or a recorded folder has a
/// `.git` file: that one is asked the same questions ([`worktree_questions`]) and removed the same way, whatever its record calls it.
/// Whether git lists it is the first of those questions.
fn linked_target(kind: &Kind<'_>, path: &Path) -> Result<Option<Linked>, Reason> {
    match kind {
        Kind::Worktree { repo, allow } => Ok(Some(Linked {
            repo: (*repo).clone(),
            allow: allow.clone(),
        })),
        Kind::Recorded if has_git_file(path) => {
            let repo = Repo::discover(path).map_err(|e| git_fail(path, "a repository it belongs to", e))?;
            Ok(Some(Linked {
                repo,
                allow: Allow::default(),
            }))
        }
        _ => Ok(None),
    }
}

fn has_git_file(dir: &Path) -> bool {
    std::fs::symlink_metadata(dir.join(".git")).is_ok_and(|m| m.is_file())
}

/// The class a folder's record gives it, when the record is about this folder: a copy carries it along, and what it says of the
/// original says nothing about the copy. A worktree is git's to name, not the record's.
fn class_of_record(path: &Path) -> Result<Class, Reason> {
    use crate::kept_folders::{SCRATCH_CONTAINER, SCRATCH_OWNER, TEST_TMP_CONTAINER, TEST_TMP_OWNER};
    let copied = |from: &str| {
        Err(format!(
            "its owner record is about {from}: the folder was copied or moved here, so what it holds is not known; delete it by hand when \
             nobody needs it"
        ))
    };
    let within = |container: &str| path.parent().and_then(Path::file_name) == Some(std::ffi::OsStr::new(container));
    match record::read(path) {
        Ok(Some(r)) if r.kind != record::Kind::Worktree && r.stands_elsewhere(path).is_some() => {
            copied(r.stands_elsewhere(path).unwrap_or(""))
        }
        Ok(Some(r)) if r.owner == SCRATCH_OWNER && within(SCRATCH_CONTAINER) => Ok(Class::Scratch),
        Ok(Some(r)) if r.owner == TEST_TMP_OWNER && within(TEST_TMP_CONTAINER) => Ok(Class::TestTmp),
        // A record from before they named their folder.
        Ok(Some(r)) if crate::kept_folders::declared_scratch(&r.owner) => copied("a folder of `tt` or `scratch`"),
        Ok(Some(_)) => Ok(Class::Recorded),
        Ok(None) => Err("it has no owner record".into()),
        Err(e) => Err(format!("its owner record is unreadable ({e})")),
    }
}

#[allow(clippy::too_many_arguments)]
fn judge(
    kind: &Kind<'_>,
    linked: Option<&Linked>,
    path: &Path,
    roots: &[PathBuf],
    seen: &Seen<'_>,
    limit: Duration,
    entries: u64,
    lane_taken: bool,
) -> Result<Proof, Reason> {
    // Ours.
    let mut min_age = Duration::ZERO;
    let mut fixture = false;
    let (class, real) = match kind {
        Kind::TempEntry { root, decl } => {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let prefix = decl.claim(name).ok_or("no declared prefix claims its name")?;
            fixture = prefix.is_fixture(name);
            min_age = Duration::from_secs(prefix.min_age_hours.saturating_mul(3600));
            (Class::TempEntry, listed_in(root, path)?)
        }
        Kind::AgentBuild { root } => (Class::AgentBuild, listed_in(root, path)?),
        Kind::Recorded => {
            let real = under_root(path, roots, home_dir().as_deref())?;
            let class = class_of_record(path)?;
            if linked.is_none() && record::read(path).is_ok_and(|r| r.is_some_and(|r| r.kind == record::Kind::Worktree)) {
                return Err(NOT_LISTED.into());
            }
            if let Some(l) = linked {
                worktree_questions(path, l, seen, rules::rule(Class::Worktree))?;
            }
            // A folder that is scratch by declaration is asked its own row as well.
            (
                if linked.is_some() && class == Class::Recorded {
                    Class::Worktree
                } else {
                    class
                },
                real,
            )
        }
        Kind::Orphan { worktree } => {
            let real = under_root(path, roots, home_dir().as_deref())?;
            crate::disk::orphan::ours(path, roots, *worktree)?;
            (Class::Orphan, real)
        }
        Kind::RunTmp(_) => {
            // No home here: the roots are the worktree's own folder, and a test's HOME lies inside a run's folder below it.
            let real = under_root(path, roots, None)?;
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let below_tt = path.parent().and_then(Path::parent).and_then(Path::file_name)
                == Some(std::ffi::OsStr::new(crate::kept_folders::TEST_TMP_CONTAINER));
            if !crate::kept_folders::is_run_name(name) || !below_tt {
                return Err("it is not a run's temp folder".into());
            }
            (Class::RunTmp, real)
        }
        Kind::BuildOutput { worktree } => {
            let real = under_root(path, std::slice::from_ref(&worktree.to_path_buf()), home_dir().as_deref())?;
            crate::disk::idle::ours(worktree, path)?;
            (Class::BuildOutput, real)
        }
        Kind::KeptBuild { build } => (Class::KeptBuild, kept_build(build, path, roots)?),
        Kind::OwnCache { build } if *build == path => return Err("the job's own folder is never removed whole".into()),
        Kind::OwnCache { build } => (Class::OwnCache, kept_build(build, path, roots)?),
        Kind::Worktree { .. } => {
            let real = winpath::real_verbatim(path).map_err(|e| format!("its real path cannot be resolved ({e})"))?;
            let l = linked.ok_or("it is not a linked worktree")?;
            worktree_questions(path, l, seen, rules::rule(Class::Worktree))?;
            (Class::Worktree, real)
        }
    };
    let rule = rules::rule(class);
    let linked_worktree = has_git_file(&real);
    // The worktree's own questions are asked above, with what the caller established.
    if class == Class::Worktree && rule.repositories {
        let mut repos = find_repos(&real, limit, entries)?;
        for r in repos.iter().filter(|r| **r != real) {
            repo_proof(r, &real, seen)?;
        }
        repos.retain(|r| *r != real);
        repos.insert(0, real);
        return Ok(Proof { linked_worktree, repos });
    }
    // A cache is in use when anything uses its build folder.
    let whole = match kind {
        Kind::KeptBuild { build } => winpath::real_verbatim(build).map_err(|e| format!("its real path cannot be resolved ({e})"))?,
        _ => real.clone(),
    };
    // Age.
    if let Some(age) = rule.age.map(|a| a.max(min_age)) {
        let young = match kind {
            Kind::BuildOutput { worktree } => {
                let since = seen.now.saturating_sub(age.as_secs());
                rules::last_sign(worktree, since + 1)? > since
            }
            _ if class == Class::TestTmp && worktree_is_gone(path, seen.going) => false,
            _ => {
                let used = record::read(&whole).ok().flatten().map_or(0, |r| r.last_used);
                used > seen.now.saturating_sub(age.as_secs()) || !rules::untouched_for(&whole, age, seen.now)?
            }
        };
        if young {
            let mut why = format!("it was written in the last {}", span(age));
            if class == Class::Orphan {
                why.push_str("; a clean takes it once nothing in it was written for that long");
            }
            return Err(why);
        }
    }
    // Holder.
    if rule.holder {
        match kind {
            Kind::RunTmp(lock) => {
                if lock.is_none() {
                    return Err("the run holds no lock on it, so whether the run ended is not known".into());
                }
            }
            Kind::BuildOutput { worktree } => crate::disk::idle::holder(worktree, &seen.processes, lane_taken)?,
            Kind::KeptBuild { build } => serves_nobody(build, &seen.processes)?,
            // Cargo's locks, which the removal holds.
            Kind::OwnCache { .. } => {}
            _ => no_live_run(&real)?,
        }
    }
    // Processes.
    let inside = |folders: &[PathBuf]| procs::any_inside(folders, path) || procs::any_inside(folders, &whole);
    if rule.current_folder {
        let folders = seen
            .processes
            .as_ref()
            .map_err(|e| format!("the process list cannot be read ({e}), so whether something uses it is not known"))?;
        // For a build output, a process anywhere in its worktree may be about to use it.
        let in_worktree = matches!(kind, Kind::BuildOutput { worktree } if procs::any_inside(folders, worktree));
        if inside(folders) || in_worktree {
            return Err("a process has its current folder inside".into());
        }
    }
    if rule.open_files {
        let open = (seen.open)()
            .map_err(|e| format!("the processes' open files cannot be read ({e}), so whether something uses it is not known"))?;
        let top = match kind {
            Kind::BuildOutput { worktree } => winpath::real(worktree).unwrap_or_else(|_| worktree.to_path_buf()),
            _ => whole.clone(),
        };
        if open.iter().any(|p| p.starts_with(&top) || p.starts_with(path)) {
            return Err("a process has a folder or file inside".into());
        }
    }
    // Repositories inside. Removing a link removes nothing it points at.
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("it cannot be read ({e})"))?;
    let repos = if rule.repositories && !fixture && meta.is_dir() {
        find_repos(&real, limit, entries)?
    } else {
        Vec::new()
    };
    for r in &repos {
        repo_proof(r, &real, seen)?;
    }
    Ok(Proof { linked_worktree, repos })
}

fn span(age: Duration) -> String {
    let hours = age.as_secs() / 3600;
    if hours < 72 {
        format!("{hours} hours")
    } else {
        format!("{} days", hours / 24)
    }
}

/// The real path of `path` when it lies directly in `root`: a link keeps its own path, so nothing behind it is looked at.
fn listed_in(root: &Path, path: &Path) -> Result<PathBuf, Reason> {
    if path.parent() != Some(root) {
        return Err("it is not directly in the folder that was listed".into());
    }
    let meta = path.symlink_metadata().map_err(|e| format!("it cannot be read ({e})"))?;
    if meta.file_type().is_symlink() {
        return Ok(path.to_path_buf());
    }
    winpath::real_verbatim(path).map_err(|e| format!("its real path cannot be resolved ({e})"))
}

/// The real path of `path` when it is the build folder `build` with its record, or an `incremental` cache in it.
fn kept_build(build: &Path, path: &Path, roots: &[PathBuf]) -> Result<PathBuf, Reason> {
    let real = under_root(build, roots, home_dir().as_deref())?;
    if path == build {
        return match record::read(build).map_err(|e| format!("its owner record is unreadable ({e})"))? {
            Some(r) if r.kind == record::Kind::Build && class_of_record(build)? == Class::Recorded => Ok(real),
            Some(_) => Err("its owner record is not a build folder's".into()),
            None => Err("it has no owner record".into()),
        };
    }
    if !crate::ci_host::prune::incremental_folders(build).iter().any(|f| f == path) {
        return Err("it is no `incremental` cache of its build folder".into());
    }
    under_root(path, std::slice::from_ref(&build.to_path_buf()), home_dir().as_deref())
}

/// Refuses while the worktree a build folder serves is held, or may be: one that is not there and not known to be gone counts as held.
fn serves_nobody(build: &Path, processes: &ProcessFolders) -> Result<(), Reason> {
    use crate::worktree::expiry::{Place, place};
    let rec = record::read(build).map_err(|e| format!("its owner record is unreadable ({e})"))?;
    let Some(rec) = rec.filter(|r| !r.link.is_empty()) else {
        return Ok(());
    };
    let worktree = Path::new(&rec.link);
    let serves = |why: String| format!("it serves the worktree {}: {why}", worktree.display());
    match place(worktree) {
        Place::Gone => Ok(()),
        Place::Unknown(why) => Err(serves(why)),
        Place::There => crate::disk::idle::holder(worktree, processes, false).map_err(serves),
    }
}

/// Whether the folder's record names a worktree that is no longer there, or is the one `going`.
fn worktree_is_gone(path: &Path, going: Option<&Path>) -> bool {
    let gone = |link: &Path| going.is_some_and(|g| key(g) == key(link)) || crate::worktree::expiry::is_gone(link);
    record::read(path)
        .ok()
        .flatten()
        .is_some_and(|r| !r.link.is_empty() && gone(Path::new(&r.link)))
}

/// Refuses while a run holds a lock file directly in `dir` (`<run>.lock` of [`crate::kept_folders::RunTmp`]).
fn no_live_run(dir: &Path) -> Result<(), Reason> {
    let entries = std::fs::read_dir(dir).map_err(|e| format!("{} cannot be read ({e})", dir.display()))?;
    for e in entries {
        let p = e.map_err(|e| format!("{} cannot be listed ({e})", dir.display()))?.path();
        if p.extension().is_some_and(|x| x == "lock") && p.is_file() {
            match InstanceLock::claim(&p) {
                Ok(Claim::Held) => return Err("a run holds its temp folder inside".into()),
                Ok(_) => {}
                Err(e) => return Err(format!("whether a run holds {} is not known ({e})", p.display())),
            }
        }
    }
    Ok(())
}

/// The questions about a linked worktree itself, the same whoever asks: listed, linked, not held, no process inside, nothing unsaved.
fn worktree_questions(path: &Path, linked: &Linked, seen: &Seen<'_>, rule: rules::Rule) -> Result<(), Reason> {
    let Linked { repo, allow } = linked;
    let me = key(path);
    let list = worktrees(repo).map_err(|e| format!("its repository's worktrees cannot be listed ({e})"))?;
    let at = list
        .iter()
        .position(|w| key(Path::new(&w.path)) == me)
        .ok_or("git does not list it as a worktree")?;
    if at == 0 || !has_git_file(path) {
        return Err("it is not a linked worktree".into());
    }
    let entry = &list[at];
    if rule.holder && !allow.lock && crate::kept_folders::lanes::is_landing(path, entry.locked.as_deref()) {
        return Err(LANDING.into());
    }
    let life = crate::worktree::expiry::lock_life(entry, seen.now).filter(|_| rule.holder);
    let released = life.is_some_and(|l| l.releasable());
    if let Some(l) = life.filter(|l| !allow.lock && !l.releasable()) {
        return Err(format!("it is locked and {}", l.describe()));
    }
    // A released lock releases the claim of the same gone owner.
    if rule.holder {
        let owners = OwnerStore::open(&repo.common_dir)
            .read()
            .map_err(|e| format!("the owner map cannot be read ({e})"))?;
        if !allow.marked {
            not_being_removed(&owners, &me)?;
        }
        if !allow.claim && !released && owners.get(&me).is_some() {
            return Err("an agent has claimed it".into());
        }
    }
    if rule.current_folder && !allow.current_folder {
        let folders = seen
            .processes
            .as_ref()
            .map_err(|e| format!("the process list cannot be read ({e}), so whether something uses it is not known"))?;
        if procs::any_inside(folders, path) {
            return Err("a process has its current folder inside".into());
        }
    }
    if rule.repositories {
        let mut state = WorkState::of(path)
            .map_err(|e| format!("git could not say whether it holds unsaved work ({}: {})", e.args, e.stderr.trim()))?;
        if allow.covered_head.as_deref() == Some(entry.head.as_str()) {
            state.unpushed = 0;
        }
        if let Some(why) = state.holds() {
            return Err(why);
        }
    }
    // The walk comes last, and only where nothing else says that nobody wants the worktree any more. Whether it is merged and not known
    // is not merged: it waits.
    if let Some(age) = rule.age.filter(|_| !allow.lock && !released)
        && !WorkState::merged(path).unwrap_or(false)
    {
        let since = seen.now.saturating_sub(age.as_secs());
        if rules::last_sign(path, since + 1)? > since {
            return Err(format!("it was written in the last {}", span(age)));
        }
    }
    Ok(())
}

/// The home folder as the environment names it, when it does.
fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

/// The real path of `path`, when it is a real folder strictly below a root and no part of it is a symlink.
fn under_root(path: &Path, roots: &[PathBuf], home: Option<&Path>) -> Result<PathBuf, Reason> {
    let meta = path.symlink_metadata().map_err(|e| format!("it cannot be read ({e})"))?;
    if meta.file_type().is_symlink() {
        return Err("it is a symlink".into());
    }
    if !meta.is_dir() {
        return Err("it is not a folder".into());
    }
    // Both sides of every comparison below are `real_verbatim`: the same spelling, whatever the prefix.
    let real = winpath::real_verbatim(path).map_err(|e| format!("its real path cannot be resolved ({e})"))?;
    let parent_real = path
        .parent()
        .and_then(|p| winpath::real_verbatim(p).ok())
        .ok_or_else(|| "its parent cannot be resolved".to_string())?;
    if real.parent() != Some(parent_real.as_path()) || real.file_name() != path.file_name() {
        return Err("its path goes through a symlink".into());
    }
    // The home folder in the same spelling as the roots (a link in it must not hide it).
    let home_real = home.and_then(|h| winpath::real_verbatim(h).ok());
    let home = home_real.as_deref().or(home);
    let allowed = roots
        .iter()
        .filter_map(|r| winpath::real_verbatim(r).ok())
        // The same root and containment rules as `remove_under`: a root that is a drive root, a top-level folder or the home folder
        // (or above it) allows nothing, and names and drive letters compare without case where the file system does.
        .filter(|r| check_root(r, home).is_ok())
        .any(|r| strictly_under(&r, &real, Rules::host()) == Ok(true));
    if !allowed {
        return Err("it is not strictly below an allowed root".into());
    }
    Ok(real)
}

/// Every folder at or below `dir` that holds a `.git` entry. Symlinks are not followed and `.git` folders are not entered. A repository
/// without a working copy (`git clone --bare`) is a refusal, and so is a walk that runs out of time or entries.
fn find_repos(dir: &Path, limit: Duration, max_entries: u64) -> Result<Vec<PathBuf>, Reason> {
    let deadline = Instant::now() + limit;
    let mut seen = 0u64;
    let mut repos = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let entries = std::fs::read_dir(&d).map_err(|e| format!("{} cannot be read ({e})", d.display()))?;
        // The three names git asks for in a git folder.
        let mut bare = 0u8;
        for entry in entries {
            let entry = entry.map_err(|e| format!("{} cannot be listed ({e})", d.display()))?;
            seen += 1;
            if seen > max_entries || (seen.is_multiple_of(512) && Instant::now() >= deadline) {
                return Err("looking for git repositories inside took too long, so none can be ruled out".into());
            }
            let p = entry.path();
            let name = entry.file_name();
            if name == ".git" {
                repos.push(d.clone());
                continue;
            }
            bare += u8::from(name == "HEAD" || name == "objects" || name == "refs");
            if bare == 3 {
                return Err(format!(
                    "{}: it looks like a repository without a working copy, and nothing says that its commits are anywhere else",
                    d.display()
                ));
            }
            let kind = entry.file_type().map_err(|e| format!("{} cannot be read ({e})", p.display()))?;
            if kind.is_dir() {
                stack.push(p);
            }
        }
    }
    repos.sort();
    Ok(repos)
}

fn git_fail(repo: &Path, what: &str, e: impl std::fmt::Display) -> Reason {
    format!("git could not say whether {} has {what} ({e})", repo.display())
}

/// The proof for one repository or worktree inside a folder that goes. A repository of its own holds nothing of its own anywhere: no
/// file, no stash, no commit that is on no remote, and no worktree that stands outside the folder. A linked worktree is asked what
/// every linked worktree is asked, and any lock keeps it, one whose owner is gone too.
fn repo_proof(repo_dir: &Path, top: &Path, seen: &Seen<'_>) -> Result<(), Reason> {
    let named = |m: String| {
        if repo_dir == top {
            m
        } else {
            format!("{}: {m}", repo_dir.display())
        }
    };
    let repo = Repo::discover(repo_dir).map_err(|e| git_fail(repo_dir, "a repository", e))?;
    if !crate::worktree::git::is_top_of_its_checkout(repo_dir).map_err(|e| git_fail(repo_dir, "a working copy", e))? {
        return Err(named("its git folder is damaged: git answers for another folder there".into()));
    }
    let list = worktrees(&repo).map_err(|e| git_fail(repo_dir, "worktrees", e))?;
    let me = key(repo_dir);
    let at = list.iter().position(|w| key(Path::new(&w.path)) == me);
    if let Some(entry) = at.filter(|at| *at > 0).map(|at| &list[at]) {
        if entry.locked.is_some() {
            return Err(named("it is a locked worktree".into()));
        }
        let linked = Linked {
            repo,
            // Whether a process is inside was asked of the whole folder.
            allow: Allow {
                current_folder: true,
                ..Allow::default()
            },
        };
        return worktree_questions(repo_dir, &linked, seen, rules::rule(Class::Worktree)).map_err(named);
    }
    if at.is_none() && has_git_file(repo_dir) {
        return Err(named("git does not list it as a worktree".into()));
    }
    let inside = key(top);
    let inside_it = |at: &Path| crate::worktree::git::is_under(&key(at), &inside);
    // One that is not there may be on a disk that is away: its files need this repository when the disk is back.
    if let Some(away) = list.iter().skip(1).find(|w| !inside_it(Path::new(&w.path))) {
        return Err(named(format!(
            "its worktree {} needs it (when that one is deleted, `git worktree prune` there says so)",
            away.path
        )));
    }
    let state = WorkState::of(repo_dir).map_err(|e| git_fail(repo_dir, "unsaved work", e))?;
    if let Some(remote) = state.local_remotes.iter().find(|r| inside_it(r)) {
        return Err(named(format!(
            "its remote {} goes with it, so what is pushed there is not kept",
            remote.display()
        )));
    }
    state.holds().map_or(Ok(()), |why| Err(named(why)))
}

/// Why a folder with a worktree's record that is no worktree is kept.
pub const NOT_LISTED: &str = "its record says it is a worktree and git lists none there: a removal that stopped part way leaves one. Look \
                              whether it holds something you need, then delete the folder";

/// Why a landing's checkout is kept: `worktree drop` takes one, and `clean --landed` when the landing names it.
pub(crate) const LANDING: &str = "a landing slot or checkout is kept by design";

/// What [`remove`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removed {
    /// The folder.
    pub path: PathBuf,
    /// What was proved.
    pub proof: Proof,
}

/// The lane or landing slot lock held over a removal; keep it while anything else of the worktree is removed.
pub type LaneHeld = Option<crate::worktree::pool::Removed>;

/// Who holds a worktree: its lock note and its claim.
#[derive(PartialEq, Eq)]
struct Standing {
    lock: Option<String>,
    claim: Option<crate::worktree::owners::Entry>,
}

fn standing(repo: &Repo, k: &str, map: &crate::worktree::owners::OwnerMap) -> Result<Standing, Reason> {
    let list = worktrees(repo).map_err(|e| format!("its repository's worktrees cannot be listed ({e})"))?;
    Ok(Standing {
        lock: list.into_iter().find(|w| key(Path::new(&w.path)) == k).and_then(|w| w.locked),
        claim: map.get(k).cloned(),
    })
}

/// The standing of the worktree a removal of `path` depends on, when it has one. A map that cannot be read gives none: the
/// questions say so.
fn holders_to_recheck(kind: &Kind<'_>, linked: Option<&Linked>, path: &Path) -> Result<Option<Standing>, Reason> {
    let (repo, dir) = match (kind, linked) {
        (_, Some(l)) => (l.repo.clone(), path),
        (Kind::BuildOutput { worktree }, _) => match Repo::discover(worktree) {
            Ok(r) => (r, *worktree),
            Err(_) => return Ok(None),
        },
        _ => return Ok(None),
    };
    let Ok(map) = OwnerStore::open(&repo.common_dir).read() else {
        return Ok(None);
    };
    standing(&repo, &key(dir), &map).map(Some)
}

/// Runs `act` under the owner map's lock, when the worktree `k` still stands as `before`: a lock or claim written while the removal
/// looked keeps it.
fn unchanged<T>(
    repo: &Repo,
    k: &str,
    before: Option<&Standing>,
    act: impl FnOnce(&mut crate::worktree::owners::OwnerMap, Standing) -> Result<T, Reason>,
) -> Result<T, Reason> {
    OwnerStore::open(&repo.common_dir)
        .update_as("remove", |map| {
            let now = standing(repo, k, map)?;
            if before != Some(&now) {
                return Err("its lock or its claim changed while it was looked at".to_string());
            }
            act(map, now)
        })
        .map_err(|e| format!("the owner map cannot be locked ({e})"))?
}

/// Refuses while another process removes the worktree `k`.
pub(crate) fn not_being_removed(map: &crate::worktree::owners::OwnerMap, k: &str) -> Result<(), Reason> {
    match map.removal_of(k) {
        Some(by) => Err(format!("it is being removed by pid {}", by.pid())),
        None => Ok(()),
    }
}

/// Writes into `map` that this process removes the worktree `k`, so the map's lock need not be held over git. Refused while another
/// process does.
pub(crate) fn mark_removing(map: &mut crate::worktree::owners::OwnerMap, k: &str) -> Result<(), Reason> {
    let me = paddock_proc::ProcessId::of(std::process::id()).ok_or("this process's start time cannot be read")?;
    not_being_removed(map, k)?;
    map.begin_removal(k, me);
    Ok(())
}

/// [`unchanged`] for a removal through git, which takes long: under the map's lock the worktree is marked as being removed, the
/// lock is let go for `act`, and the entry is taken off again, with the owner's when `act` removed the worktree.
fn remove_marked<T>(
    repo: &Repo,
    k: &str,
    before: Option<&Standing>,
    act: impl FnOnce(&Standing) -> Result<T, Refusal>,
) -> Result<T, Refusal> {
    let now = unchanged(repo, k, before, |map, now| mark_removing(map, k).map(|()| now))?;
    let done = act(&now);
    if let Some(warning) = done_removing(&repo.common_dir, k, done.is_ok()) {
        eprintln!("{warning}");
    }
    done
}

/// Removes `path` if, and only if, [`check`] passes now.
pub fn remove(path: &Path, roots: &[PathBuf]) -> Result<Removed, Refusal> {
    remove_with(path, roots, procs::process_folders())
}

/// [`remove`] with the process list given.
pub fn remove_with(path: &Path, roots: &[PathBuf], processes: ProcessFolders) -> Result<Removed, Refusal> {
    remove_kind(&Kind::Recorded, path, roots, &Seen::with(processes)).map(|(r, _)| r)
}

/// The one removal of a folder that may hold work (the module's text): every question of its class, asked now, then the delete. A
/// linked worktree goes through `git worktree remove` (no force) and leaves the owner map; anything else through the folder that was
/// opened before the questions (`held.rs`), so what is put in its place meanwhile stays.
pub fn remove_kind(kind: &Kind<'_>, path: &Path, roots: &[PathBuf], seen: &Seen<'_>) -> Result<(Removed, LaneHeld), Refusal> {
    // The lane is taken before the questions, so no run starts between the answer and the delete.
    let _build_lane = match kind {
        Kind::BuildOutput { worktree } => Some(crate::disk::idle::hold_for_removal(worktree)?),
        _ => None,
    };
    let _builds = match kind {
        Kind::KeptBuild { build } | Kind::OwnCache { build } => {
            crate::env_health::folders::hold_locks(build).map_err(|lock| format!("{} is held by a build", lock.display()))?
        }
        _ => Vec::new(),
    };
    // The lock and the claim as they are before the questions; a walk takes seconds, so both are read again after it.
    let linked = linked_target(kind, path)?;
    let held = holders_to_recheck(kind, linked.as_ref(), path)?;
    let lane_taken = matches!(_build_lane, Some(crate::kept_folders::lanes::Hold::Taken(_)));
    let looked_at = Looked::at(path);
    let proof = judge(kind, linked.as_ref(), path, roots, seen, WALK_LIMIT, WALK_ENTRIES, lane_taken)?;
    let mut looked_at = looked_at.map_err(|e| format!("it cannot be opened ({e})"))?;
    (seen.looked)();
    looked_at.still_there()?;
    if let Some(l) = linked {
        let lane = remove_linked(&l, &key(path), held.as_ref(), seen)?;
        let removed = Removed {
            path: path.to_path_buf(),
            proof,
        };
        return Ok((removed, Some(lane)));
    }
    match kind {
        // A direct child of the listed folder (asked above); a link goes as a link.
        Kind::TempEntry { .. } | Kind::AgentBuild { .. } => {
            (seen.removing)();
            match looked_at.folder() {
                Some(folder) => delete_folder(&looked_at, folder, false, None)?,
                None => std::fs::remove_file(path).map_err(|e| format!("it could not be removed: {e}"))?,
            }
        }
        _ => {
            // A build output's delete is long, so the map's lock is not held over it: asked again right before.
            if let Kind::BuildOutput { worktree } = kind {
                let repo = Repo::discover(worktree).map_err(|e| format!("its repository cannot be read ({e})"))?;
                unchanged(&repo, &key(worktree), held.as_ref(), |_, _| Ok(()))?;
            }
            // Decided before anything is deleted: it is read from the owner record.
            let scratch = match kind {
                Kind::RunTmp(_) => true,
                Kind::Recorded => class_of_record(path).is_ok_and(|c| matches!(c, Class::Scratch | Class::TestTmp)),
                _ => false,
            };
            // Our own delete is no use of the worktree: the folder that held the output keeps its time, so the next output of the
            // same idle worktree is still judged by what others wrote.
            let held_in = match kind {
                Kind::BuildOutput { .. } | Kind::KeptBuild { .. } | Kind::OwnCache { .. } => {
                    path.parent().and_then(|p| Some((p, p.metadata().ok()?.modified().ok()?)))
                }
                _ => None,
            };
            let mark = match kind {
                Kind::Orphan { .. } => crate::disk::orphan::marker(path),
                _ => None,
            };
            // A build that starts the moment cargo's locks are deleted finds no folder, not half of one.
            let aside = matches!(kind, Kind::KeptBuild { build } if *build == path).then(|| aside_path(path));
            if let Some(aside) = &aside {
                looked_at.set_aside(aside)?;
            }
            let folder = looked_at.folder().ok_or_else(|| "it is not a folder".to_string())?;
            (seen.removing)();
            let mut gone = delete_folder(&looked_at, folder, scratch, mark.as_deref());
            if let (Some(aside), Err(Refusal::Kept(why))) = (&aside, &mut gone)
                && let Err(e) = std::fs::rename(aside, path)
            {
                why.push_str(&format!("; it is at {} now and could not be put back ({e})", aside.display()));
            }
            if let (Kind::Orphan { .. }, Err(Refusal::Partly(p))) = (kind, &mut gone) {
                p.next.push_str(if crate::disk::orphan::swept(path, roots) {
                    "; its build mark remains, so a clean takes it once it is 7 days old again"
                } else {
                    "; no clean looks for it there, so delete it by hand"
                });
            }
            if let Some((parent, was)) = held_in
                && let Err(e) = paddock_env::file_time::set_modified(parent, was)
            {
                eprintln!(
                    "note: {} could not get its time back ({e}); its worktree counts as used now",
                    parent.display()
                );
            }
            gone?;
        }
    }
    let removed = Removed {
        path: path.to_path_buf(),
        proof,
    };
    Ok((removed, None))
}

/// The one way a linked worktree goes: through git, with its "being removed" entry in the owner map over the whole call.
fn remove_linked(l: &Linked, k: &str, before: Option<&Standing>, seen: &Seen<'_>) -> Result<crate::worktree::pool::Removed, Refusal> {
    let act = |now: &Standing| {
        (seen.removing)();
        remove_through_git(&l.repo, k, now.lock.as_deref())
    };
    if !l.allow.marked {
        return remove_marked(&l.repo, k, before, act);
    }
    let map = OwnerStore::open(&l.repo.common_dir)
        .read()
        .map_err(|e| format!("the owner map cannot be read ({e})"))?;
    act(&standing(&l.repo, k, &map)?)
}

/// [`crate::worktree::pool::remove`]. What it leaves half done git no longer lists, and git may have deleted the owner record with the
/// rest: the record goes back, so the next `disk clean` finds the folder and names it. It is a worktree's record, which lets nothing
/// remove the folder ([`judge`] refuses one that git does not list).
fn remove_through_git(repo: &Repo, k: &str, locked: Option<&str>) -> Result<crate::worktree::pool::Removed, Refusal> {
    let dir = Path::new(k);
    let record = record::read(dir);
    let done = crate::worktree::pool::remove(repo, k, locked);
    if matches!(done, Err(Refusal::Partly(_))) && !record::path_of(dir).exists() {
        let record = record.ok().flatten().unwrap_or_else(|| {
            let mut r = record::Record::new(record::Kind::Worktree, "dev:partly-removed");
            r.repo = repo.common_dir.display().to_string();
            r
        });
        if let Err(e) = record::write(dir, &record) {
            eprintln!("::warning::{k} is partly removed and its owner record could not be written back ({e}); no clean will name it");
        }
    }
    done
}

/// The files that say what a folder is: its owner record and cargo's marks. They go last, so a removal that stops, or is killed,
/// leaves a folder the next clean still knows. A folder without a record is known by one mark only, which may be a `node_modules` or
/// lie one folder down ([`crate::disk::orphan::marker`]): that one goes last as well.
const PROOFS: [&str; 3] = [record::FILE, "CACHEDIR.TAG", ".rustc_info.json"];

/// Deletes the folder that was looked at, the one deleting code for a folder that is no worktree. A `scratch` folder that denies it is
/// unlocked and tried once more. A failure names the path that refused and what is left.
fn delete_folder(looked: &Looked, folder: &Folder, scratch: bool, mark: Option<&Path>) -> Result<(), Refusal> {
    let dir = folder.path.as_path();
    let mut done = delete_once(folder, mark).and_then(|taken| remove_the_folder(looked, folder, taken));
    if done.is_err() && scratch && looked.still_there().is_ok() {
        unlock(dir);
        done = delete_once(folder, mark).and_then(|taken| remove_the_folder(looked, folder, taken));
    }
    done.map_err(|(at, e)| {
        if let Err(why) = looked.still_there() {
            return Refusal::Partly(Partly {
                dir: dir.to_path_buf(),
                at,
                why: format!("{why}; what was in the folder before is deleted, and what stands there now was not touched"),
                left: 0,
                next: "look at what stands there now; the next clean asks about it as it is".into(),
            });
        }
        if at == dir && std::fs::read_dir(dir).is_err() {
            return Refusal::Kept(format!("it cannot be read ({e})"));
        }
        let again = if record::path_of(dir).is_file() {
            "; its owner record remains, so a later clean takes it again"
        } else {
            ""
        };
        let next = format!("lift what denies the path (`ls -le` shows an access list, `chmod -N` and `chmod u+w` lift it){again}");
        Refusal::Partly(Partly::left_in(dir, &at, e.to_string(), next))
    })
}

/// A path that refused, and why.
type Denied = (PathBuf, std::io::Error);

/// What says what the folder is, as it was taken out: a file's bytes, or `None` for a folder.
type Taken = Vec<(PathBuf, Option<Vec<u8>>)>;

fn at(p: &Path) -> impl FnOnce(std::io::Error) -> Denied {
    let p = p.to_path_buf();
    move |e| (p, e)
}

/// One try at what is in the folder: everything but the proofs, then the proofs.
fn delete_once(folder: &Folder, mark: Option<&Path>) -> Result<Taken, Denied> {
    let dir = folder.path.as_path();
    // In the order they go: the record is the last of them.
    let mut last: Vec<PathBuf> = Vec::new();
    for p in mark.into_iter().flat_map(Path::ancestors).take_while(|p| *p != dir) {
        last.push(p.to_path_buf());
    }
    last.extend(PROOFS.iter().rev().map(|p| dir.join(p)).filter(|p| mark != Some(p)));
    let mut first = None;
    clear(folder, &last, &mut first).map_err(at(dir))?;
    if let Some(refused) = first {
        return Err(refused);
    }
    let mut taken = Vec::new();
    match last.iter().try_for_each(|p| take(folder, p, &mut taken)) {
        Ok(()) => Ok(taken),
        Err(e) => {
            put_back(folder, &taken);
            Err(e)
        }
    }
}

/// Removes the emptied folder itself, when it still stands at its path. When it stays, what says what it is goes back.
fn remove_the_folder(looked: &Looked, folder: &Folder, taken: Taken) -> Result<(), Denied> {
    let dir = folder.path.as_path();
    let done = looked
        .still_there()
        .map_err(std::io::Error::other)
        // A folder that is not empty and a link are refused, so nothing else goes here.
        .and_then(|()| std::fs::remove_dir(dir));
    if done.is_err() {
        put_back(folder, &taken);
    }
    done.map_err(at(dir))
}

fn put_back(folder: &Folder, taken: &Taken) {
    for (p, bytes) in taken.iter().rev() {
        let back = holder_of(folder, p).and_then(|(holder, name)| match bytes {
            Some(bytes) => holder.get(folder).write(&name, bytes),
            None => holder.get(folder).make(&name),
        });
        if let Err(e) = back {
            eprintln!(
                "::warning::{} could not be written back ({e}); remove the folder by hand",
                p.display()
            );
        }
    }
}

/// The open folder that holds a path.
enum Holder {
    /// The folder of the removal itself.
    Top,
    Below(Folder),
}

impl Holder {
    fn get<'a>(&'a self, top: &'a Folder) -> &'a Folder {
        match self {
            Holder::Top => top,
            Holder::Below(f) => f,
        }
    }
}

/// The open folder that holds `path`, reached from `top` name by name, and the last name.
fn holder_of(top: &Folder, path: &Path) -> std::io::Result<(Holder, std::ffi::OsString)> {
    let below = path.strip_prefix(&top.path).map_err(std::io::Error::other)?;
    let name = below.file_name().ok_or_else(|| std::io::Error::other("it is the folder itself"))?;
    let mut holder = Holder::Top;
    for part in below.parent().into_iter().flat_map(Path::iter) {
        holder = Holder::Below(holder.get(top).child(part)?);
    }
    Ok((holder, name.to_os_string()))
}

/// Deletes everything in `folder` that lets itself be deleted, and leaves the `spared` paths and the folders they are in; a spared folder
/// is emptied, as it says as much without its contents. `first` is the first path that refused. Links go as links.
fn clear(folder: &Folder, spared: &[PathBuf], first: &mut Option<Denied>) -> std::io::Result<()> {
    for (name, what) in folder.entries()? {
        let path = folder.path.join(&name);
        let spare = spared.contains(&path);
        let emptied = match what {
            What::Folder => folder.child(&name).and_then(|sub| clear(&sub, spared, first)),
            _ => Ok(()),
        };
        // What a folder still holds has been named already; its own refusal says less.
        let gone = emptied.and_then(|()| if spare { Ok(()) } else { folder.remove(&name, what) });
        match gone {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                first.get_or_insert((path, e));
            }
            _ => {}
        }
    }
    Ok(())
}

/// Removes one proof, when it is there, and notes in `taken` what brings it back.
fn take(folder: &Folder, p: &Path, taken: &mut Taken) -> Result<(), Denied> {
    let (holder, name) = holder_of(folder, p).map_err(at(p))?;
    let holder = holder.get(folder);
    let Some(what) = holder.what(&name).map_err(at(p))? else {
        return Ok(());
    };
    // Of a link named `node_modules` an empty folder of that name says the same.
    let bytes = (what == What::File).then(|| holder.read(&name)).transpose().map_err(at(p))?;
    holder.remove(&name, what).map_err(at(p))?;
    taken.push((p.to_path_buf(), bytes));
    Ok(())
}

/// Where a build folder is set aside while it is deleted: a sibling, so the rename is one step, named after the folder and this process.
/// It keeps its owner record to the last, so a removal that stops leaves a folder `./dev disk clean` finds.
pub fn aside_path(dir: &Path) -> PathBuf {
    let name = dir.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    dir.with_file_name(format!("{name}{}{}", record::ASIDE, std::process::id()))
}

/// Lifts what a test left at or below `dir` that denies its removal: a folder its owner may not write, and on macOS an access
/// list (`deny delete`). Links are not followed. For folders that are scratch by declaration only.
fn unlock(dir: &Path) {
    #[cfg(target_os = "macos")]
    {
        let mut chmod = paddock_env::command::command("/bin/chmod");
        chmod.args(["-R", "-N"]).arg(dir);
        // Best effort: the removal that follows says what still denies it.
        let _ = paddock_proc::run_bounded(chmod, paddock_proc::Limits::new(Duration::from_secs(60)).max_output(1 << 12));
    }
    #[cfg(unix)]
    owner_may_write(dir);
    #[cfg(not(unix))]
    let _ = dir;
}

#[cfg(unix)]
fn owner_may_write(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let Ok(meta) = std::fs::symlink_metadata(dir) else { return };
    if !meta.is_dir() {
        return;
    }
    let mut mode = meta.permissions();
    mode.set_mode(mode.mode() | 0o700);
    let _ = std::fs::set_permissions(dir, mode);
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        owner_may_write(&e.path());
    }
}

/// Takes the "being removed" entry of `key` off, and the owner's entry when the worktree is `removed`. A map that cannot be updated
/// leaves them behind, which is returned as the `::warning::` line to print (the entry stops counting when this process ends).
pub(crate) fn done_removing(common_dir: &Path, key: &str, removed: bool) -> Option<String> {
    OwnerStore::open(common_dir)
        .update(|m| {
            m.end_removal(key);
            if removed {
                m.remove(key);
            }
        })
        .err()
        .map(|e| {
            format!("::warning::the owner-map entries of the worktree {key} could not be updated ({e}); `./dev worktree list` shows it until the map is repaired")
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::record::{Kind, Record};

    fn recorded(root: &Path, name: &str) -> PathBuf {
        let p = root.join(name);
        std::fs::create_dir_all(&p).unwrap();
        record::write(&p, &Record::new(Kind::Build, "implementer:t")).unwrap();
        p
    }

    fn roots(d: &tempfile::TempDir) -> Vec<PathBuf> {
        vec![d.path().join("root")]
    }

    fn setup() -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        (d, root)
    }

    #[test]
    fn a_recorded_folder_with_no_process_and_no_repository_is_removed() {
        let (d, root) = setup();
        let p = recorded(&root, "x");
        std::fs::write(p.join("blob"), b"x").unwrap();
        let r = remove_with(&p, &roots(&d), Ok(vec![])).unwrap();
        assert!(!r.proof.linked_worktree && r.proof.repos.is_empty());
        assert!(!p.exists());
    }

    #[test]
    fn no_record_means_no_removal() {
        let (d, root) = setup();
        std::fs::create_dir_all(root.join("bare")).unwrap();
        assert!(
            remove_with(&root.join("bare"), &roots(&d), Ok(vec![]))
                .unwrap_err()
                .to_string()
                .contains("no owner record")
        );
        assert!(root.join("bare").is_dir());
    }

    #[test]
    fn a_folder_outside_every_root_or_a_root_itself_is_never_removed() {
        let (d, root) = setup();
        let outside = recorded(d.path(), "elsewhere");
        assert!(check_with(&outside, &roots(&d), Ok(vec![])).unwrap_err().contains("allowed root"));
        record::write(&root, &Record::new(Kind::Build, "x")).unwrap();
        assert!(check_with(&root, &roots(&d), Ok(vec![])).unwrap_err().contains("allowed root"));
        assert!(outside.is_dir() && root.is_dir());
    }

    #[test]
    fn a_root_that_is_a_drive_root_or_the_home_folder_or_above_it_allows_nothing() {
        let (d, root) = setup();
        let inside = recorded(&root, "build");
        let r = |roots: &[PathBuf], home: Option<&Path>| under_root(&inside, roots, home);
        assert!(r(std::slice::from_ref(&root), None).is_ok(), "a proper root allows its children");
        assert!(r(&[PathBuf::from("/")], None).unwrap_err().contains("allowed root"), "a drive root");
        assert!(
            r(std::slice::from_ref(&d.path().to_path_buf()), Some(&root))
                .unwrap_err()
                .contains("allowed root"),
            "above the home folder"
        );
        assert!(
            r(std::slice::from_ref(&root), Some(&root)).unwrap_err().contains("allowed root"),
            "the home folder itself"
        );
        assert!(
            r(std::slice::from_ref(&root), Some(Path::new("/elsewhere/home"))).is_ok(),
            "a home folder elsewhere"
        );
    }

    #[test]
    fn names_and_drives_compare_as_the_file_system_does_in_the_root_check() {
        // Containment is `strictly_under` under the host's rules: the folding itself is tested in guard.rs for both OS spellings.
        let (_d, root) = setup();
        let inside = recorded(&root, "build");
        assert_eq!(strictly_under(&root, &inside, Rules::host()), Ok(true));
        assert_eq!(strictly_under(&root, &root, Rules::host()), Ok(false));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_is_never_followed_neither_as_the_folder_nor_in_its_path() {
        let (d, root) = setup();
        let real = recorded(d.path(), "real-outside");
        std::os::unix::fs::symlink(&real, root.join("link")).unwrap();
        assert!(
            check_with(&root.join("link"), &roots(&d), Ok(vec![]))
                .unwrap_err()
                .contains("symlink")
        );
        // A folder reached through a symlinked parent that leads out of the root.
        std::fs::create_dir_all(d.path().join("other/inner")).unwrap();
        record::write(&d.path().join("other/inner"), &Record::new(Kind::Build, "x")).unwrap();
        std::os::unix::fs::symlink(d.path().join("other"), root.join("hop")).unwrap();
        let e = check_with(&root.join("hop/inner"), &roots(&d), Ok(vec![])).unwrap_err();
        assert!(e.contains("symlink") || e.contains("allowed root"), "{e}");
        assert!(real.is_dir() && d.path().join("other/inner").is_dir());
    }

    #[test]
    fn a_process_inside_or_an_unreadable_process_list_refuses() {
        let (d, root) = setup();
        let p = recorded(&root, "busy");
        let inside = vec![p.join("sub")];
        assert!(check_with(&p, &roots(&d), Ok(inside)).unwrap_err().contains("current folder"));
        let e = check_with(&p, &roots(&d), Err("no /proc".into())).unwrap_err();
        assert!(e.contains("process list cannot be read") && e.contains("no /proc"), "{e}");
        assert!(p.is_dir());
    }

    #[test]
    fn a_walk_that_hits_its_limit_refuses_instead_of_guessing() {
        let (d, root) = setup();
        let p = recorded(&root, "big");
        for n in 0..20 {
            std::fs::write(p.join(format!("f{n}")), b"x").unwrap();
        }
        let e = check_limited(&p, &roots(&d), Ok(vec![]), WALK_LIMIT, 5).unwrap_err();
        assert!(e.contains("took too long"), "{e}");
    }

    #[test]
    fn a_git_folder_at_any_depth_is_found() {
        let (_d, root) = setup();
        std::fs::create_dir_all(root.join("a/b/c/.git")).unwrap();
        std::fs::create_dir_all(root.join("a/x")).unwrap();
        std::fs::write(root.join("a/x/.git"), "gitdir: /nowhere").unwrap();
        let found = find_repos(&root, WALK_LIMIT, WALK_ENTRIES).unwrap();
        assert_eq!(found, vec![root.join("a/b/c"), root.join("a/x")]);
    }

    #[test]
    fn an_owner_map_that_cannot_be_updated_is_a_warning_not_a_silent_leftover() {
        let d = tempfile::tempdir().unwrap();
        let not_a_folder = d.path().join("file");
        std::fs::write(&not_a_folder, b"x").unwrap();
        let w = done_removing(&not_a_folder, "/some/worktree", true).expect("a warning");
        assert!(w.starts_with("::warning::"), "{w}");
        assert!(w.contains("/some/worktree"), "{w}");
        assert!(done_removing(d.path(), "/some/worktree", true).is_none());
    }

    /// Lines of a source file's TEST code (its `#[cfg(test)]` items, read item by item) that call the real process scan: `real_process_folders`, or
    /// `lsof` as a program, without a `// conformance: real-scan — <reason>` comment on the line or the one before. Only the line numbers.
    /// The scan is `lsof` on macOS and took 60 s and more under load (train 16), so a test uses the seam ([`crate::worktree::procs`]) or says why not.
    fn real_scan_lines(text: &str) -> Vec<usize> {
        let tests = crate::check::lex::rust::only_test_items(text);
        let lines: Vec<&str> = tests.lines().collect();
        let needle = [concat!("real_", "process_folders("), concat!("\"l", "sof\"")];
        (0..lines.len())
            .filter(|&i| needle.iter().any(|n| lines[i].contains(n)))
            .filter(|&i| !lines[i].trim_start().starts_with("//"))
            .filter(|&i| {
                let exempt = |l: &str| l.contains("conformance: real-scan") && l.contains('—');
                !(exempt(lines[i]) || i > 0 && exempt(lines[i - 1]))
            })
            .map(|i| i + 1)
            .collect()
    }

    /// No test module in the crate calls the real process scan unless it says why (the seam: `worktree::procs::process_folders` is empty
    /// in this crate's unit tests). The control: the same text with the exemption removed is found, and the scan's own definition and its
    /// one exempt test are not.
    #[test]
    fn no_source_file_calls_the_real_process_scan_in_a_test() {
        fn rs(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    rs(&p, out);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    out.push(p);
                }
            }
        }
        let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rs(&src, &mut files);
        assert!(files.len() > 50, "the scan read {} files: wrong folder?", files.len());
        let mut bad = Vec::new();
        for f in &files {
            for n in real_scan_lines(&std::fs::read_to_string(f).unwrap()) {
                bad.push(format!("{}:{n}", f.strip_prefix(&src).unwrap().display()));
            }
        }
        assert!(
            bad.is_empty(),
            "a test calls the real process scan (lsof): use worktree::procs::process_folders, or add `// conformance: real-scan — <why>`: {bad:?}"
        );
        // Positive control: the exempt test of the scan itself is found once its reason is taken away.
        let procs = std::fs::read_to_string(src.join("worktree/procs.rs")).unwrap();
        assert!(real_scan_lines(&procs).is_empty());
        let without = procs.replace("conformance: real-scan", "reason");
        assert!(
            !real_scan_lines(&without).is_empty(),
            "the check does not see a test that calls the real scan"
        );
        let call = concat!("real_", "process_folders()");
        let sample = format!("fn x() {{}}\n#[cfg(test)]\nmod t {{\n    fn a() {{ let _ = {call}; }}\n}}\n");
        assert_eq!(real_scan_lines(&sample), [4]);
        let exempt = sample.replace("fn a()", "// conformance: real-scan — the scan's own test\n    fn a()");
        assert!(real_scan_lines(&exempt).is_empty());
    }
}

#[cfg(all(test, unix))]
mod worktree_row {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        assert!(crate::git::git_text(dir, args).is_some(), "git {args:?} in {dir:?}");
    }

    /// Review P2-4: the table's row is what the questions come from, not a second copy of it beside them.
    #[test]
    fn the_worktree_row_decides_which_questions_are_asked() {
        let d = tempfile::tempdir().unwrap();
        let base = paddock_env::winpath::real(d.path()).unwrap();
        let primary = base.join("primary");
        std::fs::create_dir_all(&primary).unwrap();
        git(&primary, &["init", "-q", "-b", "main"]);
        paddock_testkit::git_fixture::lf_only(&primary);
        git(
            &primary,
            &[
                "-c",
                "user.email=t@t",
                "-c",
                "user.name=t",
                "commit",
                "-q",
                "--allow-empty",
                "-m",
                "one",
            ],
        );
        let dir = base.join("w");
        git(&primary, &["worktree", "add", "-q", "--detach", dir.to_str().unwrap()]);
        git(&primary, &["worktree", "lock", "--reason", "mine", dir.to_str().unwrap()]);
        std::fs::write(dir.join("new"), "x").unwrap();
        let repo = Repo::discover(&primary).unwrap();
        OwnerStore::open(&repo.common_dir)
            .update(|m| m.claim(&key(&dir), "agent-1", "", "2026-01-01T00:00:00Z"))
            .unwrap();
        // Locked and claimed, worked in and holding an uncommitted file: each column of the row asks about one of them.
        let seen = Seen::with(Ok(vec![dir.clone()]));
        let none = rules::Rule {
            age: None,
            holder: false,
            current_folder: false,
            open_files: false,
            repositories: false,
        };
        let linked = Linked {
            repo,
            allow: Allow::default(),
        };
        let ask = |rule| worktree_questions(&dir, &linked, &seen, rule);
        assert_eq!(ask(none), Ok(()));
        for (column, rule, word) in [
            ("holder", rules::Rule { holder: true, ..none }, "locked"),
            (
                "current folder",
                rules::Rule {
                    current_folder: true,
                    ..none
                },
                "current folder",
            ),
            (
                "age",
                rules::Rule {
                    age: Some(rules::IDLE),
                    ..none
                },
                "in the last 7 days",
            ),
            (
                "repositories",
                rules::Rule {
                    repositories: true,
                    ..none
                },
                "uncommitted",
            ),
        ] {
            let got = ask(rule);
            assert!(got.as_ref().is_err_and(|e| e.contains(word)), "{column}: {got:?}");
        }
    }
}

#[cfg(all(test, unix))]
mod listed_entries {
    use super::*;

    /// Everything at and below `path` as old as 20 days; a link is left.
    fn age(path: &Path) {
        let Ok(meta) = std::fs::symlink_metadata(path) else { return };
        if meta.is_symlink() {
            return;
        }
        if meta.is_dir() {
            for e in std::fs::read_dir(path).unwrap().flatten() {
                age(&e.path());
            }
        }
        let then = std::time::SystemTime::now() - Duration::from_secs(20 * 86_400);
        paddock_testkit::file_time::set_folder_time(path, then);
    }

    struct Asked {
        path: PathBuf,
        processes: ProcessFolders,
        open: Result<Vec<PathBuf>, String>,
    }

    /// The temp entry and agent build rows, one line per question: each fails only that one.
    #[test]
    fn every_question_of_a_temp_entry_and_an_agent_build_keeps_it() {
        let d = tempfile::tempdir().unwrap();
        let root = paddock_env::winpath::real(d.path()).unwrap().join("listed");
        let decl = crate::disk::temp::declared().unwrap();
        type Break = fn(&Path, &mut Asked);
        let rows: [(&str, &str, Break, &str); 9] = [
            (
                "temp",
                "ours: a declared name",
                |root, a| a.path = root.join("someone-elses"),
                "no declared prefix",
            ),
            (
                "temp",
                "ours: directly in the folder",
                |_, a| a.path = a.path.join("paddock-inner"),
                "not directly in",
            ),
            (
                "temp",
                "age",
                |_, a| std::fs::write(a.path.join("sub/now"), "x").unwrap(),
                "written in the last",
            ),
            (
                "temp",
                "process",
                |_, a| a.processes = Ok(vec![a.path.join("sub")]),
                "current folder",
            ),
            (
                "temp",
                "open file",
                |_, a| a.open = Ok(vec![a.path.join("sub/f")]),
                "folder or file inside",
            ),
            (
                "agent",
                "ours: directly in the folder",
                |_, a| a.path = a.path.join("sub"),
                "not directly in",
            ),
            (
                "agent",
                "age",
                |_, a| std::fs::write(a.path.join("sub/now"), "x").unwrap(),
                "written in the last",
            ),
            (
                "agent",
                "unknown processes",
                |_, a| a.processes = Err("no list".into()),
                "cannot be read",
            ),
            (
                "agent",
                "repository",
                |_, a| {
                    let clone = a.path.join("sub/clone");
                    assert!(crate::git::git_text(&a.path, &["init", "-q", clone.to_str().unwrap()]).is_some());
                    age(&a.path);
                },
                "no remote",
            ),
        ];
        let ask = |class: &str, path: &Path, a: &Asked| {
            let kind = match class {
                "temp" => Kind::TempEntry { root: &root, decl: &decl },
                _ => Kind::AgentBuild { root: &root },
            };
            let open = || a.open.clone();
            let seen = Seen {
                open: &open,
                ..Seen::with(a.processes.clone())
            };
            remove_kind(&kind, path, &[], &seen).map(|_| ())
        };
        let made = || {
            let _ = std::fs::remove_dir_all(&root);
            let path = root.join("paddock-entry");
            std::fs::create_dir_all(path.join("sub")).unwrap();
            std::fs::create_dir_all(path.join("paddock-inner")).unwrap();
            std::fs::write(path.join("sub/f"), "x").unwrap();
            std::fs::create_dir_all(root.join("someone-elses")).unwrap();
            age(&root);
            Asked {
                path,
                processes: Ok(Vec::new()),
                open: Ok(Vec::new()),
            }
        };
        for (class, question, break_it, word) in rows {
            let mut a = made();
            break_it(&root, &mut a);
            let got = ask(class, &a.path, &a);
            assert!(
                got.as_ref().is_err_and(|e| e.to_string().contains(word)) && a.path.exists(),
                "{class} / {question}: {got:?}"
            );
        }
        // The controls: a folder, an old file and a link go; what a link points at is not looked at and stays.
        for class in ["temp", "agent"] {
            let a = made();
            assert_eq!(ask(class, &a.path, &a), Ok(()), "{class}");
            assert!(!a.path.exists(), "{class}");
        }
        let a = made();
        let (file, link) = (root.join("paddock-file"), root.join("paddock-link"));
        std::fs::write(&file, "x").unwrap();
        age(&file);
        std::os::unix::fs::symlink(&a.path, &link).unwrap();
        // A link's time cannot be set back, so it is asked from 30 days on.
        let later = |path: &Path| {
            let kind = Kind::TempEntry { root: &root, decl: &decl };
            let open = || Ok(Vec::new());
            let seen = Seen {
                open: &open,
                now: crate::worktree::note::now_secs() + 30 * 86_400,
                // Something works in what the link points at, which the link's removal does not touch.
                ..Seen::with(Ok(vec![a.path.clone()]))
            };
            remove_kind(&kind, path, &[], &seen).map(|_| ())
        };
        assert_eq!(later(&file), Ok(()));
        assert_eq!(later(&link), Ok(()));
        assert!(!file.exists() && std::fs::symlink_metadata(&link).is_err());
        assert!(a.path.join("sub/f").is_file(), "behind the link");
    }
}

#[cfg(all(test, unix))]
mod partly_removed {
    use super::*;
    use crate::disk::record::{Kind as RecordKind, Record};
    use std::os::unix::fs::PermissionsExt;

    /// A recorded folder of `owner`, 30 days old, with cargo's mark, a file and a folder that denies the removal of its file.
    fn folder(dir: &Path, owner: &str, locked: &str) -> PathBuf {
        std::fs::create_dir_all(dir.join(locked)).unwrap();
        std::fs::create_dir_all(dir.join("other")).unwrap();
        std::fs::write(dir.join(locked).join("held"), "x").unwrap();
        std::fs::write(dir.join("other/free"), "x").unwrap();
        std::fs::write(dir.join("CACHEDIR.TAG"), "Signature").unwrap();
        let mut r = Record::new(RecordKind::Build, owner);
        (r.created, r.last_used) = (1_000_000, 1_000_000);
        record::write(dir, &r).unwrap();
        std::fs::set_permissions(dir.join(locked), std::fs::Permissions::from_mode(0o500)).unwrap();
        dir.to_path_buf()
    }

    fn later(root: &Path, dir: &Path) -> Result<(), String> {
        let seen = Seen {
            open: &|| Ok(Vec::new()),
            now: crate::worktree::note::now_secs() + 60 * 86_400,
            ..Seen::with(Ok(Vec::new()))
        };
        remove_kind(&super::Kind::Recorded, dir, std::slice::from_ref(&root.to_path_buf()), &seen)
            .map(|_| ())
            .map_err(|e| e.to_string())
    }

    /// The folder itself cannot go (its parent denies it): what says what it is goes back.
    #[test]
    fn a_folder_that_cannot_go_itself_gets_its_record_and_mark_back() {
        if !paddock_testkit::denied::modes_bind() {
            paddock_testkit::not_measured!(paddock_testkit::denied::NOT_BOUND);
        }
        let d = tempfile::tempdir().unwrap();
        let root = paddock_env::winpath::real(d.path()).unwrap().join("root");
        let dir = folder(&root.join("build-x"), "dev:worktree-build", "locked");
        std::fs::set_permissions(dir.join("locked"), std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o500)).unwrap();
        let got = later(&root, &dir);
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(got.as_ref().is_err_and(|e| e.contains("owner record remains")), "{got:?}");
        assert!(record::path_of(&dir).is_file() && dir.join("CACHEDIR.TAG").is_file(), "{got:?}");
    }

    /// Review P1-4: the second try was decided from the record the first one may already have deleted. Many folders, because
    /// whether it did depends on the order the system lists them in.
    #[test]
    fn a_scratch_folder_that_denies_a_removal_goes_whole() {
        let d = tempfile::tempdir().unwrap();
        let root = paddock_env::winpath::real(d.path()).unwrap().join("root");
        let left: Vec<String> = (0..40)
            .map(|i| {
                folder(
                    &root.join(format!("tt/{i:08x}")),
                    crate::kept_folders::TEST_TMP_OWNER,
                    &format!("locked{i}"),
                )
            })
            .filter_map(|p| later(&root, &p).err())
            .collect();
        assert!(left.is_empty(), "{} stayed, the first: {}", left.len(), left[0]);
    }

    /// A removal that stops keeps what says what the folder is, names the path and is taken again.
    #[test]
    fn a_removal_that_stops_keeps_the_record_and_says_what_is_left() {
        if !paddock_testkit::denied::modes_bind() {
            paddock_testkit::not_measured!(paddock_testkit::denied::NOT_BOUND);
        }
        let d = tempfile::tempdir().unwrap();
        let root = paddock_env::winpath::real(d.path()).unwrap().join("root");
        let dir = folder(&root.join("build-x"), "dev:worktree-build", "locked");
        let why = later(&root, &dir).unwrap_err();
        for said in [
            "partly removed",
            "locked/held",
            "denied",
            "bytes are left",
            "owner record remains",
            "Next step",
        ] {
            assert!(why.contains(said), "{said}: {why}");
        }
        assert!(record::path_of(&dir).is_file() && dir.join("CACHEDIR.TAG").is_file(), "{why}");
        assert!(!dir.join("other").exists(), "the rest is gone: {why}");
        std::fs::set_permissions(dir.join("locked"), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(later(&root, &dir), Ok(()), "the next clean takes it");
        assert!(!dir.exists());
    }

    /// The hand-over's trap 6: an orphan is known by its marker alone, which may be a `node_modules` or lie one folder down. A removal
    /// that stops leaves it, so the next clean finds the folder again.
    #[test]
    fn a_partly_removed_orphan_keeps_what_marks_it() {
        if !paddock_testkit::denied::modes_bind() {
            paddock_testkit::not_measured!(paddock_testkit::denied::NOT_BOUND);
        }
        for mark in [
            "CACHEDIR.TAG",
            "node_modules/pkg/index.js",
            "crates/CACHEDIR.TAG",
            "crates/node_modules/pkg/index.js",
        ] {
            let d = tempfile::tempdir().unwrap();
            let root = paddock_env::winpath::real(d.path()).unwrap().join("root");
            let dir = root.join("gen-check/gone-1a2b3c4d");
            let roots = std::slice::from_ref(&root);
            for f in [mark, "locked/held", "crates/debug/lib", "other/free"] {
                std::fs::create_dir_all(dir.join(f).parent().unwrap()).unwrap();
                std::fs::write(dir.join(f), "x").unwrap();
            }
            let ask = |days: u64| {
                let seen = Seen {
                    open: &|| Ok(Vec::new()),
                    now: crate::worktree::note::now_secs() + days * 86_400,
                    ..Seen::with(Ok(Vec::new()))
                };
                remove_kind(&super::Kind::Orphan { worktree: None }, &dir, roots, &seen).map(|_| ())
            };
            // Twice: what marks it survives every try.
            let locked = |mode| std::fs::set_permissions(dir.join("locked"), std::fs::Permissions::from_mode(mode)).unwrap();
            locked(0o500);
            for _ in 0..2 {
                let got = ask(8);
                assert!(
                    matches!(&got, Err(Refusal::Partly(p)) if p.next.contains("7 days old again")),
                    "{mark}: {got:?}"
                );
                assert!(
                    !dir.join("other").exists() && !dir.join("crates/debug").exists(),
                    "{mark}: the rest is gone"
                );
                assert_eq!(crate::disk::orphan::ours(&dir, roots, None), Ok(()), "{mark}: found again");
                assert_eq!(record::read(&dir), Ok(None), "{mark}: nobody writes it a record");
            }
            // The folder itself denied: what was taken comes back.
            locked(0o700);
            std::fs::set_permissions(dir.parent().unwrap(), std::fs::Permissions::from_mode(0o500)).unwrap();
            let got = ask(8);
            std::fs::set_permissions(dir.parent().unwrap(), std::fs::Permissions::from_mode(0o700)).unwrap();
            assert!(matches!(got, Err(Refusal::Partly(_))), "{mark}: {got:?}");
            assert_eq!(crate::disk::orphan::ours(&dir, roots, None), Ok(()), "{mark}: found again");
            assert!(ask(1).is_err_and(|e| e.to_string().contains("in the last 7 days")), "{mark}");
            assert_eq!(ask(8), Ok(()), "{mark}: a later clean takes it");
            assert!(!dir.exists(), "{mark}");
        }
    }
}
