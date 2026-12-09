//! The one resolver of a base ref (user decision 336, 2026-12-08; ER-21, ER-33, ER-50).
//!
//! A check or tool that compares the tree with its base (a merge base, the paths changed since it, a register at it) names a ref:
//! `origin/main`, the train it targets (`PADDOCK_BASE_REF`), or a bare `main`. A clone's `origin/main` is only the snapshot its last
//! fetch took, and its local `main` is older still: a runner whose `main` is stale reads every change main took since as this branch's
//! (trial 9926: C183 blamed a branch for a file deleted on 2026-11-12; nightly 9578: C186). [`resolve`] never returns such a ref. For a
//! ref that follows a remote branch (`<remote>/<branch>`, or a bare `<branch>` the remote has) it asks the remote for the branch's tip
//! now, fetches the objects when the clone lacks them, and returns that commit id. When the remote cannot be asked it returns the
//! cause: the caller reports "not measured", never a comparison against an old ref (ER-33).
//!
//! A ref with no remote behind it (a commit id, a ref of a clone with no remote, a local-only branch) is checked to name a commit
//! and returned as written. One answer per clone and remote branch is kept for the process, so a run that reads the base many times asks the
//! remote once.

use crate::git::Git;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

/// An answer of [`resolve`]: the commit id, or why it cannot be told.
type Answer = Result<String, String>;

/// Answers already given in this process, by clone folder and ref.
static ANSWERS: LazyLock<Mutex<HashMap<(PathBuf, String), Answer>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// The commit `base_ref` means now, as a full id, or why it cannot be told (see the module text). Only an answer that took the remote
/// is kept for the process; a ref no remote follows is read from the clone each time, because its holder may move it.
pub fn resolve(root: &Path, base_ref: &str) -> Result<String, String> {
    let git = Git::new(root);
    let Some((remote, branch)) = follows(&git, base_ref)? else {
        let spec = format!("{base_ref}^{{commit}}");
        return git
            .text(&["rev-parse", "--verify", "--quiet", &spec])
            .map(|t| t.trim().to_string())
            .map_err(|_| format!("the base {base_ref} names no commit in this clone (no remote follows it)"));
    };
    let key = (root.to_path_buf(), format!("{remote}/{branch}"));
    if let Some(known) = ANSWERS.lock().unwrap_or_else(|p| p.into_inner()).get(&key) {
        return known.clone();
    }
    let answer = ask_remote(root, &git, &remote, &branch);
    ANSWERS.lock().unwrap_or_else(|p| p.into_inner()).insert(key, answer.clone());
    answer
}

/// The remote and branch a ref follows: `<remote>/<branch>` (or `refs/remotes/<remote>/<branch>`) for a configured remote, else a bare
/// `<branch>` that `origin` has a tracking ref for; `None` for anything else.
fn follows(git: &Git<'_>, base_ref: &str) -> Result<Option<(String, String)>, String> {
    let remotes = git.text(&["remote"]).map_err(|e| e.to_string())?;
    let remotes: Vec<&str> = remotes.lines().map(str::trim).filter(|r| !r.is_empty()).collect();
    if remotes.is_empty() {
        return Ok(None);
    }
    let name = base_ref.strip_prefix("refs/remotes/").unwrap_or(base_ref);
    if let Some((remote, branch)) = name.split_once('/')
        && remotes.contains(&remote)
        && !branch.is_empty()
    {
        return Ok(Some((remote.to_string(), branch.to_string())));
    }
    let tracked = format!("refs/remotes/origin/{name}");
    if remotes.contains(&"origin")
        && git
            .succeeds(&["rev-parse", "--verify", "--quiet", &tracked])
            .map_err(|e| e.to_string())?
    {
        return Ok(Some(("origin".to_string(), name.to_string())));
    }
    Ok(None)
}

/// The remote branch's tip now, with its objects in the clone.
fn ask_remote(root: &Path, git: &Git<'_>, remote: &str, branch: &str) -> Result<String, String> {
    let reference = format!("refs/heads/{branch}");
    let asked = Git::new(root)
        .with_own_environment()
        .output(&["ls-remote", remote, &reference])
        .map_err(|e| format!("cannot ask {remote} for {branch}: {e}"))?;
    if !asked.ok {
        let why = asked.stderr.lines().next().unwrap_or("").trim().to_string();
        return Err(format!("cannot ask {remote} for {branch}: {why}"));
    }
    let tip = asked
        .stdout
        .lines()
        .find_map(|l| {
            l.split_once('\t')
                .filter(|(_, r)| *r == reference)
                .map(|(sha, _)| sha.trim().to_string())
        })
        .ok_or_else(|| format!("{remote} has no branch {branch}"))?;
    if git.has_commit(&tip)? {
        return Ok(tip);
    }
    let refspec = format!("+{reference}:refs/remotes/{remote}/{branch}");
    let fetched = Git::new(root)
        .with_own_environment()
        .output(&["fetch", "--quiet", "--no-tags", remote, &refspec])
        .map_err(|e| format!("cannot fetch {branch} from {remote}: {e}"))?;
    if !fetched.ok {
        let why = fetched.stderr.lines().next().unwrap_or("").trim().to_string();
        return Err(format!("cannot fetch {branch} from {remote}: {why}"));
    }
    if Git::new(root).has_commit(&tip)? {
        Ok(tip)
    } else {
        Err(format!("{remote}'s {branch} is {tip}, which a fetch did not bring in"))
    }
}

/// Fixtures of the tests that adopt the resolver: a clone whose own `main` and `origin/main` are stale.
#[cfg(test)]
pub(crate) mod fixture {
    use std::path::{Path, PathBuf};

    /// Runs git in `dir` through the one way this tool starts it.
    pub fn git(dir: &Path, args: &[&str]) -> String {
        let out = crate::git_env::git()
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    /// A bare `origin` with one commit, and a clone of it, topic-checked-out on top of `main`'s NEWER commit while the clone's own
    /// `main` and `origin/main` still name the first one: what a runner that never refreshed `main` has.
    pub struct Stale {
        /// Keeps the folders.
        pub dir: tempfile::TempDir,
        /// The clone (HEAD is the topic).
        pub clone: PathBuf,
        /// What `origin/main` says in the clone, and `main` too: the old tip.
        pub old: String,
        /// The remote's real tip: the commit the topic grew from.
        pub tip: String,
    }

    /// Builds it. The topic adds `topic.txt`; the tip commit adds `moved-by-main.toml` (what a stale base would blame the topic for).
    pub fn stale() -> Stale {
        let dir = tempfile::tempdir().unwrap();
        // No line-ending conversion: this tool starts git without the user's configuration, so a CRLF checkout (Windows) would read as edited.
        let (origin, clone, other) = (dir.path().join("origin.git"), dir.path().join("clone"), dir.path().join("other"));
        git(dir.path(), &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
        git(
            dir.path(),
            &[
                "clone",
                "-q",
                "-c",
                "core.autocrlf=false",
                origin.to_str().unwrap(),
                other.to_str().unwrap(),
            ],
        );
        git(&other, &["checkout", "-q", "-b", "main"]);
        for f in ["a.toml", "Cargo.lock", "x.rs", "package.json", "package-lock.json"] {
            std::fs::write(other.join(f), "a\n").unwrap();
        }
        git(&other, &["add", "."]);
        git(&other, &["commit", "-q", "-m", "first"]);
        git(&other, &["push", "-q", "origin", "main"]);
        git(
            dir.path(),
            &[
                "clone",
                "-q",
                "-c",
                "core.autocrlf=false",
                origin.to_str().unwrap(),
                clone.to_str().unwrap(),
            ],
        );
        let old = git(&clone, &["rev-parse", "origin/main"]);
        std::fs::write(other.join("moved-by-main.toml"), "m\n").unwrap();
        git(&other, &["add", "."]);
        git(&other, &["commit", "-q", "-m", "main moves on"]);
        git(&other, &["push", "-q", "origin", "main"]);
        let tip = git(&other, &["rev-parse", "HEAD"]);
        // The clone gets the new commit by id only (as a trial's checkout does), so its origin/main and main stay at `old`.
        git(&clone, &["fetch", "-q", "--no-tags", "origin", &format!("+{tip}:refs/heads/fresh")]);
        git(&clone, &["checkout", "-q", "fresh"]);
        std::fs::write(clone.join("topic.txt"), "t\n").unwrap();
        git(&clone, &["add", "."]);
        git(&clone, &["commit", "-q", "-m", "topic"]);
        assert_eq!(
            git(&clone, &["rev-parse", "origin/main"]),
            old,
            "the fixture's origin/main must be stale"
        );
        assert_eq!(git(&clone, &["rev-parse", "main"]), old, "the fixture's main must be stale");
        Stale { dir, clone, old, tip }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fixture::{git, stale};

    /// Positive control (user decision 336): the clone's `main` and `origin/main` are stale; the answer is the remote's tip, for the
    /// remote form and for the bare form, and the clone is not told a stale ref.
    #[test]
    fn a_stale_local_main_and_a_stale_tracking_ref_both_resolve_to_the_remotes_tip() {
        let s = stale();
        assert_ne!(s.old, s.tip);
        assert_eq!(resolve(&s.clone, "origin/main").unwrap(), s.tip);
        assert_eq!(resolve(&s.clone, "main").unwrap(), s.tip);
        assert_eq!(resolve(&s.clone, "refs/remotes/origin/main").unwrap(), s.tip);
    }

    /// The remote's tip the clone lacks is fetched, then answered.
    #[test]
    fn a_tip_the_clone_lacks_is_fetched() {
        let s = stale();
        let dir = s.dir.path();
        let other = dir.join("other");
        std::fs::write(other.join("later.txt"), "l\n").unwrap();
        git(&other, &["add", "."]);
        git(&other, &["commit", "-q", "-m", "later"]);
        git(&other, &["push", "-q", "origin", "main"]);
        let newest = git(&other, &["rev-parse", "HEAD"]);
        assert!(!Git::new(&s.clone).has_commit(&newest).unwrap());
        assert_eq!(resolve(&s.clone, "origin/main").unwrap(), newest);
        assert!(Git::new(&s.clone).has_commit(&newest).unwrap());
    }

    /// A ref no remote follows is checked and returned as written; a name that is no commit is an error naming it.
    #[test]
    fn a_ref_with_no_remote_behind_it_is_returned_as_written_and_a_missing_one_is_an_error() {
        let d = tempfile::tempdir().unwrap();
        git(d.path(), &["init", "-q", "-b", "main"]);
        std::fs::write(d.path().join("f"), "x").unwrap();
        git(d.path(), &["add", "."]);
        git(d.path(), &["commit", "-q", "-m", "one"]);
        let head = git(d.path(), &["rev-parse", "HEAD"]);
        assert_eq!(resolve(d.path(), "main").unwrap(), head);
        assert_eq!(resolve(d.path(), &head).unwrap(), head);
        assert!(resolve(d.path(), "nope").unwrap_err().contains("nope"));
    }

    /// Not measured, with the cause, when the remote cannot be asked: never the stale ref (ER-33).
    #[test]
    fn a_remote_that_cannot_be_asked_is_an_error_with_its_cause_never_the_stale_ref() {
        let s = stale();
        let gone = s.dir.path().join("no-such-origin.git");
        git(&s.clone, &["remote", "set-url", "origin", gone.to_str().unwrap()]);
        let why = resolve(&s.clone, "origin/main").unwrap_err();
        assert!(why.contains("cannot ask origin for main"), "{why}");
    }
}
