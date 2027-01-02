//! How the folder of a linked worktree goes: first to another name in one step, then git forgets the worktree, and only then is anything
//! deleted. So a removal that stops has either taken nothing, or what is left is a rest that nobody needs.
//!
//! Git's own `worktree remove` deletes first and forgets then. With one file that can't be deleted (on Windows an open one is enough) it
//! had taken a part of the folder, its `.git` too, and had forgotten the worktree all the same (roadmap 2173).
//!
//! Between the first step and the forgetting the folder lies at `<name>.leaving`, and git still lists the worktree. A run that stopped there is
//! undone by the next one ([`put_back`]), and everything is asked again: nobody has judged what was written in the meantime.

use super::git::{Repo, canonical, git_at, key};
use crate::disk::record::{Kind, Record};
use crate::safe_remove::{delete_whole_folder, hidden_work};
use paddock_env::{There, there};
use paddock_proc::waiting_lock::{LockWait, NamedLock};
use std::path::{Path, PathBuf};

/// How the name of a worktree's folder ends while git still has to forget it. No other delete takes such a folder.
const LEAVING: &str = ".leaving";

/// The name that the folder `path` has until git has forgotten it. Beside it, so the way there is one step on one disk.
pub fn leaving(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(LEAVING);
    path.with_file_name(name)
}

/// One removal at a time, in all worktrees of a repository: from its first look until git has forgotten the worktree. Until then a folder at
/// [`leaving`] belongs to a removal that works or to one that stopped, and only who holds this can tell them apart.
struct Alone {
    _lock: NamedLock,
}

impl Alone {
    fn take(common_dir: &Path) -> Result<Alone, String> {
        let file = common_dir.join("paddock-worktree-removal.lock");
        let wait = LockWait::new(&file, "the removal of a worktree");
        // A test holds it on the thread that would wait.
        #[cfg(test)]
        let wait = wait.at_most(std::time::Duration::ZERO);
        let _lock = wait.take(&mut |line| eprintln!("worktree: {line}")).map_err(|e| e.to_string())?;
        Ok(Alone { _lock })
    }
}

/// Where a stopped removal left the folder of the worktree `path`: it is at [`leaving`], nothing is at `path`, and git still has the worktree.
/// A removal that works on any worktree now is waited for.
pub fn stopped(common_dir: &Path, path: &Path) -> Result<Option<PathBuf>, String> {
    // Most worktrees stand in their place, and nobody waits for those.
    let in_place = !matches!(there(path.symlink_metadata()), There::No);
    if in_place || matches!(there(leaving(path).symlink_metadata()), There::No) {
        return Ok(None);
    }
    stopped_here(&Alone::take(common_dir)?, path)
}

fn stopped_here(_: &Alone, path: &Path) -> Result<Option<PathBuf>, String> {
    let away = leaving(path);
    // What is in its place is asked what it is by the removal, also when it can't be looked at.
    let There::No = there(path.symlink_metadata()) else {
        return Ok(None);
    };
    let not_known =
        |what: &Path, e: &dyn std::fmt::Display| format!("whether an earlier removal of it stopped is not known: {}: {e}", what.display());
    let read = |file: &Path| match there(std::fs::read_to_string(file)) {
        There::Yes(text) => Ok(Some(text)),
        There::No => Ok(None),
        There::NotKnown(e) => Err(not_known(file, &e)),
    };
    let Some(link) = read(&away.join(".git"))? else { return Ok(None) };
    let entry = led_to(&away, &link).ok_or_else(|| not_known(&away.join(".git"), &"it names no worktree"))?;
    let Some(names) = read(&entry.join("gitdir"))? else {
        return match there(entry.symlink_metadata()) {
            There::No => Ok(None),
            There::Yes(_) => Err(not_known(&entry.join("gitdir"), &"it is missing")),
            There::NotKnown(e) => Err(not_known(&entry, &e)),
        };
    };
    // Somebody can have a worktree that is really called so.
    Ok(is_for(&entry, &names, path).then_some(away))
}

/// Git's folder for a worktree, by the text of the `.git` file in `folder`.
fn led_to(folder: &Path, link: &str) -> Option<PathBuf> {
    Some(folder.join(link.trim_end().strip_prefix("gitdir: ")?))
}

/// Whether git's folder `entry` is for the worktree `path`, by the text `names` of its `gitdir`.
fn is_for(entry: &Path, names: &str, path: &Path) -> bool {
    key(&entry.join(names.trim_end())) == key(&path.join(".git"))
}

/// Puts back what [`stopped`] finds. Whether there was something.
pub fn put_back(common_dir: &Path, path: &Path) -> Result<bool, String> {
    match stopped(common_dir, path)? {
        None => Ok(false),
        // Asked again: somebody else can have put it back since.
        Some(_) => put_back_here(&Alone::take(common_dir)?, path),
    }
}

fn put_back_here(alone: &Alone, path: &Path) -> Result<bool, String> {
    let Some(away) = stopped_here(alone, path)? else { return Ok(false) };
    crate::safe_remove::only_a_tests_own(&away)?;
    std::fs::rename(&away, path).map_err(|e| {
        format!(
            "an earlier removal stopped; its folder is whole in {} and could not be put back ({e}). Close the programs that use it, move it back to {} and run this again",
            away.display(),
            path.display()
        )
    })?;
    Ok(true)
}

/// Whether `folder`, whose owner record is `record`, is what is left of a worktree that git has forgotten, under the name that it had until
/// then. Only a removal of ours takes the `.git` of such a folder away. One with a `.git` is none, wherever that leads.
pub fn is_rest(folder: &Path, record: Option<&Record>) -> Result<bool, String> {
    let named = folder.file_name().is_some_and(|n| n.to_string_lossy().ends_with(LEAVING));
    if !named || record.is_none_or(|r| r.kind != Kind::Worktree) {
        return Ok(false);
    }
    match there(folder.join(".git").symlink_metadata()) {
        There::No => Ok(true),
        There::Yes(_) => Ok(false),
        There::NotKnown(e) => Err(format!("whether a worktree is left in it is not known ({e})")),
    }
}

/// Removes the worktree `path` of `repo`, whose git lock has the reason `locked`. `head` is the commit at which the caller found that nothing
/// in it is missing elsewhere. `Err`: why it stays, and where its folder is when that is not `path`. The caller holds what keeps others off it.
pub fn remove(repo: &Repo, path: &Path, head: &str, locked: Option<&str>) -> Result<(), String> {
    let alone = Alone::take(&repo.common_dir)?;
    if put_back_here(&alone, path)? {
        return Err(
            "an earlier removal of it had stopped; its folder is back in its place. Run this again, so that everything is asked again"
                .into(),
        );
    }
    let entry = entry_of(repo, path)?;
    nothing_lost(path)?;
    let away = leaving(path);
    match there(away.symlink_metadata()) {
        There::No => {}
        There::Yes(_) => take_rest(&away)?,
        There::NotKnown(e) => return Err(format!("whether {} is there is not known ({e})", away.display())),
    }
    std::fs::rename(path, &away).map_err(|e| {
        format!("nothing was changed: its folder could not be moved away ({e}). Close the programs that have a file in it open and run this again")
    })?;
    // Something may have been written or committed until the folder moved.
    nothing_lost(&away)
        .and_then(|()| same_commit(&away, head))
        .and_then(|()| forget(repo, path, &entry, locked))
        .map_err(|why| back(&alone, path, &entry, head, &why))?;
    // Nobody takes what is left for a stopped removal now.
    drop(alone);
    // It leads nowhere now. Without it the daily clean knows a rest for one.
    let unlinked = std::fs::remove_file(away.join(".git"));
    if let Err(e) = &unlinked {
        eprintln!("::warning::worktree: {} stays for now: {e}", away.join(".git").display());
    }
    if let Err(e) = delete_whole_folder(&away) {
        eprintln!(
            "::warning::worktree: {} is removed and git has forgotten it, but not all of its folder is deleted: {e}. Nobody needs that rest. \
             Close the programs that have a file in it open and delete it by hand{}",
            path.display(),
            // It takes no folder with a `.git`.
            if unlinked.is_ok() { ", or leave it to the daily clean" } else { "" }
        );
    }
    Ok(())
}

/// Makes the place at [`leaving`] free, when what lies there is a rest.
fn take_rest(away: &Path) -> Result<(), String> {
    let stays = |why: &str| {
        format!(
            "{} is left of an earlier removal{why}. Look whether anybody needs something in it, delete it by hand and run this again",
            away.display()
        )
    };
    let record = crate::disk::record::read(away).map_err(|e| stays(&format!(", and its owner record is unreadable ({e})")))?;
    if !is_rest(away, record.as_ref()).map_err(|e| stays(&format!("; {e}")))? {
        return Err(stays(""));
    }
    delete_whole_folder(away).map_err(|e| stays(&format!(" and could not be deleted ({e})")))
}

/// Undoes the move of a removal that stays, and says so: `why`, and where the folder is now.
fn back(_: &Alone, path: &Path, entry: &Path, head: &str, why: &str) -> String {
    let away = leaving(path);
    let moved = match there(path.symlink_metadata()) {
        There::No => std::fs::rename(&away, path).map_err(|e| format!("it could not be put back ({e})")),
        There::Yes(_) => Err(format!("somebody made {} again meanwhile", path.display())),
        There::NotKnown(e) => Err(format!("whether {} is free is not known ({e})", path.display())),
    };
    let listed = match there(entry.join("gitdir").symlink_metadata()) {
        There::Yes(_) => String::new(),
        There::No | There::NotKnown(_) => format!(
            ". Git can't find its own folder for it any more ({}): copy what you need, and make a worktree of its commit {head} again",
            entry.display()
        ),
    };
    match moved {
        Ok(()) => {
            if matches!(there(entry.join("locked").symlink_metadata()), There::Yes(_)) {
                let _ = std::fs::remove_file(path.join(".git"));
            }
            format!("{why}; its folder is back and nothing of it was deleted{listed}")
        }
        Err(e) => format!(
            "{why}; nothing of its folder was deleted, but it stays in {}: {e}. Move the right one to {} and run this again{listed}",
            away.display(),
            path.display()
        ),
    }
}

/// A commit without a branch has no name but the worktree's, and that goes with it.
fn same_commit(folder: &Path, head: &str) -> Result<(), String> {
    let now = git_at(folder)
        .commit_id("HEAD")
        .map_err(|e| format!("whether somebody has committed in it meanwhile is not known ({e})"))?;
    if now.as_deref() == Some(head) {
        return Ok(());
    }
    Err(format!(
        "it was at {head} when it was judged, and now it is at {}. Push what is new and run this again",
        now.as_deref().unwrap_or("no commit")
    ))
}

/// What git asks before it deletes, and what it overlooks. Git itself is not asked: it looks at a folder only in its old place.
fn nothing_lost(folder: &Path) -> Result<(), String> {
    hidden_work(folder)?;
    let open = git_at(folder)
        .uncommitted(&[])
        .map_err(|e| format!("git could not say whether {} has changed files ({e})", folder.display()))?;
    match open.first() {
        None => Ok(()),
        Some(first) => Err(format!(
            "{} file(s) in it are in no commit: {}. Commit and push them, or delete what nobody needs, and run this again",
            open.len(),
            first.trim()
        )),
    }
}

/// The folder in which `repo` keeps the worktree `path`. It is refused when the two don't lead to each other: then the folder is another
/// worktree's, or the main checkout.
fn entry_of(repo: &Repo, path: &Path) -> Result<PathBuf, String> {
    // A link would go, and the folder that it leads to would stay without its git.
    let is = path
        .symlink_metadata()
        .map_err(|e| format!("what is in its place is not known ({e})"))?;
    if is.is_symlink() {
        return Err(format!(
            "its place is a link to {0}. Put the folder itself there, or run `git worktree repair` in {0} and remove that one",
            canonical(path).display()
        ));
    }
    let read =
        |file: &Path| std::fs::read_to_string(file).map_err(|e| format!("whose worktree it is is not known: {}: {e}", file.display()));
    let link = read(&path.join(".git"))?;
    let entry = led_to(path, &link).ok_or_else(|| format!("{} names no worktree", path.join(".git").display()))?;
    let home = entry.parent().map(key);
    if home != Some(key(&repo.common_dir.join("worktrees"))) {
        return Err(format!("it is no worktree of this repository: its git is in {}", entry.display()));
    }
    let names = read(&entry.join("gitdir"))?;
    if !is_for(&entry, &names, path) {
        return Err(format!(
            "git has another folder for it, {}. `git worktree repair` in the right one of the two settles that",
            names.trim_end()
        ));
    }
    match there(entry.join("modules").symlink_metadata()) {
        // Resolved, because it may be named from the folder, and that goes away.
        There::No => Ok(canonical(&entry)),
        There::Yes(_) => Err("it has submodules, and their git would go with it".into()),
        There::NotKnown(e) => Err(format!("whether it has submodules is not known ({e})")),
    }
}

/// Lets git forget the worktree, whose folder has been moved away. Never `git worktree prune`: that forgets every worktree whose folder can't
/// be found at that moment, also one on a disk that is not there.
fn forget(repo: &Repo, path: &Path, entry: &Path, locked: Option<&str>) -> Result<(), String> {
    let (git, place) = (repo.git(), path.display().to_string());
    if locked.is_some()
        && let Err(e) = git.text(&["worktree", "unlock", &place])
    {
        return Err(format!(
            "git would not unlock it: {}{}",
            said(&e),
            lock_again(repo, &place, entry, locked)
        ));
    }
    let Err(e) = git.text(&["worktree", "remove", &place]) else {
        return Ok(());
    };
    // The answer can be bad and the work done: the entry says it.
    match there(entry.symlink_metadata()) {
        There::No => Ok(()),
        There::Yes(_) | There::NotKnown(_) => Err(format!(
            "git would not forget it: {}{}",
            said(&e),
            lock_again(repo, &place, entry, locked)
        )),
    }
}

fn said(e: &crate::git::GitError) -> String {
    let words = e.stderr.trim();
    if words.is_empty() {
        "it gave no reason".into()
    } else {
        words.into()
    }
}

/// Puts the git lock back, when it is off. What to say of it.
fn lock_again(repo: &Repo, place: &str, entry: &Path, locked: Option<&str>) -> String {
    let Some(reason) = locked else { return String::new() };
    // Git's file for the lock says it, whatever the answers were.
    let is_on = || matches!(there(entry.join("locked").symlink_metadata()), There::Yes(_));
    if is_on() {
        return String::new();
    }
    let locked = repo.git().text(&["worktree", "lock", "--reason", reason, place]);
    if is_on() {
        return "; the lock was put back".into();
    }
    let why = locked.err().map_or("git named no error".into(), |e| said(&e));
    format!("; the lock could NOT be put back ({why}): run `git worktree lock --reason \"{reason}\" {place}`")
}

#[cfg(test)]
mod tests {
    use super::super::git::{Folder, worktrees};
    use super::super::inventory::{clean_in, tests::repo_with_worktree};
    use super::super::ops::{Caller, DropOptions, drop_own};
    use super::super::owners::OwnerStore;
    use super::super::pool::{self, Kept};
    use super::*;
    use crate::git_played::{Bad, Heard, MEANWHILE, Plan, watch, watch_hearing};
    use std::collections::BTreeMap;

    /// Every file below `dir` with its content, git's own left out.
    fn files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut found = BTreeMap::new();
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.ends_with(".git") || p.ends_with("origin.git") {
                continue;
            }
            if p.symlink_metadata().unwrap().is_dir() {
                found.extend(files(&p));
            } else {
                found.insert(p.clone(), std::fs::read(&p).unwrap());
            }
        }
        found
    }

    /// What git says of the worktree `wt` now; `None`: it has forgotten it.
    fn listed(repo: &Repo, wt: &Path) -> Option<(Option<String>, Folder)> {
        let of = worktrees(repo).unwrap();
        of.into_iter()
            .find(|w| Path::new(&w.path).file_name() == wt.file_name())
            .map(|w| (w.locked, w.folder))
    }

    fn drop_it(repo: &Repo, wt: &Path) -> Result<(), String> {
        let locked = listed(repo, wt).and_then(|(l, _)| l);
        remove_it(repo, wt, locked.as_deref()).map(drop).map_err(|Kept(why)| why)
    }

    /// The one removal, for a caller that has judged the commit of `origin/other`.
    fn remove_it(repo: &Repo, wt: &Path, locked: Option<&str>) -> Result<pool::Removed, Kept> {
        // Not through [`watch`]: the caller has asked before.
        let head = crate::base_ref::fixture::git(&repo.primary, &["rev-parse", "origin/other"]);
        pool::remove(repo, wt.to_str().unwrap(), head.trim(), locked)
    }

    /// A worktree with a lock, a folder in it, and a second worktree beside it.
    fn fixture() -> (tempfile::TempDir, Repo, PathBuf) {
        let (d, repo, wt) = repo_with_worktree("other");
        std::fs::create_dir(wt.join("d")).unwrap();
        std::fs::write(wt.join("d/f"), "x").unwrap();
        let (git, other) = (git_at(&wt), wt.with_file_name("neighbour"));
        git.text(&["add", "."]).unwrap();
        git.text(&["commit", "-q", "-m", "chore: a folder"]).unwrap();
        git.text(&["push", "-q", "origin", "HEAD:refs/heads/other"]).unwrap();
        repo.git().text(&["fetch", "-q", "origin"]).unwrap();
        let other = other.to_str().unwrap();
        repo.git().text(&["worktree", "add", "-q", "--detach", other, "HEAD"]).unwrap();
        repo.git()
            .text(&["worktree", "lock", "--reason", "mine", wt.to_str().unwrap()])
            .unwrap();
        (d, repo, wt)
    }

    /// Git deleted a part of the folder, its `.git` too, forgot the worktree, and was quoted with "git would not remove it".
    #[cfg(unix)]
    #[test]
    fn a_file_that_cannot_be_deleted_leaves_a_removed_worktree_and_a_named_rest() {
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
        }
        let (_d, repo, wt) = fixture();
        let rights = paddock_testkit::shut_folder(&wt.join("d"), 0o555);
        let done = drop_it(&repo, &wt);
        let (still, rest) = (listed(&repo, &wt), crate::safe_remove::going(&leaving(&wt)));
        let there = (
            wt.try_exists().unwrap(),
            rest.join("d/f").try_exists().unwrap(),
            rest.join(".git").try_exists().unwrap(),
        );
        drop(rights);
        assert_eq!((done, still), (Ok(()), None));
        assert_eq!(
            there,
            (false, true, false),
            "the worktree's place is free, and the rest is no checkout"
        );
    }

    /// Every file below `dir` with its content.
    fn all_files(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
        let mut found = BTreeMap::new();
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.symlink_metadata().unwrap().is_dir() {
                found.extend(all_files(&p));
            } else {
                found.insert(p.clone(), std::fs::read(&p).unwrap());
            }
        }
        found
    }

    /// Each call to git of a removal ends badly once, and once all after it do too. Whatever the answer was: either the worktree is gone, for git
    /// too, or its folder is whole and in its place and the words don't deny it. Nothing beside it goes. And the next run ends the work.
    ///
    /// Git's own folder for the worktree says whether git still has it, and with which lock. That folder is put back for each round, and the looks
    /// at an unchanged folder are asked once: so a round starts git only for what changes something.
    #[test]
    fn no_bad_answer_of_git_takes_a_part_of_a_worktree() {
        let (d, repo, wt) = fixture();
        let locked = Some("mine".to_string());
        let entry = entry_of(&repo, &wt).unwrap();
        let head = crate::base_ref::fixture::git(&repo.primary, &["rev-parse", "origin/other"]);
        let lock_file = entry.join("locked");
        let lock = || match there(std::fs::read_to_string(&lock_file)) {
            There::Yes(text) => Some(text.trim_end().to_string()),
            There::No => None,
            There::NotKnown(e) => panic!("{e}"),
        };
        assert_eq!(
            (listed(&repo, &wt), lock()),
            (Some((locked.clone(), Folder::There)), locked.clone()),
            "git reads the lock from that file"
        );
        let before = files(d.path());
        let beside: BTreeMap<_, _> = before.clone().into_iter().filter(|(p, _)| !p.starts_with(&wt)).collect();
        let (of_folder, of_git) = (all_files(&wt), all_files(&entry));
        let start_again = || {
            for (file, text) in of_folder.iter().chain(&of_git) {
                std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                std::fs::write(file, text).unwrap();
            }
            assert!(
                files(d.path()) == before && all_files(&entry) == of_git,
                "each round starts the same"
            );
        };
        let mut heard = Heard::once_but(&["worktree"]);
        let mut run = |plan, lock: Option<&str>| {
            watch_hearing(&mut heard, plan, || {
                pool::remove(&repo, wt.to_str().unwrap(), head.trim(), lock)
                    .map(drop)
                    .map_err(|Kept(why)| why)
            })
        };
        let (done, calls) = run(None, locked.as_deref());
        assert!(done.is_ok(), "the run without a fault: {calls:?}");
        for needed in ["other: status", "other.leaving: status", "worktree unlock", "worktree remove"] {
            assert!(calls.iter().any(|c| c.contains(needed)), "{needed} is not in {calls:?}");
        }
        assert_eq!(
            (listed(&repo, &wt), entry.try_exists().unwrap()),
            (None, false),
            "git reads that from its folder"
        );
        let gone = |what: &str| {
            assert_eq!(files(d.path()), beside, "{what}");
            assert!(!entry.try_exists().unwrap(), "{what}");
        };
        gone("the run without a fault");
        let mut rounds = 0;
        for (at, call) in calls.iter().enumerate() {
            for how in Bad::ALL {
                for and_all_after in [false, true] {
                    start_again();
                    rounds += 1;
                    let what = format!("{how:?} at {at} ({call}), all after: {and_all_after}");
                    let (done, seen) = run(Some(Plan { at, and_all_after, how }), locked.as_deref());
                    match done {
                        Ok(()) => gone(&what),
                        Err(why) => {
                            assert_eq!(files(d.path()), before, "{what}: {why}");
                            assert_eq!(all_files(&wt), of_folder, "{what}: its link to git is there too: {why}");
                            let now = lock();
                            assert!(now == locked || why.contains("could NOT be put back"), "{what}: {why}");
                            assert!(!why.contains("could NOT") || now.is_none(), "{what}: {why}");
                            let mut git_has = all_files(&entry);
                            git_has.insert(lock_file.clone(), of_git[&lock_file].clone());
                            assert_eq!(git_has, of_git, "{what}: git's folder is as it was, but for the lock");
                            // With its lock everything is as before the run without a fault, and that one ended the work.
                            if now.is_none() {
                                assert_eq!(run(None, None).0, Ok(()), "{what}: the run after it");
                                gone(&what);
                            }
                        }
                    }
                    // Nothing was asked after it, so "all after" is the same round.
                    if seen.len() == at + 1 {
                        break;
                    }
                }
            }
        }
        // Each start takes long on Windows, and a test that takes 15 minutes is stopped.
        eprintln!("{rounds} rounds, {} starts of git, calls: {calls:?}", heard.started);
        assert!(heard.started <= 3 * rounds, "{} starts of git in {rounds} rounds", heard.started);
    }

    /// The look before the move found nothing new, and the one after it does.
    #[test]
    fn a_file_written_while_the_folder_moves_keeps_the_worktree() {
        let (_d, repo, wt) = fixture();
        let (_, calls) = watch(None, || remove_it(&repo, &wt, Some("mine")).map(drop));
        let first = calls.iter().position(|c| c.starts_with("other.leaving: ")).unwrap();
        let (_d, repo, wt) = fixture();
        let plan = Plan {
            at: first,
            and_all_after: false,
            how: Bad::Written,
        };
        let (done, _) = watch(Some(plan), || remove_it(&repo, &wt, Some("mine")).map(drop));
        let Err(Kept(why)) = done else { panic!("the new file is gone") };
        assert!(why.contains(MEANWHILE) && why.contains("its folder is back"), "{why}");
        assert!(wt.join(MEANWHILE).try_exists().unwrap() && !leaving(&wt).try_exists().unwrap());
        assert_eq!(listed(&repo, &wt), Some((Some("mine".into()), Folder::There)));
    }

    /// The program ended between the move and git's forgetting, and something was written since.
    #[test]
    fn a_removal_that_stopped_half_way_is_undone_and_everything_is_asked_again() {
        let (_d, repo, wt) = fixture();
        assert_eq!(put_back(&repo.common_dir, &wt), Ok(false), "nothing has stopped");
        std::fs::rename(&wt, leaving(&wt)).unwrap();
        std::fs::write(leaving(&wt).join("new.txt"), "x").unwrap();
        assert_eq!(stopped(&repo.common_dir, &wt), Ok(Some(leaving(&wt))));
        let why = drop_it(&repo, &wt).unwrap_err();
        assert!(why.contains("its folder is back in its place"), "{why}");
        let why = drop_it(&repo, &wt).unwrap_err();
        assert!(why.contains("new.txt"), "{why}");
        std::fs::remove_file(wt.join("new.txt")).unwrap();
        assert_eq!(drop_it(&repo, &wt), Ok(()));
        // What git has forgotten is a rest and no stopped removal.
        std::fs::create_dir(leaving(&wt)).unwrap();
        assert_eq!(stopped(&repo.common_dir, &wt), Ok(None));
        std::fs::write(leaving(&wt).join(".git"), "gitdir: /no/such/entry\n").unwrap();
        assert_eq!(stopped(&repo.common_dir, &wt), Ok(None));
        std::fs::write(leaving(&wt).join(".git"), "odd").unwrap();
        assert!(stopped(&repo.common_dir, &wt).unwrap_err().contains("is not known"));
    }

    /// A removal works on a worktree: its folder lies at the other name, and nobody else takes it for one that stopped.
    #[test]
    fn nobody_puts_back_the_folder_of_a_removal_that_works() {
        let (_d, repo, wt) = fixture();
        let works = Alone::take(&repo.common_dir).unwrap();
        let why = remove_it(&repo, &wt, None).err().expect("one removal at a time").0;
        assert!(why.contains("the removal of a worktree") && wt.try_exists().unwrap(), "{why}");
        std::fs::rename(&wt, leaving(&wt)).unwrap();
        for dry_run in [false, true] {
            let said = clean(&repo, dry_run);
            assert!(said.contains("the removal of a worktree") && !said.contains("stopped"), "{said}");
        }
        assert!(put_back(&repo.common_dir, &wt).is_err() && leaving(&wt).try_exists().unwrap());
        drop(works);
        assert!(clean(&repo, false).contains("its folder is back"));
    }

    fn clean(repo: &Repo, dry_run: bool) -> String {
        let nobody = Caller { agent: None };
        clean_in(repo, "HEAD", dry_run, None, &nobody, Ok(Vec::new()), &|_| None)
            .unwrap()
            .text
    }

    /// A worktree whose removal stopped after the folder was moved.
    fn stopped_one() -> (tempfile::TempDir, Repo, PathBuf) {
        let (d, repo, wt) = fixture();
        std::fs::rename(&wt, leaving(&wt)).unwrap();
        (d, repo, wt)
    }

    fn is_back(wt: &Path) -> bool {
        wt.join("d/f").try_exists().unwrap() && !leaving(wt).try_exists().unwrap()
    }

    /// Each command that meets a stopped removal undoes it before it asks anything else. A dry run only says it.
    #[test]
    fn clean_undoes_a_stopped_removal_first() {
        let (_d, repo, wt) = stopped_one();
        let said = clean(&repo, true);
        assert!(said.contains("its folder is whole in") && !is_back(&wt), "{said}");
        let said = clean(&repo, false);
        assert!(said.contains("its folder is back") && is_back(&wt), "{said}");
    }

    #[test]
    fn drop_undoes_a_stopped_removal_first() {
        let (_d, repo, wt) = stopped_one();
        let me = Caller::resolve(Some("me"), None, &|_| None).unwrap();
        OwnerStore::open(&repo.common_dir)
            .update(|map| map.claim(&key(&wt), "me", "implementer", "t"))
            .unwrap();
        let drop_own = |dry_run| {
            let opts = DropOptions { kept_in: None, dry_run };
            drop_own(&repo, &me, &wt, &opts, &|_| None)
        };
        let why = drop_own(true).unwrap_err().to_string();
        assert!(why.contains("its folder is whole in") && !is_back(&wt), "{why}");
        std::fs::write(leaving(&wt).join("new.txt"), "x").unwrap();
        let why = drop_own(false).unwrap_err().to_string();
        assert!(why.contains("uncommitted changes") && is_back(&wt), "{why}");
        std::fs::remove_file(wt.join("new.txt")).unwrap();
        drop_own(false).unwrap();
        assert!(!wt.try_exists().unwrap());
    }

    #[test]
    fn a_landing_slot_is_taken_with_its_folder_back() {
        let (_d, repo, wt) = stopped_one();
        let (root, lock) = (wt.parent().unwrap(), wt.with_extension("lock"));
        let taken = pool::take(&repo, root, "other", &lock, "test", "HEAD", &mut || panic!("it is made"));
        assert!(matches!(taken, Ok(pool::Taken::Ready { made: false, .. })) && is_back(&wt));
    }

    /// No branch leads to it, and the folder is clean again.
    #[test]
    fn a_commit_made_after_the_worktree_was_judged_keeps_it() {
        let (_d, repo, wt) = fixture();
        let git = git_at(&wt);
        git.text(&["switch", "-q", "--detach"]).unwrap();
        git.text(&["commit", "-q", "--allow-empty", "-m", "chore: meanwhile"]).unwrap();
        let why = remove_it(&repo, &wt, Some("mine")).err().expect("the commit is nowhere else").0;
        assert!(why.contains("when it was judged") && why.contains("its folder is back"), "{why}");
        assert_eq!(listed(&repo, &wt), Some((Some("mine".into()), Folder::There)));
    }

    /// On Windows one open file is enough; elsewhere the folder around it can't be written to.
    #[test]
    fn a_folder_that_cannot_be_moved_away_stays_whole() {
        let (_d, repo, wt) = fixture();
        let before = files(&wt);
        #[cfg(windows)]
        let held = {
            use std::os::windows::fs::OpenOptionsExt;
            // Others may read it (FILE_SHARE_READ), because git does that first; it only can't be moved or deleted.
            std::fs::OpenOptions::new().read(true).share_mode(1).open(wt.join("d/f")).unwrap()
        };
        #[cfg(unix)]
        let held = {
            if !paddock_testkit::file_rights_hold() {
                paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
            }
            paddock_testkit::shut_folder(wt.parent().unwrap(), 0o555)
        };
        let done = drop_it(&repo, &wt);
        drop(held);
        assert!(done.unwrap_err().contains("nothing was changed"));
        assert_eq!(files(&wt), before);
        assert_eq!(listed(&repo, &wt), Some((Some("mine".into()), Folder::There)));
        assert_eq!(drop_it(&repo, &wt), Ok(()));
        assert!(!wt.try_exists().unwrap());
    }

    /// The name of a folder that is moved away can be taken: by a rest of ours, which goes, or by something else, which stays.
    #[test]
    fn only_a_rest_of_ours_makes_way() {
        let (_d, repo, wt) = fixture();
        let there = leaving(&wt);
        let owned = |kind| crate::disk::record::write(&there, &Record::new(kind, "implementer:t")).unwrap();
        std::fs::create_dir(&there).unwrap();
        std::fs::write(there.join("f"), "x").unwrap();
        for what in ["no record", "another kind", "a .git"] {
            match what {
                "another kind" => owned(Kind::Build),
                "a .git" => {
                    owned(Kind::Worktree);
                    std::fs::write(there.join(".git"), "gitdir: /no/such/entry\n").unwrap();
                }
                _ => {}
            }
            let why = drop_it(&repo, &wt).unwrap_err();
            assert!(why.contains("is left of an earlier removal"), "{what}: {why}");
            assert!(
                there.join("f").try_exists().unwrap() && wt.join("d/f").try_exists().unwrap(),
                "{what}"
            );
        }
        std::fs::remove_file(there.join(".git")).unwrap();
        assert_eq!(drop_it(&repo, &wt), Ok(()));
        assert!(!there.try_exists().unwrap() && !wt.try_exists().unwrap());
    }

    /// A worktree that is really called so is nobody's stopped removal, and git's folder that lost its file is not "nothing".
    #[test]
    fn a_folder_of_that_name_is_asked_whose_it_is() {
        let (_d, repo, wt) = fixture();
        std::fs::rename(&wt, leaving(&wt)).unwrap();
        let entry = repo.common_dir.join("worktrees").join("other");
        let names = std::fs::read_to_string(entry.join("gitdir")).unwrap();
        std::fs::write(entry.join("gitdir"), leaving(&wt).join(".git").to_str().unwrap()).unwrap();
        assert_eq!(stopped(&repo.common_dir, &wt), Ok(None));
        std::fs::remove_file(entry.join("gitdir")).unwrap();
        assert!(stopped(&repo.common_dir, &wt).unwrap_err().contains("is not known"));
        std::fs::write(entry.join("gitdir"), names).unwrap();
        assert_eq!(stopped(&repo.common_dir, &wt), Ok(Some(leaving(&wt))));
    }

    /// What a removal says when it stays names both places as they are.
    #[test]
    fn a_removal_that_stays_says_where_the_folder_is() {
        let (_d, repo, wt) = fixture();
        let entry = repo.common_dir.join("worktrees").join("other");
        let alone = Alone::take(&repo.common_dir).unwrap();
        std::fs::rename(&wt, leaving(&wt)).unwrap();
        std::fs::create_dir(&wt).unwrap();
        let said = back(&alone, &wt, &entry, "abc", "why");
        assert!(
            said.contains("meanwhile") && said.contains("other.leaving") && !said.contains("abc"),
            "{said}"
        );
        std::fs::rename(&wt, wt.with_file_name("somebodys")).unwrap();
        std::fs::remove_file(entry.join("gitdir")).unwrap();
        let said = back(&alone, &wt, &entry, "abc", "why");
        assert!(said.contains("its folder is back") && said.contains("its commit abc"), "{said}");
        assert!(wt.join("d/f").try_exists().unwrap());
    }

    /// Git can't delete its own entry: the folder is back, whole. With the rights again the worktree can go.
    #[cfg(unix)]
    #[test]
    fn a_worktree_that_git_cannot_forget_keeps_its_folder() {
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
        }
        let (_d, repo, wt) = fixture();
        repo.git().text(&["worktree", "unlock", wt.to_str().unwrap()]).unwrap();
        let before = files(&wt);
        let rights = paddock_testkit::shut_folder(&repo.common_dir.join("worktrees").join("other"), 0o555);
        let done = drop_it(&repo, &wt);
        drop(rights);
        let why = done.unwrap_err();
        assert!(
            why.contains("git would not forget it") && why.contains("its folder is back"),
            "{why}"
        );
        assert_eq!(files(&wt), before);
        assert_eq!(drop_it(&repo, &wt), Ok(()));
        assert!(!wt.try_exists().unwrap());
    }

    /// Two folders that don't lead to each other, and the main checkout.
    #[test]
    fn only_a_folder_that_git_has_for_this_worktree_is_moved() {
        let (_d, repo, wt) = fixture();
        let neighbour = wt.with_file_name("neighbour");
        assert!(entry_of(&repo, &repo.primary).is_err());
        std::fs::copy(neighbour.join(".git"), wt.join(".git")).unwrap();
        let why = remove(&repo, &wt, "0", None).unwrap_err();
        assert!(why.contains("git has another folder for it"), "{why}");
        std::fs::write(
            wt.join(".git"),
            format!("gitdir: {}\n", repo.common_dir.join("elsewhere/other").display()),
        )
        .unwrap();
        assert!(entry_of(&repo, &wt).unwrap_err().contains("no worktree of this repository"));
        assert!(wt.join("d/f").try_exists().unwrap() && neighbour.join(".git").try_exists().unwrap());
    }

    /// The git of a submodule lies in git's folder for the worktree and would go with it.
    #[test]
    fn a_worktree_with_a_submodule_stays() {
        let (_d, repo, wt) = fixture();
        let modules = repo.common_dir.join("worktrees").join("other").join("modules");
        std::fs::create_dir(&modules).unwrap();
        assert!(drop_it(&repo, &wt).unwrap_err().contains("submodules"));
        assert!(wt.join("d/f").try_exists().unwrap());
    }

    /// The link would go alone, and the folder stay without its git.
    #[cfg(unix)]
    #[test]
    fn a_worktree_behind_a_link_stays() {
        let (_d, repo, wt) = fixture();
        let real = wt.with_file_name("moved");
        std::fs::rename(&wt, &real).unwrap();
        std::os::unix::fs::symlink(&real, &wt).unwrap();
        let why = drop_it(&repo, &wt).unwrap_err();
        assert!(why.contains("is a link to") && real.join(".git").try_exists().unwrap(), "{why}");
        assert!(wt.join("d/f").try_exists().unwrap());
    }
}
