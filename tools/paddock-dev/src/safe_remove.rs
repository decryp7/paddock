//! The one "safe to remove" check (user decision 2026-11-12): every tool that deletes a folder under the work disks' dev-targets
//! roots or a worktree path goes through [`remove`], and it deletes only on positive proof, worked out again right before the
//! removal and never taken from an index or an earlier look:
//!
//! - the folder has an owner record ([`crate::disk::record`]);
//! - it lies strictly below an allowed root, reached without a symlink (the folder itself is no symlink and its real path is
//!   below the real root);
//! - no process has its current folder at or below it;
//! - every git repository or worktree at any depth below it (a `.git` file or folder) is clean (no modified or untracked
//!   files), has no stash, has a remote, and has no commit that is on no remote; a linked worktree is also not locked and not
//!   claimed by an agent. The one exception: inside a worktree's test temp folder (owner record
//!   [`crate::kept_folders::TEST_TMP_OWNER`]), a repository the test kit marked as a fixture (`paddock_env::test_fixture`) is the
//!   kit's scratch, rebuilt from its recipe, and needs no git proof (landings kept those folders with "N commits that are on no remote").
//!
//! [`remove_under`] (in `safe_remove/guard.rs`) is the lighter entry the CI host steps use for paths that are not recorded folders
//! (a file, a link, a cache folder): strictly under an explicit root that is not a home folder, a drive root or a top-level
//! folder, and no link on the way. [`remove`] applies the same root rule to its allowed roots.
//!
//! A fact that cannot be established is a refusal, never a pass: an unreadable process list (every process list on Windows),
//! a git error, a repository without any remote, a walk that hit its limit. `tests/it/safe_remove_lint.rs` fails when other
//! code in `tools/` deletes folders without going through here (apart from the listed callers that adopt it later).
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod away;
#[cfg(all(test, unix))]
mod cases;
mod guard;
pub mod leftover;
mod made_again;
mod rest;
pub mod whole;

use crate::disk::record;
use crate::worktree::git::{Repo, git_at, key, worktrees};
use crate::worktree::owners::OwnerStore;
use crate::worktree::procs;
use paddock_ci_config::settings::PADDOCK_TEST_STARTED;
use paddock_env::test_own::{NotOwn, TestStart};
use paddock_env::{There, there, winpath};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub use rest::REMOVING;

// The root-and-link guard of the CI host steps (`remove_under`): any path under an explicit root, no owner record needed.
pub(crate) use guard::delete_whole_folder;
pub use guard::{
    GOING, RemoveError, Rules, before_going, check_root, check_root_for, children, going, is_going, remove_in_mount, remove_rests,
    remove_under, rests, strictly_under,
};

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

/// Why a folder was kept.
pub type Refusal = String;

/// The current folders of running processes as [`crate::worktree::procs::process_folders`] answers (an error on Windows).
pub type ProcessFolders = Result<Vec<PathBuf>, String>;

/// Checks `path` against `roots`, reading the process list now.
pub fn check(path: &Path, roots: &[PathBuf]) -> Result<Proof, Refusal> {
    check_with(path, roots, procs::process_folders())
}

/// [`check`] with the process list given (tests; [`remove`] reads it fresh).
pub fn check_with(path: &Path, roots: &[PathBuf], processes: ProcessFolders) -> Result<Proof, Refusal> {
    check_limited(path, roots, processes, WALK_LIMIT, WALK_ENTRIES)
}

/// [`check_with`] with the walk's limits given.
pub fn check_limited(path: &Path, roots: &[PathBuf], processes: ProcessFolders, limit: Duration, entries: u64) -> Result<Proof, Refusal> {
    let real = under_root(path, roots, home_dir().as_deref())?;
    let test_tmp = match record::read(path) {
        Ok(Some(r)) => r.owner == crate::kept_folders::TEST_TMP_OWNER,
        Ok(None) => return Err("it has no owner record".into()),
        Err(e) => return Err(format!("its owner record is unreadable ({e})")),
    };
    let folders = processes.map_err(|e| format!("the process list cannot be read ({e}), so whether something uses it is not known"))?;
    if procs::any_inside(&folders, path) || procs::any_inside(&folders, &real) {
        return Err("a process has its current folder inside".into());
    }
    let repos = find_repos(&real, limit, entries, &std::fs::DirEntry::file_type)?;
    for r in &repos {
        // The kit marks what has a checkout. In a test's own folder a repository without one is the other end of such a fixture.
        if test_tmp && (r.kind == RepoKind::Bare || paddock_env::test_fixture::is_marked(&r.path)) {
            continue;
        }
        repo_proof(r, &real)?;
    }
    Ok(Proof {
        linked_worktree: repos.iter().any(|r| r.kind == RepoKind::Linked && r.path == real),
        repos: repos.into_iter().map(|r| r.path).collect(),
    })
}

/// The home folder as the environment names it, when it does.
fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

/// The real path of `path`, when it is a real folder strictly below a root and no part of it is a symlink.
fn under_root(path: &Path, roots: &[PathBuf], home: Option<&Path>) -> Result<PathBuf, Refusal> {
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
        .ok_or_else(|| "it has no parent folder".to_string())
        .and_then(|p| winpath::real_verbatim(p).map_err(|e| format!("its parent cannot be resolved ({e})")))?;
    if real.parent() != Some(parent_real.as_path()) || real.file_name() != path.file_name() {
        return Err(format!(
            "its real path is another one: {} (a symlink on the way, or another spelling)",
            real.display()
        ));
    }
    // The home folder in the same spelling as the roots (a link in it must not hide it).
    let home_real = match home.map(|h| (h, there(winpath::real_verbatim(h)))) {
        Some((_, There::Yes(real))) => Some(real),
        Some((h, There::NotKnown(e))) => {
            return Err(format!(
                "where the home folder {} really is cannot be read ({e}), so whether a root is above it is not known; repair that folder or HOME and run it again",
                h.display()
            ));
        }
        None | Some((_, There::No)) => None,
    };
    let home = home_real.as_deref().or(home);
    let mut unread = Vec::new();
    let allowed = roots
        .iter()
        .filter_map(|r| match there(winpath::real_verbatim(r)) {
            There::Yes(real) => Some(real),
            There::No => None,
            There::NotKnown(e) => {
                unread.push(format!("{} ({e})", r.display()));
                None
            }
        })
        // The same root and containment rules as `remove_under`: a root that is a drive root, a top-level folder or the home folder
        // (or above it) allows nothing, and names and drive letters compare without case where the file system does.
        .filter(|r| check_root(r, home).is_ok())
        .any(|r| strictly_under(&r, &real, Rules::host()) == Ok(true));
    if !allowed {
        return Err(match &unread[..] {
            [] => "it is not strictly below an allowed root".into(),
            unread => format!(
                "it is not strictly below an allowed root that can be read; not read: {}. Give this user the right to look there, or delete it by hand",
                unread.join(", ")
            ),
        });
    }
    Ok(real)
}

/// A folder that holds a `.git`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct RepoDir {
    path: PathBuf,
    kind: RepoKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum RepoKind {
    /// Its `.git` is a folder.
    Full,
    /// Its `.git` is a file: a linked worktree.
    Linked,
    /// It has no checkout: it is itself what a `.git` folder is.
    Bare,
}

/// Every folder at or below `dir` that holds a `.git` entry, or the three entries that make git call it a repository. Symlinks are not followed and `.git` folders are not entered; a
/// walk that runs out of time or entries, or meets something it cannot look at, is a refusal. `kind` says what an entry is (a test's own
/// one fails).
fn find_repos(
    dir: &Path,
    limit: Duration,
    max_entries: u64,
    kind: &dyn Fn(&std::fs::DirEntry) -> std::io::Result<std::fs::FileType>,
) -> Result<Vec<RepoDir>, Refusal> {
    let unread = |p: &Path, what: &str, e: std::io::Error| {
        format!(
            "{} {what} ({e}), so whether a git repository is in it is not known; give this user the right to read it, or delete it by hand",
            p.display()
        )
    };
    // clock: matter — a walk that takes longer is a refusal, so nothing is deleted
    let deadline = Instant::now() + limit;
    let mut seen = 0u64;
    let mut repos = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let entries = std::fs::read_dir(&d).map_err(|e| unread(&d, "cannot be read", e))?;
        let mut parts = 0;
        for entry in entries {
            let entry = entry.map_err(|e| unread(&d, "cannot be listed", e))?;
            seen += 1;
            if seen > max_entries || (seen.is_multiple_of(512) && Instant::now() >= deadline) {
                return Err("looking for git repositories inside took too long, so none can be ruled out".into());
            }
            let p = entry.path();
            let kind = kind(&entry).map_err(|e| unread(&p, "cannot be looked at", e))?;
            if entry.file_name() == ".git" {
                repos.push(RepoDir {
                    path: d.clone(),
                    kind: if kind.is_file() { RepoKind::Linked } else { RepoKind::Full },
                });
                continue;
            }
            parts += u8::from(["HEAD", "objects", "refs"].iter().any(|name| entry.file_name() == *name));
            if kind.is_dir() {
                stack.push(p);
            }
        }
        if parts == 3 {
            repos.push(RepoDir {
                path: d,
                kind: RepoKind::Bare,
            });
        }
    }
    repos.sort();
    Ok(repos)
}

fn git_fail(repo: &Path, what: &str, e: impl std::fmt::Display) -> Refusal {
    format!("git could not say whether {} has {what} ({e})", repo.display())
}

/// What git's own refusal to remove the worktree `top` does not see: a file that git was told not to look at, work that git keeps for this one
/// worktree ([`own_work`]), and a repository in an ignored folder. The one removal of a worktree asks this ([`crate::worktree::pool::remove`]).
///
/// A repository inside that has all of its git in that folder keeps the worktree, whatever is in it: its list of what a remote has is only what
/// it heard last, and it goes with the folder. A worktree of another repository leaves its git there, and is asked the same as `top` is.
pub(crate) fn hidden_work(top: &Path) -> Result<(), Refusal> {
    let git = git_at(top);
    let changed = git
        .told_not_to_look(&[], &[])
        .map_err(|e| git_fail(top, "files that git's index does not tell of", e))?;
    if let Some(first) = changed.first() {
        let next = if first.starts_with("??") {
            "Commit it, or delete it when nobody needs it, and run this again"
        } else if first.starts_with(crate::git::OTHER_BYTES) {
            "It holds something that git changes or drops when it stores the file (a filter, or the kind of line ends). Copy what you need of it \
             to another place. Then write it as it is stored, with `git cat-file blob HEAD:<file> > <file>` (on Windows in Git Bash) and `git add <file>`, and run this again"
        } else {
            "Tell git to look again with `git update-index --no-assume-unchanged --no-skip-worktree <file>`. Then commit it, or put the old \
             content back with `git restore <file>`, and run this again"
        };
        return Err(format!(
            "{} file(s) in it are in no commit, though git was told not to look or didn't name them: {}. {next}",
            changed.len(),
            first.trim()
        ));
    }
    // HEAD is asked by the callers: `worktree drop --kept-in` may let it go.
    own_work(&git, &[]).map_err(|e| git_say(top, e))?;
    for repo in find_repos(top, WALK_LIMIT, WALK_ENTRIES, &std::fs::DirEntry::file_type)? {
        // A test's own repository says so itself.
        if repo.path == top || paddock_env::test_fixture::is_marked(&repo.path) {
            continue;
        }
        if repo.kind != RepoKind::Linked {
            return Err(format!(
                "{} is a git repository of its own, and it would go with the worktree. Look at it: move it away, or delete it when nobody needs it, \
                 and run this again",
                repo.path.display()
            ));
        }
        repo_proof(&repo, top)?;
    }
    Ok(())
}

/// Why [`own_work`] or [`on_a_remote`] is not proven.
enum Own {
    /// This is there.
    Work(String),
    /// Git could not say it.
    NotKnown(&'static str, String),
}

fn git_say(repo: &Path, why: Own) -> Refusal {
    match why {
        Own::Work(what) => what,
        Own::NotKnown(what, e) => git_fail(repo, what, e),
    }
}

/// What git keeps for one worktree and deletes with it: an operation that is not finished, and the names under refs/bisect and refs/worktree.
/// `and` names further commits that must be on a remote.
fn own_work(git: &crate::git::Git, and: &[&str]) -> Result<(), Own> {
    let dir = git
        .without_a_word(&["rev-parse", "--absolute-git-dir"])
        .map_err(|e| Own::NotKnown("an unfinished operation", e.to_string()))?;
    let unfinished = crate::worktree::git::unfinished_in(Path::new(dir.trim_end_matches(['\r', '\n'])));
    if let Some(what) = unfinished.map_err(|e| Own::NotKnown("an unfinished operation", e))? {
        return Err(Own::Work(format!(
            "a {what} is unfinished in it; finish it, or end it with `git {what} --abort`"
        )));
    }
    on_a_remote(
        git,
        &["refs/bisect", "refs/worktree"],
        &[and, &["--glob=refs/bisect", "--glob=refs/worktree"]].concat(),
    )
}

/// Whether every ref below `names` (none given: every ref) leads to a commit, and every one of `commits` is on a remote, as far as this
/// repository has heard.
fn on_a_remote(git: &crate::git::Git, names: &[&str], commits: &[&str]) -> Result<(), Own> {
    let ask = ["for-each-ref", "--format=%(refname) %(objecttype) %(*objecttype)"];
    let refs = git
        .without_a_word(&[&ask, names].concat())
        .map_err(|e| Own::NotKnown("names that lead nowhere", e.to_string()))?;
    // Git counts only commits below, so a name for anything else would be left out without a word.
    let leads_to_a_commit = |r: &&str| matches!(r.split(' ').skip(1).collect::<Vec<_>>()[..], ["commit", ""] | ["tag", "commit"]);
    if let Some(other) = refs.lines().find(|r| !leads_to_a_commit(r)) {
        let name = other.split(' ').next().unwrap_or(other);
        return Err(Own::Work(format!(
            "its {name} names no commit, so whether that is pushed is not known"
        )));
    }
    let ahead = git
        .without_a_word(&[&["rev-list", "--count"], commits, &["--not", "--remotes"]].concat())
        .map_err(|e| Own::NotKnown("unpushed commits", e.to_string()))?;
    match ahead.trim().parse::<u64>() {
        Ok(0) => Ok(()),
        Ok(n) => Err(Own::Work(format!("it has {n} commit(s) that are on no remote"))),
        Err(_) => Err(Own::Work("git's count of unpushed commits was not a number".into())),
    }
}

/// The proof for one repository or worktree: clean, no stash, a remote, and HEAD and every ref on it; a linked worktree is also unlocked and
/// unclaimed. "On a remote" is what the repository heard last. Not seen: a commit that only git's own diary (the reflog) still names.
fn repo_proof(repo: &RepoDir, top: &Path) -> Result<(), Refusal> {
    let (repo_dir, linked) = (repo.path.as_path(), repo.kind == RepoKind::Linked);
    let git = git_at(repo_dir);
    let named = |m: &str| {
        format!(
            "{}{m}",
            if repo_dir == top {
                String::new()
            } else {
                format!("{}: ", repo_dir.display())
            }
        )
    };
    if repo.kind == RepoKind::Bare {
        return Err(named(
            "it is a git repository without a checkout, so whether all of it is pushed is not known; look at it, and delete it yourself when nobody needs it",
        ));
    }
    let status = git
        .work_a_delete_takes(&["--", ".", &format!(":(exclude){}", record::FILE)])
        .map_err(|e| named(&git_fail(repo_dir, "uncommitted work", e)))?;
    if !status.is_empty() {
        return Err(named("it holds uncommitted or untracked files"));
    }
    let stash = git.object_id("refs/stash").map_err(|e| named(&git_fail(repo_dir, "a stash", e)))?;
    if stash.is_some() {
        return Err(named("it holds a stash"));
    }
    let remotes = git
        .without_a_word(&["for-each-ref", "--format=%(refname)", "refs/remotes"])
        .map_err(|e| named(&git_fail(repo_dir, "a remote", e)))?;
    if remotes.trim().is_empty() {
        return Err(named("it has no remote branch, so nothing in it is known to be pushed"));
    }
    // A full repository answers for all it has; a linked worktree shares the rest with its primary.
    let all = if linked {
        own_work(&git, &["HEAD"])
    } else {
        on_a_remote(&git, &[], &["--all"])
    };
    all.map_err(|e| named(&git_say(repo_dir, e)))?;
    if linked {
        let repo = Repo::discover(repo_dir).map_err(|e| named(&git_fail(repo_dir, "its repository", e)))?;
        let me = key(repo_dir);
        let list = worktrees(&repo).map_err(|e| named(&git_fail(repo_dir, "its worktrees", e)))?;
        let entry = list
            .iter()
            .find(|w| key(Path::new(&w.path)) == me)
            .ok_or_else(|| named("git does not list it as a worktree"))?;
        if entry.locked.is_some() {
            return Err(named("it is a locked worktree"));
        }
        let claimed = OwnerStore::open(&repo.common_dir)
            .read()
            .map_err(|e| named(&format!("the owner map cannot be read ({e})")))?
            .get(&me)
            .is_some();
        if claimed {
            return Err(named("an agent has claimed it"));
        }
    }
    Ok(())
}

/// What [`remove`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removed {
    /// The folder.
    pub path: PathBuf,
    /// What was proved.
    pub proof: Proof,
}

/// Removes `path` if, and only if, [`check`] passes now. A linked worktree goes through `git worktree remove` (no force) and
/// leaves the owner map; anything else through `remove_dir_all`.
pub fn remove(path: &Path, roots: &[PathBuf]) -> Result<Removed, Refusal> {
    remove_with(path, roots, procs::process_folders())
}

/// [`remove`] with the process list given.
pub fn remove_with(path: &Path, roots: &[PathBuf], processes: ProcessFolders) -> Result<Removed, Refusal> {
    only_a_tests_own(path)?;
    // Before the proof, so that a commit made since is seen. What is no repository has none, and the proof says what it is.
    let head = git_at(path).commit_id("HEAD");
    let proof = check_with(path, roots, processes)?;
    if proof.linked_worktree {
        let repo = Repo::discover(path).map_err(|e| format!("its repository cannot be found ({e})"))?;
        let k = key(path);
        let head = head?.ok_or("it has no commit, so whether anything in it is pushed is not known")?;
        let _lane = crate::worktree::pool::remove(&repo, &k, &head, None).map_err(|e| e.0)?;
        if let Some(warning) = OwnerStore::open(&repo.common_dir).forget(&k) {
            eprintln!("{warning}");
        }
    } else {
        guard::delete_whole_folder(path).map_err(|e| format!("it could not be removed: {e}"))?;
    }
    Ok(Removed {
        path: path.to_path_buf(),
        proof,
    })
}

/// The one `remove_dir_all` in the code of `tools/`: it asks [`only_a_tests_own`] itself, so no caller can forget to. The audit
/// `tests/it/safe_remove_lint.rs` refuses another one, and names what it does not see (scripts, `git clean`, the shared crates). What the
/// folder is, the caller has asked before.
///
/// It deletes where the folder is, so one that is stopped leaves half of it under its name. That is right only for a folder nobody else ever
/// reads; the audit lists these callers. Everything else goes through [`remove_under`] or [`remove`].
pub(crate) fn delete_folder(path: &Path) -> std::io::Result<()> {
    only_a_tests_own(path).map_err(std::io::Error::other)?;
    std::fs::remove_dir_all(path)
}

/// A test run deletes only what the test made itself below the temp folder, whatever it was given and whatever named it: on 24 December 2026
/// a test run took seven real worktrees for its own (all were put back). Every removal asks this right before it deletes, in the tests of this
/// crate and in each program that a test starts ([`crate::ci_server::under_test`]); outside a test run it allows everything.
pub(crate) fn only_a_tests_own(path: &Path) -> Result<(), Refusal> {
    let env = crate::process_env::var;
    if !crate::ci_server::under_test(&env) {
        return Ok(());
    }
    made_since(path, &TestStart::of(env(PADDOCK_TEST_STARTED.name).as_deref()))
}

/// [`only_a_tests_own`] for a test that started at `test`.
fn made_since(path: &Path, test: &TestStart) -> Result<(), Refusal> {
    let env = crate::process_env::var;
    #[expect(clippy::disallowed_methods, reason = "the temporary folder is the place this guard compares with")]
    let temp = std::env::temp_dir();
    let real_temp = winpath::real(&temp).map_err(|e| format!("the temp folder cannot be resolved ({e})"))?;
    // A started program has a temp folder of its own; the one of its test, around it, is named to git by the kit (`TestCommand`). It counts
    // only when it is around the program's own: a person may have set that variable for git, to a folder of the machine.
    let of_the_test = env(crate::ci_server::TEST_RUN_VAR)
        .and_then(|_| env("GIT_CEILING_DIRECTORIES"))
        // conformance: dropped-error — without it only the program's own temp folder counts, which allows less
        .and_then(|t| winpath::real(Path::new(&t)).ok())
        .filter(|t| real_temp.starts_with(t));
    let folders: Vec<PathBuf> = std::iter::once(real_temp).chain(of_the_test).collect();
    test.made(path, &folders).map_err(|why| match why {
        NotOwn::Outside => format!("{} is outside the temp folder, and this is a test run", path.display()),
        NotOwn::Older(entry) => format!(
            "{} lies in {}, which was there before this test, and this is a test run, which deletes only what the test made",
            path.display(),
            entry.display()
        ),
        NotOwn::NotKnown(what, e) => format!(
            "whose {} is is not known ({e}), and this is a test run, which deletes only what the test made",
            what.display()
        ),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::record::{Kind, Record};

    /// The positive control of the ban in this tool's `clippy.toml`: each expectation is unfulfilled, and Clippy fails, when its path is no
    /// longer banned. And the reason for it: a name with a zero byte can't be looked at, and all four say "no".
    #[test]
    fn the_silent_looks_are_what_the_clippy_ban_catches() {
        let path = Path::new("a\0b");
        #[expect(clippy::disallowed_methods, reason = "the control of the ban")]
        let exists = path.exists();
        #[expect(clippy::disallowed_methods, reason = "the control of the ban")]
        let is_file = path.is_file();
        #[expect(clippy::disallowed_methods, reason = "the control of the ban")]
        let is_dir = path.is_dir();
        #[expect(clippy::disallowed_methods, reason = "the control of the ban")]
        let is_symlink = path.is_symlink();
        assert_eq!([exists, is_file, is_dir, is_symlink], [false; 4]);
        assert!(path.try_exists().is_err());
    }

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
        assert!(!p.try_exists().unwrap());
    }

    /// The path is one that is never there, so nothing could go even without the barrier.
    #[test]
    fn a_unit_test_deletes_nothing_outside_the_temp_folder() {
        let outside = Path::new(env!("CARGO_MANIFEST_DIR")).join("no-such-folder").join("x");
        let roots = [outside.parent().unwrap().to_path_buf()];
        let says = |why: String| assert!(why.contains("this is a test run"), "{why}");
        says(only_a_tests_own(&outside).unwrap_err());
        says(remove_with(&outside, &roots, Ok(vec![])).unwrap_err());
        says(remove_under(&roots[0], &outside, None).unwrap_err().to_string());
        says(whole::delete_whole(&outside, &roots[0].join("going")).unwrap_err().to_string());
        let repo = Repo {
            common_dir: outside.join(".git"),
            primary: outside.clone(),
            look: None,
        };
        let worktree = crate::worktree::pool::remove(&repo, &outside.display().to_string(), "0", None);
        says(worktree.err().expect("no worktree is removed").0);
        assert_eq!(only_a_tests_own(&tempfile::tempdir().unwrap().path().join("x")), Ok(()));
    }

    /// The temp folder is everybody's. What was there before the test stays; the folder here is the test's own, so nothing of others could go.
    #[test]
    fn a_test_deletes_nothing_that_was_there_before_it() {
        let d = tempfile::tempdir().unwrap();
        let born = d.path().metadata().unwrap().created().unwrap();
        let after = |secs| made_since(&d.path().join("x"), &TestStart::at(born + Duration::from_secs(secs)));
        assert_eq!(after(0), Ok(()));
        let why = after(3600).unwrap_err();
        assert!(why.contains("was there before this test"), "{why}");
    }

    /// The same through the door itself, with a folder that says it is an hour old. Linux lets nobody set that time.
    #[cfg(any(target_os = "macos", windows))]
    #[test]
    fn the_door_keeps_a_folder_of_the_temp_folder_that_is_older_than_the_test() {
        let d = tempfile::tempdir().unwrap();
        let hour_ago = std::time::SystemTime::now() - Duration::from_secs(3600);
        paddock_env::file_time::set_created(d.path(), hour_ago).unwrap();
        let inside = d.path().join("x");
        std::fs::create_dir(&inside).unwrap();
        let why = only_a_tests_own(&inside).unwrap_err();
        assert!(why.contains("was there before this test"), "{why}");
    }

    /// The other places that write beside a real worktree: the owner list and the disk index. Nothing can be made below a file, so
    /// nothing is written even without the barrier.
    #[test]
    fn a_unit_test_writes_no_owner_list_and_no_index_outside_the_temp_folder() {
        let outside = Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        let owners = OwnerStore::open(&outside).update(|_| ()).unwrap_err().to_string();
        let index = format!("{:?}", crate::disk::index::Index::open(&outside.join("index")).err());
        for (what, said) in [("owner list", owners), ("index", index)] {
            assert!(said.contains("is outside the temp folder"), "the {what} is written: {said}");
        }
    }

    #[test]
    fn no_record_means_no_removal() {
        let (d, root) = setup();
        std::fs::create_dir_all(root.join("bare")).unwrap();
        assert!(
            remove_with(&root.join("bare"), &roots(&d), Ok(vec![]))
                .unwrap_err()
                .contains("no owner record")
        );
        assert!(paddock_testkit::path::is_dir(root.join("bare")));
    }

    #[test]
    fn a_folder_outside_every_root_or_a_root_itself_is_never_removed() {
        let (d, root) = setup();
        let outside = recorded(d.path(), "elsewhere");
        assert!(check_with(&outside, &roots(&d), Ok(vec![])).unwrap_err().contains("allowed root"));
        record::write(&root, &Record::new(Kind::Build, "x")).unwrap();
        assert!(check_with(&root, &roots(&d), Ok(vec![])).unwrap_err().contains("allowed root"));
        assert!(paddock_testkit::path::is_dir(&outside) && paddock_testkit::path::is_dir(&root));
    }

    /// A root that can't be resolved (a name with a zero byte, for root too) allows nothing and is named; another one still allows its own.
    #[test]
    fn a_root_that_cannot_be_resolved_is_named_and_hides_no_other() {
        let (d, root) = setup();
        let unread = PathBuf::from("a\0b");
        assert!(
            matches!(there(winpath::real_verbatim(&unread)), There::NotKnown(_)),
            "the look fails here"
        );
        let inside = recorded(&root, "build");
        assert!(under_root(&inside, &[unread.clone(), root], None).is_ok());
        let outside = recorded(d.path(), "elsewhere");
        let why = under_root(&outside, &[unread], None).unwrap_err();
        assert!(why.contains("allowed root") && why.contains("a\0b"), "{why}");
    }

    /// A folder on the way that can't be looked at may be a link to somebody's folder: a test run doesn't go by the one above it.
    #[test]
    fn a_test_deletes_nothing_behind_a_folder_that_cannot_be_looked_at() {
        let d = tempfile::tempdir().unwrap();
        assert!(
            only_a_tests_own(&d.path().join("not-made/x")).is_ok(),
            "one that isn't there is no danger"
        );
        std::fs::write(d.path().join("file"), "").unwrap();
        assert_eq!(
            only_a_tests_own(&d.path().join("file/not/x")),
            Ok(()),
            "nothing is there below a file either"
        );
        let why = only_a_tests_own(&d.path().join("a\0b/x")).unwrap_err();
        assert!(why.contains("is not known"), "{why}");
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

    /// What git, the list of claims and the folder themselves can't answer is no proof. Only the questions are asked: nothing is deleted.
    #[test]
    fn a_repository_of_which_a_question_has_no_answer_is_not_proven() {
        let (d, root) = setup();
        let git = |dir: &Path, args: &[&str]| {
            let out = crate::git_env::git().args(args).current_dir(dir).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        let asked = |p: &Path| check_with(p, &roots(&d), Ok(vec![]));
        let (repo, linked) = (recorded(&root, "repo"), root.join("linked"));
        git(&repo, &["init", "-q", "-b", "main"]);
        let id = [
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
        ];
        git(&repo, &[&id[..], &["commit", "-q", "--allow-empty", "-m", "chore: base"]].concat());
        git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(&repo, &["worktree", "add", "-q", "--detach", linked.to_str().unwrap()]);
        recorded(&root, "linked");
        let dot = repo.join(".git");
        assert!(asked(&linked).is_ok(), "{:?}", asked(&linked));
        for (p, file, text, words) in [
            (&repo, dot.join("index"), "junk", "has uncommitted work"),
            (&repo, dot.join("refs/stash"), "", "has a stash"),
            (
                &repo,
                dot.join("refs/heads/broken"),
                "1111111111111111111111111111111111111111\n",
                "has names that lead nowhere",
            ),
            (&linked, OwnerStore::open(&dot).file(), "{", "the owner map cannot be read"),
        ] {
            let before = std::fs::read(&file).ok();
            std::fs::write(&file, text).unwrap();
            let why = asked(p).unwrap_err();
            assert!(why.contains(words), "{words}: {why}");
            match before {
                Some(text) => std::fs::write(&file, text).unwrap(),
                None => std::fs::remove_file(&file).unwrap(),
            }
            assert!(asked(p).is_ok(), "{words}: {:?}", asked(p));
        }
    }

    /// Git calls a changed file unchanged when it was told not to look at it. Nothing is deleted here, only asked.
    #[test]
    fn a_changed_file_that_git_was_told_not_to_look_at_is_uncommitted_work() {
        let (d, root) = setup();
        let repo = recorded(&root, "repo");
        let git = |args: &[&str]| {
            let id = [
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ];
            let out = crate::git_env::git().args(id).args(args).current_dir(&repo).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8(out.stdout).unwrap()
        };
        git(&["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a"), "a").unwrap();
        git(&["add", "a"]);
        git(&["commit", "-q", "-m", "chore: base"]);
        git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        git(&["update-index", "--assume-unchanged", "a"]);
        let asked = || check_with(&repo, &roots(&d), Ok(vec![]));
        assert!(asked().is_ok(), "{:?}", asked());
        std::fs::write(repo.join("a"), "the only copy").unwrap();
        assert!(!git(&["status", "--porcelain"]).contains(" a"), "the control: git names no change");
        assert_eq!(asked().unwrap_err(), "it holds uncommitted or untracked files");
    }

    /// A repository may be in the part that can't be read.
    #[cfg(unix)]
    #[test]
    fn a_folder_of_which_a_part_cannot_be_read_is_not_proven() {
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
        }
        let (d, root) = setup();
        let p = recorded(&root, "x");
        std::fs::create_dir(p.join("secret")).unwrap();
        let shut = paddock_testkit::shut_folder(&p.join("secret"), 0o000);
        let why = check_with(&p, &roots(&d), Ok(vec![])).unwrap_err();
        drop(shut);
        assert!(why.contains("whether a git repository is in it is not known"), "{why}");
        assert!(check_with(&p, &roots(&d), Ok(vec![])).is_ok());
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
        assert!(paddock_testkit::path::is_dir(&real) && paddock_testkit::path::is_dir(d.path().join("other/inner")));
    }

    #[test]
    fn a_process_inside_or_an_unreadable_process_list_refuses() {
        let (d, root) = setup();
        let p = recorded(&root, "busy");
        let inside = vec![p.join("sub")];
        assert!(check_with(&p, &roots(&d), Ok(inside)).unwrap_err().contains("current folder"));
        let e = check_with(&p, &roots(&d), Err("no /proc".into())).unwrap_err();
        assert!(e.contains("process list cannot be read") && e.contains("no /proc"), "{e}");
        assert!(paddock_testkit::path::is_dir(&p));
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
        for (folder, names) in [("bare", &["HEAD", "objects", "refs"][..]), ("no-repo", &["HEAD", "objects"])] {
            for name in names {
                std::fs::create_dir_all(root.join(folder).join(name)).unwrap();
            }
        }
        let found = find_repos(&root, WALK_LIMIT, WALK_ENTRIES, &std::fs::DirEntry::file_type).unwrap();
        let found: Vec<_> = found.into_iter().map(|r| (r.path, r.kind)).collect();
        let want = [("a/b/c", RepoKind::Full), ("a/x", RepoKind::Linked), ("bare", RepoKind::Bare)];
        assert_eq!(found, want.map(|(path, kind)| (root.join(path), kind)));
    }

    /// An entry whose kind cannot be read may be a folder with a repository in it, and a `.git` of unknown kind may be a linked worktree's:
    /// nothing is ruled out, and the refusal names it. The reader is the test's own, so it fails on every system and for root too.
    #[test]
    fn an_entry_whose_kind_cannot_be_read_is_a_refusal() {
        let (_d, root) = setup();
        std::fs::create_dir_all(root.join("a/b/.git")).unwrap();
        for unread in ["b", ".git"] {
            let kind = |e: &std::fs::DirEntry| match e.file_name() == unread {
                true => Err(std::io::Error::other("the disk is slow")),
                false => e.file_type(),
            };
            let why = find_repos(&root, WALK_LIMIT, WALK_ENTRIES, &kind).unwrap_err();
            for part in [unread, "the disk is slow", "is not known; give this user"] {
                assert!(why.contains(part), "{part}: {why}");
            }
        }
    }

    /// A home folder that cannot be resolved (a name with a zero byte, for root too) may be below a root by its real path.
    #[test]
    fn a_home_folder_that_cannot_be_resolved_is_a_refusal() {
        let (_d, root) = setup();
        let inside = recorded(&root, "build");
        let why = under_root(&inside, std::slice::from_ref(&root), Some(Path::new("a\0b"))).unwrap_err();
        assert!(why.contains("home folder") && why.contains("is not known"), "{why}");
    }

    #[test]
    fn an_owner_map_that_cannot_be_updated_is_a_warning_not_a_silent_leftover() {
        let d = tempfile::tempdir().unwrap();
        let not_a_folder = d.path().join("file");
        std::fs::write(&not_a_folder, b"x").unwrap();
        let w = OwnerStore::open(&not_a_folder).forget("/some/worktree").expect("a warning");
        assert!(w.starts_with("::warning::"), "{w}");
        assert!(w.contains("/some/worktree"), "{w}");
        assert!(OwnerStore::open(d.path()).forget("/some/worktree").is_none());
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
                if paddock_testkit::path::is_dir(&p) {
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
