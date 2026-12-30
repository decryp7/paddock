//! The git side of `./dev worktree`: running git, finding the repository and reading `git worktree list --porcelain`.

use crate::git::{Git, GitError};
use paddock_env::{There, there};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The reader of a worktree command: the shared [`Git`] with optional locks off (a reader must not collide with the work it reads).
pub fn git_at(dir: &Path) -> Git<'static> {
    Git::owned(dir).without_optional_locks()
}

/// The repository the command works on.
#[derive(Debug, Clone)]
pub struct Repo {
    /// The common git directory (`.git` of the primary checkout), absolute.
    pub common_dir: PathBuf,
    /// The primary checkout: the folder that holds `common_dir`.
    pub primary: PathBuf,
    /// The answers of one look ([`Repo::for_one_look`]).
    pub look: Option<crate::git::Answers>,
}

impl Repo {
    /// Finds the repository from `from` with `git rev-parse --git-common-dir`, whichever worktree `from` is in.
    pub fn discover(from: &Path) -> Result<Repo, GitError> {
        let out = git_at(from).text(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?;
        let common = tool_dir(&canonical(Path::new(out.trim())), paddock_env::Os::current())?;
        let primary = common.parent().map(Path::to_path_buf).ok_or_else(|| GitError {
            args: "rev-parse --git-common-dir".into(),
            stderr: format!("{} has no parent folder", common.display()),
        })?;
        Ok(Repo {
            common_dir: common,
            primary,
            look: None,
        })
    }

    /// Whether `from` is in the primary checkout, by what git says: a linked worktree has a git folder of its own inside the common one.
    pub fn is_primary(from: &Path) -> Result<bool, GitError> {
        let args = ["rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir"];
        let out = git_at(from).text(&args)?;
        let mut folders = out.lines();
        match (folders.next(), folders.next()) {
            (Some(own), Some(common)) => Ok(canonical(Path::new(own)) == canonical(Path::new(common))),
            _ => Err(GitError {
                args: args.join(" "),
                stderr: format!("it named no two folders: {out:?}"),
            }),
        }
    }

    /// When git last read all branches of the server, in whatever worktree: so old is what it says of them. `Err` says why it is not known.
    ///
    /// Each worktree has a `FETCH_HEAD` of its own. Git empties it when it begins, so after a fetch that failed it is empty and new. A
    /// fetch of all branches marks those that it does not merge; one that was given the names of branches marks none and read no other.
    pub fn last_read(&self) -> Result<SystemTime, String> {
        let unread = |path: &Path, e: std::io::Error| format!("{} cannot be read: {e}", path.display());
        let mut folders = vec![self.common_dir.clone()];
        let worktrees = self.common_dir.join("worktrees");
        match std::fs::read_dir(&worktrees).and_then(Iterator::collect::<Result<Vec<_>, _>>) {
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(e) => return Err(unread(&worktrees, e)),
            Ok(own) => folders.extend(own.iter().map(std::fs::DirEntry::path)),
        }
        let mut files = Vec::new();
        for file in folders.iter().map(|f| f.join("FETCH_HEAD")) {
            match std::fs::metadata(&file).and_then(|m| m.modified()) {
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(unread(&file, e)),
                Ok(at) => files.push((at, file)),
            }
        }
        files.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
        for (at, file) in files {
            match std::fs::read(&file) {
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(unread(&file, e)),
                Ok(text) if String::from_utf8_lossy(&text).contains("\tnot-for-merge\tbranch ") => return Ok(at),
                Ok(_) => {}
            }
        }
        Err("no fetch of all branches is noted in this repository".into())
    }

    /// Git in the primary checkout.
    pub fn git(&self) -> Git<'static> {
        let git = git_at(&self.primary);
        match &self.look {
            Some(answers) => git.in_a_look(answers.clone()),
            None => git,
        }
    }

    /// The same repository for one look: whatever its readers ask git twice, git is asked once ([`Git::in_a_look`]).
    pub fn for_one_look(self) -> Repo {
        let look = Some(crate::git::Answers::default());
        Repo { look, ..self }
    }
}

/// One line group of `git worktree list --porcelain`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeInfo {
    /// The absolute path git prints.
    pub path: String,
    /// The commit checked out.
    pub head: String,
    /// The branch (without `refs/heads/`), or `None` when detached or bare.
    pub branch: Option<String>,
    /// HEAD is detached.
    pub detached: bool,
    /// Locked (with the reason, possibly empty).
    pub locked: Option<String>,
    /// What is at `path`.
    pub folder: Folder,
}

/// What is at the path of a linked worktree, asked of the file system: git calls a folder that it may not look at gone as well.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Folder {
    /// The folder with its `.git`.
    There,
    /// Nothing.
    Gone,
    /// The folder, but no `.git` in it, or a file in the folder's place: git takes it for no worktree any more.
    NoGit,
    /// That could not be looked at, and why.
    NotKnown(String),
}

impl Folder {
    /// Looks at the linked worktree `dir`.
    pub fn of(dir: &Path) -> Folder {
        let checkout = there(dir.join(".git").metadata());
        match checkout {
            There::Yes(_) => Folder::There,
            There::NotKnown(e) if e.kind() != std::io::ErrorKind::NotADirectory => Folder::NotKnown(e.to_string()),
            // Nothing is below a file (Windows says so at once).
            There::No | There::NotKnown(_) => match there(dir.metadata()) {
                There::Yes(_) => Folder::NoGit,
                There::No => Folder::Gone,
                There::NotKnown(e) => Folder::NotKnown(e.to_string()),
            },
        }
    }

    /// Whether a checkout is or may be there.
    pub fn may_be_a_checkout(&self) -> bool {
        matches!(self, Folder::There | Folder::NotKnown(_))
    }
}

/// Parses `git worktree list --porcelain`; the first entry is the primary checkout. It looks at no folder ([`worktrees`] does).
pub fn parse_worktrees(text: &str) -> Vec<WorktreeInfo> {
    let mut out: Vec<WorktreeInfo> = Vec::new();
    for line in text.lines() {
        if let Some(p) = line.strip_prefix("worktree ") {
            out.push(WorktreeInfo {
                path: p.to_string(),
                head: String::new(),
                branch: None,
                detached: false,
                locked: None,
                folder: Folder::NotKnown("nobody looked".into()),
            });
            continue;
        }
        let Some(w) = out.last_mut() else { continue };
        if let Some(h) = line.strip_prefix("HEAD ") {
            w.head = h.to_string();
        } else if let Some(b) = line.strip_prefix("branch ") {
            w.branch = Some(b.strip_prefix("refs/heads/").unwrap_or(b).to_string());
        } else if line == "detached" {
            w.detached = true;
        } else if line == "locked" {
            w.locked = Some(String::new());
        } else if let Some(r) = line.strip_prefix("locked ") {
            w.locked = Some(r.to_string());
        }
    }
    out
}

/// The worktrees of the repository, primary first.
pub fn worktrees(repo: &Repo) -> Result<Vec<WorktreeInfo>, GitError> {
    worktrees_of(&repo.git())
}

/// [`worktrees`] of the repository `git` runs in.
pub fn worktrees_of(git: &Git) -> Result<Vec<WorktreeInfo>, GitError> {
    let mut list = parse_worktrees(&git.text(&["worktree", "list", "--porcelain"])?);
    for (i, w) in list.iter_mut().enumerate() {
        // The first is the repository itself, which git has just read.
        w.folder = if i == 0 { Folder::There } else { Folder::of(Path::new(&w.path)) };
    }
    Ok(list)
}

/// The real path of `p` (on Windows in the verbatim form `canonicalize` gives: compare it through [`key`], hand it to git through
/// [`tool_dir`]), or of its deepest existing folder with the rest appended (a worktree that is not made yet).
pub fn canonical(p: &Path) -> PathBuf {
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = p.to_path_buf();
    loop {
        // conformance: dropped-error — what can't be resolved keeps its name, so it matches no entry and is nobody's to take
        if let Ok(mut out) = paddock_env::winpath::real_verbatim(&cur) {
            for part in rest.iter().rev() {
                out.push(part);
            }
            return out;
        }
        match (cur.file_name().map(std::ffi::OsString::from), cur.parent().map(Path::to_path_buf)) {
            (Some(name), Some(parent)) if !parent.as_os_str().is_empty() => {
                rest.push(name);
                cur = parent;
            }
            _ => return p.to_path_buf(),
        }
    }
}

/// `child` is `parent` or below it (both in [`key`] form), ignoring case where the file system does.
pub fn is_under(child: &str, parent: &str) -> bool {
    let fold = |s: &str| {
        if cfg!(any(target_os = "macos", windows)) {
            s.to_ascii_lowercase()
        } else {
            s.to_string()
        }
    };
    let (c, p) = (fold(child.trim_end_matches('/')), fold(parent.trim_end_matches('/')));
    c == p || c.starts_with(&format!("{p}/"))
}

/// What a worktree holds that no remote has: the work `drop` and `clean` must never remove.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct WorkState {
    /// Files with a change in the index.
    pub staged: u64,
    /// Tracked files modified (or deleted) in the folder.
    pub modified: u64,
    /// Files git does not track and does not ignore.
    pub untracked: u64,
    /// Commits reachable from HEAD that no remote-tracking branch has.
    pub unpushed: u64,
}

impl WorkState {
    /// Reads the worktree at `dir` with two git calls; an error is an unknown state, which callers treat as not removable.
    pub fn of(dir: &Path) -> Result<WorkState, GitError> {
        let git = git_at(dir);
        let mut s = WorkState::default();
        for line in git.uncommitted(&[])? {
            match line.as_bytes() {
                [b'?', ..] => s.untracked += 1,
                [staged, modified, b' ', ..] if (staged, modified) != (&b' ', &b' ') => {
                    s.staged += u64::from(*staged != b' ');
                    s.modified += u64::from(*modified != b' ');
                }
                // Not a form that git has, or the old name of a moved file: never "clean".
                _ => s.modified += 1,
            }
        }
        s.unpushed = git
            .text(&["rev-list", "--count", "HEAD", "--not", "--remotes"])?
            .trim()
            .parse()
            .unwrap_or(1);
        Ok(s)
    }

    /// Nothing that only this folder has.
    pub fn is_clean(&self) -> bool {
        *self == WorkState::default()
    }

    /// The uncommitted part, for a message: `1 staged, 2 modified, 3 untracked`; empty when there is none.
    pub fn uncommitted(&self) -> String {
        let parts: Vec<String> = [(self.staged, "staged"), (self.modified, "modified"), (self.untracked, "untracked")]
            .iter()
            .filter(|(n, _)| *n > 0)
            .map(|(n, w)| format!("{n} {w}"))
            .collect();
        parts.join(", ")
    }
}

/// The unfinished operation of a checkout, from the files git keeps in its folder for it. `Err`: one of them could not be looked at.
pub fn unfinished_in(git_dir: &Path) -> Result<Option<&'static str>, String> {
    for (name, what) in [
        ("MERGE_HEAD", "merge"),
        ("rebase-merge", "rebase"),
        ("rebase-apply", "rebase"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
    ] {
        let file = git_dir.join(name);
        match there(file.metadata()) {
            There::Yes(_) => return Ok(Some(what)),
            There::No => {}
            There::NotKnown(e) => {
                return Err(format!(
                    "whether a {what} is unfinished in it is not known: {} cannot be looked at: {e}; give this user the right to look at it",
                    file.display()
                ));
            }
        }
    }
    Ok(None)
}

/// The path as the owner map and `git worktree list` spell it: absolute, real, with `/` separators and no `\\?\` prefix.
pub fn key(p: &Path) -> String {
    key_text(&canonical(p), paddock_env::Os::current())
}

/// [`key`] of an already resolved path, with the platform's rules given (lexical: the prefix goes whatever the length).
fn key_text(resolved: &Path, os: paddock_env::Os) -> String {
    paddock_env::winpath::lexical_text(resolved, os)
}

/// A resolved folder as a program may be given it (git runs in it): plain, or an error that names the cause and the next step.
fn tool_dir(resolved: &Path, os: paddock_env::Os) -> Result<PathBuf, GitError> {
    paddock_env::winpath::for_tools_native(resolved, os)
        .map(PathBuf::from)
        .map_err(|e| GitError {
            args: "rev-parse --git-common-dir".into(),
            stderr: e.to_string(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_worktree_reader_runs_with_hooks_off_and_unquoted_paths_like_every_other_reader() {
        let d = tempfile::tempdir().unwrap();
        let init = crate::git_env::git().arg("-C").arg(d.path()).args(["init", "-q"]).output().unwrap();
        assert!(init.status.success());
        let git = git_at(d.path());
        assert_eq!(git.text(&["config", "--get", "core.hooksPath"]).unwrap(), "/dev/null\n");
        assert_eq!(git.text(&["config", "--get", "core.quotePath"]).unwrap(), "false\n");
    }

    #[test]
    fn porcelain_is_parsed_with_locks_branches_and_detached_heads() {
        let text = "worktree /r\nHEAD aaa\nbranch refs/heads/main\n\nworktree /w/a\nHEAD bbb\nbranch refs/heads/feat/x\nlocked owner=x:y\n\n\
                    worktree /w/b\nHEAD ccc\ndetached\nlocked\n\nworktree /w/c\nHEAD ddd\ndetached\nprunable gitdir file points to non-existent location\n";
        let w = parse_worktrees(text);
        assert_eq!(w.len(), 4);
        assert_eq!(w[0].branch.as_deref(), Some("main"));
        assert_eq!(w[1].branch.as_deref(), Some("feat/x"));
        assert_eq!(w[1].locked.as_deref(), Some("owner=x:y"));
        assert!(w[2].detached && w[2].locked.as_deref() == Some("") && w[2].branch.is_none());
        assert!(w[3].detached && w[3].locked.is_none());
    }

    #[test]
    fn under_means_the_same_folder_or_a_component_boundary() {
        assert!(is_under("/a/b", "/a/b") && is_under("/a/b/c", "/a/b") && is_under("/a/b/c/", "/a/b/"));
        assert!(!is_under("/a/bc", "/a/b") && !is_under("/a", "/a/b"));
    }

    #[test]
    fn a_path_that_does_not_exist_yet_resolves_through_its_existing_parent() {
        let d = tempfile::tempdir().unwrap();
        let real = paddock_env::winpath::real_verbatim(d.path()).unwrap();
        assert_eq!(canonical(&d.path().join("a").join("b")), real.join("a").join("b"));
    }

    /// 300 UTF-16 units: `\\?\C:\` and folders of 50 `a`.
    fn long_verbatim() -> String {
        let mut s = String::from(r"\\?\C:\");
        for _ in 0..6 {
            s.push_str(&"a".repeat(50));
            s.push('\\');
        }
        s.pop();
        s
    }

    #[test]
    fn the_key_of_a_300_unit_verbatim_path_has_no_prefix_and_matches_gits_spelling() {
        let long = long_verbatim();
        assert!(long.encode_utf16().count() >= 300);
        let k = key_text(Path::new(&long), paddock_env::Os::Windows);
        assert!(k.starts_with("C:/aaaa") && !k.contains('?') && !k.contains('\\'), "{k}");
        assert!(is_under(&k, &format!("C:/{}", "a".repeat(50))));
        assert_eq!(key_text(Path::new(r"\\?\C:\w\x"), paddock_env::Os::Windows), "C:/w/x");
    }

    #[test]
    fn a_resolved_folder_over_the_limit_is_not_handed_to_git_and_a_short_one_loses_its_prefix() {
        let e = tool_dir(Path::new(&long_verbatim()), paddock_env::Os::Windows).unwrap_err();
        assert!(e.stderr.contains("longer than Windows") && e.stderr.contains("shorter path"), "{e}");
        assert_eq!(
            tool_dir(Path::new(r"\\?\C:\w\.git"), paddock_env::Os::Windows).unwrap(),
            Path::new(r"C:\w\.git")
        );
    }
}
