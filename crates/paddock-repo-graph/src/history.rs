use crate::GraphError;

/// A commit: its id and subject line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Commit {
    /// The full id.
    pub id: String,
    /// The first line of the message.
    pub subject: String,
}

/// The port to the repository's history. CI plugs in `git` ([`GitHistory`], feature `git-history`); Pacenotes plugs in
/// its own reader.
pub trait History {
    /// The tracked files at the current state, sorted, `/`-separated.
    fn tracked_files(&self) -> Result<Vec<String>, GraphError>;
    /// The files that differ between two revisions (renames as delete plus add), in git's order.
    fn changed_files(&self, base: &str, head: &str) -> Result<Vec<String>, GraphError>;
    /// A file's text at a revision, or `None` when the revision has no such file.
    fn file_at(&self, rev: &str, path: &str) -> Result<Option<String>, GraphError>;
    /// Up to `limit` commits of `range` (a revision or `a..b`), newest first.
    fn log(&self, range: &str, limit: usize) -> Result<Vec<Commit>, GraphError>;
}

/// The unit separator between the id and the subject in the log format [`GitHistory`] asks for.
const FIELD: char = '\u{1f}';

/// Parses `git log --format=%H<US>%s` output; lines without the separator are skipped.
pub fn parse_log(text: &str) -> Vec<Commit> {
    text.lines()
        .filter_map(|l| l.split_once(FIELD))
        .map(|(id, subject)| Commit {
            id: id.to_string(),
            subject: subject.to_string(),
        })
        .collect()
}

/// The variables that select a repository, work tree, index or object store. `git -C <root>` does not override them, so a
/// reader of `root` removes them from its child: git sets `GIT_DIR` for a hook, and a tool the hook starts that reads another
/// worktree (a pushed commit's throw-away copy) would otherwise read the pushing worktree.
#[cfg(feature = "git-history")]
pub const GIT_REPO_VARS: [&str; 8] = [
    "GIT_DIR",
    "GIT_WORK_TREE",
    "GIT_INDEX_FILE",
    "GIT_OBJECT_DIRECTORY",
    "GIT_COMMON_DIR",
    "GIT_PREFIX",
    "GIT_NAMESPACE",
    "GIT_ALTERNATE_OBJECT_DIRECTORIES",
];

/// `git` through `paddock-proc`, every call ended when nothing of it moves.
#[cfg(feature = "git-history")]
pub struct GitHistory {
    root: std::path::PathBuf,
    limits: paddock_proc::Limits,
    program: std::ffi::OsString,
}

#[cfg(feature = "git-history")]
impl GitHistory {
    /// For the repository whose working tree is `root`.
    pub fn new(root: impl Into<std::path::PathBuf>) -> GitHistory {
        GitHistory {
            root: root.into(),
            limits: paddock_proc::Limits::hang_guarded(),
            program: "git".into(),
        }
    }

    /// The same with a call that is ended after `quiet` without a move (tests).
    pub fn stall(mut self, quiet: std::time::Duration) -> GitHistory {
        self.limits = self.limits.stall(quiet);
        self
    }

    /// The same with another `git` program (a full path, or a name that is not there, for tests).
    pub fn with_program(mut self, program: impl Into<std::ffi::OsString>) -> GitHistory {
        self.program = program.into();
        self
    }

    /// The child of one call: `git -C root args` with no repository-selecting variable of ours.
    fn command(&self, args: &[&str]) -> std::process::Command {
        let mut cmd = paddock_proc::command(&self.program);
        cmd.arg("-C").arg(&self.root).args(args);
        for v in GIT_REPO_VARS {
            cmd.env_remove(v);
        }
        cmd
    }

    fn git(&self, args: &[&str]) -> Result<paddock_proc::Output, GraphError> {
        let cmd = self.command(args);
        paddock_proc::run_bounded(cmd, self.limits.max_output(1 << 28))
            .map_err(|e| GraphError::History(e.to_string()))
    }

    fn lines(&self, args: &[&str]) -> Result<Vec<String>, GraphError> {
        let out = self.git(args)?;
        lines_in(&out, args.first().unwrap_or(&""))
    }
}

/// The lines that `git question` printed.
#[cfg(feature = "git-history")]
fn lines_in(out: &paddock_proc::Output, question: &str) -> Result<Vec<String>, GraphError> {
    Ok(good(out, question)?
        .lines()
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect())
}

/// A file as `git show` printed it; `None` when git says that it isn't there.
#[cfg(feature = "git-history")]
fn file_in(out: &paddock_proc::Output) -> Result<Option<String>, GraphError> {
    // A git that we ended did not say that the file is absent.
    if let Some(why) = out.unfinished() {
        return Err(GraphError::History(format!("git show {why}")));
    }
    out.success().then(|| whole(out)).transpose()
}

#[cfg(feature = "git-history")]
fn commits_in(out: &paddock_proc::Output) -> Result<Vec<Commit>, GraphError> {
    Ok(parse_log(&good(out, "log")?))
}

/// What `git question` printed, when git ended well and nothing of it is missing.
#[cfg(feature = "git-history")]
fn good(out: &paddock_proc::Output, question: &str) -> Result<String, GraphError> {
    if !out.success() {
        let why = out.stderr().shown();
        let why = why.trim();
        return Err(GraphError::History(format!("git {question} failed: {why}")));
    }
    whole(out)
}

/// What git printed, when nothing of it is missing.
#[cfg(feature = "git-history")]
fn whole(out: &paddock_proc::Output) -> Result<String, GraphError> {
    let text = out.stdout().text();
    text.map_err(|cut| GraphError::History(cut.to_string()))
}

/// A revision that starts with `-` would be read by git as an option; it is refused instead.
#[cfg(feature = "git-history")]
fn check_rev(rev: &str) -> Result<(), GraphError> {
    if rev.starts_with('-') {
        return Err(GraphError::History(format!(
            "{rev:?} is not a revision (it starts with '-'). Pass a branch, tag or commit id."
        )));
    }
    Ok(())
}

#[cfg(feature = "git-history")]
impl History for GitHistory {
    fn tracked_files(&self) -> Result<Vec<String>, GraphError> {
        self.lines(&["ls-files"])
    }

    fn changed_files(&self, base: &str, head: &str) -> Result<Vec<String>, GraphError> {
        check_rev(base)?;
        check_rev(head)?;
        self.lines(&["diff", "--name-only", "--no-renames", base, head])
    }

    fn file_at(&self, rev: &str, path: &str) -> Result<Option<String>, GraphError> {
        check_rev(rev)?;
        file_in(&self.git(&["show", &format!("{rev}:{path}")])?)
    }

    fn log(&self, range: &str, limit: usize) -> Result<Vec<Commit>, GraphError> {
        check_rev(range)?;
        let n = format!("-n{limit}");
        commits_in(&self.git(&["log", &n, &format!("--format=%H{FIELD}%s"), range])?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Git's hook environment (`GIT_DIR` of the pushing worktree) must not reach a call that names another folder.
    #[cfg(feature = "git-history")]
    #[test]
    fn a_call_removes_every_variable_that_selects_a_repository_and_keeps_the_arguments() {
        let h = GitHistory::new("/some/worktree");
        let cmd = h.command(&["ls-files"]);
        let removed: std::collections::BTreeSet<String> = cmd
            .get_envs()
            .filter(|(_, v)| v.is_none())
            .map(|(k, _)| k.to_string_lossy().into_owned())
            .collect();
        let want: std::collections::BTreeSet<String> =
            GIT_REPO_VARS.iter().map(|s| s.to_string()).collect();
        assert!(!want.is_empty() && removed == want, "{removed:?}");
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(args, ["-C", "/some/worktree", "ls-files"]);
    }

    #[cfg(feature = "git-history")]
    #[test]
    fn a_revision_that_looks_like_an_option_is_refused_before_git_runs() {
        let h = GitHistory::new(".").with_program("paddock-no-such-git");
        for result in [
            h.changed_files("--output=x", "HEAD").err(),
            h.changed_files("HEAD", "-x").err(),
            h.file_at("--help", "a").err(),
            h.log("--all", 1).err(),
        ] {
            let msg = result.unwrap().to_string();
            assert!(msg.contains("starts with '-'"), "{msg}");
        }
    }

    /// git ends well and says only a part: each answer is an error, never a shorter list.
    #[cfg(feature = "git-history")]
    #[test]
    fn what_git_said_only_in_part_is_an_error() {
        let said = "one\ntw";
        let out = paddock_proc::Output::fake(paddock_proc::Outcome::fake_exit(0), said, "");
        assert_eq!(lines_in(&out, "ls-files").unwrap(), ["one", "tw"]);
        assert_eq!(file_in(&out).unwrap().as_deref(), Some(said));
        assert!(commits_in(&out).is_ok());
        let out = out.held();
        for result in [
            lines_in(&out, "ls-files").err(),
            file_in(&out).err(),
            commits_in(&out).err(),
        ] {
            let why = result.expect("it is an error").to_string();
            assert!(why.contains("left behind"), "{why}");
        }
    }

    /// Only git's own end says that the file is absent.
    #[cfg(all(unix, feature = "git-history"))]
    #[test]
    fn a_git_that_was_ended_does_not_say_that_a_file_is_absent() {
        let t = tempfile::tempdir().unwrap();
        let git = t.path().join("git");
        let asks = || GitHistory::new(t.path()).with_program(&git);
        paddock_testkit::exe::write_program(&git, "#!/bin/sh\nexec sleep 30\n").unwrap();
        // clock: expires — the git that hangs says nothing for longer than this
        let limit = std::time::Duration::from_secs(1);
        assert!(asks().stall(limit).file_at("a", "b").is_err());
        // One that ends by itself gets the time that it needs (roadmap 1908).
        paddock_testkit::exe::write_program(&git, "#!/bin/sh\nsleep 3\nexit 128\n").unwrap();
        assert_eq!(asks().file_at("a", "b").unwrap(), None);
    }

    #[test]
    fn log_lines_split_on_the_separator() {
        let text = "abc\u{1f}feat: one\ndef\u{1f}fix: two \u{1f} x\nnoise\n";
        let c = parse_log(text);
        assert_eq!(c.len(), 2);
        assert_eq!(
            c[0],
            Commit {
                id: "abc".into(),
                subject: "feat: one".into()
            }
        );
        assert_eq!(c[1].subject, "fix: two \u{1f} x");
        assert!(parse_log("").is_empty());
    }
}
