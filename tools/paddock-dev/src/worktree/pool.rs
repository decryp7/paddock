//! What a pool of fixed worktrees shares (`merge ready-check` lanes, `land` slots; ER-22): take one under its lock, make it when it is not
//! there, and clean the untracked files of an earlier user. The lock is an exclusive OS lock ([`paddock_proc::InstanceLock`]): the kernel
//! drops it when the holder ends, however it ends, so nothing is judged from a pid read earlier (rule 53).

use super::git::{Repo, WorkState, WorktreeInfo, every_worktree, git_at, is_under, key, worktrees};
use super::note::{Note, now_secs};
use super::ops::{self, Agent, Caller};
use crate::git::GitError;
use crate::kept_folders::lanes;
use crate::safe_remove::{aside, step};
use paddock_proc::{Claim, InstanceLock};
use std::path::{Path, PathBuf};

/// What taking a pool worktree came to.
pub enum Taken {
    /// Another holder has the lock.
    Held,
    /// The folder of that name is there and is no worktree: not ours to touch, the reason says what it is.
    Foreign(String),
    /// The lock is held; `made` says the worktree was made by this call (detached at the base).
    Ready {
        /// The held lock, until dropped.
        lock: InstanceLock,
        /// The worktree.
        path: PathBuf,
        /// It was made now.
        made: bool,
    },
}

/// Takes worktree `name` under `root`: the lock first (`Held` when another holder has it), then the folder: a folder that is no worktree is
/// `Foreign`; a missing one is made through the worktree tool (detached at `base`, locked, owner `<kind>:<name>`, no session) after
/// `before_make` ran, so a record can be written before anything is made; an existing worktree is returned as it is.
pub fn take(
    repo: &Repo,
    root: &Path,
    name: &str,
    lock_file: &Path,
    kind: &str,
    base: &str,
    before_make: &mut dyn FnMut() -> Result<(), String>,
) -> Result<Taken, String> {
    let lock = match InstanceLock::claim(lock_file) {
        Ok(Claim::Acquired(l)) => l,
        Ok(Claim::Held) => return Ok(Taken::Held),
        Ok(Claim::Unsupported) => {
            return Err(format!(
                "the lock of {name} cannot be taken on this file system, so it cannot be held"
            ));
        }
        Err(e) => return Err(e.to_string()),
    };
    let wanted = root.join(name);
    if wanted.join(".git").exists() {
        return Ok(Taken::Ready {
            lock,
            path: wanted,
            made: false,
        });
    }
    if std::fs::symlink_metadata(&wanted).is_ok() {
        return Ok(Taken::Foreign(format!("{} exists and is no worktree", wanted.display())));
    }
    before_make()?;
    let owner = format!("{kind}:{name}");
    let caller = Caller {
        agent: Some(Agent {
            id: name.to_string(),
            kind: kind.to_string(),
        }),
    };
    let req = ops::AddRequest {
        name,
        root,
        branch: None,
        base,
        owner: &owner,
        sparse: &[],
        // A pool worktree belongs to the tool, not to an agent's session (released after 7 days idle, decision 380, unless it is a slot).
        session: None,
    };
    let made =
        ops::add(repo, &caller, &req).map_err(|e| format!("{name} could not be made: {}", e.message.lines().next().unwrap_or("")))?;
    let path = made.data["path"]
        .as_str()
        .map(PathBuf::from)
        .ok_or_else(|| format!("{name} was made but its path is unknown"))?;
    Ok(Taken::Ready { lock, path, made: true })
}

/// Removes the untracked files that are not ignored, nested repositories included (`-ffd`: two starts of the same flag remove a folder with
/// its own `.git`); ignored files stay. One start. The caller owns the checkout and holds its lock.
pub fn clean_untracked(git: &dyn Fn(&[&str]) -> Result<String, String>) -> Result<(), String> {
    // conformance: scoped-cleanup — only a checkout a pool user holds under its lock and has judged its own (lane reset, land slot switch).
    git(&["clean", "-ffdq"]).map(|_| ()).map_err(|e| format!("git clean: {e}"))
}

/// The lane or slot lock of the worktree at `path`, taken for its removal and held until the value is dropped: no `merge ready-check` or
/// `land` run starts in it meanwhile. `None` for a worktree that is neither; one that a run holds, or may hold, is an error.
pub fn hold(path: &Path) -> Result<Option<InstanceLock>, String> {
    match lanes::hold(path) {
        Ok(lanes::Hold::Held) => Err("a `merge ready-check` or `land` run holds this lane".to_string()),
        Err(why) => Err(format!("whether a run holds it is not known: {why}")),
        Ok(lanes::Hold::Taken(l)) => Ok(Some(l)),
        Ok(lanes::Hold::NotALane) => Ok(None),
    }
}

/// THE way a linked worktree goes away and comes back (ER-22; the audit `only_the_pool_moves_or_removes_a_worktree` refuses a second
/// `git worktree move` or `remove` in the sources): git renames it and keeps its links whole. The first `--force` is for a missing
/// folder, the second for a locked one, whose lock stays. Git refuses a worktree with submodules, and so does the system another disk.
pub(crate) fn rename(repo: &Repo, from: &Path, to: &Path) -> Result<(), String> {
    let path = |p: &Path| key(p);
    step("git moves it");
    let done = repo.git().text(&["worktree", "move", "--force", "--force", &path(from), &path(to)]);
    let Err(e) = done else { return Ok(()) };
    let why = format!("git would not move it: {}", e.stderr.trim());
    // Git renames first and writes its links after that.
    if to.symlink_metadata().is_ok() && from.symlink_metadata().is_err() {
        return Err(match std::fs::rename(to, from).map(|()| relink(repo, from)) {
            Ok(Ok(())) => why,
            Ok(Err(e)) => format!("{why}; {e}"),
            Err(e) => format!("{why}; it is at {} now and could not be put back ({e})", to.display()),
        });
    }
    Err(why)
}

fn lists(repo: &Repo, at: &Path) -> Result<bool, String> {
    let list = every_worktree(repo).map_err(|e| format!("its repository's worktrees cannot be listed ({e})"))?;
    Ok(list.iter().any(|w| key(Path::new(&w.path)) == key(at)))
}

/// Whether `at` is a worktree of `repo` that git was stopped while it moved: the folder is there, and git does not know that.
pub(crate) fn half_moved(repo: &Repo, at: &Path) -> bool {
    let of = || at.join(".git").is_file() && Repo::discover(at).is_ok_and(|r| r.common_dir == repo.common_dir);
    of() && lists(repo, at) == Ok(false)
}

/// Finishes a [`rename`] that was stopped: git learns that the worktree stands at `at`. Nothing to do when it knows.
pub(crate) fn relink(repo: &Repo, at: &Path) -> Result<(), String> {
    if lists(repo, at)? {
        return Ok(());
    }
    // It ends with an error for any other worktree too, so the list says whether this one is whole.
    let said = repo.git().text(&["worktree", "repair", &key(at)]);
    if lists(repo, at)? {
        return Ok(());
    }
    let why = said.map_or_else(|e| format!(" ({})", e.stderr.trim()), |_| String::new());
    Err(format!(
        "git does not know that it stands at {0}: `git worktree repair {0}` did not help{why}",
        at.display()
    ))
}

/// The command that brings back what is set aside in `slot`. Git's lock of a worktree says it, so its entry is found wherever the worktree
/// stands ([`entry_of`]).
pub(crate) fn way_back(slot: &Path) -> String {
    format!("`./dev disk back {}`", key(slot))
}

/// Whether the lock `reason` is [`way_back`]'s for `slot`. By its name, which is never used twice: git writes a path with other letters
/// than ASCII in its own way.
fn is_ours(reason: &str, slot: &Path) -> bool {
    let id = slot.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    reason.contains("disk back") && ["/", "\\"].iter().any(|sep| reason.contains(&format!("{sep}{id}`")))
}

/// Lets go of the branch of the worktree at `path`, so it can be used again (when it moved on from `head` meanwhile, git refuses and it
/// keeps what it has: [`untouched`] then says so), and locks it: `git worktree prune` would forget it once its
/// folder is renamed for the delete. What fails is said; the worktree is set aside in `slot` all the same.
pub(crate) fn let_go(repo: &Repo, path: &Path, slot: &Path, head: &str) {
    let reason = &format!("set aside: {} brings it back", way_back(slot));
    let detached = git_at(path).text(&["update-ref", "--no-deref", "HEAD", head, head]);
    step("detached");
    for done in [detached.map(|_| ()), lock_anew(repo, path, reason)] {
        if let Err(e) = done {
            eprintln!("::warning::{} is set aside, but git said: {}", path.display(), e.stderr.trim());
        }
    }
}

fn lock_anew(repo: &Repo, path: &Path, reason: &str) -> Result<(), GitError> {
    let k = key(path);
    // Refused when it is not locked, which is fine.
    let _ = repo.git().text(&["worktree", "unlock", &k]);
    step("unlocked");
    repo.git().text(&["worktree", "lock", "--reason", reason, &k])?;
    step("locked");
    Ok(())
}

/// Gives the worktree at `path`, which came back, a lock of today and its `branch` at `head`. A branch that is gone is made again; one
/// that moved on or is in use elsewhere stays as it is, and the error says so.
pub(crate) fn take_up(repo: &Repo, path: &Path, branch: &str, head: &str) -> Result<(), String> {
    let note = Note {
        role: "coordinator".into(),
        task: "brought-back".into(),
        branch: branch.to_string(),
        base: head.to_string(),
        created: Some(now_secs()),
        by: "dev disk back".into(),
        session: None,
    };
    // The lock last: until then it says that this way back is not done.
    let done = branch_back(repo, path, branch, head);
    if let Err(e) = lock_anew(repo, path, &note.render()) {
        eprintln!("::warning::{} could not be locked: {}", path.display(), e.stderr.trim());
    }
    done
}

fn branch_back(repo: &Repo, path: &Path, branch: &str, head: &str) -> Result<(), String> {
    let git = repo.git();
    let said = |e: GitError| e.stderr.trim().to_string();
    if branch.is_empty() {
        return Ok(());
    }
    let list = worktrees(repo).map_err(said)?;
    let me = key(path);
    let (mine, others): (Vec<_>, Vec<_>) = list.iter().partition(|w| key(Path::new(&w.path)) == me);
    let here = mine.first().ok_or("git does not list it as a worktree")?;
    match here.branch.as_deref() {
        // Letting go of it had failed, so it has it still, with what was committed on it. The zeros: the branch itself is gone.
        Some(b) if b == branch && here.head.bytes().any(|c| c != b'0') => return Ok(()),
        Some(b) if b == branch => {}
        Some(b) => return Err(format!("somebody put it on the branch {b} meanwhile, and there it stays")),
        None if here.head != head => {
            return Err(format!(
                "somebody committed in it meanwhile, so it stays at {}, which no branch has: `git switch -c <name>` gives it one",
                here.head
            ));
        }
        None => {}
    }
    let without = |why: String| format!("it stands without its branch {branch}: {why}");
    if others.iter().any(|w| w.branch.as_deref() == Some(branch)) {
        return Err(without("another worktree uses it".into()));
    }
    let full = format!("refs/heads/{branch}");
    let at = git.text(&["for-each-ref", "--format=%(objectname)", &full]).map_err(said)?;
    if at.trim().is_empty() {
        // The zeros: only while there is still none of that name.
        git.text(&["update-ref", &full, head, &"0".repeat(head.len())]).map_err(said)?;
    } else if at.trim() != head {
        return Err(without(format!("it moved on to {}", at.trim())));
    }
    git_at(path).text(&["symbolic-ref", "HEAD", &full]).map_err(said)?;
    step("on its branch");
    Ok(())
}

/// Git's entry of the worktree that was set aside in `slot`, wherever the worktree stands now: it lies there, or its lock names it.
pub(crate) fn entry_of(repo: &Repo, slot: &Path) -> Result<Option<WorktreeInfo>, String> {
    let list = every_worktree(repo).map_err(|e| format!("its repository's worktrees cannot be listed ({e})"))?;
    let k = key(slot);
    let ours = |w: &WorktreeInfo| is_under(&key(Path::new(&w.path)), &k) || w.locked.as_deref().is_some_and(|why| is_ours(why, slot));
    Ok(list.into_iter().find(ours))
}

/// Git's entry of the worktree that was set aside in `slot` as `note` says, when nobody worked in it since: its files are at `at`. `None`:
/// git lists it no more. Whatever is changed, or cannot be told, is an error, and so is a lock of somebody else. When `note` says that git
/// was ending it, this was asked and answered before, and what is left of the entry can only say whether somebody committed.
pub(crate) fn untouched(repo: &Repo, slot: &Path, at: &Path, note: &aside::Note) -> Result<Option<WorktreeInfo>, String> {
    let Some(entry) = entry_of(repo, slot)? else { return Ok(None) };
    let keep = |why: String| format!("{why}; {} brings it back", way_back(slot));
    if !is_under(&key(Path::new(&entry.path)), &key(slot)) {
        return Err(format!("git lists it at {}, so it was moved there", entry.path));
    }
    if note.ending && entry.head.bytes().all(|c| c == b'0') {
        return Ok(Some(entry));
    }
    if entry.head != note.head {
        let on = entry.branch.map_or_else(String::new, |b| format!(", on the branch {b}"));
        return Err(keep(format!("somebody worked in it: it is at the commit {} now{on}", entry.head)));
    }
    if note.ending {
        return Ok(Some(entry));
    }
    if let Some(why) = entry.locked.as_deref().filter(|why| !is_ours(why, slot)) {
        return Err(keep(format!("it has a lock that is not ours ({why})")));
    }
    let state = WorkState::files_moved(at).map_err(|e| keep(format!("git could not say whether something in it is changed ({e})")))?;
    let changed = state.uncommitted();
    if !changed.is_empty() {
        return Err(keep(format!("somebody worked in it: it has uncommitted changes ({changed})")));
    }
    Ok(Some(entry))
}

/// Why git's entry of a worktree did not go.
pub(crate) enum Stays {
    /// It is as it was.
    Whole(String),
    /// Git stopped while it took it away: the next clean goes on.
    Begun(String),
}

/// THE end of a worktree: git lets go of the one that was set aside in `slot`, whose files are at `at` and go next. Every delete of one
/// comes through here, and [`untouched`] is asked here; `begin` writes down that it was, because git takes its entry away in many steps and
/// the half of one cannot be asked. Without `--force`, so a lock of somebody else keeps it too. None is listed: nothing to do.
pub(crate) fn forget(
    repo: &Repo,
    slot: &Path,
    at: &Path,
    note: &aside::Note,
    begin: impl FnOnce() -> Result<(), String>,
) -> Result<(), Stays> {
    let entry = match untouched(repo, slot, at, note) {
        Ok(None) => return Ok(()),
        Ok(Some(entry)) => entry,
        // Somebody else ends it at the same time.
        Err(_) if entry_of(repo, slot) == Ok(None) => return Ok(()),
        Err(why) => return Err(Stays::Whole(why)),
    };
    begin().map_err(Stays::Whole)?;
    step("begun");
    let _ = repo.git().text(&["worktree", "unlock", &entry.path]);
    step("git ends it");
    // conformance: scoped-cleanup — git's entry of one worktree this tool set aside, whose folder has another name by now.
    let Err(e) = repo.git().text(&["worktree", "remove", &entry.path]) else {
        return Ok(());
    };
    if let Some(why) = &entry.locked {
        let _ = lock_anew(repo, Path::new(&entry.path), why);
    }
    let why = format!("git keeps its entry of the worktree: {}", e.stderr.trim());
    let asked_anew = aside::Note {
        ending: false,
        ..note.clone()
    };
    match untouched(repo, slot, at, &asked_anew) {
        Ok(None) => Ok(()),
        Ok(Some(_)) => Err(Stays::Whole(why)),
        Err(_) => Err(Stays::Begun(why)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A worktree is set aside with the commit in its note. One made right after that was read stays its HEAD, on a branch or on none:
    /// a commit without changes shows in no `git status`, so only HEAD says that somebody worked in it.
    #[test]
    fn a_commit_made_while_it_was_renamed_stays_its_head() {
        let d = tempfile::tempdir().unwrap();
        let base = paddock_env::winpath::real(d.path()).unwrap();
        let primary = base.join("primary");
        std::fs::create_dir_all(&primary).unwrap();
        let git = |dir: &Path, args: &[&str]| {
            let who = ["-c", "user.email=t@t", "-c", "user.name=t", "-c", "commit.gpgsign=false"];
            let all: Vec<&str> = who.iter().chain(args).copied().collect();
            crate::git::git_text(dir, &all).unwrap_or_else(|| panic!("git {args:?} in {dir:?}"))
        };
        git(&primary, &["init", "-q", "-b", "main"]);
        paddock_testkit::git_fixture::lf_only(&primary);
        git(&primary, &["commit", "-q", "--allow-empty", "-m", "one"]);
        let repo = Repo::discover(&primary).unwrap();
        for branch in ["", "feat/x"] {
            let dir = base.join(format!("w{}", branch.len()));
            let to = dir.to_str().unwrap();
            match branch {
                "" => git(&primary, &["worktree", "add", "-q", "--detach", to]),
                b => git(&primary, &["worktree", "add", "-q", "-b", b, to]),
            };
            let head = || git(&dir, &["rev-parse", "HEAD"]).trim().to_string();
            let noted = head();
            // Nothing was committed: it lets go of its branch, and HEAD is the noted commit.
            let slot = base.join("slot-1");
            let_go(&repo, &dir, &slot, &noted);
            assert_eq!((head(), git(&dir, &["branch", "--show-current"]).trim()), (noted.clone(), ""));
            if !branch.is_empty() {
                git(&dir, &["switch", "-q", branch]);
            }
            git(&dir, &["commit", "-q", "--allow-empty", "-m", "meanwhile"]);
            let made = head();
            let_go(&repo, &dir, &slot, &noted);
            assert_eq!(head(), made, "branch `{branch}`: the commit is off HEAD");
            let back = branch_back(&repo, &dir, branch, &noted);
            assert_eq!(back, Ok(()), "it has its branch, with the commit on it");
        }
    }

    fn rs(dir: &Path, out: &mut Vec<PathBuf>) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                rs(&p, out);
            } else if p.extension().is_some_and(|x| x == "rs") {
                out.push(p);
            }
        }
    }

    /// How many times the code (comments left out, whitespace and line breaks ignored) moves or removes a linked worktree through git:
    /// `"worktree", "remove"` in an argument list, or `.arg("worktree")` followed by `.arg("remove")`; the same with `move`.
    fn removals(text: &str) -> usize {
        let code: String = text
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .flat_map(|l| l.chars().filter(|c| !c.is_whitespace()))
            .collect();
        let words = ["remove", "move"].map(|w| [format!("\"worktree\",\"{w}\""), format!(".arg(\"worktree\").arg(\"{w}\")")]);
        words.iter().flatten().map(|w| code.matches(w.as_str()).count()).sum()
    }

    /// Source audit (ER-21, ER-22): a linked worktree goes and comes back through this file. Only the throwaway
    /// pre-push worktrees (`pre_push/mod.rs`, `--force`, a folder of their own that no lane or slot is) and the hook rule that refuses a
    /// forced removal are outside it. The control: the same text in another file is found.
    #[test]
    fn only_the_pool_moves_or_removes_a_worktree() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut files = Vec::new();
        rs(&src, &mut files);
        assert!(files.len() > 50, "read {} files: wrong folder?", files.len());
        let allowed = ["worktree/pool.rs", "pre_push/mod.rs", "hook/rules/no_unscoped_cleanup.rs"];
        let mut bad = Vec::new();
        for f in &files {
            let rel = f.strip_prefix(&src).unwrap().to_string_lossy().replace('\\', "/");
            if allowed.contains(&rel.as_str()) {
                continue;
            }
            let n = removals(&std::fs::read_to_string(f).unwrap());
            if n > 0 {
                bad.push(format!("{rel} ({n})"));
            }
        }
        assert!(
            bad.is_empty(),
            "a worktree goes through safe_remove::remove_kind and comes back through `disk back`: {bad:?}"
        );
        // The control: the three shapes of a removal are seen, a comment is not.
        let one = concat!("git.text(&[\"worktree\", ", "\"remove\", &k]);");
        let split = concat!("git.text(&[\"worktree\",\n    ", "\"remove\",\n    &k]);");
        let chain = concat!("cmd.arg(\"worktree\")\n    ", ".arg(\"remove\");");
        assert_eq!(
            (removals(one), removals(split), removals(chain)),
            (1, 1, 1),
            "the audit does not see a removal"
        );
        assert_eq!(removals(&format!("// {one}\n")), 0);
    }
}
