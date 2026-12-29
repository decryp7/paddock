use crate::cmd::{Flow, Io};
use paddock_cli::{CliError, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 425;

/// The role of the CI run this process is in (landing, trial, main, scheduled, rule54 or other): the one reader of a run's role
/// (`ci_runs::role`), for the workflow steps that depend on it. It prints the role, and with `GITHUB_OUTPUT` set it writes `role=<name>`.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// Fail (exit 1) unless the run's role is this one: `landing`, `main`, `trial`, `scheduled`, `rule54` or `other`.
    #[arg(long, value_name = "ROLE")]
    is: Option<String>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(execute(&args))
}

/// `ci role`: reads `GITHUB_REF`, `GITHUB_EVENT_NAME` and `PADDOCK_DISPATCH_ID`.
fn execute(a: &Args) -> Result<Report, CliError> {
    let env = |k: &str| crate::process_env::var(k).filter(|v| !v.is_empty());
    let role = crate::ci_runs::role::of_env(&env);
    if let Some(path) = env("GITHUB_OUTPUT") {
        crate::ci_runs::append(&path, &format!("role={}\n", role.name()))?;
    }
    if let Some(want) = &a.is
        && want != role.name()
    {
        return Err(CliError::failure(format!("this run is a {} run, not a {want} run.", role.name())));
    }
    Ok(Report::new(serde_json::json!({ "role": role.name() }), role.name().to_string()))
}
