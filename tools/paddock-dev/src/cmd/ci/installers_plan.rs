use crate::ci_runs::find_root;
use crate::ci_runs::rule54::{REGISTER, Register};
use crate::cmd::{Flow, Io};
use paddock_cli::{CliError, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 541;

/// The apps whose installers a run on `--ref` builds, as one JSON list on standard output (user decisions 731 and 736): on an app's
/// release tag that app, otherwise the apps in release preparation in docs/ci-rule54.toml (none: `[]`). Read from the
/// checkout through the register's one reader. Exit 0, or 1 with the reason when the register cannot be read.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The run's ref (`$GITHUB_REF`: `refs/heads/main`, `refs/tags/pitwall-v1.1.0`).
    #[arg(long = "ref")]
    git_ref: String,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(execute(&args))
}

fn execute(a: &Args) -> Result<Report, CliError> {
    let cwd = std::env::current_dir().map_err(|e| CliError::failure(format!("The current folder cannot be read: {e}.")))?;
    let root = find_root(&cwd).unwrap_or(cwd);
    let text = std::fs::read_to_string(root.join(REGISTER))
        .map_err(|e| CliError::failure(format!("{REGISTER} cannot be read: {e}.")).with_hint("Run it in a checkout of the repository."))?;
    let register = Register::parse(&text).map_err(|e| CliError::failure(e).with_hint(format!("Fix {REGISTER} and run it again.")))?;
    let apps: Vec<String> = register.installers_planned(&a.git_ref).into_iter().collect();
    let list = serde_json::json!(apps);
    Ok(Report::new(list.clone(), list.to_string()))
}
