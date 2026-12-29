use crate::ci_runs::{SERVER, token, trial};
use crate::cmd::{Flow, Io};
use paddock_cli::{CliError, Report};
use std::path::PathBuf;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 500;

/// Delete the `trial/*` refs (`ci dispatch --trial`) of branches that are gone or landed on main (ADR 0098 WP-4).
#[derive(clap::Args)]
pub(crate) struct Args {
    /// List the stale trial refs; delete nothing.
    #[arg(long)]
    dry_run: bool,
    /// The scratch folder, instead of `paddock.trialDir`, PADDOCK_TRIAL_DIR or `<dev-targets>/trials`.
    #[arg(long, value_name = "DIR")]
    trial_dir: Option<PathBuf>,
    /// The repository.
    #[arg(long, default_value = crate::ci_server::REPO)]
    repo: String,
    /// The Gitea server.
    #[arg(long, default_value = SERVER)]
    server: String,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(execute(&args))
}

/// `ci trial-prune`: deletes the `trial/*` refs (ADR 0098 WP-4) of branches that are gone or landed on main. Needs GITEA_TOKEN with
/// write access and PADDOCK_TRIAL_DIR (the trial's scratch clone).
fn execute(a: &Args) -> Result<Report, CliError> {
    use crate::ci_runs::tool_clone::ToolClone;
    let token = token()?;
    let here = std::env::current_dir().map_err(|e| CliError::failure(format!("The current folder cannot be read: {e}.")))?;
    let scratch = crate::places::trial_dir(
        crate::kept_names::For::Kept(crate::kept_names::Kept::TrialClone),
        &here,
        a.trial_dir.as_deref(),
        &crate::process_env::var,
    )?;
    let url = format!("{}/{}.git", a.server.trim_end_matches('/'), a.repo);
    let fail = |why: String| {
        CliError::failure(format!("::error::trial-prune: {why}")).with_hint("Check GITEA_TOKEN's write scope and the network.")
    };
    let g = ToolClone::open(&url, &scratch, Some(token), true, false).map_err(|e| fail(e.to_string()))?;
    let stale = trial::prune(&g, a.dry_run).map_err(fail)?;
    let lines: Vec<String> = stale.iter().map(|s| format!("{} ({})", s.trial_ref, s.why)).collect();
    Ok(Report::new(
        serde_json::json!({"deleted": !a.dry_run, "refs": stale.iter().map(|s| &s.trial_ref).collect::<Vec<_>>()}),
        if lines.is_empty() {
            "no stale trial refs".to_string()
        } else {
            format!(
                "{} {} stale trial ref(s):\n{}",
                if a.dry_run { "would delete" } else { "deleted" },
                lines.len(),
                lines.join("\n")
            )
        },
    ))
}
