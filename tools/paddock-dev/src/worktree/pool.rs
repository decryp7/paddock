//! What a pool of fixed worktrees shares (`merge ready-check` lanes, `land` slots; ER-22): take one under its lock, make it when it is not
//! there, and clean the untracked files of an earlier user. The lock is an exclusive OS lock ([`paddock_proc::InstanceLock`]): the kernel
//! drops it when the holder ends, however it ends, so nothing is judged from a pid read earlier (rule 53).

use super::git::{Repo, key, worktrees};
use super::ops::{self, Agent, Caller};
use crate::kept_folders::lanes;
use crate::safe_remove::{Partly, Refusal};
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

/// The lane or slot lock of a worktree [`remove`] took, held until this value is dropped: the caller keeps it until it is done with what
/// belongs to the worktree (its kept build folders), so a run cannot take the lane again in between.
#[must_use]
pub struct Removed {
    _held: Option<paddock_proc::InstanceLock>,
}

/// THE removal of a linked worktree (ER-22; class fix of the removal paths: `worktree drop`, `clean`, `release_expired`, `disk clean` and
/// `safe_remove` all end here, and the audit `only_the_pool_removes_a_worktree` refuses a second `git worktree remove` in the sources). It
/// takes the lane or slot lock of the folder first and keeps it through the removal: a `merge ready-check` lane or a landing slot some run
/// holds is kept, and so is one whose state is not known (ER-33). `locked` is the git lock reason of the worktree, when it has one: the lock
/// is lifted for the removal and put back when git refuses. No `--force`: git refuses a modified worktree.
///
/// Git looks first and refuses with exit 128. After that it deletes the files, stops at the first one it cannot delete, and forgets the
/// worktree all the same (tried with git 2.98: exit 255, the rest of the folder stays and `git worktree list` no longer has it). So how
/// far it came is read from the exit status and the list, never from its words.
pub fn remove(repo: &Repo, path: &str, locked: Option<&str>) -> Result<Removed, Refusal> {
    let dir = Path::new(path);
    let _held = match lanes::hold(Path::new(path)) {
        Ok(lanes::Hold::Held) => return Err(Refusal::Kept("a `merge ready-check` or `land` run holds it".to_string())),
        Err(why) => return Err(Refusal::Kept(format!("whether a run holds it is not known: {why}"))),
        Ok(lanes::Hold::Taken(l)) => Some(l),
        Ok(lanes::Hold::NotALane) => None,
    };
    let git = repo.git();
    if locked.is_some()
        && let Err(e) = git.text(&["worktree", "unlock", path])
    {
        return Err(Refusal::Kept(format!("git would not unlock it: {}", e.stderr.trim())));
    }
    let (code, words) = match git.run_to_its_end(&["worktree", "remove", path]) {
        Ok(out) if out.ok => return Ok(Removed { _held }),
        Ok(out) => (out.code, out.stderr.trim().to_string()),
        Err(e) => (Some(REFUSED), e.stderr),
    };
    if super::expiry::is_gone(dir) {
        eprintln!("note: git removed the worktree {path} and said: {words}");
        return Ok(Removed { _held });
    }
    let listed = worktrees(repo).map(|l| l.iter().any(|w| key(Path::new(&w.path)) == key(dir)));
    let back = match (locked, &listed) {
        (None, _) | (_, Ok(false)) => String::new(),
        (Some(reason), _) => match git.text(&["worktree", "lock", "--reason", reason, path]) {
            Ok(_) => "; the lock was put back".to_string(),
            Err(le) => format!(
                "; the lock could NOT be put back ({}): run `git worktree lock --reason \"{reason}\" {path}`",
                le.stderr.trim()
            ),
        },
    };
    if code == Some(REFUSED) && matches!(listed, Ok(true)) {
        return Err(Refusal::Kept(format!("git would not remove it: {words}{back}")));
    }
    let next = if matches!(listed, Ok(false)) {
        format!(
            "git has forgotten the worktree. Its commits are on a remote, or in the bundle the drop was given; look whether the rest of {path} holds something you need, then \
             delete the folder. `./dev disk clean` names it until it is gone"
        )
    } else {
        format!(
            "`git -C {path} status` shows what is gone; look whether the rest holds something you need, then finish it with \
             `git worktree remove --force --force {path}`"
        )
    };
    Err(Refusal::Partly(Partly::left_in(dir, dir, format!("{words}{back}"), next)))
}

/// The exit status with which `git worktree remove` refuses before it deletes anything (git's `die`).
const REFUSED: i32 = 128;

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

    /// How many times the code (comments left out, whitespace and line breaks ignored) starts a linked worktree's removal through git:
    /// `"worktree", "remove"` in an argument list, or `.arg("worktree")` followed by `.arg("remove")`.
    fn removals(text: &str) -> usize {
        let code: String = text
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .flat_map(|l| l.chars().filter(|c| !c.is_whitespace()))
            .collect();
        let list = concat!("\"worktree\",", "\"remove\"");
        let chained = concat!(".arg(\"worktree\")", ".arg(\"remove\")");
        code.matches(list).count() + code.matches(chained).count()
    }

    /// Source audit (ER-21, ER-22): the removal of a linked worktree is `pool::remove`, which takes the lane or slot lock. Only the throwaway
    /// pre-push worktrees (`pre_push/mod.rs`, `--force`, a folder of their own that no lane or slot is) and the hook rule that refuses a
    /// forced removal are outside it. The control: the same text in another file is found.
    #[test]
    fn only_the_pool_removes_a_worktree() {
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
            "remove a worktree through worktree::pool::remove (it holds the lane lock): {bad:?}"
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
