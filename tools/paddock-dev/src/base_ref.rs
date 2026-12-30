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
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::fan_out::held;
use crate::git::Git;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

/// The next step where the base or a file at it could not be read. This module asks the server and fetches by itself, so a plain `git fetch` brings
/// nothing new: either the history is cut, or the server doesn't answer.
pub const NOT_READ: &str = "In a shallow clone run `git fetch --unshallow origin` (in a CI job: fetch-depth: 0). Else the reason names what failed; `git ls-remote origin main` shows whether the server answers.";

/// An answer of [`resolve`]: the commit id, or why it cannot be told.
type Answer = Result<String, String>;

/// Answers already given in this process, by clone folder and ref.
static ANSWERS: LazyLock<Mutex<HashMap<(PathBuf, String), Answer>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// The commit `base_ref` means now, as a full id, or why it cannot be told (see the module text). Only an answer that took the remote
/// is kept for the process; a ref no remote follows is read from the clone each time, because its holder may move it.
pub fn resolve(root: &Path, base_ref: &str) -> Result<String, String> {
    let git = Git::new(root);
    let Some((remote, branch)) = follows(&git, base_ref)? else {
        return git
            .commit_id(base_ref)?
            .ok_or_else(|| format!("the base {base_ref} names no commit in this clone (no remote follows it)"));
    };
    refuse_a_service_under_test(&git, &remote);
    let key = (root.to_path_buf(), format!("{remote}/{branch}"));
    if let Some(known) = held(&ANSWERS).get(&key) {
        return known.clone();
    }
    let answer = ask_remote(root, &git, &remote, &branch);
    held(&ANSWERS).insert(key, answer.clone());
    answer
}

/// Why [`compare_base`] could not tell: the failed command as the JavaScript host words it (`Command failed: git ...`) and git's words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompareError {
    /// The failed command line.
    pub command: String,
    /// What it said (or why the base cannot be resolved).
    pub why: String,
}

/// The commit a change is compared with: the merge base of HEAD and what `base_ref` means now ([`resolve`]), and, when HEAD is its own
/// merge base (a push to main, the nightly on main, a tag on main), the commit's first parent. The one definition for every reader of a
/// base revision (growth checks, `dev ci old-versions`): a reader that used the plain merge base would look at HEAD where the checks look
/// at HEAD^1. The JavaScript host's `mergeBaseOf` (conformance/src/util/baseline.mjs) is its copy, held equal by the parity test.
pub fn compare_base(root: &Path, base_ref: &str) -> Result<String, CompareError> {
    let git = Git::new(root);
    let run = |args: &[&str]| {
        git.text(args).map(|t| t.trim().to_string()).map_err(|e| CompareError {
            command: format!("Command failed: git {}", args.join(" ")),
            why: e.stderr,
        })
    };
    // HEAD first: the error of a folder with no commit names `git rev-parse HEAD`, as the JavaScript host's does.
    let head = run(&["rev-parse", "HEAD"])?;
    let base = plain_merge_base(root, base_ref)?;
    if base == head {
        return run(&["rev-parse", "HEAD^1"]);
    }
    Ok(base)
}

/// The plain merge base of HEAD and what `base_ref` means now ([`resolve`]): on main, HEAD itself (not its first parent, which
/// [`compare_base`] gives growth checks). What a tree inherits from its base, such as the records a register already carried
/// (decision 811), is read here.
pub fn plain_merge_base(root: &Path, base_ref: &str) -> Result<String, CompareError> {
    let failed = |tip: &str, why: String| CompareError {
        command: format!("Command failed: git merge-base HEAD {tip}"),
        why,
    };
    let tip = resolve(root, base_ref).map_err(|why| failed(base_ref, why))?;
    let base = Git::new(root).merge_base("HEAD", &tip).map_err(|why| failed(&tip, why))?;
    base.ok_or_else(|| failed(&tip, "HEAD has no commit in common with it".into()))
}

/// Where a remote's URL leads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Leads {
    /// To a folder that this machine opens: a path in any form, or `file://`.
    ToAFolder,
    /// To a server: a scheme that asks one (`https://`, `ssh://`), or an scp-like `user@host:path`.
    ToAServer,
    /// Git asks a helper of another name (`ext::...`), or the URL is no known form.
    NotKnown,
}

/// Where `url` leads, as git reads it: without a scheme it is a path, except for a colon before the first slash, which ends the name of a host.
pub fn leads(url: &str) -> Leads {
    let url = url.trim();
    if let Some((scheme, rest)) = url.split_once("://") {
        return match scheme {
            "file" => Leads::ToAFolder,
            "https" | "http" | "ssh" | "git" | "git+ssh" | "ssh+git" if !rest.is_empty() && !rest.starts_with('/') => Leads::ToAServer,
            _ => Leads::NotKnown,
        };
    }
    // `C:\x` and `C:/x`. Git reads `C:x` as a path on Windows and as the host `C` elsewhere, so nobody relies on it.
    let mut start = url.chars();
    if start.next().is_some_and(|c| c.is_ascii_alphabetic()) && start.next() == Some(':') {
        return match start.next() {
            Some('/' | '\\') => Leads::ToAFolder,
            _ => Leads::NotKnown,
        };
    }
    match url.split_once(':') {
        Some((host, path)) if !host.contains(['/', '\\']) => match host.is_empty() || path.starts_with(':') {
            true => Leads::NotKnown,
            false => Leads::ToAServer,
        },
        _ => Leads::ToAFolder,
    }
}

/// Whether `origin` of the repository at `root` is a server. `Err` says why not, or why that is not known.
///
/// In a clone of a folder, `origin/main` is whatever somebody has in that folder: it says nothing about what has landed.
pub fn origin_is_a_server(root: &Path) -> Result<(), String> {
    let asked = Git::new(root).text(&["remote", "get-url", "origin"]);
    // The address can hold a password, so it is not said.
    match leads(&asked.map_err(|e| format!("where origin/main comes from is not known: {e}"))?) {
        Leads::ToAServer => Ok(()),
        Leads::ToAFolder => Err("origin is a folder on this machine, so origin/main says nothing about what has landed.".into()),
        Leads::NotKnown => Err("whether origin is a server is not known from its address, so neither is what origin/main says.".into()),
    }
}

/// ER-14: a test never asks a real service. When this process is a test run ([`crate::ci_server::under_test`]) and `remote` is not on
/// this machine, the test fails here, loudly: a fixture remote (a local bare repository, `paddock_testkit::git_fixture`) is what a test
/// resolves against. Outside a test run nothing happens.
fn refuse_a_service_under_test(git: &Git<'_>, remote: &str) {
    if !crate::ci_server::under_test(&|k| crate::process_env::var(k).filter(|v| !v.is_empty())) {
        return;
    }
    let (leads_to, url) = match git.text(&["remote", "get-url", remote]) {
        Ok(url) => (leads(&url), url.trim().to_string()),
        Err(why) => (Leads::NotKnown, format!("an address that can't be read ({why})")),
    };
    assert!(
        leads_to == Leads::ToAFolder,
        "a test resolved a base against the remote {remote} at {url}, which is not on this machine: tests never reach a real service (ER-14); \
         resolve against a fixture remote (a local bare repository from paddock_testkit::git_fixture) or pass the base as a commit id"
    );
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
    if remotes.contains(&"origin") && git.object_id(&tracked)?.is_some() {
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

    /// Builds it, once per machine (`paddock_testkit::git_fixture::template`) and copies it per test; the clone's `origin` is the copy's
    /// own local bare repository (ER-14: never a real service). The topic adds `topic.txt`; the tip commit adds `moved-by-main.toml`
    /// (what a stale base would blame the topic for).
    pub fn stale() -> Stale {
        let template = paddock_testkit::git_fixture::template("base-ref-stale", include_str!("base_ref.rs"), |build, _ready| {
            let (origin, clone, other) = (build.join("origin.git"), build.join("clone"), build.join("other"));
            // No line-ending conversion: this tool starts git without the user's configuration, so a CRLF checkout (Windows) would
            // read as edited.
            git(build, &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
            git(
                build,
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
                build,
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
            std::fs::write(build.join("old"), &old).unwrap();
            std::fs::write(build.join("tip"), &tip).unwrap();
        });
        let dir = tempfile::tempdir().unwrap();
        paddock_testkit::git_fixture::copy_tree(&template, dir.path());
        let clone = dir.path().join("clone");
        // The copy's clone asks the copy's own bare repository, never the template's.
        git(
            &clone,
            &["remote", "set-url", "origin", dir.path().join("origin.git").to_str().unwrap()],
        );
        // `other` pushes to the copy's bare repository too, never the template's.
        git(
            &dir.path().join("other"),
            &["remote", "set-url", "origin", dir.path().join("origin.git").to_str().unwrap()],
        );
        let read = |n: &str| std::fs::read_to_string(dir.path().join(n)).unwrap();
        Stale {
            clone,
            old: read("old"),
            tip: read("tip"),
            dir,
        }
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

    /// Only a folder is asked by a test (ER-14), and only a server says what has landed.
    #[test]
    fn a_folder_a_server_and_what_nobody_knows_are_three_answers() {
        for local in [
            "/tmp/x/origin.git",
            "file:///tmp/x",
            "C:\\x\\origin.git",
            "C:/x/origin.git",
            "../origin.git",
            "origin.git",
            "/tmp/a:b/origin.git",
            "./a:b",
            "~/origin.git",
            "\\\\server\\share\\origin.git",
            "/tmp/origin.git\n",
        ] {
            assert_eq!(leads(local), Leads::ToAFolder, "{local}");
        }
        for service in [
            "https://git.example.invalid/owner/repo.git",
            "ssh://git@host/x.git",
            "git@host:x/y.git",
            "http://h/x",
            "host:x/y.git",
            "ssh://host/~/x.git",
        ] {
            assert_eq!(leads(service), Leads::ToAServer, "{service}");
        }
        for odd in [
            "ext::sh -c x",
            "file::/tmp/x",
            "FILE:///tmp/x",
            "https:///tmp/x",
            "https://",
            "C:x",
            ":x",
            "s3://bucket/x",
        ] {
            assert_eq!(leads(odd), Leads::NotKnown, "{odd}");
        }
    }

    /// The guard (user decision, ER-14): a test that resolves a base against a remote that is not a local path fails at once, before
    /// any network. This is the test that fails when any test under tools/paddock-dev resolves against a real service.
    #[test]
    #[should_panic(expected = "tests never reach a real service")]
    fn a_test_that_resolves_against_a_service_fails_before_any_network() {
        let s = stale();
        git(
            &s.clone,
            &["remote", "set-url", "origin", "https://git.example.invalid/owner/repo.git"],
        );
        let _ = resolve(&s.clone, "origin/main");
    }

    /// A remote whose address git does not say is not known to be on this machine, so the test ends as well.
    #[test]
    #[should_panic(expected = "an address that can't be read")]
    fn a_test_whose_remote_has_no_address_fails_too() {
        let s = stale();
        refuse_a_service_under_test(&Git::new(&s.clone), "not-there");
    }
}
