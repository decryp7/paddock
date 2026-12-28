// Extracted from mod.rs (user decision 417): one file per concern, so a change edits one place.
use super::{
    Checked, CliError, Exit, Git, Merge, Outcome, Request, Steps, analyze, both, gates, generator_step, json, member_rule54, member_slow,
    member_trial, not_measured, resolve, reverted_base, short, stale_base, write_reverted_step,
};

pub(super) fn check(req: &Request) -> Result<Checked, CliError> {
    if req.old_base_anyway.as_deref().is_some_and(|r| r.trim().is_empty()) {
        return Err(CliError::usage("--old-base-anyway needs a reason.")
            .with_hint("Say why, for example --old-base-anyway \"hotfix, the newer main work is unrelated\"."));
    }
    if req.no_trial.as_deref().is_some_and(|r| r.trim().is_empty()) {
        return Err(CliError::usage("--no-trial needs a reason.")
            .with_hint("Say why, for example --no-trial \"docs-only member, no job of its own to run\"."));
    }
    if req.no_rule54.as_deref().is_some_and(|r| r.trim().is_empty()) {
        return Err(CliError::usage("--no-rule54 needs a reason.")
            .with_hint("Say why, for example --no-rule54 \"docs-only member, it reaches no release app\"."));
    }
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
            // The generated-file check (`./dev gen check`) and the member gate read the merge's checkout and neither writes it, so with
            // `--gates` on a merge commit they run at the same time, not one after the other (user, 2026-11-26): the integrator waits
            // for the longer of the two instead of their sum ([`both`]).
            // (Each closure has its own `Git`: its answer caches are not shared between threads.)
            let gen_step = || {
                let git = Git::new(&root);
                generator_step::run(
                    &root,
                    &git,
                    &merge,
                    req.heavy_generators,
                    &crate::generators::run::Real::new(&root),
                    &|l| crate::log_text::eline(l),
                )
            };
            let gates_step = || {
                let git = Git::new(&root);
                let slow = member_slow::for_merge(&root, &merge.parents, &member_slow::Real);
                gates::run(&root, &git, &merge, &gates::Real, gates::ENFORCED, req.gates_base.as_deref(), &slow)
            };
            let (mut pre_gen, mut pre_gates) = (None, None);
            if req.generators && req.gates && req.commit.is_some() {
                let (g, ga) = both(gen_step, gates_step);
                (pre_gen, pre_gates) = (Some(g), Some(ga));
            }
            let step = if let Some(s) = pre_gen.take() {
                s
            } else if !req.generators {
                Some(generator_step::not_run("--no-generators"))
            } else if req.commit.is_none() {
                Some(generator_step::not_run(
                    "a branch is checked before it is merged, so there is no checkout of the result; run `./dev merge check <merge-commit>` after merging",
                ))
            } else {
                gen_step()
            };
            let mut steps = Steps::default();
            steps.push("generators", step);
            // Report-only (ER-41): a member built on a merge the target reverted; never a finding, never an exit code.
            steps.push("reverted-base", reverted_base::run(&git, &merge));
            // A member that lacks the train's base is refused (stale_base::ENFORCED, user 2026-11-25) unless --old-base-anyway names a
            // reason; a train with no declared base is only noticed.
            if let [train, member] = merge.parents.as_slice() {
                match stale_base::problem(&git, train, member, &merge.target_name, &merge.member_name) {
                    Ok(Some(text)) => match (&req.old_base_anyway, stale_base::ENFORCED) {
                        (Some(reason), true) => steps.push(
                            "stale-base",
                            Some(generator_step::Step {
                                text: vec![stale_base::overridden(&text, reason)],
                                data: json!({"outcome": "overridden", "reason": reason}),
                                exit: Exit::Ok,
                            }),
                        ),
                        (None, true) => return Err(CliError::new(Exit::Findings, text)),
                        (_, false) => steps.push(
                            "stale-base",
                            Some(generator_step::Step {
                                text: vec![text],
                                data: json!({"outcome": "warning"}),
                                exit: Exit::Ok,
                            }),
                        ),
                    },
                    Ok(None) => {}
                    Err(why) => steps.push(
                        "stale-base",
                        Some(generator_step::Step {
                            text: vec![format!(
                                "::warning::stale-base check NOT MEASURED: {why}. Next step: run it again; this check is report-only."
                            )],
                            data: json!({"outcome": "not measured", "why": why}),
                            exit: Exit::Ok,
                        }),
                    ),
                }
            }
            let base_known = merge
                .parents
                .first()
                .map_or(Ok(None), |t| stale_base::unknown(&git, t, &merge.target_name));
            let notice = base_known.unwrap_or_else(|why| Some(format!("::warning::whether the train's base is known is not known: {why}")));
            if let Some(notice) = notice {
                steps.push(
                    "stale-base",
                    Some(generator_step::Step {
                        text: vec![notice],
                        data: json!({"outcome": "not run"}),
                        exit: Exit::Ok,
                    }),
                );
            }
            if let [_, member] = merge.parents.as_slice()
                && let Some(why) = crate::trailers::measurement_refusal(&member_branch(&root, &merge, member))
            {
                return Err(CliError::new(Exit::Findings, format!("::error::merge check: {why}")));
            }
            if let (Some(file), false) = (&req.write_reverted, found.is_empty()) {
                steps.push("write-reverted", Some(write_reverted_step(&git, &merge, &found, file)));
            }
            if req.gates {
                steps.push(
                    "gates",
                    Some(if req.commit.is_none() {
                        gates::not_run("a branch is checked before it is merged, so there is no checkout of the result; run `./dev merge check --gates <merge-commit>` after merging")
                    } else {
                        pre_gates.take().unwrap_or_else(gates_step)
                    }),
                );
                steps.push(
                    "trial",
                    Some(if req.commit.is_none() {
                        member_trial::not_run(
                            "a branch is checked before it is merged; run `./dev merge check --gates <merge-commit>` after merging",
                        )
                    } else {
                        {
                            let phase_skip = req
                                .commit
                                .as_deref()
                                .and_then(|c| crate::ci_runs::rule54::phase_trial_skip(&root, c));
                            trial_step(
                                &root,
                                &merge,
                                req.no_trial.as_deref().or(phase_skip.as_deref()),
                                &member_trial::Real,
                            )
                        }
                    }),
                );
                steps.push(
                    "rule54",
                    Some(match merge.parents.as_slice() {
                        _ if req.commit.is_none() => member_rule54::not_run("a branch is checked before it is merged"),
                        [train, member] => member_rule54::step(
                            &root,
                            &member_branch(&root, &merge, member),
                            member,
                            synced_ref(&root, &merge, member).as_deref(),
                            &["origin/main".to_string(), train.clone()],
                            req.no_rule54.as_deref(),
                            &member_rule54::Real,
                        ),
                        _ => member_rule54::not_run("the merge does not have two parents"),
                    }),
                );
            }
            Ok((merge.label, found, steps, result))
        }
    }
}

/// The ref sync-member pushed for the member's head, `sync/<member>/<short sha of the second parent>`, found from the first source that has it
/// (see [`trial_step`]); `None` when no source names it.
pub(super) fn synced_ref(root: &std::path::Path, merge: &Merge, member: &str) -> Option<String> {
    // The trial of this head is of the ref sync-member pushed for it, `sync/<member>/<short sha of the second parent>`. Its name comes
    // from the first source that has it: the merge's `Paddock-Sync-Ref` trailer (else, for a merge made by hand, `synced as <ref>` in
    // its subject: both are [`crate::trailers::merge_member`]'s), a sync ref of origin that points at the member's head, the second parent's
    // own subject (`Merge <train> into sync/<member>`), then the member the trailers (or the subject) name.
    let short_member = short(member);
    let subject = merge.message.lines().next().unwrap_or("");
    let said = crate::trailers::merge_member(subject, &merge.trailers);
    let named_in_message = said
        .sync_ref
        .clone()
        .filter(|r| crate::trailers::split_sync_ref(r).is_some_and(|(_, sha)| member.starts_with(sha)));
    let not_known = format!("which branch {} belongs to is not known whole", short(member));
    let pointing = || -> Option<String> {
        let out = Git::new(root).text(&[
            "for-each-ref",
            "--points-at",
            member,
            "--format=%(refname)",
            "refs/remotes/origin/sync/",
            "refs/heads/sync/",
        ]);
        crate::log_text::or_warn(out, &not_known)?
            .lines()
            .filter_map(|l| l.strip_prefix("refs/remotes/origin/").or_else(|| l.strip_prefix("refs/heads/")))
            .find(|r| crate::trailers::split_sync_ref(r).is_some_and(|(_, sha)| member.starts_with(sha)))
            .map(str::to_string)
    };
    let from_parent = || -> Option<String> {
        let sub = crate::log_text::or_warn(Git::new(root).text(&["show", "-s", "--format=%s", member]), &not_known)?;
        let m = sub.trim().rsplit_once(" into sync/")?.1.trim();
        (!m.is_empty() && !m.contains(char::is_whitespace)).then(|| crate::trailers::sync_ref(m, member))
    };
    let from_message = || -> Option<String> {
        let named = [merge.member_name.clone(), said.branch.clone()]
            .into_iter()
            .find(|n| !n.is_empty() && n != short_member && !n.contains(char::is_whitespace))?;
        let branch = named.strip_prefix("origin/").unwrap_or(&named);
        // (a member merged as its sync ref, `sync/<member>/<short sha>`, already is that name).
        Some(
            if crate::trailers::split_sync_ref(branch).is_some_and(|(_, sha)| member.starts_with(sha)) {
                branch.to_string()
            } else {
                crate::trailers::sync_ref(branch, member)
            },
        )
    };
    named_in_message.or_else(pointing).or_else(from_parent).or_else(from_message)
}

/// The member's branch name for a message to a person: the one its sync ref names (`sync/<member>/<sha>`), else the merge's own reading, else
/// the sha.
pub(super) fn member_branch(root: &std::path::Path, merge: &Merge, member: &str) -> String {
    synced_ref(root, merge, member)
        .and_then(|r| crate::trailers::split_sync_ref(&r).map(|(m, _)| m.to_string()))
        .filter(|m| !m.is_empty())
        .unwrap_or_else(|| merge.member_name.clone())
}

/// The member's own CI trial (`merge sync-member` dispatched it): what the one reader says about the member's head, the second parent.
pub(super) fn trial_step(
    root: &std::path::Path,
    merge: &Merge,
    no_trial: Option<&str>,
    reader: &dyn member_trial::Reader,
) -> generator_step::Step {
    if let Some(reason) = no_trial {
        return member_trial::skipped(reason.trim());
    }
    let [_, member] = merge.parents.as_slice() else {
        return member_trial::not_run("the merge does not have two parents");
    };
    let Some(synced) = synced_ref(root, merge, member) else {
        return member_trial::not_run(
            "neither the merge message, a sync ref nor the member's own subject names its sync ref, so there is no trial ref to read",
        );
    };
    member_trial::interpret(reader.read(root, &synced, member, &[]), &synced)
}
