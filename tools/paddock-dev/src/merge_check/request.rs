// Extracted from mod.rs (user decision 417): one file per concern, so a change edits one place.
use super::{CliError, Exit, Git, Merge, Request, analyze, command, merged_intake, not_measured, reland, short};

/// The `Reverted:` lines the merge commit `commit` of the repository at `root` needs
/// ([`reland::lines`], the one generator). A tool that writes a synthetic merge (the trial's) puts them in its message (rule 114,
/// decision 322).
pub fn answer_lines(root: &std::path::Path, commit: &str) -> Result<Vec<String>, String> {
    let git = Git::new(root);
    let req = Request::of_commit(root, commit);
    let merge = resolve(&git, &req).map_err(|e| e.message)?;
    reland::lines(&git, &merge, &analyze(&git, &merge).found)
}

/// The merge check of a tool's synthetic merge (the trial's), as `./dev merge check <commit>` runs it in the repository at `root`
/// without generators (the trial runs no code of the branch); the findings' text is the error.
pub fn check_synthetic(root: &std::path::Path, commit: &str) -> Result<(), String> {
    command(&Request::of_commit(root, commit))
        .map_err(|e| e.message)
        .and_then(|report| match report.exit {
            Exit::Ok => Ok(()),
            // A step after the detectors refused or could not look: its text is in the report.
            _ => Err(report.text),
        })
}

pub(super) fn resolve(git: &Git, req: &Request) -> Result<Merge, CliError> {
    let gap = |e: String| CliError::new(Exit::NotMeasured, not_measured(&e));
    match (&req.commit, &req.branch, &req.target) {
        (Some(c), None, None) => {
            let line = git.text(&["rev-list", "--parents", "-n", "1", c]).map_err(|e| gap(e.to_string()))?;
            let ids: Vec<String> = line.split_whitespace().skip(1).map(str::to_string).collect();
            if ids.len() < 2 {
                if git.is_shallow().map_err(gap)? {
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
            let commit = git.commit_id(c).map_err(gap)?;
            Ok(Merge::new(ids, tree, format!("merge {}", short(c)))
                .with_message(message)
                .with_trailers(trailer_block)
                .with_commit(commit))
        }
        (None, Some(b), Some(t)) => {
            let first = git.known_commit(t).map_err(gap)?;
            let second = git.known_commit(b).map_err(gap)?;
            let unclean = format!("{b} does not merge cleanly into {t}, so there is no result to check");
            let tree = match git.merge_probe(&first, &second) {
                Ok(m) if m.clean => Ok(m.tree),
                Ok(m) if m.conflicted.is_empty() => Err(format!("{unclean}: git found a conflict and names no file")),
                Ok(m) => {
                    let mut files: Vec<String> = m.conflicted.into_iter().collect();
                    files.sort();
                    Err(format!("{unclean}: in conflict: {}", files.join(", ")))
                }
                // Nobody knows whether it merges.
                Err(why) => Err(format!("git could not merge {b} into {t}, so there is no result to check: {why}")),
            };
            let tree = tree.map_err(|why| {
                let mut err = gap(why);
                // The usual cause is a branch that holds a merge which the target undid, or a clone without the whole history: say so.
                let merge = Merge::new(vec![first.clone(), second.clone()], "", format!("{b} into {t}"));
                for line in merged_intake::lines(&merged_intake::of_merge(git, &merge.asked(&[]))) {
                    err.message.push('\n');
                    err.message.push_str(&line);
                }
                err
            })?;
            Ok(Merge::new(vec![first, second], tree, format!("{b} into {t}")).with_names(t.clone(), b.clone()))
        }
        _ => Err(CliError::usage("Give one merge commit, or --branch and --target together.")
            .with_hint("`./dev merge check <merge-commit>` or `./dev merge check --branch <b> --target <t>`.")),
    }
}
