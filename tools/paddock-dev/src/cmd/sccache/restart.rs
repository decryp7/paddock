use crate::cmd::{Flow, Io};
use crate::local_sccache;
use paddock_cli::{CliError, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 20;

/// Restart the machine's shared sccache server with the current settings: the ONE command that stops it (user decision 723). It waits
/// until nothing compiles through the server (no compile process, request counter unmoved), at most `--max`, then says so and leaves it
/// running. Run it by hand, never from a gate or a check. In the main checkout it also makes every worktree use this tool's wrapper and
/// starter; in another worktree those stay as they are.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The longest to wait for the server to be idle, for example 10m, and then as long again for its end after the stop.
    #[arg(long, value_name = "DURATION", default_value = "10m")]
    max: String,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    let max = match crate::wait::parse_duration(&args.max) {
        Ok(d) => d,
        Err(e) => return Flow::Report(Err(CliError::usage(e).with_hint("Use for example --max 10m."))),
    };
    let env: std::collections::HashMap<String, String> = crate::process_env::vars().collect();
    Flow::Report(match local_sccache::restart(&env, max) {
        Ok(text) => Ok(Report::new(serde_json::json!({ "restarted": true }), text)),
        Err(why) => Err(CliError::failure(format!("sccache restart: {why}"))),
    })
}
