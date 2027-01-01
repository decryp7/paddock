use crate::cmd::{Flow, Io};
use paddock_cli::{CliError, Exit, Report};
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 510;

/// In the test step of a run with `since_run`: every failed test the rerun filter names must select a test at this commit (a renamed or
/// removed one fails with an `::error::` naming it, never a warning; ER-10, ER-33). Exit 5 with the names.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The rerun's nextest filterset (written by `./dev plan --since-run`).
    #[arg(long)]
    filter: String,
    /// The output of `cargo nextest list --message-format json -E <filter>` (same selection as the run), a file.
    #[arg(long, value_name = "FILE")]
    listed: PathBuf,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(execute(&args))
}

/// `ci rerun-check`: every failed test that a run with `since_run` names must select a test at this commit; one that matches nothing (renamed or
/// removed since the run that failed) fails the step with an `::error::` naming it, never a warning (run 8868 passed on an empty
/// selection). Exit 5 with the names, 1 when the filter or the listing cannot be read.
fn execute(a: &Args) -> Result<Report, CliError> {
    let fail = |e: String| {
        println!("::error::rerun-check: {e}");
        CliError::failure(e).with_hint("Check that the step lists with the same filter and selection it runs.")
    };
    let text = std::fs::read_to_string(&a.listed).map_err(|e| fail(format!("{} cannot be read: {e}", a.listed.display())))?;
    let listing: serde_json::Value = serde_json::from_str(&text).map_err(|e| fail(format!("{} is not JSON: {e}", a.listed.display())))?;
    let atoms = crate::plan_since::filterset_atoms(&a.filter).map_err(fail)?;
    let missing = crate::plan_since::rerun_unmatched(&a.filter, &listing).map_err(fail)?;
    if missing.is_empty() {
        return Ok(Report::new(
            serde_json::json!({"named": atoms.len(), "missing": []}),
            format!(
                "rerun-check: each of the {} failed test(s) the run names selects a test at this commit",
                atoms.len()
            ),
        ));
    }
    for m in &missing {
        println!(
            "::error::rerun-check: the failed test {m} matches no test at this commit (renamed or removed since the run that failed): a run with `since_run` must run every test it names (ER-10, ER-33). Next: rename it back, or send the full run, which needs no names (`./dev ci dispatch <workflow>.yml --ref <branch> --max 2h`, without `since_run`)"
        );
    }
    let names: Vec<String> = missing.iter().map(ToString::to_string).collect();
    Ok(Report::new(
        serde_json::json!({"named": atoms.len(), "missing": names}),
        format!(
            "rerun-check: {} of {} failed test(s) match nothing: {}",
            names.len(),
            atoms.len(),
            names.join("; ")
        ),
    )
    .with_exit(Exit::Findings))
}
