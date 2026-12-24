//! What a pool of fixed worktrees shares (`merge ready-check` lanes, `land` slots; ER-22): take one under its lock, make it when it is not
//! there, and clean the untracked files of an earlier user. The lock is an exclusive OS lock ([`paddock_proc::InstanceLock`]): the kernel
//! drops it when the holder ends, however it ends, so nothing is judged from a pid read earlier (rule 53).

use super::git::{Repo, git_at, key, worktrees, worktrees_aside};
use super::note::{Note, now_secs};
use super::ops::{self, Agent, Caller};
use crate::git::GitError;
use crate::kept_folders::lanes;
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
    let done = repo.git().text(&["worktree", "move", "--force", "--force", &path(from), &path(to)]);
    let Err(e) = done else { return Ok(()) };
    let why = format!("git would not move it: {}", e.stderr.trim());
    // Git renames first and writes its links after that.
    if to.symlink_metadata().is_ok() && from.symlink_metadata().is_err() {
        return Err(match std::fs::rename(to, from) {
            Ok(()) => why,
            Err(e) => format!("{why}; it is at {} now and could not be put back ({e})", to.display()),
        });
    }
    Err(why)
}

/// Lets go of the branch of the worktree at `path`, so it can be used again, and locks it with `reason`: `git worktree prune` would
/// forget it once its folder is renamed for the delete. What fails is said; the worktree is set aside all the same.
pub(crate) fn let_go(repo: &Repo, path: &Path, head: &str, reason: &str) {
    let detached = git_at(path).text(&["update-ref", "--no-deref", "HEAD", head]);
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
    repo.git().text(&["worktree", "lock", "--reason", reason, &k]).map(|_| ())
}

/// Gives the worktree at `path`, which came back, a lock of today and its `branch` at `head`. A branch that is gone is made again; one
/// that moved on or is in use elsewhere stays as it is, and the error says so.
pub(crate) fn take_up(repo: &Repo, path: &Path, branch: &str, head: &str) -> Result<(), String> {
    let git = repo.git();
    let said = |e: GitError| e.stderr.trim().to_string();
    let note = Note {
        role: "coordinator".into(),
        task: "brought-back".into(),
        branch: branch.to_string(),
        base: head.to_string(),
        created: Some(now_secs()),
        by: "dev disk back".into(),
        session: None,
    };
    if let Err(e) = lock_anew(repo, path, &note.render()) {
        eprintln!("::warning::{} could not be locked: {}", path.display(), said(e));
    }
    if branch.is_empty() {
        return Ok(());
    }
    let full = format!("refs/heads/{branch}");
    if worktrees(repo).map_err(said)?.iter().any(|w| w.branch.as_deref() == Some(branch)) {
        return Err("another worktree uses it".into());
    }
    let at = git.text(&["for-each-ref", "--format=%(objectname)", &full]).map_err(said)?;
    if at.trim().is_empty() {
        // The zeros: only while there is still none of that name.
        git.text(&["update-ref", &full, head, &"0".repeat(head.len())]).map_err(said)?;
    } else if at.trim() != head {
        return Err(format!("it moved on to {}", at.trim()));
    }
    git_at(path).text(&["symbolic-ref", "HEAD", &full]).map(|_| ()).map_err(said)
}

/// Takes git's entry of the worktree that stood at `path` and is deleted. None is there: nothing to do.
pub(crate) fn forget(repo: &Repo, path: &Path) -> Result<(), String> {
    let said = |e: GitError| format!("git keeps its entry of the worktree: {}", e.stderr.trim());
    let k = key(path);
    if path.symlink_metadata().is_ok() {
        return Err(format!("{k} is still there"));
    }
    if !worktrees_aside(repo).map_err(said)?.iter().any(|w| key(Path::new(&w.path)) == k) {
        return Ok(());
    }
    // conformance: scoped-cleanup — git's entry of one worktree this tool set aside, whose folder is gone (both asked right above).
    repo.git()
        .text(&["worktree", "remove", "--force", "--force", &k])
        .map(|_| ())
        .map_err(said)
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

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
