//! The questions a removal asks, one row per class of folder ([`RULES`]), and the answers. The one function that asks them is
//! [`super::remove_kind`] (and [`super::check_kind`], which is the same without the delete). **Any answer that cannot be had keeps the
//! folder.**
//!
//! | class | ours | age (newest file at any depth) | holder | process | repositories inside |
//! |---|---|---|---|---|---|
//! | recorded folder | owner record | the caller's rule | | current folder | none |
//! | the calling process's own folder | owner record, and the caller's word | | | current folder | not asked |
//! | `gen-check` build folder of a worktree that is there | owner record | 7 days | lock, claim, lane of its worktree | current folder, open file | none |
//! | test temp folder | owner record | 48 hours, none once its worktree is gone | no run lock held inside | current folder | declared scratch: not asked |
//! | agent scratch | owner record | 14 days | | current folder, open file | declared scratch: not asked |
//! | run temp folder | run name below `tt` | the run ended: its lock is the caller's | the run's lock | the lock is the proof | declared scratch: not asked |
//! | build output | linked worktree's record, cargo or node output, untracked and ignored | 7 days, the whole worktree | lock, claim, lane | current folder, open file | none |
//! | kept build folder, or an `incremental` cache in it, for a full disk | a build folder's owner record | 2 hours, the whole build folder | cargo's locks; lock, claim, lane of the worktree it serves | current folder, open file | none in what goes |
//! | an `incremental` cache of the running job's own build folder | the caller is the job | | cargo's locks | the job is the user | none |
//! | worktree, recorded or not | git lists it as a linked one, no landing's checkout | 7 days, none once it is merged or its landing or agent names it; a gone owner's lock: 7 days ([`crate::worktree::expiry`]) | lock, claim, lane | current folder | none below it; its own work is asked: files, commits, a stash that names its branch |
//! | temp entry | directly in the temp folder, a declared prefix | 24 hours, or what its prefix asks | | current folder, open file | a declared fixture name: not asked; any other: none |
//! | orphan build folder | no owner record, no repository itself; made again ([`super::made_again`]); directly under a root and not kept on purpose, or named by a worktree's key | 7 days | | current folder, open file | none |
//! | agent build folder | made again; directly in the folder the command lists | 7 days | | current folder, open file | none |

use super::{Reason, WALK_ENTRIES, WALK_LIMIT};
use crate::disk::record;
use crate::worktree::expiry::says_absent;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Seven days: the age at which a worktree, its build output and an orphan build folder count as no longer in use.
pub const IDLE: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Two hours: a build folder written in since then may have a build or a test run in it.
pub const IN_USE: Duration = Duration::from_secs(crate::env_health::folders::IN_USE_SECS);

/// The age of a test temp folder that may go.
pub const TEST_TMP_AGE: Duration = Duration::from_secs(48 * 60 * 60);

/// The class of a removal, which picks its rule.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Class {
    /// A recorded folder that is none of the others.
    Recorded,
    /// A folder the calling process made for itself.
    Own,
    /// The recorded `gen-check` build folder of a worktree that is still there.
    GenCheck,
    /// A worktree's folder of test temp folders.
    TestTmp,
    /// An agent's scratch folder.
    Scratch,
    /// One run's temp folder.
    RunTmp,
    /// A cargo `target` or `node_modules` inside a worktree.
    BuildOutput,
    /// A recorded build folder, or an `incremental` cache in it, that a full disk takes.
    KeptBuild,
    /// An `incremental` cache of the running job's own build folder.
    OwnCache,
    /// A linked worktree.
    Worktree,
    /// An entry our tools and tests leave in the OS temp folder ([`crate::disk::temp`]).
    TempEntry,
    /// A build folder without an owner record: directly under a root, or named by its worktree's key.
    Orphan,
    /// A build folder an agent left beside the repository or in the home folder (`dev ci prune-agent-builds`).
    AgentBuild,
}

/// What one class asks beside whether the folder is ours.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rule {
    /// Nothing may have been written for this long.
    pub age: Option<Duration>,
    /// Someone's lock or claim keeps it.
    pub holder: bool,
    /// A process's current folder inside keeps it.
    pub current_folder: bool,
    /// A process's open file inside keeps it.
    pub open_files: bool,
    /// A git repository inside keeps it.
    pub repositories: bool,
}

/// The rule of each class (the table in the module's text).
pub const fn rule(class: Class) -> Rule {
    let (age, holder, current_folder, open_files, repositories) = match class {
        Class::Recorded => (None, false, true, false, true),
        Class::Own => (None, false, true, false, false),
        Class::GenCheck => (Some(IDLE), true, true, true, true),
        Class::TestTmp => (Some(TEST_TMP_AGE), true, true, false, false),
        Class::Scratch => (Some(crate::kept_folders::SCRATCH_MAX_AGE), false, true, true, false),
        Class::RunTmp => (None, true, false, false, false),
        Class::BuildOutput => (Some(IDLE), true, true, true, true),
        Class::KeptBuild => (Some(IN_USE), true, true, true, true),
        Class::OwnCache => (None, true, false, false, true),
        // Asked with the worktree's other questions: a merged one, a named one and one whose lock ran out need not wait again.
        Class::Worktree => (Some(IDLE), true, true, false, true),
        // The age is the floor; a prefix may ask for more. The names the declaration lists as fixtures are not asked for repositories.
        Class::TempEntry => (Some(Duration::from_secs(24 * 60 * 60)), false, true, true, true),
        Class::Orphan | Class::AgentBuild => (Some(IDLE), false, true, true, true),
    };
    Rule {
        age,
        holder,
        current_folder,
        open_files,
        repositories,
    }
}

#[cfg(test)]
thread_local! {
    /// The tree walks this test's thread has started (the budget tests, rule 85).
    pub(crate) static WALKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// When `meta`'s file was written; a time the file system cannot give counts as now.
fn secs(meta: &std::fs::Metadata) -> u64 {
    meta.modified()
        .map_or(u64::MAX, |t| t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs()))
}

/// Why the age of a folder is not known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoAge {
    /// Something in it cannot be read, and what.
    Unread(Reason),
    /// The walk hit its limit.
    TooLong,
}

impl From<NoAge> for Reason {
    fn from(why: NoAge) -> Reason {
        match why {
            NoAge::Unread(why) => why,
            NoAge::TooLong => "looking for the newest file took too long, so its age is not known".into(),
        }
    }
}

/// The newest modification time at or below `dir`, at any depth; links are not followed, and their own
/// times are not read. The walk ends early at
/// the first time at or after `enough` (the answer is then "used lately" and that time). A folder or entry that cannot be read, and a
/// walk that hits its limit, are refusals: what was not looked at may be new.
pub fn newest_write(dir: &Path, enough: u64) -> Result<u64, NoAge> {
    newest_write_limited(dir, enough, WALK_LIMIT, WALK_ENTRIES)
}

/// [`newest_write`] with its limits given.
pub fn newest_write_limited(dir: &Path, enough: u64, limit: Duration, max_entries: u64) -> Result<u64, NoAge> {
    #[cfg(test)]
    WALKS.with(|w| w.set(w.get() + 1));
    let unread = |p: &Path, e: std::io::Error| NoAge::Unread(format!("{} cannot be read ({e}), so its age is not known", p.display()));
    let deadline = Instant::now() + limit;
    let mut newest = secs(&std::fs::symlink_metadata(dir).map_err(|e| unread(dir, e))?);
    // A file or a link is its own newest write: nothing below it is looked at.
    let mut stack = vec![dir.to_path_buf()];
    if !std::fs::symlink_metadata(dir).map_err(|e| unread(dir, e))?.is_dir() {
        stack.clear();
    }
    let mut seen = 0u64;
    while newest < enough
        && let Some(d) = stack.pop()
    {
        for entry in std::fs::read_dir(&d).map_err(|e| unread(&d, e))? {
            let entry = entry.map_err(|e| unread(&d, e))?;
            seen += 1;
            if seen > max_entries || (seen.is_multiple_of(512) && Instant::now() >= deadline) {
                return Err(NoAge::TooLong);
            }
            let meta = entry.metadata().map_err(|e| unread(&entry.path(), e))?;
            // A link's own time is not read: making or retargeting one writes the folder that holds it, which is.
            if meta.is_symlink() {
                continue;
            }
            newest = newest.max(secs(&meta));
            if newest >= enough {
                break;
            }
            if meta.is_dir() {
                stack.push(entry.path());
            }
        }
    }
    Ok(newest)
}

/// What says without a walk when the worktree at `dir` was last used: its record's last use and the last commit or checkout (the git
/// folder's `HEAD` and its log; not the index, which any `git status` may rewrite).
pub fn last_mark(dir: &Path) -> Result<u64, Reason> {
    let mut newest = record::read(dir)
        .map_err(|e| format!("its owner record is unreadable ({e})"))?
        .map_or(0, |r| r.last_used);
    let unread = |p: &Path, e: std::io::Error| format!("{} cannot be read ({e}), so its age is not known", p.display());
    let file = dir.join(".git");
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        // A repository of its own, or none: its files are the walk's.
        Err(e) if says_absent(&file, &e) || file.is_dir() => String::new(),
        Err(e) => return Err(unread(&file, e)),
    };
    if let Some(git_dir) = text.trim().strip_prefix("gitdir:") {
        let git_dir: PathBuf = dir.join(git_dir.trim());
        for f in ["HEAD", "logs/HEAD"].map(|f| git_dir.join(f)) {
            match std::fs::symlink_metadata(&f) {
                Ok(m) => newest = newest.max(secs(&m)),
                Err(e) if says_absent(&f, &e) => {}
                Err(e) => return Err(unread(&f, e)),
            }
        }
    }
    Ok(newest)
}

/// The last sign of life of the worktree at `dir`: [`last_mark`] and the newest file at any depth. `enough` as in [`newest_write`].
pub fn last_sign(dir: &Path, enough: u64) -> Result<u64, NoAge> {
    let newest = last_mark(dir).map_err(NoAge::Unread)?;
    if newest >= enough {
        return Ok(newest);
    }
    Ok(newest.max(newest_write(dir, enough)?))
}

/// Whether nothing was written at or below `dir` for `age` before `now`.
pub fn untouched_for(dir: &Path, age: Duration, now: u64) -> Result<bool, Reason> {
    let since = now.saturating_sub(age.as_secs());
    Ok(newest_write(dir, since + 1)? <= since)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mark of the git folder that is missing says nothing; one that cannot be looked at may be new.
    #[test]
    fn a_git_mark_that_cannot_be_looked_at_gives_no_age() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("file"), "x").unwrap();
        for (git_dir, known) in [("gone", true), ("file/below", false)] {
            let at = d.path().join(git_dir);
            std::fs::write(d.path().join(".git"), format!("gitdir: {}", at.display())).unwrap();
            assert_eq!(last_mark(d.path()).is_ok(), known, "{git_dir}: {:?}", last_mark(d.path()));
        }
    }

    /// What the walk did not see may be new: a limit and a folder it cannot read are refusals, never "old".
    #[test]
    fn a_walk_that_cannot_look_at_everything_gives_no_age() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("a/b")).unwrap();
        std::fs::write(d.path().join("a/b/f"), "x").unwrap();
        let limited = newest_write_limited(d.path(), u64::MAX, WALK_LIMIT, 1);
        assert!(limited == Err(NoAge::TooLong), "{limited:?}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if !paddock_testkit::denied::modes_bind() {
                paddock_testkit::not_measured!(paddock_testkit::denied::NOT_BOUND);
            }
            let shut = d.path().join("a/b");
            std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o000)).unwrap();
            let unread = newest_write(d.path(), u64::MAX);
            std::fs::set_permissions(&shut, std::fs::Permissions::from_mode(0o700)).unwrap();
            assert!(matches!(unread, Err(NoAge::Unread(_))), "{unread:?}");
        }
    }
}
