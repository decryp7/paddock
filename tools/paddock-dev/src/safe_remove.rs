//! The one removal of a folder that may hold work (user decision 2026-11-12, roadmap 1116 and 1683): every tool that takes a folder
//! away under the work disks' dev-targets roots, or a worktree, goes through [`remove_kind`].
//!
//! It **deletes only what cargo and npm make again** ([`made_again`]). Whatever else may go is **set aside** ([`aside`]): renamed into a
//! folder of ours beside it, named in a view and deleted a week later. So a question that nobody thought of costs a command
//! (`./dev disk back`) and not somebody's work, and the questions here are about not disturbing anybody: a rename does that too.
//!
//! - The folder is ours: it has an owner record ([`crate::disk::record`]), or the row of its class in [`rules`] says what stands for one.
//! - It lies strictly below an allowed root, reached without a symlink.
//! - What the row of its class in [`rules`] asks: age, holder, processes, open files.
//! - No git repository lies in it. One that does keeps it, whatever it holds. The exception is a folder that is scratch by declaration
//!   ([`crate::kept_folders::declared_scratch`]): tests make repositories there.
//! - A linked worktree has one door: whoever asks, and whatever its record calls it, git must list it, and `worktree_questions` asks its
//!   lock, claim, processes, files, commits and a stash that names its branch.
//!
//! A run's own temp folder ([`Kind::RunTmp`]), the calling process's own folder ([`Kind::Own`]), `incremental` caches and agents' build
//! folders in the home folder ([`Kind::AgentBuild`]) are deleted where they are: whoever asks made them, or cargo makes them again.
//!
//! [`remove_under`] (in `safe_remove/guard.rs`) is the lighter entry the CI host steps use for paths that are not recorded folders
//! (a file, a link, a cache folder): strictly under an explicit root that is not a home folder, a drive root or a top-level
//! folder, and no link on the way. [`remove_kind`] applies the same root rule to its allowed roots.
//!
//! A fact that cannot be established is a refusal, never a pass: an unreadable process list, a git error, a walk that hit its limit.
//! `tests/it/safe_remove_lint.rs` fails when other code in `tools/` deletes folders without going through here (apart from the listed
//! callers that adopt it later).
//!
//! What this does not see, or leaves to another place:
//!
//! - `pre_push::sweep_stale` deletes the worktrees of its own dead runs itself, by the run's pid and start time in their name.
//! - A process of root or of a system account that this user may not look at ([`crate::worktree::procs`] says why).
//! - On Windows what other processes use is not known. There the system refuses to rename a folder with an open file in it, so for a
//!   folder that is renamed the removal itself is the question ([`in_use`]); a dry run says that it is not known.

pub mod aside;
mod guard;
mod made_again;
pub mod rules;

use crate::disk::record;
use crate::disk::tally;
use crate::release_isolation::identity::object_of;
use crate::worktree::git::{Repo, WorkState, WorktreeInfo, key, worktrees};
use crate::worktree::owners::OwnerStore;
use crate::worktree::procs;
pub use made_again::made_again;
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

/// Why a folder is kept: a sentence for a person.
pub type Reason = String;

/// What becomes of a folder that may go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    /// It is made again, or the caller's own: it is deleted at once.
    Deleted,
    /// It may hold somebody's work: it is set aside, and deleted a week after it was named.
    SetAside,
}

/// What a removal did with a folder that was not kept. [`crate::disk::tally`] turns it into words and numbers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Did {
    /// It is gone.
    Deleted,
    /// Its delete stopped.
    Partly(Rest),
    /// It is set aside under this name, which `./dev disk back` takes.
    SetAside(String),
}

/// What a delete that stopped has left.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rest {
    /// Where.
    pub at: PathBuf,
    /// Why it stopped.
    pub why: Reason,
}

impl std::fmt::Display for Rest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "its delete stopped, the rest is in {}: {}; the next `./dev disk clean --apply` tries again",
            self.at.display(),
            self.why
        )
    }
}

/// The current folders of running processes as [`crate::worktree::procs::process_folders`] answers (an error on Windows).
pub type ProcessFolders = Result<Vec<PathBuf>, String>;

/// What a caller asks to have removed. The function, not the caller, decides what that class needs ([`rules`]); a recorded folder
/// whose record says test temp or agent scratch is judged as that, whatever the caller calls it.
pub enum Kind<'a> {
    /// A folder with an owner record.
    Recorded,
    /// A folder with an owner record that the calling process made for itself.
    Own,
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

/// Whose claim in the owner map does not keep a worktree.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Claimant {
    /// Nobody's: any claim keeps it.
    #[default]
    Nobody,
    /// This agent's, who drops its own worktree.
    Agent(String),
    /// Anybody's: the landing of its branch takes it.
    Anybody,
}

/// What a caller of a worktree removal has established itself.
#[derive(Debug, Clone, Default)]
pub struct Allow {
    /// The caller named it: its landing, or its own agent that drops it. Neither its lock nor its age keeps it.
    pub lock: bool,
    /// Whose claim does not keep it.
    pub claim: Claimant,
    /// Current folders are not asked: the claimant drops its own worktree.
    pub current_folder: bool,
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
    /// The longest the walk for repositories runs, and the most entries it looks at.
    pub walk: (Duration, u64),
    /// The folder is renamed now, which Windows refuses while anything in it is in use.
    pub renames: bool,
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
            walk: (WALK_LIMIT, WALK_ENTRIES),
            renames: false,
        }
    }
}

/// Every question of the class, and nothing done: what [`remove_kind`] would do now.
pub fn check_kind(kind: &Kind<'_>, path: &Path, roots: &[PathBuf], seen: &Seen<'_>) -> Result<Fate, Reason> {
    judge(kind, linked_target(kind, path)?.as_ref(), path, roots, seen, false).map(|(_, fate)| fate)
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

/// The class a folder's record gives it. Scratch by declaration is only what stands in the container of such folders: a copy of one
/// carries the record along.
fn class_of_record(path: &Path, going: Option<&Path>) -> Result<Class, Reason> {
    use crate::kept_folders::{SCRATCH_CONTAINER, SCRATCH_OWNER, TEST_TMP_CONTAINER, TEST_TMP_OWNER};
    let within = |container: &str| path.parent().and_then(Path::file_name) == Some(std::ffi::OsStr::new(container));
    match record::read(path) {
        Ok(Some(r)) if r.owner == SCRATCH_OWNER && within(SCRATCH_CONTAINER) => Ok(Class::Scratch),
        Ok(Some(r)) if r.owner == TEST_TMP_OWNER && within(TEST_TMP_CONTAINER) => Ok(Class::TestTmp),
        Ok(Some(r)) if serves_as_target(path, &r) && !worktree_is_gone(path, going) => Ok(Class::GenCheck),
        Ok(Some(_)) => Ok(Class::Recorded),
        Ok(None) => Err("it has no owner record".into()),
        Err(e) => Err(format!("its owner record is unreadable ({e})")),
    }
}

/// Whether the folder at `path` with the record `r` is the `gen-check` build folder of a worktree: made again like the worktree's own
/// `target`, and judged like it.
pub fn serves_as_target(path: &Path, r: &record::Record) -> bool {
    let container = path.parent().and_then(Path::file_name);
    r.kind == record::Kind::Build && !r.link.is_empty() && container == Some(std::ffi::OsStr::new(crate::disk::config::GEN_CHECK))
}

/// Every question about `path`: its class and what becomes of it, or why it stays.
fn judge(
    kind: &Kind<'_>,
    linked: Option<&Linked>,
    path: &Path,
    roots: &[PathBuf],
    seen: &Seen<'_>,
    lane_taken: bool,
) -> Result<(Class, Fate), Reason> {
    // Ours.
    let mut min_age = Duration::ZERO;
    let mut fixture = false;
    let below = |roots: &[PathBuf]| under_root(path, roots, home_dir().as_deref());
    let (class, real) = match kind {
        Kind::TempEntry { root, decl } => {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            let prefix = decl.claim(name).ok_or("no declared prefix claims its name")?;
            fixture = prefix.is_fixture(name);
            min_age = Duration::from_secs(prefix.min_age_hours.saturating_mul(3600));
            (Class::TempEntry, listed_in(root, path)?)
        }
        Kind::AgentBuild { root } => (Class::AgentBuild, listed_in(root, path)?),
        Kind::Recorded if linked.is_some() => (Class::Worktree, below(roots)?),
        Kind::Recorded => {
            let real = below(roots)?;
            if record::read(path).is_ok_and(|r| r.is_some_and(|r| r.kind == record::Kind::Worktree)) {
                return Err(
                    "its record says it is a worktree and git lists none there; look whether it holds something you need, then \
                            delete the folder"
                        .into(),
                );
            }
            (class_of_record(path, seen.going)?, real)
        }
        Kind::Own => {
            let real = below(roots)?;
            class_of_record(path, None)?;
            (Class::Own, real)
        }
        Kind::Orphan { worktree } => {
            let real = below(roots)?;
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
            let real = below(std::slice::from_ref(&worktree.to_path_buf()))?;
            crate::disk::idle::ours(worktree, path)?;
            (Class::BuildOutput, real)
        }
        Kind::KeptBuild { build } => (Class::KeptBuild, kept_build(build, path, roots)?),
        Kind::OwnCache { build } if *build == path => return Err("the job's own folder is never removed whole".into()),
        Kind::OwnCache { build } => (Class::OwnCache, kept_build(build, path, roots)?),
        Kind::Worktree { .. } => {
            let real = winpath::real_verbatim(path).map_err(|e| format!("its real path cannot be resolved ({e})"))?;
            (Class::Worktree, real)
        }
    };
    let rule = rules::rule(class);
    if class == Class::Worktree {
        worktree_questions(path, linked.ok_or("it is not a linked worktree")?, seen, rule)?;
        no_repository(&real, true, seen)?;
        return Ok((class, Fate::SetAside));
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
            _ if class == Class::GenCheck => serves_nobody(path, &seen.processes)?,
            // Cargo's locks, which the removal holds.
            Kind::OwnCache { .. } => {}
            _ => no_live_run(&real)?,
        }
    }
    // Processes. For a build output, a process anywhere in its worktree may be about to use it.
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("it cannot be read ({e})"))?;
    let cache = matches!(kind, Kind::KeptBuild { build } if *build != path);
    let fate = match class {
        Class::Own | Class::RunTmp | Class::OwnCache => Fate::Deleted,
        _ if cache => Fate::Deleted,
        _ if meta.is_dir() && made_again(path)? => Fate::Deleted,
        // Only a build folder may go there: what else it is, nobody says.
        Class::KeptBuild | Class::AgentBuild => {
            return Err("it holds more than cargo makes again; look into it, and delete it by hand when nobody needs it".into());
        }
        _ => Fate::SetAside,
    };
    if rule.current_folder {
        let top = match kind {
            Kind::BuildOutput { worktree } => winpath::real(worktree).unwrap_or_else(|_| worktree.to_path_buf()),
            _ => whole.clone(),
        };
        in_use(path, &top, rule.open_files, seen)?;
    }
    // Removing a link removes nothing it points at.
    if rule.repositories && !fixture && meta.is_dir() {
        no_repository(&real, false, seen)?;
    }
    Ok((class, fate))
}

/// Refuses while a process has its current folder, or with `open` a file, at or below `path` or `top`; what cannot be read counts as
/// used. On Windows neither can be read, and the system refuses to rename a folder with an open file or a process in it: there the
/// removal goes ahead and the rename answers.
pub(crate) fn in_use(path: &Path, top: &Path, open: bool, seen: &Seen<'_>) -> Result<(), Reason> {
    if cfg!(windows) && seen.renames && seen.processes.is_err() {
        return Ok(());
    }
    let later = if cfg!(windows) { ", until its removal is tried" } else { "" };
    let folders = seen
        .processes
        .as_ref()
        .map_err(|e| format!("the process list cannot be read ({e}), so whether something uses it is not known{later}"))?;
    if procs::any_inside(folders, path) || procs::any_inside(folders, top) {
        return Err("a process has its current folder inside".into());
    }
    if !open {
        return Ok(());
    }
    let files = (seen.open)()
        .map_err(|e| format!("the processes' open files cannot be read ({e}), so whether something uses it is not known{later}"))?;
    if files.iter().any(|p| p.starts_with(top) || p.starts_with(path)) {
        return Err("a process has a folder or file inside".into());
    }
    Ok(())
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
            Some(r) if r.kind == record::Kind::Build && !crate::kept_folders::declared_scratch(&r.owner) => Ok(real),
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
        let keeps = owners.get(&me).is_some_and(|c| match &allow.claim {
            Claimant::Nobody => !released,
            Claimant::Agent(id) => c.agent_id != *id,
            Claimant::Anybody => false,
        });
        if keeps {
            return Err("an agent has claimed it".into());
        }
    }
    if rule.current_folder && !allow.current_folder {
        in_use(path, path, rule.open_files, seen)?;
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

/// Refuses when a git repository, a worktree or a repository without a working copy (`git clone --bare`) lies in `dir`; with `itself`
/// `dir` is one, and only those below it count. Links are not followed and `.git` folders are not entered. A walk that runs out of time
/// or entries is a refusal too.
fn no_repository(dir: &Path, itself: bool, seen: &Seen<'_>) -> Result<(), Reason> {
    let deadline = Instant::now() + seen.walk.0;
    let found = |d: &Path| {
        Err(format!(
            "a git repository lies in it ({}); look whether anybody needs it, and delete it by hand when nobody does",
            d.display()
        ))
    };
    let mut looked_at = 0u64;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let entries = std::fs::read_dir(&d).map_err(|e| format!("{} cannot be read ({e})", d.display()))?;
        // The three names git asks for in a git folder.
        let mut bare = 0u8;
        for entry in entries {
            let entry = entry.map_err(|e| format!("{} cannot be listed ({e})", d.display()))?;
            looked_at += 1;
            if looked_at > seen.walk.1 || (looked_at.is_multiple_of(512) && Instant::now() >= deadline) {
                return Err("looking for git repositories inside took too long, so none can be ruled out".into());
            }
            let name = entry.file_name();
            if name == ".git" {
                if itself && d == dir {
                    continue;
                }
                return found(&d);
            }
            bare += u8::from(name == "HEAD" || name == "objects" || name == "refs");
            if bare == 3 {
                return found(&d);
            }
            let kind = entry
                .file_type()
                .map_err(|e| format!("{} cannot be read ({e})", entry.path().display()))?;
            if kind.is_dir() {
                stack.push(entry.path());
            }
        }
    }
    Ok(())
}

fn git_fail(repo: &Path, what: &str, e: impl std::fmt::Display) -> Reason {
    format!("git could not say whether {} has {what} ({e})", repo.display())
}

/// Why a landing's checkout is kept: `worktree drop` takes one, and `clean --landed` when the landing names it.
pub(crate) const LANDING: &str = "a landing slot or checkout is kept by design";

/// What [`remove_kind`] did.
#[must_use]
pub struct Removed {
    /// The folder.
    pub path: PathBuf,
    /// What became of it.
    pub did: Did,
    /// The lane or landing slot lock; keep it while anything else of the worktree is removed.
    _lane: Option<InstanceLock>,
}

/// How a worktree stands: its commit, branch and lock as git lists them, and its claim.
#[derive(PartialEq, Eq)]
struct Standing {
    entry: Option<WorktreeInfo>,
    claim: Option<crate::worktree::owners::Entry>,
}

fn standing(repo: &Repo, k: &str, map: &crate::worktree::owners::OwnerMap) -> Result<Standing, Reason> {
    let list = worktrees(repo).map_err(|e| format!("its repository's worktrees cannot be listed ({e})"))?;
    Ok(Standing {
        entry: list.into_iter().find(|w| key(Path::new(&w.path)) == k),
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

/// Runs `act` under the owner map's lock, when the worktree `k` still stands as `before`: a lock, a claim or a commit made while the
/// removal looked keeps it.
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
                return Err("its lock, its claim or its commit changed while it was looked at".to_string());
            }
            act(map, now)
        })
        .map_err(|e| format!("the owner map cannot be locked ({e})"))?
}

/// ER-14: a unit test removes only below a temp folder. Whatever sends it elsewhere, this machine's worktrees stay.
#[cfg(test)]
#[allow(clippy::disallowed_methods)] // asked where the temp folder is, nothing is made in it
pub(crate) fn only_a_tests_own(path: &Path) -> Result<(), Reason> {
    let temp = std::env::temp_dir();
    let real = |p: &Path| winpath::real(p).unwrap_or_else(|_| p.to_path_buf());
    let parent = path.parent().ok_or("it has no parent folder")?;
    if real(parent).starts_with(real(&temp)) {
        return Ok(());
    }
    Err(format!("{} is outside the temp folder, and this is a unit test", path.display()))
}

/// Deletes the folder `path`, which the calling process made itself and gave an owner record; one that is not all gone is an error.
pub fn remove_own(path: &Path, roots: &[PathBuf]) -> Result<(), Reason> {
    remove_kind(&Kind::Own, path, roots, &Seen::with(procs::process_folders()))?.whole()
}

impl Removed {
    /// For a caller that deletes what it made itself: all of it went.
    pub fn whole(self) -> Result<(), Reason> {
        match self.did {
            Did::Partly(rest) => Err(rest.to_string()),
            Did::Deleted | Did::SetAside(_) => Ok(()),
        }
    }
}

/// The one removal of a folder that may hold work (the module's text): every question of its class, asked now, then the delete or the
/// rename. What was put in the folder's place while it was looked at stays or goes back.
pub fn remove_kind(kind: &Kind<'_>, path: &Path, roots: &[PathBuf], seen: &Seen<'_>) -> Result<Removed, Reason> {
    #[cfg(test)]
    only_a_tests_own(path)?;
    let in_place = match kind {
        Kind::Own | Kind::RunTmp(_) | Kind::OwnCache { .. } | Kind::AgentBuild { .. } => true,
        Kind::KeptBuild { build } => *build != path,
        _ => false,
    };
    let seen = &Seen {
        processes: seen.processes.clone(),
        renames: !in_place,
        ..*seen
    };
    let linked = linked_target(kind, path)?;
    // The lane is taken before the questions, so no run starts between the answer and the rename.
    let lane = match kind {
        Kind::BuildOutput { worktree } => crate::worktree::pool::hold(worktree)?,
        _ if linked.is_some() => crate::worktree::pool::hold(path)?,
        _ => None,
    };
    let _builds = match kind {
        Kind::KeptBuild { build } | Kind::OwnCache { build } => {
            crate::env_health::folders::hold_locks(build).map_err(|lock| format!("{} is held by a build", lock.display()))?
        }
        _ => Vec::new(),
    };
    // How the worktree stands before the questions; a walk takes seconds, so it is read again after it.
    let held = holders_to_recheck(kind, linked.as_ref(), path)?;
    let looked_at = object_of(path);
    let (class, fate) = judge(kind, linked.as_ref(), path, roots, seen, lane.is_some())?;
    let looked_at = looked_at.map_err(|e| format!("it cannot be looked at ({e})"))?;
    (seen.looked)();
    // Our own delete is no use of the worktree: the folder that held the output keeps its time, so the next output of the same idle
    // worktree is still judged by what others wrote.
    let held_in = match kind {
        Kind::BuildOutput { .. } | Kind::KeptBuild { .. } | Kind::OwnCache { .. } => {
            path.parent().and_then(|p| Some((p, p.metadata().ok()?.modified().ok()?)))
        }
        _ => None,
    };
    let done = if in_place {
        if !object_of(path).is_ok_and(|now| now == looked_at) {
            Err("another folder was put in its place while it was looked at".to_string())
        } else if matches!(kind, Kind::AgentBuild { .. }) && !made_again(path)? {
            // The list again, right before the delete: what somebody put into it while the questions were asked is on none.
            Err("somebody put something into it while it was looked at".to_string())
        } else {
            Ok(delete_in_place(path).map_or_else(
                |why| {
                    Did::Partly(Rest {
                        at: path.to_path_buf(),
                        why,
                    })
                },
                |()| Did::Deleted,
            ))
        }
    } else {
        // Beside the folder, so it is a rename; for a build output beside its worktree, which must stay clean.
        let top = match kind {
            Kind::BuildOutput { worktree } => worktree,
            _ => path,
        };
        put_away(kind, linked.as_ref(), top, path, looked_at, class, held.as_ref()).and_then(|item| finish_now(item, linked.as_ref(), fate))
    };
    if let Some((parent, was)) = held_in
        && let Err(e) = paddock_env::file_time::set_modified(parent, was)
    {
        eprintln!(
            "note: {} could not get its time back ({e}); its worktree counts as used now",
            parent.display()
        );
    }
    Ok(Removed {
        path: path.to_path_buf(),
        did: done?,
        _lane: lane,
    })
}

/// The rename into the set-aside folder beside `top`; of a worktree and its output under the owner map's lock.
#[allow(clippy::too_many_arguments)]
fn put_away(
    kind: &Kind<'_>,
    linked: Option<&Linked>,
    top: &Path,
    path: &Path,
    looked: (u64, u128),
    class: Class,
    held: Option<&Standing>,
) -> Result<aside::Item, Reason> {
    let home = aside::Home::below(top.parent().ok_or("it has no parent folder")?)?;
    let mut note = aside::note_of(path, &format!("{class:?}"));
    match (kind, linked) {
        (_, Some(l)) => {
            let mut away = None;
            let done = unchanged(&l.repo, &key(path), held, |map, now| {
                let entry = now.entry.ok_or("git does not list it as a worktree")?;
                note.repo = l.repo.common_dir.display().to_string();
                note.branch = entry.branch.unwrap_or_default();
                note.head = entry.head;
                away = Some(home.put(path, looked, &note, Some(&l.repo))?);
                map.remove(&key(path));
                Ok(())
            });
            match (away, done) {
                (Some(item), Err(why)) => {
                    eprintln!(
                        "::warning::{} is set aside as {}, but its claim still stands: {why}. Next step: the coordinator clears it with \
                         `./dev worktree reassign {0}`",
                        path.display(),
                        item.id
                    );
                    Ok(item)
                }
                (Some(item), Ok(())) => Ok(item),
                (None, done) => Err(done.err().unwrap_or_else(|| "it was not renamed".into())),
            }
        }
        (Kind::BuildOutput { worktree }, _) => {
            let repo = Repo::discover(worktree).map_err(|e| format!("its repository cannot be read ({e})"))?;
            unchanged(&repo, &key(worktree), held, |_, _| home.put(path, looked, &note, None))
        }
        _ => home.put(path, looked, &note, None),
    }
}

/// Deletes what is made again of the thing just renamed: all of it, or the build output of a worktree. The rest is weighed and waits.
fn finish_now(item: aside::Item, linked: Option<&Linked>, fate: Fate) -> Result<Did, Reason> {
    if fate == Fate::Deleted {
        return aside::delete_now(&item);
    }
    if let (Some(_), aside::State::Waits(_, at)) = (linked, &item.state) {
        let outputs: Vec<PathBuf> = crate::disk::idle::build_outputs(at)
            .into_iter()
            .filter(|o| made_again(o) == Ok(true))
            .collect();
        // What git tracks, or does not ignore, stays with the worktree.
        let may = match outputs.is_empty() {
            true => Vec::new(),
            false => crate::disk::idle::regenerable(at, &outputs).map_or_else(|_| Vec::new(), |(may, _)| may),
        };
        for output in may {
            let gone = object_of(&output).map_err(|e| e.to_string()).and_then(|looked| {
                let note = aside::note_of(&output, "BuildOutput");
                aside::Home::below(item.home.parent().ok_or("it has no parent folder")?)?.put(&output, looked, &note, None)
            });
            match gone.and_then(|i| aside::delete_now(&i)) {
                Ok(Did::Deleted) => {}
                Ok(did) => eprintln!("::warning::{} is {}{}", output.display(), tally::word(&did), tally::after(&did)),
                Err(why) => eprintln!("::warning::{} stays with its worktree: {why}", output.display()),
            }
        }
    }
    aside::weigh(&item);
    Ok(Did::SetAside(item.id))
}

/// THE delete ([`aside::delete`], and what goes where it is): a folder, a file or a link as a link. What a test left that denies it is lifted, and it is tried once more.
fn delete_in_place(path: &Path) -> Result<(), Reason> {
    #[cfg(test)]
    only_a_tests_own(path)?;
    let once = || match path.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(m) if m.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
    };
    once()
        .or_else(|_| {
            unlock(path);
            once()
        })
        .map_err(|e| format!("{} could not be deleted ({e})", path.display()))
}

/// Lifts what a test left at or below `dir` that denies its removal: a folder its owner may not write, and on macOS an access
/// list (`deny delete`). Links are not followed. Only for what is being deleted.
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

/// Named after everything a set-aside, a way back or a delete did, and before git does something of several parts: the table in `stops.rs`
/// stops at each, as a power cut would.
#[cfg(not(test))]
pub(crate) fn step(_: &'static str) {}
#[cfg(test)]
pub(crate) use stops::step;

#[cfg(test)]
mod stops;
#[cfg(test)]
mod tests;
