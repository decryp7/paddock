//! The rules in force: one copy per repository, in its git common folder, so that every worktree obeys the same rules however old its files
//! are, and a branch that changes them changes nothing before it has landed.
//!
//! The copy is written from the default branch of the remote (`origin/HEAD`), never from files of a checkout. Finding it takes no git: two
//! small files say where the common folder is.

use super::file::Rules;
use paddock_proc::{Limits, run_bounded};
use std::path::{Path, PathBuf};

/// The rules file of a repository, in its root.
pub const SOURCE: &str = ".agent-commands.toml";

/// Its copy in force, in the git common folder.
const COPY: &str = "devkit/agent-commands.toml";

/// What the first line of a copy begins with; the commit follows.
const FROM: &str = "# In force. Written from commit ";

/// A checkout of a repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkout {
    /// The folder with `.git`.
    pub root: PathBuf,
    /// The git folder that all worktrees of the repository share.
    pub common: PathBuf,
    /// Whether this is the checkout that holds the common folder, and no linked worktree.
    pub main: bool,
}

impl Checkout {
    /// The checkout that `dir` lies in; `None` outside of one.
    ///
    /// # Errors
    ///
    /// When a file on the way is there and cannot be read.
    pub fn of(dir: &Path) -> Result<Option<Checkout>, String> {
        let read = |file: &Path| {
            std::fs::read_to_string(file)
                .map_err(|e| format!("{} cannot be read: {e}", file.display()))
        };
        // Of a part of a path, or of none, nobody could say which folders lie above it.
        if !dir.has_root() {
            return Err(format!("`{}` is no whole path of a folder", dir.display()));
        }
        for root in dir.ancestors() {
            let git = root.join(".git");
            let kind = match std::fs::metadata(&git) {
                Ok(kind) => kind,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(format!("{} cannot be read: {e}", git.display())),
            };
            let root = root.to_path_buf();
            if kind.is_dir() {
                let (common, main) = (git, true);
                return Ok(Some(Checkout { root, common, main }));
            }
            // A linked worktree: `.git` names its own git folder, whose `commondir` names the shared one.
            let text = read(&git)?;
            let own = text
                .trim()
                .strip_prefix("gitdir:")
                .ok_or_else(|| format!("{} does not name a git folder", git.display()))?;
            let own = root.join(own.trim());
            let shared = own.join("commondir");
            // A submodule has none: its git folder is all its own.
            let submodule = !shared
                .try_exists()
                .map_err(|e| format!("{} cannot be read: {e}", shared.display()))?;
            let (common, main) = if !submodule {
                (plain(&own.join(read(&shared)?.trim())), false)
            } else {
                (own, true)
            };
            return Ok(Some(Checkout { root, common, main }));
        }
        Ok(None)
    }

    /// Where the copy lies.
    pub fn copy(&self) -> PathBuf {
        self.common.join(COPY)
    }
}

/// `path` without `x/..`; the file system is not asked, so a link in it is not followed.
fn plain(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::ParentDir => drop(out.pop()),
            std::path::Component::CurDir => {}
            part => out.push(part),
        }
    }
    out
}

/// `path` as one word of a line that a person pastes into a shell.
pub fn quoted(path: &Path) -> String {
    format!("'{}'", path.display().to_string().replace('\'', r"'\''"))
}

/// The rules in force, and the commit they are from.
pub struct InForce {
    /// The rules.
    pub rules: Rules,
    /// The commit.
    pub commit: String,
}

/// Reads the copy `file`; `None` when there is none.
///
/// # Errors
///
/// When it is there and cannot be read or is not understood in full.
pub fn read(file: &Path) -> Result<Option<InForce>, String> {
    let said = |e: &dyn std::fmt::Display| format!("{}: {e}", file.display());
    let text = match std::fs::read_to_string(file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(said(&e)),
    };
    let first = text.lines().next().unwrap_or_default();
    let commit = first
        .strip_prefix(FROM)
        .and_then(|rest| rest.split_whitespace().next())
        .ok_or_else(|| said(&"its first line does not name a commit"))?
        .to_string();
    let rules = Rules::parse(&text).map_err(|e| said(&e))?;
    Ok(Some(InForce { rules, commit }))
}

/// Rules that were read and understood, and are not in force yet.
pub struct Next {
    copy: PathBuf,
    text: String,
}

impl Next {
    /// What the copy will say.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// Writes them beside the copy in force and reads them back: the disk took them, and only a rename is left. Nothing has changed yet.
    ///
    /// # Errors
    ///
    /// When they cannot be written or read again.
    pub fn beside(self) -> Result<Ready, String> {
        let new = self.copy.with_extension("toml.next");
        paddock_env::write_atomic(&new, self.text.as_bytes(), false)
            .map_err(|e| format!("cannot write {}: {e}", new.display()))?;
        let now = read(&new)?.ok_or_else(|| format!("{} is gone again", new.display()))?;
        let copy = self.copy;
        Ok(Ready { copy, new, now })
    }
}

/// Rules that lie beside the copy in force. Dropped, they are gone, and the old ones hold.
pub struct Ready {
    copy: PathBuf,
    new: PathBuf,
    now: InForce,
}

impl Ready {
    /// Puts them in force, in one step. Where the copy lies, how many rules hold now and the commit they are from.
    ///
    /// # Errors
    ///
    /// When the copy cannot be replaced; the old one holds then.
    pub fn take(self) -> Result<(PathBuf, usize, String), String> {
        std::fs::rename(&self.new, &self.copy)
            .map_err(|e| format!("cannot replace {}: {e}", self.copy.display()))?;
        Ok((
            self.copy.clone(),
            self.now.rules.len(),
            self.now.commit.clone(),
        ))
    }
}

impl Drop for Ready {
    fn drop(&mut self) {
        // In force it is not there under this name any more.
        paddock_proc::cleanup::remove_file_warn(&self.new);
    }
}

/// The rules of the default branch of `origin`, for the repository of `dir`. Nothing is changed.
///
/// # Errors
///
/// When the branch or its file cannot be read, or this program does not understand the file in full.
pub fn next(dir: &Path) -> Result<Next, String> {
    let here =
        Checkout::of(dir)?.ok_or_else(|| format!("{} is in no git checkout", dir.display()))?;
    let git = |args: &[&str]| -> Result<String, String> {
        let mut cmd = paddock_proc::command("git");
        cmd.arg("-C").arg(&here.root).args(args);
        // A caller that is a git hook would send it to another repository.
        for var in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_COMMON_DIR",
        ] {
            cmd.env_remove(var);
        }
        let out = run_bounded(cmd, Limits::hang_guarded()).map_err(|e| e.to_string())?;
        if !out.success() {
            let said = out.stderr().shown();
            return Err(format!("git {}: {}", args.join(" "), said.trim()));
        }
        out.stdout().text().map_err(|cut| cut.to_string())
    };
    // Whatever stops git here, the rules in force stay: this is an error, never "there are none".
    let commit = git(&["rev-parse", "--verify", "refs/remotes/origin/HEAD^{commit}"])
        .map_err(|e| {
            format!("{e}. The default branch of `origin` is not known here: `git remote set-head origin -a` looks it up")
        })?;
    let commit = commit.trim();
    let text = git(&["show", &format!("{commit}:{SOURCE}")])?;
    Rules::parse(&text).map_err(|e| format!("{SOURCE} of commit {commit}: {e}"))?;
    let copy = here.copy();
    let text = format!(
        "{FROM}{commit} of origin's default branch; a change here is lost with the next one.\n{text}"
    );
    Ok(Next { copy, text })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(instead: &str) -> String {
        format!("[[rule]]\nid='no-force-push'\nkind='built-in'\ninstead='{instead}'\n")
    }

    fn git(dir: &Path, args: &[&str]) {
        let mut cmd = paddock_testkit::TestCommand::new("git");
        let out = cmd.arg("-C").arg(dir).args(args).output().unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
    }

    fn commit(dir: &Path, text: &str) {
        std::fs::write(dir.join(SOURCE), text).unwrap();
        git(dir, &["add", SOURCE]);
        git(dir, &["commit", "-qm", "rules"]);
    }

    #[test]
    fn the_copy_comes_from_the_default_branch_and_every_worktree_finds_it() {
        let t = paddock_testkit::tempdir();
        let home = paddock_env::winpath::real(t.path()).unwrap();
        let (server, here, tree) = (home.join("server"), home.join("here"), home.join("tree"));
        std::fs::create_dir_all(&server).unwrap();
        git(&server, &["init", "-q", "-b", "trunk"]);
        commit(&server, &file("landed"));
        git(&home, &["clone", "-q", "server", "here"]);
        git(&here, &["worktree", "add", "-q", "-b", "mine", "../tree"]);

        let seen = |dir: &Path| Checkout::of(dir).unwrap().unwrap();
        std::fs::create_dir_all(tree.join("a/b")).unwrap();
        assert!(seen(&here).main && !seen(&tree.join("a/b")).main);
        assert_eq!(
            (seen(&tree).root, seen(&tree).common),
            (tree.clone(), here.join(".git"))
        );
        assert_eq!(Checkout::of(&home).unwrap(), None);
        assert!(read(&seen(&tree).copy()).unwrap().is_none(), "none yet");

        // What a branch says counts for nothing, committed or not.
        commit(&tree, &file("branch"));
        std::fs::write(here.join(SOURCE), "not a rules file").unwrap();
        let ready = next(&tree).unwrap().beside().unwrap();
        assert!(read(&seen(&tree).copy()).unwrap().is_none(), "not yet");
        drop(ready);
        let ready = next(&tree).unwrap().beside().unwrap();
        let (copy, rules, from) = ready.take().unwrap();
        assert_eq!(copy, seen(&here).copy());
        let beside = std::fs::read_dir(copy.parent().unwrap()).unwrap().count();
        assert_eq!(beside, 1, "nothing is left beside it");
        let text = std::fs::read_to_string(&copy).unwrap();
        assert!(text.contains("landed") && text.starts_with(FROM), "{text}");
        assert_eq!((rules, from.len()), (1, 40));

        // A file this program does not understand is not taken: the old copy stays, and the error names the commit.
        commit(&server, &file("x").replace("built-in", "of-tomorrow"));
        git(&here, &["fetch", "-q"]);
        let why = next(&tree).err().unwrap();
        assert!(why.contains("of-tomorrow") && why.contains(SOURCE), "{why}");
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), text);
    }

    /// The answer is longer than what is kept of one. A part of the rules is never judged, whatever the parser would say about it.
    #[test]
    fn rules_that_came_only_in_part_are_no_rules() {
        let t = paddock_testkit::tempdir();
        let home = paddock_env::winpath::real(t.path()).unwrap();
        let (server, here) = (home.join("server"), home.join("here"));
        std::fs::create_dir_all(&server).unwrap();
        git(&server, &["init", "-q", "-b", "trunk"]);
        let long = "# x\n".repeat(paddock_proc::DEFAULT_MAX_OUTPUT / 4);
        commit(&server, &format!("{}{long}{}", file("a"), file("b")));
        git(&home, &["clone", "-q", "server", "here"]);
        let why = next(&here).err().unwrap();
        assert!(
            why.contains("git printed more than") && why.contains("standard output"),
            "{why}"
        );
    }

    #[test]
    fn a_path_is_one_word_of_a_shell_line() {
        assert_eq!(
            quoted(&Path::new("a b").join("it's")),
            if cfg!(windows) {
                r"'a b\it'\''s'"
            } else {
                r"'a b/it'\''s'"
            }
        );
    }

    #[test]
    fn a_copy_that_is_damaged_is_an_error_and_not_no_rules() {
        let t = tempfile::tempdir().unwrap();
        let copy = t.path().join("copy.toml");
        assert!(read(&copy).unwrap().is_none());
        for bad in [
            String::new(),
            file("x"),
            format!("{FROM}abc\n[[rule]"),
            format!("{FROM}abc\n"),
        ] {
            std::fs::write(&copy, &bad).unwrap();
            assert!(read(&copy).is_err(), "{bad}");
        }
        std::fs::write(&copy, format!("{FROM}abc of x\n{}", file("x"))).unwrap();
        assert_eq!(read(&copy).unwrap().unwrap().commit, "abc");
        // Neither is a `.git` that says nothing, nor a folder that nobody knows.
        std::fs::write(t.path().join(".git"), "").unwrap();
        assert!(Checkout::of(t.path()).is_err());
        assert!(Checkout::of(Path::new("")).is_err());
    }

    /// Taken for a repository of its own it would have no rules, and every command would run.
    #[cfg(unix)]
    #[test]
    fn a_worktree_whose_repository_cannot_be_read_is_an_error_and_no_repository_of_its_own() {
        let t = tempfile::tempdir().unwrap();
        let own = t.path().join("own");
        std::fs::create_dir(&own).unwrap();
        std::fs::write(
            t.path().join(".git"),
            format!("gitdir: {}\n", own.display()),
        )
        .unwrap();
        assert!(Checkout::of(t.path()).unwrap().unwrap().main, "a submodule");
        // A link to itself cannot be followed, by root neither.
        std::os::unix::fs::symlink("commondir", own.join("commondir")).unwrap();
        let why = Checkout::of(t.path()).unwrap_err();
        assert!(why.contains("commondir cannot be read"), "{why}");
    }
}
