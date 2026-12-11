//! `ci dispatch <workflow> --trial <branch>` (ADR 0098 WP-4, D2 (b)): the branch's one CI run on the combined tree. The branch head
//! is merged `--no-ff` onto the open train's head (origin/main when no train is open) with git's own three-way merge, in the
//! tool's own clone with hooks off and no checkout (`merge-tree` and `commit-tree`: the files of the branch are never written,
//! and nothing in them runs). A conflict is reported with its files and nothing is dispatched; the merge check runs in process;
//! the result is pushed to `trial/<branch>` and the caller dispatches that ref with `base` = the target's sha, so the affected
//! plan is the branch's own change. It replaces the branch's one run (rule 50 (a)), so it adds none. The queue's git setup
//! ([`GitTrain`]) is reused; `Train::build` is not (it needs a ledger pull request and writes a marker commit).

use crate::queue::real::{Child, GitTrain};
use std::path::Path;

/// What the trial merge gave.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The merge is pushed to `trial_ref`; dispatch it with `base` = `target_sha`.
    Ready {
        /// The ref the trial merge is pushed to (`trial/<branch>`).
        trial_ref: String,
        /// What the branch was merged onto (`origin/train/x` or `origin/main`).
        target: String,
        /// The commit of the target.
        target_sha: String,
        /// The trial merge commit.
        head: String,
    },
    /// Git's merge conflicts: the files, the target and the branch's head. Nothing was pushed.
    Conflict {
        /// What the branch was to be merged onto.
        target: String,
        /// The conflicting files.
        files: Vec<String>,
    },
    /// The merge check found something in the combined tree: its text. Nothing was pushed.
    Findings(String),
}

/// A branch name the tool will put in a ref and a command line: letters, digits, `.`, `_`, `-` and `/`, no `..`, no leading `-` or `/`.
pub fn valid_branch(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '/'])
        && !name.contains("..")
        && !name.ends_with(['/', '.'])
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "._-/".contains(c))
}

/// The arguments of the trial's `git merge-tree`. The tool's clone has no checkout and no configuration, so git would read no
/// `.gitattributes` and know no merge driver, and a file whose two sides each appended a section (`docs/benchmarks.md`,
/// `docs/lessons.md`; CHANGELOG.md's entries for the append driver) would conflict although a merge in a worktree keeps both. `--attr-source` reads the attributes from the tree the
/// branch is merged onto (the branch cannot choose its own drivers), and `-c merge.lessons.driver` names the tool's own driver
/// (`exe merge lessons-driver`, and `exe merge append-driver` for `merge=append`, the ones `./dev hooks install` sets in a worktree) for
/// the names the attributes use. Without a known
/// `exe` the driver is left out: the file conflicts, loud, never a silent drop.
pub fn merge_tree_args(exe: Option<&str>, target_sha: &str, branch_sha: &str) -> Vec<String> {
    let mut args: Vec<String> = Vec::new();
    if let Some(exe) = exe {
        let quoted = format!("'{}'", exe.replace('\'', "'\\''"));
        args.extend([
            "-c".to_string(),
            format!("{}={quoted} merge lessons-driver %O %A %B", crate::hook::install::LESSONS_DRIVER.0),
            "-c".to_string(),
            format!("{}={quoted} merge append-driver %O %A %B %P", crate::hook::install::APPEND_DRIVER.0),
        ]);
    }
    args.extend(
        [
            "--attr-source",
            target_sha,
            "merge-tree",
            "--write-tree",
            "--name-only",
            "--no-messages",
            target_sha,
            branch_sha,
        ]
        .map(String::from),
    );
    args
}

fn git(g: &GitTrain, kind: Child, args: &[&str]) -> Result<String, String> {
    let (ok, out) = g.run_git(kind, args)?;
    if ok {
        Ok(out)
    } else {
        Err(format!("git {} failed: {}", args.first().unwrap_or(&""), out.trim()))
    }
}

/// The open train: the newest `origin/train/*` whose tip is not on main yet (a landed train is an ancestor of main); `None` when
/// there is none.
pub fn open_train(g: &GitTrain) -> Result<Option<String>, String> {
    let listed = git(
        g,
        Child::Local,
        &[
            "for-each-ref",
            "--sort=-committerdate",
            "--format=%(refname:short)",
            "refs/remotes/origin/train/",
        ],
    )?;
    for name in listed.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (ok, _) = g.run_git(Child::Local, &["merge-base", "--is-ancestor", name, "origin/main"])?;
        if !ok {
            return Ok(Some(name.to_string()));
        }
    }
    Ok(None)
}

/// What reads a merge commit made in the clone (its root and the commit) and returns lines for its message.
pub use crate::merge_check::tool_merge::Answers;

/// The merge check of the trial: the clone is its root; the findings' text is the error.
pub type Check<'a> = dyn Fn(&Path, &str) -> Result<(), String> + 'a;

/// What a trial merges and how ([`prepare_with`]).
pub struct Trial<'a> {
    /// The member branch (on origin).
    pub branch: &'a str,
    /// The target (`origin/train/x`) instead of the open train.
    pub onto: Option<&'a str>,
    /// The target's revert commits whose work the member re-lands (any name git resolves in the clone; each must be an ancestor of the
    /// target).
    pub relands: &'a [String],
    /// Apps the trial's tree switches on in `docs/ci-active-apps.toml`.
    pub activate: &'a [String],
    /// Reads the merge as made for the lines its message needs ([`crate::merge_check::answer_lines`]).
    pub answers: &'a Answers<'a>,
    /// The merge check on the trial commit.
    pub check: &'a Check<'a>,
}

impl<'a> Trial<'a> {
    /// A trial of `branch` onto the open train with no re-lands, no apps switched on and no answers read.
    pub fn new(branch: &'a str, check: &'a Check<'a>) -> Trial<'a> {
        Trial {
            branch,
            onto: None,
            relands: &[],
            activate: &[],
            answers: &no_answers,
            check,
        }
    }
}

fn no_answers(_: &Path, _: &str) -> Result<Vec<String>, String> {
    Ok(Vec::new())
}

/// Fetches, merges and pushes. `check` is the merge check on the trial commit (the clone is its root); it returns the findings'
/// text as an error. `onto` names the target (`origin/train/x`) instead of the open train.
pub fn prepare(g: &GitTrain, branch: &str, onto: Option<&str>, check: &Check) -> Result<Outcome, String> {
    prepare_with(
        g,
        &Trial {
            onto,
            ..Trial::new(branch, check)
        },
    )
}

/// [`prepare`] with every option of [`Trial`]. `relands`: for a member that re-lands work the target reverted, the target's revert
/// commits whose work the member re-applies; the trial's merge message then carries a `Reverted: <path>: ...` line for every file
/// such a revert changed, which is how the merge check accepts the re-add (the integrator's real merge carries the same lines, `merge
/// check --write-reverted`). `activate` are apps the trial's tree has switched on in `docs/ci-active-apps.toml`
/// ([`crate::ci_runs::rule54::active_tree`]; user decision 306): the member reaches them through a shared crate or their own build
/// inputs, and one `ci.yml` trial with their legs on is what lets it join a train. The merge keeps its two parents (so the trial reader
/// finds it as any trial) and names the apps in a `Paddock-Trial-Activate` trailer.
///
/// The message, the answers `answers` reads from the merge as made and the check are the one entry's
/// ([`crate::merge_check::tool_merge::merge`]; decisions 322 and 337), so the check judges the trial's merge as it would judge the
/// train's.
pub fn prepare_with(g: &GitTrain, t: &Trial) -> Result<Outcome, String> {
    let Trial {
        branch,
        onto,
        relands,
        activate,
        answers,
        check,
    } = *t;
    if !valid_branch(branch) {
        return Err(format!(
            "`{branch}` is not a branch name this command accepts (letters, digits, . _ - and /)"
        ));
    }
    let mut fetch: Vec<String> = [
        "fetch",
        "--quiet",
        "--no-tags",
        "origin",
        "+refs/heads/main:refs/remotes/origin/main",
        "+refs/heads/train/*:refs/remotes/origin/train/*",
    ]
    .map(String::from)
    .to_vec();
    fetch.push(format!("+refs/heads/{branch}:refs/remotes/origin/{branch}"));
    // A target that is neither main nor a train (an experiment branch) is fetched too: the kept clone only has the refs named here.
    if let Some(name) = onto.and_then(|t| t.strip_prefix("origin/"))
        && name != branch
        && name != "main"
        && !name.starts_with("train/")
    {
        if !valid_branch(name) {
            return Err(format!(
                "--onto `{}` is not a branch name this command accepts (letters, digits, . _ - and /)",
                onto.unwrap_or("")
            ));
        }
        fetch.push(format!("+refs/heads/{name}:refs/remotes/origin/{name}"));
    }
    git(g, Child::Authed, &fetch.iter().map(String::as_str).collect::<Vec<_>>())?;
    let target = match onto {
        Some(t) => t.to_string(),
        None => open_train(g)?.unwrap_or_else(|| "origin/main".to_string()),
    };
    let target_sha = git(g, Child::Local, &["rev-parse", "--verify", &format!("{target}^{{commit}}")])?
        .trim()
        .to_string();
    let branch_sha = git(
        g,
        Child::Local,
        &["rev-parse", "--verify", &format!("refs/remotes/origin/{branch}^{{commit}}")],
    )?
    .trim()
    .to_string();
    // Git's own merge, in memory: exit 1 is a conflict and lists the files.
    // This program as a child may start it (`tool_cache::self_exe`: its own hold, never a test program); none known: no driver, a loud conflict.
    let exe = crate::tool_cache::self_exe().ok();
    let args = merge_tree_args(exe.as_deref().and_then(Path::to_str), &target_sha, &branch_sha);
    let (clean, out) = g.run_git(Child::Local, &args.iter().map(String::as_str).collect::<Vec<_>>())?;
    if !clean {
        let files: Vec<String> = out
            .lines()
            .skip(1)
            .map(str::trim)
            .take_while(|l| !l.is_empty())
            .map(str::to_string)
            .collect();
        if files.is_empty() {
            return Err(format!("git merge-tree failed: {}", out.trim()));
        }
        // A branch that is sent back keeps no trial ref from an earlier, cleaner trial.
        delete(g, &format!("trial/{branch}"))?;
        return Ok(Outcome::Conflict { target, files });
    }
    let tree = out.lines().next().unwrap_or("").trim().to_string();
    let tree = if activate.is_empty() {
        tree
    } else {
        crate::ci_runs::rule54::active_tree(g, &tree, activate)?
    };
    // The trial's merge carries the same trailers as a real one (`merge member`), written by the one helper: the member, its commit,
    // and for each re-landed revert a `Paddock-Reland` and the `Reverted:` lines that make the merge check accept the re-add.
    let mut relanded = Vec::new();
    let mut reverted = Vec::new();
    for r in relands {
        let revert = git(g, Child::Local, &["rev-parse", "--verify", &format!("{r}^{{commit}}")])
            .map_err(|e| format!("--reland {r} is not a commit of the clone: {e}"))?
            .trim()
            .to_string();
        let (on_target, _) = g.run_git(Child::Local, &["merge-base", "--is-ancestor", &revert, &target_sha])?;
        if !on_target {
            return Err(format!(
                "--reland {r}: that commit is not part of {target}, so it is not a revert the trial's merge re-lands"
            ));
        }
        let files = git(
            g,
            Child::Local,
            &[
                "diff-tree",
                "--no-commit-id",
                "--name-only",
                "-r",
                "--no-renames",
                "--root",
                &revert,
            ],
        )?;
        let files: Vec<String> = files.lines().map(str::trim).filter(|f| !f.is_empty()).map(str::to_string).collect();
        reverted.extend(crate::trailers::reland_lines(&revert, &files));
        relanded.push(revert);
    }
    let mut extra = Vec::new();
    if !activate.is_empty() {
        extra.push(format!("Paddock-Trial-Activate: {}", activate.join(",")));
    }
    let spec = crate::merge_check::tool_merge::Spec {
        what: "trial",
        subject: format!(
            "Merge {branch} ({}) into trial of {target}",
            branch_sha.get(..9).unwrap_or(&branch_sha)
        ),
        member: branch,
        member_sha: &branch_sha,
        relands: &relanded,
        known: reverted,
        extra,
    };
    use crate::merge_check::tool_merge::{Merged, Ran, TreeMaker, merge};
    let mut maker = TreeMaker {
        git: |args: &[&str]| {
            g.run_git(Child::Local, args).map(|(ok, out)| Ran {
                ok,
                out,
                err: String::new(),
            })
        },
        tree,
        first: target_sha.clone(),
        second: branch_sha.clone(),
    };
    let head = match merge(&mut maker, &g.root, &spec, answers, &mut |root, head| check(root, head))? {
        Merged::Made { head, checked: Ok(()), .. } => head,
        Merged::Made {
            checked: Err(findings), ..
        } => {
            delete(g, &format!("trial/{branch}"))?;
            return Ok(Outcome::Findings(findings));
        }
        Merged::Refused(ran) => return Err(format!("git commit-tree failed: {}", ran.out.trim())),
        Merged::Unchanged(head) => return Err(format!("git commit-tree made no new commit ({head})")),
    };
    let trial_ref = format!("trial/{branch}");
    // A scratch ref of this command alone: the next trial of the branch replaces it, so the push is forced.
    git(
        g,
        Child::Authed,
        &["push", "--quiet", "--force", "origin", &format!("{head}:refs/heads/{trial_ref}")],
    )?;
    Ok(Outcome::Ready {
        trial_ref,
        target,
        target_sha,
        head,
    })
}

/// Whether `trial/<branch>` exists on origin.
fn trial_exists(g: &GitTrain, trial_ref: &str) -> Result<bool, String> {
    let out = git(
        g,
        Child::Authed,
        &["ls-remote", "--heads", "origin", &format!("refs/heads/{trial_ref}")],
    )?;
    Ok(!out.trim().is_empty())
}

/// Deletes `trial_ref` on origin when it is there (a trial that was sent back or never dispatched leaves nothing behind).
pub fn delete(g: &GitTrain, trial_ref: &str) -> Result<bool, String> {
    if !trial_ref.starts_with("trial/") || !trial_exists(g, trial_ref)? {
        return Ok(false);
    }
    git(
        g,
        Child::Authed,
        &["push", "--quiet", "origin", "--delete", &format!("refs/heads/{trial_ref}")],
    )?;
    Ok(true)
}

/// A `trial/*` ref that is no longer needed, and why.
#[derive(Debug, PartialEq, Eq)]
pub struct Stale {
    /// The ref on origin (`trial/feat/a`).
    pub trial_ref: String,
    /// Why it can go.
    pub why: String,
}

/// The trial refs of branches that are gone or whose trialed head is on main now (landed), and the `sync/<member>/<short sha>` refs
/// `./dev merge sync-member` pushes (one per synced commit) with the `trial/sync/...` refs made from them: a sync ref goes once its tip is
/// on main or its member branch is gone from origin, and its trial ref goes with it. `dry` lists them without deleting.
pub fn prune(g: &GitTrain, dry: bool) -> Result<Vec<Stale>, String> {
    git(
        g,
        Child::Authed,
        &[
            "fetch",
            "--quiet",
            "--no-tags",
            "origin",
            "+refs/heads/main:refs/remotes/origin/main",
            "+refs/heads/trial/*:refs/remotes/origin/trial/*",
            "+refs/heads/sync/*:refs/remotes/origin/sync/*",
        ],
    )?;
    let heads = git(g, Child::Authed, &["ls-remote", "--heads", "origin"])?;
    let branches: std::collections::BTreeSet<&str> = heads
        .lines()
        .filter_map(|l| l.split_whitespace().nth(1))
        .filter_map(|r| r.strip_prefix("refs/heads/"))
        .collect();
    let listed = git(
        g,
        Child::Local,
        &["for-each-ref", "--format=%(refname:short)", "refs/remotes/origin/trial/"],
    )?;
    let mut stale = Vec::new();
    // The sync refs: one bulk read of those whose tip main contains, and the member branch of each (`sync/<member>/<sha>`).
    let (_, landed_out) = g.run_git(
        Child::Local,
        &[
            "for-each-ref",
            "--merged",
            "origin/main",
            "--format=%(refname:short)",
            "refs/remotes/origin/sync/",
        ],
    )?;
    let landed_sync: std::collections::BTreeSet<&str> = landed_out
        .lines()
        .map(str::trim)
        .filter_map(|l| l.strip_prefix("origin/"))
        .collect();
    let all_sync = git(
        g,
        Child::Local,
        &["for-each-ref", "--format=%(refname:short)", "refs/remotes/origin/sync/"],
    )?;
    let mut stale_sync = std::collections::BTreeSet::new();
    for sync_ref in all_sync.lines().map(str::trim).filter_map(|l| l.strip_prefix("origin/")) {
        // `sync/<member>/<short sha>`, or the old flat `sync/<member>` (git cannot hold it beside the new form, so it must go).
        let member = crate::trailers::split_sync_ref(sync_ref)
            .map(|(m, _)| m)
            .or_else(|| sync_ref.strip_prefix("sync/"));
        let why = if landed_sync.contains(sync_ref) {
            format!("{sync_ref} is on main")
        } else if member.is_some_and(|m| !branches.contains(m)) {
            format!("member branch {} is gone", member.unwrap_or_default())
        } else {
            continue;
        };
        stale_sync.insert(sync_ref.to_string());
        stale.push(Stale {
            trial_ref: sync_ref.to_string(),
            why,
        });
    }
    for short in listed.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Some(trial_ref) = short.strip_prefix("origin/") else { continue };
        let branch = trial_ref.trim_start_matches("trial/");
        if stale_sync.contains(branch) {
            stale.push(Stale {
                trial_ref: trial_ref.to_string(),
                why: format!("its sync ref {branch} can go"),
            });
            continue;
        }
        if !branches.contains(branch) {
            stale.push(Stale {
                trial_ref: trial_ref.to_string(),
                why: format!("branch {branch} is gone"),
            });
            continue;
        }
        // per-item: one `merge-base --is-ancestor` of a trial's second parent, which no bulk form answers (`for-each-ref --merged` tests
        // the ref's own tip); the loop is bounded by the live trial refs, which prune keeps to a handful.
        // The head the trial merged is its second parent: on main, the branch landed.
        let (landed, _) = g.run_git(Child::Local, &["merge-base", "--is-ancestor", &format!("{short}^2"), "origin/main"])?;
        if landed {
            stale.push(Stale {
                trial_ref: trial_ref.to_string(),
                why: format!("branch {branch} landed on main"),
            });
        }
    }
    if !dry && !stale.is_empty() {
        let mut args = vec![
            "push".to_string(),
            "--quiet".to_string(),
            "origin".to_string(),
            "--delete".to_string(),
        ];
        args.extend(stale.iter().map(|s| format!("refs/heads/{}", s.trial_ref)));
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        git(g, Child::Authed, &refs)?;
    }
    Ok(stale)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    thread_local! {
        /// The git starts of this test's thread (each test runs on its own thread), what the budget test reads.
        static GIT_STARTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    #[allow(clippy::disallowed_methods, reason = "a test starts git in its own scratch repositories")]
    fn git_in(dir: &Path, args: &[&str]) -> String {
        GIT_STARTS.with(|c| c.set(c.get() + 1));
        let out = crate::git_env::git()
            .current_dir(dir)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", if cfg!(windows) { "NUL" } else { "/dev/null" })
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "protocol.file.allow=always",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    struct World {
        _dir: tempfile::TempDir,
        origin: PathBuf,
        work: PathBuf,
        clone: PathBuf,
    }

    fn commit(w: &World, branch: &str, file: &str, text: &str, from: &str) {
        git_in(&w.work, &["checkout", "-q", "-B", branch, from]);
        std::fs::write(w.work.join(file), text).unwrap();
        git_in(&w.work, &["add", "-A"]);
        git_in(&w.work, &["commit", "-q", "-m", &format!("feat: {file}")]);
        git_in(&w.work, &["push", "-q", "-f", "origin", branch]);
    }

    /// The world's fixture, built once per machine and recipe (`paddock_testkit::git_fixture::template`): an origin with main (shared.txt), a landed train,
    /// an open train with member `m1`, and a working copy that makes branches. Each test gets a private copy ([`world`]), so no test
    /// shares mutable state and the dozens of git starts of the build are paid once, not by every test.
    fn template() -> PathBuf {
        paddock_testkit::git_fixture::template("trial", include_str!("trial.rs"), |build, ready| {
            let origin = build.join("origin.git");
            let work = build.join("work");
            std::fs::create_dir_all(&work).unwrap();
            git_in(build, &["init", "-q", "--bare", "-b", "main", origin.to_str().unwrap()]);
            git_in(&work, &["init", "-q", "-b", "main"]);
            // LF checkouts on every OS before the first checkout (ER-61).
            paddock_testkit::git_fixture::lf_only(&origin);
            paddock_testkit::git_fixture::lf_only(&work);
            git_in(&work, &["remote", "add", "origin", origin.to_str().unwrap()]);
            std::fs::write(work.join("shared.txt"), "one\n").unwrap();
            git_in(&work, &["add", "-A"]);
            git_in(&work, &["commit", "-q", "-m", "base"]);
            git_in(&work, &["push", "-q", "origin", "main"]);
            let w = World {
                origin,
                clone: build.join("clone"),
                work,
                _dir: tempfile::tempdir().unwrap(),
            };
            commit(&w, "train/old", "old.txt", "old", "main");
            git_in(&w.work, &["checkout", "-q", "main"]);
            git_in(&w.work, &["merge", "-q", "--ff-only", "train/old"]);
            git_in(&w.work, &["push", "-q", "origin", "main"]);
            commit(&w, "train/open", "m1.txt", "m1", "main");
            // The working copy's url names the scratch folder; it must name the template's final place.
            let cfg = w.work.join(".git").join("config");
            let text = std::fs::read_to_string(&cfg).unwrap();
            std::fs::write(&cfg, text.replace(&escaped(&w.origin), &escaped(&ready.join("origin.git")))).unwrap();
        })
    }

    /// A path as git's config file writes it in a value (a backslash, on Windows, is doubled).
    fn escaped(p: &Path) -> String {
        p.to_str().unwrap().replace('\\', "\\\\")
    }

    /// A private copy of the template, made with no git start: both folders are copied and the working copy's `origin` url, the one
    /// absolute path in it, is pointed at the copy of the origin.
    fn world() -> World {
        world_from(&template())
    }

    /// [`world`] of another template with the same layout (`origin.git`, `work`), such as a scenario built on top of the world's.
    fn world_from(t: &Path) -> World {
        let (torigin, twork) = (t.join("origin.git"), t.join("work"));
        let dir = tempfile::tempdir().unwrap();
        let origin = dir.path().join("origin.git");
        let work = dir.path().join("work");
        paddock_testkit::git_fixture::copy_tree(&torigin, &origin);
        paddock_testkit::git_fixture::copy_tree(&twork, &work);
        let cfg = work.join(".git").join("config");
        let text = std::fs::read_to_string(&cfg).unwrap();
        let (old, new) = (escaped(&torigin), escaped(&origin));
        assert!(text.contains(&old), "the template's origin url is in the working copy's config");
        std::fs::write(&cfg, text.replace(&old, &new)).unwrap();
        World {
            origin,
            clone: dir.path().join("clone"),
            work,
            _dir: dir,
        }
    }

    /// Budget (rule 85): a test's world costs no git start once the template exists, and is private: a push in one copy is not in
    /// another or in the template.
    #[test]
    fn a_world_is_a_private_copy_of_the_template_and_costs_no_git_start() {
        let t = template();
        let before = GIT_STARTS.with(|c| c.get());
        let a = world();
        let b = world();
        assert_eq!(GIT_STARTS.with(|c| c.get()), before, "a world is a file copy, not git starts");
        commit(&a, "feat/only-a", "a.txt", "a", "main");
        assert!(git_in(&a.origin, &["branch", "--list", "feat/only-a"]).contains("only-a"));
        assert!(git_in(&b.origin, &["branch", "--list", "feat/only-a"]).is_empty());
        assert!(git_in(&t.join("origin.git"), &["branch", "--list", "feat/only-a"]).is_empty());
        assert!(
            git_in(&b.origin, &["branch", "--list", "train/open"]).contains("train/open"),
            "the template's content is there"
        );
    }

    fn open(w: &World) -> GitTrain {
        let url = w.origin.to_str().unwrap();
        GitTrain::open(url, &w.clone, None, false, true).unwrap()
    }

    fn ok(_: &Path, _: &str) -> Result<(), String> {
        Ok(())
    }

    #[test]
    fn a_clean_branch_is_merged_onto_the_open_train_and_pushed_to_its_trial_ref() {
        let w = world();
        commit(&w, "feat/a", "a.txt", "a", "main");
        let g = open(&w);
        let Outcome::Ready {
            trial_ref,
            target,
            target_sha,
            head,
        } = prepare(&g, "feat/a", None, &ok).unwrap()
        else {
            panic!("expected a ready trial");
        };
        assert_eq!(trial_ref, "trial/feat/a");
        assert_eq!(target, "origin/train/open", "the open train, not the landed one");
        let open_sha = git_in(&w.origin, &["rev-parse", "refs/heads/train/open"]);
        assert_eq!(target_sha, open_sha);
        // The pushed ref is the merge: first parent the train, second the branch, and it holds both members' files.
        assert_eq!(git_in(&w.origin, &["rev-parse", "refs/heads/trial/feat/a"]), head);
        assert_eq!(git_in(&w.origin, &["rev-parse", &format!("{head}^1")]), open_sha);
        assert_eq!(
            git_in(&w.origin, &["rev-parse", &format!("{head}^2")]),
            git_in(&w.origin, &["rev-parse", "refs/heads/feat/a"])
        );
        let files = git_in(&w.origin, &["ls-tree", "-r", "--name-only", &head]);
        assert!(files.contains("a.txt") && files.contains("m1.txt"), "{files}");
    }

    /// `--onto` names any pushed branch (a trial of an experiment on another experiment): it is fetched, not only main and
    /// `train/*` (the trial clone never had it, so the merge target did not resolve).
    /// The trial's merge carries the trailers a real train merge has, so the readers see the member without its subject.
    #[test]
    fn the_trial_merge_carries_the_member_trailers() {
        let w = world();
        commit(&w, "feat/a", "a.txt", "a", "main");
        let g = open(&w);
        let seen = std::cell::RefCell::new(String::new());
        let record = |root: &Path, head: &str| -> Result<(), String> {
            *seen.borrow_mut() = git_in(root, &["show", "-s", "--format=%s%x00%(trailers:only,unfold)", head]);
            Ok(())
        };
        let Outcome::Ready { .. } = prepare(&g, "feat/a", None, &record).unwrap() else {
            panic!()
        };
        let shown = seen.borrow().clone();
        let (subject, block) = shown.split_once('\0').unwrap();
        let read = crate::trailers::merge_member("whatever", block);
        assert!(
            read.from_trailer && read.branch == "feat/a" && read.sync_sha.is_some(),
            "{subject}: {block}"
        );
    }

    #[test]
    fn onto_a_branch_that_is_neither_main_nor_a_train_fetches_it() {
        let w = world();
        // The trial clone is kept between runs: it was made before these branches existed, and only named refs are fetched into it.
        let g = open(&w);
        commit(&w, "exp/base", "base.txt", "base", "main");
        commit(&w, "feat/g", "g.txt", "g", "main");
        let Outcome::Ready { target, head, .. } = prepare(&g, "feat/g", Some("origin/exp/base"), &ok).unwrap() else {
            panic!("expected a ready trial");
        };
        assert_eq!(target, "origin/exp/base");
        let files = git_in(&w.origin, &["ls-tree", "-r", "--name-only", &head]);
        assert!(files.contains("base.txt") && files.contains("g.txt"), "{files}");
    }

    #[test]
    fn with_no_open_train_the_target_is_main() {
        let w = world();
        git_in(&w.work, &["push", "-q", "origin", "--delete", "train/open"]);
        commit(&w, "feat/b", "b.txt", "b", "main");
        let g = open(&w);
        let Outcome::Ready { target, .. } = prepare(&g, "feat/b", None, &ok).unwrap() else {
            panic!()
        };
        assert_eq!(target, "origin/main");
    }

    #[test]
    fn a_conflict_with_the_train_names_its_files_and_pushes_nothing() {
        let w = world();
        commit(&w, "train/open", "shared.txt", "train side\n", "train/open");
        commit(&w, "feat/c", "shared.txt", "branch side\n", "main");
        let g = open(&w);
        let Outcome::Conflict { target, files } = prepare(&g, "feat/c", None, &ok).unwrap() else {
            panic!("expected a conflict")
        };
        assert_eq!(target, "origin/train/open");
        assert_eq!(files, ["shared.txt"]);
        let (listed, _) = (git_in(&w.origin, &["branch", "--list", "trial/*"]), ());
        assert!(listed.is_empty(), "a conflicted trial is not pushed: {listed}");
    }

    #[test]
    fn a_finding_of_the_merge_check_stops_the_trial_before_the_push() {
        let w = world();
        commit(&w, "feat/d", "d.txt", "d", "main");
        let g = open(&w);
        let out = prepare(&g, "feat/d", None, &|_, _| Err("[lost-test] x".into())).unwrap();
        assert_eq!(out, Outcome::Findings("[lost-test] x".into()));
        assert!(git_in(&w.origin, &["branch", "--list", "trial/*"]).is_empty());
    }

    #[test]
    fn a_second_trial_of_the_same_branch_replaces_the_first() {
        let w = world();
        commit(&w, "feat/e", "e.txt", "e", "main");
        let g = open(&w);
        let Outcome::Ready { head: first, .. } = prepare(&g, "feat/e", None, &ok).unwrap() else {
            panic!()
        };
        commit(&w, "feat/e", "e2.txt", "e2", "feat/e");
        let Outcome::Ready { head: second, .. } = prepare(&g, "feat/e", None, &ok).unwrap() else {
            panic!()
        };
        assert_ne!(first, second);
        assert_eq!(git_in(&w.origin, &["rev-parse", "refs/heads/trial/feat/e"]), second);
    }

    #[test]
    fn a_branch_name_that_is_not_a_plain_ref_is_refused() {
        for bad in ["", "-x", "a..b", "a b", "a;b", "/a", "a/", "a:b", "a$(x)"] {
            assert!(!valid_branch(bad), "{bad:?}");
        }
        assert!(valid_branch("feat/adr-0098-member-gates") && valid_branch("fix/x.y_z"));
    }

    #[test]
    fn prune_deletes_the_trial_refs_of_gone_and_landed_branches_and_keeps_live_ones() {
        let w = world();
        for b in ["feat/live", "feat/gone", "feat/landed"] {
            commit(&w, b, &format!("{}.txt", b.replace('/', "_")), b, "main");
        }
        let g = open(&w);
        for b in ["feat/live", "feat/gone", "feat/landed"] {
            assert!(matches!(prepare(&g, b, None, &ok).unwrap(), Outcome::Ready { .. }));
        }
        // landed: the branch head reaches main; gone: the branch is deleted.
        git_in(&w.work, &["checkout", "-q", "main"]);
        git_in(&w.work, &["merge", "-q", "--ff-only", "feat/landed"]);
        git_in(&w.work, &["push", "-q", "origin", "main"]);
        git_in(&w.work, &["push", "-q", "origin", "--delete", "feat/gone"]);
        let dry = prune(&g, true).unwrap();
        assert_eq!(
            dry.iter().map(|s| s.trial_ref.as_str()).collect::<Vec<_>>(),
            ["trial/feat/gone", "trial/feat/landed"]
        );
        assert!(
            git_in(&w.origin, &["branch", "--list", "trial/*"]).contains("trial/feat/gone"),
            "a dry run deletes nothing"
        );
        let done = prune(&g, false).unwrap();
        assert_eq!(done.len(), 2);
        let left = git_in(&w.origin, &["branch", "--list", "trial/*"]);
        assert!(
            left.contains("trial/feat/live") && !left.contains("gone") && !left.contains("landed"),
            "{left}"
        );
    }

    /// The refs `merge sync-member` pushes (`sync/<member>/<short sha>`) and the trials made from them go once their tip is on main or
    /// their member branch is gone; a live member's refs stay.
    #[test]
    fn prune_deletes_the_sync_refs_and_their_trial_refs_of_landed_and_gone_members_and_keeps_live_ones() {
        let w = world();
        for m in ["feat/s", "feat/t", "feat/u"] {
            commit(&w, m, &format!("{}.txt", m.replace('/', "_")), m, "main");
        }
        let syncs = ["sync/feat/s/aaaaaaaaa", "sync/feat/t/bbbbbbbbb", "sync/feat/u/ccccccccc"];
        for (sync, m) in syncs.iter().zip(["feat/s", "feat/t", "feat/u"]) {
            commit(&w, sync, "synced.txt", sync, m);
        }
        let g = open(&w);
        for sync in syncs {
            assert!(matches!(prepare(&g, sync, None, &ok).unwrap(), Outcome::Ready { .. }), "{sync}");
        }
        // feat/s landed (its sync tip is on main); feat/u's branch is deleted; feat/t is live.
        git_in(&w.work, &["checkout", "-q", "main"]);
        git_in(&w.work, &["merge", "-q", "--ff-only", syncs[0]]);
        git_in(&w.work, &["push", "-q", "origin", "main"]);
        git_in(&w.work, &["push", "-q", "origin", "--delete", "feat/u"]);
        let dry = prune(&g, true).unwrap();
        let mut named: Vec<&str> = dry.iter().map(|s| s.trial_ref.as_str()).collect();
        named.sort_unstable();
        assert_eq!(
            named,
            [
                "sync/feat/s/aaaaaaaaa",
                "sync/feat/u/ccccccccc",
                "trial/sync/feat/s/aaaaaaaaa",
                "trial/sync/feat/u/ccccccccc"
            ]
        );
        assert!(
            git_in(&w.origin, &["branch", "--list", "sync/*"]).contains("aaaaaaaaa"),
            "a dry run deletes nothing"
        );
        assert_eq!(prune(&g, false).unwrap().len(), 4);
        let left = git_in(&w.origin, &["branch", "--list", "sync/*", "trial/sync/*"]);
        assert!(
            left.contains("sync/feat/t/bbbbbbbbb")
                && left.contains("trial/sync/feat/t/bbbbbbbbb")
                && !left.contains("aaaa")
                && !left.contains("cccc"),
            "{left}"
        );
    }

    /// The old flat `sync/<member>` (and its `trial/sync/<member>`) blocks the new `sync/<member>/<sha>`: prune deletes them once the
    /// member has landed (their tip is on main) and keeps a live member's.
    #[test]
    fn prune_deletes_the_old_flat_sync_refs_of_landed_members() {
        let w = world();
        for m in ["feat/s", "feat/t"] {
            commit(&w, m, &format!("{}.txt", m.replace('/', "_")), m, "main");
        }
        commit(&w, "sync/feat/s", "synced.txt", "s", "feat/s");
        commit(&w, "sync/feat/t", "synced.txt", "t", "feat/t");
        let g = open(&w);
        for sync in ["sync/feat/s", "sync/feat/t"] {
            assert!(matches!(prepare(&g, sync, None, &ok).unwrap(), Outcome::Ready { .. }), "{sync}");
        }
        git_in(&w.work, &["checkout", "-q", "main"]);
        git_in(&w.work, &["merge", "-q", "--ff-only", "sync/feat/s"]);
        git_in(&w.work, &["push", "-q", "origin", "main"]);
        let mut named: Vec<String> = prune(&g, false).unwrap().into_iter().map(|s| s.trial_ref).collect();
        named.sort_unstable();
        assert_eq!(named, ["sync/feat/s", "trial/sync/feat/s"]);
        let left = git_in(&w.origin, &["branch", "--list", "sync/*", "trial/sync/*"]);
        assert!(
            left.contains("sync/feat/t") && left.contains("trial/sync/feat/t") && !left.contains("feat/s"),
            "{left}"
        );
    }

    /// A re-landing member: the trial's merge carries a `Reverted:` line for each file of the target's revert, and a name that is not
    /// a revert on the target is refused before anything is pushed.
    #[test]
    fn a_trial_of_a_relanding_member_carries_reverted_lines_for_the_revert_it_names() {
        let w = world();
        commit(&w, "feat/r", "r.txt", "r", "main");
        commit(&w, "train/open", "old.txt", "old\n", "train/open");
        git_in(&w.work, &["rm", "-q", "old.txt"]);
        git_in(
            &w.work,
            &["commit", "-q", "-m", "Revert \"feat: old.txt\"\n\nThis reverts commit 1234567."],
        );
        let revert = git_in(&w.work, &["rev-parse", "HEAD"]);
        git_in(&w.work, &["push", "-q", "-f", "origin", "train/open"]);
        let g = open(&w);
        let seen = std::cell::RefCell::new(String::new());
        let record = |root: &Path, head: &str| -> Result<(), String> {
            *seen.borrow_mut() = git_in(root, &["show", "-s", "--format=%B", head]);
            Ok(())
        };
        let Outcome::Ready { .. } = prepare_with(
            &g,
            &Trial {
                relands: std::slice::from_ref(&revert),
                ..Trial::new("feat/r", &record)
            },
        )
        .unwrap() else {
            panic!()
        };
        let message = seen.borrow().clone();
        assert!(
            message.contains("Reverted: old.txt: the member re-lands the work the revert") && message.contains(&revert[..9]),
            "{message}"
        );
        // Not a commit of the target: refused, and no trial ref is left from this call.
        let main_sha = git_in(&w.origin, &["rev-parse", "refs/heads/main"]);
        let loose = git_in(&w.work, &["commit-tree", "-m", "x", &format!("{main_sha}^{{tree}}")]);
        let e = prepare_with(
            &g,
            &Trial {
                relands: std::slice::from_ref(&loose),
                ..Trial::new("feat/r", &ok)
            },
        )
        .err()
        .unwrap_or_default();
        assert!(e.contains("--reland"), "{e}");
    }

    /// A file `f.txt` of main that an earlier commit (`old`) gave four lines, and a member that takes them out again on purpose
    /// (its file is the one before them). Returns the member's branch name.
    const OLD: &str = "alpha\nbeta\ngamma\ndelta\n";
    const ADDED: &str = "one one\ntwo two\nthree three\nfour four\n";

    fn deleting_member(w: &World, message: &str) -> &'static str {
        commit(w, "main", "f.txt", OLD, "main");
        commit(w, "main", "f.txt", &format!("{OLD}{ADDED}"), "main");
        git_in(&w.work, &["checkout", "-q", "-B", "feat/del", "main"]);
        std::fs::write(w.work.join("f.txt"), OLD).unwrap();
        git_in(&w.work, &["add", "-A"]);
        git_in(&w.work, &["commit", "-q", "-m", message]);
        git_in(&w.work, &["push", "-q", "-f", "origin", "feat/del"]);
        "feat/del"
    }

    /// Decision 322: the trial's synthetic merge of a member that deletes lines an earlier commit added carries the answer a train merge
    /// of it carries, so the real merge check accepts it. Without the answers the same merge is refused (the control: the check sees it).
    #[test]
    fn a_trial_of_a_member_that_deletes_what_an_earlier_commit_added_is_judged_with_its_own_answer() {
        let w = world();
        let member = deleting_member(&w, "fix: take the lines out");
        let g = open(&w);
        let none = |_: &Path, _: &str| Ok(Vec::new());
        let refused = prepare_with(
            &g,
            &Trial {
                onto: Some("origin/main"),
                answers: &none,
                ..Trial::new(member, &crate::merge_check::check_synthetic)
            },
        )
        .unwrap();
        let Outcome::Findings(text) = refused else { panic!("{refused:?}") };
        assert!(text.contains("[backwards] f.txt"), "{text}");
        assert!(git_in(&w.origin, &["branch", "--list", "trial/*"]).is_empty());
        let seen = std::cell::RefCell::new(String::new());
        let check = |root: &Path, head: &str| {
            *seen.borrow_mut() = git_in(root, &["show", "-s", "--format=%B", head]);
            crate::merge_check::check_synthetic(root, head)
        };
        let out = prepare_with(
            &g,
            &Trial {
                onto: Some("origin/main"),
                answers: &crate::merge_check::answer_lines,
                ..Trial::new(member, &check)
            },
        )
        .unwrap();
        assert!(matches!(out, Outcome::Ready { .. }), "{out:?}");
        let message = seen.borrow().clone();
        assert!(
            message.contains("Reverted: f.txt: ") && message.contains("(own deletion)"),
            "{message}"
        );
        assert!(git_in(&w.origin, &["branch", "--list", "trial/*"]).contains("trial/feat/del"));
    }

    /// A merge made by hand on a stale tree: the member forked before the target gave `f.txt` its four lines, and the merge result is
    /// the file without them (the target changed the file since the fork, so the member's diff does not explain the loss). The history
    /// is built once per machine and recipe on top of the world's template (rule 102, ER-20), one template per member message; the
    /// merge's id is stored beside it. Returns the test's private copy and the merge.
    fn stale_merge(member_message: &str) -> (World, String) {
        let name = if member_message.contains("Reverted:") {
            "trial-stale-answered"
        } else {
            "trial-stale"
        };
        let t = paddock_testkit::git_fixture::template(name, include_str!("trial.rs"), |build, ready| {
            let base = template();
            let (origin, work) = (build.join("origin.git"), build.join("work"));
            paddock_testkit::git_fixture::copy_tree(&base.join("origin.git"), &origin);
            paddock_testkit::git_fixture::copy_tree(&base.join("work"), &work);
            // While it is built the working copy pushes to the scratch origin; the url names the template's final place afterwards.
            let cfg = work.join(".git").join("config");
            let text = std::fs::read_to_string(&cfg).unwrap();
            std::fs::write(&cfg, text.replace(&escaped(&base.join("origin.git")), &escaped(&origin))).unwrap();
            let w = World {
                _dir: tempfile::tempdir().unwrap(),
                origin: origin.clone(),
                work: work.clone(),
                clone: build.join("clone"),
            };
            commit(&w, "main", "f.txt", OLD, "main");
            git_in(&w.work, &["checkout", "-q", "-B", "feat/stale", "main"]);
            std::fs::write(w.work.join("f.txt"), format!("{OLD}own\n")).unwrap();
            git_in(&w.work, &["add", "-A"]);
            git_in(&w.work, &["commit", "-q", "-m", member_message]);
            commit(&w, "main", "f.txt", &format!("{OLD}{ADDED}"), "main");
            git_in(&w.work, &["checkout", "-q", "-B", "stale-result", "main"]);
            std::fs::write(w.work.join("f.txt"), OLD).unwrap();
            git_in(&w.work, &["add", "-A"]);
            git_in(&w.work, &["commit", "-q", "-m", "tree of the stale merge"]);
            let tree = git_in(&w.work, &["rev-parse", "stale-result^{tree}"]);
            let merge = git_in(
                &w.work,
                &[
                    "commit-tree",
                    &tree,
                    "-p",
                    "main",
                    "-p",
                    "feat/stale",
                    "-m",
                    "Merge feat/stale into main",
                ],
            );
            std::fs::write(build.join("merge"), &merge).unwrap();
            let text = std::fs::read_to_string(&cfg).unwrap();
            std::fs::write(&cfg, text.replace(&escaped(&origin), &escaped(&ready.join("origin.git")))).unwrap();
        });
        let merge = std::fs::read_to_string(t.join("merge")).unwrap();
        (world_from(&t), merge)
    }

    /// The positive control: a stale revert (the target changed the file after the fork, the member did not delete those lines) is not
    /// answered by anything generated, and the real check still refuses it.
    #[test]
    fn a_stale_revert_gets_no_generated_answer_and_stays_refused() {
        let (w, merge) = stale_merge("feat: own line");
        assert_eq!(crate::merge_check::answer_lines(&w.work, &merge).unwrap(), Vec::<String>::new());
        let e = crate::merge_check::check_synthetic(&w.work, &merge).unwrap_err();
        assert!(e.contains("[backwards] f.txt"), "{e}");
    }

    /// An answer the member's own commit message gives (`Reverted: <path>: <reason>`) is carried even where nothing is generated.
    #[test]
    fn an_answer_in_a_member_commit_message_is_carried() {
        let (w, merge) = stale_merge("feat: own line\n\nReverted: f.txt: the member rewrites the file");
        assert_eq!(
            crate::merge_check::answer_lines(&w.work, &merge).unwrap(),
            ["Reverted: f.txt: the member rewrites the file"]
        );
    }

    /// User decision 306: a member that reaches an inactive app runs ONE trial with the app switched on. The trial's tree differs from the
    /// plain merge only in `docs/ci-active-apps.toml`; the merge keeps its two parents, so the trial reader finds it as any trial, and
    /// the apps are named in a trailer. A plain trial of the same head leaves the file as it was.
    #[test]
    fn a_trial_with_apps_activated_changes_only_the_active_file_and_keeps_its_two_parents() {
        let w = world();
        let active = crate::active_apps::TEST_FIXTURE.to_string();
        std::fs::create_dir_all(w.work.join("docs")).unwrap();
        commit(&w, "main", "docs/ci-active-apps.toml", &active, "main");
        commit(&w, "feat/a", "a.txt", "a", "main");
        let g = open(&w);
        let apps = vec!["dyno".to_string(), "pitcrew".to_string()];
        let plain = match prepare_with(
            &g,
            &Trial {
                onto: Some("origin/main"),
                ..Trial::new("feat/a", &ok)
            },
        )
        .unwrap()
        {
            Outcome::Ready { head, .. } => head,
            other => panic!("{other:?}"),
        };
        assert_eq!(
            crate::active_apps::ActiveApps::parse(&git_in(&w.origin, &["show", &format!("{plain}:docs/ci-active-apps.toml")]))
                .unwrap()
                .active,
            Default::default(),
            "a plain trial leaves the set as the tree has it"
        );
        let Outcome::Ready { head, target_sha, .. } = prepare_with(
            &g,
            &Trial {
                onto: Some("origin/main"),
                activate: &apps,
                ..Trial::new("feat/a", &ok)
            },
        )
        .unwrap() else {
            panic!()
        };
        let body = git_in(&w.origin, &["show", &format!("{head}:docs/ci-active-apps.toml")]);
        assert_eq!(
            crate::active_apps::ActiveApps::parse(&body).unwrap().active,
            apps.iter().cloned().collect(),
            "the asked apps are active in the trial's tree"
        );
        assert_eq!(
            git_in(&w.origin, &["diff", "--name-only", &plain, &head]),
            "docs/ci-active-apps.toml",
            "nothing else differs"
        );
        let parents = git_in(&w.origin, &["rev-list", "--parents", "-n", "1", &head]);
        let parents: Vec<&str> = parents.split_whitespace().collect();
        assert_eq!(parents.len(), 3, "a merge: {parents:?}");
        assert_eq!(parents[1], target_sha, "the target is its first parent");
        assert_eq!(
            parents[2],
            git_in(&w.origin, &["rev-parse", "refs/heads/feat/a"]),
            "the member is its second"
        );
        let message = git_in(&w.origin, &["show", "-s", "--format=%B", &head]);
        assert!(message.contains("Paddock-Trial-Activate: dyno,pitcrew"), "{message}");
        // A tree with no such file cannot be activated, and nothing is pushed for it (the error names the file).
        commit(&w, "feat/b", "b.txt", "b", "train/open");
        let e = prepare_with(
            &g,
            &Trial {
                onto: Some("origin/train/open"),
                activate: &apps,
                ..Trial::new("feat/b", &ok)
            },
        )
        .err()
        .unwrap_or_default();
        assert!(e.contains("ci-active-apps") || e.contains("git cat-file"), "{e}");
    }

    /// The real merge check, as `ci dispatch --trial` runs it on the trial commit (rule 114, decision 309).
    fn real_check(root: &Path, head: &str) -> Result<(), String> {
        crate::merge_check::command(&crate::merge_check::Request {
            root: Some(root.to_path_buf()),
            commit: Some(head.to_string()),
            branch: None,
            target: None,
            generators: false,
            gates: false,
            write_reverted: None,
            old_base_anyway: None,
            no_trial: None,
            no_rule54: None,
            heavy_generators: false,
            gates_base: None,
        })
        .map(|_| ())
        .map_err(|e| e.message)
    }

    /// Decision 306, reported by the first real use: the merge check refused the activated trial ("the branch never touched
    /// docs/ci-active-apps.toml, but the merge changed it"). It accepts the change exactly when the commit's `Paddock-Trial-Activate`
    /// trailer names the apps the file newly switches on and nothing else of the file changed.
    #[test]
    fn the_real_merge_check_accepts_exactly_the_activation_the_trailer_names() {
        let w = world();
        let active = crate::active_apps::TEST_FIXTURE.to_string();
        std::fs::create_dir_all(w.work.join("docs")).unwrap();
        commit(&w, "main", "docs/ci-active-apps.toml", &active, "main");
        commit(&w, "feat/a", "a.txt", "a", "main");
        let g = open(&w);
        let apps = vec!["dyno".to_string(), "pitcrew".to_string()];
        let Outcome::Ready { head, .. } = prepare_with(
            &g,
            &Trial {
                onto: Some("origin/main"),
                activate: &apps,
                ..Trial::new("feat/a", &real_check)
            },
        )
        .unwrap() else {
            panic!("the real merge check refused the activated trial")
        };
        // Variants of the same commit: the tree and parents of `head`, another message.
        let variant = |message: &str| {
            let tree = git_in(&g.root, &["rev-parse", &format!("{head}^{{tree}}")]);
            let parents = git_in(&g.root, &["rev-list", "--parents", "-n", "1", &head]);
            let mut args = vec!["commit-tree".to_string(), tree];
            for p in parents.split_whitespace().skip(1) {
                args.extend(["-p".to_string(), p.to_string()]);
            }
            args.extend(["-m".to_string(), message.to_string()]);
            git_in(&g.root, &args.iter().map(String::as_str).collect::<Vec<_>>())
        };
        let msg = git_in(&g.root, &["show", "-s", "--format=%B", &head]);
        assert!(real_check(&g.root, &variant(&msg)).is_ok(), "same message: accepted");
        // Positive controls (ER-33): no trailer, a trailer naming only one of the two, one naming other apps: all refused.
        let without = msg.replace("Paddock-Trial-Activate: dyno,pitcrew", "");
        let e = real_check(&g.root, &variant(&without)).unwrap_err();
        assert!(e.contains("ci-active-apps.toml"), "{e}");
        let partial = msg.replace("Paddock-Trial-Activate: dyno,pitcrew", "Paddock-Trial-Activate: dyno");
        assert!(real_check(&g.root, &variant(&partial)).unwrap_err().contains("ci-active-apps.toml"));
        let other = msg.replace("Paddock-Trial-Activate: dyno,pitcrew", "Paddock-Trial-Activate: spotter");
        assert!(real_check(&g.root, &variant(&other)).unwrap_err().contains("ci-active-apps.toml"));
        // Another change to the file under a valid trailer (an extra `next` entry beside the activation) is refused too.
        let altered = active
            .replace("active = []", "active = [\"dyno\", \"pitcrew\"]")
            .replace("next = [", "next = [\"x\", ");
        git_in(&w.work, &["checkout", "-q", "-B", "alt", "main"]);
        std::fs::write(w.work.join("docs/ci-active-apps.toml"), altered).unwrap();
        git_in(&w.work, &["commit", "-q", "-am", "alt"]);
        let tree = git_in(&w.work, &["rev-parse", "alt^{tree}"]);
        let (first, second) = (git_in(&w.work, &["rev-parse", "main"]), git_in(&w.work, &["rev-parse", "feat/a"]));
        let bad = git_in(&w.work, &["commit-tree", &tree, "-p", &first, "-p", &second, "-m", &msg]);
        assert!(
            real_check(&w.work, &bad).unwrap_err().contains("ci-active-apps.toml"),
            "another change is refused"
        );
    }

    #[test]
    fn a_branch_sent_back_for_a_conflict_loses_its_earlier_trial_ref() {
        let w = world();
        commit(&w, "feat/f", "f.txt", "f", "main");
        let g = open(&w);
        assert!(matches!(prepare(&g, "feat/f", None, &ok).unwrap(), Outcome::Ready { .. }));
        commit(&w, "train/open", "shared.txt", "train\n", "train/open");
        commit(&w, "feat/f", "shared.txt", "branch\n", "feat/f");
        assert!(matches!(prepare(&g, "feat/f", None, &ok).unwrap(), Outcome::Conflict { .. }));
        assert!(git_in(&w.origin, &["branch", "--list", "trial/*"]).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn a_git_command_that_never_answers_ends_at_the_bound_and_says_so() {
        let w = world();
        let mut g = open(&w);
        g.timeout = std::time::Duration::from_secs(1);
        let e = g.run_git(Child::Local, &["-c", "alias.slow=!sleep 30", "slow"]).unwrap_err();
        assert!(e.contains("ended before it answered"), "{e}");
    }
}
