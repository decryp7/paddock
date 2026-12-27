use crate::cmd::{Flow, Io};
use paddock_cli::{CliError, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 30;

/// Print the path of the tool built from origin/main. It builds nothing. The pre-push hook asks for it before it lets a red proof (measure/*) through.
#[derive(clap::Args)]
pub(crate) struct Args {}

pub(crate) fn run(_args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(crate::repo_root::repo_root(None).and_then(|root| {
        let (path, hash) = crate::tool_cache::of_main(&root).map_err(CliError::failure)?;
        let path = path.display().to_string();
        Ok(Report::new(serde_json::json!({"path": path, "hash": hash}), path))
    }))
}
