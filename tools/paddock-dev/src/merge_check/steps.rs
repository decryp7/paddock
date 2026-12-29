// Extracted from mod.rs (user decision 417): one file per concern, so a change edits one place.
use super::{Checked, CliError, Exit, Git, Merge, Outcome, Request, Steps, analyze, generator_step, merged_intake, not_measured, resolve};

pub(super) fn check(req: &Request) -> Result<Checked, CliError> {
    let root = crate::repo_root::repo_root(req.root.as_deref())?;
    let git = Git::new(&root);
    let merge = resolve(&git, req)?;
    let analysis = analyze(&git, &merge);
    let result = analysis.outcome.json();
    match analysis.outcome {
        Outcome::NotMeasured(why) => Err(CliError::new(Exit::NotMeasured, not_measured(why.as_str()))),
        Outcome::CheckBroken(why) => Err(CliError::new(Exit::CheckBroken, not_measured(why.as_str()))),
        // Nothing here makes a known commit or a not-applicable result: a merge is always measured by `measure` above.
        Outcome::KnownCommit(_) | Outcome::NotApplicable(_) => Err(CliError::new(
            Exit::NotMeasured,
            not_measured("the merge check returned a result it does not make"),
        )),
        Outcome::Clean(_) | Outcome::Findings(_) => {
            let found = analysis.found;
            // The generated files are checked in the checkout, so only a merge that exists as a commit has one to check.
            let step = if !req.generators {
                Some(generator_step::not_run("--no-generators"))
            } else if req.commit.is_none() {
                Some(generator_step::not_run(
                    "a branch is checked before it is merged, so there is no checkout of the result; run `./dev merge check <merge-commit>` after merging",
                ))
            } else {
                generator_step::run(
                    &root,
                    &git,
                    &merge,
                    req.heavy_generators,
                    &crate::generators::run::Real::new(&root),
                    &|l| crate::log_text::eline(l),
                )
            };
            let mut steps = Steps::default();
            steps.push("generators", step);
            steps.push("merged-revert-intake", merged_intake::step(&git, &merge));
            if let Some(why) = crate::trailers::measurement_refusal(&member_branch(&merge)) {
                return Err(CliError::new(Exit::Findings, format!("::error::merge check: {why}")));
            }
            Ok((merge.label, found, steps, result))
        }
    }
}

/// The branch that comes in: as it was named for the check, or as the merge's own message names it.
fn member_branch(merge: &Merge) -> String {
    match merge.commit {
        None => merge.member_name.clone(),
        Some(_) => crate::trailers::merge_member(merge.message.lines().next().unwrap_or(""), &merge.trailers).branch,
    }
}
