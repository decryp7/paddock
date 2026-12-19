//! `./dev merge reland <branch>`: bring back a branch the train pulled (user decision 407; the charts-attempt-records case of train bl).
//!
//! When a train takes a member out (`git revert -m 1 <merge>`, or a hand-made `revert: pull <branch> from <train>`), merging the target
//! into the branch carries that revert in and the branch loses its own work; the way back was `git reset` to the old tip, a merge of
//! main, a failed merge, a revert of the revert, and a second merge, by hand. This is that, once:
//!
//! 1. it finds the live reverts of merges of this branch on the target with the reader `merge sync-member` uses
//!    ([`super::reverted_base::look`]: `This reverts commit`, `Revert "<subject>"`, `revert: pull <branch> from ...`); a revert that a later
//!    revert undid, or a merge a later merge re-landed, is not live;
//! 2. on the target (a detached HEAD) it reverts each one (`git revert -m 1` for a merge), oldest first;
//! 3. it merges the branch's tip through the one merge entry ([`super::tool_merge`]), with the member's trailers and a `Paddock-Reland`
//!    line per revert, the same lines `merge member --reland` writes ([`crate::trailers`]);
//! 4. it moves the branch to the result, which holds the target, the work and the old tip: a push of the branch is a fast-forward.
//!
//! A conflict (in a revert or in the merge) is undone (`--abort`, the branch checked out again) and named: this resolves nothing.
//! It refuses a tree with uncommitted changes to tracked files (an untracked file that a step would overwrite stops that step in git), a merge in progress and a branch that is not checked out first, and changes nothing when the target holds no
//! live revert of the branch ("nothing to re-land"). It never pushes.

use super::reverted_base::{look, resolve};
use super::sync_member::is_own;
use super::tool_merge::{self, MergeMaker, Merged, MessageArg, Ran, Spec};
use crate::git::{Git, short};
use crate::trailers;
use paddock_cli::{CliError, Exit, Report};
use paddock_proc::{Limits, run_bounded};
use serde_json::json;
use std::path::Path;
use std::time::Duration;

/// The longest one git step may take (hooks included): a hang detector, not a speed limit (ER-12).
const TIMEOUT: Duration = Duration::from_secs(600);

/// `./dev merge reland <branch> [--base <target>] [--root <worktree>]`.
pub fn command(root: Option<&Path>, member: &str, base: &str) -> Result<Report, CliError> {
    let root = crate::repo_root::repo_root(root)?;
    let git = Git::new(&root);
    let step = |why: String, next: &str| CliError::failure(format!("::error::merge reland: {why}. Next step: {next}"));
    let at = |what: &str| -> Result<Option<String>, CliError> {
        resolve(&git, what).map_err(|e| step(e, "run `git status` to see what is wrong with the clone"))
    };
    let who = trailers::named(member);
    let on = git
        .text(&["symbolic-ref", "--quiet", "--short", "HEAD"])
        .map(|b| b.trim().to_string())
        .map_err(|e| {
            step(
                e.explain("HEAD is not on a branch"),
                &format!("check out {} in its worktree", who.branch),
            )
        })?;
    if !is_own(&on, &who.branch) {
        return Err(step(
            format!("HEAD is on {on}, not on {}", who.branch),
            &format!("check out {} in its worktree and run this again", who.branch),
        ));
    }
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
            format!(
                "the working tree has uncommitted changes ({})",
                dirty.lines().take(5).collect::<Vec<_>>().join("; ")
            ),
            "commit them (a re-land moves the branch), then run this again",
        ));
    }
    let tip = at("HEAD")?.ok_or_else(|| step("HEAD has no commit".into(), "run `git status`"))?;
    let target = at(base)?.ok_or_else(|| {
        step(
            format!("no commit named {base}"),
            "run `git fetch origin`, or give the target with --base (default origin/main)",
        )
    })?;
    let (live, unresolved) = look(&git, &target, &tip).map_err(|e| step(e, "run `git log` over the target to see why"))?;
    // Oldest revert first, own branch only: a revert of another branch's merge that the member happens to hold is not this one's.
    let reverts: Vec<String> = live
        .iter()
        .filter(|(_, _, _, branch)| is_own(branch, &who.branch))
        .map(|(_, revert, _, _)| revert.clone())
        .collect();
    let mut notes = unresolved
        .iter()
        .map(|u| format!("::warning::merge reland: not measured: {u}\n"))
        .collect::<String>();
    if reverts.is_empty() {
        let text = format!(
            "{notes}merge reland: nothing to re-land: {base} holds no live revert of a merge of {}.\n",
            who.branch
        );
        return Ok(Report::new(
            json!({"member": who.branch, "base": base, "relands": Vec::<String>::new()}),
            text,
        ));
    }
    let run = |args: &[&str]| -> Result<Ran, String> {
        let mut cmd = crate::git_env::git();
        cmd.arg("-C").arg(&root).args(args);
        run_bounded(cmd, Limits::new(TIMEOUT))
            .map(|o| Ran {
                ok: o.success(),
                out: o.stdout_text().to_string(),
                err: o.stderr_text().to_string(),
            })
            .map_err(|e| format!("git {} could not run: {e}", args.first().unwrap_or(&"")))
    };
    // Back on the branch with nothing half-made: what every refusal below does first.
    let undo = |what: &str| {
        let _ = run(&[what, "--abort"]);
        let _ = run(&["switch", "--quiet", &on]);
    };
    let ran = run(&["switch", "--quiet", "--detach", &target]).map_err(|e| step(e, "run `git status`"))?;
    if !ran.ok {
        return Err(step(
            format!("git switch failed: {}", ran.err.trim()),
            "fix what git names, then run this again; nothing was changed",
        ));
    }
    for revert in &reverts {
        let parents = git
            .text(&["rev-list", "--parents", "-n", "1", revert])
            .map_err(|e| step(e.to_string(), "run `git show` on the revert"))?;
        let mut args = vec!["revert", "--no-edit"];
        if parents.split_whitespace().count() > 2 {
            args.extend(["-m", "1"]);
        }
        args.push(revert);
        let ran = run(&args).map_err(|e| step(e, "run `git status`"))?;
        if !ran.ok {
            undo("revert");
            return Err(CliError::new(
                Exit::Findings,
                format!(
                    "::error::merge reland: reverting {} conflicts on {base}; it was undone and {} is checked out again. Next step: re-land by hand (`git revert {}` on {base}, then merge {}).\n{}",
                    short(revert),
                    who.branch,
                    short(revert),
                    who.branch,
                    ran.out.trim_end()
                ),
            ));
        }
    }
    let spec = Spec {
        what: "merge reland",
        subject: format!("Merge {} ({}) back after the train pulled it", who.branch, short(&tip)),
        member,
        member_sha: &tip,
        relands: &reverts,
        known: Vec::new(),
        extra: Vec::new(),
    };
    let drivers = crate::merge_drivers::merge_prefix(&root, crate::git::driver_exe().as_deref()).map_err(|e| {
        undo("merge");
        step(e, "nothing was merged; add the driver to merge_drivers::DRIVERS")
    })?;
    let mut maker = MergeMaker {
        drivers,
        git: |args: &[&str]| run(args),
        member_sha: tip.clone(),
        how: MessageArg::Inline,
        quiet: true,
    };
    let merged = tool_merge::merge(&mut maker, &root, &spec, &crate::merge_check::answer_lines, &mut |_, _| ()).map_err(|e| {
        undo("merge");
        step(e, "run `git status`; the branch was checked out again")
    })?;
    let head = match merged {
        Merged::Made { head, .. } | Merged::Unchanged(head) => head,
        Merged::Refused(ran) => {
            undo("merge");
            return Err(CliError::new(
                Exit::Findings,
                format!(
                    "::error::merge reland: merging {} onto the reverted {base} conflicts; it was undone and {} is checked out again. Next step: resolve it by hand (revert {}, then merge {}).\n{}",
                    short(&tip),
                    who.branch,
                    reverts.iter().map(|r| short(r)).collect::<Vec<_>>().join(", "),
                    who.branch,
                    ran.out.trim_end()
                ),
            ));
        }
    };
    if !git.is_ancestor(&tip, &head).map_err(|e| step(e, "run `git log`"))? {
        undo("merge");
        return Err(step(
            "the result does not hold the branch's old tip, so a push would not be a fast-forward".into(),
            "nothing was moved; re-land by hand",
        ));
    }
    let ran = run(&["switch", "--quiet", "-C", &on, &head]).map_err(|e| step(e, "run `git status`"))?;
    if !ran.ok {
        return Err(step(
            format!("git switch -C failed: {}", ran.err.trim()),
            &format!("the result is commit {head} (detached); run `git switch -C {on} {head}`"),
        ));
    }
    notes.push_str(&format!(
        "merge reland: {} now holds {base} ({}), the work and its old tip {}: {} revert(s) re-landed ({}); result {}. Push it with a plain `git push` (a fast-forward).\n",
        who.branch,
        short(&target),
        short(&tip),
        reverts.len(),
        reverts.iter().map(|r| short(r)).collect::<Vec<_>>().join(", "),
        short(&head)
    ));
    Ok(Report::new(
        json!({"member": who.branch, "base": base, "old_tip": tip, "head": head, "relands": reverts}),
        notes,
    ))
}
