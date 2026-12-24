//! The git side of `./dev worktree`: running git, finding the repository and reading `git worktree list --porcelain`.

use crate::git::{Git, GitError};
use std::path::{Path, PathBuf};

/// The longest one git call may run, in seconds.
pub const GIT_TIMEOUT_SECS: u64 = crate::git::TIMEOUT_SECS;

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
        })
    }

    /// Git in the primary checkout.
    pub fn git(&self) -> Git<'static> {
        git_at(&self.primary)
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
    /// The folder is gone (`git worktree prune` would remove the entry).
    pub prunable: bool,
}

/// Parses `git worktree list --porcelain`; the first entry is the primary checkout.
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
                prunable: false,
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
        } else if line == "prunable" || line.starts_with("prunable ") {
            w.prunable = true;
        }
    }
    out
}

/// The worktrees of the repository, primary first.
pub fn worktrees(repo: &Repo) -> Result<Vec<WorktreeInfo>, GitError> {
    Ok(parse_worktrees(&repo.git().text(&["worktree", "list", "--porcelain"])?))
}

/// The real path of `p` (on Windows in the verbatim form `canonicalize` gives: compare it through [`key`], hand it to git through
/// [`tool_dir`]), or of its deepest existing folder with the rest appended (a worktree that is not made yet).
pub fn canonical(p: &Path) -> PathBuf {
    let mut rest: Vec<std::ffi::OsString> = Vec::new();
    let mut cur = p.to_path_buf();
    loop {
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

/// What a checkout holds that no remote has: the work no removal may take. **The one reader of it** (ER-22): `worktree drop` and
/// `clean`, `disk`'s states and the one removal ([`crate::safe_remove`]) all ask here.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct WorkState {
    /// Files with a change in the index.
    pub staged: u64,
    /// Tracked files that are gone, which are modified ones too.
    pub deleted: u64,
    /// Tracked files modified (or deleted) in the folder.
    pub modified: u64,
    /// Files git does not track and does not ignore.
    pub untracked: u64,
    /// Commits no remote-tracking branch has: of a linked worktree those of its HEAD, of a repository of its own those of its HEAD
    /// and of every ref but the tags.
    pub unpushed: u64,
    /// A repository of its own without any remote branch: nothing in it is known to be pushed.
    pub no_remote: bool,
    /// The stash that counts, as a sentence. `refs/stash` is one for all worktrees of a repository, so of a linked worktree only a
    /// stash that names its branch counts; of a repository of its own every stash does.
    pub stash: Option<String>,
    /// The operation git has stopped in (a rebase, a merge): what it set aside is in no stash and on no branch.
    pub stopped: Option<&'static str>,
    /// A file git was told not to look at (`update-index --skip-worktree` or `--assume-unchanged`): its changes are not reported.
    pub hidden: Option<String>,
    /// The name of a tag of a repository of its own that is on no remote, when no branch has its commit.
    pub tag: Option<String>,
    /// A remote of a repository of its own that is a folder on this machine, by its real path.
    pub local_remotes: Vec<PathBuf>,
}

/// What git keeps in a checkout's own git folder while an operation has stopped.
const STOPPED: [(&str, &str); 5] = [
    ("rebase-merge", "a rebase"),
    ("rebase-apply", "a rebase or an `am`"),
    ("MERGE_HEAD", "a merge"),
    ("CHERRY_PICK_HEAD", "a cherry-pick"),
    ("REVERT_HEAD", "a revert"),
];

impl WorkState {
    /// Reads the checkout at `dir`; an error is an unknown state, which callers treat as not removable.
    pub fn of(dir: &Path) -> Result<WorkState, GitError> {
        let git = git_at(dir);
        let mut s = WorkState::files(dir)?;
        let (git_dir, linked) = own_git_dir(&git)?;
        s.stopped = stopped_in(&git_dir)?;
        s.hidden = hidden_in(&git, dir)?;
        s.stash = stash_of(&git, linked)?;
        s.no_remote = !linked
            && git
                .text(&["for-each-ref", "--count=1", "--format=%(refname)", "refs/remotes"])?
                .trim()
                .is_empty();
        // `--all` is every ref and HEAD, a detached one too; a repository without a commit has no HEAD and counts 0.
        let mut count = vec!["rev-list", "--count"];
        count.extend(if linked {
            &["HEAD"][..]
        } else {
            &["--exclude=refs/tags/*", "--all"]
        });
        count.extend(["--not", "--remotes"]);
        let ahead = git.text(&count)?;
        s.unpushed = ahead.trim().parse().map_err(|_| GitError {
            args: count.join(" "),
            stderr: format!("its count of unpushed commits was no number ({})", ahead.trim()),
        })?;
        if !linked {
            let ask = [
                "rev-list",
                "-1",
                "--no-commit-header",
                "--format=%h %D",
                "--tags",
                "--not",
                "--branches",
                "--remotes",
            ];
            s.tag = Some(git.text(&ask)?.trim().to_string()).filter(|t| !t.is_empty());
            s.local_remotes = local_remotes(&git, dir)?;
        }
        Ok(s)
    }

    /// Whether the HEAD of the checkout at `dir` is in main or a train on the remote.
    pub fn merged(dir: &Path) -> Result<bool, GitError> {
        let ask = [
            "for-each-ref",
            "--contains",
            "HEAD",
            "--format=%(refname)",
            "refs/remotes/origin/main",
            "refs/remotes/origin/train",
        ];
        Ok(!git_at(dir).text(&ask)?.trim().is_empty())
    }

    /// Only the files that are in no commit, with one git call. The owner record is ours and does not count.
    pub fn files(dir: &Path) -> Result<WorkState, GitError> {
        let mut s = WorkState::default();
        let not_the_record = format!(":(exclude){}", crate::disk::record::FILE);
        let args = ["status", "--porcelain", "--untracked-files=normal", "--", ".", &not_the_record];
        for line in git_at(dir).text(&args)?.lines() {
            let b = line.as_bytes();
            if b.len() < 2 {
                // skip-ok: `git status --porcelain` v1 never prints a line under 4 bytes; only a blank line could be shorter.
                continue;
            }
            if b[0] == b'?' {
                s.untracked += 1;
                continue;
            }
            s.staged += u64::from(b[0] != b' ');
            s.modified += u64::from(b[1] != b' ');
            s.deleted += u64::from(b.starts_with(b" D"));
        }
        Ok(s)
    }

    /// The first thing only this folder has, as a sentence about it; `None` when there is nothing.
    pub fn holds(&self) -> Option<String> {
        let uncommitted = self.uncommitted();
        if !uncommitted.is_empty() {
            return Some(format!("it has uncommitted changes ({uncommitted})"));
        }
        if let Some(what) = self.stopped {
            return Some(format!("git stopped in {what} here, and what it set aside is in no commit"));
        }
        if let Some(file) = &self.hidden {
            return Some(format!("git was told not to look at {file}, so whether it is changed is not known"));
        }
        if self.stash.is_some() {
            return self.stash.clone();
        }
        if self.no_remote {
            return Some("it has no remote branch, so nothing in it is known to be pushed".to_string());
        }
        if self.unpushed > 0 {
            return Some(format!("it has {} commit(s) that are on no remote", self.unpushed));
        }
        self.tag
            .as_ref()
            .map(|t| format!("only a tag names a commit that is on no remote ({t})"))
    }

    /// The uncommitted part, for a message: `1 staged, 2 modified, 3 untracked`; empty when there is none.
    pub fn uncommitted(&self) -> String {
        let parts: Vec<String> = [(self.staged, "staged"), (self.modified, "modified"), (self.untracked, "untracked")]
            .iter()
            .filter(|(n, _)| *n > 0)
            .map(|(n, w)| format!("{n} {w}"))
            .collect();
        let mut said = parts.join(", ");
        if self.only_deleted() {
            said.push_str(
                ": only deleted files, so perhaps a removal of it was interrupted; `git restore .` in it brings them back, and \
                 `git worktree remove --force` finishes it",
            );
        }
        said
    }

    /// Whether deleted files are the only change: a removal that was killed leaves the folder so.
    pub fn only_deleted(&self) -> bool {
        self.deleted > 0 && self.modified == self.deleted && self.staged == 0
    }
}

/// Whether the top folder of the checkout git finds at `dir` is `dir` itself. Git looks upwards, so for a repository whose own git folder
/// is damaged it answers with the one around it.
pub fn is_top_of_its_checkout(dir: &Path) -> Result<bool, GitError> {
    let top = git_at(dir).text(&["rev-parse", "--show-toplevel"])?;
    Ok(key(Path::new(top.trim())) == key(dir))
}

fn stopped_in(git_dir: &Path) -> Result<Option<&'static str>, GitError> {
    for (mark, what) in STOPPED {
        match git_dir.join(mark).symlink_metadata() {
            Ok(_) => return Ok(Some(what)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                return Err(GitError {
                    args: format!("(reading {mark})"),
                    stderr: e.to_string(),
                });
            }
        }
    }
    Ok(None)
}

/// The first file git was told not to look at that is there. A sparse checkout marks files too, but those are not in the folder.
fn hidden_in(git: &Git<'_>, dir: &Path) -> Result<Option<String>, GitError> {
    let listed = git.text(&["ls-files", "-v", "-z"])?;
    // `S` is skip-worktree; a small letter is assume-unchanged.
    let marked = |l: &&str| l.starts_with(|c: char| c == 'S' || c.is_ascii_lowercase());
    let mut names = listed.split('\0').filter(marked).filter_map(|l| l.get(2..));
    Ok(names.find(|n| dir.join(n).symlink_metadata().is_ok()).map(str::to_string))
}

/// The remotes that are folders on this machine. A name with a scheme or a host is none; whatever else is there is one.
fn local_remotes(git: &Git<'_>, dir: &Path) -> Result<Vec<PathBuf>, GitError> {
    let names = git.text(&["remote"])?;
    let mut out = Vec::new();
    for name in names.lines() {
        // per-item: one config read per remote of one repository (one or two)
        for url in git.text(&["remote", "get-url", "--all", name])?.lines() {
            let path = dir.join(url.strip_prefix("file://").unwrap_or(url));
            if path.is_dir() {
                out.push(canonical(&path));
            }
        }
    }
    Ok(out)
}

/// The checkout's own git folder, and whether it is a linked worktree's, as git says it: not the repository's. A submodule and a
/// repository made with `--separate-git-dir` have a `.git` file too and are repositories of their own.
fn own_git_dir(git: &Git<'_>) -> Result<(PathBuf, bool), GitError> {
    let out = git.text(&["rev-parse", "--path-format=absolute", "--git-dir", "--git-common-dir"])?;
    match out.lines().collect::<Vec<_>>()[..] {
        [own, common] => Ok((PathBuf::from(own), own != common)),
        _ => Err(GitError {
            args: "rev-parse --git-dir --git-common-dir".into(),
            stderr: format!("it did not name two folders ({})", out.trim()),
        }),
    }
}

fn stash_of(git: &Git<'_>, linked: bool) -> Result<Option<String>, GitError> {
    let stashes = Stashes::read(git)?;
    if !linked {
        return Ok((!stashes.is_empty()).then(|| "it holds a stash".to_string()));
    }
    if stashes.is_empty() {
        return Ok(None);
    }
    let branch = git.text(&["branch", "--show-current"])?;
    Ok(stashes.naming(branch.trim()))
}

/// The stashes of a repository, by their subjects.
#[derive(Debug, Default)]
pub struct Stashes(Vec<String>);

impl Stashes {
    /// Reads them. **`git stash list` alone cannot be believed:** it prints nothing and succeeds when the stash's log is missing or
    /// unreadable (tried with git 2.98), so the ref is asked first, and a ref with no entry is an error, not "no stash".
    pub fn read(git: &Git<'_>) -> Result<Stashes, GitError> {
        let ask = ["for-each-ref", "--format=%(refname)", "refs/stash"];
        let found = git.output(&ask)?;
        // A broken ref is left out with a warning and exit 0.
        if !found.ok || !found.stderr.trim().is_empty() {
            return Err(GitError {
                args: ask.join(" "),
                stderr: found.stderr.trim().to_string(),
            });
        }
        if found.stdout.trim().is_empty() {
            return Ok(Stashes::default());
        }
        let list = ["stash", "list", "--format=%gs"];
        let subjects: Vec<String> = git.text(&list)?.lines().map(str::to_string).collect();
        if subjects.is_empty() {
            return Err(GitError {
                args: list.join(" "),
                stderr: "refs/stash exists and git lists no stash".into(),
            });
        }
        Ok(Stashes(subjects))
    }

    /// There is no stash.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The sentence when a stash names `branch` (git writes `WIP on <branch>:` or `On <branch>:`): its work is in no commit.
    pub fn naming(&self, branch: &str) -> Option<String> {
        let named = |s: &String| s.starts_with(&format!("WIP on {branch}:")) || s.starts_with(&format!("On {branch}:"));
        (!branch.is_empty() && self.0.iter().any(named)).then(|| format!("a stash names branch {branch} (its work is in no commit)"))
    }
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
        assert!(w[3].prunable && w[3].locked.is_none());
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
