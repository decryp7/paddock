use crate::cmd::{Flow, Io};
use crate::merge_check;
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 10;

/// Did a merge silently drop one side's work? Flags files that go backwards against the first parent, hunks a parent added
/// that the result lacks (reason: `Hunks-dropped: <path>: <reason>` in the merge message) and tests a parent has that the
/// result lacks (`Tests-removed: <name>: <reason>`). It also refuses a merge that loses work because one of its sides had undone
/// the merge that brought it (`Revert-accepted: <undo>: <reason>` in the merge message when that is meant, also where a side branch undid on purpose what your branch had merged); a plain commit that was taken back is not seen. Given a merge commit that is checked out, it also runs the generator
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
    /// The merge commit to check; several give the merge check of each (without generators, which read one merge's
    /// checkout).
    commit: Vec<String>,
    /// Also check every merge of `<base>..<tip>` that `origin/main` lacks (repeatable): what a push or a landing adds. Without a
    /// readable `origin/main` it is NOT MEASURED. Like several commits, it runs no generator checks.
    #[arg(long, value_name = "BASE..TIP", conflicts_with_all = ["branch", "heavy_generators"])]
    range: Vec<String>,
    /// Do not run the generator checks of docs/generators.toml (by default the commit form runs those the merge makes due; the
    /// checkout must be the merge result, else they are NOT MEASURED).
    #[arg(long)]
    no_generators: bool,
    /// Also run the heavy generators the merge makes due (each builds a workspace: minutes per merge). By default they are named as
    /// deferred: the row `goldens` of the push and the landing runs them.
    #[arg(long, conflicts_with = "no_generators")]
    heavy_generators: bool,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let a = args;
    // Several merges, or a range: the one function a push row and `./dev land` share ([`merge_check::check_many`]).
    if a.commit.len() > 1 || !a.range.is_empty() {
        // Options of the single-merge form that a call of many merges would silently ignore are refused (the same list as `--range`'s conflicts).
        let ignored: Vec<&str> = [(a.branch.is_some(), "--branch"), (a.heavy_generators, "--heavy-generators")]
            .into_iter()
            .filter_map(|(set, name)| set.then_some(name))
            .collect();
        if !ignored.is_empty() {
            return Flow::Report(Err(paddock_cli::CliError::usage(format!(
                "{} apply to one merge and are not read for several merges or a range.",
                ignored.join(", ")
            ))
            .with_hint(
                "Run `./dev merge check <merge>` for one merge with them, or drop them (several merges run no generator checks).",
            )));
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
    };
    if io.json {
        return Flow::Exit(merge_check::command_json(&request, io.out, io.err));
    }
    Flow::Report(merge_check::command(&request))
}
