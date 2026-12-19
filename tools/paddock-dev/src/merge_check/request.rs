// Extracted from mod.rs (user decision 417): one file per concern, so a change edits one place.
use super::{
    CliError, Exit, Finding, Git, Merge, Request, analyze, command, generator_step, json, not_measured, reland, reverted_base, short,
};

/// The `Reverted:` lines the merge commit `commit` of the repository at `root` needs, found as `--write-reverted` finds them
/// ([`reland::lines`], the one generator). Tools that write a synthetic merge (the trial's) put them in its message, so the check
/// judges the merge as a train merge by `merge member` would be judged (rule 114, decision 322).
pub fn answer_lines(root: &std::path::Path, commit: &str) -> Result<Vec<String>, String> {
    let git = Git::new(root);
    let req = Request {
        root: Some(root.to_path_buf()),
        commit: Some(commit.to_string()),
        branch: None,
        target: None,
        generators: false,
        heavy_generators: false,
        gates: false,
        write_reverted: None,
        old_base_anyway: None,
        no_trial: None,
        no_rule54: None,
        gates_base: None,
    };
    let merge = resolve(&git, &req).map_err(|e| e.message)?;
    reland::lines(&git, &merge, &analyze(&git, &merge).found)
}

/// The merge check of a tool's synthetic merge (the trial's), as `./dev merge check <commit>` runs it in the repository at `root`
/// without generators or the member gate (the trial runs no code of the branch); the findings' text is the error.
pub fn check_synthetic(root: &std::path::Path, commit: &str) -> Result<(), String> {
    command(&Request {
        root: Some(root.to_path_buf()),
        commit: Some(commit.to_string()),
        branch: None,
        target: None,
        generators: false,
        heavy_generators: false,
        gates: false,
        write_reverted: None,
        old_base_anyway: None,
        no_trial: None,
        no_rule54: None,
        gates_base: None,
    })
    .map(|_| ())
    .map_err(|e| e.message)
}

/// The step for `--write-reverted`: the lines a re-land explains, written with the message to `file`; says plainly when it tied none.
pub(super) fn write_reverted_step(git: &Git, merge: &Merge, found: &[Finding], file: &std::path::Path) -> generator_step::Step {
    let step = |text: Vec<String>, data: serde_json::Value, exit| generator_step::Step { text, data, exit };
    let lines = match reland::lines(git, merge, found) {
        Ok(l) => l,
        Err(why) => {
            return step(
                vec![format!(
                    "::warning::--write-reverted could not read the history: {why}. Next step: write the `Reverted:` lines by hand."
                )],
                json!({"outcome": "not measured", "why": why}),
                Exit::Ok,
            );
        }
    };
    if lines.is_empty() {
        return step(
            vec![format!(
                "--write-reverted: no finding ties to a re-land of this member (a commit `revert: reapply ...` or `Reapply \"...\"` that undoes a revert of the target and changes the file); nothing written to {}.",
                file.display()
            )],
            json!({"outcome": "none", "lines": []}),
            Exit::Ok,
        );
    }
    let head = if merge.commit.is_some() {
        merge.message.trim_end().to_string()
    } else {
        format!("Merge branch '{}' into {}", merge.member_name, merge.target_name)
    };
    // The lines join the message's trailer block when it has one (a message from `merge member` ends in its `Paddock-*` trailers):
    // a blank line between would end that block, and git would no longer read them as trailers.
    let gap = if merge.trailers.trim().is_empty() { "\n\n" } else { "\n" };
    let text = format!("{head}{gap}{}\n", lines.join("\n"));
    if let Err(e) = std::fs::write(file, &text) {
        return step(
            vec![format!(
                "::error::--write-reverted could not write {}: {e}. Next step: choose a folder you can write to.",
                file.display()
            )],
            json!({"outcome": "not measured", "why": e.to_string()}),
            Exit::NotMeasured,
        );
    }
    let left = found.len() - lines.len().min(found.len());
    let mut out = vec![format!(
        "--write-reverted: {} of {} finding(s) are the re-land's own; message with their `Reverted:` lines written to {} (use it with `git commit --amend -F` or `git merge -F`, then run the check again; the other {left} need a person):",
        lines.len(),
        found.len(),
        file.display()
    )];
    out.extend(lines.iter().map(|l| format!("  {l}")));
    step(
        out,
        json!({"outcome": "written", "file": file.display().to_string(), "lines": lines}),
        Exit::Ok,
    )
}

pub(super) fn resolve(git: &Git, req: &Request) -> Result<Merge, CliError> {
    let gap = |e: String| CliError::new(Exit::NotMeasured, not_measured(&e));
    match (&req.commit, &req.branch, &req.target) {
        (Some(c), None, None) => {
            let line = git.text(&["rev-list", "--parents", "-n", "1", c]).map_err(|e| gap(e.to_string()))?;
            let ids: Vec<String> = line.split_whitespace().skip(1).map(str::to_string).collect();
            if ids.len() < 2 {
                let shallow = git
                    .text(&["rev-parse", "--is-shallow-repository"])
                    .map_err(|e| gap(e.to_string()))?;
                if shallow.trim() == "true" {
                    return Err(gap(format!(
                        "{c} shows no parents because this clone is shallow (run `git fetch --unshallow`)"
                    )));
                }
                return Err(CliError::usage(format!("{c} is not a merge commit."))
                    .with_hint("Give a merge commit, or --branch <b> --target <t> before merging."));
            }
            let tree = git
                .text(&["rev-parse", &format!("{c}^{{tree}}")])
                .map_err(|e| gap(e.to_string()))?
                .trim()
                .to_string();
            // The message and git's reading of its trailers, in one call.
            let shown = git
                .text(&["show", "-s", &format!("--format=%B%x00{}", crate::trailers::TRAILERS_FORMAT), c])
                .map_err(|e| gap(e.to_string()))?;
            let (message, trailer_block) = shown.split_once('\0').unwrap_or((shown.as_str(), ""));
            let (message, trailer_block) = (message.to_string(), trailer_block.to_string());
            let commit = git
                .text(&["rev-parse", &format!("{c}^{{commit}}")])
                .ok()
                .map(|t| t.trim().to_string());
            Ok(Merge::new(ids, tree, format!("merge {}", short(c)))
                .with_message(message)
                .with_trailers(trailer_block)
                .with_commit(commit))
        }
        (None, Some(b), Some(t)) => {
            let first = git
                .text(&["rev-parse", "--verify", &format!("{t}^{{commit}}")])
                .map_err(|e| gap(e.to_string()))?
                .trim()
                .to_string();
            let second = git
                .text(&["rev-parse", "--verify", &format!("{b}^{{commit}}")])
                .map_err(|e| gap(e.to_string()))?
                .trim()
                .to_string();
            let tree = git
                .text(
                    &crate::git::merge_tree_args(
                        crate::git::driver_exe().as_deref(),
                        &first,
                        &second,
                        &["--write-tree", "--no-messages"],
                    )
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>(),
                )
                .map_err(|e| {
                    let mut err = gap(format!("{b} does not merge cleanly into {t}, so there is no result to check: {e}"));
                    // The usual cause is a member built on a merge the target reverted: say so (report-only warnings).
                    let names = reverted_base::Names {
                        target: t,
                        member: b,
                        merged: false,
                    };
                    if let Some(step) = reverted_base::of_refs(git, &format!("{b} into {t}"), &first, &second, &names) {
                        err.message.push('\n');
                        err.message.push_str(&step.text.join("\n"));
                    }
                    err
                })?;
            let tree = tree.lines().next().unwrap_or("").trim().to_string();
            Ok(Merge::new(vec![first, second], tree, format!("{b} into {t}")).with_names(t.clone(), b.clone()))
        }
        _ => Err(CliError::usage("Give one merge commit, or --branch and --target together.")
            .with_hint("`./dev merge check <merge-commit>` or `./dev merge check --branch <b> --target <t>`.")),
    }
}
