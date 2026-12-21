use crate::cmd::{Flow, Io};
use crate::merge_check;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 10;

/// Did a merge silently drop one side's work? Flags files that go backwards against the first parent, hunks a parent added
/// that the result lacks (reason: `Hunks-dropped: <path>: <reason>` in the merge message) and tests a parent has that the
/// result lacks (`Tests-removed: <name>: <reason>`). Given a merge commit that is checked out, it also runs the generator
/// checks the merge makes due (docs/generators.toml; `--no-generators` skips them). Exit 5 on findings; a check that could not
/// look is an error, never a pass.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
    /// A branch about to be merged (before the merge exists); needs --target.
    #[arg(long, requires = "target", conflicts_with = "commit")]
    branch: Option<String>,
    /// The branch it would be merged into.
    #[arg(long, requires = "branch")]
    target: Option<String>,
    /// The merge commit to check; several give the merge check of each (without generators and the member gate, which read one merge's
    /// checkout).
    commit: Vec<String>,
    /// Also check every merge of `<base>..<tip>` that `origin/main` lacks (repeatable): what a push or a landing adds. Without a
    /// readable `origin/main` it is NOT MEASURED. Like several commits, it runs no generator checks and no member gate.
    #[arg(long, value_name = "BASE..TIP", conflicts_with_all = ["branch", "gates", "write_reverted", "old_base_anyway", "no_trial", "no_rule54", "gates_base", "heavy_generators"])]
    range: Vec<String>,
    /// Do not run the generator checks of docs/generators.toml (by default the commit form runs those the merge makes due; the
    /// checkout must be the merge result, else they are NOT MEASURED).
    #[arg(long)]
    no_generators: bool,
    /// Also run the heavy generators the merge makes due (each builds a workspace: minutes per merge). By default they are named as
    /// deferred to the final `./dev gen check --base origin/main`, which runs the train's union of them once.
    #[arg(long, conflicts_with = "no_generators")]
    heavy_generators: bool,
    /// Also run the member gate on the merge commit: `check --pre-push --base <merge>^1`, the fast gates on the combined tree
    /// (ADR 0098). The checkout must be the merge result. Report-only until its first green run on a real train is recorded.
    #[arg(long)]
    gates: bool,
    /// A member that re-lands work the target reverted (`revert: reapply ...`, `Reapply "..."`) goes backwards by design: write
    /// the merge message with one `Reverted: <path>: <reason>` line for each backwards finding the re-land explains (its commit
    /// undoes the revert that changed the file) to this file, for `git commit --amend -F <file>` or `git merge -F <file>`.
    /// Any other finding stays a finding for a person to answer.
    #[arg(long, value_name = "FILE")]
    write_reverted: Option<PathBuf>,
    /// Emergency override of the old-base block: merge a member that lacks the train's base anyway, for this reason (required,
    /// printed with the result). The default is an error that says to merge origin/main into the member and rerun its gate.
    #[arg(long, value_name = "REASON")]
    old_base_anyway: Option<String>,
    /// With `--gates`: do not read the member's own CI trial run (`merge sync-member` dispatches it); the reason is required and printed
    /// (like `--old-base-anyway`). A red trial otherwise blocks the member, a running one is not a pass.
    #[arg(long, value_name = "REASON")]
    no_trial: Option<String>,
    /// Do not require the member's rule 54 trial (decision 306: a member whose plan reaches a release app through a shared crate or an
    /// inactive app's build inputs needs a green `ci.yml` trial made with those apps switched on, which `sync-member` dispatches); the reason is printed.
    #[arg(long, value_name = "REASON")]
    no_rule54: Option<String>,
    /// With `--gates`: measure the member gate from this ref (`origin/main`) instead of the merge's first parent, so it plans the whole
    /// train's rows and leaves a pass for each: the push hook and the train-audits guard then reuse them on the same tree.
    #[arg(long, value_name = "REF")]
    gates_base: Option<String>,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let a = args;
    // Several merges, or a range: the one function a push row and `./dev land` share ([`merge_check::check_many`]).
    if a.commit.len() > 1 || !a.range.is_empty() {
        // Options of the single-merge form that a call of many merges would silently ignore are refused (the same list as `--range`'s conflicts).
        let ignored: Vec<&str> = [
            (a.branch.is_some(), "--branch"),
            (a.gates, "--gates"),
            (a.write_reverted.is_some(), "--write-reverted"),
            (a.heavy_generators, "--heavy-generators"),
            (a.old_base_anyway.is_some(), "--old-base-anyway"),
            (a.no_trial.is_some(), "--no-trial"),
            (a.no_rule54.is_some(), "--no-rule54"),
            (a.gates_base.is_some(), "--gates-base"),
        ]
        .into_iter()
        .filter_map(|(set, name)| set.then_some(name))
        .collect();
        if !ignored.is_empty() {
            return Flow::Report(Err(paddock_cli::CliError::usage(format!(
                "{} apply to one merge and are not read for several merges or a range.",
                ignored.join(", ")
            ))
            .with_hint("Run `./dev merge check <merge>` for one merge with them, or drop them (several merges run no generator checks and no member gate).")));
        }
        let many = crate::repo_root::repo_root(a.root.as_deref()).and_then(|root| merge_check::check_many(&root, &a.range, &a.commit));
        return Flow::Report(many);
    }
    let request = merge_check::Request {
        root: a.root,
        commit: a.commit.into_iter().next(),
        branch: a.branch,
        target: a.target,
        generators: !a.no_generators,
        heavy_generators: a.heavy_generators,
        gates: a.gates,
        write_reverted: a.write_reverted,
        old_base_anyway: a.old_base_anyway,
        no_trial: a.no_trial,
        no_rule54: a.no_rule54,
        gates_base: a.gates_base,
    };
    if io.json {
        return Flow::Exit(merge_check::command_json(&request, io.out, io.err));
    }
    Flow::Report(merge_check::command(&request))
}
