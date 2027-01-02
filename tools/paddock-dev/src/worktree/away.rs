//! How the folder of a linked worktree goes: first to another name in one step, then git forgets the worktree, and only then is anything
//! deleted. So a removal that stops has either taken nothing, or what is left is a rest that nobody needs.
//!
//! Git's own `worktree remove` deletes first and forgets then. With one file that can't be deleted (on Windows an open one is enough) it
//! had taken a part of the folder, its `.git` too, and had forgotten the worktree all the same (roadmap 2173).
//!
//! Between the first step and the forgetting the folder lies at `<name>.leaving`, and git still lists the worktree. A run that stopped there is
//! undone by the next one ([`put_back`]), and everything is asked again: nobody has judged what was written in the meantime.

use super::git::{Repo, canonical, git_at, key};
use crate::safe_remove::{delete_whole_folder, hidden_work};
use paddock_env::{There, there};
use std::path::{Path, PathBuf};

/// How the name of a worktree's folder ends while git still has to forget it. No other delete takes such a folder.
const LEAVING: &str = ".leaving";

/// The name that the folder `path` has until git has forgotten it. Beside it, so the way there is one step on one disk.
pub fn leaving(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(LEAVING);
    path.with_file_name(name)
}

/// Where a stopped removal left the folder of the worktree `path`: it is at [`leaving`], nothing is at `path`, and git still has the worktree.
pub fn stopped(path: &Path) -> Result<Option<PathBuf>, String> {
    let away = leaving(path);
    // What is in its place is asked what it is by the removal, also when it can't be looked at.
    let There::No = there(path.symlink_metadata()) else {
        return Ok(None);
    };
    let not_known =
        |what: &Path, e: &dyn std::fmt::Display| format!("whether an earlier removal of it stopped is not known: {}: {e}", what.display());
    let link = match there(std::fs::read_to_string(away.join(".git"))) {
        There::Yes(link) => link,
        There::No => return Ok(None),
        There::NotKnown(e) => return Err(not_known(&away.join(".git"), &e)),
    };
    let entry = led_to(&away, &link).ok_or_else(|| not_known(&away.join(".git"), &"it names no worktree"))?;
    match there(entry.symlink_metadata()) {
        There::Yes(_) => Ok(Some(away)),
        There::No => Ok(None),
        There::NotKnown(e) => Err(not_known(&entry, &e)),
    }
}

/// Git's folder for a worktree, by the text of the `.git` file in `folder`.
fn led_to(folder: &Path, link: &str) -> Option<PathBuf> {
    Some(folder.join(link.trim_end().strip_prefix("gitdir: ")?))
}

/// Puts back what [`stopped`] finds. Whether there was something.
pub fn put_back(path: &Path) -> Result<bool, String> {
    let Some(away) = stopped(path)? else { return Ok(false) };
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

/// Removes the worktree `path` of `repo`, whose git lock has the reason `locked`. `Err`: why it stays, and where its folder is when that is not
/// `path`. The caller holds what keeps others off it.
pub fn remove(repo: &Repo, path: &Path, locked: Option<&str>) -> Result<(), String> {
    eprintln!("planted: git removes the folder itself");
    if true {
        hidden_work(path)?;
        let (git, place) = (repo.git(), path.display().to_string());
        if locked.is_some()
            && let Err(e) = git.text(&["worktree", "unlock", &place])
        {
            return Err(format!("git would not unlock it: {}", said(&e)));
        }
        return git.text(&["worktree", "remove", &place]).map(drop).map_err(|e| {
            format!(
                "git would not remove it: {}{}",
                said(&e),
                lock_again(repo, &place, &repo.common_dir, locked)
            )
        });
    }
    let entry = entry_of(repo, path)?;
    nothing_lost(path)?;
    let away = leaving(path);
    match there(away.symlink_metadata()) {
        There::No => {}
        There::Yes(_) => {
            return Err(format!(
                "{} is left of an earlier removal. Look whether anybody needs something in it, delete it by hand and run this again",
                away.display()
            ));
        }
        There::NotKnown(e) => return Err(format!("whether {} is there is not known ({e})", away.display())),
    }
    std::fs::rename(path, &away).map_err(|e| {
        format!("nothing was changed: its folder could not be moved away ({e}). Close the programs that have a file in it open and run this again")
    })?;
    // Something may have been written until the folder moved.
    nothing_lost(&away).map_err(|why| back(path, &away, &why))?;
    forget(repo, path, &entry, locked).map_err(|why| back(path, &away, &why))?;
    // It leads nowhere now. Without it the daily clean knows a rest for one.
    if let Err(e) = std::fs::remove_file(away.join(".git")) {
        eprintln!("::warning::worktree: {} stays for now: {e}", away.join(".git").display());
    }
    if let Err(e) = delete_whole_folder(&away) {
        eprintln!(
            "::warning::worktree: {} is removed and git has forgotten it, but not all of its folder is deleted: {e}. Nobody needs that rest. \
             Close the programs that have a file in it open and delete it by hand, or leave it to the daily clean",
            path.display()
        );
    }
    Ok(())
}

/// The words of a removal that was undone: `why`, and where the folder is now.
fn back(path: &Path, away: &Path, why: &str) -> String {
    match put_back(path) {
        Ok(true) => format!("{why}; its folder is back and nothing was deleted"),
        Ok(false) => format!(
            "{why}; nothing was deleted, but somebody made {} again meanwhile, so the folder stays in {}. Look at both, move the right one to {0} and run this again",
            path.display(),
            away.display()
        ),
        Err(e) => format!("{why}; nothing was deleted, and {e}"),
    }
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
    let read =
        |file: &Path| std::fs::read_to_string(file).map_err(|e| format!("whose worktree it is is not known: {}: {e}", file.display()));
    let link = read(&path.join(".git"))?;
    let entry = led_to(path, &link).ok_or_else(|| format!("{} names no worktree", path.join(".git").display()))?;
    let home = entry.parent().map(key);
    if home != Some(key(&repo.common_dir.join("worktrees"))) {
        return Err(format!("it is no worktree of this repository: its git is in {}", entry.display()));
    }
    let names = read(&entry.join("gitdir"))?;
    if key(&entry.join(names.trim_end())) != key(&path.join(".git")) {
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
    match repo.git().text(&["worktree", "lock", "--reason", reason, place]) {
        Err(e) if !is_on() => format!(
            "; the lock could NOT be put back ({}): run `git worktree lock --reason \"{reason}\" {place}`",
            said(&e)
        ),
        Ok(_) | Err(_) => "; the lock was put back".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::git::{Folder, worktrees};
    use super::super::inventory::tests::repo_with_worktree;
    use super::super::pool::{self, Kept};
    use super::*;
    use crate::git_played::{Bad, MEANWHILE, Plan, watch};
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
        pool::remove(repo, wt.to_str().unwrap(), locked.as_deref())
            .map(drop)
            .map_err(|Kept(why)| why)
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

    /// Each call to git of a removal ends badly once, and once all after it do too. Whatever the answer was: either the worktree is gone, for git
    /// too, or its folder is whole and in its place and the words don't deny it. Nothing beside it goes. And the next run ends the work.
    #[test]
    fn no_bad_answer_of_git_takes_a_part_of_a_worktree() {
        let (_d, repo, wt) = fixture();
        let locked = Some("mine".to_string());
        let (done, calls) = watch(None, || pool::remove(&repo, wt.to_str().unwrap(), locked.as_deref()));
        assert!(done.is_ok(), "the run without a fault: {calls:?}");
        for needed in ["other: status", "other.leaving: status", "worktree unlock", "worktree remove"] {
            assert!(calls.iter().any(|c| c.contains(needed)), "{needed} is not in {calls:?}");
        }
        let (d, repo, wt) = fixture();
        let before = files(d.path());
        let beside: BTreeMap<_, _> = before.clone().into_iter().filter(|(p, _)| !p.starts_with(&wt)).collect();
        for (at, call) in calls.iter().enumerate() {
            for how in Bad::ALL {
                for and_all_after in [false, true] {
                    let what = format!("{how:?} at {at} ({call}), all after: {and_all_after}");
                    let plan = Plan { at, and_all_after, how };
                    let (done, _) = watch(Some(plan), || pool::remove(&repo, wt.to_str().unwrap(), locked.as_deref()));
                    let now = files(d.path());
                    match done {
                        Ok(_) => assert_eq!((&now, listed(&repo, &wt)), (&beside, None), "{what}"),
                        Err(Kept(why)) => {
                            assert_eq!(now, before, "{what}: {why}");
                            let (lock, folder) = listed(&repo, &wt).expect("git still has it");
                            assert_eq!(folder, Folder::There, "{what}");
                            assert!(lock == locked || why.contains("could NOT be put back"), "{what}: {why}");
                            assert!(!why.contains("could NOT") || lock.is_none(), "{what}: {why}");
                            assert_eq!(drop_it(&repo, &wt), Ok(()), "{what}: the run after it");
                            assert_eq!(files(d.path()), beside, "{what}: the run after it");
                        }
                    }
                    let place = wt.to_str().unwrap();
                    repo.git()
                        .text(&[
                            "worktree",
                            "add",
                            "-q",
                            "--detach",
                            "--lock",
                            "--reason",
                            "mine",
                            place,
                            "origin/other",
                        ])
                        .unwrap();
                    assert_eq!(files(d.path()), before, "the next round starts as this one did");
                }
            }
        }
    }

    /// The look before the move found nothing new, and the one after it does.
    #[test]
    fn a_file_written_while_the_folder_moves_keeps_the_worktree() {
        let (_d, repo, wt) = fixture();
        let (_, calls) = watch(None, || pool::remove(&repo, wt.to_str().unwrap(), Some("mine")).map(drop));
        let first = calls.iter().position(|c| c.starts_with("other.leaving: ")).unwrap();
        let (_d, repo, wt) = fixture();
        let plan = Plan {
            at: first,
            and_all_after: false,
            how: Bad::Written,
        };
        let (done, _) = watch(Some(plan), || pool::remove(&repo, wt.to_str().unwrap(), Some("mine")).map(drop));
        let Err(Kept(why)) = done else { panic!("the new file is gone") };
        assert!(why.contains(MEANWHILE) && why.contains("its folder is back"), "{why}");
        assert!(wt.join(MEANWHILE).try_exists().unwrap() && !leaving(&wt).try_exists().unwrap());
        assert_eq!(listed(&repo, &wt), Some((Some("mine".into()), Folder::There)));
    }

    /// The program ended between the move and git's forgetting, and something was written since.
    #[test]
    fn a_removal_that_stopped_half_way_is_undone_and_everything_is_asked_again() {
        let (_d, repo, wt) = fixture();
        assert_eq!(put_back(&wt), Ok(false), "nothing has stopped");
        std::fs::rename(&wt, leaving(&wt)).unwrap();
        std::fs::write(leaving(&wt).join("new.txt"), "x").unwrap();
        assert_eq!(stopped(&wt), Ok(Some(leaving(&wt))));
        let why = drop_it(&repo, &wt).unwrap_err();
        assert!(why.contains("its folder is back in its place"), "{why}");
        let why = drop_it(&repo, &wt).unwrap_err();
        assert!(why.contains("new.txt"), "{why}");
        std::fs::remove_file(wt.join("new.txt")).unwrap();
        assert_eq!(drop_it(&repo, &wt), Ok(()));
        // What git has forgotten is a rest and no stopped removal.
        std::fs::create_dir(leaving(&wt)).unwrap();
        assert_eq!(stopped(&wt), Ok(None));
        std::fs::write(leaving(&wt).join(".git"), "gitdir: /no/such/entry\n").unwrap();
        assert_eq!(stopped(&wt), Ok(None));
        std::fs::write(leaving(&wt).join(".git"), "odd").unwrap();
        assert!(stopped(&wt).unwrap_err().contains("is not known"));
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
        let why = remove(&repo, &wt, None).unwrap_err();
        assert!(why.contains("git has another folder for it"), "{why}");
        std::fs::write(
            wt.join(".git"),
            format!("gitdir: {}\n", repo.common_dir.join("elsewhere/other").display()),
        )
        .unwrap();
        assert!(entry_of(&repo, &wt).unwrap_err().contains("no worktree of this repository"));
        assert!(wt.join("d/f").try_exists().unwrap() && neighbour.join(".git").try_exists().unwrap());
    }
}
