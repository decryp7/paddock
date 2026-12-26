//! `./dev merge member <branch-or-sync-ref>`: the integrator's one way to merge a member into the train (user decision 100,
//! 2026-11-27). Run it in the train's worktree. Integrators had written the train merges by hand, with subjects of every shape
//! (`Merge X (sha, synced as ref) into train`), and the readers (sync-member's `is_own`, the trial reader, stale-base,
//! `--write-reverted`) parsed the member out of those subjects: three fix rounds. Now this makes the merge itself:
//!
//! - `git merge --no-ff` of the member's commit, with the fixed subject `Merge <member> into <train>` and trailers
//!   ([`crate::trailers`]): `Paddock-Member`, `Paddock-Sync-Ref` (a sync ref `sync/<member>/<sha>` was given), `Paddock-Sync-Sha`
//!   (the full sha), the `Reverted:` lines `merge check --write-reverted` ties to a re-land, and for each `--reland <revert>` a
//!   `Paddock-Reland: <revert>` and a `Reverted:` line for each file the revert changed (a re-land of the member's own reverted
//!   merge is found from the history; `--reland` names any other);
//! - a conflict stops it with the merge in progress and the message prepared (git keeps it in `MERGE_MSG`); it prints the next step and
//!   never resolves anything;
//! - after the merge it runs `merge check` on the new commit, and when that passes the join rows ([`super::join_rows`], decision 333:
//!   conformance on the combined train), and returns their answer; a finding there stops with the merge in place.
//!
//! It refuses a dirty tree, a merge already in progress and a detached HEAD before it changes anything.

use super::Request;
use super::reverted_base::resolve;
use super::tool_merge::{self, MergeMaker, Merged, MessageArg, Ran, Spec};
use crate::git::{Git, short};
use crate::trailers;
use paddock_cli::{CliError, Report};
use paddock_proc::{Limits, run_bounded};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The longest the merge may take (hooks included): a hang detector, not a speed limit (ER-12).
const TIMEOUT: Duration = Duration::from_secs(600);

/// The command line's options.
pub struct Options<'a> {
    /// `--reland <revert>` (repeatable): a revert of the train's merge of this member that the member re-applies, besides the ones
    /// found in its history ([`super::reland::own_relands`]).
    pub relands: &'a [String],
    /// `--old-base-anyway <reason>`: handed to the merge check.
    pub old_base_anyway: Option<&'a str>,
}

/// Merges the member into the train in HEAD, then checks the merge.
pub fn command(root: Option<&Path>, member: &str, opts: &Options) -> Result<Report, CliError> {
    command_with(root, member, opts, &super::join_rows::Real)
}

/// [`command`] with the runner of the join rows ([`super::join_rows`], decision 333): after a merge check that passes, the rows the row
/// table marks `join` run on the new train commit, and a finding there stops with the merge in place.
pub fn command_with(root: Option<&Path>, member: &str, opts: &Options, rows: &dyn super::join_rows::JoinRows) -> Result<Report, CliError> {
    if opts.old_base_anyway.is_some_and(|r| r.trim().is_empty()) {
        return Err(CliError::usage("--old-base-anyway needs a reason.")
            .with_hint("Say why, for example --old-base-anyway \"hotfix, the newer main work is unrelated\"."));
    }
    refuse_flat_sync_ref(member)?;
    if let Some(why) = crate::trailers::measurement_refusal(member) {
        return Err(CliError::usage(why));
    }
    let root = crate::repo_root::repo_root(root)?;
    let git = Git::new(&root);
    let step = |why: String, next: &str| CliError::failure(format!("::error::merge member: {why}. Next step: {next}"));
    let train = git
        .text(&["symbolic-ref", "--quiet", "--short", "HEAD"])
        .map(|b| b.trim().to_string())
        .map_err(|e| {
            step(
                e.explain("HEAD is not on a branch, so the train is unknown"),
                "check out the train's branch in its worktree",
            )
        })?;
    let at = |what: &str| -> Result<Option<String>, CliError> {
        resolve(&git, what).map_err(|e| step(e, "run `git status` to see what is wrong with the clone"))
    };
    if at("MERGE_HEAD")?.is_some() {
        return Err(step(
            "a merge is already in progress".into(),
            "finish it (`git commit`) or undo it (`git merge --abort`), then run this again",
        ));
    }
    let dirty = git
        .text(&["status", "--porcelain", "--untracked-files=no"])
        .map_err(|e| step(e.to_string(), "run `git status`"))?;
    if !dirty.trim().is_empty() {
        return Err(step(
            format!("the worktree has uncommitted changes ({} path(s))", dirty.lines().count()),
            "commit them in a branch of their own, then run this again; a train merge starts from a clean tree",
        ));
    }
    // The member: origin's pushed head, through the one resolver (decision 364); a `sync/<member>/<sha>` ref stays as given.
    let resolved = super::member_commit::resolve(&git, member).map_err(|e| CliError::failure(format!("::error::merge member: {e}")))?;
    if let Some(line) = &resolved.stale_local {
        eprintln!("::warning::merge member: {line}");
    }
    let sha = resolved.sha;
    let who = trailers::named(member);
    let mut relands = Vec::new();
    let mut reland_lines = Vec::new();
    // A revert of the member's own earlier merge that the member re-adds is found from the history; `--reland` names any other.
    let found = super::reland::own_relands(&git, "HEAD", &sha, &who.branch)
        .map_err(|e| step(e, "run `git log HEAD..<member>` to see why, or name the revert with --reland"))?;
    let given = opts
        .relands
        .iter()
        .map(|given| {
            let full = at(given)?.ok_or_else(|| {
                CliError::usage(format!("--reland {given} is not a commit."))
                    .with_hint("Give the revert commit the train made of the member's merge (`./dev merge sync-member <train>` names it).")
            })?;
            if !git.is_ancestor(&full, "HEAD").map_err(|e| step(e, "run `git status`"))? {
                return Err(CliError::usage(format!("--reland {given} is not part of {train}."))
                    .with_hint("Give a revert commit that is on the train in HEAD."));
            }
            Ok(full)
        })
        .collect::<Result<Vec<_>, CliError>>()?;
    for full in found.into_iter().chain(given) {
        if relands.contains(&full) {
            continue;
        }
        let files = git
            .paths(&[
                "diff-tree",
                "--no-commit-id",
                "--name-only",
                "-r",
                "--no-renames",
                "-z",
                "--root",
                &full,
            ])
            .map_err(|e| step(e.to_string(), "run `git show` on the revert"))?;
        reland_lines.extend(trailers::reland_lines(&full, &files));
        relands.push(full);
    }
    // A member whose own merge the train reverted must re-apply the revert (found above or named): a plain merge would bring back
    // nothing and the work would stay out (train bq, decision 407).
    let named: Vec<String> = relands.clone();
    let open = super::reverted_base::own_open(&git, "HEAD", &sha, &who.branch, &named)
        .map_err(|e| step(e, "run `git log HEAD..<member>` to see why, or name the revert with --reland"))?;
    if !open.is_empty() {
        return Err(CliError::new(
            paddock_cli::Exit::Findings,
            super::reverted_base::own_open_line("merge member", &who.branch, &open),
        ));
    }
    // The `Reverted:` lines the check would ask for, found the way `--write-reverted` finds them, on the merge as it would be made.
    // A merge that conflicts has no result to read: the lines are then left to the check after the person's commit.
    let mut reverted = Vec::new();
    let preview = Request {
        root: Some(root.clone()),
        commit: None,
        branch: Some(sha.clone()),
        target: Some("HEAD".into()),
        generators: false,
        heavy_generators: false,
        gates: false,
        write_reverted: None,
        old_base_anyway: None,
        no_trial: None,
        no_rule54: None,
        gates_base: None,
    };
    if let Ok(merge) = super::resolve(&git, &preview) {
        let analysis = super::analyze(&git, &merge);
        if let Ok(lines) = super::reland::lines(&git, &merge, &analysis.found) {
            reverted = lines;
        }
    }
    for l in reland_lines {
        if !reverted.contains(&l) {
            reverted.push(l);
        }
    }
    let before = at("HEAD")?.unwrap_or_default();
    let file = message_file(&git, &root).map_err(|e| step(e, "check that the repository's git folder is writable"))?;
    let spec = Spec {
        what: "merge member",
        subject: format!("Merge {} into {train}", who.branch),
        member,
        member_sha: &sha,
        relands: &relands,
        known: reverted.clone(),
        extra: Vec::new(),
    };
    let drivers = crate::merge_drivers::merge_prefix(&root, crate::git::driver_exe().as_deref())
        .map_err(|e| step(e, "nothing was merged; add the driver to merge_drivers::DRIVERS"))?;
    let mut maker = MergeMaker {
        drivers,
        git: |args: &[&str]| {
            let mut cmd = crate::git_env::git();
            cmd.arg("-C").arg(&root).args(args);
            run_bounded(cmd, Limits::new(TIMEOUT))
                .map(|o| Ran {
                    ok: o.success(),
                    out: o.stdout_text().to_string(),
                    err: o.stderr_text().to_string(),
                })
                .map_err(|e| format!("git {} could not run: {e}", args.first().unwrap_or(&"")))
        },
        member_sha: sha.clone(),
        how: MessageArg::File(file),
        quiet: false,
    };
    let check = |head: &str| {
        super::command(&Request {
            root: Some(root.clone()),
            commit: Some(head.to_string()),
            branch: None,
            target: None,
            generators: true,
            heavy_generators: false,
            gates: false,
            write_reverted: None,
            old_base_anyway: opts.old_base_anyway.map(str::to_string),
            no_trial: None,
            no_rule54: None,
            gates_base: None,
        })
    };
    let merged = tool_merge::merge(&mut maker, &root, &spec, &crate::merge_check::answer_lines, &mut |_, head| {
        check(head)
    })
    .map_err(|e| step(e, "run `git status`; nothing was checked"))?;
    let (head, answered, checked) = match merged {
        Merged::Made {
            head, answered, checked, ..
        } => (head, answered.len(), checked),
        // An already contained member: git made no commit; the check says so of HEAD, as before the entry.
        Merged::Unchanged(head) => {
            let checked = check(&head);
            (head, 0, checked)
        }
        Merged::Refused(ran) => {
            if at("MERGE_HEAD")?.is_some() {
                return Err(CliError::new(
                    paddock_cli::Exit::Findings,
                    format!(
                        "::error::merge member: {} conflicts with {train}; the merge is in progress and its message is prepared (subject and trailers, in .git/MERGE_MSG). \
Next step: resolve the conflicts yourself, `git add` the files, `git commit` (the prepared message is used; add `Reverted:` lines to the trailer block if the check asks for them), \
then run `./dev merge check HEAD`; or `git merge --abort`.{}\n{}",
                        who.branch,
                        crate::merge_drivers::replayed_note(&format!("{}\n{}", ran.out, ran.err)),
                        ran.out.trim_end()
                    ),
                ));
            }
            return Err(step(
                format!("git merge failed: {}", ran.err.trim()),
                "fix what git names (a hook's message is above), then run this again; nothing was merged",
            ));
        }
    };
    let said = format!(
        "merge member: merged {} ({}) into {train} as {} ({} Reverted line(s), {} Paddock-Reland); undo with `git reset --hard {}` if the check refuses it.",
        who.branch,
        short(&sha),
        short(&head),
        reverted.len() + answered,
        relands.len(),
        short(&before)
    );
    let data =
        json!({"member": who.branch, "sync_ref": who.sync_ref, "sync_sha": sha, "merge": head, "before": before, "relands": relands});
    match checked {
        Ok(mut report) => {
            // Decision 333: the combined train is the first tree that holds this member and every member synced against the same tip.
            let join = super::join_rows::interpret(rows.run(&root, &before), &who.branch, &head, &before);
            let text = format!("{said}\n{}\n{}", report.text, join.text.join("\n"));
            if join.exit != paddock_cli::Exit::Ok {
                return Err(CliError::new(join.exit, text));
            }
            report.text = text;
            report.data["member"] = data;
            Ok(report)
        }
        Err(mut e) => {
            e.message = format!("{said}\n{}", e.message);
            Err(e)
        }
    }
}

/// A flat `sync/<member>` clashes with the nested `sync/<member>/<sha>` and would be written as the member's name (train ak): refused
/// before anything is read or merged.
pub fn refuse_flat_sync_ref(member: &str) -> Result<(), CliError> {
    if trailers::is_flat_sync_ref(member) {
        return Err(CliError::usage(format!(
            "{member} is a flat sync ref; give the member branch or sync/<member>/<sha>"
        ))
        .with_hint("Give the member's own branch, or the nested ref `sync/<member>/<sha>` that `./dev merge sync-member` pushed."));
    }
    Ok(())
}

/// The file the message is written to for `git merge -F`: under the checkout's own git folder, which this command owns while it runs.
fn message_file(git: &Git, root: &Path) -> Result<PathBuf, String> {
    let p = git.text(&["rev-parse", "--git-path", "paddock-merge-member-msg"])?;
    let p = PathBuf::from(p.trim());
    Ok(if p.is_absolute() { p } else { root.join(p) })
}

#[cfg(test)]
mod tests {
    use super::super::gates::GateRun;
    use super::super::join_rows::JoinRows;
    use super::*;
    use std::cell::RefCell;

    fn git_in(dir: &Path, args: &[&str]) -> String {
        let out = crate::git_env::git().args(args).current_dir(dir).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    /// A train `main` at tip T and two members synced against T: `feat/flagged` adds code (`flagged.rs`) and `feat/flip` makes a check
    /// blocking (`blocking.toml`); neither holds the other. Built once per machine; each test copies it.
    fn two_members() -> tempfile::TempDir {
        let t = paddock_testkit::git_fixture::template("merge-member-join", include_str!("member.rs"), |build, _ready| {
            git_in(build, &["init", "-q", "-b", "main"]);
            paddock_testkit::git_fixture::lf_only(build);
            let cfg = build.join(".git").join("config");
            let text = std::fs::read_to_string(&cfg).unwrap();
            std::fs::write(
                &cfg,
                format!("{text}[user]\n\tname = t\n\temail = t@example.invalid\n[commit]\n\tgpgsign = false\n"),
            )
            .unwrap();
            std::fs::write(build.join("base.txt"), "base\n").unwrap();
            git_in(build, &["add", "-A"]);
            git_in(build, &["commit", "-q", "-m", "chore: base"]);
            for (branch, file, body) in [
                ("feat/flagged", "flagged.rs", "rename(tmp, path)\n"),
                ("feat/flip", "blocking.toml", "C999 = \"gate\"\n"),
            ] {
                git_in(build, &["checkout", "-q", "-b", branch, "main"]);
                std::fs::write(build.join(file), body).unwrap();
                git_in(build, &["add", "-A"]);
                git_in(build, &["commit", "-q", "-m", &format!("feat: {file}")]);
            }
            git_in(build, &["checkout", "-q", "main"]);
            // Every member is pushed: its commit is origin's head (decision 364); the fixture's branches stand for pushed ones.
            for branch in ["feat/flagged", "feat/flip"] {
                git_in(
                    build,
                    &[
                        "update-ref",
                        &format!("refs/remotes/origin/{branch}"),
                        &format!("refs/heads/{branch}"),
                    ],
                );
            }
        });
        let d = tempfile::tempdir().unwrap();
        paddock_testkit::git_fixture::copy_tree(&t, d.path());
        d
    }

    /// The join row as conformance would answer it: the newly blocking C999 flags `flagged.rs` once both are in the tree.
    #[derive(Default)]
    struct Conformance {
        bases: RefCell<Vec<String>>,
    }

    impl JoinRows for Conformance {
        fn run(&self, root: &Path, base: &str) -> Result<GateRun, String> {
            self.bases.borrow_mut().push(base.to_string());
            let both = root.join("flagged.rs").try_exists().unwrap() && root.join("blocking.toml").try_exists().unwrap();
            let (code, row) = if both {
                (
                    1,
                    serde_json::json!({"id": "conformance", "verdict": "failed", "reason": "C999 flags flagged.rs:1", "log": "/l/conformance.log"}),
                )
            } else {
                (0, serde_json::json!({"id": "conformance", "verdict": "passed"}))
            };
            Ok(GateRun {
                code: Some(code),
                text: String::new(),
                wire: Some(serde_json::json!({ "gates": [row] })),
            })
        }
    }

    const OPTS: Options = Options {
        relands: &[],
        old_base_anyway: None,
    };

    /// Decision 333: two members synced against the same train tip each pass alone; the second to join brings the finding of the
    /// combined tree, and `merge member` stops on it with the merge in place, naming the member and the check.
    #[test]
    fn the_second_member_synced_against_the_same_tip_stops_at_the_join_on_the_combined_trees_finding() {
        let d = two_members();
        let r = d.path();
        let rows = Conformance::default();
        let first = command_with(Some(r), "feat/flagged", &OPTS, &rows).unwrap();
        assert!(first.text.contains("join rows: passed"), "{}", first.text);
        let before = git_in(r, &["rev-parse", "HEAD"]);
        let e = command_with(Some(r), "feat/flip", &OPTS, &rows).unwrap_err();
        assert_eq!(e.exit, paddock_cli::Exit::Findings, "{}", e.message);
        assert!(
            e.message
                .contains("::error::merge member: feat/flip joined the train with a finding")
                && e.message.contains("conformance: C999 flags flagged.rs:1")
                && e.message.contains(&format!("git reset --hard {}", &before[..9])),
            "{}",
            e.message
        );
        // The merge is in place, and the row ran on it against the train before it.
        assert_eq!(git_in(r, &["rev-parse", "HEAD^1"]), before);
        assert_eq!(git_in(r, &["rev-parse", "HEAD^2"]), git_in(r, &["rev-parse", "feat/flip"]));
        assert_eq!(rows.bases.borrow().last().unwrap(), &before);
    }

    /// The control: each member alone joins the train tip it was synced against.
    #[test]
    fn either_member_alone_joins() {
        for m in ["feat/flagged", "feat/flip"] {
            let d = two_members();
            let rows = Conformance::default();
            let ok = command_with(Some(d.path()), m, &OPTS, &rows).unwrap();
            assert!(ok.text.contains("join rows: passed"), "{m}: {}", ok.text);
            assert_eq!(rows.bases.borrow().len(), 1, "{m}: the join rows ran once");
        }
    }

    /// The train `main` merged `feat/x` (M) and reverted it (R); `feat/x` then got a commit (train bq: `feat/e2e-prod-build-all` after
    /// revert 808b0186e). Built once per machine; each test copies it. Returns the copy and R.
    fn own_merge_reverted() -> (tempfile::TempDir, String) {
        let t = paddock_testkit::git_fixture::template("merge-member-own-reverted", include_str!("member.rs"), |build, _ready| {
            git_in(build, &["init", "-q", "-b", "main"]);
            paddock_testkit::git_fixture::lf_only(build);
            let cfg = build.join(".git").join("config");
            let text = std::fs::read_to_string(&cfg).unwrap();
            std::fs::write(
                &cfg,
                format!("{text}[user]\n\tname = t\n\temail = t@example.invalid\n[commit]\n\tgpgsign = false\n"),
            )
            .unwrap();
            let step = |file: &str, subject: &str| {
                std::fs::write(build.join(file), format!("{file}\n")).unwrap();
                git_in(build, &["add", "-A"]);
                git_in(build, &["commit", "-q", "-m", subject]);
            };
            step("base.txt", "chore: base");
            git_in(build, &["checkout", "-q", "-b", "feat/x"]);
            step("x.txt", "feat: x");
            git_in(build, &["checkout", "-q", "main"]);
            git_in(build, &["merge", "-q", "--no-ff", "-m", "Merge feat/x into main", "feat/x"]);
            let merge = git_in(build, &["rev-parse", "HEAD"]);
            git_in(build, &["revert", "-m", "1", "--no-edit", &merge]);
            git_in(build, &["checkout", "-q", "feat/x"]);
            step("x2.txt", "feat: x again");
            git_in(build, &["update-ref", "refs/remotes/origin/feat/x", "refs/heads/feat/x"]);
            git_in(build, &["checkout", "-q", "main"]);
        });
        let d = tempfile::tempdir().unwrap();
        paddock_testkit::git_fixture::copy_tree(&t, d.path());
        let revert = git_in(d.path(), &["rev-parse", "HEAD"]);
        (d, revert)
    }

    /// Train bq: `merge member` made a plain merge of a member whose own merge the train had reverted, and the revert stayed in force
    /// (684 lines lost, the check passed). It now refuses, naming the revert and the way out; nothing is merged.
    #[test]
    fn a_member_whose_own_merge_the_train_reverted_is_refused_and_nothing_is_merged() {
        let (d, revert) = own_merge_reverted();
        let r = d.path();
        let before = git_in(r, &["rev-parse", "HEAD"]);
        let e = command_with(Some(r), "feat/x", &OPTS, &Conformance::default()).unwrap_err();
        assert_eq!(e.exit, paddock_cli::Exit::Findings, "{}", e.message);
        assert!(
            e.message.contains("::error::merge member: feat/x") && e.message.contains(&revert[..9]) && e.message.contains("--reland"),
            "{}",
            e.message
        );
        assert_eq!(git_in(r, &["rev-parse", "HEAD"]), before, "nothing was merged");
    }

    /// Decision 939: a measurement branch never joins a train; refused before anything is read or merged.
    #[test]
    fn a_measurement_branch_is_refused_as_a_member() {
        let e = command_with(None, "measure/x", &OPTS, &Conformance::default()).unwrap_err();
        assert!(e.message.contains("measure/x is a measurement branch"), "{}", e.message);
    }

    /// The control: the member re-applied the revert (`git revert` of it, which writes git's own line), so it joins.
    #[test]
    fn a_member_that_re_applied_the_revert_joins() {
        let (d, revert) = own_merge_reverted();
        let r = d.path();
        git_in(r, &["checkout", "-q", "feat/x"]);
        std::fs::write(r.join("reapply.txt"), "x is back\n").unwrap();
        git_in(r, &["add", "-A"]);
        git_in(
            r,
            &[
                "commit",
                "-q",
                "-m",
                &format!("revert: reapply x\n\nThis reverts commit {revert}.\n"),
            ],
        );
        git_in(r, &["update-ref", "refs/remotes/origin/feat/x", "refs/heads/feat/x"]);
        git_in(r, &["checkout", "-q", "main"]);
        let ok = command_with(Some(r), "feat/x", &OPTS, &Conformance::default());
        assert!(ok.is_ok(), "{:?}", ok.err().map(|e| e.message));
    }
}
